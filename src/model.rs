//! The subset of Discord objects runecord uses. IDs are snowflake strings.

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
}

impl User {
    /// CDN URL of the user's avatar, if they set one.
    pub fn avatar_url(&self) -> Option<String> {
        let hash = self.avatar.as_deref().filter(|h| !h.is_empty())?;
        Some(format!("https://cdn.discordapp.com/avatars/{}/{hash}.png?size=64", self.id))
    }

    pub fn display(&self) -> &str {
        self.global_name.as_deref().filter(|n| !n.is_empty()).unwrap_or(&self.username)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Guild {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Channel {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub recipients: Vec<User>,
}

impl Channel {
    /// Guild text and announcement channels, DMs and group DMs.
    pub fn is_textual(&self) -> bool {
        matches!(self.kind, 0 | 1 | 3 | 5)
    }

    pub fn is_dm(&self) -> bool {
        matches!(self.kind, 1 | 3)
    }

    pub fn title(&self) -> String {
        if let Some(name) = self.name.as_deref().filter(|n| !n.is_empty()) {
            return name.to_owned();
        }
        let names: Vec<&str> = self.recipients.iter().map(User::display).collect();
        if names.is_empty() { "Unknown".into() } else { names.join(", ") }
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
        self.id.as_ref().map(|id| format!("https://cdn.discordapp.com/emojis/{id}.png?size=32"))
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
    pub count: u32,
    #[serde(default)]
    pub me: bool,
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
}

impl Embed {
    /// The main picture's proxied URL and size, if any.
    pub fn image_proxy(&self) -> Option<(&str, Option<u32>, Option<u32>)> {
        let i = self.image.as_ref()?;
        Some((i.proxy_url.as_deref()?, i.width, i.height))
    }

    pub fn thumb_proxy(&self) -> Option<&str> {
        self.thumbnail.as_ref()?.proxy_url.as_deref()
    }

    /// Whether there is anything to draw.
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.description.is_none() && self.fields.is_empty() && self.image.is_none() && self.thumbnail.is_none() && self.author.is_none()
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub channel_id: String,
    #[serde(default)]
    pub content: String,
    pub author: User,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub mentions: Vec<User>,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub embeds: Vec<Embed>,
    /// The message this one replies to, when Discord includes it.
    #[serde(default)]
    pub referenced_message: Option<Box<Message>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Attachment {
    pub filename: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.content_type.as_deref().is_some_and(|t| t.starts_with("image/") && !t.contains("svg"))
            && self.width.is_some()
            && !self.url.is_empty()
    }

    /// Size in points that fits within `max` and keeps the aspect ratio (never upscales).
    pub fn fit(&self, max_w: f32, max_h: f32) -> [f32; 2] {
        let (w, h) = (self.width.unwrap_or(1).max(1) as f32, self.height.unwrap_or(1).max(1) as f32);
        let k = (max_w / w).min(max_h / h).min(1.0);
        [(w * k).round().max(1.0), (h * k).round().max(1.0)]
    }

    /// Discord's media proxy can downscale; this asks for a thumbnail no larger than needed.
    pub fn thumb_url(&self) -> String {
        let sep = if self.url.contains('?') { '&' } else { '?' };
        format!("{}{sep}format=png&width=800&height=600", self.url.replace("cdn.discordapp.com", "media.discordapp.net"))
    }
}

impl Message {
    /// `HH:MM` (UTC) from the ISO timestamp.
    pub fn clock(&self) -> &str {
        self.timestamp.get(11..16).unwrap_or("")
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
            return Some(Self::Group { id: g["id"].as_str()?.to_owned(), count: g["count"].as_u64().unwrap_or(0) });
        }
        let m = v.get("member")?;
        let mut user: User = serde_json::from_value(m["user"].clone()).ok()?;
        // A server nickname wins over the global name.
        if let Some(nick) = m["nick"].as_str().filter(|n| !n.is_empty()) {
            user.global_name = Some(nick.to_owned());
        }
        let status = m["presence"]["status"].as_str().unwrap_or("offline").to_owned();
        Some(Self::Member { user, status })
    }
}

/// Applies GUILD_MEMBER_LIST_UPDATE ops (SYNC/INSERT/UPDATE/DELETE) to a list.
pub fn apply_member_ops(list: &mut Vec<MemberItem>, ops: &[serde_json::Value]) {
    for op in ops {
        match op["op"].as_str() {
            Some("SYNC") => {
                let start = op["range"][0].as_u64().unwrap_or(0) as usize;
                list.truncate(start);
                list.extend(op["items"].as_array().into_iter().flatten().filter_map(MemberItem::parse));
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

/// Snowflakes sort chronologically: by length, then lexically.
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
        assert!(matches!(&l[2], MemberItem::Member { user, status } if user.display() == "Bobby" && status == "idle"));
        let ops = serde_json::json!([
            {"op":"INSERT","index":1,"item":{"member":{"user":{"id":"3","username":"cy"},"presence":{"status":"online"}}}},
            {"op":"DELETE","index":3},
            {"op":"UPDATE","index":0,"item":{"group":{"id":"online","count":9}}}]);
        apply_member_ops(&mut l, ops.as_array().unwrap());
        assert_eq!(l.len(), 3);
        assert!(matches!(&l[0], MemberItem::Group { count: 9, .. }));
        assert!(matches!(&l[1], MemberItem::Member { user, .. } if user.id == "3"));
    }

    

    #[test]
    fn parses_a_message_and_orders_snowflakes() {
        let m: Message = serde_json::from_str(
            r#"{"id":"10","channel_id":"5","content":"hi","author":{"id":"1","username":"a","global_name":"Ann"},
            "timestamp":"2026-12-20T05:59:03.000000+00:00","attachments":[{"filename":"x.png"}],"extra":1}"#,
        )
        .unwrap();
        assert_eq!(m.author.display(), "Ann");
        assert_eq!(m.clock(), "05:59");
        assert_eq!(m.attachments[0].filename, "x.png");
        let e: Message = serde_json::from_str(r#"{"id":"3","channel_id":"5","author":{"id":"1","username":"a"},"embeds":[{"title":"T","description":"D","color":5814783,"fields":[{"name":"n","value":"v","inline":true}],"image":{"url":"https://example.com/a.png","proxy_url":"https://images-ext-1.discordapp.net/external/x/a.png","width":640,"height":360}}]}"#).unwrap();
        assert_eq!(e.embeds[0].color, Some(5814783));
        assert_eq!(e.embeds[0].image_proxy().unwrap().0, "https://images-ext-1.discordapp.net/external/x/a.png");
        assert!(!e.embeds[0].is_empty());
        let e = Emoji { id: None, name: Some("👍".into()), animated: false };
        assert_eq!(e.api_key(), "%F0%9F%91%8D");
        let c = Emoji { id: Some("5".into()), name: Some("wave".into()), animated: false };
        assert_eq!(c.api_key(), "wave:5");
        assert_eq!(c.label(), ":wave:");
        assert!(c.image_url().unwrap().contains("/emojis/5.png"));
        let r: Message = serde_json::from_str(r#"{"id":"11","channel_id":"5","content":"re","author":{"id":"2","username":"b"},"referenced_message":{"id":"10","channel_id":"5","content":"orig","author":{"id":"1","username":"a"}}}"#).unwrap();
        assert_eq!(r.referenced_message.unwrap().content, "orig");
        assert!(!m.attachments[0].is_image());
        let a: Attachment = serde_json::from_str(r#"{"filename":"c.png","url":"https://cdn.discordapp.com/attachments/1/2/c.png","content_type":"image/png","width":1600,"height":800}"#).unwrap();
        assert!(a.is_image());
        assert_eq!(a.fit(400.0, 300.0), [400.0, 200.0]);
        assert!(a.thumb_url().starts_with("https://media.discordapp.net/attachments/1/2/c.png?"));
        let u: User = serde_json::from_str(r#"{"id":"7","username":"u","avatar":"abc"}"#).unwrap();
        assert_eq!(u.avatar_url().unwrap(), "https://cdn.discordapp.com/avatars/7/abc.png?size=64");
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
}
