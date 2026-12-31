//! Server, message and reaction changes made elsewhere, applied as they happen.

use super::*;

fn list<T: serde::de::DeserializeOwned>(v: &Value) -> Vec<T> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| serde_json::from_value(x.clone()).ok())
        .collect()
}

impl State {
    pub(super) fn live_dispatch(&mut self, kind: &str, data: &Value, tx: &mut Tx) -> bool {
        let id = data["id"].as_str().unwrap_or_default().to_owned();
        let guild = data["guild_id"].as_str().unwrap_or_default().to_owned();
        let channel = data["channel_id"].as_str().unwrap_or_default().to_owned();
        match kind {
            "GUILD_CREATE" if data["unavailable"] != true && !id.is_empty() => {
                self.server_arrived(&id, data, tx)
            }
            "GUILD_UPDATE" => {
                // User sessions get these under `properties`, others at the top.
                let p = if data["properties"].is_object() { &data["properties"] } else { data };
                let Some(g) = self.guilds.iter_mut().find(|g| g.id == id) else { return false };
                if let Some(name) = p["name"].as_str() {
                    g.name = name.to_owned();
                }
                if p.get("icon").is_some() {
                    g.icon = p["icon"].as_str().map(str::to_owned);
                }
            }
            // An outage also sends this, marked unavailable; the server comes back by itself.
            "GUILD_DELETE" if data["unavailable"] != true => self.server_gone(&id, tx),
            "GUILD_EMOJIS_UPDATE" => {
                self.guild_emojis.insert(guild, list(&data["emojis"]));
            }
            "MESSAGE_DELETE_BULK" => {
                for id in list::<String>(&data["ids"]) {
                    self.remove_message(&channel, &id);
                }
            }
            "MESSAGE_REACTION_REMOVE_ALL" | "MESSAGE_REACTION_REMOVE_EMOJI" => {
                let message = data["message_id"].as_str().unwrap_or_default();
                let gone: Option<Emoji> = serde_json::from_value(data["emoji"].clone()).ok();
                let updated = self.messages.update(&channel, message, |m| match gone.filter(|_| kind.ends_with("EMOJI")) {
                    Some(e) => m.reactions.retain(|r| if e.id.is_some() { r.emoji.id != e.id } else { r.emoji.name != e.name }),
                    None => m.reactions.clear(),
                });
                if updated.is_none() {
                    return false;
                }
            }
            "USER_UPDATE" => self.note_me(data),
            "GUILD_MEMBER_UPDATE" => {
                let Ok(user) = serde_json::from_value::<User>(data["user"].clone()) else { return false };
                let nick = data["nick"].as_str().filter(|n| !n.is_empty());
                for item in self.members.get_mut(&guild).into_iter().flatten() {
                    if let MemberItem::Member { user: known, .. } = item
                        && known.id == user.id
                    {
                        *known = User {
                            global_name: nick.map(str::to_owned).or_else(|| user.global_name.clone()),
                            ..user.clone()
                        };
                    }
                }
            }
            // Roles are taken in by `apply_guild_update`; names and colours change with them.
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" | "GUILD_ROLE_DELETE" => {}
            _ => return false,
        }
        true
    }

    fn server_arrived(&mut self, id: &str, data: &Value, tx: &mut Tx) {
        let p = if data["properties"].is_object() { &data["properties"] } else { data };
        let guild = Guild {
            id: id.to_owned(),
            name: p["name"].as_str().unwrap_or_default().to_owned(),
            icon: p["icon"].as_str().map(str::to_owned),
        };
        match self.guilds.iter_mut().find(|g| g.id == id) {
            Some(known) => *known = guild,
            None => self.guilds.push(guild),
        }
        folders::arrange(&mut self.guilds, &self.guild_folders);
        if data["channels"].is_array() {
            let channels: Vec<Channel> = list(&data["channels"]);
            self.observe_channels(&channels);
            self.channels.replace(id, channels);
        }
        for thread in list::<Channel>(&data["threads"]) {
            self.thread_tools.upsert(thread);
        }
        if data["emojis"].is_array() {
            self.guild_emojis.insert(id.to_owned(), list(&data["emojis"]));
        }
        if self.servers.awaited.as_deref() == Some(id) {
            self.servers.awaited = None;
            self.visit_guild(id, tx);
            self.start_onboarding(id, false);
        }
    }

