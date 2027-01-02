//! The subset of Discord objects runecord uses. IDs are snowflake strings.

use serde::Deserialize;
use std::borrow::Cow;

/// Discord's default group-DM limit is ten members, including the current user.
pub const MAX_GROUP_DM_RECIPIENTS: usize = 9;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    /// Set on applications' bot accounts.
    #[serde(default)]
    pub bot: bool,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub discriminator: Option<String>,
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub bio: Option<String>,
    #[serde(default)]
    pub accent_color: Option<u32>,
    /// Our Nitro tier: 0 none, 1 Classic, 2 Nitro, 3 Basic. Others' isn't sent.
    #[serde(default, deserialize_with = "null_default")]
    pub premium_type: u8,
    #[serde(default, deserialize_with = "lenient")]
    pub avatar_decoration_data: Option<Box<Asset>>,
    #[serde(default, deserialize_with = "lenient")]
    pub collectibles: Option<Box<Collectibles>>,
    /// The server whose tag they show.
    #[serde(default, deserialize_with = "lenient")]
    pub primary_guild: Option<Box<PrimaryGuild>>,
    /// Optional details supplied by the profile endpoint; boxed to keep ordinary users compact.
    #[serde(default)]
    pub profile: Option<Box<ProfileDetails>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Asset {
    pub asset: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Collectibles {
    #[serde(default)]
    pub nameplate: Option<Asset>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PrimaryGuild {
    pub identity_enabled: Option<bool>,
    pub identity_guild_id: Option<String>,
    pub tag: Option<String>,
    pub badge: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProfileDetails {
    /// Role names resolved from the profile's guild context.
    #[serde(default)]
    pub roles: Vec<String>,
    /// Mutual guild identifiers included by the profile endpoint.
    #[serde(default)]
    pub mutual_guilds: Vec<String>,
    #[serde(default)]
    pub pronouns: String,
    #[serde(default)]
    pub badges: Vec<String>,
    /// Service and account name.
    #[serde(default)]
    pub connections: Vec<(String, String)>,
    #[serde(default)]
    pub mutual_friends: Vec<User>,
}

impl User {
    /// CDN URL of the user's avatar, if they set one.
    pub fn avatar_url(&self) -> Option<String> {
        let hash = self.avatar.as_deref().filter(|h| !h.is_empty())?;
        Some(format!(
            "https://cdn.discordapp.com/avatars/{}/{hash}.png?size=64",
            self.id
        ))
    }

    /// CDN URL for a profile banner, if one is set.
    pub fn banner_url(&self) -> Option<String> {
        let hash = self.banner.as_deref().filter(|h| !h.is_empty())?;
        let ext = if hash.starts_with("a_") { "gif" } else { "png" };
        Some(format!(
            "https://cdn.discordapp.com/banners/{}/{hash}.{ext}?size=512",
            self.id
        ))
    }

    pub fn display(&self) -> &str {
        self.global_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or(&self.username)
    }
}

/// A Discord relationship. Type 1 is a friend; other types can remove a user from the friends UI.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Relationship {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: u8,
    #[serde(default)]
    pub user: Option<User>,
    /// Our own name for a friend.
    #[serde(default)]
    pub nickname: Option<String>,
}

impl Relationship {
    pub fn friend_id(&self) -> &str {
        self.user.as_ref().map_or(self.id.as_str(), |u| {
            if u.id.is_empty() {
                self.id.as_str()
            } else {
                u.id.as_str()
            }
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Guild {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
}

impl Guild {
    /// CDN URL of the server's icon, if it has one.
    pub fn icon_url(&self) -> Option<String> {
        let hash = self.icon.as_deref().filter(|h| !h.is_empty())?;
        Some(format!(
            "https://cdn.discordapp.com/icons/{}/{hash}.png?size=128",
            self.id
        ))
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct GuildRole {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// 0xRRGGBB, or 0 for no color.
    #[serde(default, deserialize_with = "null_default")]
    pub color: u32,
    /// Listed as its own group in the member list.
    #[serde(default, deserialize_with = "null_default")]
    pub hoist: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub position: i32,
    #[serde(default, deserialize_with = "permission_bits")]
    pub permissions: u64,
    #[serde(default, deserialize_with = "null_default")]
    pub mentionable: bool,
    /// An app's or the boosters' role, which nobody can be given.
    #[serde(default, deserialize_with = "null_default")]
    pub managed: bool,
    #[serde(default)]
    pub icon: Option<String>,
    /// An emoji shown instead of a picture.
    #[serde(default)]
    pub unicode_emoji: Option<String>,
}

impl GuildRole {
    pub fn icon_url(&self) -> Option<String> {
        let hash = self.icon.as_deref().filter(|h| !h.is_empty())?;
        Some(format!("https://cdn.discordapp.com/role-icons/{}/{hash}.png?size=64", self.id))
    }
}

/// What a channel allows or denies one role or member.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Overwrite {
    pub id: String,
    /// 0 a role, 1 a member.
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    pub kind: u8,
    #[serde(default, deserialize_with = "permission_bits")]
    pub allow: u64,
    #[serde(default, deserialize_with = "permission_bits")]
    pub deny: u64,
}

/// A missing or `null` field as its default.
pub fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Permission sets arrive as decimal strings, or numbers in older payloads.
fn permission_bits<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Bits {
        Text(String),
        Number(u64),
    }
    Ok(match Option::<Bits>::deserialize(d)? {
        Some(Bits::Text(s)) => s.parse().unwrap_or(0),
        Some(Bits::Number(n)) => n,
        None => 0,
    })
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Channel {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type")]
    #[serde(default)]
    pub kind: u8,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub recipients: Vec<User>,
    /// A group DM's picture.
    #[serde(default)]
    pub icon: Option<String>,
    /// The category a guild channel sits under.
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub topic: Option<String>,
    /// The most recent message known by Discord for this channel; used to sort DMs and unread state.
    #[serde(default)]
    pub last_message_id: Option<String>,
    /// Thread owner (also the forum post's starter author ID).
    #[serde(default)]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub message_count: Option<u32>,
    #[serde(default)]
    pub member_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_thread_metadata")]
    pub thread_metadata: Option<ThreadMetadata>,
    #[serde(default)]
    pub applied_tags: Vec<String>,
    /// Available forum tags, present on forum channels rather than their posts.
    #[serde(default)]
    pub available_tags: Vec<ForumTag>,
    /// Resolved from a starter message when it is present in loaded history.
    #[serde(skip)]
    pub starter_author: Option<User>,
    #[serde(default, deserialize_with = "null_default")]
    pub permission_overwrites: Vec<Overwrite>,
    /// Slowmode delay in seconds.
    #[serde(default, deserialize_with = "null_default")]
    pub rate_limit_per_user: u32,
    #[serde(default, deserialize_with = "null_default")]
    pub nsfw: bool,
    /// Most people in a voice channel; 0 for no limit.
    #[serde(default, deserialize_with = "null_default")]
    pub user_limit: u32,
    #[serde(default, deserialize_with = "null_default")]
    pub flags: u64,
    /// Forums: 0 by latest activity, 1 by creation.
    #[serde(default)]
    pub default_sort_order: Option<u8>,
    /// Forums: 1 list, 2 gallery.
    #[serde(default, deserialize_with = "null_default")]
    pub default_forum_layout: u8,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ThreadMetadata {
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub auto_archive_duration: Option<u32>,
    #[serde(default)]
    pub archive_timestamp: Option<String>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub invitable: Option<bool>,
    #[serde(default)]
    pub create_timestamp: Option<String>,
}

fn optional_thread_metadata<'de, D>(deserializer: D) -> Result<Option<ThreadMetadata>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ForumTag {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub moderated: bool,
    #[serde(default)]
    pub emoji_id: Option<String>,
    #[serde(default)]
    pub emoji_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ActiveThreadResponse {
    #[serde(default)]
    pub threads: Vec<Channel>,
}

/// A Discord per-channel read marker from READY's `read_state.entries`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ReadState {
    #[serde(default, rename = "id", alias = "channel_id")]
    pub channel_id: String,
    /// Discord's channel read marker (not the channel object's newest message ID).
    #[serde(default)]
    pub last_message_id: Option<String>,
    /// Some payloads use an explicit read/acked ID instead.
    #[serde(default, alias = "last_acked_id")]
    pub last_read_id: Option<String>,
    #[serde(default, alias = "badge_count")]
    pub mention_count: Option<u64>,
}

impl ReadState {
    pub fn marker(&self) -> Option<&str> {
        self.last_read_id
            .as_deref()
            .or(self.last_message_id.as_deref())
    }
}

/// A guild channel list in Discord's order: loose channels first, then each category with its
/// children (text before voice, then by position). Collapsed categories hide their children.
pub fn sidebar_order<'a>(
    chans: &'a [Channel],
    collapsed: &std::collections::HashSet<String>,
) -> Vec<&'a Channel> {
    let key = |c: &&Channel| (c.is_voice(), c.position, c.id.clone());
    let is_child_of = |c: &Channel, cat: &Channel| c.parent_id.as_deref() == Some(cat.id.as_str());
    let cats: Vec<&Channel> = {
        let mut v: Vec<&Channel> = chans.iter().filter(|c| c.is_category()).collect();
        v.sort_by_key(|c| (c.position, c.id.clone()));
        v
    };
    let mut out: Vec<&Channel> = Vec::new();
    let mut loose: Vec<&Channel> = chans
        .iter()
        .filter(|c| !c.is_category() && !cats.iter().any(|cat| is_child_of(c, cat)))
        .collect();
    loose.sort_by_key(key);
    out.extend(loose);
    for cat in cats {
        out.push(cat);
        if !collapsed.contains(&cat.id) {
            let mut kids: Vec<&Channel> = chans.iter().filter(|c| is_child_of(c, cat)).collect();
            kids.sort_by_key(key);
            out.extend(kids);
        }
    }
    out
}

impl Channel {
    pub fn is_category(&self) -> bool {
        self.kind == 4
    }

    /// Voice and stage channels.
    pub fn is_voice(&self) -> bool {
        matches!(self.kind, 2 | 13)
    }

    pub fn is_forum(&self) -> bool {
        matches!(self.kind, 15 | 16)
    }

    /// Public, announcement and private thread channels.
    pub fn is_thread(&self) -> bool {
        matches!(self.kind, 10..=12)
    }

    /// Text-capable guild channels, DMs, threads and forums.
    pub fn is_textual(&self) -> bool {
        matches!(self.kind, 0 | 1 | 3 | 5 | 10..=12 | 15 | 16)
    }

    pub fn is_dm(&self) -> bool {
        matches!(self.kind, 1 | 3)
    }

    /// Text, announcement, voice, stage, category and forum channels: what a server's channel
    /// list shows. Threads hang off their parent instead.
    pub fn is_listed(&self) -> bool {
        matches!(self.kind, 0 | 2 | 4 | 5 | 13 | 15)
    }

    /// CDN URL of a group DM's picture.
    pub fn icon_url(&self) -> Option<String> {
        let hash = self.icon.as_deref()?;
        Some(format!("https://cdn.discordapp.com/channel-icons/{}/{hash}.png?size=64", self.id))
    }

    pub fn title(&self) -> String {
        self.title_ref().into_owned()
    }

    /// [`Self::title`] without copying when the channel has a name.
    pub fn title_ref(&self) -> Cow<'_, str> {
        if let Some(name) = self.name.as_deref().filter(|n| !n.is_empty()) {
            return Cow::Borrowed(name);
        }
        let names: Vec<&str> = self.recipients.iter().map(User::display).collect();
        Cow::Owned(if names.is_empty() {
            "Unknown".into()
        } else {
            names.join(", ")
        })
    }
}

/// A reaction emoji: unicode (name only) or custom (name and id).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Emoji {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub animated: bool,
}

impl Emoji {
    /// The path segment Discord's reaction endpoints expect.
    pub fn api_key(&self) -> String {
        match (&self.id, &self.name) {
            (Some(id), Some(n)) => format!("{n}:{id}"),
            (Some(id), None) => format!("_:{id}"),
            (None, n) => percent_encode(n.as_deref().unwrap_or("")),
        }
    }

    pub fn image_url(&self) -> Option<String> {
        self.id.as_ref().map(|id| {
            let ext = if self.animated { "gif" } else { "png" };
            format!("https://cdn.discordapp.com/emojis/{id}.{ext}?size=64")
        })
    }

    pub fn label(&self) -> String {
        match (&self.id, &self.name) {
            (Some(_), Some(n)) => format!(":{n}:"),
            (_, n) => n.clone().unwrap_or_default(),
        }
    }
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Reaction {
    pub emoji: Emoji,
    #[serde(default)]
    /// Normal and super reactions together.
    pub count: u32,
    #[serde(default)]
    pub me: bool,
    #[serde(default)]
    pub me_burst: bool,
    #[serde(default)]
    pub count_details: ReactionCounts,
    /// `#rrggbb`, for the super reactions.
    #[serde(default)]
    pub burst_colors: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ReactionCounts {
    /// Super reactions.
    #[serde(default)]
    pub burst: u32,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct EmbedMedia {
    #[serde(default)]
    pub url: Option<String>,
    /// Discord's own proxy of the image: the only address runecord ever fetches.
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct EmbedField {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub inline: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct EmbedText {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Embed {
    /// Discord's classification: "rich", "link", "article", "image", "gifv", "video", "audio"…
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub color: Option<u32>,
    #[serde(default)]
    pub author: Option<EmbedText>,
    #[serde(default)]
    pub provider: Option<EmbedText>,
    #[serde(default)]
    pub footer: Option<EmbedText>,
    #[serde(default)]
    pub fields: Vec<EmbedField>,
    #[serde(default)]
    pub thumbnail: Option<EmbedMedia>,
    #[serde(default)]
    pub image: Option<EmbedMedia>,
    #[serde(default)]
    pub video: Option<EmbedMedia>,
    #[serde(default)]
    pub audio: Option<EmbedMedia>,
}

impl Embed {
    /// A size-limited Discord media-proxy URL that keeps GIFs animated.
    pub fn image_preview_url(&self) -> Option<String> {
        picture_preview_url(self.image.as_ref()?)
    }

    /// A thumbnail proxy URL that preserves animation when its source is a GIF.
    pub fn thumb_preview_url(&self) -> Option<String> {
        picture_preview_url(self.thumbnail.as_ref()?)
    }

    /// The still shown for a video: its thumbnail, or a frame the media proxy renders from it.
    pub fn poster_url(&self) -> Option<String> {
        self.thumb_preview_url().or_else(|| {
            let video = self.video.as_ref()?;
            Some(media_preview_url(video.proxy_url.as_deref()?, "jpg", video.width.zip(video.height)))
        })
    }

    /// Media with no text of its own (a bare image, GIF, video or audio link) is drawn without
    /// the card.
    pub fn is_bare(&self) -> bool {
        match self.kind.as_deref() {
            Some("image" | "gifv") => true,
            Some("video" | "audio") => {
                self.title.is_none() && self.description.is_none() && self.author.is_none()
            }
            _ => false,
        }
    }

    /// Whether there is anything to draw.
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.description.is_none()
            && self.fields.is_empty()
            && self.image.is_none()
            && self.thumbnail.is_none()
            && self.video.is_none()
            && self.audio.is_none()
            && self.author.is_none()
    }
}

fn picture_preview_url(media: &EmbedMedia) -> Option<String> {
    let proxy = media.proxy_url.as_deref()?;
    let gif = is_gif_url(proxy) || media.url.as_deref().is_some_and(is_gif_url);
    Some(media_preview_url(proxy, if gif { "gif" } else { "png" }, media.width.zip(media.height)))
}

/// Message flag: only the person who ran the command sees it.
const EPHEMERAL: u64 = 1 << 6;
/// Message flag: an application's deferred reply, still "thinking".
const LOADING: u64 = 1 << 7;

/// Who ran which application command, on the reply to it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MessageInteraction {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub user: Option<User>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub channel_id: String,
    /// Present on guild messages; absent on DMs.
    #[serde(default)]
    pub guild_id: Option<String>,
    #[serde(default)]
    pub content: String,
    pub author: User,
    #[serde(default)]
    pub timestamp: String,
    /// Pin status is optional because gateway message updates may omit it.
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub mentions: Vec<User>,
    /// Discord sets this for @everyone and @here mentions.
    #[serde(default)]
    pub mention_everyone: bool,
    /// Role ids mentioned by the message; role membership is not currently modelled.
    #[serde(default)]
    pub mention_roles: Vec<String>,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub embeds: Vec<Embed>,
    /// The message this one replies to, when Discord includes it.
    #[serde(default)]
    pub referenced_message: Option<Box<Message>>,
    #[serde(default)]
    pub flags: u64,
    /// Buttons, menus and layout as the bot sent them.
    #[serde(default, deserialize_with = "null_default")]
    pub components: Vec<serde_json::Value>,
    #[serde(default)]
    pub application_id: Option<String>,
    #[serde(default)]
    pub interaction_metadata: Option<Box<MessageInteraction>>,
    /// The older form of `interaction_metadata`, which some payloads carry instead.
    #[serde(default)]
    pub interaction: Option<Box<MessageInteraction>>,
    /// Discord's message type; see [`Message::is_notice`].
    #[serde(default, rename = "type")]
    pub kind: u8,
    /// The message a reply, pin notice or forward points to, or a notice's thread.
    #[serde(default, deserialize_with = "lenient")]
    pub message_reference: Option<MessageReference>,
    /// Copies of the messages this one forwards.
    #[serde(default, deserialize_with = "lenient")]
    pub message_snapshots: Vec<MessageSnapshot>,
    #[serde(default, deserialize_with = "lenient")]
    pub sticker_items: Vec<Sticker>,
    #[serde(default, deserialize_with = "lenient")]
    pub poll: Option<Box<Poll>>,
    #[serde(default, deserialize_with = "lenient")]
    pub call: Option<Box<CallInfo>>,
    /// The game this message invites to, or asks to join.
    #[serde(default, deserialize_with = "lenient")]
    pub activity: Option<Box<MessageActivity>>,
    #[serde(default, deserialize_with = "lenient")]
    pub application: Option<Box<MessageApplication>>,
    /// `local_day`, worked out once; message lists ask for it on every build.
    #[serde(skip)]
    pub day: DayCache,
}

/// A message's local day, filled on first use. Clones start empty, since a clone is often given
/// another timestamp (`Message { timestamp, ..m.clone() }`); it never counts in equality.
#[derive(Default)]
pub struct DayCache(std::sync::OnceLock<Option<chrono::NaiveDate>>);

impl Clone for DayCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for DayCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for DayCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DayCache")
    }
}

/// Decodes a field whose shape Discord may change; anything unexpected becomes the default
/// rather than losing the whole message.
pub fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MessageReference {
    /// 0 for replies and notices, 1 for forwards.
    #[serde(default, rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub guild_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MessageSnapshot {
    #[serde(default)]
    pub message: SnapshotMessage,
}

/// A forwarded message, without its author.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SnapshotMessage {
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default, deserialize_with = "lenient")]
    pub attachments: Vec<Attachment>,
    #[serde(default, deserialize_with = "lenient")]
    pub embeds: Vec<Embed>,
    #[serde(default, deserialize_with = "lenient")]
    pub mentions: Vec<User>,
    #[serde(default, deserialize_with = "lenient")]
    pub sticker_items: Vec<Sticker>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Sticker {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// 1 PNG, 2 APNG, 3 Lottie, 4 GIF.
    #[serde(default)]
    pub format_type: u8,
    #[serde(default)]
    pub guild_id: Option<String>,
    #[serde(default)]
    pub tags: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// False once the server lost the boosts the sticker needs.
    #[serde(default)]
    pub available: Option<bool>,
}

impl Sticker {
    pub fn url(&self) -> String {
        let id = &self.id;
        match self.format_type {
            3 => format!("https://cdn.discordapp.com/stickers/{id}.json"),
            4 => format!("https://media.discordapp.net/stickers/{id}.gif"),
            _ => format!("https://media.discordapp.net/stickers/{id}.png?size=320"),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PollMedia {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub emoji: Option<Emoji>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PollAnswer {
    #[serde(default)]
    pub answer_id: u32,
    #[serde(default)]
    pub poll_media: PollMedia,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PollCount {
    pub id: u32,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub me_voted: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PollResults {
    #[serde(default)]
    pub is_finalized: bool,
    #[serde(default)]
    pub answer_counts: Vec<PollCount>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Poll {
    #[serde(default)]
    pub question: PollMedia,
    #[serde(default)]
    pub answers: Vec<PollAnswer>,
    /// ISO time the poll closes.
    #[serde(default)]
    pub expiry: Option<String>,
    #[serde(default)]
    pub allow_multiselect: bool,
    #[serde(default, deserialize_with = "lenient")]
    pub results: PollResults,
}

impl Poll {
    pub fn votes(&self, answer: u32) -> (u32, bool) {
        let counts = &self.results.answer_counts;
        counts
            .iter()
            .find(|c| c.id == answer)
            .map_or((0, false), |c| (c.count, c.me_voted))
    }

    pub fn total(&self) -> u32 {
        self.results.answer_counts.iter().map(|c| c.count).sum()
    }

    pub fn voted(&self) -> bool {
        self.results.answer_counts.iter().any(|c| c.me_voted)
    }

    pub fn apply_vote(&mut self, answer: u32, mine: bool, add: bool) {
        let counts = &mut self.results.answer_counts;
        let i = match counts.iter().position(|c| c.id == answer) {
            Some(i) => i,
            None if add => {
                counts.push(PollCount {
                    id: answer,
                    ..Default::default()
                });
                counts.len() - 1
            }
            None => return,
        };
        let c = &mut counts[i];
        c.count = if add { c.count + 1 } else { c.count.saturating_sub(1) };
        if mine {
            c.me_voted = add;
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct CallInfo {
    #[serde(default)]
    pub participants: Vec<String>,
    #[serde(default)]
    pub ended_timestamp: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MessageActivity {
    /// One of Discord's activity action types.
    #[serde(default, rename = "type")]
    pub kind: u64,
    #[serde(default)]
    pub party_id: Option<String>,
    #[serde(default)]
    pub name_override: Option<String>,
}

/// The app a message's activity belongs to.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MessageApplication {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
}

impl MessageApplication {
    pub fn icon_url(&self) -> Option<String> {
        let hash = self.icon.as_deref().filter(|h| !h.is_empty())?;
        Some(format!("https://cdn.discordapp.com/app-icons/{}/{hash}.png?size=128", self.id))
    }
}

/// JSON that can hold what lets people into games, so it never prints.
#[derive(Clone, PartialEq)]
pub struct Sealed(pub serde_json::Value);

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealed")
    }
}

/// Discord's guild-search response. Search results are grouped into pages by channel.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SearchResponse {
    #[serde(default)]
    pub messages: Vec<Vec<Message>>,
    #[serde(default)]
    pub total_results: u32,
}

impl SearchResponse {
    /// Messages in Discord's channel-grouped search envelope, in the returned order.
    pub fn into_messages(self) -> Vec<Message> {
        self.messages.into_iter().flatten().collect()
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Attachment {
    #[serde(default)]
    pub id: String,
    pub filename: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default, deserialize_with = "null_default")]
    pub size: u64,
    /// Alt text.
    #[serde(default)]
    pub description: Option<String>,
    /// Bit 3 marks a spoiler.
    #[serde(default, deserialize_with = "null_default")]
    pub flags: u64,
    /// Base64 loudness of a voice message.
    #[serde(default)]
    pub waveform: Option<String>,
    #[serde(default)]
    pub duration_secs: Option<f64>,
}

impl Attachment {
    /// A still of a picture or video.
    pub fn still_url(&self) -> String {
        if self.is_image() {
            self.thumb_url()
        } else {
            media_preview_url(&self.url, "jpg", self.width.zip(self.height))
        }
    }

    pub fn has_still(&self) -> bool {
        let video = self.content_type.as_deref().is_some_and(|t| t.starts_with("video/"));
        self.is_image() || video && self.width.is_some() && !self.url.is_empty()
    }

    pub fn is_image(&self) -> bool {
        self.content_type
            .as_deref()
            .is_some_and(|t| t.starts_with("image/") && !t.contains("svg"))
            && self.width.is_some()
            && !self.url.is_empty()
    }

    /// Size in points that fits within `max` and keeps the aspect ratio (never upscales).
    pub fn fit(&self, max_w: f32, max_h: f32) -> [f32; 2] {
        fit_box(
            self.width.unwrap_or(1),
            self.height.unwrap_or(1),
            max_w,
            max_h,
        )
    }

    /// Discord's media proxy can downscale; this asks for a thumbnail no larger than needed.
    pub fn thumb_url(&self) -> String {
        let format = if self.is_animated_gif() { "gif" } else { "png" };
        media_preview_url(&self.url, format, self.width.zip(self.height))
    }

    pub fn is_animated_gif(&self) -> bool {
        self.content_type
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("image/gif"))
            || is_gif_url(&self.url)
    }
}

/// `w`×`h` scaled down (never up) to fit `max_w`×`max_h`, keeping the aspect ratio.
pub fn fit_box(w: u32, h: u32, max_w: f32, max_h: f32) -> [f32; 2] {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let k = (max_w / w).min(max_h / h).min(1.0);
    [(w * k).round().max(1.0), (h * k).round().max(1.0)]
}

fn is_gif_url(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase()
        .ends_with(".gif")
}

/// A still (`png`, `jpg`) or `gif` rendition from Discord's media proxy, no larger than needed.
/// Any stale `format` is removed first so an existing `format=png` cannot flatten an animation.
/// The proxy crops to the exact box asked for, so the box takes the shape of the original `size`;
/// without one the picture comes at full size.
fn media_preview_url(url: &str, format: &str, size: Option<(u32, u32)>) -> String {
    let url = match url.strip_prefix("https://cdn.discordapp.com/") {
        Some(path) => format!("https://media.discordapp.net/{path}"),
        None => url.to_owned(),
    };
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let format = format!("format={format}");
    let mut params: Vec<&str> = query
        .split('&')
        .filter(|param| {
            !param.is_empty()
                && !matches!(
                    param.split('=').next().unwrap_or(""),
                    "format" | "width" | "height"
                )
        })
        .collect();
    params.push(&format);
    let bounds = size.filter(|(w, h)| *w > 0 && *h > 0).map(|(w, h)| {
        let [w, h] = fit_box(w, h, 800.0, 600.0);
        format!("width={w}&height={h}")
    });
    params.extend(bounds.as_deref());
    format!("{path}?{}", params.join("&"))
}

impl Message {
    /// Minutes since the Unix epoch (UTC) from the ISO timestamp, for grouping.
    pub fn epoch_minutes(&self) -> Option<i64> {
        let t = &self.timestamp;
        let (y, mo, d) = (
            t.get(0..4)?.parse::<i64>().ok()?,
            t.get(5..7)?.parse::<i64>().ok()?,
            t.get(8..10)?.parse::<i64>().ok()?,
        );
        let (h, mi) = (
            t.get(11..13)?.parse::<i64>().ok()?,
            t.get(14..16)?.parse::<i64>().ok()?,
        );
        Some(days_from_civil(y, mo, d) * 1440 + h * 60 + mi)
    }

    /// Whether this message needs its own author header rather than joining `prev`'s group:
    /// a different author, a reply, or more than `gap` minutes since `prev`.
    pub fn starts_group_after(&self, prev: Option<&Message>, gap: i64) -> bool {
        prev.is_none_or(|p| {
            p.author.id != self.author.id
                || self.referenced_message.is_some()
                || self.is_notice()
                || p.is_notice()
                || self.invocation().is_some()
                || self
                    .epoch_minutes()
                    .zip(p.epoch_minutes())
                    .is_some_and(|(a, b)| a - b > gap)
        })
    }

    /// Whether this records an event (a join, a pin, a boost…) rather than being written.
    pub fn is_notice(&self) -> bool {
        // Ordinary messages, replies, the two kinds of command replies, and thread starters.
        !matches!(self.kind, 0 | 19 | 20 | 21 | 23)
    }

    pub fn is_ephemeral(&self) -> bool {
        self.flags & EPHEMERAL != 0
    }

    pub fn is_loading(&self) -> bool {
        self.flags & LOADING != 0
    }

    /// Who ran which command, when this is an application's reply to one.
    pub fn invocation(&self) -> Option<(&User, &str)> {
        let forms = move || {
            [&self.interaction_metadata, &self.interaction]
                .into_iter()
                .filter_map(Option::as_deref)
        };
        Some((
            forms().find_map(|i| i.user.as_ref())?,
            forms().find_map(|i| i.name.as_deref())?,
        ))
    }

    /// The send time in the viewer's local timezone.
    fn local(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        let utc = chrono::DateTime::parse_from_rfc3339(&self.timestamp).ok()?;
        let off = *utc.with_timezone(&chrono::Local).offset();
        Some(utc.with_timezone(&off))
    }

    /// "December 20, 2026" for the date separator, in local time.
    pub fn date_label(&self) -> String {
        self.local()
            .map(|t| crate::i18n::date(&t, "%B %-d, %Y"))
            .unwrap_or_default()
    }

    /// The day in local time, to spot day changes.
    pub fn local_day(&self) -> Option<chrono::NaiveDate> {
        *self.day.0.get_or_init(|| self.local().map(|t| t.date_naive()))
    }

    /// `HH:MM` in local time.
    pub fn clock(&self) -> String {
        self.local()
            .map(|t| t.format("%H:%M").to_string())
            .unwrap_or_default()
    }
}

/// One row of a guild's member list: a group header or a member.
#[derive(Clone, Debug, PartialEq)]
pub enum MemberItem {
    Group { id: String, count: u64 },
    Member { user: User, status: String },
}

impl MemberItem {
    pub fn parse(v: &serde_json::Value) -> Option<Self> {
        if let Some(g) = v.get("group") {
            return Some(Self::Group {
                id: g["id"].as_str()?.to_owned(),
                count: g["count"].as_u64().unwrap_or(0),
            });
        }
        let m = v.get("member")?;
        let mut user: User = serde_json::from_value(m["user"].clone()).ok()?;
        // A server nickname wins over the global name.
        if let Some(nick) = m["nick"].as_str().filter(|n| !n.is_empty()) {
            user.global_name = Some(nick.to_owned());
        }
        let status = m["presence"]["status"]
            .as_str()
            .unwrap_or("offline")
            .to_owned();
        Some(Self::Member { user, status })
    }
}

/// Real group rows come without their size; it is in the update's own `groups`.
pub fn set_group_counts(list: &mut [MemberItem], groups: &serde_json::Value) {
    for item in list {
        if let MemberItem::Group { id, count } = item
            && let Some(n) = groups.as_array().into_iter().flatten().find(|g| g["id"] == id.as_str()).and_then(|g| g["count"].as_u64())
        {
            *count = n;
        }
    }
}

/// Applies GUILD_MEMBER_LIST_UPDATE ops (SYNC/INSERT/UPDATE/DELETE) to a list.
pub fn apply_member_ops(list: &mut Vec<MemberItem>, ops: &[serde_json::Value]) {
    for op in ops {
        match op["op"].as_str() {
            Some("SYNC") => {
                let start = op["range"][0].as_u64().unwrap_or(0) as usize;
                list.truncate(start);
                list.extend(
                    op["items"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(MemberItem::parse),
                );
            }
            Some("INSERT") => {
                let i = op["index"].as_u64().unwrap_or(0) as usize;
                if let Some(item) = MemberItem::parse(&op["item"]) {
                    list.insert(i.min(list.len()), item);
                }
            }
            Some("UPDATE") => {
                let i = op["index"].as_u64().unwrap_or(0) as usize;
                if let (Some(item), true) = (MemberItem::parse(&op["item"]), i < list.len()) {
                    list[i] = item;
                }
            }
            Some("DELETE") => {
                let i = op["index"].as_u64().unwrap_or(0) as usize;
                if i < list.len() {
                    list.remove(i);
                }
            }
            _ => {}
        }
    }
}

/// Unix seconds of an RFC 3339 timestamp.
pub fn epoch_seconds(timestamp: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|t| t.timestamp())
}

/// Snowflakes sort chronologically: by length, then lexically.
/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn snowflake_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_ops_sync_insert_update_delete() {
        let mut l = Vec::new();
        let sync = serde_json::json!([{"op":"SYNC","range":[0,99],"items":[
            {"group":{"id":"online","count":2}},
            {"member":{"user":{"id":"1","username":"ann"},"presence":{"status":"online"}}},
            {"member":{"user":{"id":"2","username":"bob"},"nick":"Bobby","presence":{"status":"idle"}}}]}]);
        apply_member_ops(&mut l, sync.as_array().unwrap());
        assert_eq!(l.len(), 3);
        assert!(
            matches!(&l[2], MemberItem::Member { user, status } if user.display() == "Bobby" && status == "idle")
        );
        let ops = serde_json::json!([
            {"op":"INSERT","index":1,"item":{"member":{"user":{"id":"3","username":"cy"},"presence":{"status":"online"}}}},
            {"op":"DELETE","index":3},
            {"op":"UPDATE","index":0,"item":{"group":{"id":"online","count":9}}}]);
        apply_member_ops(&mut l, ops.as_array().unwrap());
        assert_eq!(l.len(), 3);
        assert!(matches!(&l[0], MemberItem::Group { count: 9, .. }));
        assert!(matches!(&l[1], MemberItem::Member { user, .. } if user.id == "3"));
        set_group_counts(&mut l, &serde_json::json!([{"id": "online", "count": 4}]));
        assert!(matches!(&l[0], MemberItem::Group { count: 4, .. }));
    }

    fn later_same(m: &Message, minutes: i64) -> Message {
        let t = 59 + minutes;
        Message {
            timestamp: format!("2026-12-20T{:02}:{:02}:03.000000+00:00", 5 + t / 60, t % 60),
            ..m.clone()
        }
    }

    #[test]
    fn sidebar_groups_categories_and_hides_collapsed_children() {
        let ch = |id: &str, kind: u8, pos: i32, parent: Option<&str>| Channel {
            id: id.into(),
            kind,
            name: Some(id.into()),
            position: pos,
            parent_id: parent.map(str::to_owned),
            ..Default::default()
        };
        let all = vec![
            ch("voice1", 2, 0, Some("catA")),
            ch("text2", 0, 2, Some("catA")),
            ch("catB", 4, 5, None),
            ch("catA", 4, 1, None),
            ch("text1", 0, 1, Some("catA")),
            ch("loose", 0, 9, None),
            ch("b1", 0, 0, Some("catB")),
        ];
        let ids = |v: Vec<&Channel>| v.into_iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        let none = std::collections::HashSet::new();
        assert_eq!(
            ids(sidebar_order(&all, &none)),
            ["loose", "catA", "text1", "text2", "voice1", "catB", "b1"]
        );
        let hide: std::collections::HashSet<String> = ["catA".to_owned()].into();
        assert_eq!(
            ids(sidebar_order(&all, &hide)),
            ["loose", "catA", "catB", "b1"]
        );
    }

    #[test]
    fn parses_a_message_and_orders_snowflakes() {
        let m: Message = serde_json::from_str(
            r#"{"id":"10","channel_id":"5","content":"hi","author":{"id":"1","username":"a","global_name":"Ann"},
            "timestamp":"2026-12-20T05:59:03.000000+00:00","attachments":[{"filename":"x.png"}],"extra":1}"#,
        )
        .unwrap();
        assert_eq!(m.author.display(), "Ann");
        let local = chrono::DateTime::parse_from_rfc3339(&m.timestamp)
            .unwrap()
            .with_timezone(&chrono::Local);
        assert_eq!(m.clock(), local.format("%H:%M").to_string());
        assert_eq!(m.attachments[0].filename, "x.png");
        assert!(m.starts_group_after(None, 7));
        assert!(!later_same(&m, 3).starts_group_after(Some(&m), 7));
        assert!(later_same(&m, 8).starts_group_after(Some(&m), 7));
        assert_eq!(m.local_day(), Some(local.date_naive()));
        let moved = Message { timestamp: "2020-01-01T12:00:00+00:00".into(), ..m.clone() };
        let moved_local = chrono::DateTime::parse_from_rfc3339(&moved.timestamp).unwrap().with_timezone(&chrono::Local);
        assert_eq!(moved.local_day(), Some(moved_local.date_naive()), "a clone keeps no stale day");
        assert_eq!(m.date_label(), local.format("%B %-d, %Y").to_string());
        let later = Message {
            timestamp: "2026-12-20T06:01:03.000000+00:00".into(),
            ..m.clone()
        };
        assert_eq!(
            later.epoch_minutes().unwrap() - m.epoch_minutes().unwrap(),
            2
        );
        let next_day = Message {
            timestamp: "2026-12-21T05:59:03.000000+00:00".into(),
            ..m.clone()
        };
        assert_eq!(
            next_day.epoch_minutes().unwrap() - m.epoch_minutes().unwrap(),
            1440
        );
        assert_eq!(
            Message {
                timestamp: "1970-01-02T00:00:00.000000+00:00".into(),
                ..m.clone()
            }
            .epoch_minutes(),
            Some(1440)
        );
        let e: Message = serde_json::from_str(r#"{"id":"3","channel_id":"5","author":{"id":"1","username":"a"},"embeds":[{"title":"T","description":"D","color":5814783,"fields":[{"name":"n","value":"v","inline":true}],"image":{"url":"https://example.com/a.png","proxy_url":"https://images-ext-1.discordapp.net/external/x/a.png","width":640,"height":360}}]}"#).unwrap();
        assert_eq!(e.embeds[0].color, Some(5814783));
        assert_eq!(
            e.embeds[0].image_preview_url().as_deref(),
            Some(
                "https://images-ext-1.discordapp.net/external/x/a.png?format=png&width=640&height=360"
            )
        );
        let gif_embed: Embed = serde_json::from_value(serde_json::json!({
            "image": {
                "url": "https://cdn.discordapp.com/attachments/1/2/loop.gif",
                "proxy_url": "https://media.discordapp.net/attachments/1/2/loop.gif?format=png&width=400",
                "width": 400,
                "height": 200
            }
        }))
        .unwrap();
        assert_eq!(
            gif_embed.image_preview_url().as_deref(),
            Some(
                "https://media.discordapp.net/attachments/1/2/loop.gif?format=gif&width=400&height=200"
            )
        );
        assert!(!e.embeds[0].is_empty());
        let e = Emoji {
            id: None,
            name: Some("👍".into()),
            animated: false,
        };
        assert_eq!(e.api_key(), "%F0%9F%91%8D");
        let c = Emoji {
            id: Some("5".into()),
            name: Some("wave".into()),
            animated: false,
        };
        assert_eq!(c.api_key(), "wave:5");
        assert_eq!(c.label(), ":wave:");
        assert!(c.image_url().unwrap().contains("/emojis/5.png"));
        let animated = Emoji {
            id: Some("6".into()),
            name: Some("party".into()),
            animated: true,
        };
        assert!(animated.image_url().unwrap().contains("/emojis/6.gif"));
        let r: Message = serde_json::from_str(r#"{"id":"11","channel_id":"5","content":"re","author":{"id":"2","username":"b"},"referenced_message":{"id":"10","channel_id":"5","content":"orig","author":{"id":"1","username":"a"}}}"#).unwrap();
        assert_eq!(r.referenced_message.unwrap().content, "orig");
        assert!(!m.attachments[0].is_image());
        let a: Attachment = serde_json::from_str(r#"{"filename":"c.png","url":"https://cdn.discordapp.com/attachments/1/2/c.png","content_type":"image/png","width":1600,"height":800}"#).unwrap();
        assert!(a.is_image());
        assert_eq!(a.fit(400.0, 300.0), [400.0, 200.0]);
        assert!(
            a.thumb_url()
                .starts_with("https://media.discordapp.net/attachments/1/2/c.png?")
        );
        let gif = Attachment {
            filename: "loop.gif".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/loop.gif?format=png&ex=3".into(),
            content_type: Some("image/gif".into()),
            width: Some(100),
            height: Some(50),
            ..Default::default()
        };
        assert_eq!(
            gif.thumb_url(),
            "https://media.discordapp.net/attachments/1/2/loop.gif?ex=3&format=gif&width=100&height=50"
        );
        // Tall and wide pictures keep their shape: the proxy crops to the box it is given.
        let sized = |width, height| Attachment { width, height, ..a.clone() }.thumb_url();
        assert!(sized(Some(1080), Some(2400)).ends_with("?format=png&width=270&height=600"));
        assert!(sized(Some(3000), Some(500)).ends_with("?format=png&width=800&height=133"));
        assert!(sized(None, None).ends_with("?format=png"));
        let u: User = serde_json::from_str(r#"{"id":"7","username":"u","avatar":"abc"}"#).unwrap();
        assert_eq!(
            u.avatar_url().unwrap(),
            "https://cdn.discordapp.com/avatars/7/abc.png?size=64"
        );
        let profile: User = serde_json::from_str(
            r#"{"id":"8","username":"b","banner":"a_banner","bio":"hello","accent_color":5814783}"#,
        )
        .unwrap();
        assert_eq!(
            profile.banner_url().unwrap(),
            "https://cdn.discordapp.com/banners/8/a_banner.gif?size=512"
        );
        assert_eq!(profile.bio.as_deref(), Some("hello"));
        assert_eq!(profile.accent_color, Some(5814783));
        let rel: Relationship =
            serde_json::from_str(r#"{"id":"8","type":1,"user":{"id":"8","username":"b"}}"#)
                .unwrap();
        assert_eq!(rel.friend_id(), "8");
        assert_eq!(snowflake_cmp("9", "10"), std::cmp::Ordering::Less);
    }

    #[test]
    fn dm_title_uses_recipients() {
        let c: Channel = serde_json::from_str(
            r#"{"id":"1","type":1,"recipients":[{"id":"2","username":"bob"}]}"#,
        )
        .unwrap();
        assert!(c.is_dm() && c.is_textual());
        assert_eq!(c.title(), "bob");
    }

    #[test]
    fn ready_read_state_fields_are_tolerant_and_accept_aliases() {
        let state: ReadState = serde_json::from_str(
            r#"{"id":"20","last_acked_id":"100","badge_count":2,"ignored":true}"#,
        )
        .unwrap();
        assert_eq!(state.channel_id, "20");
        assert_eq!(state.marker(), Some("100"));
        assert_eq!(state.mention_count, Some(2));
        let partial: ReadState = serde_json::from_str(r#"{"channel_id":"21"}"#).unwrap();
        assert_eq!(partial.marker(), None);
        assert_eq!(partial.mention_count, None);
        let channel: Channel =
            serde_json::from_str(r#"{"id":"22","type":1,"last_message_id":"101"}"#).unwrap();
        assert_eq!(channel.last_message_id.as_deref(), Some("101"));
    }

    #[test]
    fn parses_forum_tags_and_optional_thread_metadata() {
        let forum: Channel = serde_json::from_value(serde_json::json!({
            "id": "30", "type": 15, "name": "help", "available_tags": [
                {"id": "t1", "name": "Question", "moderated": false, "emoji_name": "❓"}
            ]
        }))
        .unwrap();
        assert!(forum.is_forum() && forum.is_textual());
        assert_eq!(forum.available_tags[0].name, "Question");
        let thread: Channel = serde_json::from_value(serde_json::json!({
            "id": "31", "type": 11, "name": "Why is my shader black?", "parent_id": "30",
            "owner_id": "9", "message_count": 4, "member_count": 2,
            "thread_metadata": {}, "applied_tags": ["t1"]
        }))
        .unwrap();
        assert!(thread.is_thread() && thread.is_textual());
        assert_eq!(thread.thread_metadata, Some(ThreadMetadata::default()));
        assert_eq!(thread.owner_id.as_deref(), Some("9"));
        assert_eq!(thread.applied_tags, ["t1"]);
        let malformed: Channel = serde_json::from_value(serde_json::json!({
            "id":"33", "type":11, "name":"defensive", "parent_id":"30", "thread_metadata":"unexpected"
        })).unwrap();
        assert!(malformed.thread_metadata.is_none());
        let empty: ActiveThreadResponse =
            serde_json::from_str(r#"{"threads":[],"members":[]}"#).unwrap();
        assert!(empty.threads.is_empty());
    }
}
