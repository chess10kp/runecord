//! Background side: a tokio runtime on its own thread. The UI sends `Cmd`s in and drains `Event`s
//! out; every event wakes the UI so an idle window draws nothing.

#[path = "voice.rs"]
mod voice;
pub use voice::{CameraTest, MicrophoneTest, Quality, VoiceStatus, dsp, effects, list_devices, may_share, picture, recorder, settings as voice_settings, sounds};

use crate::app::{Failure, Request};
use crate::api::{Api, ApiError, LoginStep, UploadLimits};
use crate::folders::GuildFolder;
use crate::guild::GuildUpdate;
use crate::gateway::{self, GatewayEvent, GwCmd};
use crate::gif::{self, Gif};
use crate::model::{
    Attachment, Channel, Embed, Emoji, Guild, GuildRole, MemberItem, Message, ReadState,
    Relationship, Sealed, User,
};
use crate::slash::{self, IndexSource, InteractionUpdate, SlashCommand};
use crate::spotify;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use tokio::sync::mpsc::{UnboundedSender, WeakUnboundedSender, unbounded_channel};

const OLDER_PAGE: u32 = 100;

pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq)]
pub struct FileRequest {
    pub id: u64,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InspectedFile {
    pub id: u64,
    pub name: String,
    pub size: Option<u64>,
    pub content_type: String,
    pub preview: Option<Arc<[u8]>>,
    pub error: Option<String>,
}

/// Where an attachment's bytes come from.
#[derive(Clone, Debug, PartialEq)]
pub enum FileSource {
    Path(PathBuf),
    /// A pasted image, which has no file behind it.
    Memory(Arc<[u8]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct UploadFile {
    pub source: FileSource,
    pub filename: String,
    pub content_type: String,
}

/// Search is either guild-wide or limited to a single DM/group-DM channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchTarget {
    Guild(String),
    /// One channel of a server.
    GuildChannel {
        guild: String,
        channel: String,
    },
    Channel(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Download {
    Progress { done: u64, total: Option<u64> },
    Done(PathBuf),
    Failed(String),
}

pub enum Cmd {
    /// Log in by scanning a code with a phone; again for a new code.
    QrLogin,
    QrStop,
    SecurityKey {
        challenge: String,
        ticket: String,
        pin: String,
    },
    Login(String),
    PasswordLogin {
        email: String,
        password: String,
    },
    /// `kind` is "totp" or "sms".
    Mfa {
        kind: String,
        ticket: String,
        code: String,
    },
    SendSms {
        ticket: String,
    },
    OpenGuild(String),
    FetchGuildEmojis {
        guild: String,
    },
    OpenForum(String),
    CreateForumPost {
        forum: String,
        title: String,
        content: String,
        tags: Vec<String>,
        files: Vec<UploadFile>,
        limits: UploadLimits,
    },
    OpenChannel(String),
    /// Mark the newest visible message as read after channel history loaded.
    Ack {
        channel: String,
        message: String,
    },
    /// Mark several channels read at once (mark server as read).
    AckBulk(Vec<(String, String)>),
    /// Make a channel unread after `message`.
    MarkUnread {
        channel: String,
        message: String,
        mentions: u64,
    },
    /// Fetch everything again and reconnect the gateway.
    Reload,
    /// Answered by `Event::Friends` or `Event::FriendsFailed` with this request id.
    LoadFriends { request: u64 },
    Profile {
        user_id: String,
        guild_id: Option<String>,
        request: u64,
    },
    CreateDm {
        user_id: String,
    },
    CreateGroupDm {
        user_ids: Vec<String>,
    },
    AcceptFriendRequest {
        user_id: String,
    },
    DeclineFriendRequest {
        user_id: String,
    },
    /// Watch a guild's member list (via one of its channels).
    Members {
        guild: String,
        channel: String,
    },
    /// Fetch a page of messages older than `before`.
    LoadOlder {
        channel: String,
        before: String,
    },
    InspectFiles {
        files: Vec<FileRequest>,
        max_file_bytes: u64,
    },
    Send {
        channel: String,
        content: String,
        nonce: String,
        reply_to: Option<String>,
        files: Vec<UploadFile>,
        max_file_bytes: u64,
        max_total_bytes: u64,
        /// More fields of the message: `sticker_ids`, `poll`, `flags`…
        extra: serde_json::Value,
    },
    /// Search a guild or one DM channel; `params` is the encoded query string.
    Search {
        target: SearchTarget,
        params: String,
        request: u64,
    },
    /// Fetch the pinned messages for a channel.
    Pins {
        channel: String,
        request: u64,
    },
    SetPin {
        channel: String,
        message: String,
        pinned: bool,
    },
    /// Load history around a search result or pinned message.
    OpenAround {
        channel: String,
        message: String,
        request: u64,
    },
    /// Stop an upload that hasn't finished.
    CancelSend {
        nonce: String,
    },
    EditMessage {
        channel: String,
        id: String,
        content: String,
        /// The attachments that stay, when some are taken off.
        keep: Option<Vec<String>>,
    },
    DeleteMessage {
        channel: String,
        id: String,
    },
    /// Add or remove our reaction; the gateway echoes the change back.
    /// We are typing in `channel`.
    Typing {
        channel: String,
    },
    React {
        channel: String,
        message: String,
        emoji_key: String,
        add: bool,
        /// A super reaction.
        burst: bool,
    },
    /// List the slash commands installed for a server, a conversation or this account.
    CommandIndex(IndexSource),
    /// A server's roles, for role options.
    GuildRoles(String),
    /// Run or autocomplete an application command.
    Interaction {
        payload: serde_json::Value,
        files: Vec<UploadFile>,
        nonce: String,
        max_file_bytes: u64,
        max_total_bytes: u64,
    },
    /// Set voice channel; `None` disconnects. Gateway state is reported separately.
    VoiceStateUpdate {
        guild: Option<String>,
        channel: Option<String>,
        self_mute: bool,
        self_deaf: bool,
        self_video: bool,
    },
    WatchStream { stream_key: String },
    StopWatching { stream_key: String },
    StartBroadcast { guild: String, channel: String },
    StopBroadcast { stream_key: String },
    FetchStreamPreview { stream_key: String },
    /// Save a file from Discord's servers, reporting `Event::Download`.
    Download {
        id: u64,
        url: String,
        path: PathBuf,
    },
    /// Read a small text file from Discord's servers.
    FetchText {
        url: String,
    },
    /// Plays a soundboard sound here.
    PlaySound { id: String, volume: f32 },
    /// Encode a recording (48 kHz stereo) and send it as a voice message.
    SendVoiceMessage {
        channel: String,
        pcm: Vec<f32>,
        reply_to: Option<String>,
        nonce: String,
    },
    /// A REST request answered by `Event::Called`.
    Call {
        id: u64,
        request: Request,
    },
    /// Gets a token for the account's Spotify, answered by `Event::SpotifyToken`, which takes
    /// two requests and sorts out why there is none.
    SpotifyToken {
        id: u64,
    },
    /// Answered by `Event::Spotify`; they run one after another.
    Spotify {
        id: u64,
        token: spotify::Token,
        action: spotify::Action,
    },
    /// A raw payload for the gateway; dropped while disconnected.
    Gateway(serde_json::Value),
    /// Download an avatar or attachment image from Discord's CDN.
    FetchImage {
        url: String,
    },
    /// Search for GIFs for `/gif`.
    GifSearch(String),
    /// Fetch a search result's preview from the GIF provider.
    GifPreview(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    LoggedIn {
        user: User,
        token: String,
    },
    LoginFailed(String),
    /// Discord couldn't be asked about the login; the worker keeps trying.
    Unreachable(String),
    /// Email/password were right but a second factor is needed.
    MfaRequired {
        ticket: String,
        totp: bool,
        sms: bool,
        backup: bool,
        webauthn: Option<String>,
    },
    /// How a code login is going.
    Qr(Result<crate::qr::Step, String>),
    /// A security key's answer to a login or confirmation.
    SecurityKeySigned {
        ticket: String,
        result: Result<String, String>,
    },
    SmsSent,
    /// The gateway said the stored token is no longer valid.
    LoggedOut,
    HistoryFailed {
        channel: String,
        error: String,
    },
    Guilds(Vec<Guild>),
    Dms(Vec<Channel>),
    DmChannelUpsert(Channel),
    DmChannelDelete {
        id: String,
    },
    RelationshipAdd(Relationship),
    RelationshipUpdate(Relationship),
    RelationshipRemove(String),
    /// The whole friends list: the answer to `Cmd::LoadFriends`, or `None` when it came with logging in.
    Friends(Option<u64>, Vec<Relationship>),
    FriendsFailed(Option<u64>, String),
    Profile {
        user_id: String,
        request: u64,
        user: User,
    },
    ProfileFailed {
        user_id: String,
        request: u64,
        error: String,
    },
    DmCreated {
        user_id: String,
        channel: Channel,
    },
    DmFailed {
        user_id: String,
        error: String,
    },
    GroupDmCreated(Channel),
    GroupDmFailed(String),
    FriendRequestAccepted(String),
    FriendRequestDeclined(String),
    FriendRequestFailed {
        user_id: String,
        error: String,
    },
    GuildChannels {
        guild: String,
        channels: Vec<Channel>,
    },
    GuildChannelUpsert {
        guild: String,
        channel: Channel,
    },
    GuildChannelDelete {
        guild: String,
        id: String,
    },
    ForumThreads {
        forum: String,
        threads: Vec<Channel>,
    },
    ForumThreadsFailed {
        forum: String,
        error: String,
    },
    ForumPostCreated {
        forum: String,
        thread: Channel,
    },
    ForumPostFailed {
        forum: String,
        error: String,
    },
    Ready {
        private_channels: Vec<Channel>,
        read_states: Vec<ReadState>,
        guild_channels: Vec<(String, Vec<Channel>)>,
    },
    GuildEmojis {
        guild: String,
        result: Result<Vec<Emoji>, String>,
    },
    History {
        channel: String,
        messages: Vec<Message>,
    },
    Acked {
        channel: String,
        message: String,
    },
    AckFailed {
        channel: String,
        message: String,
        error: String,
    },
    /// An older page; `done` means there is nothing earlier.
    Older {
        channel: String,
        messages: Vec<Message>,
        done: bool,
    },
    OlderFailed {
        channel: String,
        error: String,
    },
    SearchResults {
        target: SearchTarget,
        request: u64,
        messages: Vec<Message>,
        /// Matches on every page.
        total: u32,
    },
    SearchFailed {
        target: SearchTarget,
        request: u64,
        error: String,
    },
    Pins {
        channel: String,
        request: u64,
        messages: Vec<Message>,
    },
    PinsChanged(String),
    PinsFailed {
        channel: String,
        request: u64,
        error: String,
    },
    PinUpdated {
        channel: String,
        message: String,
        pinned: bool,
    },
    Around {
        channel: String,
        message: String,
        request: u64,
        messages: Vec<Message>,
    },
    AroundFailed {
        channel: String,
        message: String,
        request: u64,
        error: String,
    },
    Message(Message),
    Members {
        guild: String,
        items: Vec<MemberItem>,
    },
    FilesInspected(Vec<InspectedFile>),
    /// A slow channel refused a message: when it takes the next one.
    Slowmode {
        channel: String,
        seconds: f64,
    },
    SendFailed {
        nonce: String,
        error: String,
    },
    Sent {
        nonce: String,
        message: Message,
    },
    MessageUpdate {
        channel: String,
        id: String,
        content: Option<String>,
        edited: Option<String>,
        pinned: Option<bool>,
        embeds: Option<Vec<Embed>>,
        flags: Option<u64>,
        attachments: Option<Vec<Attachment>>,
    },
    /// The gateway session interactions are sent from.
    Session(String),
    CommandIndex {
        source: IndexSource,
        result: Result<Vec<Arc<SlashCommand>>, String>,
    },
    /// A server's application commands changed.
    CommandIndexStale(String),
    GuildRoles {
        guild: String,
        result: Result<Vec<GuildRole>, String>,
    },
    Interaction(InteractionUpdate),
    /// The server list layout from the account's settings.
    GuildFolders(Vec<GuildFolder>),
    /// Roles, our membership and server ownership.
    Guild(GuildUpdate),
    MessageDelete {
        channel: String,
        id: String,
    },
    Reaction {
        channel: String,
        message: String,
        emoji: crate::model::Emoji,
        user: String,
        add: bool,
        /// A super reaction's colors.
        burst: Option<Vec<String>>,
    },
    ThreadCreate(Channel),
    ThreadUpdate(Channel),
    ThreadDelete {
        id: String,
        parent: Option<String>,
    },
    ThreadListSync {
        guild: String,
        channel_ids: Option<Vec<String>>,
        threads: Vec<Channel>,
    },
    Typing {
        channel: String,
        user: String,
        name: Option<String>,
    },
    VoiceState {
        guild: Option<String>,
        channel: Option<String>,
        user: String,
        session: String,
        self_mute: bool,
        self_deaf: bool,
        self_stream: bool,
        /// The state of this client, not of another one signed in to the same account.
        local: bool,
    },
    /// A new gateway session: who is in which call is told again.
    CallsRestart,
    /// Media connection progress for the voice channel this client is in.
    VoiceStatus(VoiceStatus),
    StreamCreate(serde_json::Value),
    StreamUpdate(serde_json::Value),
    StreamServerUpdate(serde_json::Value),
    StreamDelete(serde_json::Value),
    StreamWatchEnded {
        stream_key: String,
        error: Option<String>,
    },
    VoiceServer {
        guild: Option<String>,
        token: String,
        endpoint: Option<String>,
    },
    Online(bool),
    Download {
        id: u64,
        progress: Download,
    },
    Text {
        url: String,
        result: Result<String, String>,
    },
    /// Discord wants us to confirm who we are before taking this request.
    MfaNeeded {
        id: u64,
        request: Request,
        mfa: serde_json::Value,
    },
    Called {
        id: u64,
        result: Result<Sealed, Failure>,
    },
    SpotifyToken {
        id: u64,
        result: Result<spotify::Linked, spotify::Problem>,
    },
    Spotify {
        id: u64,
        result: Result<Option<spotify::Playing>, spotify::Problem>,
    },
    /// Every gateway dispatch as Discord sent it, after its typed event if it has one.
    Dispatch {
        kind: String,
        data: serde_json::Value,
    },
    /// Raw bytes of an image, or None when it could not be fetched.
    Image {
        url: String,
        bytes: Option<Arc<[u8]>>,
    },
    Gifs {
        query: String,
        result: Result<Vec<Gif>, String>,
    },
    GifPreview {
        url: String,
        bytes: Option<Arc<[u8]>>,
    },
    StreamPreview { stream_key: String, bytes: Option<Arc<[u8]>> },
    Error(String),
    /// config.toml changed on disk.
    ConfigChanged,
}

#[derive(Clone)]
struct Out {
    tx: Sender<Event>,
    wake: Waker,
}

impl Out {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        (self.wake)();
    }
}

pub struct Handle {
    pub cmds: UnboundedSender<Cmd>,
    pub events: Receiver<Event>,
}

impl Handle {
    /// Stands in for a worker in scenes: nobody receives its commands, and no event ever comes.
    pub fn idle() -> Self {
        Self { cmds: unbounded_channel().0, events: channel().1 }
    }
}

// The initial gateway snapshot leaves large free ranges in glibc's thread
// arenas. Reclaim them off the UI thread on the next config watcher wakeup.
#[cfg(target_env = "gnu")]
pub(crate) static TRIM_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Spawns the worker. `api_base` and `gateway_url` are injectable for tests.
pub fn start(wake: Waker, api_base: String, gateway_url: String) -> Handle {
    let (cmd_tx, mut cmd_rx) = unbounded_channel::<Cmd>();
    let (ev_tx, ev_rx) = channel::<Event>();
    let out = Out { tx: ev_tx, wake };
    // Weak: dropping the handle ends the worker, and with it the account's connections.
    let self_tx = cmd_tx.downgrade();
    std::thread::Builder::new()
        .name("runecord-worker".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let watch = out.clone();
                tokio::spawn(async move {
                    let mut seen = crate::config::mtime();
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                        #[cfg(target_env = "gnu")]
                        if TRIM_PENDING.swap(false, std::sync::atomic::Ordering::Relaxed) {
                            // SAFETY: malloc_trim is thread-safe and takes no pointers.
                            unsafe { libc::malloc_trim(0) };
                        }
                        let now = crate::config::mtime();
                        if now != seen {
                            seen = now;
                            watch.send(Event::ConfigChanged);
                        }
                    }
                });
                let mut api: Option<Api> = None;
                let mut gw: Option<tokio::sync::mpsc::UnboundedSender<GwCmd>> = None;
                let mut qr: Option<tokio::task::JoinHandle<()>> = None;
                let mut uploads: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
                let (player, asked) = unbounded_channel();
                let player_task = tokio::spawn(use_spotify(asked, out.clone()));
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        Cmd::Login(token) => {
                            let a = Api::new(api_base.clone(), token.trim());
                            gw = Some(session(a.clone(), &gateway_url, &out));
                            api = Some(a);
                        }
                        Cmd::Reload => {
                            if let Some(a) = &api {
                                // Dropping the old sender stops the old gateway connection.
                                gw = Some(session(a.clone(), &gateway_url, &out));
                            }
                        }
                        Cmd::PasswordLogin { email, password } => {
                            let (a, out, back) =
                                (Api::new(api_base.clone(), ""), out.clone(), self_tx.clone());
                            tokio::spawn(async move {
                                match a.password_login(email.trim(), &password).await {
                                    Ok(LoginStep::Token(t)) => {
                                        send_back(&back, Cmd::Login(t));
                                    }
                                    Ok(LoginStep::Mfa { ticket, totp, sms, backup, webauthn }) => {
                                        out.send(Event::MfaRequired { ticket, totp, sms, backup, webauthn })
                                    }
                                    Err(e) => out.send(Event::LoginFailed(e.to_string())),
                                }
                            });
                        }
                        Cmd::Mfa { kind, ticket, code } => {
                            let (a, out, back) =
                                (Api::new(api_base.clone(), ""), out.clone(), self_tx.clone());
                            tokio::spawn(async move {
                                match a.mfa_login(&kind, &ticket, code.trim()).await {
                                    Ok(t) => {
                                        send_back(&back, Cmd::Login(t));
                                    }
                                    Err(e) => out.send(Event::LoginFailed(e.to_string())),
                                }
                            });
                        }
                        Cmd::QrLogin => {
                            if let Some(old) = qr.take() {
                                old.abort();
                            }
                            let a = Api::new(api_base.clone(), "");
                            qr = Some(tokio::spawn(qr_login(a, out.clone(), self_tx.clone())));
                        }
                        Cmd::QrStop => {
                            if let Some(old) = qr.take() {
                                old.abort();
                            }
                        }
                        Cmd::SecurityKey { challenge, ticket, pin } => {
                            let out = out.clone();
                            tokio::task::spawn_blocking(move || {
                                let result = crate::passkey::sign(&challenge, &pin);
                                out.send(Event::SecurityKeySigned { ticket, result });
                            });
                        }
                        Cmd::SendSms { ticket } => {
                            let (a, out) = (Api::new(api_base.clone(), ""), out.clone());
                            tokio::spawn(async move {
                                match a.mfa_send_sms(&ticket).await {
                                    Ok(()) => out.send(Event::SmsSent),
                                    Err(e) => out.send(Event::LoginFailed(e.to_string())),
                                }
                            });
                        }
                        Cmd::Members { guild, channel } => {
                            if let Some(g) = &gw {
                                gateway_debug("members asked for");
                                let _ = g.send(GwCmd::SubscribeMembers { guild, channel });
                            }
                        }
                        Cmd::VoiceStateUpdate {
                            guild,
                            channel,
                            self_mute,
                            self_deaf,
                            self_video,
                        } => {
                            if let Some(g) = &gw {
                                let _ = g.send(GwCmd::VoiceStateUpdate {
                                    guild,
                                    channel,
                                    self_mute,
                                    self_deaf,
                                    self_video,
                                });
                            }
                        }
                        Cmd::Gateway(payload) => {
                            if let Some(g) = &gw {
                                let _ = g.send(GwCmd::Raw(Sealed(payload)));
                            }
                        }
                        Cmd::WatchStream { stream_key } => if let Some(g) = &gw { let _ = g.send(GwCmd::StreamWatch { stream_key }); },
                        Cmd::StopWatching { stream_key } => if let Some(g) = &gw { let _ = g.send(GwCmd::StreamStopWatch { stream_key }); },
                        Cmd::StartBroadcast { guild, channel } => if let Some(g) = &gw { let _ = g.send(GwCmd::StreamCreate { guild, channel, preferred_region: None }); },
                        Cmd::StopBroadcast { stream_key } => if let Some(g) = &gw { let _ = g.send(GwCmd::StreamDelete { stream_key }); },
                        Cmd::CancelSend { nonce } => {
                            if let Some(upload) = uploads.remove(&nonce) {
                                upload.abort();
                            }
                        }
                        Cmd::Spotify { id, token, action } => _ = player.send((id, token, action)),
                        other => {
                            let Some(a) = api.clone() else { continue };
                            let upload = match &other {
                                Cmd::Send { nonce, files, .. } if !files.is_empty() => Some(nonce.clone()),
                                _ => None,
                            };
                            let task = tokio::spawn(handle(a, other, out.clone()));
                            if let Some(nonce) = upload {
                                uploads.retain(|_, upload| !upload.is_finished());
                                uploads.insert(nonce, task);
                            }
                        }
                    }
                }
                // Music we started is still stopped when its account goes.
                drop((gw, player));
                let _ = tokio::time::timeout(std::time::Duration::from_secs(5), player_task).await;
            });
        })
        .expect("spawn worker thread");
    Handle {
        cmds: cmd_tx,
        events: ev_rx,
    }
}

