//! The subset of Discord objects runecord uses. IDs are snowflake strings.

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
}

impl User {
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

#[derive(Clone, Debug, Deserialize, PartialEq)]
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
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Attachment {
    pub filename: String,
}

impl Message {
    /// Message text, with attachment names appended so image-only messages are not blank.
    pub fn body(&self) -> String {
        let mut out = self.content.clone();
        for a in &self.attachments {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[attachment: {}]", a.filename));
        }
        out
    }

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
        assert_eq!(m.body(), "hi\n[attachment: x.png]");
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
