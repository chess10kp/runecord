//! What the account may do in a server: its roles, our membership and channel overwrites.

use crate::model::{GuildRole, Overwrite};
use serde::Deserialize;
use serde_json::Value;

/// Discord permission bits.
#[allow(dead_code)]
pub mod perm {
    pub const CREATE_INSTANT_INVITE: u64 = 1 << 0;
    pub const KICK_MEMBERS: u64 = 1 << 1;
    pub const BAN_MEMBERS: u64 = 1 << 2;
    pub const ADMINISTRATOR: u64 = 1 << 3;
    pub const MANAGE_CHANNELS: u64 = 1 << 4;
    pub const MANAGE_GUILD: u64 = 1 << 5;
    pub const ADD_REACTIONS: u64 = 1 << 6;
    pub const VIEW_AUDIT_LOG: u64 = 1 << 7;
    pub const STREAM: u64 = 1 << 9;
    pub const VIEW_CHANNEL: u64 = 1 << 10;
    pub const SEND_MESSAGES: u64 = 1 << 11;
    pub const SEND_TTS_MESSAGES: u64 = 1 << 12;
    pub const MANAGE_MESSAGES: u64 = 1 << 13;
    pub const EMBED_LINKS: u64 = 1 << 14;
    pub const ATTACH_FILES: u64 = 1 << 15;
    pub const READ_MESSAGE_HISTORY: u64 = 1 << 16;
    pub const MENTION_EVERYONE: u64 = 1 << 17;
    pub const USE_EXTERNAL_EMOJIS: u64 = 1 << 18;
    pub const CONNECT: u64 = 1 << 20;
    pub const SPEAK: u64 = 1 << 21;
    pub const MUTE_MEMBERS: u64 = 1 << 22;
    pub const DEAFEN_MEMBERS: u64 = 1 << 23;
    pub const MOVE_MEMBERS: u64 = 1 << 24;
    pub const CHANGE_NICKNAME: u64 = 1 << 26;
    pub const MANAGE_NICKNAMES: u64 = 1 << 27;
    pub const MANAGE_ROLES: u64 = 1 << 28;
    pub const MANAGE_WEBHOOKS: u64 = 1 << 29;
    pub const MANAGE_GUILD_EXPRESSIONS: u64 = 1 << 30;
    pub const USE_APPLICATION_COMMANDS: u64 = 1 << 31;
    pub const REQUEST_TO_SPEAK: u64 = 1 << 32;
    pub const MANAGE_EVENTS: u64 = 1 << 33;
    pub const USE_SOUNDBOARD: u64 = 1 << 42;
    pub const USE_EXTERNAL_SOUNDS: u64 = 1 << 45;
    pub const SET_VOICE_CHANNEL_STATUS: u64 = 1 << 48;
    pub const MANAGE_THREADS: u64 = 1 << 34;
    pub const CREATE_PUBLIC_THREADS: u64 = 1 << 35;
    pub const CREATE_PRIVATE_THREADS: u64 = 1 << 36;
    pub const USE_EXTERNAL_STICKERS: u64 = 1 << 37;
    pub const SEND_MESSAGES_IN_THREADS: u64 = 1 << 38;
    pub const MODERATE_MEMBERS: u64 = 1 << 40;
    pub const CREATE_EVENTS: u64 = 1 << 44;
    pub const SEND_VOICE_MESSAGES: u64 = 1 << 46;
    pub const SEND_POLLS: u64 = 1 << 49;
    pub const PIN_MESSAGES: u64 = 1 << 51;
    pub const ALL: u64 = u64::MAX;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuildInfo {
    pub owner_id: Option<String>,
    pub roles: Vec<GuildRole>,
    /// Boost level.
    pub premium_tier: u8,
    /// Whether it sells subscriptions, or did.
    pub subscriptions: bool,
    /// Our role ids.
    pub my_roles: Vec<String>,
    pub my_nick: Option<String>,
    /// When our timeout ends (RFC 3339), if one was set.
    pub timeout_until: Option<String>,
}

impl GuildInfo {
    /// Our server-wide permissions. `guild` is also the id of @everyone.
    pub fn server_permissions(&self, guild: &str, me: &str) -> u64 {
        if self.owner_id.as_deref() == Some(me) {
            return perm::ALL;
        }
        let base = self
            .roles
            .iter()
            .filter(|r| r.id == guild || self.my_roles.contains(&r.id))
            .fold(0, |p, r| p | r.permissions);
        if base & perm::ADMINISTRATOR != 0 {
            perm::ALL
        } else {
            base
        }
    }