/// Spotify may swap requests sent together, so each waits for the one before.
async fn use_spotify(mut asked: tokio::sync::mpsc::UnboundedReceiver<(u64, spotify::Token, spotify::Action)>, out: Out) {
    while let Some((id, token, action)) = asked.recv().await {
        let result = spotify::run(&token, &action).await;
        out.send(Event::Spotify { id, result });
    }
}

async fn spotify_token(api: &Api) -> Result<spotify::Linked, spotify::Problem> {
    use spotify::Problem;
    let request = Request::get("/users/@me/connections");
    let list = api.call(&request, Vec::new(), CALL_LIMITS).await.map_err(|e| Problem::Down(e.to_string()))?;
    let (account, shown) = spotify::connection(&list)?;
    let request = Request::get(format!("/users/@me/connections/spotify/{account}/access-token"));
    match api.call(&request, Vec::new(), CALL_LIMITS).await {
        Ok(v) => {
            let token = v["access_token"].as_str().filter(|t| !t.is_empty()).ok_or(Problem::Relink)?;
            Ok(spotify::Linked { token: spotify::Token::new(token), shown })
        }
        Err(ApiError::Http(400 | 403 | 404, _)) => Err(Problem::Relink),
        Err(e) => Err(Problem::Down(e.to_string())),
    }
}

