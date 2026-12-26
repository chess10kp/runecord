//! Who people are in each server: nickname, avatar and role colour.

use super::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Member {
    pub nick: Option<String>,
    pub avatar: Option<String>,
    pub roles: Vec<String>,
    /// When a timeout ends, as RFC 3339.
    pub timeout: Option<String>,
}

fn parse(v: &Value) -> Member {
    let string = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    Member {
        nick: string("nick"),
        avatar: string("avatar"),
        roles: v["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str().map(str::to_owned))
            .collect(),
        timeout: string("communication_disabled_until"),
    }
}

impl State {
    fn note_member(&mut self, guild: &str, user: &str, v: &Value) {
        // Some events carry a member without its fields; they change nothing.
        if v.is_object() && (v.get("roles").is_some() || v.get("nick").is_some()) {
            self.people.members.entry(guild.to_owned()).or_default().insert(user.to_owned(), parse(v));
        }
    }

    pub(super) fn identity_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let guild = data["guild_id"].as_str();
        match (kind, guild) {
            ("READY" | "READY_SUPPLEMENTAL", _) => {
                let guilds = data["guilds"].as_array().into_iter().flatten();
                let lists = data["merged_members"].as_array().into_iter().flatten();
                for (g, list) in guilds.zip(lists) {
                    for m in list.as_array().into_iter().flatten() {
                        let user = m["user_id"].as_str().or_else(|| m["user"]["id"].as_str());
                        if let (Some(g), Some(u)) = (g["id"].as_str(), user) {
                            self.note_member(g, u, m);
                        }
                    }
                }
                true
            }
            ("MESSAGE_CREATE" | "MESSAGE_UPDATE", Some(g)) => {
                if let Some(author) = data["author"]["id"].as_str() {
                    self.note_member(g, author, &data["member"]);
                }
                for u in data["mentions"].as_array().into_iter().flatten() {
                    if let Some(id) = u["id"].as_str() {
                        self.note_member(g, id, &u["member"]);
                    }
                }
                true
            }
            ("GUILD_MEMBER_ADD" | "GUILD_MEMBER_UPDATE" | "TYPING_START", Some(g)) => {
                let m = if kind == "TYPING_START" { &data["member"] } else { data };
                if let Some(u) = m["user"]["id"].as_str() {
                    self.note_member(g, u, m);
                }
                true
            }
            ("GUILD_MEMBERS_CHUNK", Some(g)) => {
                for m in data["members"].as_array().into_iter().flatten() {
                    if let Some(u) = m["user"]["id"].as_str() {
                        self.note_member(g, u, m);
                    }
                }
                true
            }
            ("GUILD_MEMBER_LIST_UPDATE", Some(g)) => {
                for op in data["ops"].as_array().into_iter().flatten() {
                    let items = op["items"].as_array().into_iter().flatten();
                    for item in items.chain(op.get("item")) {
                        let m = &item["member"];
                        if let Some(u) = m["user"]["id"].as_str() {
                            self.note_member(g, u, m);
                        }
                    }
                }
                true
            }
            ("GUILD_MEMBER_REMOVE", Some(g)) => {
                if let (Some(list), Some(u)) = (self.people.members.get_mut(g), data["user"]["id"].as_str()) {
                    list.remove(u);
                }
                true
            }
            _ => false,
        }
    }

    pub(in crate::app) fn member(&self, guild: &str, user: &str) -> Option<&Member> {
        self.people.members.get(guild)?.get(user)
    }

    pub(in crate::app) fn member_mut(&mut self, guild: &str, user: &str) -> &mut Member {
        self.people.members.entry(guild.to_owned()).or_default().entry(user.to_owned()).or_default()
    }

    /// The open channel's server.
    fn here(&self) -> Option<&str> {
        self.channel.as_deref().and_then(|c| self.channel_guild(c))
    }

    /// The person's name in the open server.
    pub(in crate::app) fn name_here<'a>(&'a self, u: &'a User) -> &'a str {
        let nick = self.here().and_then(|g| self.member(g, &u.id)?.nick.as_deref());
        let friend = || {
            let r = self.friends.iter().find(|r| r.friend_id() == u.id)?;
            r.nickname.as_deref().filter(|n| !n.is_empty() && self.here().is_none())
        };
        nick.or_else(friend).unwrap_or_else(|| u.display())
    }

    /// The colour of the person's highest coloured role in a server.
    pub(in crate::app) fn role_color(&self, guild: &str, user: &str) -> Option<Color> {
        let member = self.member(guild, user)?;
        let roles = &self.guild_info.get(guild)?.roles;
        roles
            .iter()
            .filter(|r| r.color != 0 && member.roles.contains(&r.id))
            .max_by_key(|r| r.position)
            .map(|r| rgb(r.color))
    }

    /// The icon of the person's highest role that has one.
    pub(in crate::app) fn role_mark(&self, user: &str, p: &Pal) -> Option<El> {
        let guild = self.here()?;
        let member = self.member(guild, user)?;
        let roles = self.guild_info.get(guild)?.roles.iter().filter(|r| member.roles.contains(&r.id));
        let role = roles.filter(|r| r.icon.is_some() || r.unicode_emoji.is_some()).max_by_key(|r| r.position)?;
        let frame = el().label(role.name.clone()).help(role.name.clone());
        if let Some(emoji) = &role.unicode_emoji {
            return Some(frame.child(text(emoji.clone()).font(style(14.0, 500.0)).color(p.text)));
        }
        let url = role.icon_url()?;
        let frame = frame.size(sc(18.0), sc(18.0)).key(format!("role-icon-{user}"));
        let frame = match self.images.get(&url) {
            Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => frame,
        };
        Some(composing::emoji::wanting(frame, url))
    }

    pub(in crate::app) fn color_here(&self, user: &str) -> Option<Color> {
        self.role_color(self.here()?, user)
    }

    pub(in crate::app) fn avatar_url_here(&self, u: &User) -> Option<String> {
        let own = self.here().and_then(|g| Some((g, self.member(g, &u.id)?.avatar.as_deref()?)));
        match own {
            Some((g, hash)) => Some(format!(
                "https://cdn.discordapp.com/guilds/{g}/users/{}/avatars/{hash}.png?size=64",
                u.id
            )),
            None => u.avatar_url(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn a_member_has_their_server_name_avatar_and_top_colour() {
        let (mut s, _rx) = testing::state();
        let mut info = GuildInfo::default();
        for (id, color, position) in [("5", 0xff0000, 1), ("6", 0x00ff00, 3), ("7", 0, 9)] {
            info.roles.push(serde_json::from_value(json!({"id": id, "color": color, "position": position})).unwrap());
        }
        s.guild_info.insert("100".into(), info);
        let bob = User { id: "9".into(), username: "bob".into(), ..Default::default() };
        let m = json!({"guild_id": "100", "author": {"id": "9"},
            "member": {"nick": "Bobby", "avatar": "abc", "roles": ["5", "6", "7"]}});
        s.identity_dispatch("MESSAGE_CREATE", &m);
        assert_eq!(s.name_here(&bob), "Bobby");
        assert_eq!(s.color_here("9"), Some(rgb(0x00ff00)));
        assert!(s.avatar_url_here(&bob).unwrap().contains("/guilds/100/users/9/avatars/abc"));
        let gone = json!({"guild_id": "100", "user": {"id": "9"}, "nick": null, "roles": []});
        s.identity_dispatch("GUILD_MEMBER_UPDATE", &gone);
        assert_eq!((s.name_here(&bob), s.color_here("9")), ("bob", None));
    }
}