    /// Our permissions in a channel with `overwrites`, at `now` (Unix seconds).
    pub fn permissions(&self, guild: &str, me: &str, overwrites: &[Overwrite], now: i64) -> u64 {
        let base = self.server_permissions(guild, me);
        if base == perm::ALL {
            return base;
        }
        let mut p = base;
        if let Some(o) = overwrites.iter().find(|o| o.id == guild) {
            p = p & !o.deny | o.allow;
        }
        let (allow, deny) = overwrites
            .iter()
            .filter(|o| o.kind == 0 && o.id != guild && self.my_roles.contains(&o.id))
            .fold((0, 0), |(a, d), o| (a | o.allow, d | o.deny));
        p = p & !deny | allow;
        if let Some(o) = overwrites.iter().find(|o| o.kind == 1 && o.id == me) {
            p = p & !o.deny | o.allow;
        }
        if p & perm::VIEW_CHANNEL == 0 {
            return 0;
        }
        if self.timed_out(now) {
            p &= perm::VIEW_CHANNEL | perm::READ_MESSAGE_HISTORY;
        }
        if p & perm::SEND_MESSAGES == 0 {
            p &= !(perm::MENTION_EVERYONE
                | perm::SEND_TTS_MESSAGES
                | perm::ATTACH_FILES
                | perm::EMBED_LINKS);
        }
        p
    }

