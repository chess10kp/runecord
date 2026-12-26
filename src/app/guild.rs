//! Servers' roles and what they let us do.

use super::*;

impl State {
    pub(super) fn apply_guild_update(&mut self, update: GuildUpdate) {
        match update {
            GuildUpdate::Ready(guilds) => self.guild_info = guilds.into_iter().collect(),
            GuildUpdate::Joined { guild, info } => {
                self.guild_info.insert(guild, info);
            }
            GuildUpdate::RoleUpsert { guild, role } => {
                let roles = &mut self.guild_info.entry(guild).or_default().roles;
                match roles.iter_mut().find(|r| r.id == role.id) {
                    Some(known) => *known = role,
                    None => roles.push(role),
                }
            }
            GuildUpdate::RoleDelete { guild, role } => {
                if let Some(info) = self.guild_info.get_mut(&guild) {
                    info.roles.retain(|r| r.id != role);
                    info.my_roles.retain(|r| *r != role);
                }
            }
            GuildUpdate::Me {
                guild,
                roles,
                nick,
                timeout_until,
            } => {
                let info = self.guild_info.entry(guild).or_default();
                info.my_roles = roles;
                info.my_nick = nick;
                info.timeout_until = timeout_until;
            }
            GuildUpdate::Changed { guild, owner_id, premium_tier } => {
                let info = self.guild_info.entry(guild).or_default();
                info.owner_id = Some(owner_id);
                info.premium_tier = premium_tier;
            }
        }
    }

    /// The server a listed channel or thread belongs to.
    pub fn channel_guild(&self, channel: &str) -> Option<&str> {
        let listed = |id: &str| {
            self.channels
                .iter()
                .find(|(_, list)| list.iter().any(|c| c.id == id))
                .map(|(guild, _)| guild.as_str())
        };
        listed(channel).or_else(|| listed(self.channel(channel)?.parent_id.as_deref()?))
    }

    /// Our permissions in a channel or thread. In a thread, `SEND_MESSAGES` answers for
    /// posting in it. Everything in DMs, and where roles haven't arrived (Discord still
    /// enforces them).
    pub fn permissions(&self, channel: &str) -> u64 {
        let (Some(me), Some(c)) = (self.me.as_ref(), self.channel(channel)) else {
            return perm::ALL;
        };
        let Some(guild) = self.channel_guild(channel) else {
            return perm::ALL;
        };
        let Some(info) = self.guild_info.get(guild).filter(|g| !g.roles.is_empty()) else {
            return perm::ALL;
        };
        let parent = c
            .is_thread()
            .then(|| c.parent_id.as_deref().and_then(|p| self.channel(p)))
            .flatten();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let overwrites = &parent.unwrap_or(c).permission_overwrites;
        let p = info.permissions(guild, &me.id, overwrites, now);
        if !c.is_thread() || p == perm::ALL {
            return p;
        }
        let post = if p & perm::SEND_MESSAGES_IN_THREADS != 0 {
            perm::SEND_MESSAGES
        } else {
            0
        };
        p & !perm::SEND_MESSAGES | post
    }

    /// Whether we have every permission in `bits` in `channel`.
    pub fn can(&self, channel: &str, bits: u64) -> bool {
        self.permissions(channel) & bits == bits
    }

    /// Our server-wide permissions; everything where roles haven't arrived.
    pub fn server_permissions(&self, guild: &str) -> u64 {
        match (self.me.as_ref(), self.guild_info.get(guild)) {
            (Some(me), Some(info)) if !info.roles.is_empty() => info.server_permissions(guild, &me.id),
            _ => perm::ALL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{GuildRole, Overwrite};

    #[test]
    fn threads_post_by_their_parent_overwrites_and_live_role_changes_apply() {
        let role = |permissions| GuildRole {
            id: "g".into(),
            permissions,
            ..GuildRole::default()
        };
        let mut s = State {
            me: Some(User {
                id: "me".into(),
                ..User::default()
            }),
            ..State::default()
        };
        s.channels.insert(
            "g".into(),
            vec![Channel {
                id: "c".into(),
                permission_overwrites: vec![Overwrite {
                    id: "g".into(),
                    deny: perm::SEND_MESSAGES,
                    ..Overwrite::default()
                }],
                ..Channel::default()
            }],
        );
        s.threads.insert(
            "c".into(),
            vec![Channel {
                id: "t".into(),
                kind: 11,
                parent_id: Some("c".into()),
                ..Channel::default()
            }],
        );
        assert!(s.can("c", perm::SEND_MESSAGES), "unknown roles don't block");
        s.apply_guild_update(GuildUpdate::RoleUpsert {
            guild: "g".into(),
            role: role(perm::VIEW_CHANNEL | perm::SEND_MESSAGES),
        });
        assert!(!s.can("c", perm::SEND_MESSAGES));
        assert!(!s.can("t", perm::SEND_MESSAGES));
        s.apply_guild_update(GuildUpdate::RoleUpsert {
            guild: "g".into(),
            role: role(perm::VIEW_CHANNEL | perm::SEND_MESSAGES_IN_THREADS),
        });
        assert!(s.can("t", perm::SEND_MESSAGES));
    }
}