    fn server_gone(&mut self, id: &str, tx: &mut Tx) {
        let Some(at) = self.guilds.iter().position(|g| g.id == id) else { return };
        let name = self.guilds.remove(at).name;
        if let Err(e) = self.navigation.forget_guild(id) {
            self.notice = Some(tf!("Could not save history: {e}", e = e));
        }
        for channel in self.guild_channel_ids(id) {
            self.forget_channel(&channel);
            self.messages.remove(&channel);
            self.thread_tools.forget_active(&channel);
        }
        self.channels.remove(id);
        self.members.remove(id);
        self.guild_info.remove(id);
        self.guild_emojis.remove(id);
        self.servers.pending.remove(id);
        if self.guild.as_deref() == Some(id) {
            self.visit_guild(DMS, tx);
            self.toast(tf!("You're no longer in {name}", name = name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn open_palette_follows_gateway_renames_without_another_keystroke() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.open_switcher(&mut tx);
        s.switcher.as_mut().unwrap().query.text = "*renamed".into();
        assert!(s.switcher_entries().is_empty());
        s.apply_dispatch("GUILD_UPDATE", &json!({"id": "100", "name": "Renamed"}), &mut tx);
        assert_eq!(s.switcher_entries()[0].label, "Renamed");
    }

    /// Every event of a server's life, through the same path as the gateway's.
    #[test]
    fn each_live_event_changes_what_is_shown() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let mut send = |s: &mut State, kind: &str, data: Value| {
            s.apply(Event::Dispatch { kind: kind.into(), data }, &mut tx);
        };
        send(&mut s, "GUILD_CREATE", json!({"id": "900", "properties": {"name": "New", "icon": "i"},
            "channels": [{"id": "901", "type": 0, "name": "lobby"}], "emojis": [{"id": "5", "name": "wave"}]}));
        assert!(s.guilds.iter().any(|g| g.id == "900" && g.name == "New"));
        assert_eq!(s.channels.get("900").unwrap()[0].title(), "lobby");
        assert_eq!(s.guild_emojis["900"].len(), 1);
        send(&mut s, "GUILD_UPDATE", json!({"id": "900", "name": "Renamed", "icon": null}));
        assert!(s.guilds.iter().any(|g| g.name == "Renamed" && g.icon.is_none()));
        send(&mut s, "GUILD_EMOJIS_UPDATE", json!({"guild_id": "900", "emojis": []}));
        assert!(s.guild_emojis["900"].is_empty());
        send(&mut s, "GUILD_DELETE", json!({"id": "900", "unavailable": true}));
        assert!(s.channels.get("900").is_some(), "an outage keeps the server");
        s.guild = Some("900".into());
        send(&mut s, "GUILD_DELETE", json!({"id": "900"}));
        assert!(!s.guilds.iter().any(|g| g.id == "900") && s.channels.get("900").is_none());
        assert_eq!(s.guild.as_deref(), Some(DMS));

        let ids: Vec<String> = s.messages["20"].iter().take(2).map(|m| m.id.clone()).collect();
        let left = s.messages["20"].len() - 2;
        send(&mut s, "MESSAGE_DELETE_BULK", json!({"channel_id": "20", "guild_id": "100", "ids": ids}));
        assert_eq!(s.messages["20"].len(), left);

        let id = s.messages["20"][0].id.clone();
        let reaction = |name: &str| Reaction { emoji: Emoji { name: Some(name.into()), ..Default::default() }, count: 2, ..Default::default() };
        s.messages.update("20", &id, |m| m.reactions = vec![reaction("a"), reaction("b"), reaction("c")]);
        send(&mut s, "MESSAGE_REACTION_REMOVE_EMOJI", json!({"channel_id": "20", "message_id": id, "emoji": {"id": null, "name": "b"}}));
        assert_eq!(s.messages["20"][0].reactions.len(), 2);
        send(&mut s, "MESSAGE_REACTION_REMOVE_ALL", json!({"channel_id": "20", "message_id": id}));
        assert!(s.messages["20"][0].reactions.is_empty());

        let me = s.me.clone().unwrap();
        send(&mut s, "USER_UPDATE", json!({"id": me.id, "username": "ann", "global_name": "Annie"}));
        assert_eq!(s.me.as_ref().unwrap().display(), "Annie");

        let someone = s.members["100"].iter().find_map(|i| match i {
            MemberItem::Member { user, .. } => Some(user.id.clone()),
            _ => None,
        }).unwrap();
        send(&mut s, "GUILD_MEMBER_UPDATE", json!({"guild_id": "100", "user": {"id": someone, "username": "x"}, "nick": "Nicky", "roles": ["5"]}));
        assert!(s.members["100"].iter().any(|i| matches!(i, MemberItem::Member { user, .. } if user.display() == "Nicky")));
        assert_eq!(s.member("100", &someone).unwrap().roles, ["5"]);
        let role = |color: u32| json!({"guild_id": "100", "role": {"id": "5", "name": "Red", "color": color, "position": 1}});
        for (kind, data, want) in [
            ("GUILD_ROLE_CREATE", role(0xff0000), Some(rgb(0xff0000))),
            ("GUILD_ROLE_UPDATE", role(0x00ff00), Some(rgb(0x00ff00))),
            ("GUILD_ROLE_DELETE", json!({"guild_id": "100", "role_id": "5"}), None),
        ] {
            // Roles reach the app as typed updates.
            let update = crate::guild::parse_dispatch(kind, &data, &me.id).unwrap();
            s.apply_guild_update(update);
            assert_eq!(s.role_color("100", &someone), want, "{kind}");
        }
    }
}
