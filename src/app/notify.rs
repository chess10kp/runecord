//! Read-state sync, mention badges, notification settings and the tray.

pub(super) mod settings;
pub mod tray;

use super::menu::MenuItem;
use super::*;
use serde_json::Value;

#[derive(Default)]
pub struct Notify {
    /// By server id, or `@me` for DMs.
    pub(super) settings: HashMap<String, settings::Settings>,
    /// Servers whose default is "only mentions".
    pub(super) quiet_servers: HashSet<String>,
    migrated: bool,
    title: String,
    pub(super) tray: tray::State,
}

impl State {
    /// How many unread mentions a channel has; every message counts in a DM.
    pub(super) fn badge(&self, channel: &str) -> u64 {
        if self.channel.as_deref() == Some(channel) && self.manual_unread.as_deref() != Some(channel) {
            return 0;
        }
        self.mention_counts.get(channel).copied().unwrap_or(0)
    }

    pub(super) fn channel_badge(&self, c: &Channel) -> u64 {
        let threads = self.threads.get(&c.id).into_iter().flatten().map(|t| self.badge(&t.id));
        self.badge(&c.id) + threads.sum::<u64>()
    }

    pub(super) fn guild_badge(&self, guild: &str) -> u64 {
        let list = self.channels.get(guild).into_iter().flatten();
        list.filter(|c| self.mention_counts.contains_key(&c.id) || self.threads.contains_key(&c.id))
            .filter(|c| self.visible(c))
            .map(|c| self.channel_badge(c))
            .sum()
    }

    pub(super) fn dms_badge(&self) -> u64 {
        self.dms.iter().filter(|c| !self.is_muted(&c.id)).map(|c| self.badge(&c.id)).sum()
    }

    pub(super) fn total_badge(&self) -> u64 {
        self.dms_badge() + self.guilds.iter().map(|g| self.guild_badge(&g.id)).sum::<u64>()
    }

    /// A message became unread: counts it if it's for us.
    pub(super) fn count_mention(&mut self, m: &Message) {
        if self.mentions_me(m) || self.is_dm_message(m) && !self.is_muted(&m.channel_id) {
            *self.mention_counts.entry(m.channel_id.clone()).or_default() += 1;
        }
    }

    /// Another of our sessions (or this one) read a channel, or marked it unread.
    fn apply_ack(&mut self, data: &Value) -> bool {
        let (Some(channel), Some(message)) = (data["channel_id"].as_str(), data["message_id"].as_str()) else {
            return false;
        };
        let manual = data["manual"] == true;
        let newest = self
            .latest_message_ids
            .get(channel)
            .is_none_or(|latest| !snowflake_cmp(latest, message).is_gt());
        if manual {
            self.read_markers.insert(channel.to_owned(), message.to_owned());
            let count = data["mention_count"].as_u64().unwrap_or(0);
            self.mention_counts.insert(channel.to_owned(), count);
            // Reading it here again would undo what was asked for there.
            if self.channel.as_deref() == Some(channel) {
                self.manual_unread = Some(channel.to_owned());
                self.unread_from = Some(message.to_owned());
            }
        } else {
            let ours = self.read_markers.entry(channel.to_owned()).or_default();
            if !ours.is_empty() && snowflake_cmp(message, ours).is_lt() {
                return false;
            }
            *ours = message.to_owned();
            if newest {
                self.mention_counts.insert(channel.to_owned(), 0);
                if self.manual_unread.as_deref() == Some(channel) {
                    self.manual_unread = None;
                }
            }
        }
        self.reconcile_unread(channel);
        true
    }

    /// Newest message ids of channels we don't get messages for.
    fn apply_latest(&mut self, channels: &Value) -> bool {
        let mut any = false;
        for c in channels.as_array().into_iter().flatten() {
            if let (Some(id), Some(latest)) = (c["id"].as_str(), c["last_message_id"].as_str()) {
                self.observe_latest(id, latest);
                self.reconcile_unread(id);
                any = true;
            }
        }
        any
    }

    pub(super) fn notify_dispatch(&mut self, kind: &str, data: &Value, _tx: &mut Tx) -> bool {
        match kind {
            "MESSAGE_ACK" => self.apply_ack(data),
            "CHANNEL_UNREAD_UPDATE" => self.apply_latest(&data["channel_unread_updates"]),
            "PASSIVE_UPDATE_V1" => self.apply_latest(&data["channels"]),
            "PASSIVE_UPDATE_V2" => self.apply_latest(&data["updated_channels"]),
            _ => self.settings_dispatch(kind, data),
        }
    }

    pub(super) fn notify_tick(&mut self, tx: &mut Tx) -> bool {
        let changed = self.expire_mutes(tx);
        let title = match self.total_badge() + self.others_badge() {
            0 => "runecord".to_owned(),
            n => tf!("({capped}) runecord", capped = capped(n)),
        };
        if self.notify.title != title {
            tx.set_title(title.clone());
            self.notify.title = title;
        }
        self.tray_tick();
        changed
    }

