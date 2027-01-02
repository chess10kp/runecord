//! Our status and everyone's presence.

use super::*;
use crate::proto::Wire;
use settings_proto::Kind;
use std::sync::atomic::{AtomicI64, Ordering};

/// Unix seconds of the last key or pointer input.
static LAST_INPUT: AtomicI64 = AtomicI64::new(0);
const IDLE_AFTER: i64 = 600;
/// The status field of the general settings.
const STATUS: u32 = 11;

const STATUSES: [(&str, &str); 4] = [
    ("online", "Online"),
    ("idle", "Idle"),
    ("dnd", "Do not disturb"),
    ("invisible", "Invisible"),
];

/// A status in words.
pub(in crate::app) fn label(status: &str) -> &'static str {
    STATUSES.iter().find(|s| s.0 == status).map_or_else(|| if status == "offline" { tr("Offline") } else { tr("Online") }, |s| tr(s.1))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn note_input() {
    LAST_INPUT.store(now(), Ordering::Relaxed);
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Presence {
    pub status: String,
    /// What they're doing, one line each; the custom status first.
    pub lines: Vec<String>,
    /// Whether the first line is a custom status.
    pub custom: bool,
    /// The games others can join or watch them in.
    pub games: Vec<party::Playing>,
    /// What they play on Spotify.
    pub song: Option<Box<listen::Song>>,
}

impl Presence {
    /// The first line that isn't a custom status.
    pub fn playing(&self) -> Option<&str> {
        self.lines.get(usize::from(self.custom)).map(String::as_str)
    }

    /// The lines without the song, where that is shown by itself.
    pub fn lines_beside_song(&self) -> impl Iterator<Item = &String> {
        fn said(t: &str) -> Option<&str> {
            Some(t).filter(|t| !t.is_empty())
        }
        let song = self.song.as_ref().map(|s| listening_line("Spotify", said(&s.title), said(&s.artists)));
        self.lines.iter().filter(move |l| Some(*l) != song.as_ref())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Custom {
    text: String,
    emoji: String,
    emoji_id: Option<u64>,
    expires_ms: u64,
}

#[derive(Default)]
pub(in crate::app) struct Own {
    /// As chosen; empty until the account's settings arrive.
    pub(super) status: String,
    custom: Option<Custom>,
    idle_since: Option<i64>,
    pub(super) private: bool,
}

fn activity_line(a: &Value) -> Option<String> {
    let s = |k: &str| a[k].as_str().filter(|s| !s.is_empty());
    let name = s("name").unwrap_or("something");
    Some(match a["type"].as_u64()? {
        0 => match s("details") {
            Some(d) => tf!("Playing {name}: {d}", name = name, d = d),
            None => tf!("Playing {name}", name = name),
        },
        1 => tf!("Streaming {unwrap_or}", unwrap_or = s("details").unwrap_or(name)),
        2 => listening_line(name, s("details"), s("state")),
        3 => tf!("Watching {unwrap_or}", unwrap_or = s("details").unwrap_or(name)),
        4 => {
            let emoji = a["emoji"]["name"].as_str().map(|n| {
                if a["emoji"]["id"].is_string() { format!(":{n}:") } else { n.to_owned() }
            });
            let parts: Vec<String> = emoji.into_iter().chain(s("state").map(str::to_owned)).collect();
            return (!parts.is_empty()).then(|| parts.join(" "));
        }
        5 => tf!("Competing in {name}", name = name),
        _ => return None,
    })
}

fn listening_line(name: &str, song: Option<&str>, by: Option<&str>) -> String {
    match (song, by) {
        (Some(song), Some(by)) => tf!("Listening to {song} by {replace}", song = song, replace = by.replace(';', ",")),
        (Some(song), None) => tf!("Listening to {song}", song = song),
        _ => tf!("Listening to {name}", name = name),
    }
}

fn parse(v: &Value) -> Presence {
    let mut acts: Vec<&Value> = v["activities"].as_array().into_iter().flatten().collect();
    acts.sort_by_key(|a| a["type"] != 4);
    let custom = acts.first().is_some_and(|a| a["type"] == 4 && activity_line(a).is_some());
    Presence {
        status: v["status"].as_str().unwrap_or("offline").to_owned(),
        games: acts.iter().copied().filter_map(party::playing).collect(),
        song: acts.iter().copied().find_map(listen::Song::parse).map(Box::new),
        lines: acts.into_iter().filter_map(activity_line).collect(),
        custom,
    }
}

impl State {
    pub(super) fn presence_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let mut note = |v: &Value| {
            let id = v["user"]["id"].as_str().or_else(|| v["user_id"].as_str());
            if let Some(id) = id {
                self.people.presences.insert(id.to_owned(), parse(v));
            }
        };
        let list = |v: &'_ Value| v.as_array().cloned().unwrap_or_default();
        match kind {
            "READY" | "READY_SUPPLEMENTAL" => {
                list(&data["presences"]).iter().for_each(&mut note);
                list(&data["merged_presences"]["friends"]).iter().for_each(&mut note);
                for guild in list(&data["merged_presences"]["guilds"]) {
                    list(&guild).iter().for_each(&mut note);
                }
                if kind == "READY" {
                    self.read_own_status();
                    self.announce();
                }
            }
            "USER_SETTINGS_PROTO_UPDATE" => {
                let before = (self.people.own.status.clone(), self.people.own.custom.clone());
                self.read_own_status();
                if before != (self.people.own.status.clone(), self.people.own.custom.clone()) {
                    self.announce();
                }
            }
            "PRESENCE_UPDATE" => note(data),
            "GUILD_MEMBERS_CHUNK" => list(&data["presences"]).iter().for_each(note),
            "GUILD_MEMBER_LIST_UPDATE" => {
                for op in list(&data["ops"]) {
                    let items = op["items"].as_array().into_iter().flatten();
                    for m in items.chain(op.get("item")) {
                        let m = &m["member"];
                        if let Some(id) = m["user"]["id"].as_str() {
                            self.people.presences.insert(id.to_owned(), parse(&m["presence"]));
                        }
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// Takes our status from the account's synced settings.
    fn read_own_status(&mut self) {
        let Some(all) = self.synced(Kind::General) else { return };
        let set = all.msg(STATUS);
        let status = set.wrapped(1).and_then(|m| m.string(1)).filter(|s| !s.is_empty());
        let fixed = |m: &crate::proto::Msg, n| match m.get(n) {
            Some(Wire::Fixed64(b)) => u64::from_le_bytes(*b),
            _ => 0,
        };
        let custom = set.get(2).is_some().then(|| {
            let c = set.msg(2);
            Custom {
                text: c.string(1).unwrap_or_default(),
                emoji: c.string(3).unwrap_or_default(),
                emoji_id: Some(fixed(&c, 2)).filter(|id| *id != 0),
                expires_ms: fixed(&c, 4),
            }
        });
        self.people.own.status = status.unwrap_or_else(|| "online".into());
        self.people.own.custom = custom.filter(|c| !c.text.is_empty() || !c.emoji.is_empty());
        // On unless turned off; an empty wrapper holds "off".
        self.people.own.private = set.wrapped(3).is_some_and(|m| m.varint(1) != Some(1));
    }

    /// The account is set not to show what it's doing.
    pub(super) fn hides_activity(&self) -> bool {
        self.people.own.private
    }

    /// Our status as others see it now.
    pub(in crate::app) fn own_status(&self) -> &str {
        let own = &self.people.own;
        match own.status.as_str() {
            "" => "online",
            "online" if own.idle_since.is_some() => "idle",
            s => s,
        }
    }

    pub(in crate::app) fn do_not_disturb(&self) -> bool {
        self.people.own.status == "dnd"
    }

    /// Tells the gateway our status; it forgets with every new session.
    pub(super) fn announce(&self) {
        let own = &self.people.own;
        let activities: Vec<Value> = own
            .custom
            .iter()
            .map(|c| {
                let emoji = (!c.emoji.is_empty())
                    .then(|| json!({"name": c.emoji, "id": c.emoji_id.map(|i| i.to_string()), "animated": false}));
                json!({"name": "Custom Status", "type": 4, "state": c.text, "emoji": emoji})
            })
            .chain(self.shared_activities().iter().cloned())
            .collect();
        self.gateway_send(json!({"op": 3, "d": {
            "status": self.own_status(),
            "since": own.idle_since.map_or(0, |t| t * 1000),
            "activities": activities,
            "afk": own.idle_since.is_some(),
        }}));
    }

    pub(in crate::app) fn set_status(&mut self, status: &str) {
        let value = status.to_owned();
        if self.change_synced(Kind::General, STATUS, |m| m.set_wrapped(1, Wire::Bytes(value.into_bytes()))) {
            self.read_own_status();
            self.announce();
        }
    }

    fn set_custom_status(&mut self, custom: Option<Custom>) {
        let changed = self.change_synced(Kind::General, STATUS, |m| {
            m.clear(2);
            if let Some(c) = custom {
                let mut v = crate::proto::Msg::default();
                v.set_string(1, &c.text);
                if let Some(id) = c.emoji_id {
                    v.set(2, Wire::Fixed64(id.to_le_bytes()));
                }
                v.set_string(3, &c.emoji);
                v.set(4, Wire::Fixed64(c.expires_ms.to_le_bytes()));
                m.set_msg(2, &v);
            }
        });
        if changed {
            self.read_own_status();
            self.announce();
        }
    }

    pub(in crate::app) fn edit_custom_status(&mut self, tx: &mut Tx) {
        let c = self.people.own.custom.clone().unwrap_or_default();
        let shown = if c.emoji_id.is_some() { format!(":{}:", c.emoji) } else { c.emoji.clone() };
        let fields = vec![
            Field::text("text", tr("What's happening?"), &c.text),
            Field::text("emoji", tr("Emoji (or :name: of a server emoji)"), &shown),
            Field::choice(
                "clear",
                tr("Clear after"),
                [("0", tr("Don't clear")), ("1800", tr("30 minutes")), ("3600", tr("1 hour")), ("14400", tr("4 hours")), ("86400", tr("1 day"))],
                "0",
            ),
        ];
        let dialog = Dialog::new(tr("Custom status"), tr("Save"), fields, |s, v, _| {
            let text = v.text("text").trim().to_owned();
            if text.chars().count() > 128 {
                return s.dialog_error(tr("A custom status has at most 128 characters."));
            }
            let typed = v.text("emoji").trim();
            let name = typed.trim_matches(':');
            let (emoji, emoji_id) = if typed.starts_with(':') {
                let found = s.guilds.all_emojis().find(|e| e.name.as_deref() == Some(name));
                match (found, crate::emoji::by_name(name)) {
                    (Some(e), _) => (name.to_owned(), e.id.as_ref().and_then(|i| i.parse().ok())),
                    (None, Some(e)) => (e.glyph.to_owned(), None),
                    (None, None) => return s.dialog_error(tf!("There's no emoji called {typed}.", typed = typed)),
                }
            } else {
                (typed.to_owned(), None)
            };
            let seconds: u64 = v.text("clear").parse().unwrap_or(0);
            let expires_ms = if seconds == 0 { 0 } else { (now() as u64 + seconds) * 1000 };
            s.close_dialog();
            let custom = Custom { text, emoji, emoji_id, expires_ms };
            s.set_custom_status(Some(custom).filter(|c| !c.text.is_empty() || !c.emoji.is_empty()));
        });
        self.open_dialog(dialog, tx);
    }

    /// The menu behind our own name.
    pub(in crate::app) fn own_menu(&self) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = STATUSES
            .iter()
            .map(|&(id, label)| {
                let on = self.people.own.status == id;
                let label = tr(label);
                MenuItem::new(if on { format!("✓ {label}") } else { label.to_owned() }, move |s, _| s.set_status(id))
            })
            .collect();
        items.push(MenuItem::Separator);
        items.push(MenuItem::new(tr("Set a custom status"), |s, tx| s.edit_custom_status(tx)));
        if self.people.own.custom.is_some() {
            items.push(MenuItem::new(tr("Clear the custom status"), |s, _| s.set_custom_status(None)));
        }
        items.push(MenuItem::Separator);
        items.push(MenuItem::sub(tr("Switch account"), self.account_menu()));
        items.push(MenuItem::new(tr("My account"), |s, _| s.open_settings_page(SettingsPage::Account)));
        items.push(MenuItem::Separator);
        if let Some(me) = self.session.me.clone() {
            items.extend(self.user_menu(&me));
        }
        items
    }

    /// Goes idle without input and back, and drops an expired custom status.
    pub(super) fn status_tick(&mut self, tx: &mut Tx) -> bool {
        if self.people.own.status.is_empty() {
            return false;
        }
        let now = now();
        let last = LAST_INPUT.load(Ordering::Relaxed);
        // Before the first input, the app's start counts.
        let last = if last == 0 {
            note_input();
            now
        } else {
            last
        };
        let mut changed = self.set_idle((now - last >= IDLE_AFTER).then_some(last));
        if self.people.own.idle_since.is_none() {
            tx.wake_after(std::time::Duration::from_secs((IDLE_AFTER - (now - last)).max(1) as u64));
        }
        if let Some(c) = &self.people.own.custom
            && c.expires_ms > 0
        {
            let left = c.expires_ms as i64 / 1000 - now;
            if left <= 0 {
                self.people.own.custom = None;
                self.set_custom_status(None);
                changed = true;
            } else {
                tx.wake_after(std::time::Duration::from_secs(left.min(3600) as u64));
            }
        }
        changed
    }

    fn set_idle(&mut self, since: Option<i64>) -> bool {
        if self.people.own.idle_since.is_some() == since.is_some() {
            return false;
        }
        self.people.own.idle_since = since;
        self.announce();
        true
    }

    pub(in crate::app) fn presence(&self, user: &str) -> Option<&Presence> {
        self.people.presences.get(user)
    }

    pub(in crate::app) fn status_of(&self, user: &str) -> &str {
        if self.is_me(user) {
            return self.own_status();
        }
        self.presence(user).map_or("offline", |p| p.status.as_str())
    }

    /// The first thing someone is doing, for a line under their name.
    pub(in crate::app) fn doing(&self, user: &str) -> Option<&str> {
        self.presence(user)?.lines.first().map(String::as_str)
    }

    /// What our status row says.
    pub(in crate::app) fn own_line(&self) -> String {
        if let Some(c) = &self.people.own.custom {
            let emoji = if c.emoji_id.is_some() { format!(":{}:", c.emoji) } else { c.emoji.clone() };
            return format!("{emoji} {}", c.text).trim().to_owned();
        }
        label(self.own_status()).to_owned()
    }
}

/// Gives the scene's members and friends a status.
pub(in crate::app) fn scene_presences(s: &mut State) {
    for item in s.guilds.all_members() {
        if let MemberItem::Member { user, status } = item {
            let p = Presence { status: status.clone(), ..Default::default() };
            s.people.presences.insert(user.id.clone(), p);
        }
    }
    for (r, line) in s.people.friends.iter().zip(["Playing Minecraft", "Listening to Rain"]) {
        let p = Presence { status: "idle".into(), lines: vec![line.into()], ..Default::default() };
        s.people.presences.insert(r.friend_id().to_owned(), p);
    }
}

/// An avatar with the person's status on its corner.
pub(in crate::app) fn face(s: &State, u: &User, size: f32, p: &Pal) -> El {
    let status = s.status_of(&u.id);
    let picture = avatar(s, u.display(), &u.id, size, u.avatar_url(), p);
    let dot = (size * 0.28).max(12.0);
    // The dot sits on the circle's edge, which is further in on a larger picture.
    let inset = (size * 0.146 - dot / 2.0).floor();
    let mark = el()
        .pin(None, None, Some(sc(inset)), Some(sc(inset)))
        .size(sc(dot), sc(dot))
        .radius(sc(dot / 2.0))
        .fill(p.side)
        .center()
        .child(el().size(sc(dot / 1.5), sc(dot / 1.5)).radius(sc(dot / 3.0)).fill(status_color(status, p)));
    el().child(flair::decorated(s, u, size, picture)).child(mark)
}

/// A name with what the person is doing under it.
pub(in crate::app) fn name_and_doing(name: &str, doing: Option<&str>, color: Color, p: &Pal) -> El {
    col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .child(text(name.to_owned()).font(style(15.0, 500.0)).color(color).w_full().max_lines(1))
        .children(doing.map(|d| text(d.to_owned()).font(style(12.0, 400.0)).color(p.muted).w_full().max_lines(1)))
}

pub(in crate::app) fn scene_status(s: &mut State) {
    scene_main(s);
    s.people.own.status = "dnd".into();
    s.people.own.custom = Some(Custom { text: "Deep in a shader".into(), emoji: "🎨".into(), ..Default::default() });
    s.open_menu(rune::PointerPress { x: 90.0, y: 330.0 }, s.own_menu());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    fn sent(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<Value> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|c| match c {
                Cmd::Gateway(v) if v["op"] == 3 => Some(v["d"].clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn my_status_is_announced_after_login_and_when_idle() {
        let (mut s, mut rx) = testing::state();
        let mut all = crate::proto::Msg::default();
        let mut status = crate::proto::Msg::default();
        status.set_wrapped(1, Wire::Bytes(b"online".to_vec()));
        all.set_msg(STATUS, &status);
        settings_proto::set_for_test(&mut s, Kind::General, all);
        s.presence_dispatch("READY", &json!({}));
        assert_eq!(sent(&mut rx)[0]["status"], "online");
        assert!(s.set_idle(Some(1000)));
        let idle = sent(&mut rx).remove(0);
        assert_eq!((idle["status"].as_str(), idle["afk"].as_bool(), idle["since"].as_i64()), (Some("idle"), Some(true), Some(1_000_000)));
        assert!(!s.set_idle(Some(1000)));
        s.set_idle(None);
        assert_eq!(sent(&mut rx)[0]["status"], "online");
        s.set_status("dnd");
        s.set_idle(Some(5));
        assert!(sent(&mut rx).iter().all(|p| p["status"] == "dnd"), "idling keeps do not disturb");
        assert!(s.do_not_disturb());
        assert!(!s.may_alert("20", true, true));
    }

    #[test]
    fn a_custom_status_round_trips_through_the_settings() {
        let (mut s, mut rx) = testing::state();
        settings_proto::set_for_test(&mut s, Kind::General, crate::proto::Msg::default());
        s.read_own_status();
        s.set_custom_status(Some(Custom { text: "lunch".into(), emoji: "cat".into(), emoji_id: Some(77), expires_ms: 1 }));
        let p = sent(&mut rx).pop().unwrap();
        assert_eq!(p["activities"][0]["emoji"]["id"], "77");
        assert_eq!(s.own_line(), ":cat: lunch");
        assert!(s.status_tick(&mut Tx::default()), "it expired");
        assert_eq!(s.own_line(), "Online");
    }

    #[test]
    fn presences_name_activities_with_the_custom_status_first() {
        let (mut s, _rx) = testing::state();
        let v = json!({"user": {"id": "9"}, "status": "idle", "activities": [
            {"type": 2, "name": "Spotify", "details": "Song", "state": "A; B"},
            {"type": 4, "name": "Custom Status", "state": "hi", "emoji": {"name": "🎉"}}]});
        s.presence_dispatch("PRESENCE_UPDATE", &v);
        let p = s.presence("9").unwrap();
        assert_eq!(p.lines, ["🎉 hi", "Listening to Song by A, B"]);
        assert_eq!(s.status_of("9"), "idle");
        let all = json!({"merged_presences": {"friends": [{"user_id": "8", "status": "dnd"}], "guilds": [[{"user_id": "7", "status": "online"}]]}});
        s.presence_dispatch("READY_SUPPLEMENTAL", &all);
        assert_eq!((s.status_of("8"), s.status_of("7"), s.status_of("1234")), ("dnd", "online", "offline"));
    }
}