fn send_failed(out: &Out, channel: &str, nonce: String, e: &ApiError) {
    if let Some(seconds) = e.slowmode() {
        out.send(Event::Slowmode { channel: channel.to_owned(), seconds });
    }
    out.send(Event::SendFailed { nonce, error: e.to_string() });
}

fn report(out: &Out, e: ApiError) {
    out.send(Event::Error(e.to_string()));
}

fn send_back(worker: &WeakUnboundedSender<Cmd>, cmd: Cmd) {
    if let Some(tx) = worker.upgrade() {
        let _ = tx.send(cmd);
    }
}

async fn qr_login(api: Api, out: Out, back: WeakUnboundedSender<Cmd>) {
    use crate::qr::{self, Step};
    let result = async {
        let key = tokio::task::spawn_blocking(qr::Key::new).await.map_err(|e| e.to_string())??;
        let ticket = std::sync::Mutex::new(String::new());
        let url = std::env::var("RUNECORD_REMOTE_AUTH").unwrap_or_else(|_| qr::URL.into());
        qr::run(&url, &key, |step| {
            if let Step::Ticket(t) = &step {
                t.clone_into(&mut ticket.lock().unwrap());
            }
            out.send(Event::Qr(Ok(step)));
        })
        .await?;
        let ticket = ticket.into_inner().unwrap();
        let answer = api.qr_login(&ticket).await.map_err(|e| e.to_string())?;
        key.token(&answer)
    };
    match result.await {
        Ok(token) => send_back(&back, Cmd::Login(token)),
        Err(e) => out.send(Event::Qr(Err(e))),
    }
}

/// Fetches the account's lists and opens a gateway connection for them.
fn session(api: Api, gateway_url: &str, out: &Out) -> UnboundedSender<GwCmd> {
    let (gw_tx, gw_rx) = unbounded_channel();
    // Weak, so dropping the returned sender still ends this session's gateway.
    tokio::spawn(login(api, gateway_url.to_owned(), out.clone(), gw_rx, gw_tx.downgrade()));
    gw_tx
}

