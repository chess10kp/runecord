use super::*;

#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum Screen {
    #[default]
    Login,
    Main,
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
    pub(super) all_tones: bool,
    /// Picking a super reaction.
    pub(super) burst: bool,
}

/// The most one message carries, whatever the account.
pub(super) const MOST_UPLOAD_MB: u32 = 500;

pub(super) enum UploadCap {
    Account,
    Server,
    Config,
}

pub(super) struct UploadCaps {
    pub(super) file_mb: u32,
    pub(super) total_mb: u32,
    /// Who sets the limit of one file.
    pub(super) by: UploadCap,
}

impl UploadCaps {
    pub(super) fn file_bytes(&self) -> u64 {
        u64::from(self.file_mb) << 20
    }

    pub(super) fn total_bytes(&self) -> u64 {
        u64::from(self.total_mb) << 20
    }

    pub(super) fn bytes(&self) -> crate::api::UploadLimits {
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

pub(super) struct UploadInProgress {
    pub(super) nonce: String,
    /// The box as sent, so a successful upload only clears text that hasn't changed since.
    pub(super) draft: String,
    pub(super) reply_to: Option<String>,
}

#[derive(Default)]
pub(super) struct SessionState {
    pub(super) me: Option<User>,
    pub(super) online: bool,
    pub(super) persist_token: bool,
    pub(super) worker: Option<Handle>,
    pub(super) next_nonce: u64,
    /// Server and channel the gateway session sends members and live events for.
    pub(super) subscribed: Option<(String, String)>,
    /// A READY came in this session; the next one means events were missed.
    pub(super) ready_seen: bool,
}

/// Where the open channel was left when the navigation took its place.
#[derive(Default)]
pub(super) struct Behind {
    pub(super) place: Option<rune::ScrollAnchor>,
    /// Its newest message was in view, so the list follows what came since.
    pub(super) at_end: bool,
}

#[derive(Default)]
pub(super) struct LocationState {
    pub(super) screen: Screen,
    pub(super) guild: Option<String>,
    pub(super) channel: Option<String>,
    pub(super) panel: Option<ChannelPanel>,
    /// The chat shows a message opened from the panel, in front of it where both don't fit.
    pub(super) panel_behind: bool,
    /// The message last opened from the panel, marked there.
    pub(super) panel_jump: Option<String>,
    /// Set while a window with room for one pane shows the navigation instead of the open channel.
    pub(super) behind: Option<Behind>,
    /// The control that had the keyboard when the panel opened.
    pub(super) panel_return: Option<String>,
    pub(super) dms: Vec<Channel>,
}

#[derive(Default)]
pub(super) struct TimelineState {
    pub(super) jump_request: u64,
    pub(super) rows: timeline_rows::Rows,
    pub(super) messages: History,
    /// Channels whose initial history request completed (including an empty history).
    pub(super) history_loaded: HashSet<String>,
    /// The open channel, while its history is fetched again after missed events.
    pub(super) stale_history: Option<String>,
    /// Channels whose full history is loaded.
    pub(super) exhausted: HashSet<String>,
    pub(super) loading_older: bool,
    /// Messages on screen. A row that left without saying so may linger; its images were asked
    /// for already.
    pub(super) visible_messages: HashSet<String>,
    /// Message the keyboard acts on (E, R, P…), entered with Shift+Tab from the message box.
    pub(super) selected_message: Option<String>,
    /// Read marker of the open channel when it was opened unread: Shift+PageUp's target.
    pub(super) unread_from: Option<String>,
    /// The message list shows a window around an older message rather than the newest.
    pub(super) viewing_around: bool,
}

#[derive(Default)]
pub(super) struct PaletteState {
    pub(super) switcher: Option<Switcher>,
    /// The open inbox's tab.
    pub(super) inbox: Option<inbox::Tab>,
    /// Recent messages that mention us, newest first, as of the last time the palette or the
    /// inbox opened.
    pub(super) mentions: Vec<Message>,
    pub(super) mentions_loading: bool,
    pub(super) mentions_error: Option<String>,
    pub(super) shortcuts_open: bool,
}

#[derive(Default)]
pub(super) struct AssetsState {
    pub(super) cache: Option<ImageCache>,
    /// Decoded pictures by URL, what was asked for and is on screen, and their byte budgets.
    pub(super) images: images::Images,
    /// Embedded video, audio and GIF playback.
    pub(super) players: players::Players,
}

#[derive(Default)]
pub(super) struct OverlaysState {
    pub(super) notice: Option<String>,
    /// A short confirmation and when it goes away.
    pub(super) toast: Option<(String, f64)>,
    pub(super) menu: Option<menu::Menu>,
    pub(super) dialog: Option<dialog::Dialog>,
    pub(super) pages: Vec<dialog::Page>,
    pub(super) scratch: TextEdit,
    pub(super) scratch_secret: SecretInput,
}

#[derive(Default)]
pub struct State {
    pub(super) access: access::Access,
    pub(super) session: SessionState,
    pub(super) location: LocationState,
    pub(super) timeline: TimelineState,
    pub(super) palette: PaletteState,
    pub(super) assets: AssetsState,
    pub(super) overlays: OverlaysState,
    /// The login form and the answer to the last attempt.
    pub(super) login: login::Login,
    /// The servers we are in, with their roles, members, emoji and layout.
    pub(super) guilds: guilds::Guilds,
    pub(super) channels: directory::Directory,
    pub(super) pins: pins::Pins,
    /// Read markers, unread and mention flags, counts and acks on their way.
    pub(super) unread: unread::Unread,
    /// Our call, everyone's voice sessions, and the screens shared there.
    pub(super) voice_call: voice_call::VoiceCall,
    /// Clock from `poll` (seconds), used to expire typing indicators.
    pub now: f64,
    pub(super) typing: typing::Typing,
    /// Recent channels and back/forward.
    pub(super) navigation: navigation::Navigation,
    /// Unscaled channel list width while dragging, before saving on release.
    pub(super) sidebar_preview: Option<f32>,
    pub(super) content: content::Content,
    pub(super) components: components::Components,
    pub(super) reading: reading::Reading,
    pub(super) composing: composing::Composing,
    pub(super) media: media::Media,
    pub(super) notify: notify::Notify,
    /// What is drawn above a running game.
    pub(super) game_overlay: game_overlay::GameOverlay,
    pub(super) people: people::People,
    pub(super) servers: servers::Servers,
    pub(super) thread_tools: threads::Threads,
    pub(super) admin: admin::Admin,
    /// Which settings are open, and how.
    pub(super) settings: settings::Settings,
    pub(super) account: account::AccountState,
    pub(super) search: search::Search,
    pub(super) shop: shop::Shop,
    pub(super) quests: quests::Quests,
    pub(super) reactions: reactions::Reactions,
    pub(super) gifts: gifts::Gifts,
    pub(super) calls: rest::Calls,
    pub(super) voice: voice::Voice,
    pub(super) calling: calls::Calling,
    pub(super) video: video::Video,
    pub(super) mfa_confirm: mfa::Mfa,
    pub(super) local: local::Local,
    pub(super) local_store: local::Store,
    pub(super) synced: settings_proto::Synced,
    /// Slash commands typed into the message box.
    pub slash: slash::Slash,
}