    pub fn timed_out(&self, now: i64) -> bool {
        self.timeout_until
            .as_deref()
            .and_then(crate::model::epoch_seconds)
            .is_some_and(|until| until > now)
    }
}

/// Changes to what we know about servers.
#[derive(Clone, Debug, PartialEq)]
pub enum GuildUpdate {
    /// From READY: every server.
    Ready(Vec<(String, GuildInfo)>),
    /// A server we joined, or one that came back.
    Joined {
        guild: String,
        info: GuildInfo,
    },
    RoleUpsert {
        guild: String,
        role: GuildRole,
    },
    RoleDelete {
        guild: String,
        role: String,
    },
    /// Our own membership changed.
    Me {
        guild: String,
        roles: Vec<String>,
        nick: Option<String>,
        timeout_until: Option<String>,
    },
    Changed {
        guild: String,
        owner_id: String,
        premium_tier: u8,
        subscriptions: bool,
    },
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn role_ids(member: &Value) -> Vec<String> {
    member["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(text)
        .collect()
}

fn own_member<'a>(list: &'a Value, me: &str) -> Option<&'a Value> {
    list.as_array()?
        .iter()
        .find(|m| m["user_id"] == me || m["user"]["id"] == me)
}

fn owner(guild: &Value) -> Option<String> {
    text(&guild["properties"]["owner_id"]).or_else(|| text(&guild["owner_id"]))
}

fn premium_tier(guild: &Value) -> u8 {
    let tier = guild["properties"]["premium_tier"].as_u64().or_else(|| guild["premium_tier"].as_u64());
    tier.map_or(0, |t| t.min(3) as u8)
}

fn subscriptions(guild: &Value) -> bool {
    let features = guild["properties"]["features"].as_array().or_else(|| guild["features"].as_array());
    features.into_iter().flatten().filter_map(Value::as_str).any(|f| f.starts_with("ROLE_SUBSCRIPTIONS_") || f.starts_with("CREATOR_MONETIZABLE"))
}

fn guild_info(guild: &Value, member: Option<&Value>) -> GuildInfo {
    GuildInfo {
        owner_id: owner(guild),
        premium_tier: premium_tier(guild),
        subscriptions: subscriptions(guild),
        roles: guild["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| GuildRole::deserialize(r).ok())
            .collect(),
        my_roles: member.map(role_ids).unwrap_or_default(),
        my_nick: member.and_then(|m| text(&m["nick"])),
        timeout_until: member.and_then(|m| text(&m["communication_disabled_until"])),
    }
}

/// READY's servers. Our member is in `merged_members` (parallel to `guilds`), or among the
/// server's own `members`.
pub fn parse_ready(data: &Value) -> Vec<(String, GuildInfo)> {
    let me = data["user"]["id"].as_str().unwrap_or_default();
    let merged = data["merged_members"].as_array();
    data["guilds"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, g)| {
            let id = text(&g["id"])?;
            let mine = merged
                .and_then(|m| m.get(i))
                .and_then(|list| own_member(list, me))
                .or_else(|| own_member(&g["members"], me));
            Some((id, guild_info(g, mine)))
        })
        .collect()
}

/// Role, membership and server dispatches; `me` is our user id.
pub fn parse_dispatch(kind: &str, data: &Value, me: &str) -> Option<GuildUpdate> {
    Some(match kind {
        "GUILD_CREATE" => GuildUpdate::Joined {
            guild: text(&data["id"])?,
            info: guild_info(data, own_member(&data["members"], me)),
        },
        "GUILD_UPDATE" => GuildUpdate::Changed {
            guild: text(&data["id"])?,
            owner_id: owner(data)?,
            premium_tier: premium_tier(data),
            subscriptions: subscriptions(data),
        },
        "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => GuildUpdate::RoleUpsert {
            guild: text(&data["guild_id"])?,
            role: GuildRole::deserialize(&data["role"]).ok()?,
        },
        "GUILD_ROLE_DELETE" => GuildUpdate::RoleDelete {
            guild: text(&data["guild_id"])?,
            role: text(&data["role_id"])?,
        },
        "GUILD_MEMBER_UPDATE" if data["user"]["id"] == me => GuildUpdate::Me {
            guild: text(&data["guild_id"])?,
            roles: role_ids(data),
            nick: text(&data["nick"]),
            timeout_until: text(&data["communication_disabled_until"]),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn role(id: &str, permissions: u64) -> GuildRole {
        GuildRole {
            id: id.into(),
            permissions,
            ..GuildRole::default()
        }
    }

    fn overwrite(id: &str, kind: u8, allow: u64, deny: u64) -> Overwrite {
        Overwrite {
            id: id.into(),
            kind,
            allow,
            deny,
        }
    }

    #[test]
    fn channel_permissions_follow_overwrite_order() {
        use perm::{ATTACH_FILES, SEND_MESSAGES, VIEW_CHANNEL};
        let everyone = VIEW_CHANNEL | SEND_MESSAGES | ATTACH_FILES;
        let info = GuildInfo {
            roles: vec![role("g", everyone), role("mod", perm::MANAGE_MESSAGES)],
            my_roles: vec!["mod".into()],
            ..GuildInfo::default()
        };
        // @everyone can't post here, moderators can, but this moderator was muted.
        let overwrites = [
            overwrite("g", 0, 0, SEND_MESSAGES),
            overwrite("mod", 0, SEND_MESSAGES, 0),
        ];
        assert_ne!(info.permissions("g", "me", &overwrites, 0) & SEND_MESSAGES, 0);
        let muted = [overwrites[0].clone(), overwrites[1].clone(), overwrite("me", 1, 0, SEND_MESSAGES)];
        let p = info.permissions("g", "me", &muted, 0);
        assert_eq!(p & (SEND_MESSAGES | ATTACH_FILES), 0, "no posting means no files either");
        assert_ne!(p & VIEW_CHANNEL, 0);
        // A hidden channel grants nothing.
        let hidden = [overwrite("g", 0, 0, VIEW_CHANNEL)];
        assert_eq!(info.permissions("g", "me", &hidden, 0), 0);
    }

    #[test]
    fn owners_and_administrators_ignore_overwrites_and_timeouts_only_allow_reading() {
        let deny = [overwrite("g", 0, 0, perm::VIEW_CHANNEL)];
        let mut info = GuildInfo {
            owner_id: Some("me".into()),
            roles: vec![role("g", perm::VIEW_CHANNEL | perm::SEND_MESSAGES)],
            ..GuildInfo::default()
        };
        assert_eq!(info.permissions("g", "me", &deny, 0), perm::ALL);
        info.owner_id = None;
        info.timeout_until = Some("2030-01-01T00:00:00+00:00".into());
        assert_eq!(info.permissions("g", "me", &[], 0), perm::VIEW_CHANNEL);
        assert_ne!(info.permissions("g", "me", &[], i64::MAX) & perm::SEND_MESSAGES, 0);
    }

    #[test]
    fn ready_reads_roles_and_our_merged_member() {
        let ready = json!({
            "user": {"id": "1"},
            "guilds": [{
                "id": "10",
                "properties": {"owner_id": "2"},
                "roles": [{"id": "10", "permissions": "1024"}, {"id": "11", "permissions": "8192", "color": 255}],
            }],
            "merged_members": [[{"user_id": "1", "roles": ["11"], "nick": "Me"}]],
        });
        let [(id, info)] = &parse_ready(&ready)[..] else {
            panic!("one server")
        };
        assert_eq!((id.as_str(), info.owner_id.as_deref()), ("10", Some("2")));
        assert_eq!(info.my_roles, ["11"]);
        assert_eq!(info.my_nick.as_deref(), Some("Me"));
        assert_eq!(info.server_permissions("10", "1"), perm::VIEW_CHANNEL | perm::MANAGE_MESSAGES);
    }
}