async fn login(
    api: Api,
    gateway_url: String,
    out: Out,
    gw_cmds: tokio::sync::mpsc::UnboundedReceiver<GwCmd>,
    gw_commands: WeakUnboundedSender<GwCmd>,
) {
    let mut wait = std::time::Duration::from_secs(2);
    let user = loop {
        let answer = api.me().await;
        // Another login or a reload took over, or the account logged out.
        if gw_commands.upgrade().is_none() {
            return;
        }
        match answer {
            Ok(u) => break u,
            Err(ApiError::Unauthorized) => return out.send(Event::LoginFailed("Discord rejected that token.".into())),
            Err(e) => {
                gateway_debug("login has no answer yet");
                out.send(Event::Unreachable(e.to_string()));
            }
        }
        tokio::time::sleep(wait).await;
        if gw_commands.upgrade().is_none() {
            return;
        }
        wait = (wait * 2).min(std::time::Duration::from_secs(30));
    };
    let user_id = user.id.clone();
    out.send(Event::LoggedIn { user, token: api.token().to_owned() });
    let (events_tx, mut gw_rx) = unbounded_channel();
    tokio::spawn(gateway::run(api.token().to_owned(), gateway_url, events_tx, gw_cmds));
    let fwd = out.clone();
    let voice_api = api.clone();
    tokio::spawn(async move {
        let mut pairer = voice::VoicePairer::new(user_id.clone());
        let mut voice_task: Option<tokio::task::JoinHandle<()>> = None;
        let mut cancel_tx: Option<tokio::sync::watch::Sender<bool>> = None;
        let mut parent_info: Option<voice::VoiceConnectionInfo> = None;
        let mut stream_data = std::collections::HashMap::<String, voice::stream::StreamWatchData>::new();
        let mut stream_watch: Option<(String, tokio::task::JoinHandle<Result<(), String>>)> = None;
        let mut stream_broadcast: Option<(String, tokio::task::JoinHandle<Result<(), String>>)> = None;
        let mut wanted_stream: Option<String> = None;
        let mut requested_broadcast: Option<(String, String)> = None;
        let (audio_control_tx, audio_control_rx) = tokio::sync::watch::channel(voice::audio::VoiceAudioControl::default());
        let mut own_session: Option<String> = None;
        // The session before this one, which Discord may still list in our call.
        let mut lost_session: Option<String> = None;
        let mut rejoin = false;
        let status_out = fwd.clone();
        let voice_status: voice::transport::StatusSink =
            std::sync::Arc::new(move |status| status_out.send(Event::VoiceStatus(status)));
        while let Some(ev) = gw_rx.recv().await {
            match ev {
                GatewayEvent::VoiceRequest { guild, channel, self_mute, self_deaf, self_video } => {
                    let _ = audio_control_tx.send(voice::audio::VoiceAudioControl { self_mute, self_deaf, camera: self_video });
                    let changed = pairer.request(guild, channel);
                    if changed {
                        rejoin = false;
                        parent_info = None;
                        wanted_stream = None;
                        requested_broadcast = None;
                        if let Some((_, task)) = stream_watch.take() { task.abort(); }
                        if let Some((_, task)) = stream_broadcast.take() { task.abort(); }
                        if let Some(cancel) = cancel_tx.take() { let _ = cancel.send(true); }
                        if let Some(task) = voice_task.take() { task.abort(); }
                    }
                }
                GatewayEvent::Dispatch { kind, data } => {
                    // Now it is known whether the call moved to another device meanwhile.
                    let rejoin = kind == "READY_SUPPLEMENTAL" && std::mem::take(&mut rejoin);
                    fwd.send(Event::Dispatch { kind, data });
                    if let Some((guild, channel)) = pairer.wanted().filter(|_| rejoin) {
                        let audio = *audio_control_tx.borrow();
                        pairer.reset();
                        if let Some(gw) = gw_commands.upgrade() {
                            let _ = gw.send(GwCmd::VoiceStateUpdate { guild, channel: Some(channel), self_mute: audio.self_mute, self_deaf: audio.self_deaf, self_video: audio.camera });
                        }
                    }
                }
                GatewayEvent::Session(id) => {
                    // A call belongs to the session it was joined from.
                    if own_session.as_ref().is_some_and(|old| *old != id) {
                        rejoin = !pairer.is_idle();
                        lost_session = own_session.take();
                        fwd.send(Event::CallsRestart);
                    }
                    own_session = Some(id.clone());
                    fwd.send(Event::Session(id))
                }
                GatewayEvent::VoiceState { guild, channel, user, session, self_mute, self_deaf, self_stream } => {
                    if pairer.is_self(&user) && lost_session.as_deref() == Some(session.as_str()) {
                        continue;
                    }
                    // Another client signed in to this account has its own session id.
                    let local = pairer.is_self(&user) && own_session.as_deref() == Some(session.as_str());
                    if local {
                        audio_control_tx.send_modify(|audio| (audio.self_mute, audio.self_deaf) = (self_mute, self_deaf));
                    }
                    let taken_over = pairer.is_self(&user) && !local && channel.is_some() && (voice_task.is_some() || rejoin);
                    let info = if local { pairer.state(guild.clone(), channel.clone(), &user, session.clone()) } else { None };
                    if let Some(info) = info {
                        parent_info = Some(info.clone());
                        if let Some((_, task)) = stream_broadcast.take() { task.abort(); }
                        if let Some((_, task)) = stream_watch.take() { task.abort(); }
                        if let Some(cancel) = cancel_tx.take() { let _ = cancel.send(true); }
                        if let Some(task) = voice_task.take() { task.abort(); }
                        let (tx, rx) = tokio::sync::watch::channel(false);
                        voice_task = Some(tokio::spawn(voice::transport::run(info.clone(), rx, audio_control_rx.clone(), voice_status.clone())));
                        cancel_tx = Some(tx);
                        activate_stream_data(&stream_data, &wanted_stream, &requested_broadcast, &info, &mut stream_watch, &mut stream_broadcast, &fwd, &gw_commands, &voice_api);
                    } else if taken_over || (local && channel.is_none() && pairer.is_idle()) {
                        pairer.reset();
                        parent_info = None;
                        requested_broadcast = None;
                        if let Some((_, task)) = stream_broadcast.take() { task.abort(); }
                        if let Some((_, task)) = stream_watch.take() { task.abort(); }
                        if let Some(cancel) = cancel_tx.take() { let _ = cancel.send(true); }
                        if let Some(task) = voice_task.take() { task.abort(); }
                    }
                    fwd.send(Event::VoiceState { guild, channel, user, session, self_mute, self_deaf, self_stream, local });
                }
                GatewayEvent::VoiceServer { guild, token, endpoint } => {
                    if endpoint.as_deref().is_none_or(|endpoint| endpoint.trim().is_empty()) {
                        if pairer.clear_server(guild.as_deref()) {
                            parent_info = None;
                            if let Some((_, task)) = stream_broadcast.take() { task.abort(); }
                            if let Some((_, task)) = stream_watch.take() { task.abort(); }
                            if let Some(cancel) = cancel_tx.take() { let _ = cancel.send(true); }
                            if let Some(task) = voice_task.take() { task.abort(); }
                            voice_status(voice::VoiceStatus::Connecting);
                        }
                    } else if let Some(info) = pairer.server(guild.clone(), token.clone(), endpoint.clone()) {
                        parent_info = Some(info.clone());
                        if let Some((_, task)) = stream_broadcast.take() { task.abort(); }
                        if let Some((_, task)) = stream_watch.take() { task.abort(); }
                        if let Some(cancel) = cancel_tx.take() { let _ = cancel.send(true); }
                        if let Some(task) = voice_task.take() { task.abort(); }
                        let (tx, rx) = tokio::sync::watch::channel(false);
                        voice_task = Some(tokio::spawn(voice::transport::run(info.clone(), rx, audio_control_rx.clone(), voice_status.clone())));
                        cancel_tx = Some(tx);
                        activate_stream_data(&stream_data, &wanted_stream, &requested_broadcast, &info, &mut stream_watch, &mut stream_broadcast, &fwd, &gw_commands, &voice_api);
                    }
                    fwd.send(Event::VoiceServer { guild, token, endpoint });
                }
                GatewayEvent::StreamCreateRequested { guild, channel } => {
                    requested_broadcast = Some((guild, channel.clone()));
                    stream_data.retain(|key, _| !(key.rsplit(':').next() == Some(user_id.as_str()) && key.rsplit(':').nth(1) == Some(channel.as_str())));
                }
                GatewayEvent::StreamWatchRequested(key) => {
                    wanted_stream = Some(key.clone());
                    if let Some((_, task)) = stream_watch.take() { task.abort(); }
                    if let (Some(data), Some(parent)) = (stream_data.get(&key), parent_info.as_ref()) {
                        if let Some(watch) = launch_stream_watch(&key, data, parent, &fwd) { stream_watch = Some(watch); }
                    }
                }
                GatewayEvent::StreamDeleteRequested(key) => {
                    if stream_broadcast.as_ref().is_some_and(|(current, _)| current == &key) {
                        if let Some((_, task)) = stream_broadcast.take() { task.abort(); }
                    }
                    if wanted_stream.as_deref() == Some(&key) {
                        wanted_stream = None;
                        if let Some((_, task)) = stream_watch.take() { task.abort(); }
                    }
                    if requested_broadcast.as_ref().is_some_and(|(_, channel)| key.rsplit(':').next() == Some(user_id.as_str()) && key.rsplit(':').nth(1) == Some(channel.as_str())) {
                        requested_broadcast = None;
                    }
                }
                GatewayEvent::StreamCreate(stream) => {
                    if let Some(key) = voice::stream::StreamWatchData::key(&stream).map(str::to_owned) {
                        let data = stream_data.entry(key.clone()).or_default();
                        data.apply_create(stream.clone());
                        if wanted_stream.as_deref() == Some(&key) {
                            if let Some((_, task)) = stream_watch.take() { task.abort(); }
                            if let Some(parent) = parent_info.as_ref() {
                                if let Some(watch) = launch_stream_watch(&key, data, parent, &fwd) { stream_watch = Some(watch); }
                            }
                        }
                        if let Some(parent) = parent_info.as_ref() {
                            replace_stream_broadcast(&key, data, parent, &requested_broadcast, &mut stream_broadcast, &fwd, &gw_commands, &voice_api);
                        }
                    }
                    fwd.send(Event::StreamCreate(stream));
                }
                GatewayEvent::StreamUpdate(stream) => fwd.send(Event::StreamUpdate(stream)),
                GatewayEvent::StreamServerUpdate(stream) => {
                    if std::env::var_os("RUNECORD_DEBUG").is_some() {
                        eprintln!("screen-share: STREAM_SERVER_UPDATE received stream_key={}", stream["stream_key"].as_str().unwrap_or("<missing>"));
                    }
                    if let Some(key) = voice::stream::StreamWatchData::key(&stream).map(str::to_owned) {
                        let data = stream_data.entry(key.clone()).or_default();
                        data.apply_server(stream.clone());
                        if wanted_stream.as_deref() == Some(&key) {
                            if let Some((_, task)) = stream_watch.take() { task.abort(); }
                            if let Some(parent) = parent_info.as_ref() {
                                if let Some(watch) = launch_stream_watch(&key, data, parent, &fwd) { stream_watch = Some(watch); }
                            }
                        }
                        if let Some(parent) = parent_info.as_ref() {
                            replace_stream_broadcast(&key, data, parent, &requested_broadcast, &mut stream_broadcast, &fwd, &gw_commands, &voice_api);
                        }
                    }
                    fwd.send(Event::StreamServerUpdate(stream));
                }
                GatewayEvent::StreamDelete(stream) => {
                    if let Some(key) = voice::stream::StreamWatchData::key(&stream) {
                        stream_data.remove(key);
                        if wanted_stream.as_deref() == Some(key) {
                            wanted_stream = None;
                            if let Some((_, task)) = stream_watch.take() { task.abort(); }
                        }
                        if stream_broadcast.as_ref().is_some_and(|(current, _)| current == key) {
                            if let Some((_, task)) = stream_broadcast.take() { task.abort(); }
                        }
                        if requested_broadcast.as_ref().is_some_and(|(_, channel)| key.rsplit(':').next() == Some(user_id.as_str()) && key.rsplit(':').nth(1) == Some(channel.as_str())) {
                            requested_broadcast = None;
                        }
                    }
                    fwd.send(Event::StreamDelete(stream));
                }
                GatewayEvent::StreamWatchCancelled(key) => {
                    if wanted_stream.as_deref() == Some(&key) {
                        wanted_stream = None;
                        if let Some((_, task)) = stream_watch.take() { task.abort(); }
                    }
                }
                GatewayEvent::Connected => {
                    gateway_debug("online");
                    fwd.send(Event::Online(true));
                }
                GatewayEvent::Ready(ready) => {
                    let gateway::Ready { private_channels, dms_complete, read_states, guild_channels, guilds, friends } = ready;
                    // What READY left out is asked for on the side; events keep flowing meanwhile.
                    let (rest, rest_out) = (voice_api.clone(), fwd.clone());
                    let (no_guilds, no_friends) = (guilds.is_none(), friends.is_none());
                    if no_guilds || no_friends || !dms_complete {
                        tokio::spawn(async move {
                            if no_guilds {
                                match rest.guilds().await {
                                    Ok(g) => rest_out.send(Event::Guilds(g)),
                                    Err(e) => report(&rest_out, e),
                                }
                            }
                            if !dms_complete {
                                match rest.dm_channels().await {
                                    Ok(c) => rest_out.send(Event::Dms(c)),
                                    Err(e) => report(&rest_out, e),
                                }
                            }
                            if no_friends {
                                match rest.relationships().await {
                                    Ok(r) => rest_out.send(Event::Friends(None, r)),
                                    Err(e) => rest_out.send(Event::FriendsFailed(None, e.to_string())),
                                }
                            }
                        });
                    }
                    if let Some(guilds) = guilds {
                        fwd.send(Event::Guilds(guilds));
                    }
                    if dms_complete {
                        fwd.send(Event::Dms(private_channels.clone()));
                    }
                    if let Some(friends) = friends {
                        fwd.send(Event::Friends(None, friends));
                    }
                    fwd.send(Event::Ready { private_channels, read_states, guild_channels })
                }
                GatewayEvent::GuildChannelUpsert { guild, channel } => fwd.send(Event::GuildChannelUpsert { guild, channel }),
                GatewayEvent::GuildChannelDelete { guild, id } => fwd.send(Event::GuildChannelDelete { guild, id }),
                GatewayEvent::Disconnected(why) => {
                    gateway_debug(&format!("disconnected: {why}"));
                    // A call goes on: it has its own connection, and this one usually resumes.
                    fwd.send(Event::Online(false));
                }
                GatewayEvent::MessageCreate(m) => fwd.send(Event::Message(*m)),
                GatewayEvent::MessageUpdate {
                    channel,
                    id,
                    content,
                    edited,
                    pinned,
                    embeds,
                    flags,
                    attachments,
                } => fwd.send(Event::MessageUpdate {
                    channel,
                    id,
                    content,
                    edited,
                    pinned,
                    embeds,
                    flags,
                    attachments,
                }),
                GatewayEvent::Interaction(update) => fwd.send(Event::Interaction(update)),
                GatewayEvent::CommandIndexStale { guild } => {
                    fwd.send(Event::CommandIndexStale(guild))
                }
                GatewayEvent::GuildFolders(folders) => fwd.send(Event::GuildFolders(folders)),
                GatewayEvent::Guild(update) => fwd.send(Event::Guild(update)),
                GatewayEvent::PinsChanged { channel } => fwd.send(Event::PinsChanged(channel)),
                GatewayEvent::MessageDelete { channel, id } => fwd.send(Event::MessageDelete { channel, id }),
                GatewayEvent::DmChannelCreate(channel) => fwd.send(Event::DmChannelUpsert(channel)),
                GatewayEvent::DmChannelDelete { id } => fwd.send(Event::DmChannelDelete { id }),
                GatewayEvent::Typing { channel, user, name } => fwd.send(Event::Typing { channel, user, name }),
                GatewayEvent::Reaction { channel, message, emoji, user, add, burst } => fwd.send(Event::Reaction { channel, message, emoji, user, add, burst }),
                GatewayEvent::Members { guild, items } => {
                    gateway_debug("members received");
                    fwd.send(Event::Members { guild, items });
                }
                GatewayEvent::RelationshipAdd(r) => fwd.send(Event::RelationshipAdd(r)),
                GatewayEvent::RelationshipUpdate(r) => fwd.send(Event::RelationshipUpdate(r)),
                GatewayEvent::RelationshipRemove(id) => fwd.send(Event::RelationshipRemove(id)),
                GatewayEvent::ThreadCreate(thread) => fwd.send(Event::ThreadCreate(thread)),
                GatewayEvent::ThreadUpdate(thread) => fwd.send(Event::ThreadUpdate(thread)),
                GatewayEvent::ThreadDelete { id, parent } => fwd.send(Event::ThreadDelete { id, parent }),
                GatewayEvent::ThreadListSync { guild, channel_ids, threads } => fwd.send(Event::ThreadListSync { guild, channel_ids, threads }),
                GatewayEvent::AuthFailed(why) => {
                    gateway_debug(&format!("rejected the token: {why}"));
                    fwd.send(Event::LoggedOut);
                }
            }
        }
        // The session was replaced (Ctrl+R) or ended: nothing of its call may outlive it.
        if let Some(cancel) = cancel_tx { let _ = cancel.send(true); }
        if let Some(task) = voice_task { task.abort(); }
        if let Some((_, task)) = stream_watch { task.abort(); }
        if let Some((_, task)) = stream_broadcast { task.abort(); }
    });
}

