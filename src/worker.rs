//! Background side: a tokio runtime on its own thread. The UI sends `Cmd`s in and drains `Event`s
//! out; every event wakes the UI so an idle window draws nothing.

use crate::api::{Api, ApiError, LoginStep};
use crate::gateway::{self, GatewayEvent, GwCmd};
use crate::model::{Channel, Guild, MemberItem, Message, User};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

const OLDER_PAGE: u32 = 50;

pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub enum Cmd {
    Login(String),
    PasswordLogin { email: String, password: String },
    /// `kind` is "totp" or "sms".
    Mfa { kind: String, ticket: String, code: String },
    SendSms { ticket: String },
    OpenGuild(String),
    OpenChannel(String),
    /// Watch a guild's member list (via one of its channels).
    Members { guild: String, channel: String },
    /// Fetch a page of messages older than `before`.
    LoadOlder { channel: String, before: String },
    /// Search a guild's messages for an explicit query.
    Search { guild: String, query: String, request: u64 },
    /// Fetch the pinned messages for a channel.
    Pins { channel: String, request: u64 },
    /// Load history around a search result or pinned message.
    OpenAround { channel: String, message: String, request: u64 },
    Send { channel: String, content: String, nonce: String, reply_to: Option<String> },
    EditMessage { channel: String, id: String, content: String },
    DeleteMessage { channel: String, id: String },
    /// Add or remove our reaction; the gateway echoes the change back.
    /// We are typing in `channel`.
    Typing { channel: String },
    React { channel: String, message: String, emoji_key: String, add: bool },
    /// Download an avatar or attachment image from Discord's CDN.
    FetchImage { url: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    LoggedIn { user: User, token: String },
    LoginFailed(String),
    /// Email/password were right but a second factor is needed.
    MfaRequired { ticket: String, totp: bool, sms: bool },
    SmsSent,
    /// The gateway said the stored token is no longer valid.
    LoggedOut,
    Guilds(Vec<Guild>),
    Dms(Vec<Channel>),
    GuildChannels { guild: String, channels: Vec<Channel> },
    History { channel: String, messages: Vec<Message> },
    /// An older page; `done` means there is nothing earlier.
    Older { channel: String, messages: Vec<Message>, done: bool },
    SearchResults { guild: String, request: u64, messages: Vec<Message> },
    SearchFailed { guild: String, request: u64, error: String },
    Pins { channel: String, request: u64, messages: Vec<Message> },
    PinsFailed { channel: String, request: u64, error: String },
    Around { channel: String, message: String, request: u64, messages: Vec<Message> },
    AroundFailed { channel: String, message: String, request: u64, error: String },
    Message(Message),
    Members { guild: String, items: Vec<MemberItem> },
    SendFailed { nonce: String, error: String },
    Sent { nonce: String, message: Message },
    MessageUpdate { channel: String, id: String, content: Option<String>, edited: Option<String> },
    MessageDelete { channel: String, id: String },
    Reaction { channel: String, message: String, emoji: crate::model::Emoji, user: String, add: bool },
    Typing { channel: String, user: String, name: Option<String> },
    Online(bool),
    /// Raw bytes of an image, or None when it could not be fetched.
    Image { url: String, bytes: Option<Arc<[u8]>> },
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

/// Spawns the worker. `api_base` and `gateway_url` are injectable for tests.
pub fn start(wake: Waker, api_base: String, gateway_url: String) -> Handle {
    let (cmd_tx, mut cmd_rx) = unbounded_channel::<Cmd>();
    let (ev_tx, ev_rx) = channel::<Event>();
    let out = Out { tx: ev_tx, wake };
    let self_tx = cmd_tx.clone();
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
                        let now = crate::config::mtime();
                        if now != seen {
                            seen = now;
                            watch.send(Event::ConfigChanged);
                        }
                    }
                });
                let mut api: Option<Api> = None;
                let mut gw: Option<tokio::sync::mpsc::UnboundedSender<GwCmd>> = None;
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        Cmd::Login(token) => {
                            let a = Api::new(api_base.clone(), token.trim());
                            api = Some(a.clone());
                            let (gw_tx, gw_rx) = unbounded_channel();
                            gw = Some(gw_tx);
                            tokio::spawn(login(a, gateway_url.clone(), out.clone(), gw_rx));
                        }
                        Cmd::PasswordLogin { email, password } => {
                            let (a, out, back) = (Api::new(api_base.clone(), ""), out.clone(), self_tx.clone());
                            tokio::spawn(async move {
                                match a.password_login(email.trim(), &password).await {
                                    Ok(LoginStep::Token(t)) => {
                                        let _ = back.send(Cmd::Login(t));
                                    }
                                    Ok(LoginStep::Mfa { ticket, totp, sms }) => {
                                        out.send(Event::MfaRequired { ticket, totp, sms })
                                    }
                                    Err(e) => out.send(Event::LoginFailed(e.to_string())),
                                }
                            });
                        }
                        Cmd::Mfa { kind, ticket, code } => {
                            let (a, out, back) = (Api::new(api_base.clone(), ""), out.clone(), self_tx.clone());
                            tokio::spawn(async move {
                                match a.mfa_login(&kind, &ticket, code.trim()).await {
                                    Ok(t) => {
                                        let _ = back.send(Cmd::Login(t));
                                    }
                                    Err(e) => out.send(Event::LoginFailed(e.to_string())),
                                }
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
                                let _ = g.send(GwCmd::SubscribeMembers { guild, channel });
                            }
                        }
                        other => {
                            let Some(a) = api.clone() else { continue };
                            tokio::spawn(handle(a, other, out.clone()));
                        }
                    }
                }
            });
        })
        .expect("spawn worker thread");
    Handle { cmds: cmd_tx, events: ev_rx }
}

