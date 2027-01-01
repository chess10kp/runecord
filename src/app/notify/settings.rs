//! The account's notification settings, per server and channel.

use super::*;
use crate::app::dialog::{Dialog, Field};
use serde_json::json;

/// What a server or channel notifies about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Level {
    All,
    Mentions,
    Nothing,
    /// As the server, or the server's own default.
    #[default]
    Inherit,
}

impl Level {
    fn parse(v: &Value) -> Self {
        match v.as_u64() {
            Some(0) => Self::All,
            Some(1) => Self::Mentions,
            Some(2) => Self::Nothing,
            _ => Self::Inherit,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Mute {
    pub on: bool,
    /// When it ends, in Unix seconds; `None` until turned off.
    until: Option<i64>,
}

impl Mute {
    fn parse(v: &Value) -> Self {
        let end = v["mute_config"]["end_time"].as_str().and_then(crate::model::epoch_seconds);
        Self {
            on: v["muted"] == true,
            until: end,
        }
    }

    fn active(&self, now: i64) -> bool {
        self.on && self.until.is_none_or(|t| t > now)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Settings {
    pub mute: Mute,
    pub level: Level,
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    pub hide_muted: bool,
    /// By channel or category id.
    pub channels: HashMap<String, (Mute, Level)>,
}

/// "Mute for" choices: label and seconds, `None` until turned back on.
const DURATIONS: [(&str, Option<i64>); 6] = [
    ("For 15 minutes", Some(900)),
    ("For 1 hour", Some(3_600)),
    ("For 3 hours", Some(10_800)),
    ("For 8 hours", Some(28_800)),
    ("For 24 hours", Some(86_400)),
    ("Until I turn it back on", None),
];

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The `muted` and `mute_config` fields for a mute, or for lifting one.
fn mute_fields(on: bool, seconds: Option<i64>) -> Value {
    let config = seconds.filter(|_| on).map(|s| {
        let end = chrono::Utc::now() + chrono::Duration::seconds(s);
        json!({"end_time": end.to_rfc3339_opts(chrono::SecondsFormat::Millis, true), "selected_time_window": s})
    });
    json!({"muted": on, "mute_config": config})
}

impl Settings {
    /// Applies the fields present in `v`: a full entry, or the change we send.
    fn update(&mut self, v: &Value) {
        if v.get("muted").is_some() {
            self.mute = Mute::parse(v);
        }
        if v.get("message_notifications").is_some() {
            self.level = Level::parse(&v["message_notifications"]);
        }
        let flag = |key: &str, slot: &mut bool| {
            if let Some(on) = v[key].as_bool() {
                *slot = on;
            }
        };
        flag("suppress_everyone", &mut self.suppress_everyone);
        flag("suppress_roles", &mut self.suppress_roles);
        flag("hide_muted_channels", &mut self.hide_muted);
        // Discord sends a list; a change we send is keyed by channel.
        let list = v["channel_overrides"].as_array().into_iter().flatten();
        let listed = list.filter_map(|c| Some((c["channel_id"].as_str()?.to_owned(), c)));
        let keyed = v["channel_overrides"].as_object().into_iter().flatten().map(|(k, c)| (k.clone(), c));
        for (id, c) in listed.chain(keyed) {
            let entry = self.channels.entry(id).or_default();
            if c.get("muted").is_some() {
                entry.0 = Mute::parse(c);
            }
            if c.get("message_notifications").is_some() {
                entry.1 = Level::parse(&c["message_notifications"]);
            }
        }
    }
}

impl State {
    pub(super) fn settings_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let entry = |s: &mut State, v: &Value| {
            let id = v["guild_id"].as_str().unwrap_or(DMS).to_owned();
            let mut settings = Settings::default();
            settings.update(v);
            s.notify.settings.insert(id, settings);
        };
        match kind {
            "READY" => {
                let all = &data["user_guild_settings"];
                let entries = all["entries"].as_array().or_else(|| all.as_array());
                for v in entries.into_iter().flatten() {
                    entry(self, v);
                }
                for g in data["guilds"].as_array().into_iter().flatten() {
                    self.note_default_level(g);
                }
                self.migrate_mutes(data);
                false
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => {
                self.note_default_level(data);
                false
            }
            "USER_GUILD_SETTINGS_UPDATE" => {
                entry(self, data);
                true
            }
            _ => false,
        }
    }

    fn note_default_level(&mut self, guild: &Value) {
        let level = &guild["default_message_notifications"];
        let level = if level.is_null() { &guild["properties"]["default_message_notifications"] } else { level };
        if let Some(id) = guild["id"].as_str() {
            match level.as_u64() {
                Some(1) => {
                    self.notify.quiet_servers.insert(id.to_owned());
                }
                Some(_) => {
                    self.notify.quiet_servers.remove(id);
                }
                None => {}
            }
        }
    }

    /// Mutes kept only on this computer by earlier versions move to the account they belong to.
    /// `ready` names its servers, whose list may not have loaded yet.
    fn migrate_mutes(&mut self, ready: &Value) {
        let old = crate::config::get().muted.clone();
        if !self.session.persist_token || old.is_empty() {
            return;
        }
        let left = self.move_mutes(&old, ready);
        if left.len() < old.len()
            && let Err(e) = crate::config::update(|c| c.muted = left)
        {
            self.overlays.notice = Some(e);
        }
    }

    /// Mutes the servers, channels and DMs of ours among `ids`; returns the rest.
    fn move_mutes(&mut self, ids: &[String], ready: &Value) -> Vec<String> {
        let has = |list: &Value, id: &str| list.as_array().is_some_and(|l| l.iter().any(|x| x["id"] == id));
        let mut left = Vec::new();
        for id in ids {
            let fields = mute_fields(true, None);
            let in_channel = json!({"channel_overrides": {id: fields}});
            if has(&ready["guilds"], id) {
                self.save_notify(id, fields);
            } else if let Some(guild) = self.channel_guild(id).map(str::to_owned) {
                self.save_notify(&guild, in_channel);
            } else if has(&ready["private_channels"], id) {
                self.save_notify(DMS, in_channel);
            } else {
                left.push(id.clone());
            }
        }
        left
    }

    /// The settings key of a server, channel or DM.
    fn settings_place(&self, id: &str) -> String {
        if self.guilds.list().iter().any(|g| g.id == id) {
            id.to_owned()
        } else {
            self.channel_guild(id).unwrap_or(DMS).to_owned()
        }
    }

    /// Whether a server, category, channel or thread is muted itself, or by what it's in.
    pub(in crate::app) fn is_muted(&self, id: &str) -> bool {
        let now = now();
        let Some(settings) = self.notify.settings.get(&self.settings_place(id)) else {
            return false;
        };
        if self.settings_place(id) == id {
            return settings.mute.active(now);
        }
        // A muted server mutes its channels; "@me" has no mute of its own.
        if settings.mute.active(now) {
            return true;
        }
        let mut at = Some(id);
        while let Some(channel) = at {
            if settings.channels.get(channel).is_some_and(|c| c.0.active(now)) {
                return true;
            }
            at = self.channel(channel).and_then(|c| c.parent_id.as_deref()).filter(|p| *p != channel);
        }
        false
    }

    /// [`Self::is_muted`] for a channel at hand. A DM's mutes are under "@me", so lists of
    /// DMs skip looking up which server each id belongs to.
    pub(in crate::app) fn is_muted_channel(&self, c: &Channel) -> bool {
        if !c.is_dm() {
            return self.is_muted(&c.id);
        }
        let now = now();
        self.notify.settings.get(DMS).is_some_and(|s| {
            s.mute.active(now) || s.channels.get(&c.id).is_some_and(|m| m.0.active(now))
        })
    }

    pub(in crate::app) fn notify_level(&self, channel: &str) -> Level {
        let place = self.settings_place(channel);
        let settings = self.notify.settings.get(&place);
        let mut at = Some(channel);
        while let Some(id) = at {
            match settings.and_then(|s| s.channels.get(id)).map(|c| c.1) {
                Some(level) if level != Level::Inherit => return level,
                _ => at = self.channel(id).and_then(|c| c.parent_id.as_deref()).filter(|p| *p != id),
            }
        }
        match settings.map(|s| s.level) {
            Some(level) if level != Level::Inherit => level,
            _ if self.notify.quiet_servers.contains(&place) => Level::Mentions,
            _ => Level::All,
        }
    }

    /// Whether a new message may alert, by the account's settings.
    pub(in crate::app) fn may_alert(&self, channel: &str, mention: bool, dm: bool) -> bool {
        !self.do_not_disturb()
            && !self.is_muted(channel)
            && match self.notify_level(channel) {
                Level::All | Level::Inherit => true,
                Level::Mentions => mention || dm,
                Level::Nothing => false,
            }
    }

    /// Changes settings of a server (or `@me`): here at once, then on the account.
    pub(in crate::app) fn save_notify(&mut self, place: &str, change: Value) {
        let before = self.notify.settings.get(place).cloned();
        self.notify.settings.entry(place.to_owned()).or_default().update(&change);
        let path = format!("/users/@me/guilds/{}/settings", if place == DMS { "@me" } else { place });
        let place = place.to_owned();
        self.call(Request::patch(path, change), move |s, result, _| {
            if let Err(e) = result {
                match before {
                    Some(b) => s.notify.settings.insert(place, b),
                    None => s.notify.settings.remove(&place),
                };
                s.overlays.notice = Some(tf!("Could not save the notification settings: {e}", e = e));
            }
        });
    }

    pub(in crate::app) fn set_muted(&mut self, id: &str, on: bool, seconds: Option<i64>) {
        let place = self.settings_place(id);
        let fields = mute_fields(on, seconds);
        if place == id {
            self.save_notify(&place, fields);
        } else {
            self.save_notify(&place, json!({"channel_overrides": {id: fields}}));
        }
    }

    pub(in crate::app) fn mute_items(&self, id: &str, items: &mut Vec<MenuItem>) {
        let what = id.to_owned();
        if self.is_muted(id) {
            items.push(MenuItem::new(tr("Unmute"), move |s, _| s.set_muted(&what, false, None)));
        } else {
            let choices = DURATIONS.iter().map(|&(label, seconds)| {
                let id = what.clone();
                MenuItem::new(tr(label), move |s, _| s.set_muted(&id, true, seconds))
            });
            items.push(MenuItem::sub(tr("Mute"), choices.collect()));
        }
        let id = id.to_owned();
        items.push(MenuItem::new(tr("Notification settings"), move |s, tx| s.open_notify_settings(&id, tx)));
    }

    fn open_notify_settings(&mut self, id: &str, tx: &mut Tx) {
        let place = self.settings_place(id);
        let server = place == id;
        let settings = self.notify.settings.get(&place).cloned().unwrap_or_default();
        let level = if server {
            settings.level
        } else {
            settings.channels.get(id).map_or(Level::Inherit, |c| c.1)
        };
        let fallback = if server {
            if self.notify.quiet_servers.contains(id) {
                tr("Server default (only mentions)")
            } else {
                tr("Server default (all messages)")
            }
        } else {
            tr("Same as the server")
        };
        let mut fields = vec![Field::choice(
            "level",
            tr("Notify me about"),
            [("3", fallback), ("0", tr("All messages")), ("1", tr("Only mentions")), ("2", tr("Nothing"))],
            &(level as u8).to_string(),
        )];
        if place == DMS {
            fields = vec![Field::choice(
                "level",
                tr("Notify me about"),
                [("3", tr("All messages")), ("2", tr("Nothing"))],
                &(level as u8).to_string(),
            )];
        }
        if server {
            fields.push(Field::toggle("everyone", tr("Ignore @everyone and @here"), settings.suppress_everyone));
            fields.push(Field::toggle("roles", tr("Ignore role mentions"), settings.suppress_roles));
            fields.push(Field::toggle("hide", tr("Hide muted channels"), settings.hide_muted));
        }
        let name = if server {
            self.guilds.list().iter().find(|g| g.id == id).map_or(String::new(), |g| g.name.clone())
        } else {
            channel_label(self, id)
        };
        let id = id.to_owned();
        let dialog = Dialog::new(tf!("Notifications for {name}", name = name), tr("Save"), fields, move |s, v, _| {
            let level: u64 = v.text("level").parse().unwrap_or(3);
            let change = if server {
                json!({
                    "message_notifications": level,
                    "suppress_everyone": v.on("everyone"),
                    "suppress_roles": v.on("roles"),
                    "hide_muted_channels": v.on("hide"),
                })
            } else {
                json!({"channel_overrides": {&id: {"message_notifications": level}}})
            };
            s.close_dialog();
            s.save_notify(&place, change);
        });
        self.open_dialog(dialog, tx);
    }

    /// Wakes when the next timed mute ends; true when one just did.
    pub(super) fn expire_mutes(&mut self, tx: &mut Tx) -> bool {
        let now = now();
        let mut ended = false;
        let mut next: Option<i64> = None;
        for s in self.notify.settings.values_mut() {
            for m in std::iter::once(&mut s.mute).chain(s.channels.values_mut().map(|c| &mut c.0)) {
                match m.until.filter(|_| m.on) {
                    Some(t) if t <= now => {
                        *m = Mute::default();
                        ended = true;
                    }
                    Some(t) => next = Some(next.map_or(t, |n| n.min(t))),
                    None => {}
                }
            }
        }
        if let Some(t) = next {
            tx.wake_after(std::time::Duration::from_secs((t - now).clamp(1, 3_600) as u64));
        }
        ended
    }

    /// Whether the sidebar leaves a channel out because it's muted.
    pub(in crate::app) fn hidden_by_mute(&self, c: &Channel) -> bool {
        !c.is_category()
            && !c.is_dm()
            && self.location.channel.as_deref() != Some(c.id.as_str())
            && self
                .channel_guild(&c.id)
                .and_then(|g| self.notify.settings.get(g))
                .is_some_and(|s| s.hide_muted)
            && self.badge(&c.id) == 0
            && self.is_muted(&c.id)
    }
}

pub(in crate::app) fn scene_settings(s: &mut State) {
    scene_main(s);
    s.open_notify_settings("100", &mut Tx::default());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn mutes_reach_channels_and_end_on_time() {
        let (mut s, _rx) = testing::state();
        let soon = (chrono::Utc::now() + chrono::Duration::seconds(60)).to_rfc3339();
        let past = "2020-01-01T00:00:00+00:00";
        let entry = |end: &str| json!({"guild_id": "100", "muted": false, "message_notifications": 1, "channel_overrides": [
            {"channel_id": "22", "muted": true, "mute_config": {"end_time": end}, "message_notifications": 3},
            {"channel_id": "23", "muted": false, "message_notifications": 0}]});
        assert!(s.settings_dispatch("USER_GUILD_SETTINGS_UPDATE", &entry(&soon)));
        assert!(s.is_muted("22") && !s.is_muted("23") && !s.is_muted("100"));
        assert!(!s.may_alert("22", true, false));
        assert!(!s.may_alert("20", false, false) && s.may_alert("20", true, false));
        assert!(s.may_alert("23", false, false), "a channel overrides its server");
        s.settings_dispatch("USER_GUILD_SETTINGS_UPDATE", &entry(past));
        assert!(!s.is_muted("22"));
        assert!(s.expire_mutes(&mut Tx::default()));
        assert!(!s.expire_mutes(&mut Tx::default()));
        s.set_muted("100", true, None);
        assert!(s.is_muted("23") && s.is_muted("100"));
    }

    #[test]
    fn changes_are_sent_and_undone_when_refused() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.set_muted("22", true, Some(900));
        assert!(s.is_muted("22"));
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PATCH", "/users/@me/guilds/100/settings"));
        let sent = &r.body.unwrap()["channel_overrides"]["22"];
        assert_eq!(sent["mute_config"]["selected_time_window"], 900);
        s.answer_call(id, Err("no".into()), &mut tx);
        assert!(!s.is_muted("22"));
        s.location.dms.push(Channel { id: "7".into(), kind: 1, ..Default::default() });
        s.set_muted("7", true, None);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/users/@me/guilds/@me/settings");
        assert_eq!(r.body.unwrap()["channel_overrides"]["7"], json!({"muted": true, "mute_config": null}));
    }

    #[test]
    fn muted_channels_can_be_hidden_but_mentions_show_them() {
        let (mut s, _rx) = testing::state();
        s.set_muted("22", true, None);
        let c = s.channel("22").unwrap().clone();
        assert!(!s.hidden_by_mute(&c));
        s.save_notify("100", json!({"hide_muted_channels": true}));
        assert!(s.hidden_by_mute(&c));
        assert!(!s.has_unread(&c));
        s.unread.set_count("22", 1);
        assert!(!s.hidden_by_mute(&c));
    }

    #[test]
    fn a_dm_at_hand_is_muted_exactly_when_its_id_is() {
        let (mut s, _rx) = testing::state();
        let dm = Channel { id: "7".into(), kind: 1, ..Default::default() };
        let other = Channel { id: "8".into(), kind: 3, ..Default::default() };
        s.location.dms.extend([dm.clone(), other.clone()]);
        let agree = |s: &State| [&dm, &other].map(|c| (s.is_muted_channel(c), s.is_muted(&c.id)));
        assert_eq!(agree(&s), [(false, false), (false, false)]);
        s.set_muted("7", true, None);
        assert_eq!(agree(&s), [(true, true), (false, false)]);
        // A muted server doesn't reach DMs, and a server channel still takes the slow path.
        s.set_muted("100", true, None);
        assert_eq!(agree(&s), [(true, true), (false, false)]);
        let c = s.channel("22").unwrap().clone();
        assert!(s.is_muted_channel(&c));
    }

    #[test]
    fn old_mutes_go_to_their_own_place_even_before_the_server_list_loads() {
        let (mut s, mut rx) = testing::state();
        s.guilds.set_list(Vec::new());
        let ready = json!({"guilds": [{"id": "100"}], "private_channels": [{"id": "7"}]});
        let ids = ["100", "22", "7", "555"].map(str::to_owned);
        assert_eq!(s.move_mutes(&ids, &ready), ["555"], "another account's stays for it");
        let sent: Vec<_> = std::iter::from_fn(|| testing::next_call(&mut rx)).map(|(_, r)| (r.path, r.body.unwrap())).collect();
        assert_eq!(sent[0], ("/users/@me/guilds/100/settings".into(), json!({"muted": true, "mute_config": null})));
        assert_eq!(sent[1].0, "/users/@me/guilds/100/settings");
        assert!(sent[1].1["channel_overrides"]["22"]["muted"] == true);
        assert_eq!(sent[2].0, "/users/@me/guilds/@me/settings");
        assert_eq!(sent.len(), 3);
    }

    #[test]
    fn a_servers_default_applies_until_changed() {
        let (mut s, _rx) = testing::state();
        let ready = json!({"guilds": [{"id": "100", "properties": {"default_message_notifications": 1}}],
            "user_guild_settings": {"entries": [], "partial": false}});
        s.settings_dispatch("READY", &ready);
        assert!(!s.may_alert("20", false, false));
        s.save_notify("100", json!({"message_notifications": 0}));
        assert!(s.may_alert("20", false, false));
    }
}