fn launch_stream_watch(
    key: &str,
    data: &voice::stream::StreamWatchData,
    parent: &voice::VoiceConnectionInfo,
    out: &Out,
) -> Option<(String, tokio::task::JoinHandle<Result<(), String>>)> {
    if !data.ready() || !voice::stream::stream_key_matches_parent(key, parent) { return None; }
    let owner_id = key.rsplit(':').next()?.parse().ok()?;
    let create = data.create.clone()?;
    let server = data.server.clone()?;
    let stream_key = key.to_owned();
    let notify_key = stream_key.clone();
    let out = out.clone();
    let parent = parent.clone();
    let task = tokio::spawn(async move {
        let result = voice::stream::watch(parent, create, server, owner_id).await;
        out.send(Event::StreamWatchEnded { stream_key: notify_key, error: result.as_ref().err().cloned() });
        result
    });
    Some((stream_key, task))
}

fn replace_stream_broadcast(
    key: &str,
    data: &voice::stream::StreamWatchData,
    parent: &voice::VoiceConnectionInfo,
    requested: &Option<(String, String)>,
    active: &mut Option<(String, tokio::task::JoinHandle<Result<(), String>>)>,
    out: &Out,
    gateway: &WeakUnboundedSender<GwCmd>,
    api: &Api,
) {
    if active.as_ref().is_some_and(|(current, task)| current == key && !task.is_finished()) { return; }
    let Some((guild, channel)) = requested else { return };
    if !data.ready() || !voice::stream::stream_key_matches_parent(key, parent) || key.rsplit(':').next() != Some(parent.user_id.as_str()) { return; }
    if parent.guild_id.as_deref() != Some(guild.as_str()) || parent.channel_id != *channel { return; }
    let (Some(create), Some(server)) = (data.create.clone(), data.server.clone()) else { return };
    if let Some((_, task)) = active.take() { task.abort(); }
    let parent = parent.clone();
    let key = key.to_owned();
    let out = out.clone();
    let gateway = gateway.clone();
    let cleanup_key = key.clone();
    let api = api.clone();
    let preview_out = out.clone();
    if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("screen-share: starting broadcast"); }
    let task = tokio::spawn(async move {
        let notify = std::sync::Arc::new(move |stream_key, bytes| {
            preview_out.send(Event::StreamPreview { stream_key, bytes: Some(bytes) });
        });
        let cfg = crate::config::get();
        let quality = voice::Quality { height: cfg.share_height, fps: cfg.share_fps };
        let result = voice::broadcast::broadcast(parent, create, server, api, cleanup_key.clone(), notify, quality, cfg.share_sound).await;
        if let Err(error) = &result {
            out.send(Event::Error(format!("Screen-share broadcast failed: {error}")));
            if let Some(gateway) = gateway.upgrade() {
                let _ = gateway.send(GwCmd::StreamDelete { stream_key: cleanup_key.clone() });
            }
        }
        result
    });
    *active = Some((key, task));
}
fn activate_stream_data(
    streams: &std::collections::HashMap<String, voice::stream::StreamWatchData>,
    wanted: &Option<String>,
    requested: &Option<(String, String)>,
    parent: &voice::VoiceConnectionInfo,
    watch: &mut Option<(String, tokio::task::JoinHandle<Result<(), String>>)>,
    broadcast: &mut Option<(String, tokio::task::JoinHandle<Result<(), String>>)>,
    out: &Out,
    gateway: &WeakUnboundedSender<GwCmd>,
    api: &Api,
) {
    if let Some(key) = wanted {
        if let Some(data) = streams.get(key) {
            if let Some((_, task)) = watch.take() { task.abort(); }
            if let Some(active) = launch_stream_watch(key, data, parent, out) { *watch = Some(active); }
        }
    }
    for (key, data) in streams {
        replace_stream_broadcast(key, data, parent, requested, broadcast, out, gateway, api);
    }
}