fn report(out: &Out, e: ApiError) {
    out.send(Event::Error(e.to_string()));
}

async fn login(api: Api, gateway_url: String, out: Out, gw_cmds: tokio::sync::mpsc::UnboundedReceiver<GwCmd>) {
    let user = match api.me().await {
        Ok(u) => u,
        Err(ApiError::Unauthorized) => return out.send(Event::LoginFailed("Discord rejected that token.".into())),
        Err(e) => return out.send(Event::LoginFailed(e.to_string())),
    };
    out.send(Event::LoggedIn { user, token: api.token().to_owned() });

    let (gw_tx, mut gw_rx) = unbounded_channel();
    tokio::spawn(gateway::run(api.token().to_owned(), gateway_url, gw_tx, gw_cmds));
    let fwd = out.clone();
    tokio::spawn(async move {
        while let Some(ev) = gw_rx.recv().await {
            match ev {
                GatewayEvent::Connected => fwd.send(Event::Online(true)),
                GatewayEvent::Disconnected(why) => {
                    if std::env::var_os("RUNECORD_DEBUG").is_some() {
                        eprintln!("gateway disconnected: {why}");
                    }
                    fwd.send(Event::Online(false))
                }
                GatewayEvent::MessageCreate(m) => fwd.send(Event::Message(m)),
                GatewayEvent::MessageUpdate { channel, id, content, edited } => fwd.send(Event::MessageUpdate { channel, id, content, edited }),
                GatewayEvent::MessageDelete { channel, id } => fwd.send(Event::MessageDelete { channel, id }),
                GatewayEvent::Typing { channel, user, name } => fwd.send(Event::Typing { channel, user, name }),
                GatewayEvent::Reaction { channel, message, emoji, user, add } => fwd.send(Event::Reaction { channel, message, emoji, user, add }),
                GatewayEvent::Members { guild, items } => fwd.send(Event::Members { guild, items }),
                GatewayEvent::AuthFailed => fwd.send(Event::LoggedOut),
            }
        }
    });

    match api.guilds().await {
        Ok(g) => out.send(Event::Guilds(g)),
        Err(e) => report(&out, e),
    }
    match api.dm_channels().await {
        Ok(c) => out.send(Event::Dms(c)),
        Err(e) => report(&out, e),
    }
}

