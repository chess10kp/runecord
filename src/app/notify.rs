//! Read-state sync, mention badges, notification settings and the tray.

pub(super) mod alerts;

pub(super) mod settings;
pub mod tray;

use super::menu::MenuItem;
use super::*;
use serde_json::Value;

#[derive(Default)]
pub struct Notify {
    /// Latest eligible in-app alert, cleared after a few seconds or when opened.
    pub(super) current: Option<IncomingNotification>,
    /// Mirrors the persisted local preference, and makes reducer behavior deterministic in tests.
    pub(super) mode: NotificationMode,
    /// OS notifications are disabled in reducer tests and headless scenes.
    pub(super) system_enabled: bool,
    /// By server id, or `@me` for DMs.
    pub(super) settings: HashMap<String, settings::Settings>,
    /// Servers whose default is "only mentions".
    pub(super) quiet_servers: HashSet<String>,
    title: String,
    pub(super) tray: tray::State,
}

impl Notify {
    pub(super) fn new(mode: NotificationMode, system_enabled: bool) -> Self {
        Self { mode, system_enabled, ..Self::default() }
    }
}

impl State {
    /// How many unread mentions a channel has; every message counts in a DM.
    pub(super) fn badge(&self, channel: &str) -> u64 {
        if self.in_view(channel) && !self.unread.is_manual(channel) {
            return 0;
        }
        self.unread.mention_count(channel)
    }

    pub(super) fn channel_badge(&self, c: &Channel) -> u64 {
        let threads = self.thread_tools.active(&c.id).iter().map(|t| self.badge(&t.id));
        self.badge(&c.id) + threads.sum::<u64>()
    }

    pub(super) fn guild_badge(&self, guild: &str) -> u64 {
        let list = self.channels.get(guild).into_iter().flatten();
        list.filter(|c| self.unread.has_count(&c.id) || self.thread_tools.lists_active(&c.id))
            .filter(|c| self.visible(c))
            .map(|c| self.channel_badge(c))
            .sum()
    }

    pub(super) fn dms_badge(&self) -> u64 {
        self.location.dms.iter().filter(|c| !self.is_muted_channel(c)).map(|c| self.badge(&c.id)).sum()
    }

    pub(super) fn total_badge(&self) -> u64 {
        self.dms_badge() + self.guilds.list().iter().map(|g| self.guild_badge(&g.id)).sum::<u64>()
    }

    /// Whether a message that became unread adds to its channel's mention count.
    pub(super) fn counts_mention(&self, m: &Message) -> bool {
        self.mentions_me(m) || self.is_dm_message(m) && !self.is_muted(&m.channel_id)
    }

    /// Another of our sessions (or this one) read a channel, or marked it unread.
    fn apply_ack(&mut self, data: &Value) -> bool {
        let (Some(channel), Some(message)) = (data["channel_id"].as_str(), data["message_id"].as_str()) else {
            return false;
        };
        let manual = (data["manual"] == true).then(|| data["mention_count"].as_u64().unwrap_or(0));
        // Reading it here again would undo what was asked for there.
        let open = self.location.channel.as_deref() == Some(channel);
        if !self.unread.sync(channel, message, manual, open) {
            return false;
        }
        if manual.is_some() && open {
            self.timeline.unread_from = Some(message.to_owned());
        }
        true
    }

    /// Newest message ids of channels we don't get messages for.
    fn apply_latest(&mut self, channels: &Value) -> bool {
        let mut any = false;
        for c in channels.as_array().into_iter().flatten() {
            if let (Some(id), Some(latest)) = (c["id"].as_str(), c["last_message_id"].as_str()) {
                self.unread.observe(id, latest);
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
    s.composing.take_reply();
    for (channel, count) in [("22", 3), ("23", 120)] {
        s.unread.set_count(channel, count);
        s.unread.set_unread(channel);
        s.unread.set_mentioned(channel);
    }
    s.location.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        ..Default::default()
    }];
    s.unread.set_count("7", 2);
}

pub(super) fn scene_mention_highlight(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let me = s.session.me.clone().expect("account");
    let mut list = s.timeline.messages.take("20");
    list.truncate(2);
    list[1].content = format!("<@{}> can you look at this?", me.id);
    list[1].mentions = vec![me];
    s.timeline.messages.replace("20", list);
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
        json!({"mentions": [{"id": s.session.me.as_ref().unwrap().id, "username": "ann"}]})
    }

    #[test]
    fn reading_elsewhere_clears_and_marking_unread_there_brings_back() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.unread.clear_unread();
        let hi = mention(&s);
        live(&mut s, "22", "5000", hi.clone());
        live(&mut s, "22", "5001", hi);
        assert_eq!((s.badge("22"), s.guild_badge("100"), s.total_badge()), (2, 2, 2));
        assert!(s.notify_dispatch("MESSAGE_ACK", &json!({"channel_id": "22", "message_id": "5001"}), &mut tx));
        assert_eq!(s.badge("22"), 0);
        assert!(!s.channel_unread("22"));
        // A slower session's older ack changes nothing.
        s.notify_dispatch("MESSAGE_ACK", &json!({"channel_id": "22", "message_id": "4000"}), &mut tx);
        assert_eq!(s.unread.read_marker("22"), Some("5001"));
        let manual = json!({"channel_id": "22", "message_id": "5000", "manual": true, "mention_count": 1});
        s.notify_dispatch("MESSAGE_ACK", &manual, &mut tx);
        assert!(s.channel_unread("22"));
        assert_eq!(s.badge("22"), 1);
    }

    #[test]
    fn an_alert_keeps_spoilers_covered() {
        let (mut s, _rx) = testing::state();
        live(&mut s, "22", "5000", json!({"content": "it was ||the cat||"}));
        assert_eq!(s.notify.current.as_ref().unwrap().preview, "it was ███ ███");
    }

    #[test]
    fn role_mentions_count_unless_suppressed() {
        let (mut s, _rx) = testing::state();
        let info = GuildInfo { my_roles: vec!["5".into()], ..Default::default() };
        s.guilds.set_info("100".into(), info);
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
        s.unread.set_read("23", "10");
        let update = json!({"guild_id": "100", "channels": [{"id": "23", "last_message_id": "11"}]});
        assert!(s.notify_dispatch("PASSIVE_UPDATE_V1", &update, &mut Tx::default()));
        assert!(s.channel_unread("23"));
    }
}