/// Bounds memory for files sent with `Cmd::Call`; Discord enforces its own lower limits.
const CALL_LIMITS: UploadLimits = UploadLimits {
    per_file_bytes: 500 << 20,
    total_bytes: 500 << 20,
};

async fn handle(api: Api, cmd: Cmd, out: Out) {
    match cmd {
        Cmd::Login(_)
        | Cmd::Reload
        | Cmd::Gateway(_)
        | Cmd::Members { .. }
        | Cmd::VoiceStateUpdate { .. }
        | Cmd::WatchStream { .. }
        | Cmd::StopWatching { .. }
        | Cmd::StartBroadcast { .. }
        | Cmd::StopBroadcast { .. }
        | Cmd::PasswordLogin { .. }
        | Cmd::Mfa { .. }
        | Cmd::QrLogin
        | Cmd::QrStop
        | Cmd::SecurityKey { .. }
        | Cmd::CancelSend { .. }
        | Cmd::Spotify { .. }
        | Cmd::SendSms { .. } => {}
        Cmd::SpotifyToken { id } => {
            let result = spotify_token(&api).await;
            out.send(Event::SpotifyToken { id, result });
        }
        Cmd::FetchGuildEmojis { guild } => {
            let result = api.guild_emojis(&guild).await.map_err(|e| e.to_string());
            out.send(Event::GuildEmojis { guild, result });
        }
        Cmd::LoadFriends { request } => match api.relationships().await {
            Ok(r) => out.send(Event::Friends(Some(request), r)),
            Err(e) => out.send(Event::FriendsFailed(Some(request), e.to_string())),
        },
        Cmd::Profile {
            user_id,
            guild_id,
            request,
        } => match api.profile(&user_id, guild_id.as_deref()).await {
            Ok(user) => out.send(Event::Profile {
                user_id,
                request,
                user,
            }),
            Err(e) => out.send(Event::ProfileFailed {
                user_id,
                request,
                error: e.to_string(),
            }),
        },
        Cmd::CreateDm { user_id } => match api.create_dm(&user_id).await {
            Ok(channel) => out.send(Event::DmCreated { user_id, channel }),
            Err(e) => out.send(Event::DmFailed {
                user_id,
                error: e.to_string(),
            }),
        },
        Cmd::CreateGroupDm { user_ids } => match api.create_group_dm(&user_ids).await {
            Ok(channel) => out.send(Event::GroupDmCreated(channel)),
            Err(e) => out.send(Event::GroupDmFailed(e.to_string())),
        },
        Cmd::AcceptFriendRequest { user_id } => match api.accept_friend_request(&user_id).await {
            Ok(()) => out.send(Event::FriendRequestAccepted(user_id)),
            Err(e) => out.send(Event::FriendRequestFailed {
                user_id,
                error: e.to_string(),
            }),
        },
        Cmd::DeclineFriendRequest { user_id } => match api.decline_friend_request(&user_id).await {
            Ok(()) => out.send(Event::FriendRequestDeclined(user_id)),
            Err(e) => out.send(Event::FriendRequestFailed {
                user_id,
                error: e.to_string(),
            }),
        },
        Cmd::OpenGuild(guild) => match api.guild_channels(&guild).await {
            Ok(channels) => out.send(Event::GuildChannels { guild, channels }),
            Err(e) => report(&out, e),
        },
        Cmd::OpenForum(forum) => match api.active_threads(&forum).await {
            Ok(threads) => out.send(Event::ForumThreads { forum, threads }),
            Err(e) => out.send(Event::ForumThreadsFailed {
                forum,
                error: e.to_string(),
            }),
        },
        Cmd::CreateForumPost {
            forum,
            title,
            content,
            tags,
            files,
            limits,
        } => {
            let parts = match files.is_empty() {
                true => Ok(Vec::new()),
                false => read_upload_files(files, limits.per_file_bytes, limits.total_bytes).await,
            };
            let created = match parts {
                Ok(parts) => api.create_forum_post(&forum, &title, &content, &tags, parts, limits).await,
                Err(e) => Err(e),
            };
            match created {
                Ok(thread) => out.send(Event::ForumPostCreated { forum, thread }),
                Err(e) => out.send(Event::ForumPostFailed {
                    forum,
                    error: e.to_string(),
                }),
            }
        }
        Cmd::OpenChannel(channel) => match api.messages(&channel, 50).await {
            Ok(messages) => out.send(Event::History { channel, messages }),
            Err(e) => out.send(Event::HistoryFailed { channel, error: e.to_string() }),
        },
        Cmd::Ack { channel, message } => match api.ack_message(&channel, &message).await {
            Ok(()) => out.send(Event::Acked { channel, message }),
            Err(e) => out.send(Event::AckFailed {
                channel,
                message,
                error: e.to_string(),
            }),
        },
        Cmd::AckBulk(reads) => match api.ack_bulk(&reads).await {
            Ok(()) => {
                for (channel, message) in reads {
                    out.send(Event::Acked { channel, message });
                }
            }
            Err(e) => {
                let error = e.to_string();
                for (channel, message) in reads {
                    out.send(Event::AckFailed {
                        channel,
                        message,
                        error: error.clone(),
                    });
                }
            }
        },
        Cmd::MarkUnread {
            channel,
            message,
            mentions,
        } => {
            if let Err(e) = api.mark_unread(&channel, &message, mentions).await {
                report(&out, e)
            }
        }
        Cmd::LoadOlder { channel, before } => {
            match api.messages_before(&channel, &before, OLDER_PAGE).await {
                Ok(messages) => {
                    let done = (messages.len() as u32) < OLDER_PAGE;
                    out.send(Event::Older {
                        channel,
                        messages,
                        done,
                    })
                }
                Err(e) => out.send(Event::OlderFailed {
                    channel,
                    error: e.to_string(),
                }),
            }
        }
        Cmd::InspectFiles {
            files,
            max_file_bytes,
        } => {
            let inspected = tokio::task::spawn_blocking(move || {
                files
                    .into_iter()
                    .map(|file| inspect_file(file, max_file_bytes))
                    .collect()
            })
            .await;
            match inspected {
                Ok(files) => out.send(Event::FilesInspected(files)),
                Err(e) => out.send(Event::Error(format!("Could not inspect attachments: {e}"))),
            }
        }
        Cmd::Search {
            target,
            params,
            request,
        } => {
            let results = api.search(&target, &params).await;
            match results {
                Ok(results) => out.send(Event::SearchResults {
                    target,
                    request,
                    total: results.total_results,
                    messages: results.into_messages(),
                }),
                Err(e) => out.send(Event::SearchFailed {
                    target,
                    request,
                    error: e.to_string(),
                }),
            }
        }
        Cmd::Pins { channel, request } => match api.pins(&channel).await {
            Ok(messages) => out.send(Event::Pins {
                channel,
                request,
                messages,
            }),
            Err(e) => out.send(Event::PinsFailed {
                channel,
                request,
                error: e.to_string(),
            }),
        },
        Cmd::SetPin {
            channel,
            message,
            pinned,
        } => match api.set_pin(&channel, &message, pinned).await {
            Ok(()) => out.send(Event::PinUpdated {
                channel,
                message,
                pinned,
            }),
            Err(e) => out.send(Event::Error(format!(
                "{} failed: {e}",
                if pinned { "Pin" } else { "Unpin" }
            ))),
        },
        Cmd::OpenAround {
            channel,
            message,
            request,
        } => match api.messages_around(&channel, &message, 50).await {
            Ok(messages) => out.send(Event::Around {
                channel,
                message,
                request,
                messages,
            }),
            Err(e) => out.send(Event::AroundFailed {
                channel,
                message,
                request,
                error: e.to_string(),
            }),
        },
        Cmd::EditMessage {
            channel,
            id,
            content,
            keep,
        } => match api.edit_message(&channel, &id, &content, keep.as_deref()).await {
            Ok(m) => out.send(Event::MessageUpdate {
                channel,
                id,
                content: Some(m.content),
                edited: m.edited_timestamp,
                pinned: m.pinned,
                // Link previews arrive over the gateway; this response can predate them.
                embeds: None,
                flags: None,
                attachments: keep.is_some().then_some(m.attachments),
            }),
            Err(e) => out.send(Event::Error(format!("Edit failed: {e}"))),
        },
        Cmd::CommandIndex(source) => {
            let result = api
                .command_index(&source)
                .await
                .map(slash::parse_index)
                .map_err(|e| e.to_string());
            out.send(Event::CommandIndex { source, result });
        }
        Cmd::GuildRoles(guild) => {
            let result = api.guild_roles(&guild).await.map_err(|e| e.to_string());
            out.send(Event::GuildRoles { guild, result });
        }
        Cmd::Interaction {
            payload,
            files,
            nonce,
            max_file_bytes,
            max_total_bytes,
        } => {
            let limits = UploadLimits {
                per_file_bytes: max_file_bytes,
                total_bytes: max_total_bytes,
            };
            let result = match read_upload_files(files, max_file_bytes, max_total_bytes).await {
                Ok(parts) => api.interact(&payload, parts, limits).await,
                Err(e) => Err(e),
            };
            // Success is reported over the gateway.
            if let Err(e) = result {
                out.send(Event::Interaction(InteractionUpdate::Failed {
                    id: None,
                    nonce: Some(nonce),
                    reason: e.to_string(),
                }));
            }
        }
        Cmd::DeleteMessage { channel, id } => match api.delete_message(&channel, &id).await {
            Ok(()) => out.send(Event::MessageDelete { channel, id }),
            Err(e) => out.send(Event::Error(format!("Delete failed: {e}"))),
        },
        Cmd::Typing { channel } => {
            let _ = api.typing(&channel).await;
        }
        Cmd::React {
            channel,
            message,
            emoji_key,
            add,
            burst,
        } => {
            if let Err(e) = api.set_reaction(&channel, &message, &emoji_key, add, burst).await {
                out.send(Event::Error(format!("Reaction failed: {e}")))
            }
        }
        Cmd::Download { id, url, path } => {
            let progress = |done, total| out.send(Event::Download { id, progress: Download::Progress { done, total } });
            let progress = match download(&url, &path, progress).await {
                Ok(()) => Download::Done(path),
                Err(e) => Download::Failed(e),
            };
            out.send(Event::Download { id, progress });
        }
        Cmd::FetchText { url } => {
            let bytes = if is_cdn(&url) { fetch_bytes(&url).await } else { None };
            let result = match bytes {
                Some(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
                None => Err("it couldn't be downloaded".to_owned()),
            };
            out.send(Event::Text { url, result });
        }
        Cmd::SendVoiceMessage { channel, pcm, reply_to, nonce } => {
            let encoded = tokio::task::spawn_blocking(move || recorder::encode(&pcm)).await;
            let result = match encoded {
                Ok(Ok(message)) => api.send_voice_message(&channel, message, reply_to.as_deref(), &nonce).await,
                Ok(Err(e)) => Err(ApiError::UploadLimit(e)),
                Err(e) => Err(ApiError::UploadLimit(e.to_string())),
            };
            match result {
                Ok(message) => out.send(Event::Sent { nonce, message }),
                Err(e) => send_failed(&out, &channel, nonce, &e),
            }
        }
        Cmd::Call { id, request } => {
            let files = request.files.clone();
            let result = match read_upload_files(files, CALL_LIMITS.per_file_bytes, CALL_LIMITS.total_bytes).await {
                Ok(parts) => api.call(&request, parts, CALL_LIMITS).await,
                Err(e) => Err(e),
            };
            if let Err(ApiError::MfaNeeded(mfa)) = result {
                return out.send(Event::MfaNeeded { id, request, mfa });
            }
            out.send(Event::Called { id, result: result.map(Sealed).map_err(Failure::from) });
        }
        Cmd::FetchImage { url } => {
            static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
            let bytes = if is_picture(&url) {
                let _slot = SLOTS.acquire().await;
                fetch_bytes(&url).await
            } else {
                None
            };
            out.send(Event::Image { url, bytes })
        }
        Cmd::PlaySound { id, volume } => {
            if let Some(bytes) = fetch_bytes(&format!("https://cdn.discordapp.com/soundboard-sounds/{id}")).await {
                voice::sounds::play_file(bytes.to_vec(), volume);
            }
        }
        Cmd::GifSearch(query) => {
            let result = api
                .gif_search(&query)
                .await
                .map(|results| gif::parse(&results))
                .map_err(|e| e.to_string());
            out.send(Event::Gifs { query, result });
        }
        Cmd::GifPreview(url) => {
            let bytes = if gif::is_preview_url(&url) {
                fetch_bytes(&url).await
            } else {
                None
            };
            out.send(Event::GifPreview { url, bytes })
        }
        Cmd::FetchStreamPreview { stream_key } => {
            let bytes = match api.stream_preview(&stream_key).await {
                Ok(Some(url)) if is_cdn(&url) => fetch_bytes(&url).await,
                Ok(None) => None,
                Ok(Some(url)) => {
                    eprintln!("stream preview on an unexpected host: {}", url.split('?').next().unwrap_or(""));
                    None
                }
                Err(error) => {
                    if std::env::var_os("RUNECORD_DEBUG").is_some() {
                        eprintln!("stream preview fetch failed: {error}");
                    }
                    None
                }
            };
            out.send(Event::StreamPreview { stream_key, bytes });
        }
        Cmd::Send {
            channel,
            content,
            nonce,
            reply_to,
            files,
            max_file_bytes,
            max_total_bytes,
            extra,
        } => {
            let result = if files.is_empty() {
                api.send_message(&channel, &content, &nonce, reply_to.as_deref(), &extra)
                    .await
            } else {
                match read_upload_files(files, max_file_bytes, max_total_bytes).await {
                    Ok(parts) => {
                        api.upload_message(
                            &channel,
                            &content,
                            &nonce,
                            reply_to.as_deref(),
                            &extra,
                            parts,
                            UploadLimits {
                                per_file_bytes: max_file_bytes,
                                total_bytes: max_total_bytes,
                            },
                        )
                        .await
                    }
                    Err(e) => Err(e),
                }
            };
            match result {
                Ok(message) => out.send(Event::Sent { nonce, message }),
                Err(e) => send_failed(&out, &channel, nonce, &e),
            }
        }
    }
}

pub(crate) fn content_type_for(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" => "text/plain",
        "json" => "application/json",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn inspect_file(file: FileRequest, max_file_bytes: u64) -> InspectedFile {
    use std::io::Read;
    let path = file.path;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let mut info = InspectedFile {
        id: file.id,
        name,
        size: None,
        content_type: content_type_for(&path).to_owned(),
        preview: None,
        error: None,
    };
    let metadata = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) => {
            info.error = Some(format!("Could not read file metadata: {e}"));
            return info;
        }
    };
    info.size = Some(metadata.len());
    // Pastes and drops can carry folders, and reading a pipe would never finish.
    if !metadata.is_file() {
        info.error = Some("Only files can be attached, not folders.".into());
        return info;
    }
    if metadata.len() > max_file_bytes {
        info.error = Some(format!(
            "File is larger than the {} MiB limit.",
            max_file_bytes.div_ceil(1024 * 1024)
        ));
        return info;
    }
    if info.content_type.starts_with("image/") {
        match std::fs::File::open(&path).and_then(|file| {
            let mut bytes = Vec::new();
            file.take(max_file_bytes.saturating_add(1))
                .read_to_end(&mut bytes)?;
            Ok(bytes)
        }) {
            Ok(bytes) if bytes.len() as u64 <= max_file_bytes => info.preview = Some(bytes.into()),
            Ok(_) => {
                info.error = Some(format!(
                    "File is larger than the {} MiB limit.",
                    max_file_bytes.div_ceil(1024 * 1024)
                ))
            }
            Err(e) => info.error = Some(format!("Could not read image preview: {e}")),
        }
    }
    info
}