async fn handle(api: Api, cmd: Cmd, out: Out) {
    match cmd {
        Cmd::Login(_) | Cmd::Members { .. } | Cmd::PasswordLogin { .. } | Cmd::Mfa { .. } | Cmd::SendSms { .. } => {}
        Cmd::OpenGuild(guild) => match api.guild_channels(&guild).await {
            Ok(channels) => out.send(Event::GuildChannels { guild, channels }),
            Err(e) => report(&out, e),
        },
        Cmd::OpenChannel(channel) => match api.messages(&channel, 50).await {
            Ok(messages) => out.send(Event::History { channel, messages }),
            Err(e) => report(&out, e),
        },
        Cmd::LoadOlder { channel, before } => match api.messages_before(&channel, &before, OLDER_PAGE).await {
            Ok(messages) => {
                let done = (messages.len() as u32) < OLDER_PAGE;
                out.send(Event::Older { channel, messages, done })
            }
            Err(e) => report(&out, e),
        },
        Cmd::Search { guild, query, request } => match api.search_messages(&guild, &query).await {
            Ok(results) => out.send(Event::SearchResults { guild, request, messages: results.into_messages() }),
            Err(e) => out.send(Event::SearchFailed { guild, request, error: e.to_string() }),
        },
        Cmd::Pins { channel, request } => match api.pins(&channel).await {
            Ok(messages) => out.send(Event::Pins { channel, request, messages }),
            Err(e) => out.send(Event::PinsFailed { channel, request, error: e.to_string() }),
        },
        Cmd::OpenAround { channel, message, request } => match api.messages_around(&channel, &message, 50).await {
            Ok(messages) => out.send(Event::Around { channel, message, request, messages }),
            Err(e) => out.send(Event::AroundFailed { channel, message, request, error: e.to_string() }),
        },
        Cmd::EditMessage { channel, id, content } => match api.edit_message(&channel, &id, &content).await {
            Ok(m) => out.send(Event::MessageUpdate { channel, id, content: Some(m.content), edited: m.edited_timestamp }),
            Err(e) => out.send(Event::Error(format!("Edit failed: {e}"))),
        },
        Cmd::DeleteMessage { channel, id } => match api.delete_message(&channel, &id).await {
            Ok(()) => out.send(Event::MessageDelete { channel, id }),
            Err(e) => out.send(Event::Error(format!("Delete failed: {e}"))),
        },
        Cmd::Typing { channel } => {
            let _ = api.typing(&channel).await;
        }
        Cmd::React { channel, message, emoji_key, add } => {
            if let Err(e) = api.set_reaction(&channel, &message, &emoji_key, add).await {
                out.send(Event::Error(format!("Reaction failed: {e}")))
            }
        }
        Cmd::FetchImage { url } => {
            let bytes = if is_cdn(&url) { fetch_bytes(&url).await } else { None };
            out.send(Event::Image { url, bytes })
        }
        Cmd::Send { channel, content, nonce, reply_to } => match api.send_message(&channel, &content, &nonce, reply_to.as_deref()).await {
            Ok(message) => out.send(Event::Sent { nonce, message }),
            Err(e) => out.send(Event::SendFailed { nonce, error: e.to_string() }),
        },
    }
}

/// Only Discord's own CDN hosts are fetched, over https.
pub fn is_cdn(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.contains(['@', ':']) && matches!(host, "cdn.discordapp.com" | "media.discordapp.net" | "images-ext-1.discordapp.net" | "images-ext-2.discordapp.net")
}

const MAX_IMAGE_BYTES: usize = 12 * 1024 * 1024;

/// Plain GET (no credentials) with a size cap. None on any failure.
pub async fn fetch_bytes(url: &str) -> Option<Arc<[u8]>> {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let http = HTTP.get_or_init(|| {
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).redirect(reqwest::redirect::Policy::none()).build().expect("http client")
    });
    let mut resp = http.get(url).send().await.ok()?.error_for_status().ok()?;
    if resp.content_length().is_some_and(|n| n as usize > MAX_IMAGE_BYTES) {
        return None;
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_IMAGE_BYTES {
            return None;
        }
    }
    Some(buf.into())
}
