//! UI state, event reduction and the Rune view.

mod account;
mod admin;
mod calls;
mod components;
mod composing;
mod content;
mod dialog;
mod guild;
mod icons;
mod media;
mod mfa;
mod menu;
mod message_toolbar;
pub mod notify;
pub mod people;
mod reactions;
mod reading;
mod local;
mod rest;
mod search;
mod servers;
mod settings_proto;
mod shortcuts;
mod slash;
mod theme;
mod threads;
mod video;
mod voice;

use crate::auth;
use crate::config::{Config, Mode, NotificationMode};
use theme::pal;
use crate::folders::{self, GuildFolder, RailItem};
use crate::guild::{GuildInfo, GuildUpdate, perm};
use crate::history::{self, Trail, Visit};
use crate::markdown;
use crate::model::{
    Channel, Embed, EmbedMedia, Emoji, ForumTag, Guild, MAX_GROUP_DM_RECIPIENTS, MemberItem,
    Message, Reaction, ReadState, Relationship, ThreadMetadata, User, fit_box, sidebar_order,
    snowflake_cmp,
};
use crate::slash::{IndexSource, parse_index};
use crate::i18n::{self, tf, tr};
use crate::worker::{self, Cmd, Event, FileRequest, FileSource, Handle, UploadFile, VoiceStatus};
pub use rest::Request;
pub use shortcuts::palette::{Switcher, Target};
use rune::TextStyle;
use rune::{
    AnimationControl, AppSpec, ClipboardContent, Color, Cx, El, FileDialogOptions, Image,
    ImageCache, ImageLimits, InlineImage, Key, KeyEvent, Link, Pixels, Player, PlayerState,
    ScrollSpec, SecretInput, Span, SurfaceFit, TextEdit, Tx, Waker, auto_grow, col, el, rich, row,
    secret_input, text, text_input,
};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

pub const DMS: &str = "@dms";
pub const FRIENDS: &str = "@friends";
/// Messages the open channel holds; only the ones near the screen are ever built.
const KEEP: usize = 10_000;
// Media previews and GIFs decoded in memory. Least recently shown go first, so the channels
// just left keep theirs; a burst of downloads between sweeps fits above the target.
const IMAGE_HIGH_WATER: usize = 512;
const IMAGE_TARGET: usize = 384;
const HISTORY_CHANNELS: usize = 16;
const BACKGROUND_KEEP: usize = 100;
const MAX_ANIMATED_GIF_FRAMES: usize = 300;
const GIF_DECODE_LIMITS: ImageLimits = ImageLimits::new()
    .with_max_side(2048)
    .with_max_pixels(4_000_000)
    .with_max_alloc(16 * 1024 * 1024)
    .with_max_encoded_bytes(12 * 1024 * 1024)
    .with_stream_animations_over(4 * 1024 * 1024);
/// Messages from one author this close together share a header.
const GROUP_MINUTES: i64 = 7;
/// Seconds live messages wait before they are acknowledged together.
const ACK_DELAY: f64 = 1.0;
/// Seconds a forum's post list is used again before it is fetched anew.
const FORUM_KEEP: f64 = 300.0;
#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum Screen {
    #[default]
    Login,
    Main,
    Settings,
}

#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum LoginMode {
    #[default]
    Email,
    Token,
}

/// An in-progress edit of one of our own messages.
#[derive(Default)]
pub struct Editing {
    pub id: String,
    pub edit: TextEdit,
    /// Attachments to take off when the edit is saved.
    pub removed: HashSet<String>,
}

/// An emoji picker anchored to one message (reacting), or to the message box (inserting).
#[derive(Default)]
pub struct EmojiPicker {
    pub message: Option<String>,
    pub query: TextEdit,
    all_tones: bool,
    /// Picking a super reaction.
    burst: bool,
}

/// The most one message carries, whatever the account.
const MOST_UPLOAD_MB: u32 = 500;

enum UploadCap {
    Account,
    Server,
    Config,
}

struct UploadCaps {
    file_mb: u32,
    total_mb: u32,
    /// Who sets the limit of one file.
    by: UploadCap,
}

impl UploadCaps {
    fn file_bytes(&self) -> u64 {
        u64::from(self.file_mb) << 20
    }

    fn total_bytes(&self) -> u64 {
        u64::from(self.total_mb) << 20
    }

    fn bytes(&self) -> crate::api::UploadLimits {
        crate::api::UploadLimits { per_file_bytes: self.file_bytes(), total_bytes: self.total_bytes() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelPanel {
    Search,
    Pins,
    ArchivedThreads,
}

/// A short-lived in-app alert mirrored to the OS notification center when enabled.
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingNotification {
    pub channel_id: String,
    pub guild_id: Option<String>,
    pub message_id: String,
    pub channel_name: String,
    pub author: String,
    pub preview: String,
    pub is_dm: bool,
    pub is_mention: bool,
    pub expires_at: f64,
    /// The account it's for, when that isn't the shown one: id and name.
    pub account: Option<(String, String)>,
}

/// The second-factor step after a correct email and password.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MfaPrompt {
    pub backup: bool,
    pub use_backup: bool,
    /// A security key's request.
    pub webauthn: Option<String>,
    pub ticket: String,
    pub totp: bool,
    pub sms: bool,
    pub use_sms: bool,
    pub sms_sent: bool,
}

pub struct PendingAttachment {
    pub id: u64,
    pub source: FileSource,
    pub name: String,
    pub size: Option<u64>,
    pub content_type: String,
    pub loading: bool,
    pub error: Option<String>,
    pub preview: Option<Image>,
}

struct UploadInProgress {
    nonce: String,
    /// The box as sent, so a successful upload only clears text that hasn't changed since.
    draft: String,
    reply_to: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub screen: Screen,
    pub login_mode: LoginMode,
    pub email: TextEdit,
    pub password: SecretInput,
    pub mfa: Option<MfaPrompt>,
    pub mfa_code: TextEdit,
    pub token_input: TextEdit,
    pub login_error: Option<String>,
    pub logging_in: bool,
    pub me: Option<User>,
    pub guilds: Vec<Guild>,
    /// Roles, our membership and ownership of each server.
    pub guild_info: HashMap<String, GuildInfo>,
    pub dms: Vec<Channel>,
    pub friends: Vec<Relationship>,
    pub friend_requests: Vec<Relationship>,
    pub pending_friend_updates: HashSet<String>,
    pub friends_loaded: bool,
    pub friends_loading: bool,
    pub friends_error: Option<String>,
    pub pending_dms: HashSet<String>,
    pub group_dm_selection: Vec<User>,
    pub group_dm_creating: bool,
    pub profile_user: Option<User>,
    pub profile_request: u64,
    pub profile_loading: bool,
    pub profile_error: Option<String>,
    pub channels: HashMap<String, Vec<Channel>>,
    /// Active posts keyed by their parent forum channel ID.
    pub threads: HashMap<String, Vec<Channel>>,
    /// Public archived threads keyed by their parent forum/text channel ID.
    pub archived_threads: HashMap<String, Vec<Channel>>,
    pub forum_loaded: HashSet<String>,
    pub forum_loading: HashSet<String>,
    archives: HashMap<String, threads::archive::Archive>,
    pub creating_post: bool,
    pub post_title: TextEdit,
    pub post_body: TextEdit,
    pub post_sending: bool,
    pub post_error: Option<String>,
    pub guild: Option<String>,
    pub channel: Option<String>,
    pub panel: Option<ChannelPanel>,
    pub search_query: TextEdit,
    pub search_results: Option<Vec<Message>>,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_request: u64,
    pub pins: Vec<Message>,
    pub pinned_messages: HashSet<(String, String)>,
    pub pins_loaded: bool,
    pub pins_loading: bool,
    pub pins_error: Option<String>,
    pub pins_request: u64,
    pub jump_request: u64,
    pub messages: HashMap<String, Vec<Message>>,
    pub draft: TextEdit,
    /// Slash commands typed into `draft`.
    pub slash: slash::Slash,
    /// Files selected for the next message.
    pub attachments: Vec<PendingAttachment>,
    pub next_attachment_id: u64,
    uploading: Option<UploadInProgress>,
    /// Channels that got a live message while not open.
    pub unread: HashSet<String>,
    /// Unread channels where at least one pending message mentions this account.
    pub mention_unread: HashSet<String>,
    /// Latest eligible in-app alert, cleared after a few seconds or when opened.
    pub notification: Option<IncomingNotification>,
    /// Mirrors the persisted local preference, and makes reducer behavior deterministic in tests.
    pub notification_mode: NotificationMode,
    /// OS notifications are disabled in reducer tests and headless scenes.
    pub system_notifications: bool,
    /// Last acknowledged message IDs from READY and successful ack requests.
    pub read_markers: HashMap<String, String>,
    /// Newest message IDs known from READY, channel metadata and messages.
    pub latest_message_ids: HashMap<String, String>,
    /// READY mention counts, cleared only after acknowledging the newest message.
    pub mention_counts: HashMap<String, u64>,
    /// Channels whose initial history request completed (including an empty history).
    pub history_loaded: HashSet<String>,
    /// Latest message IDs being acknowledged, one request at a time per channel.
    pub ack_pending: HashMap<String, String>,
    /// When the open channel's newest live message gets acknowledged, on the tick clock.
    ack_due: Option<f64>,
    /// Another window has the focus, or ours is closed: nothing counts as read.
    window_unfocused: bool,
    /// Server and channel the gateway session sends members and live events for.
    subscribed: Option<(String, String)>,
    /// A READY came in this session; the next one means events were missed.
    ready_seen: bool,
    /// The open channel, while its history is fetched again after missed events.
    stale_history: Option<String>,
    pub members: HashMap<String, Vec<MemberItem>>,
    /// Channels whose full history is loaded.
    pub exhausted: HashSet<String>,
    pub loading_older: bool,
    /// Active voice channel selected through the sidebar.
    pub voice_channel: Option<String>,
    pub voice_guild: Option<String>,
    pub voice_muted: bool,
    pub voice_deafened: bool,
    /// Media connection of `voice_channel`; `None` until the voice server is reached.
    pub voice_status: Option<VoiceStatus>,
    pub self_stream: bool,
    /// Users sharing their screen, according to their voice states.
    pub live: HashSet<String>,
    pub watching_stream: Option<String>,
    /// Stream thumbnails and when each was last fetched, keyed by the sharer's user ID.
    pub stream_previews: HashMap<String, Image>,
    stream_preview_requested_at: HashMap<String, f64>,
    /// Last observed voice sessions, keyed by user ID.
    pub voice_sessions: HashMap<String, (Option<String>, String, bool, bool)>,
    pub online: bool,
    pub notice: Option<String>,
    pub persist_token: bool,
    pub next_nonce: u64,
    pub worker: Option<Handle>,
    pub switcher: Option<Switcher>,
    /// Recent messages that mention us, newest first, as of the last time the palette opened.
    mentions: Vec<Message>,
    mentions_error: Option<String>,
    pub emoji_picker: Option<EmojiPicker>,
    pub guild_emojis: HashMap<String, Vec<Emoji>>,
    pub guild_emoji_errors: HashMap<String, String>,
    pub guild_emoji_requested: HashSet<String>,
    pub editing: Option<Editing>,
    /// When Backspace was last heard, to tell a held key from a press.
    last_backspace: Option<std::time::Instant>,
    /// Category ids collapsed in the sidebar.
    pub collapsed: HashSet<String>,
    /// Clock from `poll` (seconds), used to expire typing indicators.
    pub now: f64,
    /// channel -> (user id, display name, expires at)
    pub typing: HashMap<String, Vec<(String, String, f64)>>,
    pub typing_sent_at: f64,
    pub typing_sent_len: usize,
    /// Message id the next send replies to.
    pub replying: Option<String>,
    /// A delete waiting for its second click.
    pub confirm_delete: Option<String>,
    pub cache: Option<ImageCache>,
    /// Decoded avatars and media previews by URL.
    pub images: HashMap<String, Image>,
    /// Evictable downloaded images (media and GIFs) by when they were last wanted. Static
    /// avatars, icons and emoji are small and on nearly every screen, so they stay.
    image_seen: HashMap<String, u64>,
    image_clock: u64,
    /// First-frame-only image handles used if a GIF animation fails to decode.
    pub image_fallbacks: HashMap<String, Image>,
    /// Playback controls are per image view; Rune wakes the view at each frame boundary.
    pub animation_controls: HashMap<String, AnimationControl>,
    /// URLs already asked for (also covers failures, so they are not retried every frame).
    pub requested: HashSet<String>,
    /// Messages, servers and image addresses on screen. A row that left without saying so may
    /// linger; its images were asked for already.
    visible_messages: HashSet<String>,
    visible_guilds: HashSet<String>,
    visible_images: HashSet<String>,
    /// Players for embedded video and audio, by media-proxy URL. Dropping one stops it.
    players: HashMap<String, Player>,
    /// The message each playing GIF is in, by the GIF's URL.
    playing_gifs: HashMap<String, String>,
    /// How many `players` were playing at the last tick, to redraw when one ends.
    playing: usize,
    /// Set by the running app, never headless: players wake the UI.
    media_waker: Option<Waker>,
    /// The server list layout from the account's settings, and the folders expanded here.
    pub guild_folders: Vec<GuildFolder>,
    pub open_folders: HashSet<u64>,
    /// Visited channels, most recent first.
    pub recents: Vec<Visit>,
    /// Where `recents` persists; `None` in tests, headless scenes and mock runs.
    pub history_path: Option<PathBuf>,
    trail: Trail,
    /// Message the keyboard acts on (E, R, P…), entered with Shift+Tab from the message box.
    selected_message: Option<String>,
    /// Channel marked unread by hand; not acked again until reopened.
    manual_unread: Option<String>,
    /// Read marker of the open channel when it was opened unread: Shift+PageUp's target.
    unread_from: Option<String>,
    /// The message list shows a window around an older message rather than the newest.
    viewing_around: bool,
    /// The search panel is limited to the open channel (Ctrl+F).
    search_in_channel: bool,
    shortcuts_open: bool,
    content: content::Content,
    components: components::Components,
    reading: reading::Reading,
    composing: composing::Composing,
    media: media::Media,
    notify: notify::Notify,
    people: people::People,
    servers: servers::Servers,
    thread_tools: threads::Threads,
    admin: admin::Admin,
    account: account::AccountState,
    search: search::Search,
    reactions: reactions::Reactions,
    calls: rest::Calls,
    voice: voice::Voice,
    calling: calls::Calling,
    video: video::Video,
    /// Our camera is on.
    self_video: bool,
    mfa_confirm: mfa::Mfa,
    local: local::Local,
    local_store: local::Store,
    synced: settings_proto::Synced,
    /// A short confirmation and when it goes away.
    pub toast: Option<(String, f64)>,
    pub menu: Option<menu::Menu>,
    pub dialog: Option<dialog::Dialog>,
    pub pages: Vec<dialog::Page>,
    scratch: TextEdit,
    scratch_secret: SecretInput,
}

impl State {
    pub fn cmd(&self, cmd: Cmd) {
        if let Some(w) = &self.worker {
            let _ = w.cmds.send(cmd);
        }
    }

    pub fn login(&mut self, token: String) {
        let token = token.trim().to_owned();
        if token.is_empty() {
            return;
        }
        self.logging_in = true;
        self.login_error = None;
        self.cmd(Cmd::Login(token));
    }

    /// Submits whichever login form is showing.
    pub fn submit_login(&mut self) {
        if self.logging_in {
            return;
        }
        if let Some(m) = &self.mfa {
            let code = self.mfa_code.text.trim().to_owned();
            if code.is_empty() {
                return;
            }
            let kind = if m.use_backup { "backup" } else if m.use_sms { "sms" } else { "totp" }.to_owned();
            let ticket = m.ticket.clone();
            self.logging_in = true;
            self.login_error = None;
            self.cmd(Cmd::Mfa { kind, ticket, code });
            return;
        }
        match self.login_mode {
            LoginMode::Token => self.login(self.token_input.text.clone()),
            LoginMode::Email => {
                let email = self.email.text.trim().to_owned();
                let password = self.password.expose_secret(|p| p.to_owned());
                if email.is_empty() || password.is_empty() {
                    return;
                }
                self.logging_in = true;
                self.login_error = None;
                self.cmd(Cmd::PasswordLogin { email, password });
            }
        }
    }

    pub fn can_submit_login(&self) -> bool {
        if self.logging_in {
            return false;
        }
        if self.mfa.is_some() {
            return !self.mfa_code.text.trim().is_empty();
        }
        match self.login_mode {
            LoginMode::Token => !self.token_input.text.trim().is_empty(),
            LoginMode::Email => !self.email.text.trim().is_empty() && !self.password.is_empty(),
        }
    }

    pub fn open_guild(&mut self, id: &str) {
        self.close_panel();
        self.jump_request = self.jump_request.wrapping_add(1);
        self.guild = Some(id.to_owned());
        self.set_channel(None);
        self.players.clear();
        self.selected_message = None;
        if id != DMS && id != FRIENDS && !self.channels.contains_key(id) {
            self.cmd(Cmd::OpenGuild(id.to_owned()));
        }
        if id != DMS {
            self.request_guild_emojis(id);
        }
    }

    /// Opens a server (or DMs, or Friends) where you left it: on its last visited channel.
    pub fn visit_guild(&mut self, id: &str, tx: &mut Tx) {
        if self.guild.as_deref() == Some(id) && self.channel.is_some() {
            return;
        }
        self.open_guild(id);
        let last = self
            .recents
            .iter()
            .find(|v| v.guild == id && self.channel(&v.channel).is_some())
            .map(|v| v.channel.clone())
            .or_else(|| self.first_channel(id));
        if let Some(channel) = last {
            self.open_channel(&channel, tx);
        }
    }

    /// The channel a server opens on before any was visited there.
    fn first_channel(&self, guild: &str) -> Option<String> {
        if guild == DMS || guild == FRIENDS {
            return None;
        }
        self.navigable(guild, &HashSet::new()).into_iter().find(|c| !c.is_forum()).map(|c| c.id.clone())
    }

    fn request_guild_emojis(&mut self, guild: &str) {
        if self.guild_emojis.contains_key(guild)
            || !self.guild_emoji_requested.insert(guild.to_owned())
        {
            return;
        }
        self.guild_emoji_errors.remove(guild);
        self.cmd(Cmd::FetchGuildEmojis {
            guild: guild.to_owned(),
        });
    }

    pub fn retry_guild_emojis(&mut self, guild: &str) {
        self.guild_emoji_requested.remove(guild);
        self.request_guild_emojis(guild);
    }

    /// Whether `id` in the open channel is an application's reply that only we can see.
    fn is_ephemeral(&self, id: &str) -> bool {
        self.current_messages()
            .iter()
            .any(|m| m.id == id && m.is_ephemeral())
    }

    /// Removes an ephemeral reply, which exists only here.
    pub fn dismiss_message(&mut self, id: &str) {
        if let Some(list) = self.channel.as_ref().and_then(|c| self.messages.get_mut(c)) {
            list.retain(|m| m.id != id);
        }
    }

    pub fn toggle_emoji_picker(&mut self, message: &str, tx: &mut Tx) {
        if self.is_ephemeral(message) {
            return;
        }
        if self
            .emoji_picker
            .as_ref()
            .is_some_and(|p| p.message.as_deref() == Some(message))
        {
            self.close_emoji_picker(tx);
            return;
        }
        self.show_emoji_picker(Some(message.to_owned()), tx);
    }

    fn show_emoji_picker(&mut self, message: Option<String>, tx: &mut Tx) {
        self.emoji_picker = Some(EmojiPicker {
            message,
            ..EmojiPicker::default()
        });
        self.request_images();
        tx.focus_when_shown("emoji-picker-search", false);
    }

    pub fn close_emoji_picker(&mut self, tx: &mut Tx) {
        let Some(picker) = self.emoji_picker.take() else {
            return;
        };
        match picker.message {
            Some(message) => tx.focus(format!("reaction-picker-{message}"), false),
            None => tx.focus("composer", false),
        }
    }

    pub fn select_picker_emoji(&mut self, emoji: &Emoji, tx: &mut Tx) {
        let Some(picker) = self.emoji_picker.as_ref() else {
            return;
        };
        match picker.message.clone() {
            Some(message) if picker.burst => self.react(&message, emoji, true),
            Some(message) => self.toggle_reaction(&message, emoji),
            None => self.draft.insert(&emoji_markup(emoji)),
        }
        self.close_emoji_picker(tx);
    }

    /// Unicode defaults plus custom emoji available in this guild, or visible in this DM history.
    pub fn load_friends(&mut self) {
        if self.friends_loading {
            return;
        }
        self.friends_loading = true;
        self.friends_error = None;
        self.cmd(Cmd::LoadFriends);
    }

    pub fn open_dm_for(&mut self, user: &User, tx: &mut Tx) {
        if let Some(channel) = self
            .dms
            .iter()
            .find(|c| c.kind == 1 && c.recipients.iter().any(|u| u.id == user.id))
            .map(|c| c.id.clone())
        {
            self.guild = Some(DMS.into());
            self.open_channel(&channel, tx);
        } else if self.pending_dms.insert(user.id.clone()) {
            self.cmd(Cmd::CreateDm {
                user_id: user.id.clone(),
            });
        }
    }

    pub fn toggle_group_dm_member(&mut self, user: &User) {
        if self.group_dm_creating
            || user.id.is_empty()
            || self.me.as_ref().is_some_and(|me| me.id == user.id)
        {
            return;
        }
        if let Some(i) = self.group_dm_selection.iter().position(|u| u.id == user.id) {
            self.group_dm_selection.remove(i);
        } else if self.group_dm_selection.len() < MAX_GROUP_DM_RECIPIENTS {
            self.group_dm_selection.push(user.clone());
        }
    }

    pub fn create_group_dm(&mut self) {
        if self.group_dm_creating
            || !(2..=MAX_GROUP_DM_RECIPIENTS).contains(&self.group_dm_selection.len())
        {
            return;
        }
        self.group_dm_creating = true;
        self.cmd(Cmd::CreateGroupDm {
            user_ids: self
                .group_dm_selection
                .iter()
                .map(|u| u.id.clone())
                .collect(),
        });
    }

    pub fn respond_friend_request(&mut self, user_id: &str, accept: bool) {
        if user_id.is_empty() || !self.pending_friend_updates.insert(user_id.to_owned()) {
            return;
        }
        self.cmd(if accept {
            Cmd::AcceptFriendRequest {
                user_id: user_id.to_owned(),
            }
        } else {
            Cmd::DeclineFriendRequest {
                user_id: user_id.to_owned(),
            }
        });
    }

    pub fn show_profile(&mut self, user: User) {
        self.profile_user = Some(user.clone());
        self.profile_request = self.profile_request.wrapping_add(1);
        self.profile_loading = true;
        self.profile_error = None;
        let guild_id = self
            .guild
            .as_deref()
            .filter(|id| self.guilds.iter().any(|guild| guild.id == *id))
            .map(str::to_owned);
        self.cmd(Cmd::Profile {
            user_id: user.id,
            guild_id,
            request: self.profile_request,
        });
    }

    pub fn close_profile(&mut self) {
        self.profile_user = None;
        self.profile_loading = false;
        self.profile_error = None;
    }

    fn apply_relationship(&mut self, relationship: Relationship) {
        let id = relationship.friend_id().to_owned();
        if id.is_empty() {
            return;
        }
        self.note_other_relationship(&relationship);
        self.friend_requests.retain(|r| r.friend_id() != id);
        self.pending_friend_updates.remove(&id);
        if relationship.kind != 1 {
            self.group_dm_selection.retain(|user| user.id != id);
        }
        if relationship.kind == 3 {
            if let Some(existing) = self
                .friend_requests
                .iter_mut()
                .find(|r| r.friend_id() == id)
            {
                *existing = relationship;
            } else {
                self.friend_requests.push(relationship);
            }
        } else if relationship.kind == 1 {
            if let Some(user) = relationship.user {
                let relationship = Relationship {
                    user: Some(user),
                    ..relationship
                };
                if let Some(existing) = self.friends.iter_mut().find(|r| r.friend_id() == id) {
                    *existing = relationship;
                } else {
                    self.friends.push(relationship);
                }
            }
        } else {
            self.friends.retain(|r| r.friend_id() != id);
        }
        self.friends.sort_by_key(|r| {
            r.user
                .as_ref()
                .map(|u| u.display().to_lowercase())
                .unwrap_or_default()
        });
        self.friends_loaded = true;
    }

    /// Notes a live message in a channel that isn't open, unless it is our own.
    pub fn mark_unread(&mut self, m: &Message) -> bool {
        if m.is_ephemeral() {
            return false;
        }
        self.observe_latest(&m.channel_id, &m.id);
        let mine = self.me.as_ref().is_some_and(|u| u.id == m.author.id);
        let open =
            self.screen == Screen::Main && self.channel.as_deref() == Some(m.channel_id.as_str());
        if mine || open {
            return false;
        }
        if self
            .read_markers
            .get(&m.channel_id)
            .is_some_and(|read| !snowflake_cmp(&m.id, read).is_gt())
        {
            self.reconcile_unread(&m.channel_id);
            return false;
        }
        self.unread.insert(m.channel_id.clone());
        self.count_mention(m);
        if self.mentions_me(m) {
            self.mention_unread.insert(m.channel_id.clone());
        }
        true
    }

    fn remove_message(&mut self, channel: &str, id: &str) {
        if let Some(l) = self.messages.get_mut(channel) {
            l.retain(|m| m.id != id);
        }
        if self.editing.as_ref().is_some_and(|e| e.id == id) {
            self.editing = None;
        }
    }

    fn mentions_me(&self, m: &Message) -> bool {
        let guild = m.guild_id.as_deref().or_else(|| self.channel_guild(&m.channel_id));
        let settings = guild.and_then(|g| self.notify.settings.get(g));
        let role = |id: &String| {
            guild.and_then(|g| self.guild_info.get(g)).is_some_and(|info| info.my_roles.contains(id))
        };
        m.mention_everyone && !settings.is_some_and(|s| s.suppress_everyone)
            || self
                .me
                .as_ref()
                .is_some_and(|me| m.mentions.iter().any(|u| u.id == me.id))
            || !settings.is_some_and(|s| s.suppress_roles) && m.mention_roles.iter().any(role)
    }

    fn is_dm_message(&self, m: &Message) -> bool {
        if self.dms.iter().any(|c| c.id == m.channel_id) {
            return true;
        }
        if self
            .channels
            .values()
            .flatten()
            .any(|c| c.id == m.channel_id)
        {
            return false;
        }
        m.guild_id.is_none()
    }

    fn observe_latest(&mut self, channel: &str, message: &str) {
        let latest = self
            .latest_message_ids
            .entry(channel.to_owned())
            .or_default();
        if latest.is_empty() || snowflake_cmp(message, latest).is_gt() {
            *latest = message.to_owned();
        }
    }

    fn reconcile_unread(&mut self, channel: &str) {
        let newer = self
            .latest_message_ids
            .get(channel)
            .zip(self.read_markers.get(channel))
            .is_some_and(|(latest, read)| snowflake_cmp(latest, read).is_gt());
        let mentioned = self
            .mention_counts
            .get(channel)
            .is_some_and(|count| *count > 0);
        if mentioned || !newer {
            if mentioned {
                self.mention_unread.insert(channel.to_owned());
            } else {
                self.mention_unread.remove(channel);
            }
        }
        if newer || mentioned {
            self.unread.insert(channel.to_owned());
        } else {
            self.unread.remove(channel);
        }
    }

    fn seed_ready(&mut self, private_channels: Vec<Channel>, read_states: Vec<ReadState>) {
        let mut affected = HashSet::new();
        for channel in private_channels {
            if let Some(latest) = channel.last_message_id {
                self.observe_latest(&channel.id, &latest);
            }
            affected.insert(channel.id);
        }
        for read in read_states {
            if read.channel_id.is_empty() {
                continue;
            }
            if let Some(marker) = read.marker() {
                let current = self
                    .read_markers
                    .entry(read.channel_id.clone())
                    .or_default();
                if current.is_empty() || snowflake_cmp(marker, current).is_gt() {
                    *current = marker.to_owned();
                }
            }
            if let Some(count) = read.mention_count {
                self.mention_counts.insert(read.channel_id.clone(), count);
            }
            affected.insert(read.channel_id);
        }
        let guild_latest: Vec<(String, String)> = self
            .channels
            .values()
            .flatten()
            .filter_map(|channel| {
                channel
                    .last_message_id
                    .as_ref()
                    .map(|latest| (channel.id.clone(), latest.clone()))
            })
            .collect();
        for (channel, latest) in guild_latest {
            self.observe_latest(&channel, &latest);
            affected.insert(channel);
        }
        for id in affected {
            self.reconcile_unread(&id);
        }
    }

    fn observe_channels(&mut self, channels: &[Channel]) {
        for channel in channels {
            if let Some(latest) = channel.last_message_id.as_deref() {
                self.observe_latest(&channel.id, latest);
                self.reconcile_unread(&channel.id);
            }
        }
    }

    fn order_dms(&mut self) {
        self.dms.sort_by(|a, b| {
            match (a.last_message_id.as_deref(), b.last_message_id.as_deref()) {
                (Some(a_last), Some(b_last)) => snowflake_cmp(b_last, a_last),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => snowflake_cmp(&b.id, &a.id),
            }
        });
    }

    fn upsert_dm_channel(&mut self, mut channel: Channel) {
        if channel.id.is_empty() || !channel.is_dm() {
            return;
        }
        let id = channel.id.clone();
        if let Some(existing) = self.dms.iter_mut().find(|c| c.id == channel.id) {
            if channel.recipients.is_empty() {
                channel.recipients = existing.recipients.clone();
            }
            if channel.name.is_none() {
                channel.name = existing.name.clone();
            }
            if existing.last_message_id.as_deref().is_some_and(|old| {
                channel
                    .last_message_id
                    .as_deref()
                    .is_none_or(|new| snowflake_cmp(new, old).is_lt())
            }) {
                channel.last_message_id = existing.last_message_id.clone();
            }
            *existing = channel;
        } else {
            self.dms.push(channel);
        }
        if let Some(latest) = self
            .dms
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.last_message_id.as_deref())
        {
            let latest = latest.to_owned();
            self.observe_latest(&id, &latest);
            self.reconcile_unread(&id);
        }
        self.order_dms();
    }

    /// Applies a live server channel change to a server whose channels are loaded.
    fn upsert_guild_channel(&mut self, guild: &str, mut channel: Channel) {
        let Some(list) = self.channels.get_mut(guild) else {
            return;
        };
        match list.iter_mut().find(|c| c.id == channel.id) {
            Some(old) => {
                if channel.last_message_id.is_none() {
                    channel.last_message_id = old.last_message_id.take();
                }
                *old = channel;
            }
            None => list.push(channel),
        }
        list.sort_by_key(|c| c.position);
    }

    fn remove_dm_channel(&mut self, id: &str) {
        self.dms.retain(|channel| channel.id != id);
        self.forget_channel(id);
    }

    /// Drops the state of a deleted channel, closing it if it is open.
    fn forget_channel(&mut self, id: &str) {
        self.unread.remove(id);
        self.mention_unread.remove(id);
        self.read_markers.remove(id);
        self.latest_message_ids.remove(id);
        self.mention_counts.remove(id);
        self.typing.remove(id);
        if self.channel.as_deref() == Some(id) {
            self.set_channel(None);
            self.drop_draft(id);
            self.players.clear();
            self.editing = None;
            self.selected_message = None;
            self.pins.clear();
            self.pins_loaded = false;
            self.pins_error = None;
        }
    }

    fn note_dm_message(&mut self, channel: &str, message: &str) {
        if let Some(dm) = self.dms.iter_mut().find(|dm| dm.id == channel)
            && dm
                .last_message_id
                .as_deref()
                .is_none_or(|old| snowflake_cmp(message, old).is_gt())
        {
            dm.last_message_id = Some(message.to_owned());
        }
        self.order_dms();
    }

    fn channel_unread(&self, id: &str) -> bool {
        self.unread.contains(id) && self.channel.as_deref() != Some(id)
    }

    /// Marks the open channel read up to its newest message. One request at a time: the answer
    /// asks again for what came meanwhile.
    fn request_ack(&mut self, channel: &str) {
        self.send_ack(channel, false);
    }

    /// `overtake` sends a newer id while an older one is still on its way.
    fn send_ack(&mut self, channel: &str, overtake: bool) {
        if self.channel.as_deref() != Some(channel)
            || !self.history_loaded.contains(channel)
            || self.manual_unread.as_deref() == Some(channel)
            || self.window_unfocused
        {
            return;
        }
        let Some(message) = self
            .messages
            .get(channel)
            // Ephemeral replies aren't stored by Discord, so they can't be acknowledged.
            .and_then(|messages| messages.iter().rev().find(|m| !m.is_ephemeral()))
            .map(|m| m.id.clone())
        else {
            return;
        };
        let mentioned = self
            .mention_counts
            .get(channel)
            .is_some_and(|count| *count > 0);
        if self
            .read_markers
            .get(channel)
            .is_some_and(|read| match snowflake_cmp(&message, read) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Equal => !mentioned,
                std::cmp::Ordering::Greater => false,
            })
        {
            return;
        }
        if self
            .ack_pending
            .get(channel)
            .is_some_and(|pending| !overtake || !snowflake_cmp(&message, pending).is_gt())
        {
            return;
        }
        self.ack_due = None;
        self.ack_pending.insert(channel.to_owned(), message.clone());
        self.cmd(Cmd::Ack {
            channel: channel.to_owned(),
            message,
        });
    }

    /// Acknowledges live messages a second later, so a burst takes one request.
    fn ack_soon(&mut self, tx: &mut Tx) {
        if self.ack_due.is_none() && !self.window_unfocused {
            self.ack_due = Some(self.now + ACK_DELAY);
            tx.wake_after(std::time::Duration::from_secs_f64(ACK_DELAY));
        }
    }

    fn ack_tick(&mut self, tx: &mut Tx) {
        let Some(due) = self.ack_due else { return };
        if due > self.now {
            tx.wake_after(std::time::Duration::from_secs_f64(due - self.now));
            return;
        }
        self.ack_due = None;
        if let Some(channel) = self.channel.clone() {
            self.request_ack(&channel);
        }
    }

    /// Acknowledges what was seen but not reported yet, before the channel goes out of view.
    fn settle_ack(&mut self) {
        let Some(channel) = self.channel.clone() else { return };
        if self.ack_due.take().is_some() || self.ack_pending.contains_key(&channel) {
            self.send_ack(&channel, true);
        }
    }

    pub fn window_focus(&mut self, on: bool) {
        if !on {
            self.settle_ack();
        }
        self.window_unfocused = !on;
        if on && let Some(channel) = self.channel.clone() {
            self.request_ack(&channel);
        }
    }

    /// Asks for a server's member list and live events around `channel`, unless they come already.
    fn subscribe(&mut self, guild: String, channel: String) {
        let wanted = (guild, channel);
        if self.subscribed.as_ref() == Some(&wanted) && self.members.contains_key(&wanted.0) {
            return;
        }
        self.subscribed = Some(wanted.clone());
        let (guild, channel) = wanted;
        self.cmd(Cmd::Members { guild, channel });
    }

    /// Reserve a history slot even for an empty page. Prefer evicting unsolicited
    /// gateway traffic over a channel the user actually visited.
    fn reserve_history(&mut self, channel: &str) {
        if self.messages.len() < HISTORY_CHANNELS || self.messages.contains_key(channel) {
            return;
        }
        let victim = self.messages.keys()
            .filter(|id| Some(*id) != self.channel.as_ref())
            .max_by_key(|id| self.recents.iter().take(HISTORY_CHANNELS)
                .position(|v| &v.channel == *id).unwrap_or(HISTORY_CHANNELS))
            .cloned();
        if let Some(id) = victim {
            self.forget_history(&id);
        }
    }

    fn forget_history(&mut self, channel: &str) {
        self.messages.remove(channel);
        self.history_loaded.remove(channel);
        self.exhausted.remove(channel);
    }

    /// The loaded history reaches the newest message known. Servers this session hasn't opened
    /// only report that id, not the messages.
    fn history_current(&self, channel: &str) -> bool {
        self.history_loaded.contains(channel)
            && self
                .messages
                .get(channel)
                .and_then(|list| list.iter().rev().find(|m| !m.is_ephemeral()))
                .map_or_else(|| !self.latest_message_ids.contains_key(channel), |last| {
                    self.latest_message_ids
                        .get(channel)
                        .is_none_or(|latest| !snowflake_cmp(latest, &last.id).is_gt())
                })
    }

    /// A new gateway session doesn't replay what happened since the last one, so loaded
    /// histories may have gaps: only the open channel's stays on screen until it is fetched again.
    fn forget_missed(&mut self) {
        let open = self.channel.clone();
        self.messages.retain(|c, _| Some(c) == open.as_ref());
        self.history_loaded.retain(|c| Some(c) == open.as_ref());
        self.exhausted.retain(|c| Some(c) == open.as_ref());
        self.forum_loaded.clear();
        self.forum_loading.clear();
        let Some(open) = open else { return };
        if self.channel(&open).is_some_and(Channel::is_forum) {
            self.fetch_forum(&open);
        } else if !self.viewing_around {
            self.history_loaded.remove(&open);
            self.stale_history = Some(open.clone());
            // Even with a request on its way: that one may have been answered too early.
            self.reading.fetching.insert(open.clone());
            self.cmd(Cmd::OpenChannel(open));
        }
    }

    fn fetch_forum(&mut self, id: &str) {
        self.forum_loading.insert(id.to_owned());
        self.thread_tools.fetched_at.insert(id.to_owned(), self.now);
        self.cmd(Cmd::OpenForum(id.to_owned()));
    }

    fn is_read_only_channel(&self) -> bool {
        self.is_closed_channel() || self.closed_reason().is_some()
    }

    /// A forum, which only takes posts, or an archived or locked thread.
    fn is_closed_channel(&self) -> bool {
        self.current_channel().is_some_and(|channel| {
            channel.is_forum()
                || channel.is_thread()
                    && channel
                        .thread_metadata
                        .as_ref()
                        .is_some_and(|metadata| metadata.archived || metadata.locked)
        })
    }

    fn channel(&self, id: &str) -> Option<&Channel> {
        self.dms
            .iter()
            .chain(self.channels.values().flatten())
            .chain(self.threads.values().flatten())
            .chain(self.archived_threads.values().flatten())
            .find(|c| c.id == id)
    }

    fn forum_has_unread(&self, forum: &str) -> bool {
        self.unread.contains(forum)
            || self
                .threads
                .get(forum)
                .is_some_and(|ts| ts.iter().any(|t| self.unread.contains(&t.id)))
    }

    /// Unread, counting a forum's posts.
    fn has_unread(&self, c: &Channel) -> bool {
        if self.is_muted_channel(c) || !self.visible(c) {
            return false;
        }
        if c.is_forum() {
            self.forum_has_unread(&c.id)
        } else {
            self.channel_unread(&c.id)
        }
    }

    /// Has an unread mention, counting a forum's posts.
    fn has_mention(&self, c: &Channel) -> bool {
        self.mention_unread.contains(&c.id)
            || (c.is_forum()
                && self
                    .threads
                    .get(&c.id)
                    .is_some_and(|ts| ts.iter().any(|t| self.mention_unread.contains(&t.id))))
    }

    fn ordered_threads(mut threads: Vec<Channel>) -> Vec<Channel> {
        threads.sort_by(|a, b| {
            snowflake_cmp(
                b.last_message_id.as_deref().unwrap_or(&b.id),
                a.last_message_id.as_deref().unwrap_or(&a.id),
            )
            .then_with(|| snowflake_cmp(&b.id, &a.id))
        });
        threads
    }

    fn upsert_thread(&mut self, mut thread: Channel) {
        let old = self
            .threads
            .values()
            .flatten()
            .chain(self.archived_threads.values().flatten())
            .find(|t| t.id == thread.id)
            .cloned();
        if let Some(old) = old {
            if thread.parent_id.is_none() {
                thread.parent_id = old.parent_id.clone();
            }
            if thread.name.is_none() {
                thread.name = old.name.clone();
            }
            if thread.owner_id.is_none() {
                thread.owner_id = old.owner_id.clone();
            }
            if thread.last_message_id.is_none() {
                thread.last_message_id = old.last_message_id.clone();
            }
            if thread.message_count.is_none() {
                thread.message_count = old.message_count;
            }
            if thread.member_count.is_none() {
                thread.member_count = old.member_count;
            }
            if thread.thread_metadata.is_none() {
                thread.thread_metadata = old.thread_metadata.clone();
            }
            if thread.starter_author.is_none() {
                thread.starter_author = old.starter_author;
            }
        }
        let Some(parent) = thread.parent_id.clone() else {
            return;
        };
        let archived = thread
            .thread_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.archived);
        for list in self.threads.values_mut() {
            list.retain(|existing| existing.id != thread.id);
        }
        for list in self.archived_threads.values_mut() {
            list.retain(|existing| existing.id != thread.id);
        }
        let list = if archived {
            self.archived_threads.entry(parent).or_default()
        } else {
            self.threads.entry(parent).or_default()
        };
        list.push(thread);
        *list = Self::ordered_threads(std::mem::take(list));
    }

    fn remove_thread(&mut self, id: &str, parent: Option<&str>) {
        let parent = parent.map(str::to_owned).or_else(|| {
            self.threads
                .iter()
                .chain(self.archived_threads.iter())
                .find_map(|(parent, list)| list.iter().any(|t| t.id == id).then(|| parent.clone()))
        });
        if let Some(parent) = parent.as_deref() {
            if let Some(list) = self.threads.get_mut(parent) {
                list.retain(|t| t.id != id);
            }
            if let Some(list) = self.archived_threads.get_mut(parent) {
                list.retain(|t| t.id != id);
            }
        } else {
            for list in self.threads.values_mut() {
                list.retain(|t| t.id != id);
            }
            for list in self.archived_threads.values_mut() {
                list.retain(|t| t.id != id);
            }
        }
        if self.channel.as_deref() == Some(id) {
            self.set_channel(parent);
            self.players.clear();
            self.editing = None;
        }
        self.unread.remove(id);
    }

    fn note_thread_message(&mut self, message: &Message, increment: bool) {
        let parent = if let Some(thread) = self
            .threads
            .values_mut()
            .flatten()
            .chain(self.archived_threads.values_mut().flatten())
            .find(|t| t.id == message.channel_id)
        {
            if thread
                .last_message_id
                .as_deref()
                .is_none_or(|id| snowflake_cmp(id, &message.id).is_lt())
            {
                thread.last_message_id = Some(message.id.clone());
            }
            if increment {
                thread.message_count = Some(thread.message_count.unwrap_or(0).saturating_add(1));
            }
            if message.id == thread.id {
                thread.starter_author = Some(message.author.clone());
                thread.owner_id = Some(message.author.id.clone());
            }
            thread.parent_id.clone()
        } else {
            None
        };
        if let Some(parent) = parent
            && let Some(list) = self.threads.get_mut(&parent)
        {
            *list = Self::ordered_threads(std::mem::take(list));
        }
        if let Some(parent) = self.archived_threads.iter().find_map(|(parent, threads)| {
            threads
                .iter()
                .any(|thread| thread.id == message.channel_id)
                .then(|| parent.clone())
        }) && let Some(list) = self.archived_threads.get_mut(&parent)
        {
            *list = Self::ordered_threads(std::mem::take(list));
        }
    }

    fn apply_thread_list_sync(
        &mut self,
        guild: &str,
        channel_ids: Option<Vec<String>>,
        threads: Vec<Channel>,
    ) {
        let parents: HashSet<String> = if let Some(ids) = channel_ids {
            ids.into_iter().collect()
        } else {
            let mut ids: HashSet<String> = self
                .channels
                .get(guild)
                .into_iter()
                .flatten()
                .filter(|c| c.is_forum())
                .map(|c| c.id.clone())
                .collect();
            ids.extend(
                self.threads
                    .keys()
                    .filter(|parent| self.channel(parent).is_some_and(Channel::is_forum))
                    .cloned(),
            );
            ids.extend(threads.iter().filter_map(|t| t.parent_id.clone()));
            ids
        };
        for parent in &parents {
            let mut next: Vec<Channel> = threads
                .iter()
                .filter(|t| t.parent_id.as_deref() == Some(parent.as_str()))
                .cloned()
                .collect();
            let old: Vec<Channel> = self
                .threads
                .get(parent)
                .into_iter()
                .flatten()
                .chain(self.archived_threads.get(parent).into_iter().flatten())
                .cloned()
                .collect();
            for thread in &mut next {
                if thread.starter_author.is_none() {
                    thread.starter_author = old
                        .iter()
                        .find(|t| t.id == thread.id)
                        .and_then(|t| t.starter_author.clone());
                }
            }
            let active_ids: HashSet<String> = next.iter().map(|thread| thread.id.clone()).collect();
            if let Some(archived) = self.archived_threads.get_mut(parent) {
                archived.retain(|thread| !active_ids.contains(&thread.id));
            }
            self.threads
                .insert(parent.clone(), Self::ordered_threads(next));
            self.forum_loaded.insert(parent.clone());
            self.forum_loading.remove(parent);
        }
    }

    pub fn load_older(&mut self) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let Some(before) = self
            .messages
            .get(&channel)
            .and_then(|l| l.first())
            .map(|m| m.id.clone())
        else {
            return;
        };
        if self.loading_older || self.exhausted.contains(&channel) {
            return;
        }
        self.loading_older = true;
        self.cmd(Cmd::LoadOlder { channel, before });
    }

    pub fn dms_unread(&self) -> bool {
        self.dms.iter().any(|c| self.channel_unread(&c.id) && !self.is_muted_channel(c))
    }

    pub fn open_channel(&mut self, id: &str, tx: &mut Tx) {
        let channel_changed = self.channel.as_deref() != Some(id);
        if channel_changed {
            self.settle_ack();
        } else if self.viewing_around {
            self.forget_history(id);
        }
        if self
            .notification
            .as_ref()
            .is_some_and(|n| n.channel_id == id)
        {
            self.notification = None;
        }
        self.close_panel();
        if channel_changed {
            self.pins_request = self.pins_request.wrapping_add(1);
            self.unread_from = (self.unread.contains(id) || self.mention_unread.contains(id))
                .then(|| self.read_markers.get(id).cloned())
                .flatten();
            self.players.clear();
        }
        self.jump_request = self.jump_request.wrapping_add(1);
        self.emoji_picker = None;
        self.close_gif_picker();
        self.close_sticker_picker();
        self.selected_message = None;
        self.manual_unread = None;
        self.loading_older = false;
        self.reset_scroll_state();
        self.set_channel(Some(id.to_owned()));
        self.viewing_around = false;
        self.record_visit();
        self.show_call(false);
        if self.channel(id).is_some_and(Channel::is_forum) {
            // Threads of servers not opened yet change unseen, so a list isn't kept for long.
            let recent = self.forum_loaded.contains(id)
                && self.thread_tools.fetched_at.get(id).is_some_and(|at| self.now - at < FORUM_KEEP);
            if !recent && !self.forum_loading.contains(id) {
                self.fetch_forum(id);
            }
            return;
        }
        if let Some(g) = self.guild.clone()
            && g != DMS
            && g != FRIENDS
        {
            let member_channel = self
                .channel(id)
                .filter(|c| c.is_thread())
                .and_then(|c| c.parent_id.as_deref())
                .unwrap_or(id)
                .to_owned();
            self.subscribe(g, member_channel);
        }
        if !self.history_current(id) {
            self.fetch_history(id);
        }
        self.request_ack(id);
        self.scroll_to_newest(tx);
    }

    /// Remembers the open channel for the switcher, "return to channel" and back/forward.
    fn record_visit(&mut self) {
        let (Some(guild), Some(channel)) = (&self.guild, &self.channel) else {
            return;
        };
        if guild == FRIENDS {
            return;
        }
        let visit = Visit {
            guild: guild.clone(),
            channel: channel.clone(),
        };
        self.trail.visit(&visit);
        if history::remember(&mut self.recents, visit)
            && let Some(path) = &self.history_path
            && let Err(e) = history::save(path, &self.recents)
        {
            self.notice = Some(tf!("Could not save history: {e}", e = e));
        }
    }

    pub fn open_notification(&mut self, id: &str, guild_id: Option<&str>, tx: &mut Tx) {
        let guild = if self.dms.iter().any(|c| c.id == id) {
            Some(DMS.to_owned())
        } else if let Some(guild) = self.channels.iter().find_map(|(guild, channels)| {
            channels.iter().any(|c| c.id == id).then(|| guild.clone())
        }) {
            Some(guild)
        } else {
            guild_id.map(str::to_owned)
        };
        if let Some(guild) = guild {
            self.open_guild(&guild);
        }
        self.screen = Screen::Main;
        self.open_channel(id, tx);
    }

    pub fn close_panel(&mut self) {
        self.panel = None;
        self.search_request = self.search_request.wrapping_add(1);
    }

    fn current_search_target(&self) -> Option<worker::SearchTarget> {
        match self.guild.as_deref()? {
            DMS => self
                .current_channel()
                .filter(|channel| channel.is_dm())
                .map(|channel| worker::SearchTarget::Channel(channel.id.clone())),
            FRIENDS => None,
            guild => Some(match &self.channel {
                Some(channel) if self.search_in_channel => worker::SearchTarget::GuildChannel {
                    guild: guild.to_owned(),
                    channel: channel.clone(),
                },
                _ => worker::SearchTarget::Guild(guild.to_owned()),
            }),
        }
    }

    pub fn open_search(&mut self, tx: &mut Tx) {
        if self.current_search_target().is_none() {
            return;
        }
        self.search_request = self.search_request.wrapping_add(1);
        self.search_in_channel = false;
        self.panel = Some(ChannelPanel::Search);
        self.search_results = None;
        self.search_error = None;
        self.search_loading = false;
        tx.focus_when_shown("search-input", false);
    }

    pub fn open_pins(&mut self, tx: &mut Tx) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        self.panel = Some(ChannelPanel::Pins);
        self.load_pins(channel);
        tx.focus_when_shown("pins-close", false);
    }

    fn load_pins(&mut self, channel: String) {
        self.pins_request = self.pins_request.wrapping_add(1);
        self.pins.clear();
        self.pins_loaded = false;
        self.pins_loading = true;
        self.pins_error = None;
        self.cmd(Cmd::Pins {
            channel,
            request: self.pins_request,
        });
    }

    pub fn set_message_pin(&mut self, channel: &str, message: &str, pinned: bool) {
        if self.is_ephemeral(message) {
            return;
        }
        self.cmd(Cmd::SetPin {
            channel: channel.to_owned(),
            message: message.to_owned(),
            pinned,
        });
    }

    pub fn open_archived_threads(&mut self, tx: &mut Tx) {
        let Some(channel) = self
            .current_channel()
            .filter(|channel| matches!(channel.kind, 0 | 5 | 15 | 16))
            .map(|channel| channel.id.clone())
        else {
            return;
        };
        self.panel = Some(ChannelPanel::ArchivedThreads);
        self.load_archive(&channel);
        tx.focus_when_shown("archived-close", false);
    }

    pub fn start_forum_post(&mut self) {
        if !self.current_channel().is_some_and(Channel::is_forum) || self.post_sending {
            return;
        }
        self.creating_post = true;
        self.post_title.clear();
        self.post_body.clear();
        self.post_error = None;
    }

    pub fn cancel_forum_post(&mut self) {
        if self.post_sending {
            return;
        }
        self.creating_post = false;
        self.post_title.clear();
        self.post_body.clear();
        self.attachments.clear();
        self.thread_tools.post_tags.clear();
        self.post_error = None;
    }

    pub fn submit_forum_post(&mut self) {
        let Some(forum) = self
            .current_channel()
            .filter(|channel| channel.is_forum())
            .map(|channel| channel.id.clone())
        else {
            return;
        };
        let title = self.post_title.text.trim().to_owned();
        let content = self.post_body.text.trim().to_owned();
        if !self.creating_post || self.post_sending {
            return;
        }
        if title.is_empty() || title.chars().count() > 100 {
            self.post_error = Some(tr("Post titles must be 1–100 characters.").into());
            return;
        }
        if content.is_empty() && self.attachments.is_empty() {
            self.post_error = Some(tr("Add a message to start the post.").into());
            return;
        }
        if let Some(error) = self.tag_error() {
            self.post_error = Some(error.into());
            return;
        }
        if let Some(error) = self.attachments.iter().find_map(|f| self.attachment_error(f)) {
            self.post_error = Some(error);
            return;
        }
        if content.chars().count() > 2000 {
            self.post_error = Some(tr("Post messages must be 2,000 characters or less.").into());
            return;
        }
        self.post_error = None;
        self.post_sending = true;
        self.cmd(Cmd::CreateForumPost {
            forum,
            title,
            content,
            tags: self.thread_tools.post_tags.iter().cloned().collect(),
            files: self.upload_files(),
            limits: self.upload_limits().bytes(),
        });
    }

    /// Opens the result's channel and fetches nearby history before revealing the target row.
    pub fn jump_to_message(&mut self, channel: &str, message: &str, guild: Option<&str>) {
        self.close_panel();
        if self
            .notification
            .as_ref()
            .is_some_and(|n| n.channel_id == channel)
        {
            self.notification = None;
        }
        if let Some(guild) = guild.filter(|g| *g != DMS) {
            if self.guild.as_deref() != Some(guild) {
                self.guild = Some(guild.to_owned());
                self.set_channel(None);
            }
            if !self.channels.contains_key(guild) {
                self.cmd(Cmd::OpenGuild(guild.to_owned()));
            }
        }
        if self.channel.as_deref() != Some(channel) {
            self.players.clear();
        }
        self.set_channel(Some(channel.to_owned()));
        self.selected_message = None;
        self.viewing_around = true;
        self.reset_scroll_state();
        self.record_visit();
        self.loading_older = false;
        self.exhausted.remove(channel);
        self.jump_request = self.jump_request.wrapping_add(1);
        if let Some(guild) = self.guild.clone().filter(|g| g != DMS) {
            self.subscribe(guild, channel.to_owned());
        }
        self.cmd(Cmd::OpenAround {
            channel: channel.to_owned(),
            message: message.to_owned(),
            request: self.jump_request,
        });
    }

    /// Streamer mode: whether email, invite links and what notifications say stay off the screen.
    pub(crate) fn hides_personal(&self) -> bool {
        let cfg = crate::config::get();
        cfg.streamer_mode || (cfg.streamer_auto && self.self_stream)
    }

    fn post_system_notification(&self, notification: &IncomingNotification) {
        if !self.system_notifications {
            return;
        }
        let place = if notification.is_dm {
            format!("@{}", notification.channel_name)
        } else {
            format!("#{}", notification.channel_name)
        };
        let title = if notification.is_mention {
            tf!("Mention in {place}", place = place)
        } else if notification.is_dm {
            tf!("Direct message from {author}", author = notification.author)
        } else {
            tf!("New message in {place}", place = place)
        };
        let title = match self.account_tag() {
            Some(name) => format!("{title} ({name})"),
            None => title,
        };
        let (title, body) = match self.hides_personal() {
            true => (tr("New message").to_owned(), tr("Hidden by streamer mode").to_owned()),
            false => (title, format!("{}: {}", notification.author, notification.preview)),
        };
        let mut note =
            rune_notify::Notification::new(format!("runecord-{}", notification.message_id), title)
                .body(body)
                .info("channel", notification.channel_id.clone());
        if let Some(guild) = &notification.guild_id {
            note = note.info("guild", guild.clone());
        }
        if let Some(me) = &self.me {
            note = note.info("account", me.id.clone());
        }
        let _ = rune_notify::post(&note);
    }

    /// The most one file and all files of a message may have here, in MiB, and who sets it.
    fn upload_limits(&self) -> UploadCaps {
        let cfg = crate::config::get();
        // Discord's own numbers: its docs, "Upload Limits".
        let account = match self.me.as_ref().map_or(0, |me| me.premium_type) {
            2 => 500,
            1 | 3 => 50,
            _ => 10,
        };
        let server = self.channel.as_deref().and_then(|c| self.channel_guild(c)).and_then(|g| self.guild_info.get(g)).map_or(0, |g| match g.premium_tier {
            0 | 1 => 0,
            2 => 50,
            _ => 100,
        });
        let (mut file_mb, mut by) = if server > account { (server, UploadCap::Server) } else { (account, UploadCap::Account) };
        if (1..file_mb).contains(&cfg.upload_file_limit_mb) {
            (file_mb, by) = (cfg.upload_file_limit_mb, UploadCap::Config);
        }
        let total_mb = match cfg.upload_total_limit_mb {
            0 => MOST_UPLOAD_MB,
            mb => mb.min(MOST_UPLOAD_MB),
        };
        UploadCaps { file_mb, total_mb, by }
    }

    fn attachment_total_size(&self) -> Option<u64> {
        self.attachments
            .iter()
            .try_fold(0u64, |total, file| total.checked_add(file.size?))
    }

    pub fn attachment_error(&self, file: &PendingAttachment) -> Option<String> {
        let caps = self.upload_limits();
        if file.size.is_some_and(|size| size > caps.file_bytes()) {
            return Some(match caps.by {
                UploadCap::Account => tf!("Larger than the {mb} MiB your account can send.", mb = caps.file_mb),
                UploadCap::Server => tf!("Larger than the {mb} MiB this server allows.", mb = caps.file_mb),
                UploadCap::Config => tf!("Larger than the {mb} MiB set in config.toml.", mb = caps.file_mb),
            });
        }
        if let Some(error) = &file.error {
            return Some(error.clone());
        }
        if file.loading || file.size.is_none() {
            return Some(tr("Checking file…").into());
        }
        if self
            .attachment_total_size()
            .is_some_and(|total| total > caps.total_bytes())
        {
            return Some(tf!("Combined attachments exceed the {total_mb} MiB limit.", total_mb = caps.total_mb));
        }
        None
    }

    pub fn can_send(&self) -> bool {
        if self.channel.is_none() || self.uploading.is_some() || self.slow_left() > 0 {
            return false;
        }
        let has_files = !self.attachments.is_empty();
        if self.draft.text.trim().is_empty() && !has_files {
            return false;
        }
        if has_files
            && self
                .attachments
                .iter()
                .any(|file| self.attachment_error(file).is_some())
        {
            return false;
        }
        true
    }

    /// The composer is on screen and takes files: a writable channel, no panel in its place
    /// and no upload in flight.
    pub fn can_attach(&self) -> bool {
        self.channel.is_some()
            && self.panel.is_none()
            && self.uploading.is_none()
            && !self.is_read_only_channel()
            && self.channel.as_deref().is_some_and(|c| self.can(c, perm::ATTACH_FILES))
    }

    /// Asks for files to attach to the next message.
    /// What the button beside the message box offers.
    fn attach_menu(&self) -> Vec<menu::MenuItem> {
        use menu::MenuItem;
        let mut items = vec![
            MenuItem::new(tr("Attach files"), |s, tx| s.pick_attachments(tx)),
            MenuItem::new(tr("Create a poll"), |s, tx| s.create_poll(tx)),
        ];
        if self.can_record() {
            items.push(MenuItem::new(tr("Record a voice message"), |s, tx| s.start_recording(tx)));
        }
        items
    }

    fn pick_attachments(&mut self, tx: &mut Tx) {
        if !self.can_attach() {
            return;
        }
        tx.open_files(
            FileDialogOptions {
                title: tr("Attach files to message").into(),
                ..Default::default()
            },
            |s: &mut State, result, _| match result {
                Ok(Some(paths)) => s.add_attachment_paths(paths),
                Ok(None) => {}
                Err(e) => s.notice = Some(tf!("File picker failed: {e}", e = e)),
            },
        );
    }

    pub fn add_attachment_paths(&mut self, paths: Vec<PathBuf>) {
        if self.uploading.is_some() {
            return;
        }
        let max_file_bytes = self.upload_limits().file_bytes();
        let mut requests = Vec::new();
        for path in paths {
            if self
                .attachments
                .iter()
                .any(|file| matches!(&file.source, FileSource::Path(p) if *p == path))
            {
                continue;
            }
            self.next_attachment_id += 1;
            let id = self.next_attachment_id;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".into());
            self.attachments.push(PendingAttachment {
                id,
                source: FileSource::Path(path.clone()),
                name,
                size: None,
                content_type: String::new(),
                loading: true,
                error: None,
                preview: None,
            });
            requests.push(FileRequest { id, path });
        }
        if !requests.is_empty() {
            self.notice = None;
            self.cmd(Cmd::InspectFiles {
                files: requests,
                max_file_bytes,
            });
        }
    }

    /// Attaches the files or image a paste carries. `false` leaves the paste to the editor.
    pub fn paste_attachments(&mut self, content: &ClipboardContent) -> bool {
        if !self.can_attach() {
            return false;
        }
        if !content.files().is_empty() {
            self.add_attachment_paths(content.files().to_vec());
            return true;
        }
        // Next to real text (copied spreadsheet cells) an image is only a rendering of it, but
        // a browser's "Copy image" may add the image's address, which is not what was meant.
        let text = content.text().trim();
        let address = (text.starts_with("https://") || text.starts_with("http://"))
            && !text.contains(char::is_whitespace);
        match content.image() {
            Some(image) if text.is_empty() || address => {
                self.add_pasted_image(image.png().into());
                true
            }
            _ => false,
        }
    }

    fn add_pasted_image(&mut self, png: Arc<[u8]>) {
        self.next_attachment_id += 1;
        self.notice = None;
        self.attachments.push(PendingAttachment {
            id: self.next_attachment_id,
            name: "image.png".into(),
            size: Some(png.len() as u64),
            content_type: "image/png".into(),
            loading: false,
            error: None,
            preview: self
                .cache
                .as_ref()
                .map(|cache| cache.load_scaled(png.clone(), 64.0, 1.0)),
            source: FileSource::Memory(png),
        });
    }

    pub fn remove_attachment(&mut self, id: u64) {
        if self.uploading.is_none() {
            self.attachments.retain(|file| file.id != id);
        }
    }

    /// Stops the open channel's upload; its text and files stay in the box.
    pub fn cancel_upload(&mut self) {
        if let Some(upload) = self.uploading.take() {
            self.cmd(Cmd::CancelSend { nonce: upload.nonce });
        }
    }

    pub fn send_draft(&mut self, tx: &mut Tx) {
        if !self.can_send() || self.is_read_only_channel() {
            return;
        }
        let Some(content) = self.message_or_command(tx) else {
            return;
        };
        let files = self.upload_files();
        self.post_message(content, files, tx);
    }

    /// Posts to the open channel, as a reply when one is being written. With files the box is
    /// kept until the upload succeeds.
    fn upload_files(&self) -> Vec<UploadFile> {
        self.attachments
            .iter()
            .map(|file| UploadFile {
                source: file.source.clone(),
                filename: self.upload_name(file),
                content_type: file.content_type.clone(),
            })
            .collect()
    }

    fn post_message(&mut self, content: String, files: Vec<UploadFile>, tx: &mut Tx) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        self.next_nonce += 1;
        let nonce = format!("{}", 1_000_000_000_000_000_000u64 + self.next_nonce);
        let caps = self.upload_limits();
        let (max_file_bytes, max_total_bytes) = (caps.file_bytes(), caps.total_bytes());
        let reply_to = self.replying.clone();
        let (content, mut extra) = self.message_options(&content);
        if let Some(described) = self.upload_descriptions().filter(|_| !files.is_empty()) {
            extra["attachments"] = described;
        }
        self.composing.quiet_reply = false;
        if files.is_empty() {
            self.replying = None;
            self.draft.clear();
        } else {
            self.uploading = Some(UploadInProgress {
                nonce: nonce.clone(),
                draft: self.draft.text.trim().to_owned(),
                reply_to: reply_to.clone(),
            });
        }
        self.cmd(Cmd::Send {
            channel,
            content,
            nonce,
            reply_to,
            files,
            max_file_bytes,
            max_total_bytes,
            extra,
        });
        self.scroll_to_newest(tx);
    }

    /// Blocks (or allows) notifications for every joined server. Channel and DM entries are untouched.
    pub fn set_all_servers_muted(&mut self, mute: bool) {
        let ids: Vec<String> = self.guilds.iter().map(|g| g.id.clone()).collect();
        let changing: Vec<String> = ids.into_iter().filter(|id| self.is_muted(id) != mute).collect();
        for id in &changing {
            self.set_muted(id, mute, None);
        }
        self.toast(match (mute, changing.len()) {
            (true, 1) => tr("Muted 1 server").to_owned(),
            (true, n) => tf!("Muted {n} servers", n = n),
            (false, 1) => tr("Unmuted 1 server").to_owned(),
            (false, n) => tf!("Unmuted {n} servers", n = n),
        });
    }

    pub fn start_reply(&mut self, id: &str, tx: &mut Tx) {
        if self.is_read_only_channel() || self.is_ephemeral(id) {
            return;
        }
        self.replying = Some(id.to_owned());
        tx.focus("composer", false);
    }

    fn reply_target(&self) -> Option<&Message> {
        let id = self.replying.as_deref()?;
        self.channel
            .as_ref()
            .and_then(|c| self.messages.get(c))?
            .iter()
            .find(|m| m.id == id)
    }

    fn is_mine(&self, m: &Message) -> bool {
        self.me.as_ref().is_some_and(|u| u.id == m.author.id)
    }

    fn is_pinned(&self, m: &Message) -> bool {
        m.pinned.unwrap_or_else(|| {
            self.pinned_messages
                .contains(&(m.channel_id.clone(), m.id.clone()))
        })
    }

    pub fn start_edit(&mut self, id: &str, tx: &mut Tx) {
        if self.is_read_only_channel() {
            return;
        }
        let Some(m) = self
            .channel
            .as_ref()
            .and_then(|c| self.messages.get(c))
            .and_then(|l| l.iter().find(|m| m.id == id))
        else {
            return;
        };
        if !self.is_mine(m) {
            return;
        }
        let mut edit = TextEdit::default();
        edit.text = m.content.clone();
        edit.set_selection(m.content.len(), m.content.len());
        self.editing = Some(Editing {
            id: id.to_owned(),
            edit,
            removed: HashSet::new(),
        });
        self.confirm_delete = None;
        tx.focus_when_shown("edit-input", false);
    }

    pub fn commit_edit(&mut self, tx: &mut Tx) {
        let Some(e) = self.editing.take() else { return };
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let content = e.edit.text.trim();
        if let Some(m) = self.current_messages().iter().find(|m| m.id == e.id) {
            let keep: Vec<String> = m
                .attachments
                .iter()
                .filter(|a| !e.removed.contains(&a.id))
                .map(|a| a.id.clone())
                .collect();
            let fewer = keep.len() < m.attachments.len();
            if fewer || m.content != content {
                if content.is_empty() && keep.is_empty() && m.sticker_items.is_empty() {
                    // Discord refuses an empty message. The edit stays in case they decline.
                    let id = e.id.clone();
                    self.editing = Some(e);
                    return self.ask_delete_message(&id, tx);
                }
                self.cmd(Cmd::EditMessage {
                    channel,
                    content: content.to_owned(),
                    id: e.id,
                    keep: fewer.then_some(keep),
                });
            }
        }
        tx.focus("composer", false);
    }

    pub(in crate::app) fn ask_delete_message(&mut self, id: &str, tx: &mut Tx) {
        let id = id.to_owned();
        // Enter answers the question rather than the edit behind it.
        tx.blur();
        self.open_dialog(
            dialog::Dialog::confirm(
                tr("Delete message"),
                tr("Are you sure you want to delete this message?"),
                tr("Delete"),
                move |s, _, tx| {
                    s.close_dialog();
                    if s.editing.as_ref().is_some_and(|e| e.id == id) {
                        s.editing = None;
                        tx.focus("composer", false);
                    }
                    s.confirm_delete = Some(id.clone());
                    s.delete_message(&id);
                },
            ),
            tx,
        );
    }

    /// First click arms the delete, the second sends it.
    pub fn delete_message(&mut self, id: &str) {
        if self.is_ephemeral(id) {
            return self.dismiss_message(id);
        }
        if self.is_closed_channel() {
            return;
        }
        if self.confirm_delete.as_deref() != Some(id) {
            self.confirm_delete = Some(id.to_owned());
            return;
        }
        self.confirm_delete = None;
        if let Some(channel) = self.channel.clone() {
            self.cmd(Cmd::DeleteMessage {
                channel,
                id: id.to_owned(),
            });
        }
    }

    fn apply_reaction(
        &mut self,
        channel: &str,
        message: &str,
        emoji: Emoji,
        user: &str,
        add: bool,
        burst: Option<Vec<String>>,
    ) {
        let mine = self.me.as_ref().is_some_and(|u| u.id == user);
        let Some(m) = self
            .messages
            .get_mut(channel)
            .and_then(|l| l.iter_mut().find(|m| m.id == message))
        else {
            return;
        };
        let same = |e: &Emoji| e.id == emoji.id && e.name == emoji.name;
        let at = m.reactions.iter().position(|r| same(&r.emoji));
        if add {
            let i = at.unwrap_or_else(|| {
                m.reactions.push(Reaction { emoji, ..Default::default() });
                m.reactions.len() - 1
            });
            let r = &mut m.reactions[i];
            r.count += 1;
            if let Some(colors) = burst {
                r.count_details.burst += 1;
                r.me_burst |= mine;
                if !colors.is_empty() {
                    r.burst_colors = colors;
                }
            } else {
                r.me |= mine;
            }
        } else if let Some(i) = at {
            let r = &mut m.reactions[i];
            r.count = r.count.saturating_sub(1);
            if burst.is_some() {
                r.count_details.burst = r.count_details.burst.saturating_sub(1);
                r.me_burst &= !mine;
            } else {
                r.me &= !mine;
            }
            if r.count == 0 {
                m.reactions.remove(i);
            }
        }
    }

    /// Adds our reaction, or removes it when we already reacted. The gateway echo updates the list.
    pub fn toggle_reaction(&mut self, message: &str, emoji: &Emoji) {
        // Ours may be a super reaction: pressing it takes that one back.
        let only_super = self.message_reactions(message).iter().any(|r| r.me_burst && !r.me && r.emoji.id == emoji.id && r.emoji.name == emoji.name);
        self.react(message, emoji, only_super);
    }

    pub(crate) fn react(&mut self, message: &str, emoji: &Emoji, burst: bool) {
        if self.is_closed_channel() {
            return;
        }
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let had = self
            .messages
            .get(&channel)
            .and_then(|l| l.iter().find(|m| m.id == message))
            .is_some_and(|m| {
                m.reactions
                    .iter()
                    .any(|r| if burst { r.me_burst } else { r.me } && r.emoji.id == emoji.id && r.emoji.name == emoji.name)
            });
        self.cmd(Cmd::React {
            channel,
            message: message.to_owned(),
            emoji_key: emoji.api_key(),
            add: !had,
            burst,
        });
    }

    fn apply_update(
        &mut self,
        channel: &str,
        id: &str,
        content: Option<String>,
        edited: Option<String>,
        pinned: Option<bool>,
        embeds: Option<Vec<Embed>>,
    ) {
        if let Some(m) = self
            .messages
            .get_mut(channel)
            .and_then(|l| l.iter_mut().find(|m| m.id == id))
        {
            if let Some(c) = content {
                m.content = c;
            }
            if edited.is_some() {
                m.edited_timestamp = edited;
            }
            if let Some(embeds) = embeds {
                m.embeds = embeds;
            }
        }
        if let Some(pinned) = pinned {
            self.set_pin_state(channel, id, pinned);
        }
    }

    fn set_pin_state(&mut self, channel: &str, id: &str, pinned: bool) {
        let key = (channel.to_owned(), id.to_owned());
        if pinned {
            self.pinned_messages.insert(key);
        } else {
            self.pinned_messages.remove(&key);
        }
        if let Some(message) = self
            .messages
            .get_mut(channel)
            .and_then(|items| {
                let at = items.binary_search_by(|item| snowflake_cmp(&item.id, id)).ok()?;
                items.get_mut(at)
            })
        {
            message.pinned = Some(pinned);
        }
        if self.panel == Some(ChannelPanel::Pins)
            && self.channel.as_deref() == Some(channel)
        {
            if pinned {
                if !self.pins.iter().any(|item| item.id == id)
                    && let Some(message) = self
                        .messages
                        .get(channel)
                        .and_then(|items| items.iter().find(|item| item.id == id))
                        .cloned()
                {
                    self.pins.push(message);
                }
            } else {
                self.pins.retain(|item| item.id != id);
            }
        }
    }

    /// Visits are remembered for each account apart.
    fn load_history(&mut self) {
        let (Some(path), Some(me)) = (&self.history_path, &self.me) else { return };
        let own = path.with_file_name(format!("recent-{}.json", me.id));
        // The file of versions with one account belongs to the first that logs in.
        let single = path.with_file_name("recent.json");
        if !own.exists() && single.exists() {
            let _ = std::fs::rename(&single, &own);
        }
        self.recents = history::load(&own);
        self.history_path = Some(own);
    }

    pub fn logout(&mut self) {
        let id = self.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
        if self.persist_token {
            auth::clear(&id);
        }
        let persist_token = self.persist_token;
        let cache = self.cache.take();
        let (others, spawn) = self.take_accounts();
        // A new worker: ending the old one closes this account's connection, and nothing still on
        // its way from it can reach the next login.
        let worker = match &spawn {
            Some(spawn) => Some(spawn()),
            None => self.worker.take(),
        };
        let history_path = self.history_path.take();
        let notification_mode = crate::config::get().notification_mode;
        let system_notifications = self.system_notifications;
        let profile_request = self.profile_request;
        let media_waker = self.media_waker.take();
        *self = State {
            worker,
            history_path,
            notification_mode,
            system_notifications,
            profile_request,
            media_waker,
            persist_token,
            cache,
            ..State::default()
        };
        if let Some(path) = &self.history_path
            && let Err(e) = history::forget(path)
        {
            self.notice = Some(tf!("Could not clear history: {e}", e = e));
        }
        self.fall_back(others, spawn);
    }

    pub fn current_channel(&self) -> Option<&Channel> {
        let id = self.channel.as_deref()?;
        self.channel(id)
    }

    fn insert_message(&mut self, m: Message) -> bool {
        // Ephemeral replies exist only here: they never move read state.
        if !m.is_ephemeral() {
            self.observe_latest(&m.channel_id, &m.id);
        }
        if let Some(pinned) = m.pinned {
            self.set_pin_state(&m.channel_id, &m.id, pinned);
        }
        self.reserve_history(&m.channel_id);
        let list = self.messages.entry(m.channel_id.clone()).or_default();
        let at = list.partition_point(|x| snowflake_cmp(&x.id, &m.id).is_lt());
        if let Some(old) = list.get_mut(at).filter(|x| x.id == m.id) {
            // The send response can arrive before the gateway copy that carries link previews.
            if old.embeds.is_empty() {
                old.embeds = m.embeds;
            }
            return false;
        }
        let keep = if self.channel.as_ref() == Some(&m.channel_id) { KEEP } else { BACKGROUND_KEEP };
        if list.len() >= keep {
            self.exhausted.remove(&m.channel_id);
            if at == 0 {
                return false;
            }
            list.remove(0);
            list.insert(at - 1, m);
        } else {
            list.insert(at, m);
        }
        true
    }

    /// Reduces one worker event into state. Returns true when the screen needs a redraw.
    pub fn apply(&mut self, ev: Event, tx: &mut Tx) {
        match ev {
            Event::LoggedIn { user, token } => {
                if self.persist_token
                    && let Err(e) = auth::save(&user.id, &token)
                {
                    self.notice = Some(tf!("Could not save token: {e}", e = e));
                }
                let first = self.me.as_ref().is_none_or(|m| m.id != user.id);
                self.me = Some(user);
                self.account.qr = None;
                self.account.renewing = false;
                self.account.ended = false;
                self.account.connecting = None;
                self.drop_duplicates();
                self.save_accounts();
                if first {
                    self.load_history();
                }
                self.screen = Screen::Main;
                self.logging_in = false;
                self.token_input.clear();
                self.email.clear();
                self.password.clear();
                self.mfa = None;
                self.mfa_code.clear();
                // A reload logs in again; stay where the user is.
                self.guild.get_or_insert_with(|| DMS.into());
                self.friends_loading = true;
                self.load_local();
            }
            Event::LoginFailed(msg) => {
                self.login_refused(&msg);
                self.logging_in = false;
                self.login_error = Some(msg);
                self.screen = Screen::Login;
            }
            Event::Unreachable(why) => self.login_unreachable(why),
            Event::LoggedOut => self.session_ended(),
            Event::Qr(step) => self.note_qr(step),
            Event::SecurityKeySigned { ticket, result } => self.security_key_answered(ticket, result),
            Event::MfaRequired { ticket, totp, sms, backup, webauthn } => {
                self.logging_in = false;
                self.login_error = None;
                self.password.clear();
                self.mfa_code.clear();
                self.mfa = Some(MfaPrompt {
                    ticket,
                    totp,
                    sms,
                    use_sms: !totp && sms,
                    sms_sent: false,
                    use_backup: !totp && !sms && backup,
                    backup,
                    webauthn,
                });
            }
            Event::SmsSent => {
                if let Some(m) = &mut self.mfa {
                    m.sms_sent = true;
                }
            }
            Event::Guilds(mut guilds) => {
                folders::arrange(&mut guilds, &self.guild_folders);
                self.guilds = guilds;
            }
            Event::GuildFolders(layout) => {
                folders::arrange(&mut self.guilds, &layout);
                self.guild_folders = layout;
            }
            Event::Guild(update) => self.apply_guild_update(update),
            Event::Dms(c) => {
                self.observe_channels(&c);
                self.dms = c;
                self.order_dms();
            }
            Event::DmChannelUpsert(channel) => self.upsert_dm_channel(channel),
            Event::DmChannelDelete { id } => self.remove_dm_channel(&id),
            Event::Friends(relationships) => {
                self.friends.clear();
                self.friend_requests.clear();
                for relationship in relationships {
                    self.apply_relationship(relationship);
                }
                self.friends_loading = false;
                self.friends_loaded = true;
                self.friends_error = None;
                self.group_dm_selection
                    .retain(|user| self.friends.iter().any(|r| r.friend_id() == user.id));
            }
            Event::FriendsFailed(error) => {
                self.friends_loading = false;
                self.friends_error = Some(error);
            }
            Event::RelationshipAdd(relationship) | Event::RelationshipUpdate(relationship) => {
                self.apply_relationship(relationship);
            }
            Event::RelationshipRemove(id) => {
                self.drop_other_relationship(&id);
                self.friends.retain(|r| r.friend_id() != id);
                self.friend_requests.retain(|r| r.friend_id() != id);
                self.group_dm_selection.retain(|user| user.id != id);
                self.pending_friend_updates.remove(&id);
                self.friends_loaded = true;
            }
            Event::Profile {
                user_id,
                request,
                user,
            } => {
                if self.profile_request == request
                    && self.profile_user.as_ref().is_some_and(|u| u.id == user_id)
                {
                    self.load_note(&user_id);
                    self.profile_user = Some(user);
                    self.profile_loading = false;
                    self.profile_error = None;
                }
            }
            Event::ProfileFailed {
                user_id,
                request,
                error,
            } => {
                if self.profile_request == request
                    && self.profile_user.as_ref().is_some_and(|u| u.id == user_id)
                {
                    self.profile_loading = false;
                    self.profile_error = Some(error);
                }
            }
            Event::DmCreated { user_id, channel } => {
                self.pending_dms.remove(&user_id);
                if channel.kind != 1 {
                    self.notice = Some(tr("Discord returned a non-direct channel for this DM").into());
                    return;
                }
                let existing_user = self
                    .dms
                    .iter()
                    .find(|c| c.kind == 1 && c.recipients.iter().any(|u| u.id == user_id))
                    .map(|c| c.id.clone());
                let selected = existing_user.clone().unwrap_or_else(|| channel.id.clone());
                if existing_user.is_none() || self.dms.iter().any(|c| c.id == channel.id) {
                    self.upsert_dm_channel(channel);
                }
                self.guild = Some(DMS.into());
                self.open_channel(&selected, tx);
            }
            Event::DmFailed { user_id, error } => {
                self.pending_dms.remove(&user_id);
                self.notice = Some(tf!("Could not open DM: {error}", error = error));
            }
            Event::GroupDmCreated(channel) => {
                self.group_dm_creating = false;
                let id = channel.id.clone();
                self.upsert_dm_channel(channel);
                self.group_dm_selection.clear();
                self.guild = Some(DMS.into());
                self.open_channel(&id, tx);
            }
            Event::GroupDmFailed(error) => {
                self.group_dm_creating = false;
                self.notice = Some(tf!("Could not create group DM: {error}", error = error))
            }
            Event::FriendRequestAccepted(id) => {
                self.pending_friend_updates.remove(&id);
                if let Some(mut relationship) = self
                    .friend_requests
                    .iter()
                    .find(|r| r.friend_id() == id)
                    .cloned()
                {
                    relationship.kind = 1;
                    self.apply_relationship(relationship);
                }
            }
            Event::FriendRequestDeclined(id) => {
                self.pending_friend_updates.remove(&id);
                self.friend_requests.retain(|r| r.friend_id() != id);
            }
            Event::FriendRequestFailed { user_id, error } => {
                self.pending_friend_updates.remove(&user_id);
                self.notice = Some(tf!("Could not update friend request: {error}", error = error))
            }
            Event::GuildChannels { guild, channels } => {
                self.observe_channels(&channels);
                let waiting = self.channel.is_none() && self.guild.as_ref() == Some(&guild);
                self.channels.insert(guild.clone(), channels);
                if waiting {
                    self.visit_guild(&guild, tx);
                }
            }
            Event::Ready {
                private_channels,
                read_states,
                guild_channels,
            } => {
                self.channels.extend(guild_channels);
                self.seed_ready(private_channels, read_states);
                if std::mem::replace(&mut self.ready_seen, true) {
                    self.forget_missed();
                }
            }
            Event::GuildChannelUpsert { guild, channel } => {
                self.observe_channels(std::slice::from_ref(&channel));
                self.upsert_guild_channel(&guild, channel);
            }
            Event::GuildChannelDelete { guild, id } => {
                if let Some(list) = self.channels.get_mut(&guild) {
                    list.retain(|c| c.id != id);
                    self.forget_channel(&id);
                }
            }
            Event::GuildEmojis { guild, result } => {
                self.guild_emoji_requested.remove(&guild);
                match result {
                    Ok(emojis) => {
                        self.guild_emoji_errors.remove(&guild);
                        self.guild_emojis.insert(guild, emojis);
                    }
                    Err(error) => {
                        self.guild_emoji_errors.insert(guild, error);
                    }
                }
            }
            Event::ForumThreads { forum, threads } => {
                let old: Vec<Channel> = self
                    .threads
                    .get(&forum)
                    .into_iter()
                    .flatten()
                    .chain(self.archived_threads.get(&forum).into_iter().flatten())
                    .cloned()
                    .collect();
                let mut threads = threads;
                for thread in &mut threads {
                    if thread.starter_author.is_none() {
                        thread.starter_author = old
                            .iter()
                            .find(|t| t.id == thread.id)
                            .and_then(|t| t.starter_author.clone());
                    }
                }
                let active_ids: HashSet<String> =
                    threads.iter().map(|thread| thread.id.clone()).collect();
                if let Some(archived) = self.archived_threads.get_mut(&forum) {
                    archived.retain(|thread| !active_ids.contains(&thread.id));
                }
                self.threads
                    .insert(forum.clone(), Self::ordered_threads(threads));
                self.forum_loaded.insert(forum.clone());
                self.forum_loading.remove(&forum);
            }
            Event::ForumThreadsFailed { forum, error } => {
                self.forum_loading.remove(&forum);
                self.notice = Some(tf!("Could not load forum posts: {error}", error = error));
            }
            Event::ForumPostCreated { forum, mut thread } => {
                if thread.parent_id.is_none() {
                    thread.parent_id = Some(forum.clone());
                }
                if thread.starter_author.is_none() {
                    thread.starter_author = self.me.clone();
                }
                let should_open = self.channel.as_deref() == Some(forum.as_str());
                let thread_id = thread.id.clone();
                self.upsert_thread(thread);
                self.post_sending = false;
                self.creating_post = false;
                self.post_title.clear();
                self.post_body.clear();
                self.attachments.clear();
                self.thread_tools.post_tags.clear();
                self.post_error = None;
                if should_open {
                    self.open_channel(&thread_id, tx);
                }
            }
            Event::ForumPostFailed { forum, error } => {
                self.post_sending = false;
                if self.channel.as_deref() == Some(forum.as_str()) {
                    self.post_error = Some(error.clone());
                }
                self.notice = Some(tf!("Could not create forum post: {error}", error = error));
            }
            Event::ThreadCreate(thread) | Event::ThreadUpdate(thread) => self.upsert_thread(thread),
            Event::ThreadDelete { id, parent } => self.remove_thread(&id, parent.as_deref()),
            Event::ThreadListSync {
                guild,
                channel_ids,
                threads,
            } => self.apply_thread_list_sync(&guild, channel_ids, threads),
            Event::HistoryFailed { channel, error } => {
                self.reading.fetching.remove(&channel);
                self.stale_history.take_if(|c| *c == channel);
                // A channel only hovered over asks again when it is opened.
                if self.channel.as_deref() == Some(channel.as_str()) {
                    self.history_failed(error);
                }
            }
            Event::History { channel, messages } => {
                self.reading.fetching.remove(&channel);
                // Around an older message the newest page would hide the gap between them.
                if self.viewing_around && self.channel.as_deref() == Some(channel.as_str()) {
                    return;
                }
                if let Some(starter) = messages.iter().find(|m| m.id == channel) {
                    self.note_thread_message(starter, false);
                }
                let refetched = self.stale_history.take_if(|c| *c == channel).is_some();
                self.reserve_history(&channel);
                let list = self.messages.entry(channel.clone()).or_default();
                let mut known: Vec<Message> = std::mem::take(list);
                // Older messages stay only when the new page reaches them: a gap would not show.
                let joined = messages.first().is_some_and(|m| known.iter().any(|k| k.id == m.id));
                if refetched && !joined {
                    let newest = messages.last().map(|m| m.id.clone());
                    known.retain(|m| {
                        m.is_ephemeral() || newest.as_ref().is_some_and(|n| snowflake_cmp(&m.id, n).is_gt())
                    });
                    self.exhausted.remove(&channel);
                }
                for m in messages.into_iter().chain(known) {
                    self.insert_message(m);
                }
                self.history_loaded.insert(channel.clone());
                if self.channel.as_deref() == Some(channel.as_str()) {
                    self.request_ack(&channel);
                    if !(refetched && joined) {
                        self.scroll_to_newest(tx);
                    }
                }
            }
            Event::Acked { channel, message } => {
                if self
                    .ack_pending
                    .get(&channel)
                    .is_some_and(|pending| !snowflake_cmp(pending, &message).is_gt())
                {
                    self.ack_pending.remove(&channel);
                }
                // An ack sent before "mark unread" must not undo it.
                if self.manual_unread.as_deref() != Some(channel.as_str()) {
                    let marker = self.read_markers.entry(channel.clone()).or_default();
                    if marker.is_empty() || snowflake_cmp(&message, marker).is_gt() {
                        *marker = message.clone();
                    }
                    if self
                        .latest_message_ids
                        .get(&channel)
                        .is_none_or(|latest| !snowflake_cmp(latest, &message).is_gt())
                    {
                        self.mention_counts.insert(channel.clone(), 0);
                    }
                }
                self.reconcile_unread(&channel);
                self.request_ack(&channel);
            }
            Event::AckFailed {
                channel,
                message,
                error,
            } => {
                if self
                    .ack_pending
                    .get(&channel)
                    .is_some_and(|pending| pending == &message)
                {
                    self.ack_pending.remove(&channel);
                }
                self.notice = Some(tf!("Could not mark channel as read: {error}", error = error));
            }
            Event::Older {
                channel,
                messages,
                done,
            } => {
                // A late page must not recreate an evicted or trimmed history with a gap.
                if self.channel.as_ref() != Some(&channel) {
                    return;
                }
                self.loading_older = false;
                self.older_loaded(tx);
                if done {
                    self.exhausted.insert(channel.clone());
                }
                for m in messages {
                    self.insert_message(m);
                }
            }
            Event::OlderFailed { channel, error } => self.older_failed(&channel, error),
            Event::SearchResults {
                target,
                request,
                messages,
                total,
            } => {
                if self.panel == Some(ChannelPanel::Search)
                    && self.search_request == request
                    && self.current_search_target().as_ref() == Some(&target)
                {
                    self.search_loading = false;
                    self.search_error = None;
                    self.search_results = Some(messages);
                    self.search.total = total;
                }
            }
            Event::SearchFailed {
                target,
                request,
                error,
            } => {
                if self.panel == Some(ChannelPanel::Search)
                    && self.search_request == request
                    && self.current_search_target().as_ref() == Some(&target)
                {
                    self.search_loading = false;
                    self.search_results = None;
                    self.search_error = Some(error);
                }
            }
            Event::Pins {
                channel,
                request,
                mut messages,
            } => {
                if self.pins_request == request
                    && self.channel.as_deref() == Some(channel.as_str())
                {
                    self.pinned_messages
                        .retain(|(pinned_channel, _)| pinned_channel != &channel);
                    for message in &mut messages {
                        message.pinned = Some(true);
                        self.pinned_messages
                            .insert((channel.clone(), message.id.clone()));
                    }
                    let pinned_ids: HashSet<_> =
                        messages.iter().map(|message| message.id.as_str()).collect();
                    if let Some(cached) = self.messages.get_mut(&channel) {
                        for message in cached {
                            message.pinned = Some(pinned_ids.contains(message.id.as_str()));
                        }
                    }
                    self.pins_loading = false;
                    self.pins_loaded = true;
                    self.pins_error = None;
                    self.pins = messages;
                }
            }
            Event::PinsChanged(channel) => {
                if self.channel.as_deref() == Some(channel.as_str()) {
                    if self.panel == Some(ChannelPanel::Pins) {
                        self.load_pins(channel);
                    } else {
                        self.pins_request = self.pins_request.wrapping_add(1);
                        self.cmd(Cmd::Pins {
                            channel,
                            request: self.pins_request,
                        });
                    }
                }
            }
            Event::PinsFailed {
                channel,
                request,
                error,
            } => {
                if self.pins_request == request
                    && self.channel.as_deref() == Some(channel.as_str())
                {
                    self.pins_loading = false;
                    self.pins_loaded = false;
                    self.pins_error = Some(error);
                }
            }
            Event::PinUpdated {
                channel,
                message,
                pinned,
            } => {
                self.set_pin_state(&channel, &message, pinned);
                self.notice = Some(if pinned {
                    tr("Message pinned").into()
                } else {
                    tr("Message unpinned").into()
                });
                if self.channel.as_deref() == Some(channel.as_str()) {
                    if self.panel == Some(ChannelPanel::Pins) {
                        self.load_pins(channel);
                    } else {
                        self.pins_request = self.pins_request.wrapping_add(1);
                        self.cmd(Cmd::Pins {
                            channel,
                            request: self.pins_request,
                        });
                    }
                }
            }
            Event::Around {
                channel,
                message,
                request,
                messages,
            } => {
                if self.jump_request == request && self.channel.as_deref() == Some(channel.as_str())
                {
                    self.reserve_history(&channel);
                    self.messages.entry(channel.clone()).or_default().clear();
                    for m in messages {
                        self.insert_message(m);
                    }
                    self.loading_older = false;
                    self.history_loaded.insert(channel.clone());
                    self.request_ack(&channel);
                    tx.scroll_into_view(format!("msg-{message}"));
                    tx.focus("composer", false);
                }
            }
            Event::AroundFailed {
                channel,
                message: _,
                request,
                error,
            } => {
                if self.jump_request == request && self.channel.as_deref() == Some(channel.as_str())
                {
                    self.history_failed(tf!("Could not open message: {error}", error = error));
                }
            }
            Event::Members { guild, items } => {
                self.members.insert(guild, items);
            }
            Event::FilesInspected(files) => {
                for inspected in files {
                    let preview = inspected.preview.and_then(|bytes| {
                        self.cache
                            .as_ref()
                            .map(|cache| cache.load_scaled(bytes, 64.0, 1.0))
                    });
                    if let Some(file) = self.draft_files().find(|file| file.id == inspected.id)
                    {
                        file.name = inspected.name;
                        file.size = inspected.size;
                        file.content_type = inspected.content_type;
                        file.loading = false;
                        file.error = inspected.error;
                        file.preview = preview;
                    }
                }
            }
            Event::Message(m) => {
                if let Some(l) = self.typing.get_mut(&m.channel_id) {
                    l.retain(|t| t.0 != m.author.id);
                }
                let channel_id = m.channel_id.clone();
                let guild_id = m.guild_id.clone();
                let message_id = m.id.clone();
                let author = m.author.display().to_owned();
                let channel_name = self
                    .dms
                    .iter()
                    .chain(self.channels.values().flatten())
                    .chain(self.threads.values().flatten())
                    .find(|c| c.id == channel_id)
                    .map(Channel::title)
                    .unwrap_or_else(|| channel_id.clone());
                let is_mention = self.mentions_me(&m);
                let is_dm = self.is_dm_message(&m);
                let preview = notification_preview(&m);
                let here = self.channel.as_deref() == Some(m.channel_id.as_str());
                let is_new = !self
                    .messages
                    .get(&channel_id)
                    .is_some_and(|list| list.binary_search_by(|existing| snowflake_cmp(&existing.id, &message_id)).is_ok());
                let marked_unread = is_new && !self.is_hidden(&m.author.id) && self.mark_unread(&m);
                let ephemeral = m.is_ephemeral();
                if !ephemeral {
                    self.note_thread_message(&m, is_new);
                }
                let mine = self.is_mine(&m);
                // Around an older message the newest ones aren't loaded: adding this one would
                // hide the gap. It loads on the way back to the present.
                let away = here && self.viewing_around && !ephemeral;
                if away {
                    self.observe_latest(&channel_id, &message_id);
                }
                let inserted = !away && self.insert_message(m);
                if is_dm && !ephemeral {
                    self.note_dm_message(&channel_id, &message_id);
                }
                if inserted
                    && marked_unread
                    && self.may_alert(&channel_id, is_mention, is_dm)
                    && self.notification_mode.includes(is_dm, is_mention)
                {
                    let notification = IncomingNotification {
                        channel_id: channel_id.clone(),
                        guild_id,
                        message_id,
                        channel_name,
                        author,
                        preview,
                        is_dm,
                        is_mention,
                        expires_at: self.now + 5.0,
                        account: None,
                    };
                    self.post_system_notification(&notification);
                    crate::worker::sounds::play(crate::worker::sounds::Sound::Message);
                    self.notification = Some(notification);
                }
                if here && !away {
                    self.ack_soon(tx);
                    // The list follows its end by itself unless scrolled up to read.
                    if mine {
                        self.scroll_to_newest(tx);
                    }
                }
            }
            Event::Sent { nonce, message: m } => {
                self.start_slowmode(&m.channel_id);
                if self
                    .uploading
                    .as_ref()
                    .is_some_and(|upload| upload.nonce == nonce)
                {
                    let upload = self.uploading.take().expect("matching upload");
                    self.attachments.clear();
                    if self.draft.text.trim() == upload.draft {
                        self.draft.clear();
                    }
                    if self.replying == upload.reply_to {
                        self.replying = None;
                    }
                } else if let Some(channel) = self.background_upload(&nonce) {
                    self.end_background_upload(&channel, true);
                }
                let here = self.channel.as_deref() == Some(m.channel_id.as_str());
                let is_dm = self.is_dm_message(&m);
                let channel_id = m.channel_id.clone();
                let message_id = m.id.clone();
                if here && self.viewing_around {
                    self.jump_to_present(tx);
                } else {
                    self.insert_message(m);
                }
                if is_dm {
                    self.note_dm_message(&channel_id, &message_id);
                }
                if here {
                    if let Some(channel) = self.channel.clone() {
                        self.request_ack(&channel);
                    }
                    self.scroll_to_newest(tx);
                }
            }
            Event::Slowmode { channel, seconds } => self.note_slowmode_error(&channel, seconds),
            Event::SendFailed { nonce, error } => {
                if self
                    .uploading
                    .as_ref()
                    .is_some_and(|upload| upload.nonce == nonce)
                {
                    self.uploading = None;
                } else if let Some(channel) = self.background_upload(&nonce) {
                    self.end_background_upload(&channel, false);
                }
                self.notice = Some(tf!("Send failed: {error}", error = error));
            }
            Event::MessageUpdate {
                channel,
                id,
                content,
                edited,
                pinned,
                embeds,
                flags,
                attachments,
            } => {
                self.apply_update(&channel, &id, content, edited, pinned, embeds);
                if let Some(m) = self
                    .messages
                    .get_mut(&channel)
                    .and_then(|l| l.iter_mut().find(|m| m.id == id))
                {
                    if let Some(flags) = flags {
                        m.flags = flags;
                    }
                    if let Some(attachments) = attachments {
                        m.attachments = attachments;
                    }
                }
            }
            Event::CallsRestart => self.calls_restart(),
            Event::Session(id) => self.slash.session = Some(id),
            Event::CommandIndex { source, result } => {
                self.apply_command_index(source, result);
            }
            Event::CommandIndexStale(guild) => self.drop_command_index(&guild),
            Event::GuildRoles { guild, result } => self.apply_roles(guild, result),
            Event::Interaction(update) => self.apply_interaction(update),
            Event::Gifs { query, result } => self.apply_gifs(query, result),
            Event::GifPreview { url, bytes } => {
                self.take_gif_picker_preview(&url, bytes.as_ref());
                self.apply_gif_preview(url, bytes)
            }
            Event::MessageDelete { channel, id } => self.remove_message(&channel, &id),
            Event::Reaction {
                channel,
                message,
                emoji,
                user,
                add,
                burst,
            } => self.apply_reaction(&channel, &message, emoji, &user, add, burst),
            Event::Typing {
                channel,
                user,
                name,
            } => {
                if self.me.as_ref().is_some_and(|u| u.id == user) || self.is_hidden(&user) {
                    return;
                }
                let nick = self
                    .channel_guild(&channel)
                    .and_then(|g| self.member(g, &user)?.nick.clone());
                let name = nick
                    .or(name)
                    .or_else(|| {
                        self.dms
                            .iter()
                            .flat_map(|c| c.recipients.iter())
                            .find(|u| u.id == user)
                            .map(|u| u.display().to_owned())
                    })
                    .unwrap_or_else(|| "Someone".into());
                let until = self.now + 8.0;
                let list = self.typing.entry(channel).or_default();
                match list.iter_mut().find(|t| t.0 == user) {
                    Some(t) => t.2 = until,
                    None => list.push((user, name, until)),
                }
            }
            Event::VoiceState {
                guild,
                channel,
                user,
                session,
                self_mute,
                self_deaf,
                self_stream,
                local,
            } => {
                self.voice_sounds(&user, channel.as_deref(), local);
                // A join on another client takes the call over. A leave counts only for the
                // server we are connected in: switching servers reports the old one late.
                if self.me.as_ref().is_some_and(|me| me.id == user)
                    && (channel.is_some() || (local && self.voice_guild == guild))
                {
                    let connected = channel.clone().filter(|_| local);
                    if self.voice_channel != connected {
                        self.voice_status = None;
                    }
                    self.voice_channel = connected;
                    self.self_stream = local && self_stream;
                    if local {
                        self.voice_guild = guild;
                        self.voice_muted = self_mute;
                        self.voice_deafened = self_deaf;
                    }
                }
                if self_stream && channel.is_some() {
                    self.live.insert(user.clone());
                } else {
                    self.live.remove(&user);
                }
                if let Some(channel) = channel {
                    self.voice_sessions
                        .insert(user, (Some(channel), session, self_mute, self_deaf));
                } else {
                    self.voice_sessions.remove(&user);
                }
            }
            // Streamers come from voice states; these carry nothing the UI shows.
            Event::StreamCreate(_) | Event::StreamUpdate(_) | Event::StreamServerUpdate(_) => {}
            Event::StreamDelete(stream) => {
                if self.watching_stream.as_deref() == stream["stream_key"].as_str() {
                    self.watching_stream = None;
                }
            }
            Event::StreamWatchEnded { stream_key, error } => {
                if self.watching_stream.as_deref() == Some(stream_key.as_str()) {
                    self.watching_stream = None;
                }
                if let Some(error) = error {
                    self.notice = Some(tf!("Screen-share watch failed: {error}", error = error));
                }
            }
            Event::VoiceServer { .. } => {}
            Event::VoiceStatus(VoiceStatus::Speaking(user, on)) => self.note_speaking(user, on),
            Event::VoiceStatus(VoiceStatus::CameraFailed(why)) => self.camera_failed(&why),
            Event::VoiceStatus(status) => {
                if status != VoiceStatus::Connected {
                    self.quiet_everyone();
                }
                self.voice_status = Some(status);
            }
            Event::Download { id, progress } => self.apply_download(id, progress),
            Event::Text { url, result } => self.apply_text(&url, result),
            Event::MfaNeeded { id, request, mfa } => self.confirm_identity(id, request, &mfa, tx),
            Event::Called { id, result } => self.answer_call(id, result, tx),
            Event::Dispatch { kind, data } => {
                self.apply_dispatch(&kind, &data, tx);
            }
            Event::Online(on) => {
                self.online = on;
            }
            Event::Image { url, bytes } => {
                if self.take_lottie(&url, bytes.as_deref()) || self.take_original(&url, bytes.as_ref()) {
                    return;
                }
                if let (Some(bytes), Some(cache)) = (bytes, &self.cache) {
                    if !small_static_art(&url) {
                        self.image_seen.insert(url.clone(), self.image_clock);
                    }
                    let size = match url.strip_prefix("https://cdn.discordapp.com/") {
                        Some(path)
                            if path.starts_with("avatars/") || path.starts_with("icons/") =>
                        {
                            64.0
                        }
                        Some(path) if path.starts_with("emojis/") => 32.0,
                        _ => 400.0,
                    };
                    if is_gif_media_url(&url) {
                        let frame_count = gif_frame_count(&bytes);
                        if frame_count.is_some_and(|n| (2..=MAX_ANIMATED_GIF_FRAMES).contains(&n)) {
                            let fallback = cache.load_scaled_with_limits(
                                bytes.clone(),
                                size,
                                2.0,
                                GIF_DECODE_LIMITS.with_first_frame_only(true),
                            );
                            let animated =
                                cache.load_scaled_with_limits(bytes, size, 2.0, GIF_DECODE_LIMITS);
                            self.image_fallbacks.insert(url.clone(), fallback);
                            self.animation_controls.entry(url.clone()).or_default();
                            self.images.insert(url, animated);
                        } else {
                            // Reject malformed, single-frame, and pathological frame counts as
                            // animations, but still ask Rune for a bounded first-frame decode.
                            let static_image = cache.load_scaled_with_limits(
                                bytes,
                                size,
                                2.0,
                                GIF_DECODE_LIMITS.with_first_frame_only(true),
                            );
                            self.images.insert(url, static_image);
                        }
                    } else {
                        self.images.insert(url, cache.load_scaled(bytes, size, 2.0));
                    }
                }
            }
            Event::StreamPreview { stream_key, bytes } => {
                let Some(sharer) = stream_key.rsplit(':').next() else { return };
                if let (Some(bytes), Some(cache)) = (bytes, &self.cache) {
                    self.stream_previews.insert(sharer.to_owned(), cache.load_scaled(bytes, 400.0, 2.0));
                } else {
                    self.stream_previews.remove(sharer);
                }
            }
            Event::Error(e) => self.notice = Some(e),
            Event::ConfigChanged => {
                self.notice = crate::config::reload().err();
                i18n::choose(&crate::config::get().language);
                composing::spelling::choose();
                self.notification_mode = crate::config::get().notification_mode;
            }
        }
    }

    /// Thumbnails of the live shares in our voice channel, refetched every minute while live.
    /// Our own comes from the capture itself.
    fn refresh_stream_previews(&mut self, now: f64, tx: &mut Tx) {
        let (live, sessions, channel) = (&self.live, &self.voice_sessions, self.voice_channel.as_deref());
        let shown = |user: &String| {
            live.contains(user)
                && sessions.get(user).is_some_and(|(at, ..)| channel.is_some() && at.as_deref() == channel)
        };
        self.stream_previews.retain(|user, _| shown(user));
        self.stream_preview_requested_at.retain(|user, _| shown(user));
        let (Some(guild), Some(channel)) = (self.voice_guild.as_deref(), channel) else { return };
        let me = self.me.as_ref().map(|me| me.id.as_str());
        let due: Vec<(String, String)> = live
            .iter()
            .filter(|user| Some(user.as_str()) != me && shown(user))
            .filter(|user| self.stream_preview_requested_at.get(*user).is_none_or(|last| now - last >= 60.0))
            .map(|user| (user.clone(), format!("guild:{guild}:{channel}:{user}")))
            .collect();
        for (user, stream_key) in due {
            self.stream_preview_requested_at.insert(user, now);
            self.cmd(Cmd::FetchStreamPreview { stream_key });
        }
        if !self.stream_preview_requested_at.is_empty() {
            tx.wake_after(std::time::Duration::from_secs(60));
        }
    }

    /// Per-frame work: events, typing expiry, and announcing our own typing.
    pub fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.now = now;
        let mut changed = self.drain(tx);
        self.ack_tick(tx);
        self.refresh_stream_previews(now, tx);
        let open = self.channel.as_ref();
        self.typing.retain(|channel, list| {
            let before = list.len();
            list.retain(|t| t.2 > now);
            if Some(channel) == open {
                changed |= list.len() != before;
                if let Some(until) = list.iter().map(|t| t.2).reduce(f64::min) {
                    tx.wake_after(std::time::Duration::from_secs_f64(until - now));
                }
            }
            !list.is_empty()
        });
        if self
            .notification
            .as_ref()
            .is_some_and(|n| n.expires_at <= now)
        {
            self.notification = None;
            changed = true;
        }
        if let Some((_, until)) = &self.toast {
            if *until <= now {
                self.toast = None;
                changed = true;
            } else {
                tx.wake_after(std::time::Duration::from_secs_f64(until - now));
            }
        }
        let playing = self.players.values().filter(|p| p.is_playing()).count();
        changed |= playing != self.playing;
        self.playing = playing;
        if let Some(n) = &self.notification {
            tx.wake_after(std::time::Duration::from_secs_f64(
                (n.expires_at - now).max(0.05),
            ));
        }
        changed |= self.expire_commands(tx);
        self.play_stickers(now, tx);
        changed |= self.feature_tick(tx);
        self.sync_commands(tx);
        // Tell Discord we're typing (at most every 8 s) while the draft is growing.
        let len = self.draft.text.len();
        if len > self.typing_sent_len
            && let Some(channel) = self.channel.as_ref()
            && now - self.typing_sent_at >= 8.0
            && !self.draft.text.starts_with('/')
            && !self.is_read_only_channel()
        {
            self.typing_sent_at = now;
            self.cmd(Cmd::Typing { channel: channel.clone() });
        }
        self.typing_sent_len = len;
        changed
    }

    /// "Bob is typing…" for the open channel.
    pub fn typing_line(&self) -> String {
        let names: Vec<&str> = self
            .channel
            .as_ref()
            .and_then(|c| self.typing.get(c))
            .into_iter()
            .flatten()
            .filter(|t| t.2 > self.now)
            .map(|t| t.1.as_str())
            .collect();
        match names.as_slice() {
            [] => String::new(),
            [a] => tf!("{a} is typing…", a = a),
            [a, b] => tf!("{a} and {b} are typing…", a = a, b = b),
            _ => tr("Several people are typing…").into(),
        }
    }

    pub fn drain(&mut self, tx: &mut Tx) -> bool {
        let mut events = Vec::new();
        if let Some(w) = &self.worker {
            while let Ok(ev) = w.events.try_recv() {
                events.push(ev);
            }
        }
        let mut any = false;
        let mut rescan = false;
        for ev in events {
            match ev {
                // Presence and the like arrive constantly; only what shows redraws the window.
                Event::Dispatch { kind, data } => {
                    let changed = self.apply_dispatch(&kind, &data, tx);
                    #[cfg(target_env = "gnu")]
                    if matches!(kind.as_str(), "READY" | "READY_SUPPLEMENTAL") {
                        drop(data);
                        worker::TRIM_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    rescan |= changed;
                    any |= changed;
                }
                ev => {
                    rescan |= !matches!(ev, Event::Image { .. });
                    let ending = (ev == Event::LoggedOut).then(|| self.me.as_ref().map(|m| m.id.clone()));
                    self.apply(ev, tx);
                    any = true;
                    // What's left was for the account that ended, not for the one shown now.
                    if ending.is_some_and(|was| was != self.me.as_ref().map(|m| m.id.clone())) {
                        break;
                    }
                }
            }
        }
        if rescan || (any && self.image_seen.len() > IMAGE_HIGH_WATER) {
            self.request_images();
        }
        any
    }

    fn visible_history(&self) -> impl Iterator<Item = &Message> {
        let list = self.current_messages();
        self.visible_messages.iter().filter_map(move |id| {
            list.binary_search_by(|m| snowflake_cmp(&m.id, id)).ok().map(|at| &list[at])
        })
    }

    fn trim_images(&mut self, urls: &[String]) {
        self.image_clock += 1;
        let now = self.image_clock;
        for url in urls {
            if let Some(seen) = self.image_seen.get_mut(url) {
                *seen = now;
            }
        }
        if self.image_seen.len() <= IMAGE_HIGH_WATER {
            return;
        }
        let mut oldest: Vec<(u64, String)> = self.image_seen.iter()
            .filter(|(_, seen)| **seen < now)
            .map(|(url, seen)| (*seen, url.clone()))
            .collect();
        let excess = (self.image_seen.len() - IMAGE_TARGET).min(oldest.len());
        if excess == 0 {
            return;
        }
        oldest.select_nth_unstable(excess - 1);
        for (_, url) in oldest.into_iter().take(excess) {
            self.image_seen.remove(&url);
            self.images.remove(&url);
            self.image_fallbacks.remove(&url);
            self.animation_controls.remove(&url);
            self.requested.remove(&url);
        }
    }

    /// Fetches `url` once; Ctrl+R lets a failed one be asked for again.
    fn want_image(&mut self, url: String) {
        if !self.requested.contains(&url) {
            self.requested.insert(url.clone());
            self.cmd(Cmd::FetchImage { url });
        }
    }

    /// Asks the worker for every avatar, attachment, reaction and inline emoji image on screen.
    /// Rows report coming into view only once, so this runs again when their contents may have
    /// changed.
    pub fn request_images(&mut self) {
        if self.is_behind() {
            return;
        }
        let mut urls: Vec<String> = self.visible_images.iter().cloned().collect();
        urls.extend(
            self.guilds
                .iter()
                .filter(|g| self.visible_guilds.contains(&g.id))
                .filter_map(Guild::icon_url),
        );
        for m in self.visible_history() {
                urls.extend(self.avatar_url_here(&m.author));
                Self::content_urls(m, &mut urls);
                urls.extend(
                    m.attachments
                        .iter()
                        .filter(|a| a.has_still())
                        .map(|a| a.still_url()),
                );
                urls.extend(m.reactions.iter().filter_map(|r| r.emoji.image_url()));
                urls.extend(
                    markdown::inline_emojis(&m.content)
                        .iter()
                        .filter_map(|e| e.image_url()),
                );
                for e in &m.embeds {
                    urls.extend(e.image_preview_url());
                    urls.extend(if e.video.is_some() {
                        e.poster_url()
                    } else {
                        e.thumb_preview_url()
                    });
                }
        }
        if let Some(user) = &self.profile_user {
            urls.extend(user.avatar_url());
            urls.extend(user.banner_url());
        }
        urls.extend(self.picker_sticker_urls());
        urls.extend(self.forum_images());
        self.request_invites();
        self.trim_images(&urls);
        for url in urls {
            self.want_image(url);
        }
    }

    /// Plays or pauses an embedded video (`audio` false) or sound, creating its player on the
    /// first press.
    pub fn toggle_playback(&mut self, url: &str, audio: bool) {
        let player = self.player(url, || {
            if audio {
                Player::audio(url)
            } else {
                Player::url(url)
            }
        });
        if player.is_playing() {
            player.pause();
        } else {
            player.set_muted(false);
            player.play();
        }
    }

    /// Plays a GIF embed in `message` silently in a loop, or puts its still back. Video needs the
    /// GPU, which a window never gives back, so a GIF doesn't start by itself.
    pub fn toggle_gif(&mut self, message: &str, url: &str) {
        if self.players.remove(url).is_some() {
            self.playing_gifs.remove(url);
            return;
        }
        self.playing_gifs.insert(url.to_owned(), message.to_owned());
        self.player(url, || {
            let player = Player::video_only(url);
            player.set_looping(true);
            player
        })
        .play();
    }

    /// The messages on screen changed. Returns whether the view shows it.
    fn note_visible(&mut self, messages: HashSet<String>, divider: bool) -> bool {
        self.visible_messages = messages;
        let mut changed = std::mem::replace(&mut self.reading.divider_visible, divider) != divider;
        let (visible, players) = (&self.visible_messages, &mut self.players);
        self.playing_gifs.retain(|url, message| {
            let on = visible.contains(message);
            if !on {
                changed |= players.remove(url).is_some();
            }
            on
        });
        self.request_images();
        changed
    }

    fn player(&mut self, url: &str, create: impl FnOnce() -> Player) -> &Player {
        let waker = &self.media_waker;
        self.players.entry(url.to_owned()).or_insert_with(|| {
            let player = create();
            if let Some(waker) = waker {
                player.set_waker(waker.clone());
            }
            player
        })
    }

    pub fn toggle_folder(&mut self, id: u64) {
        if !self.open_folders.remove(&id) {
            self.open_folders.insert(id);
        }
    }
}

/// Avatars, server icons and emoji decode to at most 128 px, so keeping them costs little.
fn small_static_art(url: &str) -> bool {
    url.strip_prefix("https://cdn.discordapp.com/")
        .is_some_and(|path| ["avatars/", "icons/", "emojis/"].iter().any(|p| path.starts_with(p)))
        && !is_gif_media_url(url)
}

fn is_gif_media_url(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase()
        .ends_with(".gif")
        || url.split('?').nth(1).is_some_and(|query| {
            query
                .split('&')
                .any(|pair| pair.eq_ignore_ascii_case("format=gif"))
        })
}

/// Count GIF image descriptors without decoding them. This bounds animation work before handing
/// the bytes to Rune; malformed files and animations over the cap use Rune's static first-frame
/// path instead.
fn gif_frame_count(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 13 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    let packed = bytes[10];
    let mut pos = 13usize;
    if packed & 0x80 != 0 {
        pos = pos.checked_add(3usize.checked_shl(u32::from((packed & 0x07) + 1))?)?;
        if pos > bytes.len() {
            return None;
        }
    }
    let mut frames = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            0x3b => return Some(frames),
            0x21 => {
                pos = pos.checked_add(2)?; // extension introducer and label
                pos = skip_gif_sub_blocks(bytes, pos)?;
            }
            0x2c => {
                let descriptor_end = pos.checked_add(10)?;
                let descriptor = bytes.get(pos..descriptor_end)?;
                let image_packed = descriptor[9];
                pos = descriptor_end;
                if image_packed & 0x80 != 0 {
                    pos =
                        pos.checked_add(3usize.checked_shl(u32::from((image_packed & 0x07) + 1))?)?;
                    if pos > bytes.len() {
                        return None;
                    }
                }
                pos = pos.checked_add(1)?; // LZW minimum code size
                if pos > bytes.len() {
                    return None;
                }
                pos = skip_gif_sub_blocks(bytes, pos)?;
                frames = frames.saturating_add(1);
                if frames > MAX_ANIMATED_GIF_FRAMES {
                    return Some(frames);
                }
            }
            _ => return None,
        }
    }
    None
}

fn skip_gif_sub_blocks(bytes: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = usize::from(*bytes.get(pos)?);
        pos = pos.checked_add(1)?;
        if len == 0 {
            return Some(pos);
        }
        pos = pos.checked_add(len)?;
        if pos > bytes.len() {
            return None;
        }
    }
}

/// Chooses an animated, explicitly controlled GIF view, or the bounded static fallback if Rune's
/// animation decode failed. Other images keep the existing zero-overhead pixel path.
fn image_pixels(s: &State, url: &str) -> Option<Pixels> {
    let image = s.images.get(url)?;
    if is_gif_media_url(url) {
        if (!image.is_ready() || image.error().is_some())
            && let Some(fallback) = s.image_fallbacks.get(url)
        {
            return Some(fallback.pixels().clone());
        }
        if image.is_animated()
            && let Some(control) = s.animation_controls.get(url)
        {
            return Some(image.controlled(control));
        }
    }
    Some(image.pixels().clone())
}

fn notification_preview(m: &Message) -> String {
    if let Some(summary) = content::summary(m) {
        return summary;
    }
    let clean = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        if m.attachments.is_empty() {
            tr("New message").into()
        } else {
            tr("Sent an attachment").into()
        }
    } else if clean.chars().count() > 100 {
        format!("{}…", clean.chars().take(99).collect::<String>())
    } else {
        clean
    }
}

fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

fn name_hash(id: &str) -> usize {
    id.bytes()
        .fold(7usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize))
}

/// How an emoji is written in message content.
fn emoji_markup(e: &Emoji) -> String {
    let name = e.name.as_deref().unwrap_or("_");
    match &e.id {
        Some(id) => format!("<{}:{name}:{id}>", if e.animated { "a" } else { "" }),
        None => name.to_owned(),
    }
}

/// Case-insensitive prefix test without allocating; `needle` must already be lowercase.
fn starts_with_lower(text: &str, needle: &str) -> bool {
    let mut chars = text.chars().flat_map(char::to_lowercase);
    needle.chars().all(|n| chars.next() == Some(n))
}

fn contains_lower(text: &str, needle: &str) -> bool {
    needle.is_empty() || text.char_indices().any(|(i, _)| starts_with_lower(&text[i..], needle))
}

/// Switcher rank, lowest first: 0 the label starts with `query`, 1 it contains it, 2 every word
/// appears with at least one in the label, 3 every word is in the hint (such as the server name).
fn match_rank(query: &str, label: &str, hint: &str) -> Option<u8> {
    if starts_with_lower(label, query) {
        return Some(0);
    }
    if contains_lower(label, query) {
        return Some(1);
    }
    let mut in_label = false;
    for word in query.split_whitespace() {
        if contains_lower(label, word) {
            in_label = true;
        } else if !contains_lower(hint, word) {
            return None;
        }
    }
    Some(if in_label { 2 } else { 3 })
}

/// Discord's own palette (dark and light).
#[derive(Clone)]
pub struct Pal {
    rail: Color,
    side: Color,
    chat: Color,
    panel: Color,
    input: Color,
    composer: Color,
    hover: Color,
    selected: Color,
    text: Color,
    body: Color,
    muted: Color,
    edge: Color,
    blurple: Color,
    blurple_hover: Color,
    green: Color,
    danger: Color,
    link: Color,
    avatars: [Color; 6],
}

fn c(h: &str) -> Color {
    rune::hex(h).unwrap_or(Color::TRANSPARENT)
}


/// Wrapped lines the message composer shows before it scrolls.
const COMPOSER_MAX_LINES: usize = 8;

/// Scales a pixel size by the configured `scale`.
fn sc(x: f32) -> f32 {
    x * crate::config::get().scale
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(sc(size), weight)
}

fn body_style() -> TextStyle {
    let cfg = crate::config::get();
    let size = cfg.font_size * cfg.scale;
    let mut s = TextStyle::new(size, 400.0);
    s.line_height = size * 1.375;
    s
}

/// A round avatar with initials, coloured by the user's id.
/// `url`'s picture is fetched once the avatar comes into view; until then its initials show.
fn avatar(s: &State, name: &str, id: &str, size: f32, url: Option<String>, p: &Pal) -> El {
    let size = sc(size);
    let round = el().size(size, size).radius(size / 2.0);
    let face = match url.as_ref().and_then(|url| s.images.get(url)) {
        Some(img) => round.fill(p.hover).pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => round.center().fill(p.avatars[name_hash(id) % 6]).child(
            text(initials(name))
                .font(style(size * 0.4, 600.0))
                .color(Color::WHITE),
        ),
    };
    match url {
        // Keyed by address, so a new picture reports coming into view too.
        Some(url) => composing::emoji::wanting(face.key(format!("avatar-{url}")), url),
        None => face,
    }
}

fn divider(c: Color) -> El {
    el().w_full().h(sc(1.0)).fill(c)
}

fn divider_v(c: Color) -> El {
    el().w(sc(1.0)).h_full().fill(c)
}

fn field_label(label: &str, p: &Pal) -> El {
    text(label.to_uppercase())
        .font(style(12.0, 700.0))
        .color(p.muted)
}

fn boxed(e: El, p: &Pal) -> El {
    e.w_full()
        .h(sc(42.0))
        .padding(sc(12.0))
        .radius(sc(crate::config::get().radius))
        .fill(p.input)
}

fn labelled(label: &str, p: &Pal, e: El) -> El {
    col()
        .w_full()
        .gap(sc(8.0))
        .child(field_label(label, p))
        .child(e)
}

fn primary_button(
    key: &str,
    label: &str,
    disabled: bool,
    p: &Pal,
    on: impl Fn(&mut State) + 'static,
) -> El {
    let fill = if disabled {
        p.blurple.alpha(0.5)
    } else {
        p.blurple
    };
    el().key(key.to_owned())
        .role("button")
        .disabled(disabled)
        .w_full()
        .h(sc(44.0))
        .center()
        .radius(sc(crate::config::get().radius))
        .fill(fill)
        .hover(if disabled { fill } else { p.blurple_hover })
        .child(
            text(label.to_owned())
                .font(style(16.0, 600.0))
                .color(Color::WHITE),
        )
        .on_press(on)
}

fn link_button(key: &str, label: &str, p: &Pal, on: impl Fn(&mut State) + 'static) -> El {
    el().key(key.to_owned())
        .role("button")
        .h(sc(28.0))
        .center()
        .radius(sc(4.0))
        .child(
            text(label.to_owned())
                .font(style(14.0, 500.0))
                .color(p.link),
        )
        .on_press(on)
}

fn login_view(s: &State, dark: bool) -> El {
    let p = pal(crate::config::get().theme, dark);
    let submit = |s: &mut State| s.submit_login();
    let can = s.can_submit_login();
    let busy = s.logging_in;
    let mut form = col().w_full().gap(sc(20.0));
    let (title, sub);

    if let Some(link) = &s.account.connecting {
        (title, sub) = link.words();
        form = form.child(account::login::connecting_view(link, &p));
    } else if let Some(qr) = &s.account.qr {
        title = tr("Log in with your phone");
        sub = tr("Scan this code with Discord's app.");
        form = form.child(account::login::qr_view(qr, &p)).child(link_button("qr-back", tr("Back to login"), &p, |s: &mut State| s.stop_qr()));
    } else if let Some(m) = &s.mfa {
        title = tr("Two-factor authentication");
        let (what, hint) = if m.use_backup {
            (tr("Backup code"), tr("Enter one of the 8-character codes you saved."))
        } else if m.use_sms {
            (
                tr("SMS code"),
                if m.sms_sent {
                    tr("We texted you a code.")
                } else {
                    tr("Request a code to your phone.")
                },
            )
        } else {
            (
                tr("Authenticator code"),
                tr("Enter the 6-digit code from your authenticator app."),
            )
        };
        sub = hint;
        form = form
            .child(labelled(
                what,
                &p,
                boxed(
                    text_input(&s.mfa_code, body_style())
                        .key("mfa-code")
                        .label(what)
                        .placeholder(if m.use_backup { tr("8-character code") } else { tr("6-digit code") }, p.muted)
                        .color(p.text)
                        .on_edit(|s: &mut State| &mut s.mfa_code)
                        .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                    &p,
                ),
            ))
            .child(primary_button(
                "verify",
                if busy { tr("Verifying…") } else { tr("Verify") },
                !can,
                &p,
                submit,
            ));
        let mut links = col().w_full().gap(sc(2.0));
        if m.sms && !m.use_sms {
            links = links.child(link_button(
                "use-sms",
                tr("Use SMS instead"),
                &p,
                |s: &mut State| {
                    if let Some(m) = &mut s.mfa {
                        m.use_sms = true;
                        m.sms_sent = false;
                        let ticket = m.ticket.clone();
                        s.mfa_code.clear();
                        s.cmd(Cmd::SendSms { ticket });
                    }
                },
            ));
        }
        if m.use_sms && !m.sms_sent {
            links = links.child(link_button(
                "send-sms",
                tr("Text me a code"),
                &p,
                |s: &mut State| {
                    if let Some(m) = &s.mfa {
                        let ticket = m.ticket.clone();
                        s.cmd(Cmd::SendSms { ticket });
                    }
                },
            ));
        }
        if m.use_sms && m.totp {
            links = links.child(link_button(
                "use-totp",
                tr("Use authenticator app"),
                &p,
                |s: &mut State| {
                    if let Some(m) = &mut s.mfa {
                        m.use_sms = false;
                        s.mfa_code.clear();
                    }
                },
            ));
        }
        if m.backup && !m.use_backup {
            links = links.child(link_button("use-backup", tr("Use a backup code"), &p, |s: &mut State| {
                if let Some(m) = &mut s.mfa {
                    m.use_backup = true;
                    s.mfa_code.clear();
                }
            }));
        }
        if m.use_backup && (m.totp || m.sms) {
            links = links.child(link_button("no-backup", tr("Use a code from your phone"), &p, |s: &mut State| {
                if let Some(m) = &mut s.mfa {
                    m.use_backup = false;
                    s.mfa_code.clear();
                }
            }));
        }
        if m.webauthn.is_some() {
            links = links.child(link_button("use-key", tr("Use a security key (type its PIN above if it has one)"), &p, |s: &mut State| {
                if let Some(m) = &s.mfa
                    && let Some(challenge) = m.webauthn.clone()
                {
                    let (ticket, pin) = (m.ticket.clone(), s.mfa_code.text.trim().to_owned());
                    s.mfa_code.clear();
                    s.login_error = None;
                    s.use_security_key(&challenge, &ticket, &pin);
                }
            }));
        }
        links = links.child(link_button(
            "mfa-back",
            tr("Back to login"),
            &p,
            |s: &mut State| {
                s.mfa = None;
                s.mfa_code.clear();
                s.login_error = None;
            },
        ));
        form = form.child(links);
    } else {
        title = tr("Welcome back!");
        sub = match s.login_mode {
            LoginMode::Email => tr("We're so excited to see you again!"),
            LoginMode::Token => tr("Paste a token to continue."),
        };
        match s.login_mode {
            LoginMode::Email => {
                form = form
                    .child(labelled(
                        tr("Email or phone number"),
                        &p,
                        boxed(
                            text_input(&s.email, body_style())
                                .key("email")
                                .label(tr("Email"))
                                .placeholder("you@example.com", p.muted)
                                .color(p.text)
                                .on_edit(|s: &mut State| &mut s.email)
                                .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                            &p,
                        ),
                    ))
                    .child(labelled(
                        tr("Password"),
                        &p,
                        boxed(
                            secret_input(&s.password, body_style())
                                .key("password")
                                .label(tr("Password"))
                                .color(p.text)
                                .on_secret_edit(|s: &mut State| &mut s.password)
                                .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                            &p,
                        ),
                    ));
            }
            LoginMode::Token => {
                form = form.child(labelled(
                    tr("Discord token"),
                    &p,
                    boxed(
                        text_input(&s.token_input, body_style())
                            .key("token")
                            .label(tr("Discord token"))
                            .placeholder(tr("Paste your token"), p.muted)
                            .color(p.text)
                            .on_edit(|s: &mut State| &mut s.token_input)
                            .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                        &p,
                    ),
                ));
            }
        }
        form = form.child(primary_button(
            "login",
            if busy { tr("Logging in…") } else { tr("Log in") },
            !can,
            &p,
            submit,
        ));
        let (label, next) = match s.login_mode {
            LoginMode::Email => (tr("Have a token? Paste it instead"), LoginMode::Token),
            LoginMode::Token => (tr("Log in with email instead"), LoginMode::Email),
        };
        form = form.child(link_button(
            "switch-mode",
            label,
            &p,
            move |s: &mut State| {
                s.login_mode = next;
                s.login_error = None;
            },
        ))
        .child(link_button("qr-login", tr("Log in with a QR code"), &p, |s: &mut State| s.start_qr()));
        if s.has_other_accounts() {
            form = form.child(link_button("account-back", tr("Back to your account"), &p, |s: &mut State| s.back_to_account(&mut Tx::default())));
        }
    }
    if let Some(e) = &s.login_error {
        form = form.child(
            el().w_full()
                .padding(sc(12.0))
                .radius(sc(4.0))
                .fill(p.danger.alpha(0.14))
                .child(
                    text(e.clone())
                        .font(style(14.0, 500.0))
                        .color(p.danger)
                        .w_full()
                        .wrap(),
                ),
        );
    }

    let card = col()
        .w(sc(480.0))
        .padding(sc(32.0))
        .gap(sc(22.0))
        .radius(sc(8.0))
        .fill(p.chat)
        .shadow(sc(8.0), sc(40.0), Color::BLACK.alpha(0.35))
        .child(
            col()
                .w_full()
                .gap(sc(8.0))
                .items_center()
                .child(text(title).font(style(24.0, 700.0)).color(p.text))
                .child(text(sub).font(style(16.0, 400.0)).color(p.muted)),
        )
        .child(form);
    col().w_full().h_full().center().fill(p.blurple).child(card)
}

#[allow(clippy::too_many_arguments)]
fn nav_item(
    key: String,
    label: String,
    glyph: Option<&str>,
    selected: bool,
    unread: bool,
    // Mentions to count.
    badge: u64,
    muted: bool,
    p: &Pal,
    lead: Option<El>,
    on: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let hover = if selected { p.selected } else { p.hover };
    let mut r = el()
        .key(key)
        .role("button")
        .label(label.clone())
        .w_full()
        .h(sc(34.0))
        .px(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(4.0))
        .fill(if selected {
            p.selected
        } else {
            Color::TRANSPARENT
        })
        .hover(hover);
    if let Some(l) = lead {
        r = r.child(l);
    } else if let Some(glyph) = glyph {
        r = r.child(
            text(glyph.to_owned())
                .font(style(if glyph == "#" { 22.0 } else { 18.0 }, 500.0))
                .color(p.muted),
        );
    }
    let strong = selected || unread;
    r = r.child(
        text(label)
            .font(style(16.0, if unread { 700.0 } else { 500.0 }))
            .color(if strong { p.text } else if muted { p.muted.alpha(0.5) } else { p.muted })
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .max_lines(1),
    );
    if badge > 0 {
        r = r.children(notify::badge_view(badge));
    } else if unread && !selected {
        r = r.child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(p.text));
    }
    r.on_press(on)
}

fn notification_banner(s: &State, p: &Pal) -> Option<El> {
    let n = s.notification.as_ref().filter(|_| !s.hides_personal())?;
    let channel = s
        .dms
        .iter()
        .chain(s.channels.values().flatten())
        .find(|c| c.id == n.channel_id);
    let title = channel
        .map(Channel::title)
        .unwrap_or_else(|| n.channel_name.clone());
    let place = if n.is_dm {
        format!("@{title}")
    } else {
        format!("#{title}")
    };
    let kind = if n.is_mention {
        tr("Mention")
    } else if n.is_dm {
        tr("Direct message")
    } else {
        tr("New message")
    };
    let channel_id = n.channel_id.clone();
    let guild_id = n.guild_id.clone();
    let to = n.account.as_ref().map_or(String::new(), |a| format!(" ({})", a.1));
    let account = n.account.as_ref().map(|a| a.0.clone());
    Some(
        el().key("incoming-notification")
            .role("button")
            .label(tf!("Open {place}", place = place))
            .w_full()
            .padding(sc(10.0))
            .radius(sc(6.0))
            .fill(p.blurple.alpha(0.14))
            .hover(p.blurple.alpha(0.24))
            .child(
                col()
                    .w_full()
                    .gap(sc(2.0))
                    .child(
                        text(tf!("{kind} · {author} in {place}{to}", kind = kind, author = n.author, place = place, to = to))
                            .font(style(13.0, 700.0))
                            .color(if n.is_mention { p.blurple } else { p.text }),
                    )
                    .child(
                        text(n.preview.clone())
                            .font(style(13.0, 400.0))
                            .color(p.muted)
                            .w_full()
                            .wrap(),
                    ),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if account.as_deref().is_none_or(|a| s.switch_to(a, tx)) {
                    s.open_notification(&channel_id, guild_id.as_deref(), tx)
                }
            }),
    )
}

/// A rail tile beside its pill: tall when selected, short when unread.
fn rail_row(tile: El, selected: bool, unread: bool, badge: u64, p: &Pal) -> El {
    let mark = el()
        .w(sc(4.0))
        .h(if selected {
            40.0
        } else if unread {
            14.0
        } else {
            0.0
        })
        .radius(sc(2.0))
        .fill(p.text);
    row()
        .w_full()
        .center_y()
        .gap(sc(8.0))
        .child(mark)
        .child(el().child(tile).children(notify::badge_view(badge).map(|b| {
            el().pin(None, None, Some(-sc(4.0)), Some(-sc(4.0))).child(b)
        })))
}

fn ready_icon<'a>(s: &'a State, g: &Guild) -> Option<&'a Image> {
    g.icon_url()
        .and_then(|url| s.images.get(&url))
        .filter(|img| img.is_ready() && img.error().is_none())
}

/// Has a server's icon fetched when its tile comes into view.
fn wanting_icon(tile: El, guild: &str) -> El {
    let guild = guild.to_owned();
    tile.on_visible(move |s: &mut State, on, _: &mut Tx| {
        if on {
            s.visible_guilds.insert(guild.clone());
            s.request_images();
        } else {
            s.visible_guilds.remove(&guild);
        }
    })
}

/// An 18 px server icon inside a closed folder.
fn mini_icon(s: &State, g: &Guild, p: &Pal) -> El {
    let tile = el().size(sc(18.0), sc(18.0)).radius(sc(9.0)).fill(p.chat);
    let tile = match ready_icon(s, g) {
        Some(img) => tile.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => tile.center().child(
            text(g.name.chars().take(1).collect::<String>())
                .font(style(10.0, 700.0))
                .color(p.text),
        ),
    };
    wanting_icon(tile, &g.id)
}

/// A server folder: closed, a tile of its first four icons that carries their unread state;
/// open, a tinted column with a folder tile over each server.
fn folder_view(
    s: &State,
    p: &Pal,
    id: u64,
    folder: &GuildFolder,
    members: &[&Guild],
    server: impl Fn(&Guild) -> El,
) -> El {
    let open = s.open_folders.contains(&id);
    let color = folder.color.map_or(p.blurple, rgb);
    let name = match &folder.name {
        Some(name) => name.clone(),
        None => members
            .iter()
            .map(|g| g.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    };
    let glyph = if open {
        col()
            .child(el().w(sc(10.0)).h(sc(4.0)).radius(sc(1.0)).fill(color))
            .child(el().w(sc(24.0)).h(sc(16.0)).radius(sc(3.0)).fill(color))
    } else {
        col()
            .gap(sc(2.0))
            .children(members.chunks(2).take(2).map(|pair| {
                row()
                    .gap(sc(2.0))
                    .children(pair.iter().map(|g| mini_icon(s, g, p)))
            }))
    };
    let tile = el()
        .key(format!("folder-{id}"))
        .role("button")
        .label(tf!("Folder {name}", name = name))
        .expanded(open)
        .size(sc(48.0), sc(48.0))
        .radius(sc(16.0))
        .center()
        .fill(color.alpha(0.3))
        .on_press(move |s: &mut State| s.toggle_folder(id))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.folder_menu(id)))
        .on_drag_payload(move |_: &State| Some(rune::DragPayload::new(servers::RailDrag::Folder(id))))
        .drag_preview_label(tr("Folder"))
        .on_payload_drop(move |s: &mut State, payload, _, _| {
            if let Some(d) = payload.downcast_ref::<servers::RailDrag>() {
                s.drop_on_rail(d, &servers::RailDrag::Folder(id));
            }
        })
        .child(glyph);
    let channels = || {
        members
            .iter()
            .flat_map(|g| s.channels.get(&g.id).into_iter().flatten())
    };
    let header = rail_row(
        tile,
        !open
            && members
                .iter()
                .any(|g| s.guild.as_deref() == Some(g.id.as_str())),
        !open && channels().any(|c| s.has_unread(c)),
        if open { 0 } else { members.iter().map(|g| s.guild_badge(&g.id)).sum() },
        p,
    );
    if !open {
        return header;
    }
    col()
        .w_full()
        .py(sc(4.0))
        .gap(sc(8.0))
        .radius(sc(16.0))
        .fill(color.alpha(0.12))
        .child(header)
        .children(members.iter().map(|g| server(g)))
}

fn rail_view(s: &State, p: &Pal, width: f32) -> El {
    // Where the chat and rail colours match (AMOLED), tiles need their own shade to show.
    let tile_fill = if p.chat == p.rail { p.composer } else { p.chat };
    let btn = |id: &str,
               label: &str,
               icon: Option<&Image>,
               selected: bool,
               unread: bool,
               badge: u64| {
        let picked = id.to_owned();
        let tile = el()
            .key(format!("guild-{id}"))
            .role("button")
            .label(label.to_owned())
            .size(sc(48.0), sc(48.0))
            .radius(sc(if selected { 16.0 } else { 24.0 }))
            .on_press(move |s: &mut State, tx: &mut Tx| s.visit_guild(&picked, tx));
        let tile = if id == DMS {
            tile
        } else {
            let id = id.to_owned();
            let here = servers::RailDrag::Server(id.clone());
            let dragged = here.clone();
            tile.on_secondary_press(move |s: &mut State, at, _: &mut Tx| {
                s.open_menu(at, s.guild_menu(&id))
            })
            .on_drag_payload(move |_: &State| Some(rune::DragPayload::new(dragged.clone())))
            .drag_preview_label(label.to_owned())
            .on_payload_drop(move |s: &mut State, payload, _, _| {
                if let Some(d) = payload.downcast_ref::<servers::RailDrag>() {
                    s.drop_on_rail(d, &here);
                }
            })
        };
        let tile = if id == DMS { tile } else { wanting_icon(tile, id) };
        let tile = match icon {
            Some(img) => tile.fill(tile_fill).pixels_fit(img.pixels(), SurfaceFit::Fill),
            None => {
                let initial = match id {
                    DMS => "DM".to_owned(),
                    _ => initials(label),
                };
                tile.center()
                    .fill(if selected { p.blurple } else { tile_fill })
                    .hover(p.blurple)
                    .child(
                        text(initial)
                            .font(style(if id == DMS { 16.0 } else { 18.0 }, 600.0))
                            .color(if selected { Color::WHITE } else { p.text }),
                    )
            }
        };
        rail_row(tile, selected, unread, badge, p)
    };
    let server = |g: &Guild| {
        let chans = s.channels.get(&g.id).map_or(&[][..], Vec::as_slice);
        btn(
            &g.id,
            &g.name,
            ready_icon(s, g),
            s.guild.as_deref() == Some(g.id.as_str()),
            chans.iter().any(|c| s.has_unread(c)),
            s.guild_badge(&g.id),
        )
    };
    let mut rail = col()
        .key("rail")
        .w(width)
        .h_full()
        .py(sc(12.0))
        .gap(sc(8.0))
        .fill(p.rail)
        .scroll(ScrollSpec::default());
    rail = rail.child(btn(
        DMS,
        tr("Direct Messages"),
        None,
        matches!(s.guild.as_deref(), Some(DMS | FRIENDS)),
        s.dms_unread(),
        s.dms_badge(),
    ));
    rail = rail.child(
        row()
            .w_full()
            .center()
            .child(el().w(sc(32.0)).h(sc(2.0)).radius(sc(1.0)).fill(p.hover)),
    );
    for item in folders::rail_items(&s.guilds, &s.guild_folders) {
        rail = rail.child(match item {
            RailItem::Server(g) => server(g),
            RailItem::Folder {
                id,
                folder,
                members,
            } => folder_view(s, p, id, folder, &members, server),
        });
    }
    if s.me.is_some() {
        let tile = el()
            .key("add-server")
            .role("button")
            .label(tr("Join or create a server"))
            .help(tr("Join or create a server"))
            .focusable(true)
            .size(sc(48.0), sc(48.0))
            .center()
            .radius(sc(24.0))
            .fill(tile_fill)
            .hover(p.hover)
            .child(rune::icon(&icons::PLUS, sc(22.0)).color(p.green))
            .on_press(|s: &mut State, tx: &mut Tx| {
                let at = tx.press_point().map_or(rune::PointerPress { x: 60.0, y: 300.0 }, |p| p.window());
                s.open_menu(at, s.add_server_menu())
            });
        rail = rail.child(rail_row(tile, false, false, 0, p));
    }
    rail
}

fn voice_display_name(s: &State, id: &str) -> String {
    if let Some(user) = s.me.as_ref().filter(|user| user.id == id) {
        return user.display().to_owned();
    }
    if let Some(user) = s
        .members
        .values()
        .flatten()
        .find_map(|item| match item {
            crate::model::MemberItem::Member { user, .. } if user.id == id => Some(user),
            _ => None,
        })
    {
        return user.display().to_owned();
    }
    if let Some(user) = s
        .dms
        .iter()
        .flat_map(|channel| channel.recipients.iter())
        .find(|user| user.id == id)
    {
        return user.display().to_owned();
    }
    id.to_owned()
}


fn sidebar_view(s: &State, p: &Pal, width: f32) -> El {
    let friends_page = s.guild.as_deref() == Some(FRIENDS);
    let (heading, chans): (String, &[Channel]) = match s.guild.as_deref() {
        Some(FRIENDS) => (tr("Friends").into(), &[]),
        Some(DMS) | None => (tr("Direct Messages").into(), &s.dms[..]),
        Some(id) => (
            s.guilds
                .iter()
                .find(|g| g.id == id)
                .map(|g| g.name.clone())
                .unwrap_or_default(),
            s.channels.get(id).map(Vec::as_slice).unwrap_or(&[]),
        ),
    };
    let mut list = col().w_full().gap(sc(2.0)).padding(sc(8.0));
    if friends_page {
        list = list.child(nav_item("back-to-dms".into(), tr("Direct Messages").into(), Some("‹"), false, false, 0, false, p, None, |s, tx| {
            s.visit_guild(DMS, tx)
        }));
    } else if matches!(s.guild.as_deref(), Some(DMS) | None) {
        let people = rune::icon(&icons::PEOPLE, sc(20.0)).color(p.muted);
        list = list.child(nav_item("open-friends".into(), tr("Friends").into(), None, false, false, 0, false, p, Some(el().child(people)), |s, tx| {
            s.visit_guild(FRIENDS, tx)
        }));
    }
    if friends_page {
        let create = el()
            .key("create-group-dm")
            .role("button")
            .label(if s.group_dm_creating {
                tr("Creating group DM")
            } else {
                tr("Create group DM from selected friends")
            })
            .h(sc(34.0))
            .px(sc(10.0))
            .center()
            .radius(sc(4.0))
            .fill(p.blurple)
            .hover(p.blurple_hover)
            .child(
                text(if s.group_dm_creating {
                    tr("Creating…").to_owned()
                } else {
                    tf!("New group DM ({len}/{MAX_GROUP_DM_RECIPIENTS})", len = s.group_dm_selection.len(), MAX_GROUP_DM_RECIPIENTS = MAX_GROUP_DM_RECIPIENTS)
                })
                    .font(style(13.0, 600.0))
                    .color(Color::WHITE),
            )
            .on_press(|s: &mut State| s.create_group_dm());
        list = list.child(people::friends::tabs_view(s, p));
        if s.friends_tab_is_list() {
            list = list.child(create);
        }
        for relationship in s.friend_requests.iter().filter(|_| s.friends_tab_is_pending()) {
            let Some(user) = relationship.user.as_ref() else {
                continue;
            };
            let (user, request_id) = (user.clone(), user.id.clone());
            let name = user.display().to_owned();
            let accept_id = request_id.clone();
            let decline_id = request_id.clone();
            let pending = s.pending_friend_updates.contains(&request_id);
            list = list.child(
                row()
                    .key(format!("friend-request-{}", user.id))
                    .w_full()
                    .h(sc(38.0))
                    .center_y()
                    .gap(sc(4.0))
                    .child(
                        text(tf!("Request: {name}", name = name))
                            .font(style(13.0, 500.0))
                            .color(p.text)
                            .grow(1.0),
                    )
                    .child(
                        el().role("button")
                            .label(if pending {
                                tf!("Updating {name}'s friend request", name = name)
                            } else {
                                tf!("Accept {name}'s friend request", name = name)
                            })
                            .h(sc(30.0))
                            .px(sc(8.0))
                            .center()
                            .radius(sc(4.0))
                            .hover(p.hover)
                            .child(
                                text(if pending { tr("Working…") } else { tr("Accept") })
                                    .font(style(12.0, 600.0))
                                    .color(p.green),
                            )
                            .on_press(move |s: &mut State| {
                                s.respond_friend_request(&accept_id, true)
                            }),
                    )
                    .child(
                        el().role("button")
                            .label(if pending {
                                tf!("Updating {name}'s friend request", name = name)
                            } else {
                                tf!("Decline {name}'s friend request", name = name)
                            })
                            .h(sc(30.0))
                            .px(sc(8.0))
                            .center()
                            .radius(sc(4.0))
                            .hover(p.hover)
                            .child(
                                text(if pending { tr("Working…") } else { tr("Decline") })
                                    .font(style(12.0, 600.0))
                                    .color(p.danger),
                            )
                            .on_press(move |s: &mut State| {
                                s.respond_friend_request(&decline_id, false)
                            }),
                    ),
            );
        }
        if s.friends_loading && !s.friends_loaded {
            list = list.child(
                text(tr("Loading friends…"))
                    .font(style(14.0, 400.0))
                    .color(p.muted)
                    .padding(sc(8.0)),
            );
        } else if let Some(error) = &s.friends_error {
            let retry = el()
                .key("friends-retry")
                .role("button")
                .label(tr("Retry loading friends"))
                .h(sc(32.0))
                .px(sc(10.0))
                .center()
                .radius(sc(4.0))
                .fill(p.hover)
                .hover(p.selected)
                .child(text(tr("Retry")).font(style(13.0, 600.0)).color(p.link))
                .on_press(|s: &mut State| s.load_friends());
            list = list.child(
                col()
                    .w_full()
                    .gap(sc(8.0))
                    .padding(sc(8.0))
                    .child(
                        text(tf!("Could not load friends: {error}", error = error))
                            .font(style(13.0, 400.0))
                            .color(p.danger)
                            .w_full()
                            .wrap(),
                    )
                    .child(retry),
            );
        } else if s.friends_tab_is_list() && s.friends.is_empty() {
            list = list.child(
                text(if s.friends_loaded {
                    tr("No friends yet.")
                } else {
                    tr("Loading friends…")
                })
                .font(style(14.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0)),
            );
        } else {
            list = list.children(people::friends::others_view(s, p));
            for relationship in &s.friends {
                let Some(user) = relationship.user.as_ref() else {
                    continue;
                };
                if !s.friend_listed(&user.id) {
                    continue;
                }
                let (user, profile) = (user.clone(), user.clone());
                let name = relationship.nickname.clone().unwrap_or_else(|| user.display().to_owned());
                let selected = s.group_dm_selection.iter().any(|u| u.id == user.id);
                let group_user = user.clone();
                list = list.child(
                    row()
                        .key(format!("friend-{}", user.id))
                        .on_secondary_press({
                            let user = user.clone();
                            move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&user))
                        })
                        .w_full()
                        .h(sc(44.0))
                        .gap(sc(4.0))
                        .center_y()
                        .child(
                            row()
                                .role("button")
                                .label(tf!("Open DM with {name}", name = name))
                                .grow(1.0)
                                .shrink()
                                .h_full()
                                .px(sc(8.0))
                                .gap(sc(8.0))
                                .center_y()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(people::status::face(s, &user, 30.0, p))
                                .child(people::status::name_and_doing(&name, s.doing(&user.id), p.text, p))
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    s.open_dm_for(&user, tx)
                                }),
                        )
                        .child(
                            el().key(format!("group-select-{}", group_user.id))
                                .role("button")
                                .label(if selected {
                                    tf!("Remove {name} from group DM selection", name = name)
                                } else {
                                    tf!("Add {name} to group DM selection", name = name)
                                })
                                .h(sc(30.0))
                                .px(sc(7.0))
                                .center()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(
                                    text(if selected { tr("Selected") } else { tr("Group") })
                                        .font(style(12.0, 600.0))
                                        .color(p.link),
                                )
                                .on_press(move |s: &mut State| {
                                    s.toggle_group_dm_member(&group_user)
                                }),
                        )
                        // Also in the row's menu.
                        .children((!s.is_narrow()).then(|| {
                            el().key(format!("friend-profile-{}", profile.id))
                                .role("button")
                                .label(tf!("View {name}'s profile", name = name))
                                .h(sc(30.0))
                                .px(sc(8.0))
                                .center()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(text(tr("Profile")).font(style(12.0, 600.0)).color(p.link))
                                .on_press(move |s: &mut State| s.show_profile(profile.clone()))
                        })),
                );
            }
        }
    } else if chans.is_empty() {
        list = list.child(
            text(tr("Nothing here yet."))
                .font(style(14.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    }
    let dm_page = !friends_page && matches!(s.guild.as_deref(), Some(DMS) | None);
    let ordered: Vec<&Channel> = if dm_page || friends_page {
        Vec::new()
    } else {
        sidebar_order(chans, &s.collapsed)
    };
    if let Some(g) = s.guild.as_deref().filter(|g| s.guilds.iter().any(|x| x.id == *g)) {
        let count = s.upcoming(g).len();
        if count > 0 {
            let g = g.to_owned();
            let label = if count == 1 { tr("1 event").to_owned() } else { tf!("{count} events", count = count) };
            list = list.child(nav_item("server-events".into(), label, Some("◷"), false, false, 0, false, p, None, move |s, _| {
                s.open_events(&g)
            }));
        }
    }
    if dm_page {
        // Long-time users have hundreds of DMs: only the rows near the viewport are built.
        let ids: Rc<[String]> = s
            .listed_dms()
            .into_iter()
            .filter(|c| !s.hidden_by_mute(c) && s.visible(c))
            .map(|c| c.id.clone())
            .collect();
        let (keys, colors) = (ids.clone(), p.clone());
        list = list.child(
            col()
                .key("dm-rows")
                .w_full()
                .gap(sc(2.0))
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    ids.len(),
                    sc(36.0),
                    move |_: &State, i| format!("chan-{}", keys[i]).into(),
                    move |s: &State, i| {
                        s.dms.iter().find(|c| c.id == ids[i]).map_or_else(el, |c| channel_line(s, c, &colors))
                    },
                ),
        );
    }
    let ours = s.guild.as_deref().is_some_and(|g| s.may_move_channels(g));
    let arrange = |line: El, ch: &Channel| if ours && !ch.is_dm() { admin::channels::draggable(line, ch) } else { line };
    for ch in ordered {
        if s.hidden_by_mute(ch) || !s.visible(ch) {
            continue;
        }
        let id = ch.id.clone();
        if ch.is_category() {
            let shut = s.collapsed.contains(&ch.id);
            list = list.child(arrange(
                row()
                    .key(format!("cat-{}", ch.id))
                    .role("button")
                    .label(ch.title())
                    .w_full()
                    .h(sc(28.0))
                    .px(sc(6.0))
                    .gap(sc(4.0))
                    .center_y()
                    .hover(p.hover)
                    .radius(sc(4.0))
                    .child(
                        text(if shut { "▸" } else { "▾" })
                            .font(style(11.0, 600.0))
                            .color(p.muted),
                    )
                    .child(
                        text(ch.title().to_uppercase())
                            .font(style(12.0, 700.0))
                            .color(p.muted)
                            .grow(1.0),
                    )
                    .on_press(move |s: &mut State| {
                        if !s.collapsed.remove(&id) {
                            s.collapsed.insert(id.clone());
                        }
                    })
                    .on_secondary_press({
                        let id = ch.id.clone();
                        move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
                    }),
                ch,
            ));
            continue;
        }
        if ch.is_voice() {
            let mut rows = calls::voice_channel_view(s, ch, p).into_iter();
            list = list.children(rows.next().map(|line| arrange(line, ch))).children(rows);
            continue;
        }
        list = list.child(arrange(channel_line(s, ch, p), ch));
        for t in s.sidebar_threads(&ch.id) {
            let (id, menu) = (t.id.clone(), t.id.clone());
            let item = nav_item(
                format!("chan-{}", t.id),
                t.title(),
                Some("↳"),
                s.channel.as_deref() == Some(t.id.as_str()),
                s.channel_unread(&t.id) && !s.is_muted(&t.id),
                s.badge(&t.id),
                s.is_muted(&t.id),
                p,
                None,
                move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx),
            )
            .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&menu)));
            list = list.child(el().w_full().pl(sc(20.0)).child(reading::prefetching(item, &t.id)));
        }
    }
    let (me, me_id) =
        s.me.as_ref()
            .map(|u| (u.display().to_owned(), u.id.clone()))
            .unwrap_or_default();
    let user_row = row()
        .w_full()
        .h(sc(54.0))
        .px(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .fill(p.panel)
        .child({
            let picture = avatar(s, &me, &me_id, 34.0, s.me.as_ref().and_then(User::avatar_url), p);
            match &s.me {
                Some(me) => people::flair::decorated(s, me, 34.0, picture),
                None => picture,
            }
        })
        .child(
            col()
                .key("own-status")
                .role("button")
                .label(tr("Set your status"))
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(1.0))
                .radius(sc(4.0))
                .hover(p.hover)
                .child(text(me).font(style(14.0, 600.0)).color(p.text).w_full().max_lines(1))
                .child(
                    row()
                        .w_full()
                        .gap(sc(6.0))
                        .center_y()
                        .child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(if s.online {
                            status_color(s.own_status(), p)
                        } else {
                            p.muted
                        }))
                        .child(
                            text(if s.online { s.own_line() } else { tr("Connecting…").into() })
                                .font(style(12.0, 400.0))
                                .color(p.muted)
                                .w(0.0)
                                .grow(1.0)
                                .min_w(0.0)
                                .max_lines(1),
                        ),
                )
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let at = tx.press_point().map_or(rune::PointerPress { x: 90.0, y: 560.0 }, |p| p.window());
                    s.open_menu(at, s.own_menu())
                }),
        )
        .child(if s.is_narrow() {
            icons::icon_button("settings", tr("Settings"), &icons::SETTINGS, false, p, |s, _| s.screen = Screen::Settings)
        } else {
            el().key("settings")
                .role("button")
                .label(tr("Settings"))
                .h(sc(30.0))
                .px(sc(10.0))
                .center()
                .radius(sc(4.0))
                .hover(p.hover)
                .child(text(tr("Settings")).font(style(13.0, 500.0)).color(p.muted))
                .on_press(|s: &mut State| s.screen = Screen::Settings)
        });
    let voice_controls = if s.voice_channel.is_some() && s.worker.is_some()
    {
        Some(
            row()
                .w_full()
                .px(sc(8.0))
                .gap(sc(6.0))
                .child(
                    el()
                        .key("voice-mute")
                        .role("button")
                        .label(if s.voice_muted { tr("Unmute microphone") } else { tr("Mute microphone") })
                        .grow(1.0)
                        .h(sc(28.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(
                            text(if s.voice_muted { tr("Unmute") } else { tr("Mute") })
                                .font(style(12.0, 500.0))
                                .color(p.text),
                        )
                        .on_press(|s: &mut State| s.toggle_voice_mute()),
                )
                .child(
                    el()
                        .key("voice-deafen")
                        .role("button")
                        .label(if s.voice_deafened { tr("Undeafen") } else { tr("Deafen") })
                        .grow(1.0)
                        .h(sc(28.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(
                            text(if s.voice_deafened { tr("Undeafen") } else { tr("Deafen") })
                                .font(style(12.0, 500.0))
                                .color(p.text),
                        )
                        .on_press(|s: &mut State| s.toggle_voice_deafen()),
                ),
        )
    } else {
        None
    };
    let mut panel = col().w_full().fill(p.panel).child(user_row).child(
        row().w_full().px(sc(8.0)).pb(sc(8.0)).child(
            el().key("panel-logout")
                .role("button")
                .label(tr("Log out"))
                .grow(1.0)
                .h(sc(28.0))
                .center()
                .radius(sc(4.0))
                .fill(p.danger.alpha(0.18))
                .hover(p.danger.alpha(0.3))
                .child(text(tr("Log out")).font(style(13.0, 600.0)).color(p.danger))
                .on_press(|s: &mut State| s.logout()),
        ),
    );
    if let Some(controls) = voice_controls {
        let (status, tone) = match &s.voice_status {
            None | Some(VoiceStatus::Connecting) => (tr("Voice connecting…").to_owned(), p.muted),
            Some(VoiceStatus::Connected | VoiceStatus::Speaking(..) | VoiceStatus::CameraFailed(_)) => (tr("Voice connected").to_owned(), p.green),
            Some(VoiceStatus::Retrying(why)) => (tf!("Voice reconnecting: {why}", why = why), p.danger),
            Some(VoiceStatus::Failed(why)) => (tf!("Voice failed: {why}", why = why), p.danger),
        };
        panel = panel
            .child(
                row()
                    .w_full()
                    .px(sc(8.0))
                    .pb(sc(4.0))
                    .child(
                        el().key("call-show")
                            .role("button")
                            .label(tr("Show the call"))
                            .w_full()
                            .radius(sc(4.0))
                            .hover(p.hover)
                            .child(text(status).font(style(12.0, 500.0)).color(tone).w_full().wrap())
                            .on_press(|s: &mut State| s.show_call(!s.call_shown())),
                    ),
            )
            .child(controls)
            .child(el().w_full().px(sc(8.0)).pb(sc(8.0)).child(video::call_buttons(s, p)));
    }
    col()
        .w(width)
        .h_full()
        .fill(p.side)
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .pl(sc(16.0))
                .pr(sc(8.0))
                .gap(sc(2.0))
                .center_y()
                .child(text(heading).font(style(16.0, 700.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                .children(admin::settings::header_buttons(s, p)),
        )
        .child(divider(p.edge))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .shrink()
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(panel)
}

/// A text channel, forum or DM in the sidebar, fetched ahead when the pointer rests on it.
// Out of line for `benches/view_instructions.rs`: DM rows build during layout, outside `view`.
#[inline(never)]
fn channel_line(s: &State, ch: &Channel, p: &Pal) -> El {
    let lead = ch.is_dm().then(|| match &ch.recipients[..] {
        [u] if ch.kind == 1 => people::status::face(s, u, 28.0, p),
        _ => avatar(s, &ch.title(), &ch.id, 28.0, ch.icon_url(), p),
    });
    let glyph = if ch.is_forum() {
        Some("▤")
    } else if ch.is_dm() {
        None
    } else {
        Some("#")
    };
    let id = ch.id.clone();
    let line = nav_item(
        format!("chan-{}", ch.id),
        ch.title(),
        glyph,
        s.channel.as_deref() == Some(ch.id.as_str()),
        s.has_unread(ch),
        s.channel_badge(ch),
        s.is_muted_channel(ch),
        p,
        lead,
        move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx),
    )
    .on_secondary_press({
        let id = ch.id.clone();
        move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
    });
    reading::prefetching(line, &ch.id)
}

fn cfg_code_size() -> f32 {
    let cfg = crate::config::get();
    (cfg.font_size - 1.0).max(10.0) * cfg.scale
}

fn code_color(kind: markdown::CodeKind, p: &Pal) -> Color {
    match kind {
        markdown::CodeKind::Keyword => p.blurple,
        markdown::CodeKind::String => p.green,
        markdown::CodeKind::Number => p.danger,
        markdown::CodeKind::Comment => p.muted,
        markdown::CodeKind::Function => p.link,
        markdown::CodeKind::Type => p.blurple_hover,
        markdown::CodeKind::Punctuation => p.muted,
    }
}

/// Discord markdown as styled, link-aware text.
fn markdown_el(s: &State, scope: &str, src: &str, mentions: &[User], p: &Pal) -> El {
    let resolve = |kind: char, id: &str| s.mention_name(kind, id, mentions);
    let (shown, runs) = markdown::parse(src, &resolve);
    let mut spans = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    for r in &runs {
        let f = r.flags;
        let mut sp = Span::new(r.start, r.end);
        if s.spoiler_hidden(scope, src, f.spoiler) {
            // Invisible until pressed, links and mentions included.
            spans.push(sp.color(Color::TRANSPARENT).bg(p.muted.alpha(0.55), 3.0));
            let key = reading::spoiler_key(scope, src, f.spoiler);
            links.push(Link::new(r.start..r.end, format!("spoiler:{key}")));
            continue;
        }
        if f.spoiler != 0 || f.time {
            sp = sp.bg(p.hover, 3.0);
        }
        if f.bold {
            sp = sp.bold();
        }
        if f.italic {
            sp = sp.italic();
        }
        if f.underline {
            sp = sp.underline(p.body);
        }
        if f.code {
            sp = sp.mono().bg(p.rail, 3.0);
        }
        if f.link {
            sp = sp.color(p.link).underline(p.link);
            let url = r
                .href
                .clone()
                .unwrap_or_else(|| shown[r.start..r.end].to_owned());
            links.push(Link::new(r.start..r.end, url.clone()).href(url));
        }
        if f.mention {
            let target = r.href.as_deref().unwrap_or("");
            let color = target
                .strip_prefix("mention:&")
                .and_then(|id| s.role(id))
                .filter(|role| role.color != 0)
                .map_or(p.link, |role| rgb(role.color));
            sp = sp.color(color).bg(color.alpha(0.18), 1.0).weight(500.0);
            if !target.is_empty() && !target.starts_with("mention:&") {
                links.push(Link::new(r.start..r.end, target.to_owned()));
            }
        }
        if f.strike {
            strikes.push((r.start, r.end, None));
        }
        spans.push(sp);
    }
    let mut t = rich(shown, spans)
        .font(body_style())
        .color(p.body)
        .w_full()
        .wrap_anywhere();
    let hidden = |r: &markdown::Run| s.spoiler_hidden(scope, src, r.flags.spoiler);
    for r in runs.iter().filter(|r| r.emoji.is_some() && !hidden(r)) {
        let emoji = r.emoji.as_ref().expect("filtered emoji run");
        if let Some(img) = emoji.image_url().and_then(|url| s.images.get(&url)) {
            let size = body_style().size * 1.1;
            t = t.inline_image(
                r.start..r.end,
                InlineImage::new(img.pixels().clone(), size, size * 0.82, size * 0.18)
                    .label(emoji.label()),
            );
        }
    }
    for l in links {
        t = t.link(l);
    }
    t = t.on_link(|s: &mut State, url: &str, tx: &mut Tx| s.follow_link(url, tx));
    if !strikes.is_empty() {
        t = t.strikes(strikes);
    }
    t
}

fn rgb(c: u32) -> Color {
    Color::srgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn is_web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// A rich embed: colour bar, author/provider, title link, description, fields, media. Media
/// with no text of its own (a bare image, GIF, video or audio link) is drawn without the card.
fn embed_view(s: &State, message: &str, e: &Embed, p: &Pal) -> El {
    if e.is_bare()
        && let Some(media) = embed_media(s, message, e, p)
    {
        return media;
    }
    let mut inner = col().grow(1.0).shrink().gap(sc(6.0)).padding(sc(12.0));
    if let Some(n) = e
        .provider
        .as_ref()
        .and_then(|x| x.name.as_deref())
        .filter(|_| e.author.is_none())
    {
        inner = inner.child(text(n.to_owned()).font(style(12.0, 500.0)).color(p.muted));
    }
    if let Some(n) = e.author.as_ref().and_then(|x| x.name.as_deref()) {
        inner = inner.child(text(n.to_owned()).font(style(13.0, 600.0)).color(p.text));
    }
    if let Some(t) = &e.title {
        let mut title = text(t.clone())
            .font(style(16.0, 700.0))
            .color(if e.url.is_some() { p.link } else { p.text })
            .w_full()
            .wrap();
        if let Some(url) = e.url.clone().filter(|u| is_web_url(u)) {
            title = title
                .link(Link::new(0..t.len(), url.clone()).href(url))
                .on_link(|s: &mut State, u: &str, tx: &mut Tx| s.follow_link(u, tx));
        }
        inner = inner.child(title);
    }
    if let Some(d) = e.description.as_deref().filter(|d| !d.is_empty()) {
        inner = inner.child(markdown_el(s, "embed", d, &[], p));
    }
    for f in &e.fields {
        inner = inner.child(
            col()
                .w_full()
                .gap(sc(2.0))
                .child(
                    text(f.name.clone())
                        .font(style(13.0, 700.0))
                        .color(p.text)
                        .w_full()
                        .wrap(),
                )
                .child(markdown_el(s, "embed", &f.value, &[], p)),
        );
    }
    if let Some(media) = embed_media(s, message, e, p) {
        inner = inner.child(media);
    }
    if let Some(t) = e.footer.as_ref().and_then(|f| f.text.as_deref()) {
        inner = inner.child(text(t.to_owned()).font(style(12.0, 500.0)).color(p.muted));
    }
    let mut card = row()
        .w_full()
        .radius(sc(4.0))
        .fill(p.rail)
        .child(el().w(sc(4.0)).h_full().fill(e.color.map_or(p.hover, rgb)))
        .child(inner);
    // The side thumbnail; a video shows it as its still instead.
    if e.video.is_none()
        && let Some(pixels) = e.thumb_preview_url().and_then(|url| image_pixels(s, &url))
    {
        card = card.child(
            col().padding(sc(12.0)).child(
                el().size(sc(72.0), sc(72.0))
                    .radius(sc(4.0))
                    .pixels_fit(&pixels, SurfaceFit::Fit),
            ),
        );
    }
    el().w_full().max_w(sc(520.0)).child(card)
}

/// The embed's audio player, video or large picture. A thumbnail counts as the picture only when
/// the embed is nothing but media; on cards it is drawn small at the side.
fn embed_media(s: &State, message: &str, e: &Embed, p: &Pal) -> Option<El> {
    let link = e.url.as_deref().filter(|u| is_web_url(u));
    if let Some(url) = e.audio.as_ref().and_then(media_source) {
        return Some(audio_player(s, url, link, p));
    }
    if let Some(video) = &e.video {
        let poster = e.poster_url().and_then(|url| image_pixels(s, &url));
        let frame = media_frame(video.width, video.height, poster, p);
        let gif = e.kind.as_deref() == Some("gifv");
        return Some(match media_source(video) {
            Some(url) if gif => gif_player(s, message, url, frame, link, p),
            Some(url) => video_player(s, url, frame, link, p),
            // A provider's own player (YouTube and the like): open its page.
            None => {
                let frame = frame.child(play_badge());
                match link {
                    Some(link) => frame.href(link).label(tr("Open video")),
                    None => frame,
                }
            }
        });
    }
    let (media, url) = match &e.image {
        Some(image) => (image, e.image_preview_url()?),
        None if e.is_bare() => (e.thumbnail.as_ref()?, e.thumb_preview_url()?),
        None => return None,
    };
    let frame = media_frame(media.width, media.height, image_pixels(s, &url), p);
    Some(media::viewable(frame, message, url, tr("Open image")))
}

/// The address a video or sound plays from: Discord's media proxy only, like pictures.
fn media_source(media: &EmbedMedia) -> Option<&str> {
    media.proxy_url.as_deref().filter(|url| worker::is_cdn(url))
}

/// A box for embedded media at its aspect ratio: at most 400×300 and never wider than its
/// column, showing `still` once loaded.
fn media_frame(w: Option<u32>, h: Option<u32>, still: Option<Pixels>, p: &Pal) -> El {
    let [w, h] = fit_box(w.unwrap_or(400), h.unwrap_or(225), 400.0, 300.0);
    let frame = el()
        .aspect_fit(w / h)
        .max_w(sc(w))
        .max_h(sc(h))
        .radius(sc(4.0))
        .fill(p.hover);
    match still {
        Some(still) => frame.pixels_fit(&still, SurfaceFit::Fit),
        None => frame,
    }
}

fn play_badge() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .child(
            el().size(sc(48.0), sc(48.0))
                .radius(sc(24.0))
                .center()
                .fill(Color::BLACK.alpha(0.6))
                .child(text("▶").font(style(20.0, 700.0)).color(Color::WHITE)),
        )
}

fn video_surface(player: &Player) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .video(player, SurfaceFit::Fit)
}

/// A clip this machine can't play (a missing GStreamer plugin, say) links out instead.
fn playback_failed(player: Option<&Player>, link: &str, p: &Pal) -> Option<El> {
    matches!(player?.state(), PlayerState::Failed(_)).then(|| {
        text(tr("Couldn't play this here. Open in browser"))
            .font(style(13.0, 500.0))
            .color(p.link)
            .href(link)
    })
}

/// A video that plays in place: its still until pressed.
fn video_player(s: &State, url: &str, frame: El, link: Option<&str>, p: &Pal) -> El {
    let player = s.players.get(url);
    if let Some(failed) = playback_failed(player, link.unwrap_or(url), p) {
        return failed;
    }
    let playing = player.is_some_and(Player::is_playing);
    let mut frame = frame;
    if let Some(player) = player {
        frame = frame.child(video_surface(player));
    }
    if !playing {
        frame = frame.child(play_badge());
    }
    let url = url.to_owned();
    frame
        .role("button")
        .label(if playing { tr("Pause video") } else { tr("Play video") })
        .on_press(move |s: &mut State| s.toggle_playback(&url, false))
}

/// A GIF Discord serves as a video: its still until pressed, then a silent loop.
fn gif_player(s: &State, message: &str, url: &str, frame: El, link: Option<&str>, p: &Pal) -> El {
    let player = s.players.get(url);
    if let Some(failed) = playback_failed(player, link.unwrap_or(url), p) {
        return failed;
    }
    let frame = match player {
        Some(player) => frame.child(video_surface(player)),
        None => frame.child(gif_badge()),
    };
    let (message, url) = (message.to_owned(), url.to_owned());
    frame
        .role("button")
        .label(if player.is_some() { tr("Stop GIF") } else { tr("Play GIF") })
        .on_press(move |s: &mut State| s.toggle_gif(&message, &url))
}

fn gif_badge() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .child(
            el().h(sc(40.0))
                .px(sc(14.0))
                .radius(sc(20.0))
                .center()
                .fill(Color::BLACK.alpha(0.6))
                .child(text("GIF").font(style(15.0, 800.0)).color(Color::WHITE)),
        )
}

/// A sound link: a play button beside its file name.
fn audio_player(s: &State, url: &str, link: Option<&str>, p: &Pal) -> El {
    let player = s.players.get(url);
    if let Some(failed) = playback_failed(player, link.unwrap_or(url), p) {
        return failed;
    }
    let playing = player.is_some_and(Player::is_playing);
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or(path);
    let label = format!("{} {name}", if playing { tr("Pause") } else { tr("Play") });
    let source = url.to_owned();
    row()
        .w_full()
        .max_w(sc(400.0))
        .gap(sc(10.0))
        .padding(sc(10.0))
        .center_y()
        .radius(sc(8.0))
        .fill(p.hover)
        .role("button")
        .label(label)
        .on_press(move |s: &mut State| s.toggle_playback(&source, true))
        .child(
            el().size(sc(32.0), sc(32.0))
                .radius(sc(16.0))
                .center()
                .fill(p.blurple)
                .child(
                    text(if playing { "❚❚" } else { "▶" })
                        .font(style(13.0, 700.0))
                        .color(Color::WHITE),
                ),
        )
        .child(
            text(name.to_owned())
                .font(style(14.0, 500.0))
                .color(p.text)
                .grow(1.0),
        )
}

/// Message text (Discord markdown) followed by its attachments.
fn message_body(s: &State, m: &Message, p: &Pal) -> El {
    if let Some(e) = s.editing.as_ref().filter(|e| e.id == m.id) {
        let input = text_input(&e.edit, body_style())
            .key("edit-input")
            .label(tr("Edit message"))
            .color(p.text)
            .w_full()
            .padding(sc(10.0))
            .on_edit(|s: &mut State| &mut s.editing.get_or_insert_with(Editing::default).edit)
            .on_submit(|s: &mut State, tx: &mut Tx| s.commit_edit(tx));
        let mut field = col().w_full().radius(sc(6.0)).fill(p.composer);
        for a in m.attachments.iter().filter(|a| !e.removed.contains(&a.id)) {
            let id = a.id.clone();
            field = field.child(
                row()
                    .key(format!("edit-file-{id}"))
                    .w_full()
                    .gap(sc(8.0))
                    .padding(sc(10.0))
                    .child(col().w(0.0).grow(1.0).min_w(0.0).child(media::edit_preview(s, m, a, p)))
                    .child(
                        el().key(format!("edit-remove-{id}"))
                            .role("button")
                            .label(tf!("Remove {name}", name = a.shown_name()))
                            .help(tr("Remove"))
                            .focusable(true)
                            .size(sc(28.0), sc(28.0))
                            .center()
                            .radius(sc(4.0))
                            .fill(p.hover)
                            .hover(p.selected)
                            .child(text("✕").font(style(13.0, 600.0)).color(p.text))
                            .on_press(move |s: &mut State| {
                                if let Some(e) = &mut s.editing {
                                    e.removed.insert(id.clone());
                                }
                            }),
                    ),
            );
        }
        let id = m.id.clone();
        let hints = row()
            .w_full()
            .flex_wrap()
            .gap(sc(10.0))
            .center_y()
            .child(
                text(tr("Enter to save · Esc to cancel"))
                    .font(style(12.0, 400.0))
                    .color(p.muted),
            )
            .child(
                el().key("edit-delete")
                    .role("button")
                    .label(tr("Delete message"))
                    .focusable(true)
                    .px(sc(4.0))
                    .radius(sc(3.0))
                    .hover(p.danger.alpha(0.2))
                    .child(text(tr("Delete message")).font(style(12.0, 600.0)).color(p.danger))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.ask_delete_message(&id, tx)),
            );
        return col().w_full().gap(sc(4.0)).child(field.child(input)).child(hints);
    }
    let mut body = col().w_full().gap(sc(4.0));
    if m.is_loading() && m.content.is_empty() && m.embeds.is_empty() && m.attachments.is_empty() {
        body = body.child(
            text(tf!("{display} is thinking…", display = m.author.display()))
                .font(style(14.0, 400.0))
                .color(p.muted),
        );
    }
    if m.kind == 21
        && let Some(starter) = m.referenced_message.as_deref()
    {
        return message_body(s, starter, p);
    }
    // A notice's text is in its own line.
    let (content, embeds) = if m.is_notice() && m.kind != 24 {
        ("", &[][..])
    } else {
        (m.content.as_str(), m.embeds.as_slice())
    };
    body = body.children(reading::prose(s, &m.id, content, &m.mentions, p));
    body = body.children(content::parts(s, m, p));
    for e in embeds.iter().filter(|e| !e.is_empty()) {
        let covered = e.url.as_deref().and_then(|url| s.spoilered_link(&m.id, content, url));
        body = body.child(match covered {
            Some(key) => reading::cover(key, p),
            None => embed_view(s, &m.id, e, p),
        });
    }
    body = body.children(components::view::message_components(s, m, p));
    body = body.children(servers::invites::cards(s, m, p));
    if !m.reactions.is_empty() {
        let mut chips = row().gap(sc(6.0));
        for r in &m.reactions {
            let (id, emoji) = (m.id.clone(), r.emoji.clone());
            let glyph = match r.emoji.image_url().and_then(|u| s.images.get(&u)) {
                Some(img) => el()
                    .size(sc(18.0), sc(18.0))
                    .pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => text(r.emoji.label()).font(style(15.0, 500.0)).color(p.text),
            };
            let mut chip = row()
                .key(format!("react-{}-{}", m.id, r.emoji.api_key()))
                .role("button")
                .label(tf!("React {label}", label = r.emoji.label()))
                .h(sc(26.0))
                .px(sc(8.0))
                .gap(sc(6.0))
                .center_y()
                .radius(sc(6.0))
                .fill(if r.me || r.me_burst { p.blurple.alpha(0.25) } else { p.hover })
                .border(1.0, reactions::burst_color(r).unwrap_or(if r.me || r.me_burst { p.blurple } else { Color::TRANSPARENT }))
                .hover(p.selected)
                .child(glyph)
                .children((r.count_details.burst > 0).then(|| text("✦").font(style(12.0, 700.0)).color(reactions::burst_color(r).unwrap_or(p.link))))
                .child(
                    text(r.count.to_string())
                        .font(style(13.0, 600.0))
                        .color(if r.me { p.link } else { p.muted }),
                );
            // Anyone may join a reaction that is already there.
            if !s.is_closed_channel() {
                chip = chip.on_press(move |s: &mut State| s.toggle_reaction(&id, &emoji));
            }
            chips = chips.child(reactions::chip_details(s, chip, &m.id, r));
        }
        body = body.child(chips);
    }
    if m.edited_timestamp.is_some() {
        body = body.child(text("(edited)").font(style(11.0, 400.0)).color(p.muted));
    }
    body = body.children(m.attachments.iter().map(|a| media::attachment_view(s, m, a, p)));
    if s.emoji_picker
        .as_ref()
        .is_some_and(|picker| picker.message.as_deref() == Some(m.id.as_str()))
    {
        body = body.child(composing::emoji::picker_view(s, p));
    }
    if m.is_ephemeral() {
        body = body.child(ephemeral_footer(m, p));
    }
    body
}

/// Anyone may attempt to pin; Discord enforces channel permissions on the request.
fn pin_action_available(s: &State, m: &Message) -> bool {
    !m.id.is_empty()
        && !m.channel_id.is_empty()
        && s.channel.as_deref() == Some(m.channel_id.as_str())
        && !s.is_closed_channel()
        && (s.can(&m.channel_id, perm::PIN_MESSAGES) || s.can(&m.channel_id, perm::MANAGE_MESSAGES))
}

/// "Ann used /ping" above an application's reply to a command.
fn invocation_line(m: &Message, p: &Pal) -> Option<El> {
    let (user, command) = m.invocation()?;
    Some(
        row()
            .gap(sc(6.0))
            .center_y()
            .child(text("↳").font(style(13.0, 500.0)).color(p.muted))
            .child(
                text(tf!("{display} used", display = user.display()))
                    .font(style(13.0, 500.0))
                    .color(p.muted),
            )
            .child(
                text(format!("/{command}"))
                    .font(style(13.0, 600.0))
                    .color(p.link),
            ),
    )
}

/// "Only you can see this · Dismiss" under an application's private reply.
fn ephemeral_footer(m: &Message, p: &Pal) -> El {
    let id = m.id.clone();
    row()
        .gap(sc(6.0))
        .center_y()
        .child(
            text(tr("Only you can see this ·"))
                .font(style(12.0, 400.0))
                .color(p.muted),
        )
        .child(
            el().key(format!("dismiss-{}", m.id))
                .role("button")
                .label(tr("Dismiss message"))
                .focusable(true)
                .radius(sc(3.0))
                .hover(p.selected)
                .child(text(tr("Dismiss")).font(style(12.0, 600.0)).color(p.link))
                .on_press(move |s: &mut State| s.dismiss_message(&id)),
        )
}

/// The "replying to" line above a reply.
fn reply_preview(s: &State, m: &Message, p: &Pal) -> Option<El> {
    if m.kind == 21 {
        return None;
    }
    let r = m.referenced_message.as_deref()?;
    let snippet: String = r
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(90)
        .collect();
    let snippet = match content::summary(r) {
        Some(summary) => summary,
        None if snippet.is_empty() && !r.attachments.is_empty() => tr("Click to see attachment").into(),
        None => snippet,
    };
    let (channel, id) = (m.channel_id.clone(), r.id.clone());
    Some(
        row()
            .key(format!("reply-to-{}", m.id))
            .role("button")
            .label(tf!("Go to {display}'s message", display = r.author.display()))
            .radius(sc(3.0))
            .hover(p.hover)
            .on_press(move |s: &mut State, tx: &mut Tx| s.go_to_message(&channel, &id, tx))
            .gap(sc(6.0))
            .center_y()
            .child(text("↳").font(style(13.0, 500.0)).color(p.muted))
            .child(
                text(format!("@{}", s.name_here(&r.author)))
                    .font(style(13.0, 600.0))
                    .color(s.color_here(&r.author.id).unwrap_or(p.muted)),
            )
            .child(text(snippet).font(style(13.0, 400.0)).color(p.muted).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
            .w_full(),
    )
}

fn date_separator(label: &str, p: &Pal) -> El {
    row()
        .w_full()
        .px(sc(16.0))
        .py(sc(10.0))
        .gap(sc(10.0))
        .center_y()
        .child(el().grow(1.0).h(sc(1.0)).fill(p.edge))
        .child(
            text(label.to_owned())
                .font(style(12.0, 600.0))
                .color(p.muted),
        )
        .child(el().grow(1.0).h(sc(1.0)).fill(p.edge))
}

/// One row of the message list.
enum Line {
    Older,
    /// A run of `count` blocked people's messages, starting at message `at`.
    Hidden { at: usize, count: usize },
    /// The day message `at` starts.
    Date { at: usize, label: String },
    Divider,
    /// The space above message `at`, which starts a group.
    Gap { at: usize },
    Message { at: usize, first: bool },
    Newer,
}

fn message_lines(s: &State, all: &[Message]) -> Vec<Line> {
    let mut lines = Vec::with_capacity(all.len() * 2 + 2);
    lines.push(Line::Older);
    let divider = s.unread_divider().map(|(id, _)| id);
    let mut prev: Option<&Message> = None;
    // The first message of the run of blocked people's messages being passed over.
    let mut hidden: Option<&str> = None;
    for (at, m) in all.iter().enumerate() {
        if s.is_hidden(&m.author.id) {
            let start = hidden.is_none();
            let first = *hidden.get_or_insert(m.id.as_str());
            if !s.run_shown(first) {
                if start {
                    let count = all[at..].iter().take_while(|m| s.is_hidden(&m.author.id)).count();
                    lines.push(Line::Hidden { at, count });
                }
                continue;
            }
        } else {
            hidden = None;
        }
        let unread = divider == Some(m.id.as_str());
        let new_day = prev.is_none_or(|pm| pm.local_day() != m.local_day());
        if new_day {
            let label = m.date_label();
            if !label.is_empty() {
                lines.push(Line::Date { at, label });
            }
        }
        if unread {
            lines.push(Line::Divider);
        }
        let first = new_day || unread || m.starts_group_after(prev, GROUP_MINUTES);
        prev = Some(m);
        if first {
            lines.push(Line::Gap { at });
        }
        lines.push(Line::Message { at, first });
    }
    if s.viewing_around {
        lines.push(Line::Newer);
    }
    lines
}

fn line_key(line: &Line, all: &[Message]) -> String {
    let id = |at: &usize| all.get(*at).map_or("", |m| m.id.as_str());
    match line {
        Line::Older => "older".into(),
        Line::Hidden { at, .. } => format!("hidden-{}", id(at)),
        Line::Date { at, .. } => format!("date-{}", id(at)),
        Line::Divider => "divider".into(),
        Line::Gap { at } => format!("gap-{}", id(at)),
        Line::Message { at, .. } => format!("msg-{}", id(at)),
        Line::Newer => "newer".into(),
    }
}

fn message_row(s: &State, m: &Message, first: bool, p: &Pal) -> El {
    let cfg = crate::config::get();
    let gutter = if cfg.compact { 0.0 } else { cfg.avatar_size };
    let body = message_body(s, m, p);
    let line = row()
        .key(format!("msg-{}", m.id))
        .w_full()
        .gap(sc(16.0))
        .px(sc(16.0))
        .hover(p.hover.alpha(0.5))
        .hover_group();
    let line = if first {
        let mut r = line.py(sc(2.0));
        if m.is_notice() {
            r = r.child(el().w(sc(gutter)));
        } else if !cfg.compact {
            let picture = avatar(s, m.author.display(), &m.author.id, cfg.avatar_size, s.avatar_url_here(&m.author), p);
            r = r.child(people::flair::decorated(s, &m.author, cfg.avatar_size, picture));
        }
        r.child(
            col()
                .grow(1.0)
                .shrink()
                .gap(sc(2.0))
                .children(reply_preview(s, m, p))
                .children(invocation_line(m, p))
                .child(if m.is_notice() { content::notice_view(m, p) } else { name_row(s, m, p) })
                .child(body),
        )
    } else {
        let mut r = line.py(sc(1.0));
        if !cfg.compact {
            r = r.child(el().w(sc(gutter)));
        }
        r.child(col().grow(1.0).shrink().children(reply_preview(s, m, p)).child(body))
    };
    let id = m.id.clone();
    let line = line
        .children(message_toolbar::view(s, m, p))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.message_menu(&id)));
    if s.selected_message.as_deref() == Some(m.id.as_str()) || s.is_selected(&m.id) {
        line.fill(p.selected)
    } else if s.is_flashing(&m.id) {
        line.fill(p.blurple.alpha(0.25))
    } else if s.mentions_me(m) {
        line.fill(c("#f0b232").alpha(0.1)).child(
            el().pin(Some(0.0), Some(0.0), None, Some(0.0)).w(sc(3.0)).fill(c("#f0b232")),
        )
    } else {
        line
    }
}

/// Who wrote a message and when, above the first of a group.
fn name_row(s: &State, m: &Message, p: &Pal) -> El {
    let author = m.author.clone();
    row()
        .gap(sc(8.0))
        .center_y()
        .child(
            el().role("button")
                .label(tf!("View {display}'s profile", display = author.display()))
                .hover(p.hover)
                .radius(sc(3.0))
                .child(
                    text(s.name_here(&author).to_owned())
                        .font(style(crate::config::get().font_size, 600.0))
                        .color(s.color_here(&author.id).unwrap_or(p.text)),
                )
                .on_press(move |s: &mut State| s.show_profile(author.clone())),
        )
        .children(s.role_mark(&m.author.id, p))
        .children(people::flair::tag(s, &m.author, p))
        .child(text(m.clock().to_owned()).font(style(12.0, 400.0)).color(p.muted))
}

fn messages_view(s: &State, p: &Pal) -> El {
    let all = s.current_messages();
    if all.is_empty() {
        return reading::empty_view(s, p);
    }
    let lines: Rc<[Line]> = message_lines(s, all).into();
    let (keys, shown, colors) = (lines.clone(), lines.clone(), p.clone());
    let rows = col()
        .key("rows")
        .w_full()
        .max_w(sc(960.0))
        .py(sc(16.0))
        .growth(rune::GrowthSpec::default())
        .instant_changes()
        .virtual_rows(
            lines.len(),
            sc(32.0),
            move |s: &State, i| line_key(&keys[i], s.current_messages()).into(),
            move |s: &State, i| {
                let (p, all) = (&colors, s.current_messages());
                match &lines[i] {
                    Line::Older => reading::older_view(s, p),
                    Line::Hidden { at, count } => match all.get(*at) {
                        Some(m) => people::friends::hidden_run(&m.id, *count, p),
                        None => el(),
                    },
                    Line::Date { label, .. } => date_separator(label, p),
                    Line::Divider => reading::divider_view(p),
                    Line::Gap { .. } => el().h(sc(crate::config::get().message_spacing)),
                    Line::Message { at, first } => all.get(*at).map_or_else(el, |m| message_row(s, m, *first, p)),
                    Line::Newer => reading::newer_view(s, p),
                }
            },
        )
        // Enough beyond the screen to scroll into; more slows down opening a channel.
        .virtual_overscan(0.5, 0.25)
        .on_visible_rows(move |s: &mut State, rows| {
            let on = shown.get(rows).unwrap_or_default();
            let all = s.current_messages();
            let messages = on.iter().filter_map(|line| match line {
                Line::Message { at, .. } => all.get(*at).map(|m| m.id.clone()),
                _ => None,
            });
            let messages = messages.collect();
            s.note_visible(messages, on.iter().any(|line| matches!(line, Line::Divider)))
        });
    let list = col()
        .key(s.list_key())
        .w_full()
        .grow(1.0)
        .shrink()
        // Around an older message the end isn't the present, so it isn't followed.
        .scroll(ScrollSpec { stick_bottom: !s.viewing_around })
        .scroll_edge_fade(16.0)
        // Another channel's list replaces this one at once, rather than cross-fading with it.
        .transition(rune::Transition::none())
        .mount_whole()
        .child(row().w_full().justify_center().child(rows));
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .children(reading::unread_bar(s, p))
        .child(reading::observe_scroll(list))
}

/// Buttons at the end of the message box.
fn composer_tools(s: &State, p: &Pal) -> El {
    let emoji = s.emoji_picker.as_ref().is_some_and(|e| e.message.is_none());
    row()
        .gap(sc(2.0))
        .mr(6.0)
        .center_y()
        .child(
            el().key("composer-gif")
                .role("button")
                .label("GIFs")
                .help("GIFs")
                .focusable(true)
                .size(sc(32.0), sc(32.0))
                .center()
                .radius(sc(4.0))
                .fill(if s.composing.gifs.is_some() { p.selected } else { Color::TRANSPARENT })
                .hover(p.hover)
                .child(text("GIF").font(style(11.0, 800.0)).color(p.muted))
                .on_press(|s: &mut State, tx: &mut Tx| s.toggle_gif_picker(tx)),
        )
        .child(icons::icon_button("composer-sticker", tr("Stickers"), &icons::STICKER, s.sticker_picker_open(), p, |s, tx| {
            s.toggle_sticker_picker(tx)
        }))
        .child(icons::icon_button("composer-emoji", tr("Emoji"), &icons::EMOJI, emoji, p, |s, tx| {
            s.toggle_composer_emoji_picker(tx)
        }))
}

/// First line of the channel topic, shortened.
fn topic_line(c: Option<&Channel>) -> String {
    let t = c
        .and_then(|c| c.topic.as_deref())
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    if t.chars().count() > 90 {
        format!("{}…", t.chars().take(90).collect::<String>())
    } else {
        t.to_owned()
    }
}

fn attachment_size(size: Option<u64>) -> String {
    match size {
        None => tr("Checking size…").into(),
        Some(bytes) if bytes < 1024 => format!("{bytes} B"),
        Some(bytes) if bytes < 1024 * 1024 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        Some(bytes) => format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0)),
    }
}

fn composer_attachments(s: &State, p: &Pal) -> Option<El> {
    if s.attachments.is_empty() {
        return None;
    }
    let mut list = col().w_full().gap(sc(4.0));
    for file in &s.attachments {
        let id = file.id;
        let mut detail = col().w(0.0).grow(1.0).min_w(0.0).gap(sc(2.0)).child(
            text(format!("{} · {}", file.name, attachment_size(file.size)))
                .font(style(13.0, 500.0))
                .color(p.text)
                .w_full()
                .max_lines(1),
        );
        // Under the name where both don't fit on a line.
        let mut options = s.uploading.is_none().then(|| media::pending_buttons(s, id, p));
        if s.is_narrow() {
            detail = detail.children(options.take());
        }
        if let Some(error) = s.attachment_error(file).filter(|e| e != "Checking file…") {
            detail = detail.child(
                text(error)
                    .font(style(11.0, 500.0))
                    .color(p.danger)
                    .w_full()
                    .wrap(),
            );
        }
        let icon = match &file.preview {
            Some(img) => el()
                .size(sc(36.0), sc(36.0))
                .radius(sc(4.0))
                .pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => el()
                .size(sc(36.0), sc(36.0))
                .center()
                .radius(sc(4.0))
                .fill(p.hover)
                .child(text("▤").font(style(16.0, 500.0)).color(p.muted)),
        };
        let mut row = row()
            .key(format!("upload-file-{}", file.id))
            .w_full()
            .gap(sc(8.0))
            .px(sc(8.0))
            .py(sc(5.0))
            .center_y()
            .radius(sc(6.0))
            .fill(p.rail)
            .child(icon)
            .child(detail);
        if s.uploading.is_none() {
            row = row.children(options).child(
                el().key(format!("remove-upload-{}", file.id))
                    .role("button")
                    .label(tf!("Remove {name}", name = file.name))
                    .h(sc(28.0))
                    .px(sc(8.0))
                    .center()
                    .radius(sc(4.0))
                    .hover(p.selected)
                    .child(text("✕").font(style(13.0, 600.0)).color(p.muted))
                    .on_press(move |s: &mut State| s.remove_attachment(id)),
            );
        }
        list = list.child(row);
    }
    if s.uploading.is_some() {
        list = list.child(
            row()
                .gap(sc(8.0))
                .center_y()
                .child(text(tr("Sending…")).font(style(12.0, 400.0)).color(p.muted))
                .child(dialog::button("cancel-upload", tr("Cancel upload"), dialog::Tone::Plain, p, |s, _| {
                    s.cancel_upload()
                })),
        );
    }
    Some(list)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ResponsiveLayout {
    rail_width: f32,
    sidebar_width: f32,
    members_available: bool,
    members_visible: bool,
}

/// Windows below this width, before scale, get the tightest layout.
const NARROW: f32 = 680.0;

impl State {
    fn is_narrow(&self) -> bool {
        self.admin.width.get() < NARROW
    }
}

fn responsive_layout(width: f32, cfg: &Config) -> ResponsiveLayout {
    let scale = cfg.scale;
    let narrow = width < 900.0 * scale;
    let compact = width < NARROW * scale;
    ResponsiveLayout {
        rail_width: (if compact { 64.0 } else { cfg.rail_width }) * scale,
        sidebar_width: (if compact {
            160.0
        } else if narrow {
            200.0
        } else {
            cfg.sidebar_width
        }) * scale,
        members_available: !narrow,
        members_visible: !narrow && cfg.show_members,
    }
}

fn channel_label(s: &State, id: &str) -> String {
    s.dms
        .iter()
        .chain(s.channels.values().flatten())
        .find(|c| c.id == id)
        .map(|c| {
            if c.is_dm() {
                format!("@{}", c.title())
            } else {
                format!("#{}", c.title())
            }
        })
        .unwrap_or_else(|| tf!("channel {id}", id = id))
}

fn result_snippet(m: &Message) -> String {
    if let Some(summary) = content::summary(m) {
        return summary;
    }
    let snippet: String = m
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect();
    if snippet.is_empty() {
        if !m.attachments.is_empty() {
            tr("Attachment").into()
        } else if !m.embeds.is_empty() {
            tr("Embed").into()
        } else {
            tr("(no text)").into()
        }
    } else {
        snippet
    }
}

fn search_panel(s: &State, p: &Pal) -> El {
    let dm_search = s.guild.as_deref() == Some(DMS);
    let input = text_input(&s.search_query, body_style())
        .key("search-input")
        .label(tr("Search messages"))
        .placeholder(
            if dm_search {
                tr("Search this conversation").to_owned()
            } else if s.search_in_channel {
                let title = s.current_channel().map(Channel::title).unwrap_or_default();
                tf!("Search #{title}", title = title)
            } else {
                tr("Search this server").to_owned()
            },
            p.muted,
        )
        .color(p.text)
        .grow(1.0)
        .h(sc(42.0))
        .padding(sc(12.0))
        .on_edit(|s: &mut State| &mut s.search_query)
        .on_input_change(|s: &mut State, _: &mut Tx| search::input_changed(s))
        .on_submit(|s: &mut State, _: &mut Tx| s.search());
    let form = row().w_full().gap(sc(8.0)).center_y().child(input).child(
        el().key("search-submit")
            .role("button")
            .label(tr("Search"))
            .h(sc(42.0))
            .px(sc(14.0))
            .center()
            .radius(sc(5.0))
            .fill(p.blurple)
            .hover(p.blurple_hover)
            .child(text(tr("Search")).font(style(14.0, 600.0)).color(Color::WHITE))
            .on_press(|s: &mut State| s.search()),
    );
    let mut body = col()
        .key("search-results")
        .w_full()
        .grow(1.0)
        .shrink()
        .gap(sc(6.0))
        .padding(sc(16.0))
        .scroll(ScrollSpec::default());
    if s.search_loading {
        body = body.child(
            text(tr("Searching…"))
                .font(style(14.0, 500.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    } else if let Some(error) = &s.search_error {
        body = body.child(
            text(error.clone())
                .font(style(14.0, 500.0))
                .color(p.danger)
                .w_full()
                .wrap()
                .padding(sc(8.0)),
        );
    } else if let Some(results) = &s.search_results {
        if results.is_empty() {
            body = body.child(
                text(tr("No messages found."))
                    .font(style(14.0, 400.0))
                    .color(p.muted)
                    .padding(sc(8.0)),
            );
        }
        let guild = s.guild.clone().unwrap_or_default();
        for m in results {
            let channel = m.channel_id.clone();
            let id = m.id.clone();
            let guild_for_jump = guild.clone();
            body = body.child(
                col()
                    .key(format!("search-result-{}", m.id))
                    .role("button")
                    .label(tf!("{display} in {channel_id}", display = m.author.display(), channel_id = channel_label(s, &m.channel_id)))
                    .w_full()
                    .gap(sc(4.0))
                    .padding(sc(12.0))
                    .radius(sc(6.0))
                    .fill(p.panel)
                    .hover(p.hover)
                    .child(
                        row()
                            .w_full()
                            .flex_wrap()
                            .gap(sc(8.0))
                            .center_y()
                            .child(
                                text(m.author.display().to_owned())
                                    .font(style(14.0, 600.0))
                                    .color(p.text)
                                    .grow(1.0),
                            )
                            .child(
                                text(channel_label(s, &m.channel_id))
                                    .font(style(12.0, 500.0))
                                    .color(p.link),
                            )
                            .child(
                                text(format!("{} · {}", m.date_label(), m.clock()))
                                    .font(style(11.0, 400.0))
                                    .color(p.muted),
                            ),
                    )
                    .child(
                        text(result_snippet(m))
                            .font(style(14.0, 400.0))
                            .color(p.body)
                            .w_full()
                            .wrap(),
                    )
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        s.jump_to_message(&channel, &id, Some(&guild_for_jump))
                    }),
            );
        }
    } else {
        body = body.child(
            text(if dm_search {
                tr("Search messages in this conversation. Search runs only when you submit the query.")
            } else if s.search_in_channel {
                tr("Search messages in this channel. Search runs only when you submit the query.")
            } else {
                tr("Search messages across this server. Search runs only when you submit the query.")
            })
            .font(style(14.0, 400.0))
            .color(p.muted)
            .w_full()
            .wrap()
            .padding(sc(8.0)),
        );
    }
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .px(sc(16.0))
                .gap(sc(8.0))
                .center_y()
                .child(
                    text(tr("Search messages"))
                        .font(style(16.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("search-close")
                        .role("button")
                        .label(tr("Close search"))
                        .h(sc(28.0))
                        .px(sc(10.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(text(tr("Close")).font(style(13.0, 500.0)).color(p.muted))
                        .on_press(|s: &mut State| s.close_panel()),
                ),
        )
        .child(divider(p.edge))
        .child(row().w_full().px(sc(16.0)).py(sc(12.0)).child(form))
        .child(search::toolbar_view(s, p))
        .child(body)
}

fn pins_panel(s: &State, p: &Pal) -> El {
    let mut body = col()
        .w_full()
        .grow(1.0)
        .shrink()
        .gap(sc(6.0))
        .padding(sc(16.0))
        .scroll(ScrollSpec::default());
    if s.pins_loading {
        body = body.child(
            text(tr("Loading pinned messages…"))
                .font(style(14.0, 500.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    } else if let Some(error) = &s.pins_error {
        body = body.child(
            text(error.clone())
                .font(style(14.0, 500.0))
                .color(p.danger)
                .w_full()
                .wrap()
                .padding(sc(8.0)),
        );
    } else if s.pins_loaded && s.pins.is_empty() {
        body = body.child(
            text(tr("No pinned messages in this channel."))
                .font(style(14.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    }
    for m in &s.pins {
        let channel = m.channel_id.clone();
        let id = m.id.clone();
        let unpin_channel = m.channel_id.clone();
        let unpin_id = m.id.clone();
        body = body.child(
            col()
                .key(format!("pin-{}", m.id))
                .role("button")
                .label(tf!("Pinned message from {display}", display = m.author.display()))
                .w_full()
                .gap(sc(4.0))
                .padding(sc(12.0))
                .radius(sc(6.0))
                .fill(p.panel)
                .hover(p.hover)
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(sc(8.0))
                        .center_y()
                        .child(
                            text(m.author.display().to_owned())
                                .font(style(14.0, 600.0))
                                .color(p.text)
                                .grow(1.0),
                        )
                        .child(
                            text(format!("{} · {}", m.date_label(), m.clock()))
                                .font(style(11.0, 400.0))
                                .color(p.muted),
                        )
                        .child(
                            el().key(format!("unpin-{}", m.id))
                                .role("button")
                                .label(tr("Unpin message"))
                                .h(sc(26.0))
                                .px(sc(8.0))
                                .center()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(text(tr("Unpin")).font(style(12.0, 600.0)).color(p.danger))
                                .on_press(move |s: &mut State| {
                                    s.set_message_pin(&unpin_channel, &unpin_id, false)
                                }),
                        ),
                )
                .child(
                    text(result_snippet(m))
                        .font(style(14.0, 400.0))
                        .color(p.body)
                        .w_full()
                        .wrap(),
                )
                .on_press(move |s: &mut State, _: &mut Tx| s.jump_to_message(&channel, &id, None)),
        );
    }
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .px(sc(16.0))
                .center_y()
                .child(
                    text(tr("Pinned messages"))
                        .font(style(16.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("pins-close")
                        .role("button")
                        .label(tr("Close pins"))
                        .h(sc(28.0))
                        .px(sc(10.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(text(tr("Close")).font(style(13.0, 500.0)).color(p.muted))
                        .on_press(|s: &mut State| s.close_panel()),
                ),
        )
        .child(divider(p.edge))
        .child(body)
}

fn archived_threads_panel(s: &State, p: &Pal) -> El {
    let channel = s.channel.clone().unwrap_or_default();
    let mut body = col()
        .w_full()
        .grow(1.0)
        .shrink()
        .gap(sc(6.0))
        .padding(sc(16.0))
        .scroll(ScrollSpec::default());
    let archive = s.archives.get(&channel);
    let note = |words: &str, color| text(words.to_owned()).font(style(14.0, 500.0)).color(color).w_full().wrap().padding(sc(8.0));
    if archive.is_some_and(|a| a.waiting == 0 && a.error.is_none()) && s.archived_threads.get(&channel).is_none_or(Vec::is_empty) {
        body = body.child(note(tr("No archived threads in this channel."), p.muted));
    }
    for thread in s.archived_threads.get(&channel).into_iter().flatten() {
        let id = thread.id.clone();
        let details = tf!("Started by {thread_author}", thread_author = thread_author(s, thread));
        body = body.child(
            row()
                .key(format!("archived-thread-{}", thread.id))
                .role("button")
                .label(format!("{} · {details}", thread.title()))
                .w_full()
                .gap(sc(10.0))
                .padding(sc(12.0))
                .center_y()
                .radius(sc(6.0))
                .fill(p.panel)
                .hover(p.hover)
                .child(text("◷").font(style(17.0, 600.0)).color(p.muted))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(sc(3.0))
                        .child(
                            text(thread.title())
                                .font(style(15.0, 600.0))
                                .color(p.text)
                                .w_full()
                                .wrap(),
                        )
                        .child(
                            text(details)
                                .font(style(12.0, 400.0))
                                .color(p.muted)
                                .w_full()
                                .wrap(),
                        ),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)),
        );
    }
    if let Some(archive) = archive {
        body = body.children(archive.error.as_ref().map(|error| note(error, p.danger)));
        if archive.waiting > 0 {
            body = body.child(note(tr("Loading archived threads…"), p.muted));
        } else if archive.more() {
            let label = if archive.error.is_some() { tr("Try again") } else { tr("Load more") };
            body = body.child(row().child(dialog::button("archived-more", label, dialog::Tone::Plain, p, move |s: &mut State, _| s.load_more_archive(&channel))));
        }
    }
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .px(sc(16.0))
                .center_y()
                .child(
                    text(tr("Archived threads"))
                        .font(style(16.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("archived-close")
                        .role("button")
                        .label(tr("Close archived threads"))
                        .h(sc(28.0))
                        .px(sc(10.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(text(tr("Close")).font(style(13.0, 500.0)).color(p.muted))
                        .on_press(|s: &mut State| s.close_panel()),
                ),
        )
        .child(divider(p.edge))
        .child(body)
}

fn thread_author(s: &State, thread: &Channel) -> String {
    if let Some(author) = &thread.starter_author {
        return author.display().to_owned();
    }
    if let Some(owner) = thread.owner_id.as_deref() {
        if let Some(name) = s
            .guild
            .as_ref()
            .and_then(|g| s.members.get(g))
            .into_iter()
            .flatten()
            .find_map(|item| match item {
                MemberItem::Member { user, .. } if user.id == owner => {
                    Some(user.display().to_owned())
                }
                _ => None,
            })
        {
            return name;
        }
        return tf!("user {owner}", owner = owner);
    }
    tr("Unknown author").into()
}

fn thread_tags(forum: &Channel, thread: &Channel) -> String {
    thread
        .applied_tags
        .iter()
        .filter_map(|id| {
            forum
                .available_tags
                .iter()
                .find(|tag| tag.id == *id)
                .map(|tag| tag.name.as_str())
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn forum_view(s: &State, p: &Pal) -> El {
    let Some(forum) = s.current_channel() else {
        return el();
    };
    let forum_id = forum.id.clone();
    let mut list = col()
        .w_full()
        .grow(1.0)
        .shrink()
        .scroll(ScrollSpec::default());
    if s.creating_post {
        let title_input = text_input(&s.post_title, body_style())
            .key("forum-post-title")
            .label(tr("Post title"))
            .placeholder(tr("Post title (1–100 characters)"), p.muted)
            .color(p.text)
            .w_full()
            .h(sc(40.0))
            .padding(sc(10.0))
            .on_edit(|s: &mut State| &mut s.post_title);
        let body_input = text_input(&s.post_body, body_style())
            .key("forum-post-body")
            .label(tr("Post message"))
            .placeholder(tr("Start the conversation"), p.muted)
            .color(p.text)
            .w_full()
            .h(sc(42.0))
            .padding(sc(10.0))
            .on_edit(|s: &mut State| &mut s.post_body)
            .on_submit(|s: &mut State, _: &mut Tx| s.submit_forum_post());
        let valid = !s.post_sending
            && !s.post_title.text.trim().is_empty()
            && s.post_title.text.chars().count() <= 100
            && (!s.post_body.text.trim().is_empty() || !s.attachments.is_empty());
        let mut form = col()
            .w_full()
            .gap(sc(8.0))
            .padding(sc(12.0))
            .radius(sc(6.0))
            .fill(p.panel)
            .child(title_input)
            .child(body_input)
            .children(threads::forum::post_extras(s, forum, p));
        if let Some(error) = &s.post_error {
            form = form.child(
                text(error.clone())
                    .font(style(12.0, 500.0))
                    .color(p.danger)
                    .w_full()
                    .wrap(),
            );
        }
        form = form.child(
            row()
                .w_full()
                .gap(sc(8.0))
                .child(
                    el().key("forum-post-submit")
                        .role("button")
                        .label(if s.post_sending {
                            tr("Creating forum post")
                        } else {
                            tr("Create forum post")
                        })
                        .disabled(!valid)
                        .h(sc(32.0))
                        .px(sc(12.0))
                        .center()
                        .radius(sc(4.0))
                        .fill(if valid {
                            p.blurple
                        } else {
                            p.blurple.alpha(0.45)
                        })
                        .child(
                            text(if s.post_sending {
                                tr("Creating…")
                            } else {
                                tr("Create post")
                            })
                            .font(style(13.0, 600.0))
                            .color(Color::WHITE),
                        )
                        .on_press(|s: &mut State| s.submit_forum_post()),
                )
                .child(
                    el().key("forum-post-cancel")
                        .role("button")
                        .label(tr("Cancel forum post"))
                        .disabled(s.post_sending)
                        .h(sc(32.0))
                        .px(sc(12.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(text(tr("Cancel")).font(style(13.0, 500.0)).color(p.muted))
                        .on_press(|s: &mut State| s.cancel_forum_post()),
                ),
        );
        list = list.child(form);
    } else {
        list = list.child(
            row()
                .w_full()
                .px(sc(16.0))
                .py(sc(12.0))
                .center_y()
                .child(
                    text(tr("Active posts"))
                        .font(style(13.0, 700.0))
                        .color(p.muted)
                        .grow(1.0),
                )
                .child(
                    el().key("forum-new-post")
                        .role("button")
                        .label(tr("Create a forum post"))
                        .h(sc(30.0))
                        .px(sc(12.0))
                        .center()
                        .radius(sc(4.0))
                        .fill(p.blurple)
                        .hover(p.blurple_hover)
                        .child(
                            text(tr("New post"))
                                .font(style(13.0, 600.0))
                                .color(Color::WHITE),
                        )
                        .on_press(|s: &mut State| s.start_forum_post()),
                ),
        );
    }
    if !s.creating_post {
        list = list.child(threads::forum::filter_bar(s, forum, p));
    }
    if s.forum_loading.contains(&forum_id) {
        list = list.child(
            text(tr("Loading active posts…"))
                .font(style(15.0, 400.0))
                .color(p.muted)
                .padding(sc(20.0)),
        );
    } else {
        let threads = s.listed_posts(forum);
        if threads.is_empty() {
            let label = if s.forum_loaded.contains(&forum_id) {
                tr("No active posts in this forum.")
            } else {
                tr("Posts have not been loaded yet.")
            };
            let refresh = forum_id.clone();
            list = list.child(
                col()
                    .w_full()
                    .items_center()
                    .gap(sc(8.0))
                    .padding(sc(24.0))
                    .child(text(label).font(style(15.0, 400.0)).color(p.muted))
                    .child(
                        el().key("forum-refresh")
                            .role("button")
                            .label(tr("Refresh posts"))
                            .h(sc(30.0))
                            .px(sc(12.0))
                            .center()
                            .radius(sc(4.0))
                            .fill(p.hover)
                            .hover(p.selected)
                            .child(text(tr("Refresh")).font(style(13.0, 600.0)).color(p.link))
                            .on_press(move |s: &mut State| s.fetch_forum(&refresh)),
                    ),
            );
        } else if s.is_gallery(forum) {
            list = list.child(threads::forum::gallery(s, forum, p));
        } else {
            for thread in threads {
                let id = thread.id.clone();
                let mut details = vec![tf!("Started by {thread_author}", thread_author = thread_author(s, thread))];
                if let Some(count) = thread.message_count {
                    details.push(tf!("{count} messages", count = count));
                }
                if let Some(meta) = &thread.thread_metadata {
                    if meta.locked {
                        details.push(tr("Locked").into());
                    }
                    if meta.archived {
                        details.push(tr("Archived").into());
                    }
                }
                let tags = thread_tags(forum, thread);
                let selected = s.channel.as_deref() == Some(thread.id.as_str());
                let unread = s.unread.contains(&thread.id);
                list = list.child(threads::forum::wanting_preview(
                    row()
                        .key(format!("forum-post-{}", thread.id))
                        .role("button")
                        .label(thread.title())
                        .w_full()
                        .px(sc(16.0))
                        .py(sc(12.0))
                        .gap(sc(12.0))
                        .center_y()
                        .radius(sc(6.0))
                        .fill(if selected {
                            p.selected
                        } else {
                            Color::TRANSPARENT
                        })
                        .hover(p.hover)
                        .child(
                            text(if unread { "●" } else { "▤" })
                                .font(style(17.0, 600.0))
                                .color(if unread { p.blurple } else { p.muted }),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .shrink()
                                .gap(sc(4.0))
                                .child(
                                    text(thread.title())
                                        .font(style(16.0, if unread { 700.0 } else { 600.0 }))
                                        .color(p.text)
                                        .w_full()
                                        .wrap(),
                                )
                                .children(s.starter(&thread.id).filter(|m| !m.content.is_empty()).map(|m| {
                                    let line: String = m.content.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
                                    text(line).font(style(13.0, 400.0)).color(p.body).w_full()
                                }))
                                .child(
                                    text(details.join(" · "))
                                        .font(style(12.0, 400.0))
                                        .color(p.muted)
                                        .w_full()
                                        .wrap(),
                                )
                                .children((!tags.is_empty()).then(|| {
                                    text(tf!("Tags: {tags}", tags = tags))
                                        .font(style(12.0, 500.0))
                                        .color(p.link)
                                        .w_full()
                                        .wrap()
                                })),
                        )
                        .children(s.post_picture(&thread.id).and_then(|u| s.images.get(&u)).map(|img| {
                            el().size(sc(64.0), sc(64.0)).radius(sc(6.0)).pixels_fit(img.pixels(), SurfaceFit::Fill)
                        }))
                        .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx))
                        .on_secondary_press({
                            let id = thread.id.clone();
                            move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
                        }),
                    &thread.id,
                ));
                list = list.child(divider(p.edge));
            }
        }
    }
    col()
        .key("forum-posts")
        .w_full()
        .grow(1.0)
        .shrink()
        .child(list)
}

fn main_view(s: &State, dark: bool, layout: ResponsiveLayout) -> El {
    let p = pal(crate::config::get().theme, dark);
    let cur = s.current_channel();
    let title = cur.map(|c| c.title());
    let is_dm = cur.is_some_and(|c| c.is_dm());
    let is_forum = cur.is_some_and(Channel::is_forum);
    let is_thread = cur.is_some_and(Channel::is_thread);
    let read_only = s.is_read_only_channel();
    let thread_parent = cur
        .filter(|c| c.is_thread())
        .and_then(|c| c.parent_id.as_deref())
        .and_then(|id| s.channel(id));
    let narrow = s.is_narrow();
    let mut head = row()
        .w_full()
        .h(sc(48.0))
        .px(sc(16.0))
        .gap(sc(if narrow { 4.0 } else { 8.0 }))
        .center_y();
    if let Some(parent) = thread_parent {
        let parent_id = parent.id.clone();
        head = head.child(
            el().key("thread-back")
                .role("button")
                .label(tf!("Back to {title}", title = parent.title()))
                .h(sc(30.0))
                .px(sc(8.0))
                .center()
                .radius(sc(4.0))
                .hover(p.hover)
                .child(
                    text(if narrow { "‹".to_owned() } else { format!("‹ {}", parent.title()) })
                        .font(style(13.0, 600.0))
                        .color(p.link)
                        .max_lines(1)
                        .max_w(sc(240.0)),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&parent_id, tx)),
        );
    } else if title.is_some() && !is_dm {
        head = head.child(
            text(if is_forum { "▤" } else { "#" })
                .font(style(if is_forum { 18.0 } else { 24.0 }, 500.0))
                .color(p.muted),
        );
    }
    head = head
        .child(
            text(title.clone().unwrap_or_else(|| "runecord".into()))
                .font(style(16.0, 700.0))
                .color(p.text)
                .max_lines(1)
                .shrink()
                .min_w(0.0),
        )
        // The topic only where the name leaves room.
        .child(
            text(if narrow { String::new() } else { topic_line(cur) })
                .font(style(13.0, 400.0))
                .color(p.muted)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .max_lines(1),
        );
    if is_dm && let Some(channel) = cur {
        let channel_id = channel.id.clone();
        let active = s.voice_channel.as_deref() == Some(channel_id.as_str());
        let call_available = s
            .voice_sessions
            .values()
            .any(|(voice_channel, _, _, _)| voice_channel.as_deref() == Some(channel_id.as_str()));
        if s.worker.is_some() {
            let action = if active { tr("Leave call") } else if call_available { tr("Join call") } else { tr("Call") };
            head = head.child(
                el().key("private-voice")
                    .role("button")
                    .label(action)
                    .h(sc(28.0))
                    .px(sc(10.0))
                    .center()
                    .radius(sc(4.0))
                    .fill(if active {
                        p.selected
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(p.hover)
                    .child(
                        text(action)
                            .font(style(13.0, 600.0))
                            .color(if active { p.link } else { p.muted }),
                    )
                    .on_press(move |s: &mut State| if active { s.disconnect_voice() } else { s.start_call(&channel_id) }),
            );
        }
    }
    if layout.members_available && s.guild.as_deref() != Some(FRIENDS) {
        let on = crate::config::get().show_members;
        head = head.child(icons::icon_button("members-toggle", tr("Toggle members"), &icons::PEOPLE, on, &p, |s, _| {
            tweak(s, |c| c.show_members = !c.show_members)
        }));
    }
    if s.current_search_target().is_some() {
        let on = s.panel == Some(ChannelPanel::Search);
        head = head.child(icons::icon_button("search-open", tr("Search messages"), &icons::SEARCH, on, &p, |s, tx| s.open_search(tx)));
    }
    if s.channel.is_some() {
        let on = s.panel == Some(ChannelPanel::Pins);
        head = head.child(icons::icon_button("pins-open", tr("Pinned messages"), &icons::PIN, on, &p, |s, tx| s.open_pins(tx)));
    }
    if cur.is_some_and(|channel| matches!(channel.kind, 0 | 5 | 15 | 16)) {
        let on = s.panel == Some(ChannelPanel::ArchivedThreads);
        head = head.child(icons::icon_button("archived-open", tr("Browse archived threads"), &icons::THREADS, on, &p, |s, tx| s.open_archived_threads(tx)));
    }
    if let Some(c) = cur {
        let id = c.id.clone();
        head = head.child(icons::icon_button("channel-more", tr("More"), &icons::MORE, false, &p, move |s, tx| {
            let at = tx.press_point().map_or(rune::PointerPress { x: 700.0, y: 40.0 }, |p| p.window());
            s.open_menu(at, s.channel_menu(&id))
        }));
    }
    if !s.online {
        head = head.child(
            row()
                .gap(sc(6.0))
                .center_y()
                .child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(p.muted))
                .child(text(tr("Offline")).font(style(13.0, 500.0)).color(p.muted)),
        );
    }

    let mut main = col()
        .grow(1.0)
        .shrink()
        .h_full()
        .fill(p.chat)
        .child(head)
        .child(divider(p.edge));
    main = match s.panel {
        Some(ChannelPanel::Search) => main.child(search_panel(s, &p)),
        Some(ChannelPanel::Pins) => main.child(pins_panel(s, &p)),
        Some(ChannelPanel::ArchivedThreads) => main.child(archived_threads_panel(s, &p)),
        None if title.is_none() => main.child(
            col()
                .w_full()
                .grow(1.0)
                .center()
                .gap(sc(8.0))
                .child(
                    text(tr("Pick a conversation"))
                        .font(style(24.0, 700.0))
                        .color(p.text),
                )
                .child(
                    text(tr("Choose a server and channel, or open a direct message."))
                        .font(style(16.0, 400.0))
                        .color(p.muted)
                        .align(rune::Align::Center)
                        .max_w_full()
                        .wrap(),
                ),
        ),
        None if s.age_gate().is_some() => main.children(s.age_gate().map(|c| servers::access::age_view(c, &p))),
        None if is_forum => main.child(forum_view(s, &p)),
        None => main.child(messages_view(s, &p)),
    };
    let mut footer = col().w_full().px(sc(16.0)).gap(sc(8.0)).children(admin::moderation::selection_bar(s, &p));
    if let Some(banner) = notification_banner(s, &p) {
        footer = footer.child(banner);
    }
    if let Some(n) = &s.notice {
        footer = footer.child(
            el().key("notice")
                .role("button")
                .label(tr("Dismiss"))
                .w_full()
                .padding(sc(12.0))
                .radius(sc(4.0))
                .fill(p.danger.alpha(0.14))
                .hover(p.danger.alpha(0.22))
                .child(
                    text(tf!("{n}  (click to dismiss)", n = n))
                        .font(style(14.0, 500.0))
                        .color(p.danger)
                        .w_full()
                        .wrap(),
                )
                .on_press(|s: &mut State| s.notice = None),
        );
    }
    let can_send = s.can_send() && !read_only;
    let placeholder = match (&title, is_dm) {
        _ if s.slow_left() > 0 => tf!("Slowmode: wait {slow_left}", slow_left = servers::access::span(s.slow_left())),
        // The channel's name would wrap.
        (Some(_), _) if narrow => tr("Message").into(),
        (Some(t), true) => tf!("Message @{t}", t = t),
        (Some(t), false) => tf!("Message #{t}", t = t),
        _ => tr("Select a channel to chat").into(),
    };
    let bar = if is_forum {
        row()
            .w_full()
            .min_h(sc(40.0))
            .py(sc(8.0))
            .px(sc(12.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.composer)
            .child(
                text(tr("Choose a post to read its conversation."))
                    .font(style(13.0, 500.0))
                    .color(p.muted)
                    .w_full()
                    .wrap(),
            )
    } else if read_only {
        row()
            .w_full()
            .min_h(sc(40.0))
            .py(sc(8.0))
            .px(sc(12.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.composer)
            .child(
                text(if let Some(reason) = s.closed_reason() {
                    reason
                } else if is_thread {
                    if cur
                        .and_then(|channel| channel.thread_metadata.as_ref())
                        .is_some_and(|metadata| metadata.archived)
                    {
                        tr("Archived threads are read-only.").to_owned()
                    } else {
                        tr("This thread is locked and read-only.").to_owned()
                    }
                } else {
                    tr("This channel is read-only.").to_owned()
                })
                .font(style(13.0, 500.0))
                .color(p.muted)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
            )
            .children(s.rules_wanted().map(|g| {
                let g = g.to_owned();
                dialog::button("read-rules", tr("Read the rules"), dialog::Tone::Primary, &p, move |s, _| s.open_rules(&g))
            }))
    } else {
        let text_style = body_style();
        let line = text_style.line_px();
        let field = text_input(&s.draft, text_style)
            .key("composer")
            .label(tr("Message"))
            .placeholder(placeholder, p.muted)
            .color(p.text)
            .w_full()
            .padding(sc(12.0))
            .spellcheck(crate::config::get().spellcheck)
            .spellcheck_skip(composing::spelling::skipped(&s.draft.text))
            .on_edit(|s: &mut State| &mut s.draft)
            .on_input_change(|s: &mut State, tx: &mut Tx| {
                s.sync_commands(tx);
                s.composer_edited();
            })
            .on_input_selection(|s: &mut State, tx: &mut Tx| s.sync_commands(tx))
            .on_input_paste(|s: &mut State, content, _| s.paste_attachments(content))
            .on_submit(|s: &mut State, tx: &mut Tx| s.send_draft(tx));
        // Grows with each wrapped or hard line, then scrolls with the caret kept in view. The
        // viewport's bounds include the field's padding.
        let composer = auto_grow(field, 1, COMPOSER_MAX_LINES)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .min_h(sc(44.0))
            .max_h(COMPOSER_MAX_LINES as f32 * line + sc(24.0));
        let mut bar = row()
            .key("composer-bar")
            .w_full()
            .min_h(sc(44.0))
            .gap(sc(6.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.composer);
        if s.channel.is_some() && s.can_attach() {
            bar = bar.child(
                el().key("attach")
                    .role("button")
                    .label(tr("Attach files and more"))
                    .help(tr("Attach files and more (Ctrl+O uploads)"))
                    .size(sc(32.0), sc(32.0))
                    .ml(6.0)
                    .center()
                    .radius(sc(4.0))
                    .hover(p.hover)
                    .child(rune::icon(&icons::PLUS, sc(20.0)).color(p.muted))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        let at = tx.press_point().map_or(rune::PointerPress { x: 320.0, y: 560.0 }, |p| p.window());
                        s.open_menu(at, s.attach_menu())
                    }),
            );
        }
        bar = bar.child(composer);
        if s.channel.is_some() {
            bar = bar.child(composer_tools(s, &p));
        }
        if can_send {
            bar = bar.child(
                el().key("send")
                    .role("button")
                    .label(tr("Send"))
                    .h(sc(32.0))
                    .px(sc(14.0))
                    .mr(6.0)
                    .center()
                    .radius(sc(4.0))
                    .fill(p.blurple)
                    .hover(p.blurple_hover)
                    .child(text(tr("Send")).font(style(14.0, 600.0)).color(Color::WHITE))
                    .on_press(|s: &mut State, tx: &mut Tx| s.send_draft(tx)),
            );
        }
        bar
    };
    if let Some(t) = s.reply_target() {
        footer = footer.child(
            row()
                .w_full()
                .h(sc(32.0))
                .px(sc(12.0))
                .gap(sc(8.0))
                .center_y()
                .radius(sc(6.0))
                .fill(p.hover)
                .child(
                    text(tf!("Replying to {display}", display = t.author.display()))
                        .font(style(13.0, 500.0))
                        .color(p.muted)
                        .grow(1.0),
                )
                .child(composing::ping_toggle(s, &p))
                .child(
                    el().key("reply-cancel")
                        .role("button")
                        .label(tr("Cancel reply"))
                        .h(sc(24.0))
                        .px(sc(6.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.selected)
                        .child(text("✕").font(style(13.0, 600.0)).color(p.muted))
                        .on_press(|s: &mut State| s.replying = None),
                ),
        );
    }
    if !is_forum
        && !read_only
        && let Some(files) = composer_attachments(s, &p)
    {
        footer = footer.child(files);
    }
    if s.emoji_picker.as_ref().is_some_and(|picker| picker.message.is_none()) {
        footer = footer.child(
            composing::emoji::picker_view(s, &p),
        );
    }
    if let Some(picker) = content::sticker_picker_view(s, &p) {
        footer = footer.child(picker);
    }
    if let Some(picker) = composing::gifs::picker_view(s, &p) {
        footer = footer.child(picker);
    }
    if let Some(hints) = composing::hints_view(s, &p) {
        footer = footer.child(hints);
    }
    if let Some(popup) = slash::popup_view(s, &p) {
        footer = footer.child(popup);
    }
    let bar = media::recording_view(s, &p).unwrap_or(bar);
    footer = footer.child(bar);
    if !is_forum && !read_only {
        footer = footer.child(
            el().h(sc(20.0)).px(sc(4.0)).center_y().child(
                text(s.command_status().unwrap_or_else(|| s.typing_line()))
                    .font(style(12.0, 600.0))
                    .color(p.muted),
            ),
        );
    }
    if s.panel.is_none() {
        main = main.child(footer);
    }

    let mut root = row()
        .key("app-root")
        .w_full()
        .h_full()
        .fill(p.chat)
        // Files dragged in from a file manager, or pasted while no text field has focus.
        .on_drop_files(|s: &mut State, files, _| {
            if s.can_attach() {
                s.add_attachment_paths(files.to_vec());
            }
        })
        .on_paste_content(|s: &mut State, content, _| {
            s.paste_attachments(content);
        })
        .child(rail_view(s, &p, layout.rail_width))
        .child(sidebar_view(s, &p, layout.sidebar_width))
        .child(divider_v(p.edge))
        .child(if s.call_shown() { video::call_view(s, &p) } else { main });
    if layout.members_visible
        && let Some(members) = members_view(s, &p, sc(240.0))
    {
        root = root.child(divider_v(p.edge)).child(members);
    }
    root
}

fn profile_layout(viewport_height: f32, scale: f32) -> (f32, f32) {
    let viewport_height = viewport_height / scale.max(0.01);
    let card_height = (viewport_height - 32.0).clamp(240.0, 560.0);
    let top_padding = ((viewport_height - card_height).max(0.0) / 2.0).min(96.0);
    (card_height, top_padding)
}

fn profile_view(s: &State, dark: bool, viewport_height: f32) -> El {
    let p = pal(crate::config::get().theme, dark);
    let Some(user) = s.profile_user.as_ref() else {
        return el();
    };
    let (card_height, top_padding) =
        profile_layout(viewport_height, crate::config::get().scale);
    let accent = user
        .accent_color
        .map(|c| {
            Color::srgb_u8(
                ((c >> 16) & 0xff) as u8,
                ((c >> 8) & 0xff) as u8,
                (c & 0xff) as u8,
            )
        })
        .unwrap_or(p.blurple);
    let banner = user.banner_url().and_then(|url| s.images.get(&url));
    let banner_el = match banner {
        Some(img) => el()
            .w_full()
            .h(sc(112.0))
            .pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => el().w_full().h(sc(112.0)).fill(accent),
    };
    let can_message = s.me.as_ref().is_none_or(|me| me.id != user.id);
    let mut card = col()
        .w(sc(420.0))
        .h(sc(card_height))
        .radius(sc(10.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .child(banner_el)
        .child(
            row()
                .w_full()
                .px(sc(20.0))
                .pt(sc(12.0))
                .gap(sc(14.0))
                .center_y()
                .child(people::flair::decorated(s, user, 68.0, avatar(s, user.display(), &user.id, 68.0, user.avatar_url(), &p)))
                .child(
                    col()
                        .grow(1.0)
                        .gap(sc(2.0))
                        .child(
                            text(user.display().to_owned())
                                .font(style(20.0, 700.0))
                                .color(p.text)
                                .w_full()
                                .wrap(),
                        )
                        .child(
                            text(format!(
                                "@{}{}",
                                user.username,
                                user.discriminator
                                    .as_deref()
                                    .filter(|d| !d.is_empty() && *d != "0")
                                    .map(|d| format!("#{d}"))
                                    .unwrap_or_default()
                            ))
                            .font(style(14.0, 400.0))
                            .color(p.muted)
                            .w_full()
                            .wrap(),
                        )
                        .children(people::flair::tag(s, user, &p).map(|tag| row().child(tag)))
                        .children(user.profile.as_deref().filter(|d| !d.pronouns.is_empty()).map(|d| {
                            text(d.pronouns.clone()).font(style(13.0, 400.0)).color(p.muted)
                        })),
                ),
        );
    let mut details = col()
        .w_full()
        .grow(1.0)
        .gap(sc(10.0))
        .padding(sc(20.0))
        .scroll(ScrollSpec::default());
    if let Some(bio) = user.bio.as_deref().filter(|b| !b.trim().is_empty()) {
        details = details.child(
            text(bio.to_owned())
                .font(style(15.0, 400.0))
                .color(p.body)
                .w_full()
                .wrap(),
        );
    } else if s.profile_loading {
        details = details.child(
            text(tr("Loading profile details…"))
                .font(style(14.0, 400.0))
                .color(p.muted),
        );
    } else if let Some(error) = &s.profile_error {
        details = details.child(
            text(tf!("Profile details unavailable: {error}", error = error))
                .font(style(13.0, 400.0))
                .color(p.danger)
                .w_full()
                .wrap(),
        );
    } else {
        details = details.child(
            text(tr("No bio provided."))
                .font(style(14.0, 400.0))
                .color(p.muted),
        );
    }
    if let Some(profile) = user.profile.as_deref().filter(|p| !p.roles.is_empty()) {
        details = details.child(
            text(tf!("Roles: {join}", join = profile.roles.join(", ")))
                .font(style(13.0, 400.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    }
    if let Some(profile) = user
        .profile
        .as_deref()
        .filter(|p| !p.mutual_guilds.is_empty())
    {
        let mutual = profile
            .mutual_guilds
            .iter()
            .map(|id| {
                s.guilds
                    .iter()
                    .find(|g| g.id == *id)
                    .map(|g| g.name.as_str())
                    .unwrap_or(id)
            })
            .collect::<Vec<_>>()
            .join(", ");
        details = details.child(
            text(tf!("Mutual servers: {mutual}", mutual = mutual))
                .font(style(13.0, 400.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    }
    details = details.children(people::profile::details_view(s, user, &p));
    if let Some(day) = people::profile::created(&user.id) {
        details = details.child(text(tf!("On Discord since {day}", day = day)).font(style(13.0, 400.0)).color(p.muted));
    }
    details = details.children(people::profile::note_view(s, user, &p));
    let close = el()
        .key("profile-close")
        .role("button")
        .label(tr("Close profile"))
        .h(sc(34.0))
        .px(sc(12.0))
        .center()
        .radius(sc(4.0))
        .hover(p.hover)
        .child(text(tr("Close")).font(style(13.0, 600.0)).color(p.muted))
        .on_press(|s: &mut State| s.close_profile());
    let more = user.clone();
    let mut actions = row()
        .w_full()
        .gap(sc(8.0))
        .justify_end()
        .child(dialog::button("profile-more", tr("More"), dialog::Tone::Plain, &p, move |s, tx| {
            let at = tx.press_point().map_or(rune::PointerPress { x: 520.0, y: 400.0 }, |p| p.window());
            s.open_menu(at, s.user_menu(&more))
        }))
        .child(close);
    if can_message {
        let target = user.clone();
        actions = actions.child(
            el().key("profile-message")
                .role("button")
                .label(tr("Message"))
                .h(sc(34.0))
                .px(sc(14.0))
                .center()
                .radius(sc(4.0))
                .fill(p.blurple)
                .hover(p.blurple_hover)
                .child(text(tr("Message")).font(style(13.0, 600.0)).color(Color::WHITE))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.close_profile();
                    s.open_dm_for(&target, tx);
                }),
        );
    }
    card = card.child(details).child(
        row()
            .w_full()
            .justify_end()
            .padding(sc(18.0))
            .child(actions),
    );
    col()
        .key("profile-overlay")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.58))
        .items_center()
        .pt(sc(top_padding))
        .child(card.on_press(|_: &mut State| {}))
        .on_press(|s: &mut State| s.close_profile())
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = theme::is_dark(crate::config::get().theme, cx.system_dark());
    let cfg = crate::config::get();
    let [width, height] = cx
        .layout_size("app-root")
        .unwrap_or([1040.0, 700.0]);
    s.content.hold_still(cx.system_reduced_motion());
    s.admin.width.set(width / cfg.scale);
    let layout = responsive_layout(width, &cfg);
    let base = match s.screen {
        Screen::Login => login_view(s, dark),
        Screen::Main => main_view(s, dark, layout),
        Screen::Settings => settings_view(s, dark),
    };
    let p = pal(cfg.theme, dark);
    let mut overlays = Vec::new();
    if s.screen == Screen::Main && s.profile_user.is_some() {
        overlays.push(profile_view(s, dark, height));
    }
    overlays.extend(s.pages.last().map(|page| dialog::page_view(s, page, &p, width)));
    overlays.extend(media::viewer_view(s, &p, [width, height]));
    overlays.extend(s.dialog.as_ref().map(|d| dialog::dialog_view(d, &p, height)));
    if s.screen == Screen::Main && s.shortcuts_open {
        overlays.push(shortcuts::help_view(dark, height));
    } else if s.screen == Screen::Main && s.switcher.is_some() {
        overlays.push(shortcuts::palette::view(s, dark, height));
    }
    overlays.extend(video::full_view(s, &p));
    overlays.extend(calls::ring_view(s, &p));
    overlays.extend(s.menu.as_ref().map(|menu| menu::view(menu, &p)));
    overlays.extend(s.toast.as_ref().map(|(message, _)| rest::toast_view(message, &p)));
    let root = if overlays.is_empty() {
        base
    } else {
        el().w_full().h_full().child(base).children(overlays)
    };
    root.on_window_focus(|s: &mut State, on, _| s.window_focus(on))
}

fn status_color(status: &str, p: &Pal) -> Color {
    match status {
        "online" => p.green,
        "idle" => c("#f0b232"),
        "dnd" => c("#f23f42"),
        _ => p.muted,
    }
}

/// The online-members panel: group headers and members, stopping at the offline group.
// Kept out of line so `benches/view_instructions.rs` can count its instructions alone.
#[inline(never)]
fn members_view(s: &State, p: &Pal, width: f32) -> Option<El> {
    let guild = s.guild.as_deref().filter(|g| *g != DMS && *g != FRIENDS)?;
    // Members are asked for by channel, so none come before one is open.
    if s.channel.is_none() || !crate::config::get().show_members {
        return None;
    }
    let list = match s.members.get(guild) {
        None => col().w_full().padding(sc(8.0)).child(
            text(tr("Loading members…"))
                .font(style(13.0, 500.0))
                .color(p.muted)
                .padding(sc(8.0)),
        ),
        Some(items) => {
            let shown = items
                .iter()
                .position(|item| matches!(item, MemberItem::Group { id, .. } if id == "offline"))
                .filter(|_| !s.local.show_offline)
                .unwrap_or(items.len());
            let (keys, rows, colors) = (guild.to_owned(), guild.to_owned(), p.clone());
            // Only rows near the viewport are built; big servers list thousands online.
            col()
                .key("member-rows")
                .w_full()
                .padding(sc(8.0))
                .gap(sc(2.0))
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    shown,
                    sc(44.0),
                    move |s: &State, i| match s.members.get(&keys).and_then(|items| items.get(i)) {
                        Some(MemberItem::Member { user, .. }) => user.id.as_str().into(),
                        Some(MemberItem::Group { id, .. }) => format!("group-{id}").into(),
                        None => format!("gone-{i}").into(),
                    },
                    move |s: &State, i| match s.members.get(&rows).and_then(|items| items.get(i)) {
                        Some(item) => member_row(s, &rows, item, &colors),
                        None => el(),
                    },
                )
        }
    };
    Some(
        col()
            .w(width)
            .h_full()
            .fill(p.side)
            .child(
                row()
                    .w_full()
                    .h(sc(48.0))
                    .px(sc(16.0))
                    .center_y()
                    .child(text(tr("Members")).font(style(16.0, 700.0)).color(p.text).grow(1.0))
                    .child(icons::icon_button(
                        "show-offline",
                        tr("Show offline members"),
                        &icons::PEOPLE,
                        s.local.show_offline,
                        p,
                        |s, _| s.local.show_offline = !s.local.show_offline,
                    )),
            )
            .child(divider(p.edge))
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .shrink()
                    .scroll(ScrollSpec::default())
                    .child(list),
            ),
    )
}

/// One line of the members panel: a group header or a member.
// Out of line for `benches/view_instructions.rs`: rows build during layout, outside `view`.
#[inline(never)]
fn member_row(s: &State, guild: &str, item: &MemberItem, p: &Pal) -> El {
    match item {
        MemberItem::Group { id, count } => {
            let name = match id.as_str() {
                "online" => tr("Online").to_uppercase(),
                "offline" => tr("Offline").to_uppercase(),
                role => s.role(role).map_or_else(|| tr("Members").to_uppercase(), |r| r.name.to_uppercase()),
            };
            text(format!("{name} — {count}"))
                .font(style(12.0, 700.0))
                .color(p.muted)
                .padding(sc(8.0))
        }
        MemberItem::Member { user, .. } => {
            let profile = user.clone();
            row()
                .role("button")
                .label(tf!("View {display}'s profile", display = user.display()))
                .w_full()
                .h(sc(42.0))
                .px(sc(8.0))
                .gap(sc(10.0))
                .center_y()
                .radius(sc(4.0))
                .hover(p.hover)
                .children(people::flair::nameplate(s, user))
                .child(people::status::face(s, user, 32.0, p))
                .child(people::status::name_and_doing(
                    user.display(),
                    s.doing(&user.id),
                    s.role_color(guild, &user.id).unwrap_or(p.muted),
                    p,
                ))
                .children(people::flair::tag(s, user, p))
                .on_press(move |s: &mut State| s.show_profile(profile.clone()))
                .on_secondary_press({
                    let user = user.clone();
                    move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&user))
                })
        }
    }
}

fn tweak(s: &mut State, f: impl FnOnce(&mut Config)) {
    if let Err(e) = crate::config::update(f) {
        s.notice = Some(e);
    }
}

fn set_notification_mode(s: &mut State, mode: NotificationMode) {
    match crate::config::update(|c| c.notification_mode = mode) {
        Ok(()) => s.notification_mode = mode,
        Err(e) => s.notice = Some(e),
    }
}

fn darken(hex: &str) -> String {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x5865f2);
    let f = |v: u32| (v as f32 * 0.8) as u32;
    format!(
        "#{:02x}{:02x}{:02x}",
        f((n >> 16) & 255),
        f((n >> 8) & 255),
        f(n & 255)
    )
}

fn segment(key: &str, label: &str, on: bool, p: &Pal, press: impl Fn(&mut State) + 'static) -> El {
    el().key(key.to_owned())
        .role("button")
        .h(sc(32.0))
        .px(sc(14.0))
        .center()
        .radius(sc(4.0))
        .fill(if on { p.blurple } else { p.input })
        .hover(if on { p.blurple_hover } else { p.hover })
        .child(
            text(label.to_owned())
                .font(style(14.0, 600.0))
                .color(if on { Color::WHITE } else { p.muted }),
        )
        .on_press(press)
}

fn stepper(
    key: &str,
    value: String,
    p: &Pal,
    minus: impl Fn(&mut State) + 'static,
    plus: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .gap(sc(8.0))
        .center_y()
        .child(segment(&format!("{key}-minus"), "−", false, p, minus))
        .child(
            el().w(sc(56.0))
                .center()
                .child(text(value).font(style(15.0, 600.0)).color(p.text)),
        )
        .child(segment(&format!("{key}-plus"), "+", false, p, plus))
}

fn set_language(s: &mut State, code: &'static str) {
    tweak(s, move |c| c.language = code.to_owned());
    i18n::choose(code);
}

fn setting_row(label: &str, hint: &str, p: &Pal, control: El) -> El {
    row()
        .w_full()
        .py(sc(12.0))
        .gap(sc(16.0))
        .center_y()
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(2.0))
                .child(
                    text(label.to_owned())
                        .font(style(16.0, 600.0))
                        .color(p.text)
                        .w_full()
                        .wrap(),
                )
                .child(
                    text(hint.to_owned())
                        .font(style(13.0, 400.0))
                        .color(p.muted)
                        .w_full()
                        .wrap(),
                ),
        )
        .child(control)
}

fn settings_view(s: &State, dark: bool) -> El {
    let cfg = crate::config::get();
    let p = pal(cfg.theme, dark);
    let toggle = |key: &str, on: bool, f: fn(&mut Config)| {
        segment(
            key,
            if on { tr("On") } else { tr("Off") },
            on,
            &p,
            move |s: &mut State| tweak(s, f),
        )
    };
    let notification_mode = |key: &str, label: &str, mode: NotificationMode| {
        segment(
            key,
            label,
            s.notification_mode == mode,
            &p,
            move |s: &mut State| set_notification_mode(s, mode),
        )
        .px(sc(8.0))
    };
    let me =
        s.me.as_ref()
            .map(|u| u.display().to_owned())
            .unwrap_or_default();
    let body = col()
        .w_full()
        .gap(sc(4.0))
        .child(
            text(tr("Appearance"))
                .font(style(12.0, 700.0))
                .color(p.muted)
                .padding(sc(4.0)),
        )
        .child(theme::settings(&p, dark))
        .child(divider(p.edge))
        .child(setting_row(tr("Language"), tr("Of runecord's own text."), &p, {
            let now = crate::config::get().language.clone();
            let system = segment("language-system", tr("System"), now.is_empty(), &p, |s| set_language(s, ""));
            row().gap(sc(6.0)).child(system).children(i18n::LANGUAGES.iter().map(|l| {
                segment(&format!("language-{}", l.code), l.name, now == l.code, &p, |s| set_language(s, l.code))
            }))
        }))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Text size"),
            tr("Message text, in points."),
            &p,
            stepper(
                "font",
                format!("{:.0}", cfg.font_size),
                &p,
                |s: &mut State| tweak(s, |c| c.font_size -= 1.0),
                |s: &mut State| tweak(s, |c| c.font_size += 1.0),
            ),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Interface scale"),
            tr("Scales everything, text and spacing."),
            &p,
            stepper(
                "scale",
                format!("{:.1}×", cfg.scale),
                &p,
                |s: &mut State| tweak(s, |c| c.scale = ((c.scale - 0.1) * 10.0).round() / 10.0),
                |s: &mut State| tweak(s, |c| c.scale = ((c.scale + 0.1) * 10.0).round() / 10.0),
            ),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Channel list width"),
            tr("Pixels, before scale."),
            &p,
            stepper(
                "sidebar",
                format!("{:.0}", cfg.sidebar_width),
                &p,
                |s: &mut State| tweak(s, |c| c.sidebar_width -= 20.0),
                |s: &mut State| tweak(s, |c| c.sidebar_width += 20.0),
            ),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Compact messages"),
            tr("Hide avatars and tighten spacing."),
            &p,
            toggle("compact", cfg.compact, |c| c.compact = !c.compact),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Members panel"),
            tr("Show online members of the current server."),
            &p,
            toggle("members", cfg.show_members, |c| {
                c.show_members = !c.show_members
            }),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Decorations"),
            tr("Show people's avatar decorations, nameplates and server tags."),
            &p,
            toggle("decorations", cfg.decorations, |c| c.decorations = !c.decorations),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Animated stickers"),
            tr("Play them while they're on screen."),
            &p,
            toggle("animate-stickers", cfg.animate_stickers, |c| c.animate_stickers = !c.animate_stickers),
        ))
        .child(divider(p.edge))
        .child(composing::spelling::setting(&p))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Activity from local apps"),
            tr("Shows on your account what games and players on this computer report."),
            &p,
            toggle("rich-presence", cfg.rich_presence, |c| c.rich_presence = !c.rich_presence),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Streamer mode"),
            tr("Hides your email, connections, invite links and what notifications say."),
            &p,
            row()
                .gap(sc(6.0))
                .child(segment("streamer-off", tr("Off"), !cfg.streamer_mode && !cfg.streamer_auto, &p, |s| {
                    tweak(s, |c| (c.streamer_mode, c.streamer_auto) = (false, false))
                }))
                .child(segment("streamer-auto", tr("While sharing"), !cfg.streamer_mode && cfg.streamer_auto, &p, |s| {
                    tweak(s, |c| (c.streamer_mode, c.streamer_auto) = (false, true))
                }))
                .child(segment("streamer-on", tr("On"), cfg.streamer_mode, &p, |s| tweak(s, |c| c.streamer_mode = true))),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Incoming alerts"),
            tr("DMs and mentions only; unread badges stay on."),
            &p,
            row()
                .gap(sc(6.0))
                .child(notification_mode(
                    "notify-all",
                    tr("All"),
                    NotificationMode::All,
                ))
                .child(notification_mode(
                    "notify-priority",
                    tr("Priority"),
                    NotificationMode::Priority,
                ))
                .child(notification_mode(
                    "notify-off",
                    tr("Off"),
                    NotificationMode::Off,
                )),
        ))
        .child(el().h(sc(16.0)))
        .child(
            text(tr("Account"))
                .font(style(12.0, 700.0))
                .color(p.muted)
                .padding(sc(4.0)),
        )
        .children(notify::tray::settings_rows(&p))
        .child(setting_row(
            tr("Voice and audio"),
            tr("Microphone, speaker, push to talk and sounds."),
            &p,
            dialog::button("settings-voice", tr("Open"), dialog::Tone::Plain, &p, |s, _| {
                s.screen = Screen::Main;
                s.open_voice_settings()
            }),
        ))
        .child(setting_row(
            tr("My account"),
            tr("Password, two-factor login, devices, connections and privacy."),
            &p,
            dialog::button("settings-account", tr("Open"), dialog::Tone::Plain, &p, |s, _| {
                s.screen = Screen::Main;
                s.open_account()
            }),
        ))
        .child(setting_row(
            &tf!("Logged in as {me}", me = me),
            tr("Removes the saved login from the OS keyring."),
            &p,
            el().key("settings-logout")
                .role("button")
                .h(sc(32.0))
                .px(sc(14.0))
                .center()
                .radius(sc(4.0))
                .fill(p.danger.alpha(0.18))
                .hover(p.danger.alpha(0.3))
                .child(text(tr("Log out")).font(style(14.0, 600.0)).color(p.danger))
                .on_press(|s: &mut State| s.logout()),
        ))
        .child(el().h(sc(8.0)))
        .child(
            text(tf!("Config file: {display}", display = crate::config::path().display()))
                .font(style(12.0, 400.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    let mut page = col().w_full().gap(sc(16.0)).padding(sc(if s.is_narrow() { 16.0 } else { 32.0 }));
    if let Some(banner) = notification_banner(s, &p) {
        page = page.child(banner);
    }
    page = page
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(tr("Settings"))
                        .font(style(24.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("settings-done")
                        .role("button")
                        .h(sc(36.0))
                        .px(sc(18.0))
                        .center()
                        .radius(sc(4.0))
                        .fill(p.blurple)
                        .hover(p.blurple_hover)
                        .child(text(tr("Done")).font(style(14.0, 600.0)).color(Color::WHITE))
                        .on_press(|s: &mut State| s.screen = Screen::Main),
                ),
        )
        .child(body);
    row()
        .w_full()
        .h_full()
        .fill(p.chat)
        .justify_center()
        .child(col().w_full().max_w(sc(620.0)).h_full().scroll(ScrollSpec::default()).child(page))
}

fn demo_user(id: &str, n: &str) -> User {
    User {
        id: id.into(),
        username: n.to_lowercase(),
        global_name: Some(n.into()),
        avatar: None,
        ..Default::default()
    }
}

/// A solid-colour PNG for scenes.
fn demo_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let k = (x * 255 / w) as u8 / 2;
            px.extend_from_slice(&[
                rgb[0].saturating_add(k),
                rgb[1].saturating_add((y * 120 / h) as u8),
                rgb[2],
                255,
            ]);
        }
    }
    rune::encode_png_rgba8(w, h, &px).expect("png")
}

fn scene_main(s: &mut State) {
    let chan = |id: &str, name: &str| Channel {
        id: id.into(),
        kind: 0,
        name: Some(name.into()),
        ..Default::default()
    };
    let msg = |id: &str, uid: &str, who: &str, at: &str, body: &str| Message {
        id: id.into(),
        channel_id: "20".into(),
        content: body.into(),
        author: demo_user(uid, who),
        timestamp: format!("2026-12-20T{at}:03.000000+00:00"),
        attachments: vec![],
        mentions: vec![],
        ..Default::default()
    };
    s.screen = Screen::Main;
    s.online = true;
    s.me = Some(demo_user("1", "Ann"));
    s.guilds = vec![
        Guild {
            id: "100".into(),
            name: "Rune Club".into(),
            icon: None,
        },
        Guild {
            id: "101".into(),
            name: "Rust Lang".into(),
            icon: None,
        },
        Guild {
            id: "102".into(),
            name: "Game Night".into(),
            icon: None,
        },
    ];
    let mut cat = chan("10", "Text Channels");
    cat.kind = 4;
    let mut voice = chan("12", "Lounge");
    voice.kind = 2;
    voice.parent_id = Some("11".into());
    let mut cat2 = chan("11", "Voice");
    cat2.kind = 4;
    cat2.position = 1;
    let mut general = chan("20", "general");
    general.parent_id = Some("10".into());
    general.topic = Some("Talk about anything. Be nice.".into());
    general.last_message_id = Some("15".into());
    let mut random = chan("22", "random");
    random.parent_id = Some("10".into());
    random.position = 1;
    random.last_message_id = Some("25".into());
    let mut tell = chan("23", "show-and-tell");
    tell.parent_id = Some("10".into());
    tell.position = 2;
    tell.last_message_id = Some("27".into());
    s.channels
        .insert("100".into(), vec![cat, general, random, tell, cat2, voice]);
    s.unread.insert("22".into());
    s.members.insert(
        "100".into(),
        vec![
            MemberItem::Group {
                id: "online".into(),
                count: 3,
            },
            MemberItem::Member {
                user: demo_user("1", "Ann"),
                status: "online".into(),
            },
            MemberItem::Member {
                user: demo_user("9", "Bob"),
                status: "idle".into(),
            },
            MemberItem::Member {
                user: demo_user("8", "Cleo"),
                status: "dnd".into(),
            },
            MemberItem::Group {
                id: "offline".into(),
                count: 12,
            },
        ],
    );
    s.guild = Some("100".into());
    s.channel = Some("20".into());
    s.messages.insert("20".into(), vec![
        msg("11", "9", "Bob", "05:57", "Has anyone tried the new GPU renderer?"),
        msg("12", "9", "Bob", "05:58", "It draws the whole window in one pass."),
        msg("13", "8", "Cleo", "05:59", "Yes, it is smooth. A much longer message follows so that wrapping is visible in the message column of the window."),
        msg("14", "1", "Ann", "06:01", "Nice. I am building a Discord client with it."),
        msg("15", "1", "Ann", "06:01", "Login, servers, history and live messages already work."),
    ]);
    // Markdown, a mention, an avatar and an image attachment.
    let cache = ImageCache::new(std::sync::Arc::new(|| {}));
    let mut bob = demo_user("9", "Bob");
    bob.avatar = Some("bobhash".into());
    let list = s.messages.get_mut("20").expect("scene messages");
    list[0].author = bob.clone();
    list[1].author = bob.clone();
    list[2].content = "**Yes**, it is *smooth*, __underlined__ and ~~slow~~. Try `cargo run` or see https://example.com/docs. Hi <@1>!".into();
    list[2].mentions = vec![demo_user("1", "Ann")];
    list[4].attachments = vec![
        crate::model::Attachment {
            id: "1".into(),
            filename: "shot.png".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/shot.png".into(),
            content_type: Some("image/png".into()),
            width: Some(1200),
            height: Some(700),
            ..Default::default()
        },
        crate::model::Attachment {
            id: "2".into(),
            filename: "notes.txt".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/notes.txt".into(),
            content_type: Some("text/plain".into()),
            width: None,
            height: None,
            ..Default::default()
        },
    ];
    let thumb = list[4].attachments[0].thumb_url();
    list[3].content = "Here is the loop:\n```rust\nfn main() {\n    for i in 0..3 {\n        println!(\"hello {i}\");\n    }\n}\n```\nand `inline` too.".into();
    list[2].embeds = vec![Embed {
        title: Some("Rune: a native UI framework".into()),
        description: Some(
            "GPU-drawn, **hot-reloadable** and small. See https://example.com for more.".into(),
        ),
        url: Some("https://example.com".into()),
        color: Some(0x5865f2),
        provider: Some(crate::model::EmbedText {
            name: Some("Example".into()),
            text: None,
        }),
        fields: vec![crate::model::EmbedField {
            name: "Stars".into(),
            value: "1.2k".into(),
            inline: true,
        }],
        footer: Some(crate::model::EmbedText {
            name: None,
            text: Some("Posted today".into()),
        }),
        ..Default::default()
    }];
    let up = crate::model::Emoji {
        id: None,
        name: Some("+1".into()),
        animated: false,
    };
    let wave = crate::model::Emoji {
        id: Some("5".into()),
        name: Some("wave".into()),
        animated: false,
    };
    list[4].reactions = vec![
        Reaction {
            emoji: up,
            count: 3,
            me: true,
            count_details: crate::model::ReactionCounts { burst: 1 },
            burst_colors: vec!["#ffcc4d".into()],
            ..Default::default()
        },
        Reaction {
            emoji: wave.clone(),
            count: 1,
            ..Default::default()
        },
    ];
    let parent = list[0].clone();
    list[1].referenced_message = Some(Box::new(parent));
    s.replying = Some("12".into());
    s.images
        .insert(thumb, cache.load(demo_png(480, 280, [40, 60, 200])));
    s.images.insert(
        bob.avatar_url().expect("avatar"),
        cache.load(demo_png(64, 64, [200, 80, 60])),
    );
    s.images.insert(
        wave.image_url().expect("emoji url"),
        cache.load(demo_png(32, 32, [240, 190, 40])),
    );
    s.cache = Some(cache);
    people::status::scene_presences(s);
}

fn scene_voice(s: &mut State) {
    scene_main(s);
    s.voice_channel = Some("12".into());
    s.voice_guild = Some("100".into());
    s.voice_status = Some(VoiceStatus::Connected);
    s.voice_sessions.insert(
        "1".into(),
        (Some("12".into()), "local-session".into(), false, false),
    );
    s.voice_sessions.insert(
        "9".into(),
        (Some("12".into()), "remote-session".into(), true, false),
    );
    s.voice_sessions.insert(
        "8".into(),
        (Some("12".into()), "deafened-session".into(), false, true),
    );
    // Bob is sharing, with a thumbnail.
    s.live.insert("9".into());
    let cache = s.cache.as_ref().expect("scene image cache");
    s.stream_previews.insert("9".into(), cache.load(demo_png(320, 180, [60, 140, 210])));
}
fn scene_voice_error(s: &mut State) {
    scene_voice(s);
    s.voice_status = Some(VoiceStatus::Retrying("voice heartbeat was not acknowledged".into()));
}
fn scene_voice_dm(s: &mut State) {
    scene_main(s);
    s.dms = vec![Channel {
        id: "7".into(),
        kind: 3,
        name: Some("Game Night".into()),
        recipients: vec![demo_user("9", "Bob"), demo_user("8", "Cleo")],
        ..Default::default()
    }];
    s.guild = Some(DMS.into());
    s.channel = Some("7".into());
    s.voice_sessions.insert(
        "9".into(),
        (Some("7".into()), "remote-call".into(), false, false),
    );
}


fn scene_login_error(s: &mut State) {
    s.login_error = Some("Login or password is invalid.".into());
    s.email = TextEdit::new("ann@example.com");
}

fn scene_login_mfa(s: &mut State) {
    s.mfa = Some(MfaPrompt {
        ticket: "t".into(),
        totp: true,
        sms: true,
        use_sms: false,
        sms_sent: false,
        backup: true,
        webauthn: Some("{}".into()),
        ..Default::default()
    });
    s.mfa_code = TextEdit::new("123");
}

fn scene_embed(s: &mut State) {
    scene_main(s);
    s.replying = None;
    let list = s.messages.get_mut("20").expect("scene messages");
    list.drain(3..);
    list.drain(..2);
}

fn demo_gif(frames: usize) -> Vec<u8> {
    let mut bytes = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
    for _ in 0..frames {
        bytes.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00, 0x02, 0x00, 0x00, 0x00]);
        bytes.extend_from_slice(&[
            0x2c, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x05,
            0x00,
        ]);
    }
    bytes.push(0x3b);
    bytes
}

fn scene_gif(s: &mut State) {
    scene_main(s);
    let url =
        "https://media.discordapp.net/attachments/1/2/loop.gif?format=gif&width=320&height=180";
    let cache = s.cache.as_ref().expect("scene image cache");
    let data = demo_gif(2);
    let animated = cache.load_scaled_with_limits(data.clone(), 400.0, 2.0, GIF_DECODE_LIMITS);
    let fallback = cache.load_scaled_with_limits(
        data,
        400.0,
        2.0,
        GIF_DECODE_LIMITS.with_first_frame_only(true),
    );
    s.images.insert(url.into(), animated);
    s.image_fallbacks.insert(url.into(), fallback);
    s.animation_controls
        .insert(url.into(), AnimationControl::new());
    let list = s.messages.get_mut("20").expect("scene messages");
    list[4].attachments.push(crate::model::Attachment {
        filename: "loop.gif".into(),
        url: url.into(),
        content_type: Some("image/gif".into()),
        width: Some(320),
        height: Some(180),
        ..Default::default()
    });
    if let Some(embed) = list[2].embeds.first_mut() {
        embed.image = Some(crate::model::EmbedMedia {
            url: Some(url.into()),
            proxy_url: Some(url.into()),
            width: Some(320),
            height: Some(180),
        });
    }
}

fn scene_emoji(s: &mut State) {
    let mut target = scene_emoji_target(s);
    let wave = Emoji {
        id: Some("500".into()),
        name: Some("wave".into()),
        animated: false,
    };
    let party = Emoji {
        id: Some("501".into()),
        name: Some("party".into()),
        animated: true,
    };
    target.content =
        "Inline image <:wave:500>, text fallback <a:party:501>, and ordinary :wave:.".into();
    s.messages.insert("20".into(), vec![target]);
    s.guild_emojis
        .insert("100".into(), vec![wave.clone(), party]);
    let cache = s.cache.as_ref().expect("scene image cache");
    s.images.insert(
        wave.image_url().expect("wave URL"),
        cache.load(demo_png(32, 32, [80, 210, 160])),
    );
    s.emoji_picker = Some(EmojiPicker {
        message: Some("13".into()),
        ..EmojiPicker::default()
    });
}

fn scene_emoji_empty(s: &mut State) {
    scene_emoji_target(s);
    s.guild_emojis.insert("100".into(), Vec::new());
    s.emoji_picker = Some(EmojiPicker {
        message: Some("13".into()),
        ..EmojiPicker::default()
    });
    s.emoji_picker.as_mut().expect("picker").query.text = "not an emoji".into();
}

fn scene_emoji_error(s: &mut State) {
    scene_emoji_target(s);
    s.guild_emoji_errors
        .insert("100".into(), "mock request failed".into());
    s.emoji_picker = Some(EmojiPicker {
        message: Some("13".into()),
        ..EmojiPicker::default()
    });
}

fn scene_emoji_target(s: &mut State) -> Message {
    scene_main(s);
    s.replying = None;
    let mut messages = s.messages.remove("20").expect("scene messages");
    let mut target = messages.remove(2);
    target.embeds.clear();
    target.attachments.clear();
    target.reactions.clear();
    s.messages.insert("20".into(), vec![target.clone()]);
    target
}

/// Adds (or removes) the given server ids in `muted`, leaving every other entry alone. Returns how many changed.
fn scene_code(s: &mut State) {
    scene_main(s);
    let list = s.messages.get_mut("20").expect("scene messages");
    list.retain(|m| m.id == "14");
    let code = list.first_mut().expect("code scene message");
    let long = "x".repeat(120);
    code.content = format!(
        "Syntax samples:\n```rust\nfn main() {{ let answer: i32 = 42; println!(\"answer={{answer}}\"); }}\nlet payload = \"{long}\";\n```\n```python\ndef greet(name): return f\"hello, {{name}}\"\n```\n```unknown\nplain fallback: no lexer is selected\n```\nA long unbroken token: {long}"
    );
    s.replying = None;
}

fn scene_quote(s: &mut State) {
    scene_code(s);
    let list = s.messages.get_mut("20").expect("scene messages");
    list.first_mut().expect("quote scene message").content =
        "Before the quote\n> first **bold** line\n> second [link](https://example.com)\n1 > 0 stays ordinary\n\
         > ```\n> quoted > code\n> ```"
            .into();
}

fn scene_narrow(s: &mut State) {
    scene_code(s);
    crate::config::set(Config {
        show_members: true,
        ..Config::default()
    });
}

fn scene_normal(s: &mut State) {
    scene_main(s);
    crate::config::set(Config::default());
}

fn scene_hover_actions(s: &mut State) {
    scene_main(s);
    s.replying = None;
    if let Some(message) = s
        .messages
        .get_mut("20")
        .and_then(|list| list.iter_mut().find(|m| m.id == "15"))
    {
        message.attachments.clear();
    }
    rune::scene_hover("msg-15");
}

fn scene_search_populated(s: &mut State) {
    scene_main(s);
    s.panel = Some(ChannelPanel::Search);
    s.search_query.text = "renderer".into();
    let mut result = s.messages["20"][2].clone();
    result.channel_id = "22".into();
    result.content = "The GPU renderer keeps the entire window smooth.".into();
    s.search_results = Some(vec![s.messages["20"][0].clone(), result]);
}

fn scene_search_empty(s: &mut State) {
    scene_search_populated(s);
    s.search_query.text = "not found".into();
    s.search_results = Some(Vec::new());
}

fn scene_search_error(s: &mut State) {
    scene_search_populated(s);
    s.search_results = None;
    s.search_error = Some("HTTP 403: Search is unavailable for this server.".into());
}

fn scene_search_dm(s: &mut State) {
    scene_main(s);
    let channel = Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        last_message_id: Some("71".into()),
        ..Default::default()
    };
    s.guild = Some(DMS.into());
    s.dms = vec![channel];
    s.channel = Some("7".into());
    s.messages.insert(
        "7".into(),
        vec![Message {
            id: "71".into(),
            channel_id: "7".into(),
            author: demo_user("9", "Bob"),
            content: "The private conversation search returns this older message.".into(),
            timestamp: "2026-12-20T06:02:00+00:00".into(),
            ..Default::default()
        }],
    );
    s.panel = Some(ChannelPanel::Search);
    s.search_query.text = "private conversation".into();
    s.search_results = Some(s.messages["7"].clone());
}

fn scene_pins_populated(s: &mut State) {
    scene_main(s);
    s.panel = Some(ChannelPanel::Pins);
    s.pins_loaded = true;
    s.pins = vec![s.messages["20"][0].clone(), s.messages["20"][3].clone()];
}

fn scene_pins_empty(s: &mut State) {
    scene_pins_populated(s);
    s.pins.clear();
}

fn scene_forum(s: &mut State) {
    scene_main(s);
    let forum = Channel {
        id: "30".into(),
        kind: 15,
        name: Some("help-and-support".into()),
        parent_id: Some("10".into()),
        topic: Some("Ask questions and share answers.".into()),
        position: 3,
        available_tags: vec![ForumTag {
            id: "tag-q".into(),
            name: "Question".into(),
            emoji_name: Some("❓".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    s.channels
        .get_mut("100")
        .expect("scene guild channels")
        .push(forum);
    let thread = |id: &str, name: &str, owner: &str, last: &str, count: u32| Channel {
        id: id.into(),
        kind: 11,
        name: Some(name.into()),
        parent_id: Some("30".into()),
        owner_id: Some(owner.into()),
        last_message_id: Some(last.into()),
        message_count: Some(count),
        member_count: Some(4),
        applied_tags: vec!["tag-q".into()],
        thread_metadata: Some(ThreadMetadata {
            locked: id == "32",
            ..Default::default()
        }),
        starter_author: Some(demo_user(owner, if owner == "9" { "Bob" } else { "Cleo" })),
        ..Default::default()
    };
    s.threads.insert(
        "30".into(),
        vec![
            thread("31", "How do I load a texture?", "9", "9002", 8),
            thread("32", "Renderer crashes on launch", "8", "9004", 3),
        ],
    );
    s.forum_loaded.insert("30".into());
    s.unread.insert("32".into());
    s.channel = Some("30".into());
    s.replying = None;
}

fn scene_thread(s: &mut State) {
    scene_forum(s);
    s.channel = Some("31".into());
    let starter = Message {
        id: "31".into(),
        channel_id: "31".into(),
        content: "What's the expected URL shape for textures?".into(),
        author: demo_user("9", "Bob"),
        timestamp: "2026-12-20T05:58:03.000000+00:00".into(),
        ..Default::default()
    };
    let reply = Message {
        id: "32".into(),
        channel_id: "31".into(),
        content: "Put them under `assets/` and use a relative path.".into(),
        author: demo_user("8", "Cleo"),
        timestamp: "2026-12-20T06:01:03.000000+00:00".into(),
        ..Default::default()
    };
    s.messages.insert("31".into(), vec![starter, reply]);
}

fn scene_forum_empty(s: &mut State) {
    scene_forum(s);
    s.threads.insert("30".into(), vec![]);
}

fn scene_archived_threads(s: &mut State) {
    scene_forum(s);
    let thread = Channel {
        id: "33".into(),
        kind: 11,
        name: Some("How should I cache textures?".into()),
        parent_id: Some("30".into()),
        owner_id: Some("8".into()),
        last_message_id: Some("9012".into()),
        message_count: Some(12),
        member_count: Some(5),
        thread_metadata: Some(ThreadMetadata {
            archived: true,
            ..Default::default()
        }),
        starter_author: Some(demo_user("8", "Cleo")),
        ..Default::default()
    };
    s.archived_threads.insert("30".into(), vec![thread]);
    s.archives.insert("30".into(), Default::default());
    s.panel = Some(ChannelPanel::ArchivedThreads);
}

fn scene_forum_create(s: &mut State) {
    scene_forum(s);
    s.creating_post = true;
    s.post_title.text = "How do I load a texture?".into();
    s.post_body.text = "What path should I use for an image under assets/?".into();
}

fn scene_switcher(s: &mut State) {
    scene_main(s);
    s.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        ..Default::default()
    }];
    s.guilds.truncate(2);
    let mut sw = Switcher::default();
    sw.query.text = "r".into();
    s.switcher = Some(sw);
}

fn scene_palette(s: &mut State) {
    scene_switcher(s);
    s.switcher = Some(Switcher::default());
    let mut m = s.messages["20"][0].clone();
    (m.id, m.channel_id, m.guild_id) = ("900".into(), "22".into(), Some("100".into()));
    m.content = "Ann, can you take a look?".into();
    s.mention_unread.insert("22".into());
    s.mentions = vec![m];
}

fn scene_mute_all(s: &mut State) {
    scene_switcher(s);
    s.switcher.as_mut().expect("scene switcher").query.text = "mute all servers".into();
}

fn scene_settings(s: &mut State) {
    scene_main(s);
    s.screen = Screen::Settings;
    s.notification_mode = NotificationMode::Priority;
}

fn scene_amoled(s: &mut State) {
    scene_main(s);
    let mut cfg = (*crate::config::get()).clone();
    cfg.theme = Mode::Amoled;
    crate::config::set(cfg);
}

fn scene_settings_themes(s: &mut State) {
    scene_settings(s);
    let mut cfg = (*crate::config::get()).clone();
    cfg.theme = Mode::TokyoNight;
    crate::config::set(cfg);
}

fn scene_notifications(s: &mut State) {
    scene_main(s);
    s.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        ..Default::default()
    }];
    s.guild = Some(DMS.into());
    s.channel = None;
    s.unread.extend(["7".into(), "22".into()]);
    s.mention_unread.insert("22".into());
    s.notification_mode = NotificationMode::Priority;
    s.notification = Some(IncomingNotification {
        channel_id: "22".into(),
        guild_id: Some("100".into()),
        message_id: "90".into(),
        channel_name: "random".into(),
        author: "Cleo".into(),
        preview: "@Ann, could you review the new notification flow?".into(),
        is_dm: false,
        is_mention: true,
        expires_at: 5.0,
        account: None,
    });
}

fn scene_upload(s: &mut State) {
    scene_main(s);
    s.replying = None;
    let cache = s.cache.as_ref().expect("scene image cache");
    s.attachments = vec![
        PendingAttachment {
            id: 1,
            source: FileSource::Path("/scene/preview.png".into()),
            name: "preview.png".into(),
            size: Some(182_440),
            content_type: "image/png".into(),
            loading: false,
            error: None,
            preview: Some(cache.load(demo_png(120, 80, [60, 140, 210]))),
        },
        PendingAttachment {
            id: 2,
            source: FileSource::Path("/scene/notes.txt".into()),
            name: "notes.txt".into(),
            size: Some(932),
            content_type: "text/plain".into(),
            loading: false,
            error: None,
            preview: None,
        },
    ];
    s.draft.text = "Two files, one message.".into();
}

fn scene_uploading(s: &mut State) {
    scene_upload(s);
    s.uploading = Some(UploadInProgress {
        nonce: "1".into(),
        draft: s.draft.text.clone(),
        reply_to: None,
    });
}

fn scene_edit_files(s: &mut State) {
    scene_main(s);
    s.start_edit("15", &mut Tx::default());
}

fn scene_upload_limit(s: &mut State) {
    scene_upload(s);
    s.draft.clear();
    for id in 3..=6 {
        s.attachments.push(PendingAttachment {
            id,
            source: FileSource::Path(format!("/scene/file-{id}.bin").into()),
            name: format!("file-{id}.bin"),
            size: Some(7 * 1024 * 1024),
            content_type: "application/octet-stream".into(),
            loading: false,
            error: None,
            preview: None,
        });
    }
}

fn scene_login_token(s: &mut State) {
    s.login_mode = LoginMode::Token;
}

/// READY-seeded unread state: one unread guild channel and one unread DM, plus read channels.
fn scene_unread(s: &mut State) {
    scene_main(s);
    s.unread.clear();
    s.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        last_message_id: Some("205".into()),
        ..Default::default()
    }];
    let private_channels = s.dms.clone();
    let mut tx = Tx::default();
    s.apply(
        Event::Ready {
            private_channels,
            guild_channels: vec![],
            read_states: vec![
                ReadState {
                    channel_id: "20".into(),
                    last_message_id: Some("15".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
                ReadState {
                    channel_id: "22".into(),
                    last_message_id: Some("24".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
                ReadState {
                    channel_id: "23".into(),
                    last_message_id: Some("27".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
                ReadState {
                    channel_id: "7".into(),
                    last_message_id: Some("200".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
            ],
        },
        &mut tx,
    );
}

fn scene_friends(s: &mut State) {
    scene_main(s);
    s.guild = Some(FRIENDS.into());
    s.channel = None;
    s.friends_loaded = true;
    let mut bob = demo_user("9", "Bob");
    bob.avatar = Some("bobhash".into());
    let mut cleo = demo_user("8", "Cleo");
    cleo.bio = Some("Building little things with Rust and GPUs.".into());
    s.friends = vec![
        Relationship {
            id: bob.id.clone(),
            kind: 1,
            user: Some(bob),
            nickname: None,
        },
        Relationship {
            id: cleo.id.clone(),
            kind: 1,
            user: Some(cleo),
            nickname: None,
        },
    ];
}

fn scene_friends_empty(s: &mut State) {
    scene_friends(s);
    s.friends.clear();
}

fn scene_friends_loading(s: &mut State) {
    scene_main(s);
    s.guild = Some(FRIENDS.into());
    s.channel = None;
    s.friends_loaded = false;
    s.friends_loading = true;
}

fn scene_profile(s: &mut State) {
    scene_main(s);
    let mut user = demo_user("9", "Bob");
    user.username = "bob_builds".into();
    user.avatar = Some("bobhash".into());
    user.banner = Some("bannerhash".into());
    user.bio = Some("I like graphics, tiny tools, and making the terminal look nice.".into());
    user.accent_color = Some(0x5865f2);
    let img = s
        .cache
        .as_ref()
        .expect("scene image cache")
        .load(demo_png(64, 64, [200, 80, 60]));
    s.images.insert(user.avatar_url().unwrap(), img);
    s.profile_user = Some(user);
    s.profile_loading = false;
}

fn scene_profile_minimal(s: &mut State) {
    scene_profile(s);
    if let Some(user) = &mut s.profile_user {
        user.avatar = None;
        user.banner = None;
        user.bio = None;
        user.accent_color = None;
    }
}

fn scene_server_icons(s: &mut State) {
    scene_main(s);
    s.guilds[0].icon = Some("abc".into());
    let img = s
        .cache
        .as_ref()
        .expect("scene image cache")
        .load(demo_png(128, 128, [80, 160, 90]));
    s.images.insert(s.guilds[0].icon_url().expect("icon"), img);
}

fn scene_shortcuts(s: &mut State) {
    scene_main(s);
    s.shortcuts_open = true;
}

/// A server's command index as Discord sends it, for the slash command scenes.
fn demo_commands() -> serde_json::Value {
    serde_json::json!({
        "applications": [
            {"id": "500", "name": "ModBot", "bot_id": "500"},
            {"id": "600", "name": "Tools", "bot_id": "600"}
        ],
        "application_commands": [
            {"id": "501", "application_id": "500", "version": "1", "name": "ban", "description": "Ban a member from the server",
             "options": [
                {"type": 6, "name": "user", "description": "Who to ban", "required": true},
                {"type": 3, "name": "reason", "description": "Why, for the audit log"}]},
            {"id": "601", "application_id": "600", "version": "1", "name": "ping", "description": "Check the bot is awake"},
            {"id": "602", "application_id": "600", "version": "1", "name": "roll", "description": "Roll dice",
             "options": [{"type": 4, "name": "sides", "description": "Sides per die", "min_value": 2, "max_value": 100}]}
        ]
    })
}

fn scene_slash(s: &mut State) {
    scene_main(s);
    s.replying = None;
    let mut tx = Tx::default();
    for (source, index) in [
        (IndexSource::Guild("100".into()), demo_commands()),
        (IndexSource::User, serde_json::json!({})),
    ] {
        let result = Ok(parse_index(index));
        s.apply(Event::CommandIndex { source, result }, &mut tx);
    }
    s.draft.insert("/");
}

fn scene_slash_args(s: &mut State) {
    scene_slash(s);
    s.draft.clear();
    s.draft.insert("/ban user:");
}

fn scene_gif_search(s: &mut State) {
    scene_main(s);
    s.replying = None;
    let mut tx = Tx::default();
    s.draft.insert("/gif cats");
    s.sync_commands(&mut tx);
    let colors = [
        [200, 80, 80],
        [80, 150, 200],
        [110, 170, 90],
        [170, 110, 200],
        [210, 160, 70],
        [90, 90, 180],
    ];
    let gifs: Vec<crate::gif::Gif> = (0..colors.len())
        .map(|i| crate::gif::Gif {
            url: format!("https://klipy.com/gifs/cat-{i}"),
            preview: format!("https://static.klipy.com/cat-{i}.png"),
        })
        .collect();
    s.apply(
        Event::Gifs {
            query: "cats".into(),
            result: Ok(gifs.clone()),
        },
        &mut tx,
    );
    for (gif, color) in gifs.into_iter().zip(colors) {
        let bytes = Some(demo_png(220, 160, color).into());
        let url = gif.preview;
        s.apply(Event::GifPreview { url, bytes }, &mut tx);
    }
}

fn scene_menu(s: &mut State) {
    scene_main(s);
    let id = s.current_messages().last().map(|m| m.id.clone());
    let items = s.message_menu(&id.unwrap_or_default());
    s.open_menu(rune::PointerPress { x: 520.0, y: 220.0 }, items);
}

fn scene_dialog(s: &mut State) {
    use dialog::{Dialog, Field};
    scene_main(s);
    s.dialog = Some(Dialog::new(
        "Edit channel",
        "Save",
        vec![
            Field::text("name", "Channel name", "general"),
            Field::area("topic", "Topic", "Anything goes"),
            Field::toggle("nsfw", "Age-restricted", true),
            Field::choice("slow", "Slowmode", [("0", "Off"), ("5", "5 seconds")], "5"),
        ],
        |s, _, _| s.close_dialog(),
    ));
}

/// A busy server for `benches/view_instructions.rs`: 2000 messages and 300 online members.
fn scene_bench(s: &mut State) {
    scene_main(s);
    let body = [
        "plain words that wrap across the message column of a wide window, twice over",
        "**bold**, *italic*, `code` and a link https://example.com/docs",
        "> a quote\nand a reply under it with <@1>",
        "```rust\nfn main() { println!(\"hi\"); }\n```",
    ];
    let list = s.messages.get_mut("20").expect("scene messages");
    let template = list[0].clone();
    *list = (0..2000u32)
        .map(|i| Message {
            id: (1_000_000 + i).to_string(),
            content: body[i as usize % body.len()].into(),
            author: demo_user(&(1000 + i / 3 % 20).to_string(), "Member"),
            ..template.clone()
        })
        .collect();
    let mut members = vec![MemberItem::Group { id: "online".into(), count: 300 }];
    members.extend((0..300).map(|i| MemberItem::Member {
        user: demo_user(&(2000 + i).to_string(), &format!("Member {i}")),
        status: ["online", "idle", "dnd"][i % 3].into(),
    }));
    s.members.insert("100".into(), members);
}

/// The DM page of a long-time user for `benches/view_instructions.rs`: 400 conversations,
/// one open with 200 messages.
fn scene_bench_dms(s: &mut State) {
    scene_bench(s);
    s.dms = (0..400u32)
        .map(|i| Channel {
            id: (50_000 + i).to_string(),
            kind: if i % 10 == 9 { 3 } else { 1 },
            name: (i % 10 == 9).then(|| format!("Group {i}")),
            recipients: vec![demo_user(&(3000 + i).to_string(), &format!("Friend {i}"))],
            last_message_id: Some((2_000_000 + 400 - i).to_string()),
            ..Default::default()
        })
        .collect();
    let open = s.dms[0].id.clone();
    let mut list = s.messages.remove("20").expect("bench messages");
    list.truncate(200);
    for m in &mut list {
        m.channel_id = open.clone();
    }
    s.messages.insert(open.clone(), list);
    s.guild = Some(DMS.into());
    s.channel = Some(open);
}

/// How windows start rendering. `CpuFirst::Only` software-paints every frame for good, which
/// made scrolling and channel switches lag in 0.5.6; the default hands over to a hardware GPU.
pub const RENDERER: rune::CpuFirst = rune::CpuFirst::Auto;

pub fn spec() -> AppSpec<State> {
    AppSpec {
        scenes: &[
            ("main", scene_main),
            ("amoled", scene_amoled),
            ("settings-themes", scene_settings_themes),
            ("voice", scene_voice),
            ("voice-dm", scene_voice_dm),
            ("voice-error", scene_voice_error),
            ("unread", scene_unread),
            ("login-error", scene_login_error),
            ("login-offline", account::login::scene_offline),
            ("login-mfa", scene_login_mfa),
            ("login-token", scene_login_token),
            ("settings", scene_settings),
            ("notifications", scene_notifications),
            ("switcher", scene_switcher),
            ("palette", scene_palette),
            ("mute-all", scene_mute_all),
            ("edit-files", scene_edit_files),
            ("uploading", scene_uploading),
            ("embed", scene_embed),
            ("gif", scene_gif),
            ("friends", scene_friends),
            ("friends-empty", scene_friends_empty),
            ("friends-loading", scene_friends_loading),
            ("profile", scene_profile),
            ("profile-minimal", scene_profile_minimal),
            ("upload", scene_upload),
            ("upload-limit", scene_upload_limit),
            ("emoji", scene_emoji),
            ("emoji-empty", scene_emoji_empty),
            ("emoji-error", scene_emoji_error),
            ("code", scene_code),
            ("quote", scene_quote),
            ("bench", scene_bench),
            ("bench-dms", scene_bench_dms),
            ("narrow", scene_narrow),
            ("normal", scene_normal),
            ("hover-actions", scene_hover_actions),
            ("search", scene_search_populated),
            ("search-empty", scene_search_empty),
            ("search-error", scene_search_error),
            ("search-dm", scene_search_dm),
            ("pins", scene_pins_populated),
            ("pins-empty", scene_pins_empty),
            ("forum", scene_forum),
            ("thread", scene_thread),
            ("forum-empty", scene_forum_empty),
            ("archived-threads", scene_archived_threads),
            ("forum-create", scene_forum_create),
            ("server-icons", scene_server_icons),
            ("shortcuts", scene_shortcuts),
            ("slash", scene_slash),
            ("slash-args", scene_slash_args),
            ("gif-search", scene_gif_search),
            ("menu", scene_menu),
            ("badges", notify::scene_badges),
            ("login-qr", account::login::scene_qr),
            ("account", account::settings::scene_account),
            ("server-settings", admin::settings::scene_server_settings),
            ("server-roles", admin::settings::scene_roles),
            ("server-role", admin::settings::scene_role_edit),
            ("server-permissions", admin::settings::scene_role_permissions),
            ("server-engagement", admin::settings::scene_engagement),
            ("server-safety", admin::settings::scene_safety),
            ("server-access", admin::settings::scene_access),
            ("server-template", admin::settings::scene_template),
            ("server-soundboard", admin::settings::scene_soundboard),
            ("server-members", admin::settings::scene_members),
            ("automod", admin::settings::scene_automod),
            ("audit-log", admin::log::scene_audit),
            ("components", components::view::scene_components),
            ("components-v2", components::view::scene_layout),
            ("modal", components::modal::scene_modal),
            ("report", components::report::scene_report),
            ("thread-menu", threads::scene_sidebar_threads),
            ("forum-gallery", threads::forum::scene_gallery),
            ("events", threads::events::scene_events),
            ("age-gate", servers::access::scene_age_gate),
            ("no-permission", servers::access::scene_no_permission),
            ("invite", servers::invites::scene_invite),
            ("server-rules", servers::invites::scene_rules),
            ("status", people::status::scene_status),
            ("friends-pending", people::friends::scene_pending),
            ("blocked", people::friends::scene_blocked),
            ("mention-highlight", notify::scene_mention_highlight),
            ("notification-settings", notify::settings::scene_settings),
            ("voice-settings", voice::scene_voice_settings),
            ("incoming-call", calls::scene_incoming),
            ("stage", calls::scene_stage),
            ("soundboard", calls::scene_soundboard),
            ("call-video", video::scene_call),
            ("flair", people::flair::scene_flair),
            ("discovery", servers::discovery::scene_discovery),
            ("onboarding", admin::settings::scene_onboarding),
            ("share-options", video::scene_share),
            ("attachments", media::scene_attachments),
            ("image-viewer", media::scene_image_viewer),
            ("autocomplete", composing::scene_autocomplete),
            ("reply-ping", composing::scene_reply_ping),
            ("emoji-picker", composing::emoji::scene_emoji_picker),
            ("gif-picker", composing::gifs::scene_gif_picker),
            ("markdown", reading::scene_markdown),
            ("mentions", reading::scene_mentions),
            ("new-divider", reading::scene_new_divider),
            ("system-messages", content::scene_system_messages),
            ("stickers", content::scene_stickers),
            ("forward", content::scene_forward),
            ("forward-to", content::scene_forward_to),
            ("poll", content::scene_poll),
            ("search-filters", search::scene_search_filters),
            ("reaction-users", reactions::scene_reaction_users),
            ("dialog", scene_dialog),
        ],
        setup: Some(|s: &mut State, waker| {
            // RUNECORD_API / RUNECORD_GATEWAY point the app at a test server (see examples/mock_discord.rs);
            // the keyring is left alone then.
            let api = std::env::var("RUNECORD_API").ok();
            let gateway = std::env::var("RUNECORD_GATEWAY").ok();
            // Headless scene snapshots (--scene/--snap) must never log in to a real account.
            let headless = std::env::args().any(|a| a == "--scene" || a == "--snap");
            i18n::choose(&crate::config::get().language);
            composing::spelling::choose();
            s.persist_token = api.is_none() && gateway.is_none() && !headless;
            if !headless {
                s.notification_mode = crate::config::get().notification_mode;
                s.notice = crate::config::problem();
            }
            s.system_notifications = !headless;
            // Mock runs keep visit history in memory only, like the token.
            if s.persist_token
                && let Some(path) = history::path()
            {
                s.history_path = Some(path);
            }
            s.cache = Some(ImageCache::new(waker.clone()));
            // Headless scene snapshots show stills and never start playback.
            if !headless {
                s.media_waker = Some(waker.clone());
                worker::picture::on_picture(waker.clone());
                crate::presence::on_change(waker.clone());
            }
            // A closed window isn't polled: its events are taken in through the app's handle.
            let wake: Waker = Arc::new(move || {
                waker();
                if let Some(app) = notify::tray::APP.get()
                    && !app.is_visible()
                {
                    app.update(|s, tx| {
                        let now = tx.clock();
                        s.tick(now, tx);
                    });
                }
            });
            let api = api.unwrap_or_else(|| crate::api::DEFAULT_BASE.into());
            let gateway = gateway.unwrap_or_else(|| crate::gateway::DEFAULT_URL.into());
            s.start_accounts(std::rc::Rc::new(move || worker::start(wake.clone(), api.clone(), gateway.clone())));
        }),
        poll: Some(|s: &mut State, now, tx: &mut Tx| s.tick(now, tx)),
        ..AppSpec::new("runecord", (1040.0, 680.0), State::default, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(channel: &str, author: &str) -> Message {
        Message {
            id: "1".into(),
            channel_id: channel.into(),
            content: "x".into(),
            author: demo_user(author, "X"),
            timestamp: "2026-12-20T05:59:03.000000+00:00".into(),
            attachments: vec![],
            mentions: vec![],
            ..Default::default()
        }
    }

    #[test]
    fn gif_preflight_accepts_small_animations_and_caps_frames() {
        assert_eq!(gif_frame_count(&demo_gif(2)), Some(2));
        assert_eq!(
            gif_frame_count(&demo_gif(MAX_ANIMATED_GIF_FRAMES + 1)),
            Some(MAX_ANIMATED_GIF_FRAMES + 1)
        );
        assert_eq!(gif_frame_count(b"GIF89a"), None);
        assert!(!is_gif_media_url(
            "https://cdn.discordapp.com/a.png?format=png"
        ));
        assert!(is_gif_media_url(
            "https://cdn.discordapp.com/a.webp?format=gif"
        ));
    }

    #[test]
    fn voice_state_reducer_tracks_self_leave_and_clears_sessions_on_disconnect() {
        let mut s = State {
            me: Some(demo_user("1", "Ann")),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::VoiceState {
                guild: Some("100".into()),
                channel: Some("12".into()),
                user: "1".into(),
                session: "self-session".into(),
                self_mute: true,
                self_deaf: false,
                self_stream: true,
                local: true,
            },
            &mut tx,
        );
        s.apply(
            Event::VoiceState {
                guild: Some("100".into()),
                channel: Some("12".into()),
                user: "9".into(),
                session: "remote-session".into(),
                self_mute: true,
                self_deaf: false,
                self_stream: false,
                local: false,
            },
            &mut tx,
        );
        assert_eq!(s.voice_channel.as_deref(), Some("12"));
        assert_eq!(s.voice_guild.as_deref(), Some("100"));
        assert!(s.voice_muted);
        assert!(s.self_stream);
        assert_eq!(
            s.voice_sessions.get("9"),
            Some(&(Some("12".into()), "remote-session".into(), true, false))
        );
        s.apply(
            Event::VoiceState {
                guild: Some("100".into()),
                channel: None,
                user: "9".into(),
                session: "remote-session".into(),
                self_mute: false,
                self_deaf: false,
                self_stream: false,
                local: false,
            },
            &mut tx,
        );
        assert!(!s.voice_sessions.contains_key("9"));
        s.apply(
            Event::VoiceState {
                guild: Some("100".into()),
                channel: None,
                user: "1".into(),
                session: "self-session".into(),
                self_mute: false,
                self_deaf: false,
                self_stream: false,
                local: true,
            },
            &mut tx,
        );
        assert_eq!(s.voice_channel, None);
        assert!(!s.voice_muted);
        assert!(!s.voice_deafened);
        assert!(!s.self_stream);
        s.apply(
            Event::VoiceState {
                guild: Some("100".into()),
                channel: Some("12".into()),
                user: "8".into(),
                session: "late-session".into(),
                self_mute: false,
                self_deaf: false,
                self_stream: false,
                local: false,
            },
            &mut tx,
        );
        s.end_call();
        assert!(s.voice_sessions.is_empty());
        assert_eq!(s.voice_guild, None);
    }

    #[test]
    fn voice_on_another_device_does_not_look_connected_here() {
        let mut s = State {
            me: Some(demo_user("1", "Ann")),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::VoiceState {
                guild: Some("100".into()),
                channel: Some("12".into()),
                user: "1".into(),
                session: "phone".into(),
                self_mute: false,
                self_deaf: false,
                self_stream: false,
                local: false,
            },
            &mut tx,
        );
        // The mute button would otherwise pull the call onto this client.
        assert_eq!(s.voice_channel, None);
        assert!(s.voice_sessions.contains_key("1"));
    }
    #[test]
    fn a_participant_going_live_is_offered_until_they_stop() {
        let mut s = State::default();
        let mut tx = Tx::default();
        let state = |self_stream| Event::VoiceState {
            guild: Some("1".into()),
            channel: Some("voice".into()),
            user: "3".into(),
            session: "friend".into(),
            self_mute: false,
            self_deaf: false,
            self_stream,
            local: false,
        };
        s.apply(state(true), &mut tx);
        assert!(s.live.contains("3"));
        s.apply(state(false), &mut tx);
        assert!(!s.live.contains("3"));
    }

    #[test]
    fn watch_failure_clears_the_selection() {
        let mut s = State { watching_stream: Some("guild:1:voice:owner".into()), ..State::default() };
        let mut tx = Tx::default();
        s.apply(Event::StreamWatchEnded {
            stream_key: "guild:1:voice:owner".into(),
            error: Some("connection refused".into()),
        }, &mut tx);
        assert_eq!(s.watching_stream, None);
        assert_eq!(s.notice.as_deref(), Some("Screen-share watch failed: connection refused"));
    }

    #[test]
    fn gif_image_event_keeps_a_first_frame_fallback_and_animation_control() {
        let url = "https://media.discordapp.net/attachments/1/2/loop.gif?format=gif";
        let mut s = State {
            cache: Some(ImageCache::new(Arc::new(|| {}))),
            ..State::default()
        };
        s.apply(
            Event::Image {
                url: url.into(),
                bytes: Some(demo_gif(2).into()),
            },
            &mut Tx::default(),
        );
        assert!(s.images.contains_key(url));
        assert!(s.image_fallbacks.contains_key(url));
        assert!(s.animation_controls.contains_key(url));
        let image = s.images.get(url).unwrap();
        assert_eq!(image.wait(), Ok([1, 1]));
        assert!(image.is_animated());
        assert_eq!(image.frame_count(), 2);
        assert_eq!(s.image_fallbacks[url].wait(), Ok([1, 1]));
        assert!(!s.image_fallbacks[url].is_animated());
        assert!(image_pixels(&s, url).is_some());
    }

    #[test]
    fn gif_headless_scene_uses_only_synthetic_media() {
        let mut s = State::default();
        scene_gif(&mut s);
        let list = &s.messages["20"];
        assert!(list[4].attachments.iter().any(|a| a.is_animated_gif()));
        assert!(list[2].embeds[0].image_preview_url().is_some());
        assert_eq!(s.images.len(), 4); // screenshot, avatar, emoji, and synthetic GIF
        assert_eq!(s.animation_controls.len(), 1);
    }

    #[test]
    fn non_own_message_can_show_pin_action_without_own_message_actions() {
        let mut s = State::default();
        scene_main(&mut s);
        let other = s.messages["20"].iter().find(|m| m.id == "11").unwrap();
        assert!(!s.is_mine(other));
        assert!(pin_action_available(&s, other));
        let mut stale = other.clone();
        stale.channel_id = "21".into();
        assert!(!pin_action_available(&s, &stale));
    }

    #[test]
    fn successful_unpin_removes_list_item_but_error_preserves_it() {
        let mut s = State {
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            pinned_messages: HashSet::from([("20".into(), "12".into())]),
            pins: vec![Message {
                id: "12".into(),
                channel_id: "20".into(),
                ..Default::default()
            }],
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::Error("Unpin failed: Missing permissions".into()),
            &mut tx,
        );
        assert_eq!(s.pins.len(), 1);
        assert!(s.pinned_messages.contains(&("20".into(), "12".into())));

        s.apply(
            Event::PinUpdated {
                channel: "20".into(),
                message: "12".into(),
                pinned: false,
            },
            &mut tx,
        );
        assert!(s.pins.is_empty());
        assert!(!s.pinned_messages.contains(&("20".into(), "12".into())));
        assert_eq!(s.notice.as_deref(), Some("Message unpinned"));
    }

    #[test]
    fn pin_status_from_history_updates_and_refreshes_the_open_pin_list() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            pins_request: 4,
            pins_loading: false,
            ..State::default()
        };
        let mut tx = Tx::default();
        let pinned: Message = serde_json::from_value(serde_json::json!({
            "id": "12",
            "channel_id": "20",
            "author": {"id": "2", "username": "bob"},
            "pinned": true
        }))
        .unwrap();
        s.apply(Event::Message(pinned), &mut tx);
        assert!(s.pinned_messages.contains(&("20".into(), "12".into())));
        assert_eq!(s.messages["20"][0].pinned, Some(true));

        s.apply(
            Event::MessageUpdate {
                channel: "20".into(),
                id: "12".into(),
                content: None,
                edited: None,
                pinned: Some(false),
                embeds: None,
                flags: None,
                attachments: None,
            },
            &mut tx,
        );
        assert!(!s.pinned_messages.contains(&("20".into(), "12".into())));
        assert_eq!(s.messages["20"][0].pinned, Some(false));

        s.apply(
            Event::PinUpdated {
                channel: "20".into(),
                message: "12".into(),
                pinned: true,
            },
            &mut tx,
        );
        assert!(s.pins_loading);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Pins { channel, request }) if channel == "20" && request == 5));
        assert!(s.pinned_messages.contains(&("20".into(), "12".into())));

        s.apply(Event::PinsChanged("20".into()), &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Pins { channel, request }) if channel == "20" && request == 6));
    }

    #[test]
    fn background_pin_refresh_reconciles_cached_flags_and_discards_stale_pages() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut message = msg("20", "2");
        message.id = "12".into();
        message.pinned = Some(false);
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            pins_request: 8,
            messages: HashMap::from([("20".into(), vec![message])]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::Pins {
                channel: "20".into(),
                request: 8,
                messages: vec![Message {
                    id: "12".into(),
                    channel_id: "20".into(),
                    ..Default::default()
                }],
            },
            &mut tx,
        );
        assert_eq!(s.messages["20"][0].pinned, Some(true));
        assert!(s.pinned_messages.contains(&("20".into(), "12".into())));

        s.apply(
            Event::PinUpdated {
                channel: "20".into(),
                message: "12".into(),
                pinned: true,
            },
            &mut tx,
        );
        assert_eq!(s.pins_request, 9);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Pins { channel, request }) if channel == "20" && request == 9));
        s.apply(
            Event::Pins {
                channel: "20".into(),
                request: 8,
                messages: Vec::new(),
            },
            &mut tx,
        );
        assert_eq!(s.messages["20"][0].pinned, Some(true));
        assert!(s.pinned_messages.contains(&("20".into(), "12".into())));

        s.apply(
            Event::Pins {
                channel: "20".into(),
                request: 9,
                messages: Vec::new(),
            },
            &mut tx,
        );
        assert_eq!(s.messages["20"][0].pinned, Some(false));
        assert!(!s.pinned_messages.contains(&("20".into(), "12".into())));
    }

    #[test]
    fn closing_pin_panel_keeps_current_channel_refresh() {
        let mut s = State {
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            pins_request: 3,
            pins_loading: true,
            ..State::default()
        };
        s.close_panel();
        assert_eq!(s.pins_request, 3);
        s.apply(
            Event::Pins {
                channel: "20".into(),
                request: 3,
                messages: vec![Message {
                    id: "12".into(),
                    channel_id: "20".into(),
                    ..Default::default()
                }],
            },
            &mut Tx::default(),
        );
        assert!(s.pinned_messages.contains(&("20".into(), "12".into())));
    }

    #[test]
    fn thread_headless_scenes_cover_archives_and_post_creation() {
        let mut archived = State::default();
        scene_archived_threads(&mut archived);
        assert_eq!(archived.panel, Some(ChannelPanel::ArchivedThreads));
        assert!(archived.archives.contains_key("30"));
        assert_eq!(
            archived.archived_threads["30"][0].title(),
            "How should I cache textures?"
        );
        assert!(
            archived.archived_threads["30"][0]
                .thread_metadata
                .as_ref()
                .is_some_and(|metadata| metadata.archived)
        );

        let mut create = State::default();
        scene_forum_create(&mut create);
        assert!(create.creating_post);
        assert!(create.current_channel().is_some_and(Channel::is_forum));
        assert!(!create.post_title.text.is_empty() && !create.post_body.text.is_empty());
    }

    #[test]
    fn responsive_layout_compacts_navigation_before_chat_collapses() {
        let cfg = Config::default();
        assert_eq!(
            responsive_layout(1040.0, &cfg),
            ResponsiveLayout {
                rail_width: 72.0,
                sidebar_width: 240.0,
                members_available: true,
                members_visible: true,
            }
        );
        assert_eq!(
            responsive_layout(800.0, &cfg),
            ResponsiveLayout {
                rail_width: 72.0,
                sidebar_width: 200.0,
                members_available: false,
                members_visible: false,
            }
        );
        assert_eq!(
            responsive_layout(640.0, &cfg),
            ResponsiveLayout {
                rail_width: 64.0,
                sidebar_width: 160.0,
                members_available: false,
                members_visible: false,
            }
        );
        let no_members = Config {
            show_members: false,
            ..cfg
        };
        let wide_without_members = responsive_layout(1040.0, &no_members);
        assert!(wide_without_members.members_available && !wide_without_members.members_visible);
    }

    /// Pages make everything outside them inert.
    #[test]
    fn menus_and_calls_over_a_page_take_clicks() {
        let mut s = State::default();
        calls::scene_incoming(&mut s);
        s.open_page("Page", |_, _| el());
        s.open_menu(rune::PointerPress { x: 40.0, y: 300.0 }, vec![menu::MenuItem::new("Run", |s, _| s.toast("ran"))]);
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt.click("menu-0");
        settle(&mut rt);
        assert_eq!(rt.state.toast.as_ref().map(|t| t.0.as_str()), Some("ran"));
        assert!(rt.state.menu.is_none());
        rt.click("call-decline");
        settle(&mut rt);
        assert!(rt.elements().iter().all(|e| e.key.as_deref() != Some("incoming-call")));
    }

    #[test]
    fn a_narrow_window_keeps_everything_inside() {
        const WIDTH: f32 = 500.0;
        let open = |scene: fn(&mut State)| {
            let mut s = State::default();
            scene(&mut s);
            let mut rt = rune::Runtime::new(s, view, (WIDTH, 700.0), rune::Env::new(true, 1.0));
            settle(&mut rt);
            rt
        };
        let inside = |rt: &rune::Runtime<State>, keys: &[&str]| {
            for key in keys {
                let [x, _, w, _] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(*key)).unwrap_or_else(|| panic!("no {key}")).rect;
                assert!(w > 0.0 && x >= 0.0 && x + w <= WIDTH, "{key}: {x} + {w}");
            }
        };
        let rt = open(scene_main);
        inside(&rt, &["search-open", "pins-open", "archived-open", "channel-more", "settings"]);
        let rect = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect;
        let (rail, tile) = (rect("rail"), rect("guild-@dms"));
        assert!(tile[0] + tile[2] <= rail[0] + rail[2], "{tile:?} in {rail:?}");
        inside(&open(scene_settings), &["settings-done", "theme-preview-auto", "accent-0"]);
        inside(&open(scene_switcher), &["switcher-input", "sw-0"]);

        // The server settings show their pages and the open one in turn.
        let mut rt = open(admin::settings::scene_roles);
        inside(&rt, &["page-close", "role-new"]);
        rt.click("settings-pages");
        settle(&mut rt);
        inside(&rt, &["server-tab-Members", "page-close"]);
        rt.click("server-tab-Members");
        settle(&mut rt);
        inside(&rt, &["settings-pages", "settings-find"]);
    }

    /// Runs enough frames for queued input and follow-up layout to apply.
    fn settle(rt: &mut rune::Runtime<State>) {
        for _ in 0..3 {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn composer_grows_with_the_draft_up_to_a_cap_and_keeps_controls_visible() {
        const SIZE: (f32, f32) = (1040.0, 700.0);
        fn rect(rt: &rune::Runtime<State>, key: &str) -> [f32; 4] {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("no element keyed {key}"))
                .rect
        }
        let mut s = State::default();
        scene_main(&mut s);
        s.draft.clear();
        s.draft.focused = true;
        let mut rt = rune::Runtime::new(s, view, SIZE, rune::Env::new(true, 1.0));

        let line = body_style().line_px();
        let cap = COMPOSER_MAX_LINES as f32 * line + sc(24.0);
        let set = |rt: &mut rune::Runtime<State>, text: &str| {
            rt.state.draft.text = text.to_owned();
            rt.state.draft.set_caret(text.len());
            settle(rt);
            assert_eq!(rt.state.draft.text, text);
            assert_eq!(rt.state.draft.focus, text.len());
            assert!(rt.state.draft.focused);
            let bar = rect(rt, "composer-bar");
            for key in ["attach", "send"] {
                if key == "send" && text.is_empty() {
                    continue;
                }
                let r = rect(rt, key);
                assert!(r[2] > 0.0 && r[1] >= bar[1] && r[1] + r[3] <= bar[1] + bar[3]);
                assert!(
                    r[0] >= bar[0] && r[0] + r[2] <= bar[0] + bar[2] + 0.5,
                    "{key} {r:?}"
                );
            }
            assert!(bar[1] + bar[3] <= SIZE.1, "bar leaves the window: {bar:?}");
            (bar, rect(rt, "composer"))
        };

        let height = |rt: &mut rune::Runtime<State>, text: &str| set(rt, text).0[3];

        let empty = height(&mut rt, "");
        let short = height(&mut rt, "hello");
        assert!((short - empty).abs() < 1.0);
        let multiline = height(&mut rt, "one\ntwo\nthree\nfour");
        assert!(multiline >= 4.0 * line + sc(24.0) - 0.5, "{multiline}");
        let wrapped = height(&mut rt, &"wrapping words ".repeat(5));
        assert!(wrapped > short + line - 0.5 && wrapped < cap, "{wrapped}");

        // Past the cap the field overflows its viewport, which follows the caret.
        set(&mut rt, "");
        rt.paste("pasted line\n".repeat(40));
        settle(&mut rt);
        assert_eq!(rt.state.draft.text, "pasted line\n".repeat(40));
        let (bar, field) = (rect(&rt, "composer-bar"), rect(&rt, "composer"));
        assert!((bar[3] - cap).abs() < 0.5, "{} != {cap}", bar[3]);
        assert!(field[3] > bar[3], "overflow scrolls inside the viewport");
        // The last line ends one padding above the field's bottom edge.
        let below = field[1] + field[3] - (bar[1] + bar[3]);
        assert!(
            below > -0.5 && below < sc(12.0) + 0.5,
            "caret at end: {field:?}"
        );
        rt.key(KeyEvent {
            key: Key::Home,
            mods: rune::Mods {
                ctrl: true,
                ..Default::default()
            },
        });
        settle(&mut rt);
        assert_eq!(rt.state.draft.focus, 0);
        let field = rect(&rt, "composer");
        assert!(
            (field[1] - bar[1]).abs() < sc(12.0) + 0.5,
            "caret at start: {field:?}"
        );

        let shrunk = height(&mut rt, "hello");
        assert!((shrunk - short).abs() < 0.5);

        // Shift+Return adds a line to the draft instead of sending it.
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods {
                shift: true,
                ..Default::default()
            },
        });
        settle(&mut rt);
        assert_eq!(rt.state.draft.text, "hello\n");
        assert!(rect(&rt, "composer-bar")[3] >= 2.0 * line + sc(24.0) - 0.5);
    }

    #[test]
    fn pasted_and_dropped_files_are_attached_while_text_still_pastes() {
        use rune::ClipboardImage;
        const SIZE: (f32, f32) = (1040.0, 700.0);
        let runtime = |focused: bool| {
            let mut s = State::default();
            scene_main(&mut s);
            s.draft.clear();
            s.draft.focused = focused;
            let mut rt = rune::Runtime::new(s, view, SIZE, rune::Env::new(true, 1.0));
            settle(&mut rt);
            rt
        };
        let png = demo_png(4, 4, [1, 2, 3]);
        let image = ClipboardImage::from_png(png.clone()).expect("png");

        let mut rt = runtime(true);
        // A file manager puts the paths on the clipboard as text too.
        rt.paste_content(ClipboardContent::new("/tmp/a.txt").with_files(["/tmp/a.txt".into()]));
        settle(&mut rt);
        assert_eq!(rt.state.draft.text, "");
        assert_eq!(rt.state.attachments.len(), 1);

        rt.paste_content(ClipboardContent::default().with_image(image.clone()));
        settle(&mut rt);
        assert_eq!(rt.state.attachments.len(), 2);
        assert_eq!(rt.state.attachments[1].name, "image.png");
        assert_eq!(
            rt.state.attachments[1].source,
            FileSource::Memory(png.into())
        );

        // Copied text that also carries a rendering of itself pastes as text.
        rt.paste_content(ClipboardContent::new("two cells").with_image(image));
        settle(&mut rt);
        assert_eq!(rt.state.draft.text, "two cells");
        assert_eq!(rt.state.attachments.len(), 2);

        let mut rt = runtime(false);
        rt.paste_content(ClipboardContent::default().with_files(["/tmp/b.txt".into()]));
        rt.drop_files(
            vec!["/tmp/c.txt".into()],
            Some((SIZE.0 / 2.0, SIZE.1 / 2.0)),
        );
        settle(&mut rt);
        assert!(!rt.state.draft.focused);
        assert_eq!(rt.state.attachments.len(), 2);
    }

    #[test]
    fn switcher_filters_ranks_and_picks() {
        let mut s = State::default();
        scene_switcher(&mut s);
        let labels = |s: &State| {
            s.switcher_entries()
                .into_iter()
                .map(|e| e.label)
                .collect::<Vec<_>>()
        };
        let all = labels(&s);
        assert!(all.contains(&"random".to_owned()) && all.contains(&"Rune Club".to_owned()));
        // Prefix matches rank first.
        assert!(all[0].to_lowercase().starts_with('r'));
        s.switcher.as_mut().unwrap().query.text = "#gen".into();
        assert_eq!(labels(&s), ["general"]);
        s.switcher.as_mut().unwrap().query.text = "general".into();
        // The mute toggle for the open channel also matches by name; the channel itself ranks first.
        assert_eq!(labels(&s), ["general", "Mute channel #general"]);
        s.switcher.as_mut().unwrap().query.text = "bob".into();
        assert_eq!(labels(&s), ["Bob"]);
        s.switcher.as_mut().unwrap().query.text = "zzz".into();
        assert!(labels(&s).is_empty());
    }

    #[test]
    fn mute_all_palette_actions_are_searchable_and_headless_scene_visible() {
        let mut s = State::default();
        scene_mute_all(&mut s);
        let visible = s
            .switcher_entries()
            .into_iter()
            .map(|e| e.label)
            .collect::<Vec<_>>();
        assert_eq!(visible, ["Mute all servers", "Unmute all servers"]);

        s.switcher.as_mut().unwrap().query.text = "unmute all servers".into();
        let visible = s
            .switcher_entries()
            .into_iter()
            .map(|e| e.label)
            .collect::<Vec<_>>();
        assert_eq!(visible, ["Unmute all servers"]);
    }

    #[test]
    fn relationship_state_tracks_friend_add_update_remove() {
        let mut s = State::default();
        let mut tx = Tx::default();
        let friend = |id: &str, name: &str, kind| Relationship {
            id: id.into(),
            kind,
            user: Some(demo_user(id, name)),
            nickname: None,
        };
        s.apply(
            Event::Friends(vec![friend("2", "Bob", 1), friend("3", "Cleo", 2)]),
            &mut tx,
        );
        assert!(s.friends_loaded && !s.friends_loading);
        assert_eq!(
            s.friends
                .iter()
                .map(Relationship::friend_id)
                .collect::<Vec<_>>(),
            ["2"]
        );
        s.apply(Event::RelationshipAdd(friend("3", "Cleo", 1)), &mut tx);
        s.apply(Event::RelationshipAdd(friend("3", "Cleo", 1)), &mut tx);
        assert_eq!(s.friends.len(), 2, "duplicate adds are idempotent");
        s.apply(Event::RelationshipUpdate(friend("2", "Bob", 2)), &mut tx);
        assert_eq!(
            s.friends
                .iter()
                .map(Relationship::friend_id)
                .collect::<Vec<_>>(),
            ["3"]
        );
        s.apply(Event::RelationshipRemove("3".into()), &mut tx);
        assert!(s.friends.is_empty());
    }

    #[test]
    fn friend_requests_are_actionable_and_group_dm_selection_creates_channel() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            ..State::default()
        };
        let mut tx = Tx::default();
        let request = Relationship {
            id: "4".into(),
            kind: 3,
            user: Some(demo_user("4", "Dee")),
            nickname: None,
        };
        s.apply(Event::Friends(vec![request]), &mut tx);
        assert_eq!(s.friend_requests.len(), 1);
        s.respond_friend_request("4", true);
        s.respond_friend_request("4", true);
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::AcceptFriendRequest { user_id }) if user_id == "4")
        );
        assert!(
            rx.try_recv().is_err(),
            "duplicate clicks must not enqueue another action"
        );
        assert!(s.pending_friend_updates.contains("4"));
        s.apply(Event::FriendRequestAccepted("4".into()), &mut tx);
        assert!(s.friend_requests.is_empty());
        assert!(!s.pending_friend_updates.contains("4"));
        assert_eq!(
            s.friends
                .iter()
                .map(Relationship::friend_id)
                .collect::<Vec<_>>(),
            ["4"]
        );

        s.apply(
            Event::Friends(vec![Relationship {
                id: "5".into(),
                kind: 3,
                user: Some(demo_user("5", "Eve")),
                nickname: None,
            }]),
            &mut tx,
        );
        s.respond_friend_request("5", false);
        s.respond_friend_request("5", false);
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::DeclineFriendRequest { user_id }) if user_id == "5")
        );
        assert!(
            rx.try_recv().is_err(),
            "duplicate clicks must not enqueue another action"
        );
        s.apply(Event::FriendRequestDeclined("5".into()), &mut tx);
        assert!(s.friend_requests.is_empty());

        let bob = demo_user("2", "Bob");
        let dee = demo_user("4", "Dee");
        s.toggle_group_dm_member(&bob);
        s.toggle_group_dm_member(&dee);
        s.create_group_dm();
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::CreateGroupDm { user_ids }) if user_ids == ["2", "4"])
        );
        s.apply(
            Event::GroupDmCreated(Channel {
                id: "71".into(),
                kind: 3,
                recipients: vec![bob, dee],
                ..Default::default()
            }),
            &mut tx,
        );
        assert!(s.group_dm_selection.is_empty());
        assert!(!s.group_dm_creating);
        assert_eq!(s.guild.as_deref(), Some(DMS));
        assert_eq!(s.channel.as_deref(), Some("71"));
    }

    #[test]
    fn profile_request_success_and_failure_update_only_the_open_profile() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            guild: Some("100".into()),
            guilds: vec![Guild {
                id: "100".into(),
                name: "Rune Club".into(),
                icon: None,
            }],
            ..State::default()
        };
        let mut tx = Tx::default();
        let bob = demo_user("2", "Bob");
        s.show_profile(bob.clone());
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::Profile { user_id, guild_id, request }) if user_id == "2" && guild_id.as_deref() == Some("100") && request == 1
        ));
        s.show_profile(bob.clone());
        assert!(matches!(rx.try_recv(), Ok(Cmd::Profile { request: 2, .. })));
        let mut full = bob.clone();
        full.bio = Some("hello".into());
        s.apply(
            Event::Profile {
                user_id: "2".into(),
                request: 1,
                user: full,
            },
            &mut tx,
        );
        assert!(s.profile_loading && s.profile_user.as_ref().is_some_and(|user| user.bio.is_none()));
        let mut latest = bob.clone();
        latest.bio = Some("current profile".into());
        s.apply(
            Event::Profile {
                user_id: "2".into(),
                request: 2,
                user: latest,
            },
            &mut tx,
        );
        assert_eq!(
            s.profile_user.as_ref().and_then(|u| u.bio.as_deref()),
            Some("current profile")
        );
        assert!(!s.profile_loading && s.profile_error.is_none());
        s.show_profile(bob);
        s.apply(
            Event::ProfileFailed {
                user_id: "2".into(),
                request: 3,
                error: "forbidden".into(),
            },
            &mut tx,
        );
        assert_eq!(s.profile_error.as_deref(), Some("forbidden"));
        s.show_profile(demo_user("3", "Cleo"));
        s.apply(
            Event::ProfileFailed {
                user_id: "2".into(),
                request: 3,
                error: "stale".into(),
            },
            &mut tx,
        );
        assert!(s.profile_loading && s.profile_error.is_none());
    }

    #[test]
    fn profile_layout_keeps_actions_inside_short_viewports() {
        for (height, scale) in [
            (300.0, 1.0),
            (360.0, 1.0),
            (420.0, 1.0),
            (600.0, 1.0),
            (768.0, 1.0),
            (700.0, 1.25),
            (600.0, 2.0),
        ] {
            let (card, top) = profile_layout(height, scale);
            assert!(card >= 240.0);
            assert!((card + top * 2.0) * scale <= height + 0.01);
        }
    }

    #[test]
    fn friend_dm_opens_existing_or_creates_and_selects_a_channel() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let bob = demo_user("2", "Bob");
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_dm_for(&bob, &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::CreateDm { user_id }) if user_id == "2"));
        s.apply(
            Event::DmCreated {
                user_id: "2".into(),
                channel: Channel {
                    id: "70".into(),
                    kind: 1,
                    recipients: vec![bob.clone()],
                    ..Default::default()
                },
            },
            &mut tx,
        );
        assert_eq!(s.guild.as_deref(), Some(DMS));
        assert_eq!(s.channel.as_deref(), Some("70"));
        assert_eq!(s.dms[0].title(), "Bob");
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "70"));
        s.open_dm_for(&bob, &mut tx);
        assert!(rx.try_recv().is_err(), "its history is on its way already");
        assert!(s.pending_dms.is_empty());
    }

    #[test]
    fn friend_dm_lookup_ignores_group_channels() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let bob = demo_user("2", "Bob");
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            dms: vec![Channel {
                id: "71".into(),
                kind: 3,
                recipients: vec![bob.clone(), demo_user("4", "Dee")],
                ..Default::default()
            }],
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_dm_for(&bob, &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::CreateDm { user_id }) if user_id == "2"));
        s.apply(
            Event::DmCreated {
                user_id: "2".into(),
                channel: Channel {
                    id: "72".into(),
                    kind: 3,
                    recipients: vec![bob, demo_user("4", "Dee")],
                    ..Default::default()
                },
            },
            &mut tx,
        );
        assert!(s.channel.is_none());
        assert!(s.pending_dms.is_empty());
        assert!(s.dms.iter().all(|channel| channel.id != "72"));
    }

    #[test]
    fn group_dm_selection_is_bounded_and_cleared_when_friend_is_removed() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            me: Some(demo_user("1", "Ann")),
            ..State::default()
        };
        for id in 2..=12 {
            s.toggle_group_dm_member(&demo_user(&id.to_string(), &format!("User {id}")));
        }
        s.toggle_group_dm_member(&demo_user("1", "Ann"));
        assert_eq!(s.group_dm_selection.len(), MAX_GROUP_DM_RECIPIENTS);
        s.create_group_dm();
        assert!(s.group_dm_creating);
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::CreateGroupDm { user_ids }) if user_ids.len() == MAX_GROUP_DM_RECIPIENTS)
        );
        s.create_group_dm();
        assert!(rx.try_recv().is_err());
        s.toggle_group_dm_member(&demo_user("13", "User 13"));
        assert_eq!(s.group_dm_selection.len(), MAX_GROUP_DM_RECIPIENTS);

        s.apply(Event::GroupDmFailed("try again".into()), &mut Tx::default());
        assert!(!s.group_dm_creating);
        s.apply(Event::RelationshipRemove("2".into()), &mut Tx::default());
        assert!(s.group_dm_selection.iter().all(|u| u.id != "2"));
    }

    #[test]
    fn live_dm_channels_are_sorted_updated_and_removed() {
        let mut s = State {
            guild: Some(DMS.into()),
            channel: Some("7".into()),
            replying: Some("15".into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::Dms(vec![
                Channel {
                    id: "7".into(),
                    kind: 1,
                    last_message_id: Some("15".into()),
                    recipients: vec![demo_user("2", "Bob")],
                    ..Default::default()
                },
                Channel {
                    id: "8".into(),
                    kind: 3,
                    last_message_id: Some("20".into()),
                    recipients: vec![demo_user("3", "Cleo"), demo_user("4", "Dan")],
                    ..Default::default()
                },
            ]),
            &mut tx,
        );
        assert_eq!(
            s.dms.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["8", "7"]
        );

        let mut direct = msg("7", "9");
        direct.id = "22".into();
        direct.guild_id = None;
        s.apply(Event::Message(direct), &mut tx);
        assert_eq!(s.dms[0].id, "7");
        assert_eq!(s.dms[0].last_message_id.as_deref(), Some("22"));

        let mut old = msg("7", "9");
        old.id = "16".into();
        old.guild_id = None;
        s.apply(Event::Message(old), &mut tx);
        assert_eq!(s.dms[0].last_message_id.as_deref(), Some("22"));

        s.apply(
            Event::DmChannelUpsert(Channel {
                id: "9".into(),
                kind: 3,
                last_message_id: Some("21".into()),
                recipients: vec![demo_user("5", "Eve"), demo_user("6", "Finn")],
                ..Default::default()
            }),
            &mut tx,
        );
        assert_eq!(s.dms[0].id, "7");
        s.apply(
            Event::DmChannelUpsert(Channel {
                id: "9".into(),
                kind: 3,
                last_message_id: Some("19".into()),
                ..Default::default()
            }),
            &mut tx,
        );
        assert_eq!(s.dms.iter().filter(|c| c.id == "9").count(), 1);
        assert_eq!(
            s.dms
                .iter()
                .find(|c| c.id == "9")
                .unwrap()
                .last_message_id
                .as_deref(),
            Some("21")
        );
        assert_eq!(
            s.dms.iter().find(|c| c.id == "9").unwrap().recipients.len(),
            2
        );

        s.apply(Event::DmChannelDelete { id: "7".into() }, &mut tx);
        assert!(!s.dms.iter().any(|c| c.id == "7"));
        assert_eq!(s.channel, None);
        assert_eq!(s.replying, None);
    }

    #[test]
    fn live_update_and_delete_change_the_list() {
        let mut s = State::default();
        let mut tx = Tx::default();
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        s.apply(
            Event::MessageUpdate {
                channel: "20".into(),
                id: "1".into(),
                content: Some("changed".into()),
                edited: Some("t".into()),
                pinned: Some(true),
                embeds: None,
                flags: None,
                attachments: None,
            },
            &mut tx,
        );
        let m = &s.messages["20"][0];
        assert_eq!(
            (m.content.as_str(), m.edited_timestamp.as_deref()),
            ("changed", Some("t"))
        );
        s.apply(
            Event::MessageDelete {
                channel: "20".into(),
                id: "1".into(),
            },
            &mut tx,
        );
        assert!(s.messages["20"].is_empty());
    }

    #[test]
    fn replying_sends_the_reference_once() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.start_reply("7", &mut tx);
        s.draft.text = "hi".into();
        s.send_draft(&mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Send { reply_to: Some(r), .. }) if r == "7"));
        s.draft.text = "again".into();
        s.send_draft(&mut tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::Send { reply_to: None, .. })
        ));
    }

    #[test]
    fn attachment_only_send_is_available_and_success_clears_files() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let file = PendingAttachment {
            id: 1,
            source: FileSource::Path("/tmp/only.png".into()),
            name: "only.png".into(),
            size: Some(4),
            content_type: "image/png".into(),
            loading: false,
            error: None,
            preview: None,
        };
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            attachments: vec![file],
            ..State::default()
        };
        let mut tx = Tx::default();
        assert!(s.can_send());
        s.send_draft(&mut tx);
        let Ok(Cmd::Send {
            content,
            nonce,
            files,
            ..
        }) = rx.try_recv()
        else {
            panic!("attachment send command")
        };
        assert!(content.is_empty() && files.len() == 1);
        assert_eq!(s.attachments.len(), 1, "files remain until success");
        s.apply(
            Event::Sent {
                nonce,
                message: msg("20", "1"),
            },
            &mut tx,
        );
        assert!(s.attachments.is_empty());
    }

    #[test]
    fn failed_upload_keeps_files_text_and_reply_for_retry() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let file = PendingAttachment {
            id: 1,
            source: FileSource::Path("/tmp/reply.png".into()),
            name: "reply.png".into(),
            size: Some(4),
            content_type: "image/png".into(),
            loading: false,
            error: None,
            preview: None,
        };
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            attachments: vec![file],
            replying: Some("7".into()),
            ..State::default()
        };
        s.draft.text = "caption".into();
        let mut tx = Tx::default();
        s.send_draft(&mut tx);
        let Ok(Cmd::Send {
            nonce,
            reply_to: Some(reply),
            ..
        }) = rx.try_recv()
        else {
            panic!("reply upload command")
        };
        assert_eq!(reply, "7");
        s.apply(
            Event::SendFailed {
                nonce,
                error: "mock rejection".into(),
            },
            &mut tx,
        );
        assert_eq!(s.draft.text, "caption");
        assert_eq!(s.replying.as_deref(), Some("7"));
        assert_eq!(s.attachments.len(), 1);
        assert!(s.can_send());
    }

    #[test]
    fn the_upload_limit_follows_the_account_and_the_boosts_of_the_server() {
        let (mut s, _rx) = rest::testing::state();
        s.channel = Some("20".into());
        s.channels.insert("100".into(), vec![Channel { id: "20".into(), ..Default::default() }]);
        let file = PendingAttachment {
            id: 1,
            source: FileSource::Path("/tmp/a.bin".into()),
            name: "a.bin".into(),
            size: Some(120 << 20),
            content_type: String::new(),
            loading: false,
            error: None,
            preview: None,
        };
        let says = |s: &State, words: &str| s.attachment_error(&file).is_some_and(|e| e.contains(words));
        assert!(says(&s, "10 MiB your account"));
        s.guild_info.entry("100".into()).or_default().premium_tier = 3;
        assert!(says(&s, "100 MiB this server"));
        s.me.as_mut().unwrap().premium_type = 2;
        assert_eq!(s.attachment_error(&file), None);
    }

    #[test]
    fn removing_a_file_clears_combined_size_error() {
        let files = (1..=4)
            .map(|id| PendingAttachment {
                id,
                source: FileSource::Path(format!("/tmp/file-{id}.bin").into()),
                name: format!("file-{id}.bin"),
                size: Some(140 * 1024 * 1024),
                content_type: "application/octet-stream".into(),
                loading: false,
                error: None,
                preview: None,
            })
            .collect();
        let mut s = State {
            channel: Some("20".into()),
            me: Some(User { premium_type: 2, ..demo_user("1", "Ann") }),
            attachments: files,
            ..State::default()
        };
        assert!(!s.can_send());
        assert!(s.attachments.iter().any(|file| {
            s.attachment_error(file)
                .is_some_and(|e| e.contains("Combined"))
        }));
        s.remove_attachment(1);
        assert!(s.can_send());
        assert_eq!(s.attachments.len(), 3);
    }

    #[test]
    fn file_selection_inspects_in_worker_and_remove_cancels_it() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.add_attachment_paths(vec!["/tmp/selected.png".into()]);
        let Ok(Cmd::InspectFiles {
            files,
            max_file_bytes,
        }) = rx.try_recv()
        else {
            panic!("file inspection command")
        };
        assert_eq!(files[0].path, PathBuf::from("/tmp/selected.png"));
        assert_eq!(max_file_bytes, 10 * 1024 * 1024);
        assert!(!s.can_send());
        let id = files[0].id;
        s.apply(
            Event::FilesInspected(vec![crate::worker::InspectedFile {
                id,
                name: "selected.png".into(),
                size: Some(8),
                content_type: "image/png".into(),
                preview: None,
                error: None,
            }]),
            &mut tx,
        );
        assert!(s.can_send());
        s.remove_attachment(id);
        assert!(s.attachments.is_empty());
        assert!(!s.can_send());
    }

    #[test]
    fn reactions_track_counts_and_mine() {
        let mut s = State {
            me: Some(demo_user("1", "Ann")),
            channel: Some("20".into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        let up = Emoji {
            id: None,
            name: Some("👍".into()),
            animated: false,
        };
        let ev = |user: &str, add: bool| Event::Reaction {
            channel: "20".into(),
            message: "1".into(),
            emoji: up.clone(),
            user: user.into(),
            add,
            burst: None,
        };
        s.apply(ev("9", true), &mut tx);
        s.apply(ev("1", true), &mut tx);
        let r = &s.messages["20"][0].reactions;
        assert_eq!((r[0].count, r[0].me), (2, true));
        s.apply(ev("1", false), &mut tx);
        assert_eq!(
            (
                s.messages["20"][0].reactions[0].count,
                s.messages["20"][0].reactions[0].me
            ),
            (1, false)
        );
        s.apply(ev("9", false), &mut tx);
        assert!(s.messages["20"][0].reactions.is_empty());
        s.apply(ev("9", false), &mut tx); // Unknown/repeated removals cannot underflow.
        assert!(s.messages["20"][0].reactions.is_empty());
    }

    #[test]
    fn picker_reacts_on_its_message_and_uses_unicode_api_key() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let first = msg("20", "9");
        let mut target = msg("20", "8");
        target.id = "2".into();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            guild: Some("100".into()),
            messages: HashMap::from([("20".into(), vec![first, target])]),
            guild_emojis: HashMap::from([(
                "100".into(),
                vec![Emoji {
                    id: Some("5".into()),
                    name: Some("wave".into()),
                    animated: false,
                }],
            )]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.toggle_emoji_picker("2", &mut tx);
        assert_eq!(
            s.emoji_picker.as_ref().and_then(|p| p.message.as_deref()),
            Some("2")
        );
        while rx.try_recv().is_ok() {}
        let wave = Emoji {
            id: Some("5".into()),
            name: Some("wave".into()),
            animated: false,
        };
        s.select_picker_emoji(&wave, &mut tx);
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::React { channel, message, emoji_key, add: true, burst: false }) if channel == "20" && message == "2" && emoji_key == "wave:5")
        );
        assert!(s.emoji_picker.is_none());

        s.toggle_emoji_picker("2", &mut tx);
        let up = Emoji {
            id: None,
            name: Some("👍".into()),
            animated: false,
        };
        s.select_picker_emoji(&up, &mut tx);
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::React { message, emoji_key, add: true, .. }) if message == "2" && emoji_key == "%F0%9F%91%8D")
        );
        s.toggle_emoji_picker("2", &mut tx);
        let escape = KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        };
        assert!(s.on_key(&escape, &mut tx));
        assert!(s.emoji_picker.is_none());
    }

    #[test]
    fn toggling_a_reaction_adds_then_removes() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            me: Some(demo_user("1", "Ann")),
            channel: Some("20".into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        let up = Emoji {
            id: None,
            name: Some("👍".into()),
            animated: false,
        };
        s.toggle_reaction("1", &up);
        assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: true, .. })));
        s.apply(
            Event::Reaction {
                channel: "20".into(),
                message: "1".into(),
                emoji: up.clone(),
                user: "1".into(),
                add: true,
                burst: None,
            },
            &mut tx,
        );
        s.toggle_reaction("1", &up);
        assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: false, burst: false, .. })));

        // A super reaction counts apart, and pressing it takes that one back.
        let ours = |add: bool, burst: Option<Vec<String>>| Event::Reaction {
            channel: "20".into(),
            message: "1".into(),
            emoji: up.clone(),
            user: "1".into(),
            add,
            burst,
        };
        s.apply(ours(false, None), &mut tx);
        s.react("1", &up, true);
        assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: true, burst: true, .. })));
        s.apply(ours(true, Some(vec!["#ff0000".into()])), &mut tx);
        let r = s.current_messages()[0].reactions[0].clone();
        assert_eq!((r.count, r.count_details.burst, r.me, r.me_burst), (1, 1, false, true));
        s.toggle_reaction("1", &up);
        assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: false, burst: true, .. })));
        s.apply(ours(false, Some(Vec::new())), &mut tx);
        assert!(s.current_messages()[0].reactions.is_empty());
    }

    #[test]
    fn typing_indicator_names_expire_and_clear_on_message() {
        let mut s = State {
            me: Some(demo_user("1", "Ann")),
            channel: Some("20".into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.now = 100.0;
        let typing = |u: &str, n: &str| Event::Typing {
            channel: "20".into(),
            user: u.into(),
            name: Some(n.into()),
        };
        s.apply(typing("1", "Ann"), &mut tx); // our own typing is ignored
        assert_eq!(s.typing_line(), "");
        s.apply(typing("9", "Bob"), &mut tx);
        assert_eq!(s.typing_line(), "Bob is typing…");
        s.apply(typing("8", "Cleo"), &mut tx);
        assert_eq!(s.typing_line(), "Bob and Cleo are typing…");
        s.apply(typing("7", "Dee"), &mut tx);
        assert_eq!(s.typing_line(), "Several people are typing…");
        // Bob posts: his indicator goes away.
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        assert_eq!(s.typing_line(), "Cleo and Dee are typing…");
        s.tick(120.0, &mut tx);
        assert_eq!(s.typing_line(), "");
    }

    #[test]
    fn our_typing_is_announced_at_most_every_eight_seconds() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.draft.text = "h".into();
        s.tick(10.0, &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Typing { .. })));
        s.draft.text = "he".into();
        s.tick(12.0, &mut tx);
        assert!(rx.try_recv().is_err());

        s.draft.text = "hel".into();
        s.tick(19.0, &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Typing { .. })));
    }

    #[test]
    fn delete_needs_a_second_click() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            channel: Some("20".into()),
            ..State::default()
        };
        s.delete_message("5");
        assert!(rx.try_recv().is_err());
        s.delete_message("5");
        assert!(matches!(rx.try_recv(), Ok(Cmd::DeleteMessage { id, .. }) if id == "5"));
    }

    #[test]
    fn unread_tracks_other_channels_but_not_open_or_own_messages() {
        let mut s = State {
            screen: Screen::Main,
            me: Some(demo_user("1", "Ann")),
            channel: Some("20".into()),
            ..State::default()
        };
        s.mark_unread(&msg("20", "9"));
        s.mark_unread(&msg("22", "1"));
        assert!(s.unread.is_empty());
        s.mark_unread(&msg("22", "9"));
        assert!(s.unread.contains("22"));
    }

    #[test]
    fn incoming_messages_mark_unread_and_prioritize_mentions_and_dms_once() {
        let mut s = State {
            screen: Screen::Main,
            me: Some(demo_user("1", "Ann")),
            channel: Some("20".into()),
            dms: vec![Channel {
                id: "7".into(),
                kind: 1,
                recipients: vec![demo_user("9", "Bob")],
                ..Default::default()
            }],
            notification_mode: NotificationMode::Priority,
            now: 10.0,
            ..State::default()
        };
        let mut tx = Tx::default();

        let mut ordinary = msg("22", "9");
        ordinary.id = "2".into();
        ordinary.guild_id = Some("100".into());
        s.apply(Event::Message(ordinary), &mut tx);
        assert!(s.unread.contains("22"));
        assert!(!s.mention_unread.contains("22"));
        assert!(
            s.notification.is_none(),
            "priority mode filters ordinary guild messages"
        );

        let mut mention = msg("22", "9");
        mention.id = "3".into();
        mention.guild_id = Some("100".into());
        mention.content = "Ann, can you take a look?".into();
        mention.mentions = vec![demo_user("1", "Ann")];
        s.apply(Event::Message(mention.clone()), &mut tx);
        assert!(s.mention_unread.contains("22"));
        let first_alert = s.notification.clone().expect("mention alert");
        assert!(first_alert.is_mention && !first_alert.is_dm);
        assert_eq!(first_alert.author, "X");
        assert_eq!(first_alert.expires_at, 15.0);

        mention.content = "replayed with changed payload".into();
        s.apply(Event::Message(mention), &mut tx);
        assert_eq!(
            s.messages["22"].len(),
            2,
            "the replayed id is not inserted twice"
        );
        assert_eq!(
            s.notification,
            Some(first_alert),
            "the replay does not make a second alert"
        );

        s.history_loaded.insert("22".into());
        s.open_channel("22", &mut tx);
        assert!(
            s.unread.contains("22") && s.mention_unread.contains("22"),
            "opening waits for read acknowledgement"
        );
        assert!(s.notification.is_none());
        s.apply(
            Event::Acked {
                channel: "22".into(),
                message: "3".into(),
            },
            &mut tx,
        );
        assert!(!s.unread.contains("22") && !s.mention_unread.contains("22"));

        let mut dm = msg("7", "9");
        dm.id = "4".into();
        dm.guild_id = None;
        s.apply(Event::Message(dm), &mut tx);
        assert!(s.unread.contains("7"));
        let dm_alert = s.notification.as_ref().expect("priority DM alert");
        assert!(dm_alert.is_dm && !dm_alert.is_mention);
    }

    #[test]
    fn open_and_own_messages_do_not_alert_and_notification_expires() {
        let mut s = State {
            screen: Screen::Main,
            me: Some(demo_user("1", "Ann")),
            channel: Some("20".into()),
            now: 20.0,
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        s.apply(Event::Message(msg("22", "1")), &mut tx);
        assert!(s.unread.is_empty());
        assert!(s.notification.is_none());

        let mut other = msg("22", "9");
        other.id = "2".into();
        s.apply(Event::Message(other), &mut tx);
        assert!(s.notification.is_some());
        s.tick(24.9, &mut tx);
        assert!(s.notification.is_some());
        assert!(s.tick(25.0, &mut tx));
        assert!(s.notification.is_none());
    }

    #[test]
    fn notification_activation_opens_the_target_channel() {
        let mut s = State {
            screen: Screen::Settings,
            guilds: vec![Guild {
                id: "100".into(),
                name: "Rune Club".into(),
                icon: None,
            }],
            channels: HashMap::from([(
                "100".into(),
                vec![Channel {
                    id: "22".into(),
                    kind: 0,
                    name: Some("random".into()),
                    ..Default::default()
                }],
            )]),
            dms: vec![Channel {
                id: "7".into(),
                kind: 1,
                recipients: vec![demo_user("9", "Bob")],
                ..Default::default()
            }],
            unread: HashSet::from(["22".into()]),
            mention_unread: HashSet::from(["22".into()]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_notification("22", Some("100"), &mut tx);
        assert_eq!(s.screen, Screen::Main);
        assert_eq!(s.guild.as_deref(), Some("100"));
        assert_eq!(s.channel.as_deref(), Some("22"));
        assert!(
            s.unread.contains("22") && s.mention_unread.contains("22"),
            "read state waits for history and ack"
        );

        s.open_notification("7", None, &mut tx);
        assert_eq!(s.guild.as_deref(), Some(DMS));
        assert_eq!(s.channel.as_deref(), Some("7"));
    }

    #[test]
    fn ready_seeds_unread_from_latest_ids_and_mentions() {
        let channel = |id: &str, latest: &str| Channel {
            id: id.into(),
            kind: 0,
            name: Some(id.into()),
            last_message_id: Some(latest.into()),
            ..Default::default()
        };
        let dm = Channel {
            id: "7".into(),
            kind: 1,
            last_message_id: Some("205".into()),
            ..Default::default()
        };
        let mut s = State {
            channel: Some("20".into()),
            dms: vec![dm.clone()],
            channels: HashMap::from([(
                "100".into(),
                vec![
                    channel("20", "15"),
                    channel("22", "25"),
                    channel("23", "27"),
                ],
            )]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::Ready {
                private_channels: vec![dm],
                guild_channels: vec![],
                read_states: vec![
                    ReadState {
                        channel_id: "20".into(),
                        last_message_id: Some("15".into()),
                        mention_count: Some(0),
                        ..Default::default()
                    },
                    ReadState {
                        channel_id: "22".into(),
                        last_message_id: Some("24".into()),
                        mention_count: Some(0),
                        ..Default::default()
                    },
                    ReadState {
                        channel_id: "23".into(),
                        last_message_id: Some("27".into()),
                        mention_count: Some(0),
                        ..Default::default()
                    },
                    ReadState {
                        channel_id: "7".into(),
                        last_message_id: Some("200".into()),
                        mention_count: Some(0),
                        ..Default::default()
                    },
                    ReadState {
                        channel_id: "24".into(),
                        mention_count: Some(2),
                        ..Default::default()
                    },
                ],
            },
            &mut tx,
        );
        assert!(!s.channel_unread("20"));
        assert!(s.channel_unread("22"));
        assert!(!s.channel_unread("23"));
        assert!(s.dms_unread());
        assert!(s.channel_unread("24"));
        assert_eq!(s.read_markers.get("22").map(String::as_str), Some("24"));
    }

    #[test]
    fn opened_channel_waits_for_history_then_acks_only_that_channel() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            guild: Some(DMS.into()),
            read_markers: HashMap::from([("20".into(), "1".into())]),
            mention_counts: HashMap::from([("20".into(), 1)]),
            unread: HashSet::from(["20".into(), "22".into()]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_channel("20", &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "20"));
        assert!(
            rx.try_recv().is_err(),
            "channel selection alone must not ack"
        );
        assert!(s.unread.contains("20"), "unread remains until ack succeeds");
        s.apply(
            Event::History {
                channel: "20".into(),
                messages: vec![msg("20", "9")],
            },
            &mut tx,
        );
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::Ack { channel, message }) if channel == "20" && message == "1")
        );
        s.apply(
            Event::Acked {
                channel: "20".into(),
                message: "1".into(),
            },
            &mut tx,
        );
        assert!(!s.unread.contains("20"));
        assert!(
            s.unread.contains("22"),
            "ack must not clear another channel"
        );
        assert_eq!(s.read_markers.get("20").map(String::as_str), Some("1"));
        assert_eq!(s.mention_counts.get("20"), Some(&0));
    }

    #[test]
    fn live_message_newer_than_marker_marks_unread_and_failed_ack_keeps_it() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            me: Some(demo_user("1", "Ann")),
            channel: Some("20".into()),
            read_markers: HashMap::from([("22".into(), "10".into())]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::Message(Message {
                id: "9".into(),
                channel_id: "22".into(),
                author: demo_user("9", "Bob"),
                ..Default::default()
            }),
            &mut tx,
        );
        assert!(!s.unread.contains("22"));
        s.apply(
            Event::Message(Message {
                id: "11".into(),
                channel_id: "22".into(),
                author: demo_user("9", "Bob"),
                ..Default::default()
            }),
            &mut tx,
        );
        assert!(s.unread.contains("22"));
        s.open_channel("22", &mut tx);
        let _ = rx.try_recv();
        s.apply(
            Event::History {
                channel: "22".into(),
                messages: vec![Message {
                    id: "11".into(),
                    channel_id: "22".into(),
                    author: demo_user("9", "Bob"),
                    ..Default::default()
                }],
            },
            &mut tx,
        );
        let Ok(Cmd::Ack { message, .. }) = rx.try_recv() else {
            panic!("expected ack")
        };
        s.apply(
            Event::AckFailed {
                channel: "22".into(),
                message,
                error: "mock failure".into(),
            },
            &mut tx,
        );
        assert!(s.unread.contains("22"));
    }

    /// #general open with messages "100" to "139" loaded, as after its history arrived.
    fn reading() -> (State, tokio::sync::mpsc::UnboundedReceiver<Cmd>) {
        let (mut s, mut rx) = rest::testing::state();
        s.replying = None;
        s.messages.clear();
        s.channel = None;
        s.guild = Some("100".into());
        let mut tx = Tx::default();
        s.open_channel("20", &mut tx);
        s.apply(Event::Ready { private_channels: vec![], read_states: vec![], guild_channels: vec![] }, &mut tx);
        s.apply(Event::Members { guild: "100".into(), items: vec![] }, &mut tx);
        s.apply(Event::History { channel: "20".into(), messages: (100..140).map(numbered).collect() }, &mut tx);
        s.apply(Event::Acked { channel: "20".into(), message: "139".into() }, &mut tx);
        while rx.try_recv().is_ok() {}
        (s, rx)
    }

    #[test]
    fn a_server_never_visited_opens_its_first_channel_and_asks_for_members() {
        let (mut s, mut rx) = rest::testing::state();
        let mut tx = Tx::default();
        s.recents.clear();
        s.members.clear();
        s.channels.remove("100");
        s.open_guild(DMS);
        s.visit_guild("100", &mut tx);
        assert_eq!(s.channel, None, "its channels haven't arrived");
        while rx.try_recv().is_ok() {}
        let channel = |id: &str, kind, position| Channel { id: id.into(), kind, position, ..Default::default() };
        let channels = vec![channel("41", 2, 0), channel("42", 0, 3), channel("43", 15, 1), channel("44", 0, 2)];
        s.apply(Event::GuildChannels { guild: "100".into(), channels }, &mut tx);
        assert_eq!(s.channel.as_deref(), Some("44"), "the first text channel, not voice or a forum");
        let asked = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>| {
            std::iter::from_fn(|| rx.try_recv().ok()).any(|c| matches!(c, Cmd::Members { channel, .. } if channel == "44"))
        };
        assert!(asked(&mut rx));
        s.open_guild(DMS);
        s.visit_guild("100", &mut tx);
        assert_eq!(s.channel.as_deref(), Some("44"));
        assert!(asked(&mut rx), "members never came, so they are asked for again");
    }

    #[test]
    fn history_cache_protects_open_and_recent_channels_and_reloads_evicted_ones() {
        let (mut s, mut rx) = reading();
        let mut tx = Tx::default();
        s.open_channel("empty", &mut tx);
        s.apply(Event::History { channel: "empty".into(), messages: vec![] }, &mut tx);
        s.open_channel("20", &mut tx);
        for i in 0..HISTORY_CHANNELS * 2 {
            let channel = format!("other-{i}");
            s.apply(Event::History { channel, messages: vec![] }, &mut tx);
        }
        assert_eq!(s.messages.len(), HISTORY_CHANNELS);
        assert_eq!(s.messages["20"].len(), 40);
        let evicted = (0..HISTORY_CHANNELS * 2).map(|i| format!("other-{i}"))
            .find(|id| !s.messages.contains_key(id)).unwrap();
        while rx.try_recv().is_ok() {}
        s.open_channel("empty", &mut tx);
        s.open_channel(&evicted, &mut tx);
        let requests: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|cmd| {
            if let Cmd::OpenChannel(id) = cmd { Some(id) } else { None }
        }).collect();
        assert_eq!(requests, [evicted]);
    }

    #[test]
    fn leaving_long_history_keeps_the_tail_and_allows_paging_again() {
        let (mut s, mut rx) = reading();
        let mut tx = Tx::default();
        for i in 140..301 { s.insert_message(numbered(i)); }
        s.exhausted.insert("20".into());
        s.open_channel("22", &mut tx);
        assert_eq!(s.messages["20"].len(), BACKGROUND_KEEP);
        s.insert_message(numbered(301));
        assert_eq!(s.messages["20"].last().unwrap().id, "301");
        while rx.try_recv().is_ok() {}
        s.open_channel("20", &mut tx);
        assert_eq!(fetches(&mut rx).0, 0);
        s.load_older();
        assert!(matches!(rx.try_recv(), Ok(Cmd::LoadOlder { before, .. }) if before == "202"));
    }

    #[test]
    fn eviction_keeps_visible_images_and_allows_gifs_to_reload() {
        let (mut s, mut rx) = reading();
        s.cache = Some(ImageCache::new(Arc::new(|| {})));
        let gif = "https://media.discordapp.net/attachments/1/2/loop.gif";
        let mut tx = Tx::default();
        s.requested.insert(gif.into());
        s.apply(Event::Image { url: gif.into(), bytes: Some(demo_gif(2).into()) }, &mut tx);
        let pixels: Arc<[u8]> = demo_png(1, 1, [0, 0, 0]).into();
        for i in 0..IMAGE_HIGH_WATER {
            s.apply(Event::Image { url: format!("preview-{i}"), bytes: Some(pixels.clone()) }, &mut tx);
        }
        s.trim_images(&["preview-0".into()]);
        assert_eq!(s.image_seen.len(), IMAGE_TARGET);
        assert!(s.images.contains_key("preview-0"));
        assert!(!s.images.contains_key(gif));
        assert!(!s.image_fallbacks.contains_key(gif));
        assert!(!s.animation_controls.contains_key(gif));
        s.want_image(gif.into());
        assert!(matches!(rx.try_recv(), Ok(Cmd::FetchImage { url }) if url == gif));
    }

    #[test]
    fn eviction_spares_the_channel_just_left_and_small_art() {
        let (mut s, _rx) = reading();
        s.cache = Some(ImageCache::new(Arc::new(|| {})));
        let mut tx = Tx::default();
        let pixels: Arc<[u8]> = demo_png(1, 1, [0, 0, 0]).into();
        let avatar = "https://cdn.discordapp.com/avatars/1/a.png";
        let left = "https://media.discordapp.net/attachments/1/2/left.png";
        for url in [avatar, left] {
            s.apply(Event::Image { url: url.into(), bytes: Some(pixels.clone()) }, &mut tx);
        }
        // Downloaded first, but shown last before switching away.
        for i in 0..IMAGE_TARGET + 16 {
            s.apply(Event::Image { url: format!("old-{i}"), bytes: Some(pixels.clone()) }, &mut tx);
        }
        s.trim_images(&[left.into()]);
        for i in 0..IMAGE_HIGH_WATER - IMAGE_TARGET - 16 {
            s.apply(Event::Image { url: format!("new-{i}"), bytes: Some(pixels.clone()) }, &mut tx);
        }
        s.trim_images(&["new-0".into()]);
        assert_eq!(s.image_seen.len(), IMAGE_TARGET);
        assert!(s.images.contains_key(left));
        assert!(s.images.contains_key(avatar));
        assert!(!s.images.contains_key("old-0"));
    }

    #[test]
    fn windows_do_not_stay_on_the_software_renderer() {
        assert_ne!(RENDERER, rune::CpuFirst::Only, "every frame would be painted on the CPU");
    }

    #[test]
    fn revisiting_a_recent_channel_fetches_neither_history_nor_images() {
        let (mut s, mut rx) = reading();
        s.cache = Some(ImageCache::new(Arc::new(|| {})));
        let mut tx = Tx::default();
        let pixels: Arc<[u8]> = demo_png(1, 1, [0, 0, 0]).into();
        let pictured = |channel: &str, id: u32| Message {
            id: id.to_string(),
            attachments: vec![crate::model::Attachment {
                id: id.to_string(),
                filename: "shot.png".into(),
                url: format!("https://cdn.discordapp.com/attachments/{channel}/{id}/shot.png"),
                content_type: Some("image/png".into()),
                width: Some(400),
                height: Some(300),
                ..Default::default()
            }],
            ..msg(channel, "9")
        };
        // Opens a channel, shows all of it and answers every download.
        let mut show = |s: &mut State, channel: &str, page: Option<Vec<Message>>| {
            s.open_channel(channel, &mut tx);
            if let Some(messages) = page {
                s.apply(Event::History { channel: channel.into(), messages }, &mut tx);
            }
            let ids = s.current_messages().iter().map(|m| m.id.clone()).collect();
            s.note_visible(ids, false);
            let cmds: Vec<Cmd> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
            for cmd in &cmds {
                if let Cmd::FetchImage { url } = cmd {
                    s.apply(Event::Image { url: url.clone(), bytes: Some(pixels.clone()) }, &mut tx);
                }
            }
            cmds
        };
        show(&mut s, "20", Some((100..140).map(|i| pictured("20", i)).collect()));
        // Enough other channels' pictures to pass the in-memory image limit.
        for c in 0..12u32 {
            let channel = format!("other-{c}");
            let page = (0..40).map(|i| pictured(&channel, 1000 + c * 100 + i)).collect();
            show(&mut s, &channel, Some(page));
        }
        assert!(s.image_seen.len() > IMAGE_TARGET, "the image limit was never reached");
        let cmds = show(&mut s, "20", None);
        let history = cmds.iter().filter(|c| matches!(c, Cmd::OpenChannel(_))).count();
        let images = cmds.iter().filter(|c| matches!(c, Cmd::FetchImage { .. })).count();
        assert_eq!((history, images), (0, 0), "switching back fetched history or images again");
    }

    fn numbered(id: u32) -> Message {
        Message { id: id.to_string(), ..msg("20", "9") }
    }

    fn acks(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<String> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|c| match c {
                Cmd::Ack { message, .. } => Some(message),
                _ => None,
            })
            .collect()
    }

    fn fetches(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> (usize, usize) {
        let cmds: Vec<Cmd> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        (
            cmds.iter().filter(|c| matches!(c, Cmd::OpenChannel(id) if id == "20")).count(),
            cmds.iter().filter(|c| matches!(c, Cmd::Members { .. })).count(),
        )
    }

    #[test]
    fn a_channel_is_fetched_again_only_when_messages_may_be_missing() {
        let (mut s, mut rx) = reading();
        let mut tx = Tx::default();
        s.open_channel("20", &mut tx);
        assert_eq!(fetches(&mut rx), (0, 0), "the open channel again");
        s.open_channel("22", &mut tx);
        while rx.try_recv().is_ok() {}
        s.apply(Event::Message(numbered(140)), &mut tx);
        s.open_channel("20", &mut tx);
        assert_eq!(fetches(&mut rx), (0, 1), "live messages kept it current");

        s.open_channel("22", &mut tx);
        s.observe_latest("20", "150");
        while rx.try_recv().is_ok() {}
        s.open_channel("20", &mut tx);
        assert_eq!(fetches(&mut rx).0, 1, "a newer message is known only by its id");

        let (mut s, mut rx) = reading();
        s.jump_to_message("20", "50", Some("100"));
        let request = s.jump_request;
        s.apply(Event::Around { channel: "20".into(), message: "50".into(), request, messages: vec![numbered(50)] }, &mut tx);
        s.open_channel("22", &mut tx);
        s.apply(Event::Message(numbered(141)), &mut tx);
        while rx.try_recv().is_ok() {}
        s.open_channel("20", &mut tx);
        assert_eq!(fetches(&mut rx).0, 1, "a page around an old message is not the history");
        assert!(s.messages["20"].iter().all(|m| m.id != "50"));
    }

    #[test]
    fn a_new_gateway_session_refetches_the_open_channel_without_hiding_a_gap() {
        let ready = || Event::Ready { private_channels: vec![], read_states: vec![], guild_channels: vec![] };
        let ids = |s: &State| (s.messages["20"][0].id.clone(), s.messages["20"].len());
        let mut tx = Tx::default();

        let (mut s, mut rx) = reading();
        // A resumed session replays what was missed.
        s.apply(Event::Online(false), &mut tx);
        s.apply(Event::Online(true), &mut tx);
        assert_eq!(fetches(&mut rx).0, 0);
        s.messages.insert("22".into(), vec![msg("22", "9")]);
        s.history_loaded.insert("22".into());
        s.apply(ready(), &mut tx);
        assert_eq!(fetches(&mut rx).0, 1);
        assert!(!s.history_loaded.contains("22") && !s.messages.contains_key("22"));
        s.apply(Event::History { channel: "20".into(), messages: (130..180).map(numbered).collect() }, &mut tx);
        assert_eq!(ids(&s), ("100".into(), 80), "the page reaches the loaded messages");

        s.apply(ready(), &mut tx);
        s.apply(Event::Message(numbered(260)), &mut tx);
        s.apply(Event::History { channel: "20".into(), messages: (200..250).map(numbered).collect() }, &mut tx);
        assert_eq!(ids(&s), ("200".into(), 51), "messages before a gap are dropped, live ones kept");
    }

    #[test]
    fn a_burst_of_messages_is_acknowledged_once_and_again_after_the_answer() {
        let (mut s, mut rx) = reading();
        let mut tx = Tx::default();
        for id in 140..150 {
            s.apply(Event::Message(numbered(id)), &mut tx);
        }
        s.now += 0.5;
        s.ack_tick(&mut tx);
        assert!(acks(&mut rx).is_empty(), "still collecting");
        s.now += 1.0;
        s.ack_tick(&mut tx);
        assert_eq!(acks(&mut rx), ["149"]);
        for id in 150..160 {
            s.apply(Event::Message(numbered(id)), &mut tx);
            s.now += 2.0;
            s.ack_tick(&mut tx);
        }
        assert!(acks(&mut rx).is_empty(), "one at a time");
        s.apply(Event::Acked { channel: "20".into(), message: "149".into() }, &mut tx);
        assert_eq!(acks(&mut rx), ["159"]);

        s.apply(Event::AckFailed { channel: "20".into(), message: "159".into(), error: "no".into() }, &mut tx);
        s.now += 5.0;
        s.ack_tick(&mut tx);
        assert!(acks(&mut rx).is_empty(), "a failure isn't repeated by itself");
        s.apply(Event::Message(numbered(160)), &mut tx);
        s.open_channel("22", &mut tx);
        assert_eq!(acks(&mut rx), ["160"], "leaving reports what was seen");
    }

    #[test]
    fn messages_stay_unread_while_the_window_is_in_the_background() {
        let (mut s, mut rx) = reading();
        let mut tx = Tx::default();
        s.window_focus(false);
        s.apply(Event::Message(numbered(140)), &mut tx);
        s.apply(Event::Message(numbered(141)), &mut tx);
        s.now += 5.0;
        s.ack_tick(&mut tx);
        assert!(acks(&mut rx).is_empty());
        s.window_focus(true);
        s.window_focus(true);
        assert_eq!(acks(&mut rx), ["141"]);
        s.apply(Event::Acked { channel: "20".into(), message: "141".into() }, &mut tx);

        // Marked unread by hand, with a receipt still waiting: neither may read it again.
        s.apply(Event::Message(numbered(142)), &mut tx);
        s.manual_unread = Some("20".into());
        s.window_focus(false);
        s.window_focus(true);
        s.open_channel("22", &mut tx);
        assert!(acks(&mut rx).is_empty());
    }

    #[test]
    fn a_forum_opened_again_soon_keeps_its_posts() {
        let (mut s, mut rx) = rest::testing::state();
        scene_forum(&mut s);
        s.set_channel(Some("20".into()));
        s.forum_loaded.clear();
        let mut tx = Tx::default();
        let mut open = |s: &mut State| {
            s.open_channel("30", &mut tx);
            std::iter::from_fn(|| rx.try_recv().ok()).filter(|c| matches!(c, Cmd::OpenForum(_))).count()
        };
        assert_eq!(open(&mut s), 1);
        assert_eq!(open(&mut s), 0, "still on its way");
        s.apply(Event::ForumThreads { forum: "30".into(), threads: vec![] }, &mut Tx::default());
        assert_eq!(open(&mut s), 0);
        s.now += FORUM_KEEP;
        assert_eq!(open(&mut s), 1);
    }

    #[test]
    fn only_pictures_on_screen_are_fetched() {
        let (mut s, mut rx) = reading();
        let picture = |id: &str| {
            serde_json::from_value::<crate::model::Attachment>(serde_json::json!({
                "id": id, "filename": "a.png", "content_type": "image/png", "width": 300, "height": 300,
                "url": format!("https://cdn.discordapp.com/attachments/{id}/a.png"),
                "proxy_url": format!("https://media.discordapp.net/attachments/{id}/a.png"),
            }))
            .unwrap()
        };
        for m in s.messages.get_mut("20").unwrap() {
            m.attachments = vec![picture(&m.id)];
        }
        let asked = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>, part: &str| {
            std::iter::from_fn(|| rx.try_recv().ok())
                .filter(|c| matches!(c, Cmd::FetchImage { url } if url.contains(part)))
                .count()
        };
        s.request_images();
        assert_eq!(asked(&mut rx, "/attachments/"), 0);
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        let shown = asked(&mut rx, "/attachments/");
        assert!((1..10).contains(&shown), "{shown} of 40");
        assert!(rt.state.visible_messages.contains("139") && !rt.state.visible_messages.contains("100"));

        // A visible message gaining a picture doesn't come into view again.
        let list = rt.state.messages.get_mut("20").unwrap();
        list.last_mut().unwrap().attachments.push(picture("new"));
        rt.state.request_images();
        rt.state.request_images();
        assert_eq!(asked(&mut rx, "/attachments/new/"), 1);
    }

    #[test]
    fn a_changed_avatar_on_screen_is_fetched() {
        let (mut s, mut rx) = reading();
        s.me.as_mut().unwrap().avatar = Some("one".into());
        let mut asked = |part: &str| {
            std::iter::from_fn(|| rx.try_recv().ok())
                .filter(|c| matches!(c, Cmd::FetchImage { url } if url.contains(part)))
                .count()
        };
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        assert_eq!(asked("/one.png"), 1);
        rt.update(|s, _| s.me.as_mut().unwrap().avatar = Some("two".into()));
        settle(&mut rt);
        assert_eq!(asked("/two.png"), 1);
    }

    #[test]
    fn the_window_reports_its_focus() {
        let (s, _rx) = reading();
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt.window_focus(false);
        settle(&mut rt);
        assert!(rt.state.window_unfocused);
        rt.window_focus(true);
        settle(&mut rt);
        assert!(!rt.state.window_unfocused);
    }

    #[test]
    fn unread_headless_scene_is_ready_seeded() {
        let mut s = State::default();
        scene_unread(&mut s);
        assert!(s.channel_unread("22") && s.channel_unread("7"));
        assert!(!s.channel_unread("23"));
        assert!(s.dms_unread());
    }

    #[test]
    fn search_state_ignores_stale_and_out_of_scope_results() {
        let mut s = State {
            guild: Some("100".into()),
            panel: Some(ChannelPanel::Search),
            search_request: 2,
            search_loading: true,
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::SearchResults {
                target: worker::SearchTarget::Guild("100".into()),
                request: 1,
                messages: vec![msg("22", "9")],
                total: 1,
            },
            &mut tx,
        );
        assert!(s.search_results.is_none() && s.search_loading);
        s.apply(
            Event::SearchResults {
                target: worker::SearchTarget::Guild("101".into()),
                request: 2,
                messages: vec![msg("22", "9")],
                total: 1,
            },
            &mut tx,
        );
        assert!(s.search_results.is_none() && s.search_loading);
        s.apply(
            Event::SearchResults {
                target: worker::SearchTarget::Guild("100".into()),
                request: 2,
                messages: Vec::new(),
                total: 1,
            },
            &mut tx,
        );
        assert_eq!(s.search_results, Some(Vec::new()));
        assert!(!s.search_loading);
        s.panel = None;
        s.search_request = 3;
        s.apply(
            Event::SearchFailed {
                target: worker::SearchTarget::Guild("100".into()),
                request: 2,
                error: "old failure".into(),
            },
            &mut tx,
        );
        assert!(s.search_error.is_none());
    }

    #[test]
    fn dm_search_is_scoped_to_current_conversation_and_ignores_stale_results() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            guild: Some(DMS.into()),
            channel: Some("7".into()),
            dms: vec![
                Channel {
                    id: "7".into(),
                    kind: 1,
                    recipients: vec![demo_user("2", "Bob")],
                    ..Default::default()
                },
                Channel {
                    id: "8".into(),
                    kind: 3,
                    recipients: vec![demo_user("2", "Bob"), demo_user("3", "Cleo")],
                    ..Default::default()
                },
            ],
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_search(&mut tx);
        assert_eq!(s.panel, Some(ChannelPanel::Search));
        assert_eq!(channel_label(&s, "7"), "@Bob");
        s.search_query.text = "release notes".into();
        s.search();
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::Search {
                target: worker::SearchTarget::Channel(channel),
                params,
                request: 2,
            }) if channel == "7" && params == "content=release%20notes"
        ));

        s.apply(
            Event::SearchResults {
                target: worker::SearchTarget::Channel("8".into()),
                request: 2,
                messages: vec![msg("8", "3")],
                total: 1,
            },
            &mut tx,
        );
        assert!(s.search_results.is_none() && s.search_loading);
        s.apply(
            Event::SearchResults {
                target: worker::SearchTarget::Channel("7".into()),
                request: 1,
                messages: vec![msg("7", "2")],
                total: 1,
            },
            &mut tx,
        );
        assert!(s.search_results.is_none() && s.search_loading);
        let hit = Message {
            id: "71".into(),
            channel_id: "7".into(),
            author: demo_user("2", "Bob"),
            content: "DM result".into(),
            ..Default::default()
        };
        s.apply(
            Event::SearchResults {
                target: worker::SearchTarget::Channel("7".into()),
                request: 2,
                messages: vec![hit],
                total: 1,
            },
            &mut tx,
        );
        assert_eq!(s.search_results.as_ref().unwrap()[0].channel_id, "7");
        assert!(!s.search_loading);

        s.channel = Some("8".into());
        s.search_loading = true;
        s.search_results = None;
        s.apply(
            Event::SearchFailed {
                target: worker::SearchTarget::Channel("7".into()),
                request: 2,
                error: "stale DM error".into(),
            },
            &mut tx,
        );
        assert!(s.search_loading && s.search_error.is_none());

        s.channel = Some("7".into());
        s.apply(
            Event::SearchFailed {
                target: worker::SearchTarget::Channel("7".into()),
                request: 2,
                error: "mock denied".into(),
            },
            &mut tx,
        );
        assert!(!s.search_loading && s.search_error.as_deref() == Some("mock denied"));
        s.jump_to_message("7", "71", Some(DMS));
        assert_eq!(s.guild.as_deref(), Some(DMS));
        assert_eq!(s.channel.as_deref(), Some("7"));
        assert_eq!(s.panel, None);
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::OpenAround { channel, message, .. }) if channel == "7" && message == "71"
        ));

        s.channel = Some("8".into());
        s.open_search(&mut tx);
        s.search_query.text = "group context".into();
        s.search();
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::Search {
                target: worker::SearchTarget::Channel(channel),
                params,
                ..
            }) if channel == "8" && params == "content=group%20context"
        ));
    }

    #[test]
    fn dm_search_is_unavailable_without_an_open_dm_channel() {
        let mut s = State {
            guild: Some(DMS.into()),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_search(&mut tx);
        assert_eq!(s.panel, None);
        s.search_query.text = "query".into();
        s.search();
        assert!(s.search_results.is_none() && s.search_error.is_none());
    }

    #[test]
    fn pins_state_is_channel_scoped_and_empty_is_distinct_from_loading() {
        let mut s = State {
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            pins_request: 4,
            pins_loading: true,
            ..State::default()
        };
        let mut tx = Tx::default();
        s.apply(
            Event::Pins {
                channel: "21".into(),
                request: 4,
                messages: Vec::new(),
            },
            &mut tx,
        );
        assert!(s.pins_loading && !s.pins_loaded);
        s.apply(
            Event::Pins {
                channel: "20".into(),
                request: 3,
                messages: Vec::new(),
            },
            &mut tx,
        );
        assert!(s.pins_loading && !s.pins_loaded);
        s.apply(
            Event::Pins {
                channel: "20".into(),
                request: 4,
                messages: Vec::new(),
            },
            &mut tx,
        );
        assert!(!s.pins_loading && s.pins_loaded && s.pins.is_empty());
    }

    #[test]
    fn jumping_to_a_result_loads_around_the_target_and_rejects_stale_pages() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            guild: Some("100".into()),
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Search),
            channels: HashMap::from([(
                "100".into(),
                vec![Channel {
                    id: "22".into(),
                    kind: 0,
                    ..Default::default()
                }],
            )]),
            ..State::default()
        };
        s.jump_to_message("22", "13", Some("100"));
        assert_eq!(s.panel, None);
        assert_eq!(s.channel.as_deref(), Some("22"));
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::Members { guild, channel }) if guild == "100" && channel == "22")
        );
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::OpenAround { channel, message, .. }) if channel == "22" && message == "13")
        );
        let page = vec![
            Message {
                id: "12".into(),
                channel_id: "22".into(),
                ..msg("22", "9")
            },
            Message {
                id: "13".into(),
                channel_id: "22".into(),
                ..msg("22", "9")
            },
            Message {
                id: "14".into(),
                channel_id: "22".into(),
                ..msg("22", "9")
            },
        ];
        let current = s.jump_request;
        let mut tx = Tx::default();
        s.open_channel("22", &mut tx); // switching away invalidates even a same-channel late response
        s.apply(
            Event::Around {
                channel: "22".into(),
                message: "13".into(),
                request: current - 1,
                messages: page.clone(),
            },
            &mut tx,
        );
        s.apply(
            Event::Around {
                channel: "22".into(),
                message: "13".into(),
                request: current,
                messages: page.clone(),
            },
            &mut tx,
        );
        assert!(!s.messages.contains_key("22"));
        s.jump_to_message("22", "13", Some("100"));
        let current = s.jump_request;
        s.apply(
            Event::Around {
                channel: "22".into(),
                message: "13".into(),
                request: current,
                messages: page,
            },
            &mut tx,
        );
        assert_eq!(
            s.messages["22"]
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["12", "13", "14"]
        );
    }

    #[test]
    fn forum_navigation_loads_threads_and_opens_read_only_history() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let forum = Channel {
            id: "30".into(),
            kind: 15,
            name: Some("help".into()),
            ..Default::default()
        };
        let thread = Channel {
            id: "31".into(),
            kind: 11,
            name: Some("Shader question".into()),
            parent_id: Some("30".into()),
            owner_id: Some("9".into()),
            message_count: Some(2),
            last_message_id: Some("32".into()),
            thread_metadata: Some(ThreadMetadata {
                locked: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            guild: Some("100".into()),
            channels: HashMap::from([("100".into(), vec![forum])]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_channel("30", &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenForum(id)) if id == "30"));
        s.draft.text = "not sent".into();
        s.send_draft(&mut tx);
        assert!(rx.try_recv().is_err(), "forum channels are read-only");
        assert!(s.forum_loading.contains("30"));
        s.apply(
            Event::ForumThreads {
                forum: "30".into(),
                threads: vec![thread.clone()],
            },
            &mut tx,
        );
        assert!(s.forum_loaded.contains("30") && !s.forum_loading.contains("30"));
        assert_eq!(s.threads["30"][0].id, "31");

        s.apply(Event::Message(msg("31", "9")), &mut tx);
        assert!(s.unread.contains("31") && s.forum_has_unread("30"));
        s.open_channel("31", &mut tx);
        assert!(
            s.unread.contains("31"),
            "opening alone must not clear pending unread state"
        );
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::Members { guild, channel }) if guild == "100" && channel == "30")
        );
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "31"));
        let starter = Message {
            id: "31".into(),
            channel_id: "31".into(),
            author: demo_user("8", "Cleo"),
            ..Default::default()
        };
        s.apply(
            Event::History {
                channel: "31".into(),
                messages: vec![starter],
            },
            &mut tx,
        );
        assert!(
            s.unread.contains("31"),
            "unread remains until the read acknowledgement succeeds"
        );
        assert!(
            matches!(rx.try_recv(), Ok(Cmd::Ack { channel, message }) if channel == "31" && message == "31")
        );
        assert_eq!(
            s.threads["30"][0]
                .starter_author
                .as_ref()
                .map(User::display),
            Some("Cleo")
        );
        s.threads.get_mut("30").unwrap()[0].owner_id = Some("9".into());
        assert_eq!(thread_author(&s, &s.threads["30"][0]), "Cleo");
        s.draft.text = "still not sent".into();
        s.send_draft(&mut tx);
        assert!(rx.try_recv().is_err(), "thread conversations are read-only");
        s.apply(
            Event::Acked {
                channel: "31".into(),
                message: "31".into(),
            },
            &mut tx,
        );
        assert!(!s.unread.contains("31"));

        s.apply(
            Event::ThreadDelete {
                id: "31".into(),
                parent: Some("30".into()),
            },
            &mut tx,
        );
        assert!(s.threads["30"].is_empty());
        assert_eq!(s.channel.as_deref(), Some("30"));
    }

    #[test]
    fn thread_lifecycle_and_list_sync_replace_the_parent_list() {
        let mut s = State::default();
        let mut tx = Tx::default();
        let mk = |id: &str, title: &str| Channel {
            id: id.into(),
            kind: 11,
            name: Some(title.into()),
            parent_id: Some("30".into()),
            ..Default::default()
        };
        s.apply(Event::ThreadCreate(mk("31", "first")), &mut tx);
        s.apply(Event::ThreadCreate(mk("32", "second")), &mut tx);
        s.apply(
            Event::ThreadUpdate(Channel {
                thread_metadata: Some(ThreadMetadata {
                    archived: true,
                    ..Default::default()
                }),
                ..mk("32", "renamed")
            }),
            &mut tx,
        );
        assert_eq!(s.threads["30"].len(), 1);
        assert!(
            s.archived_threads["30"]
                .iter()
                .any(|t| t.title() == "renamed"
                    && t.thread_metadata.as_ref().is_some_and(|m| m.archived))
        );
        s.apply(Event::ThreadUpdate(mk("32", "metadata retained")), &mut tx);
        assert!(
            s.archived_threads["30"]
                .iter()
                .any(|t| t.title() == "metadata retained"
                    && t.thread_metadata.as_ref().is_some_and(|m| m.archived))
        );
        s.apply(
            Event::ThreadListSync {
                guild: "100".into(),
                channel_ids: Some(vec!["30".into()]),
                threads: vec![mk("33", "synced")],
            },
            &mut tx,
        );
        assert_eq!(
            s.threads["30"]
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["33"]
        );
        s.channel = Some("33".into());
        s.apply(
            Event::ThreadDelete {
                id: "33".into(),
                parent: None,
            },
            &mut tx,
        );
        assert!(s.threads["30"].is_empty());
        assert_eq!(s.channel.as_deref(), Some("30"));
    }

    #[test]
    fn archived_threads_load_open_read_only_and_resolve_starter_author_first() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            guild: Some("100".into()),
            channel: Some("30".into()),
            channels: HashMap::from([(
                "100".into(),
                vec![Channel {
                    id: "30".into(),
                    kind: 15,
                    name: Some("help".into()),
                    ..Default::default()
                }],
            )]),
            members: HashMap::from([(
                "100".into(),
                vec![MemberItem::Member {
                    user: demo_user("9", "Owner fallback"),
                    status: "online".into(),
                }],
            )]),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.open_archived_threads(&mut tx);
        assert_eq!(s.panel, Some(ChannelPanel::ArchivedThreads));
        let (call, request) = rest::testing::next_call(&mut rx).unwrap();
        assert_eq!(request.path, "/channels/30/threads/archived/public?limit=50");
        let old = serde_json::json!({"id": "33", "type": 11, "name": "Old shader question", "parent_id": "30", "owner_id": "9"});
        s.answer_call(call, Ok(serde_json::json!({"threads": [old], "has_more": false})), &mut tx);
        assert!(
            s.archived_threads["30"][0]
                .thread_metadata
                .as_ref()
                .is_some_and(|metadata| metadata.archived)
        );
        assert_eq!(
            thread_author(&s, &s.archived_threads["30"][0]),
            "Owner fallback"
        );

        let mut resolved = s.archived_threads["30"][0].clone();
        resolved.starter_author = Some(demo_user("10", "Starter author"));
        assert_eq!(thread_author(&s, &resolved), "Starter author");

        s.open_channel("33", &mut tx);
        assert_eq!(s.panel, None);
        assert!(s.is_read_only_channel());
        assert!(matches!(rx.try_recv(), Ok(Cmd::Members { channel, .. }) if channel == "30"));
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "33"));
        s.start_reply("33", &mut tx);
        s.draft.text = "cannot reply to archived thread".into();
        s.send_draft(&mut tx);
        assert!(rx.try_recv().is_err());

        s.channel = Some("20".into());
        s.channels.get_mut("100").unwrap().push(Channel {
            id: "20".into(),
            kind: 0,
            name: Some("general".into()),
            ..Default::default()
        });
    }

    #[test]
    fn active_thread_replies_and_forum_post_creation_use_worker_commands() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State {
            worker: Some(Handle { cmds, events }),
            guild: Some("100".into()),
            channel: Some("30".into()),
            channels: HashMap::from([(
                "100".into(),
                vec![Channel {
                    id: "30".into(),
                    kind: 15,
                    name: Some("help".into()),
                    ..Default::default()
                }],
            )]),
            me: Some(demo_user("1", "Ann")),
            ..State::default()
        };
        let mut tx = Tx::default();
        s.start_forum_post();
        s.post_title.text = "Shader question".into();
        s.post_body.text = "How should I set up this shader?".into();
        s.submit_forum_post();
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::CreateForumPost { forum, title, content, .. })
                if forum == "30" && title == "Shader question" && content == "How should I set up this shader?"
        ));
        s.apply(
            Event::ForumPostCreated {
                forum: "30".into(),
                thread: Channel {
                    id: "40".into(),
                    kind: 11,
                    name: Some("Shader question".into()),
                    ..Default::default()
                },
            },
            &mut tx,
        );
        assert_eq!(s.channel.as_deref(), Some("40"));
        assert_eq!(
            s.threads["30"][0]
                .starter_author
                .as_ref()
                .unwrap()
                .display(),
            "Ann"
        );
        assert!(matches!(rx.try_recv(), Ok(Cmd::Members { channel, .. }) if channel == "30"));
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "40"));

        s.open_channel("30", &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenForum(id)) if id == "30"));
        s.start_forum_post();
        s.post_title.text = "Another post".into();
        s.post_body.text = "Keep this text on failure".into();
        s.submit_forum_post();
        assert!(matches!(rx.try_recv(), Ok(Cmd::CreateForumPost { .. })));
        s.apply(
            Event::ForumPostFailed {
                forum: "30".into(),
                error: "mock denied".into(),
            },
            &mut tx,
        );
        assert!(!s.post_sending && s.creating_post);
        assert_eq!(s.post_body.text, "Keep this text on failure");
        assert!(
            s.post_error
                .as_deref()
                .is_some_and(|error| error.contains("mock denied"))
        );

        let mut active = Channel {
            id: "41".into(),
            kind: 11,
            name: Some("Open discussion".into()),
            parent_id: Some("30".into()),
            ..Default::default()
        };
        s.upsert_thread(active.clone());
        s.channel = Some("41".into());
        s.messages.insert(
            "41".into(),
            vec![Message {
                id: "42".into(),
                channel_id: "41".into(),
                author: demo_user("9", "Bob"),
                ..Default::default()
            }],
        );
        s.start_reply("42", &mut tx);
        s.draft.text = "A reply in the thread".into();
        s.send_draft(&mut tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::Send { channel, content, reply_to: Some(reply), .. })
                if channel == "41" && content == "A reply in the thread" && reply == "42"
        ));

        active.thread_metadata = Some(ThreadMetadata {
            locked: true,
            ..Default::default()
        });
        s.upsert_thread(active);
        s.draft.text = "blocked".into();
        s.send_draft(&mut tx);
        assert!(rx.try_recv().is_err());
    }

    /// Discord's media proxy address for a linked file.
    fn proxied(file: &str) -> String {
        format!("https://images-ext-1.discordapp.net/external/sig/https/example.com/{file}")
    }

    /// A pasted link as Discord delivers it: the bare message, then an unfurl update carrying
    /// only `embeds`.
    fn unfurled(url: &str, embeds: serde_json::Value) -> (State, Vec<String>) {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_, events) = std::sync::mpsc::channel();
        let mut s = State::default();
        scene_main(&mut s);
        s.replying = None;
        s.messages.insert("20".into(), Vec::new());
        let mut tx = Tx::default();
        let mut m = msg("20", "9");
        m.content = url.into();
        s.apply(Event::Message(m), &mut tx);
        s.apply(
            Event::MessageUpdate {
                channel: "20".into(),
                id: "1".into(),
                content: None,
                edited: None,
                pinned: None,
                embeds: Some(serde_json::from_value(embeds).expect("embed payload")),
                flags: None,
                attachments: None,
            },
            &mut tx,
        );
        s.worker = Some(Handle { cmds, events });
        s.visible_messages.insert("1".into());
        s.request_images();
        let fetched = std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|c| match c {
                Cmd::FetchImage { url } if url.contains("/external/") => Some(url),
                _ => None,
            })
            .collect();
        (s, fetched)
    }

    #[test]
    fn link_previews_render_every_file_format() {
        use serde_json::json;
        const CONTROLS: [(&str, &str); 4] = [
            ("link", "Open image"),
            ("button", "Play GIF"),
            ("link", "Open video"),
            ("button", "Play video"),
        ];
        let still = |file: &str, format: &str, w: u32, h: u32| {
            format!("{}?format={format}&width={w}&height={h}", proxied(file))
        };
        // (link, embeds Discord sends for it, what is drawn, the picture fetched for it)
        let mut cases = Vec::new();
        for (file, format) in [
            ("a.png", "png"),
            ("a.jpg", "png"),
            ("a.jpeg", "png"),
            ("a.webp", "png"),
            ("a.avif", "png"),
            ("a.gif", "gif"),
        ] {
            let url = format!("https://example.com/{file}");
            let embeds = json!([{"type": "image", "url": url, "thumbnail":
                {"url": url, "proxy_url": proxied(file), "width": 640, "height": 480}}]);
            cases.push((
                url,
                embeds,
                Some(("link", "Open image".to_owned())),
                Some(still(file, format, 640, 480)),
            ));
        }
        for file in ["a.mp4", "a.webm", "a.mov"] {
            let url = format!("https://example.com/{file}");
            let embeds = json!([{"type": "video", "url": url, "video":
                {"url": url, "proxy_url": proxied(file), "width": 1280, "height": 720}}]);
            // Without a thumbnail the still is a frame rendered by the media proxy.
            cases.push((
                url,
                embeds,
                Some(("button", "Play video".to_owned())),
                Some(still(file, "jpg", 800, 450)),
            ));
        }
        for file in ["a.mp3", "a.ogg", "a.wav", "a.flac", "a.m4a"] {
            let url = format!("https://example.com/{file}");
            let embeds = json!([{"type": "audio", "url": url, "audio":
                {"url": url, "proxy_url": proxied(file)}}]);
            cases.push((url, embeds, Some(("button", format!("Play {file}"))), None));
        }
        // A Tenor GIF: a still thumbnail and an mp4 that loops.
        let tenor = "https://tenor.com/view/cat-gif-1".to_owned();
        cases.push((
            tenor.clone(),
            json!([{"type": "gifv", "url": tenor, "provider": {"name": "Tenor"},
                "thumbnail": {"url": "https://media.tenor.com/c.png", "proxy_url": proxied("c.png"), "width": 498, "height": 280},
                "video": {"url": "https://media.tenor.com/c.mp4", "proxy_url": proxied("c.mp4"), "width": 498, "height": 280}}]),
            Some(("button", "Play GIF".to_owned())),
            Some(still("c.png", "png", 498, 280)),
        ));
        // A page with its own video file.
        cases.push((
            "https://example.com/post".to_owned(),
            json!([{"type": "video", "url": "https://example.com/post", "title": "A post",
                "thumbnail": {"url": "https://example.com/p.jpg", "proxy_url": proxied("p.jpg"), "width": 1280, "height": 720},
                "video": {"url": "https://example.com/p.mp4", "proxy_url": proxied("p.mp4"), "width": 1280, "height": 720}}]),
            Some(("button", "Play video".to_owned())),
            Some(still("p.jpg", "png", 800, 450)),
        ));
        // YouTube: the video is a player page, not a file.
        cases.push((
            "https://www.youtube.com/watch?v=x".to_owned(),
            json!([{"type": "video", "url": "https://www.youtube.com/watch?v=x", "title": "Clip",
                "provider": {"name": "YouTube"}, "author": {"name": "Ann"},
                "thumbnail": {"url": "https://i.ytimg.com/x.jpg", "proxy_url": proxied("x.jpg"), "width": 1280, "height": 720},
                "video": {"url": "https://www.youtube.com/embed/x", "width": 1280, "height": 720}}]),
            Some(("link", "Open video".to_owned())),
            Some(still("x.jpg", "png", 800, 450)),
        ));
        // A web page: a card with a side thumbnail and no media controls.
        cases.push((
            "https://example.com/article".to_owned(),
            json!([{"type": "article", "url": "https://example.com/article", "title": "Article",
                "description": "Words", "thumbnail": {"url": "https://example.com/t.png", "proxy_url": proxied("t.png"), "width": 100, "height": 100}}]),
            Some(("link", "Article".to_owned())),
            Some(still("t.png", "png", 100, 100)),
        ));
        // Discord makes no preview for these; the link itself stays clickable.
        for file in ["a.pdf", "a.txt", "a.zip", "a.svg", "a.mkv"] {
            cases.push((format!("https://example.com/{file}"), json!([]), None, None));
        }

        for (url, embeds, drawn, fetched) in cases {
            let (s, stills) = unfurled(&url, embeds);
            assert_eq!(stills, fetched.into_iter().collect::<Vec<_>>(), "{url}");
            let mut rt = rune::Runtime::new(s, view, (1040.0, 900.0), rune::Env::new(true, 1.0));
            settle(&mut rt);
            assert!(
                rt.find_by_role("link", &url).is_ok(),
                "{url}: the message link"
            );
            if let Some((role, name)) = &drawn {
                assert!(
                    rt.find_by_role(role, name).is_ok(),
                    "{url}: no {role} {name:?}"
                );
            }
            for (role, name) in CONTROLS {
                if drawn
                    .as_ref()
                    .is_none_or(|d| (d.0, d.1.as_str()) != (role, name))
                {
                    assert!(
                        rt.find_all_by_role(role, name).is_empty(),
                        "{url}: stray {name}"
                    );
                }
            }
        }
    }

    #[test]
    fn embedded_media_plays_in_place_and_stops_on_leaving() {
        let mut s = State::default();
        scene_main(&mut s);
        let mut tx = Tx::default();
        let (video, audio, gif) = (proxied("a.mp4"), proxied("a.mp3"), proxied("c.mp4"));
        s.toggle_playback(&video, false);
        s.toggle_playback(&audio, true);
        assert!(s.players[&video].is_playing() && !s.players[&video].muted());
        assert!(s.players[&audio].is_playing());
        s.toggle_playback(&video, false);
        assert!(!s.players[&video].is_playing());

        s.toggle_gif("1", &gif);
        let player = &s.players[&gif];
        assert!(player.is_playing() && player.looping() && player.muted());
        s.toggle_gif("1", &gif);
        assert!(!s.players.contains_key(&gif), "a second press puts the still back");
        s.toggle_gif("1", &gif);
        s.note_visible(HashSet::from(["1".into()]), false);
        assert!(s.players.contains_key(&gif));
        s.note_visible(HashSet::from(["2".into()]), false);
        assert!(!s.players.contains_key(&gif), "scrolled away");
        assert!(s.players.contains_key(&audio), "sound goes on");

        s.open_channel("22", &mut tx);
        assert!(s.players.is_empty());
    }

    #[test]
    fn link_previews_survive_edits_and_the_send_race() {
        let mut s = State::default();
        let mut tx = Tx::default();
        let embed: Embed =
            serde_json::from_value(serde_json::json!({"type": "link", "title": "T"})).unwrap();
        // The send response lands first, then the gateway copy that already has the preview.
        let mut m = msg("20", "9");
        s.apply(Event::Message(m.clone()), &mut tx);
        m.embeds = vec![embed.clone()];
        s.apply(Event::Message(m), &mut tx);
        assert_eq!(s.messages["20"][0].embeds, std::slice::from_ref(&embed));
        let mut update = |s: &mut State, content: Option<&str>, embeds: Option<Vec<Embed>>| {
            s.apply(
                Event::MessageUpdate {
                    channel: "20".into(),
                    id: "1".into(),
                    content: content.map(str::to_owned),
                    edited: None,
                    pinned: None,
                    embeds,
                    flags: None,
                    attachments: None,
                },
                &mut tx,
            );
        };
        update(&mut s, Some("edited"), None);
        assert_eq!(s.messages["20"][0].embeds, std::slice::from_ref(&embed));
        // Suppressing previews sends an empty list.
        update(&mut s, None, Some(vec![]));
        assert!(s.messages["20"][0].embeds.is_empty());
    }

    #[test]
    fn previews_from_icon_like_paths_keep_their_resolution() {
        let url = proxied("assets/icons/og.png?format=png&width=800&height=600");
        let mut s = State {
            cache: Some(ImageCache::new(Arc::new(|| {}))),
            ..State::default()
        };
        s.apply(
            Event::Image {
                url: url.clone(),
                bytes: Some(demo_png(300, 300, [1, 2, 3]).into()),
            },
            &mut Tx::default(),
        );
        assert_eq!(s.images[&url].wait(), Ok([300, 300]));
    }

    #[test]
    fn server_folders_group_the_rail_and_open_on_press() {
        let mut s = State::default();
        scene_main(&mut s);
        let guilds = s.guilds.clone();
        let mut tx = Tx::default();
        s.apply(
            Event::GuildFolders(vec![GuildFolder {
                id: Some(9),
                name: Some("Games".into()),
                color: Some(0x5865f2),
                guild_ids: vec!["102".into(), "101".into()],
            }]),
            &mut tx,
        );
        // The REST list arriving after the settings is arranged too.
        s.apply(Event::Guilds(guilds), &mut tx);
        let ids: Vec<&str> = s.guilds.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["100", "102", "101"]);

        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        assert!(rt.find_by_role("button", "Rune Club").is_ok());
        assert!(rt.find_by_role("button", "Folder Games").is_ok());
        assert!(
            rt.find_all_by_role("button", "Rust Lang").is_empty(),
            "closed"
        );
        rt.click("folder-9");
        settle(&mut rt);
        assert!(rt.find_by_role("button", "Game Night").is_ok());
        rt.click("guild-101");
        settle(&mut rt);
        assert_eq!(rt.state.guild.as_deref(), Some("101"));
        rt.click("folder-9");
        settle(&mut rt);
        assert!(
            rt.find_all_by_role("button", "Rust Lang").is_empty(),
            "closed again"
        );
    }
}