async fn read_upload_files(
    files: Vec<UploadFile>,
    max_file_bytes: u64,
    max_total_bytes: u64,
) -> Result<Vec<crate::api::UploadPart>, ApiError> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut total = 0u64;
        let mut parts = Vec::with_capacity(files.len());
        for file in files {
            let size = match &file.source {
                FileSource::Path(path) => std::fs::metadata(path)
                    .map_err(|e| {
                        ApiError::UploadLimit(format!("{} could not be read: {e}", file.filename))
                    })?
                    .len(),
                FileSource::Memory(data) => data.len() as u64,
            };
            if size > max_file_bytes {
                return Err(ApiError::UploadLimit(format!(
                    "{} is larger than the {} MiB per-file limit.",
                    file.filename,
                    max_file_bytes.div_ceil(1024 * 1024)
                )));
            }
            total = total.checked_add(size).ok_or_else(|| {
                ApiError::UploadLimit("Combined attachment size overflowed.".into())
            })?;
            if total > max_total_bytes {
                return Err(ApiError::UploadLimit(format!(
                    "Attachments exceed the {} MiB combined limit.",
                    max_total_bytes.div_ceil(1024 * 1024)
                )));
            }
            let bytes = match &file.source {
                FileSource::Memory(data) => data.to_vec(),
                FileSource::Path(path) => {
                    let mut bytes = Vec::new();
                    std::fs::File::open(path)
                        .map_err(|e| {
                            ApiError::UploadLimit(format!(
                                "{} could not be opened: {e}",
                                file.filename
                            ))
                        })?
                        .take(max_file_bytes.saturating_add(1))
                        .read_to_end(&mut bytes)
                        .map_err(|e| {
                            ApiError::UploadLimit(format!(
                                "{} could not be read: {e}",
                                file.filename
                            ))
                        })?;
                    if bytes.len() as u64 > max_file_bytes {
                        return Err(ApiError::UploadLimit(format!(
                            "{} grew beyond the {} MiB per-file limit.",
                            file.filename,
                            max_file_bytes.div_ceil(1024 * 1024)
                        )));
                    }
                    bytes
                }
            };
            parts.push(crate::api::UploadPart {
                filename: file.filename,
                content_type: file.content_type,
                bytes,
            });
        }
        Ok(parts)
    })
    .await
    .map_err(|e| ApiError::Net(format!("file reader failed: {e}")))?
}