    pub(super) fn notify_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn notify_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn notify_channel_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        if !c.is_category() {
            self.mute_items(&c.id, items);
        }
    }

    pub(super) fn notify_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        self.mute_items(guild, items);
        let hide = self.notify.settings.get(guild).is_some_and(|s| s.hide_muted);
        let guild = guild.to_owned();
        let label = if hide { tr("Show muted channels") } else { tr("Hide muted channels") };
        items.push(MenuItem::new(label, move |s, _| {
            s.save_notify(&guild, serde_json::json!({"hide_muted_channels": !hide}))
        }));
    }
}

fn capped(n: u64) -> String {
    if n > 99 { "99+".into() } else { n.to_string() }
}

/// A red count; nothing for 0.
pub(super) fn badge_view(n: u64) -> Option<El> {
    (n > 0).then(|| {
        el().h(sc(18.0))
            .min_w(sc(18.0))
            .px(sc(5.0))
            .center()
            .radius(sc(9.0))
            .fill(c("#da373c"))
            .child(text(capped(n)).font(style(11.0, 700.0)).color(Color::WHITE))
    })
}

pub(super) fn scene_badges(s: &mut State) {
    scene_main(s);
    s.replying = None;
    s.mention_counts = [("22".to_owned(), 3), ("23".to_owned(), 120)].into();
    s.unread.extend(["22".to_owned(), "23".to_owned()]);
    s.mention_unread.extend(["22".to_owned(), "23".to_owned()]);
    s.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        ..Default::default()
    }];
    s.mention_counts.insert("7".into(), 2);
}

pub(super) fn scene_mention_highlight(s: &mut State) {
    scene_main(s);
    s.replying = None;
    let me = s.me.clone().expect("account");
    let list = s.messages.get_mut("20").expect("scene channel");
    list.truncate(2);
    list[1].content = format!("<@{}> can you look at this?", me.id);
    list[1].mentions = vec![me];
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use serde_json::json;

    fn live(s: &mut State, channel: &str, id: &str, extra: Value) {
        let mut v = json!({"id": id, "channel_id": channel, "guild_id": "100", "content": "x",
            "author": {"id": "9", "username": "bob"}, "timestamp": "2026-12-20T05:59:03+00:00"});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        s.apply(Event::Message(serde_json::from_value(v).unwrap()), &mut Tx::default());
    }

    fn mention(s: &State) -> Value {
        json!({"mentions": [{"id": s.me.as_ref().unwrap().id, "username": "ann"}]})
    }

    #[test]
    fn reading_elsewhere_clears_and_marking_unread_there_brings_back() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.unread.clear();
        let hi = mention(&s);
        live(&mut s, "22", "5000", hi.clone());
        live(&mut s, "22", "5001", hi);
        assert_eq!((s.badge("22"), s.guild_badge("100"), s.total_badge()), (2, 2, 2));
        assert!(s.notify_dispatch("MESSAGE_ACK", &json!({"channel_id": "22", "message_id": "5001"}), &mut tx));
        assert_eq!(s.badge("22"), 0);
        assert!(!s.channel_unread("22"));
        // A slower session's older ack changes nothing.
        s.notify_dispatch("MESSAGE_ACK", &json!({"channel_id": "22", "message_id": "4000"}), &mut tx);
        assert_eq!(s.read_markers["22"], "5001");
        let manual = json!({"channel_id": "22", "message_id": "5000", "manual": true, "mention_count": 1});
        s.notify_dispatch("MESSAGE_ACK", &manual, &mut tx);
        assert!(s.channel_unread("22"));
        assert_eq!(s.badge("22"), 1);
    }

    #[test]
    fn role_mentions_count_unless_suppressed() {
        let (mut s, _rx) = testing::state();
        let info = GuildInfo { my_roles: vec!["5".into()], ..Default::default() };
        s.guild_info.insert("100".into(), info);
        live(&mut s, "22", "5000", json!({"mention_roles": ["5"]}));
        live(&mut s, "22", "5001", json!({"mention_roles": ["6"]}));
        assert_eq!(s.badge("22"), 1);
        s.notify.settings.entry("100".into()).or_default().suppress_roles = true;
        live(&mut s, "22", "5002", json!({"mention_roles": ["5"]}));
        assert_eq!(s.badge("22"), 1);
        s.notify.settings.entry("100".into()).or_default().suppress_everyone = true;
        live(&mut s, "22", "5003", json!({"mention_everyone": true}));
        assert_eq!(s.badge("22"), 1);
    }

    #[test]
    fn passive_updates_mark_channels_unread() {
        let (mut s, _rx) = testing::state();
        s.read_markers.insert("23".into(), "10".into());
        let update = json!({"guild_id": "100", "channels": [{"id": "23", "last_message_id": "11"}]});
        assert!(s.notify_dispatch("PASSIVE_UPDATE_V1", &update, &mut Tx::default()));
        assert!(s.channel_unread("23"));
    }
}