/// Discord's CDN, and the album pictures Spotify activities name.
fn is_picture(url: &str) -> bool {
    is_cdn(url) || spotify::is_art(url)
}

/// Only Discord's own CDN hosts are fetched, over https.
pub fn is_cdn(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.contains(['@', ':'])
        && matches!(
            host,
            "cdn.discordapp.com"
                | "media.discordapp.net"
                | "images-ext-1.discordapp.net"
                | "images-ext-2.discordapp.net"
        )
}

const MAX_IMAGE_BYTES: usize = 12 * 1024 * 1024;

/// Plain GET (no credentials) with a size cap. None on any failure.
/// Streams a file to a temporary one beside `path`, then puts it in place, so a failed download
/// never leaves half a file there.
async fn download(url: &str, path: &std::path::Path, progress: impl Fn(u64, Option<u64>)) -> Result<(), String> {
    use std::io::Write;
    if !is_cdn(url) {
        return Err("only files on Discord's servers can be saved".into());
    }
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = http.get(url).send().await.map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("the server answered {}", response.status()));
    }
    let total = response.content_length();
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".part");
    let part = path.with_file_name(name);
    let mut file = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let written = async {
        let (mut done, mut told) = (0u64, 0u64);
        while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url().to_string())? {
            file.write_all(&chunk).map_err(|e| e.to_string())?;
            done += chunk.len() as u64;
            // A few updates per file, not one per packet.
            if done - told >= total.map_or(1 << 20, |t| (t / 20).max(1 << 18)) {
                told = done;
                progress(done, total);
            }
        }
        file.flush().map_err(|e| e.to_string())
    }
    .await;
    drop(file);
    let placed = written.and_then(|()| std::fs::rename(&part, path).map_err(|e| e.to_string()));
    if placed.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    placed
}

pub async fn fetch_bytes(url: &str) -> Option<Arc<[u8]>> {
    use crate::image_cache;
    let cached = image_cache::cacheable(url).then(image_cache::directory).flatten();
    if let Some(dir) = cached.clone() {
        let url = url.to_owned();
        if let Ok(Some(bytes)) = tokio::task::spawn_blocking(move || image_cache::read(&dir, &url)).await {
            return Some(bytes.into());
        }
    }
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let http = HTTP.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client")
    });
    let host_path = url.split('?').next().unwrap_or("");
    let resp = match http.get(url).send().await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("image fetch failed: {host_path}: {e}");
            return None;
        }
    };
    if !resp.status().is_success() {
        eprintln!("image fetch {}: {host_path}", resp.status());
        return None;
    }
    let mut resp = resp;
    if resp
        .content_length()
        .is_some_and(|n| n as usize > MAX_IMAGE_BYTES)
    {
        return None;
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_IMAGE_BYTES {
            return None;
        }
    }
    let bytes: Arc<[u8]> = buf.into();
    if let Some(dir) = cached {
        let (url, data) = (url.to_owned(), bytes.clone());
        tokio::task::spawn_blocking(move || image_cache::write(&dir, &url, &data));
    }
    Some(bytes)
}

/// Connection changes with the local time, printed when `RUNECORD_DEBUG` is set.
fn gateway_debug(what: &str) {
    if std::env::var_os("RUNECORD_DEBUG").is_some() {
        eprintln!("{} gateway {what}", chrono::Local::now().format("%H:%M:%S"));
    }
}
