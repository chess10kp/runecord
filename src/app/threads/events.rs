//! A server's scheduled events.

use super::*;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};

const VOICE: u64 = 2;
const EXTERNAL: u64 = 3;
/// How times are shown and typed in the form.
const FORMAT: &str = "%Y-%m-%d %H:%M";

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Event {
    id: String,
    guild: String,
    name: String,
    about: String,
    channel: Option<String>,
    location: Option<String>,
    /// Unix seconds.
    start: i64,
    end: Option<i64>,
    /// 1 scheduled, 2 active, 3 over, 4 cancelled.
    status: u64,
    creator: Option<String>,
    interested: u64,
    /// Whether we said we're interested.
    mine: bool,
}

fn parse(v: &Value) -> Option<Event> {
    let s = |v: &Value| v.as_str().map(str::to_owned);
    let when = |v: &Value| v.as_str().and_then(crate::model::epoch_seconds);
    Some(Event {
        id: s(&v["id"])?,
        guild: s(&v["guild_id"])?,
        name: s(&v["name"]).unwrap_or_default(),
        about: s(&v["description"]).unwrap_or_default(),
        channel: s(&v["channel_id"]),
        location: s(&v["entity_metadata"]["location"]),
        start: when(&v["scheduled_start_time"])?,
        end: when(&v["scheduled_end_time"]),
        status: v["status"].as_u64().unwrap_or(1),
        creator: s(&v["creator_id"]),
        interested: v["user_count"].as_u64().unwrap_or(0),
        mine: v["user_rsvp"].is_object(),
    })
}

fn local(t: i64) -> Option<DateTime<Local>> {
    Local.timestamp_opt(t, 0).single()
}

/// A typed local time as RFC 3339.
fn typed_time(s: &str) -> Option<DateTime<Local>> {
    Local.from_local_datetime(&NaiveDateTime::parse_from_str(s.trim(), FORMAT).ok()?).earliest()
}

impl State {
    pub(super) fn events_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let events = &mut self.thread_tools.events;
        match kind {
            "READY" => {
                events.clear();
                for g in data["guilds"].as_array().into_iter().flatten() {
                    if let (Some(id), Some(list)) = (g["id"].as_str(), g["guild_scheduled_events"].as_array()) {
                        events.insert(id.to_owned(), list.iter().filter_map(parse).collect());
                    }
                }
            }
            "GUILD_SCHEDULED_EVENT_CREATE" | "GUILD_SCHEDULED_EVENT_UPDATE" => {
                let Some(new) = parse(data) else { return false };
                let list = events.entry(new.guild.clone()).or_default();
                match list.iter_mut().find(|e| e.id == new.id) {
                    // Live updates don't say who is interested.
                    Some(old) => *old = Event { interested: new.interested.max(old.interested), mine: old.mine, ..new },
                    None => list.push(new),
                }
            }
            "GUILD_SCHEDULED_EVENT_DELETE" => {
                if let Some(list) = data["guild_id"].as_str().and_then(|g| events.get_mut(g)) {
                    list.retain(|e| data["id"] != e.id.as_str());
                }
            }
            "GUILD_SCHEDULED_EVENT_USER_ADD" | "GUILD_SCHEDULED_EVENT_USER_REMOVE" => {
                let me = self.session.me.as_ref().is_some_and(|m| data["user_id"] == m.id.as_str());
                let on = kind.ends_with("ADD");
                let list = data["guild_id"].as_str().and_then(|g| events.get_mut(g));
                let id = &data["guild_scheduled_event_id"];
                let Some(e) = list.and_then(|l| l.iter_mut().find(|e| *id == e.id.as_str())) else { return false };
                // Ours was already counted when we pressed it.
                if me && e.mine == on {
                    return false;
                }
                if me {
                    e.mine = on;
                }
                e.interested = if on { e.interested + 1 } else { e.interested.saturating_sub(1) };
            }
            _ => return false,
        }
        true
    }

    /// Events that haven't ended, soonest first.
    pub(in crate::app) fn upcoming(&self, guild: &str) -> Vec<&Event> {
        let mut list: Vec<&Event> = self.thread_tools.events.get(guild).into_iter().flatten().filter(|e| e.status < 3).collect();
        list.sort_by_key(|e| e.start);
        list
    }

    pub(in crate::app) fn open_events(&mut self, guild: &str) {
        let g = guild.to_owned();
        self.call(Request::get(format!("/guilds/{guild}/scheduled-events?with_user_count=true")), move |s, result, _| match result {
            Ok(v) => {
                s.thread_tools.events.insert(g.clone(), v.as_array().into_iter().flatten().filter_map(parse).collect());
                s.load_interest(g);
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not load the server's events: {e}", e = e)),
        });
        let g = guild.to_owned();
        self.open_page(tr("Events"), move |s, p| page(s, &g, p));
    }

    fn load_interest(&mut self, guild: String) {
        self.call(Request::get(format!("/users/@me/scheduled-events?guild_ids={guild}")), move |s, result, _| {
            let Ok(v) = result else { return };
            for r in v.as_array().into_iter().flatten() {
                let list = s.thread_tools.events.get_mut(&guild);
                if let Some(e) = list.and_then(|l| l.iter_mut().find(|e| r["guild_scheduled_event_id"] == e.id.as_str())) {
                    e.mine = true;
                }
            }
        });
    }

    fn set_interested(&mut self, guild: &str, id: &str, on: bool) {
        let path = format!("/guilds/{guild}/scheduled-events/{id}/users/@me");
        let request = if on { Request::put(path, json!({})) } else { Request::delete(path) };
        let (g, id) = (guild.to_owned(), id.to_owned());
        self.call(request, move |s, result, _| match result {
            Ok(_) => {
                let list = s.thread_tools.events.get_mut(&g);
                if let Some(e) = list.and_then(|l| l.iter_mut().find(|e| e.id == id))
                    && e.mine != on
                {
                    e.mine = on;
                    e.interested = if on { e.interested + 1 } else { e.interested.saturating_sub(1) };
                }
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not save that: {e}", e = e)),
        });
    }

    fn may_edit_event(&self, e: &Event) -> bool {
        let p = self.server_permissions(&e.guild);
        p & perm::MANAGE_EVENTS != 0 || p & perm::CREATE_EVENTS != 0 && e.creator.as_deref().is_some_and(|c| self.is_me(c))
    }

    fn edit_event(&mut self, guild: &str, old: Option<Event>, tx: &mut Tx) {
        let voice: Vec<(String, String)> = self
            .channels
            .get(guild)
            .into_iter()
            .flatten()
            .filter(|c| c.is_voice() && self.visible(c))
            .map(|c| (c.id.clone(), c.title()))
            .collect();
        let e = old.clone().unwrap_or_default();
        let shown = |t: Option<i64>| t.and_then(local).map_or(String::new(), |t| t.format(FORMAT).to_string());
        let places = std::iter::once((String::new(), tr("Somewhere else").to_owned())).chain(voice);
        let fields = vec![
            Field::text("name", tr("Event name"), &e.name),
            Field::choice("channel", tr("Where"), places, e.channel.as_deref().unwrap_or_default()),
            Field::text("location", tr("Place or link, if somewhere else"), e.location.as_deref().unwrap_or_default()),
            Field::text("start", tr("Starts (YYYY-MM-DD HH:MM)"), &shown(old.as_ref().map(|e| e.start))),
            Field::text("end", tr("Ends (YYYY-MM-DD HH:MM)"), &shown(e.end)),
            Field::area("about", tr("Description"), &e.about),
        ];
        let title = if old.is_some() { tr("Edit event") } else { tr("Create event") };
        let guild = guild.to_owned();
        self.open_dialog(Dialog::new(title, tr("Save"), fields, move |s, v, _| {
            let channel = Some(v.text("channel")).filter(|c| !c.is_empty());
            let location = v.text("location").trim();
            let start = typed_time(v.text("start"));
            let end = typed_time(v.text("end"));
            let wrong = if v.text("name").trim().is_empty() {
                Some(tr("Name the event."))
            } else if start.is_none() {
                Some(tr("Write the start like 2026-05-01 18:30."))
            } else if end.is_none() && (channel.is_none() || !v.text("end").trim().is_empty()) {
                Some(tr("Write the end like 2026-05-01 20:00."))
            } else if end.is_some_and(|e| Some(e) <= start) {
                Some(tr("The event must end after it starts."))
            } else if channel.is_none() && location.is_empty() {
                Some(tr("Say where the event is."))
            } else {
                None
            };
            if let Some(wrong) = wrong {
                return s.dialog_error(wrong);
            }
            let body = json!({
                "name": v.text("name").trim(),
                "description": v.text("about").trim(),
                "privacy_level": 2,
                "entity_type": if channel.is_some() { VOICE } else { EXTERNAL },
                "channel_id": channel,
                "entity_metadata": channel.is_none().then(|| json!({"location": location})),
                "scheduled_start_time": start.map(|t| t.to_rfc3339()),
                "scheduled_end_time": end.map(|t| t.to_rfc3339()),
            });
            let path = format!("/guilds/{guild}/scheduled-events");
            let request = match &old {
                Some(e) => Request::patch(format!("{path}/{}", e.id), body),
                None => Request::post(path, body),
            };
            s.submit_call(request, |s, v, _| _ = s.events_dispatch("GUILD_SCHEDULED_EVENT_UPDATE", &v));
        }), tx);
    }

    fn event_menu(&self, e: &Event) -> Vec<MenuItem> {
        let path = format!("/guilds/{}/scheduled-events/{}", e.guild, e.id);
        let status = |label: &str, to: u64| {
            let path = path.clone();
            MenuItem::new(label, move |s, _| {
                s.call(Request::patch(path.clone(), json!({"status": to})), |s, result, _| match result {
                    Ok(v) => _ = s.events_dispatch("GUILD_SCHEDULED_EVENT_UPDATE", &v),
                    Err(e) => s.overlays.notice = Some(tf!("Could not change the event: {e}", e = e)),
                })
            })
        };
        let (guild, old) = (e.guild.clone(), e.clone());
        let mut items = vec![MenuItem::new(tr("Edit event"), move |s, tx| s.edit_event(&guild, Some(old.clone()), tx))];
        items.push(if e.status == 2 { status(tr("End event"), 3) } else { status(tr("Start event"), 2) });
        if e.status == 1 {
            items.push(status(tr("Cancel event"), 4));
        }
        items.push(MenuItem::danger(tr("Delete event"), move |s, _| {
            s.call_or_notice(tr("Could not delete the event"), Request::delete(path.clone()))
        }));
        items
    }
}

fn page(s: &State, guild: &str, p: &Pal) -> El {
    let line = |t: String, color: Color| text(t).font(style(13.0, 500.0)).color(color).w_full().wrap();
    let mut list = col().w_full().max_w(sc(640.0)).gap(sc(12.0));
    if s.server_permissions(guild) & (perm::CREATE_EVENTS | perm::MANAGE_EVENTS) != 0 {
        let g = guild.to_owned();
        list = list.child(row().child(button("event-new", tr("Create event"), Tone::Primary, p, move |s, tx| s.edit_event(&g, None, tx))));
    }
    let events = s.upcoming(guild);
    if events.is_empty() {
        return list.child(text(tr("No upcoming events.")).font(style(14.0, 400.0)).color(p.muted));
    }
    for e in events {
        let when = local(e.start).map_or(String::new(), |t| i18n::date(&t, "%A, %B %-d at %H:%M"));
        let until = e.end.and_then(local).map_or(String::new(), |t| i18n::date(&t, " until %B %-d, %H:%M"));
        let place = match (&e.channel, &e.location) {
            (Some(c), _) => s.channel(c).map_or(tr("A voice channel").into(), |c| format!("♪ {}", c.title())),
            (None, Some(l)) => l.clone(),
            _ => String::new(),
        };
        let (g, id, mine) = (e.guild.clone(), e.id.clone(), e.mine);
        let mut actions = row().w_full().gap(sc(8.0)).center_y().child(
            text(tf!("{interested} interested", interested = e.interested)).font(style(13.0, 500.0)).color(p.muted).grow(1.0),
        );
        if s.may_edit_event(e) {
            let e = e.clone();
            actions = actions.child(button(format!("event-more-{id}"), tr("Manage"), Tone::Plain, p, move |s, tx| {
                let at = tx.press_point().map_or(rune::PointerPress { x: 500.0, y: 300.0 }, |p| p.window());
                s.open_menu(at, s.event_menu(&e))
            }));
        }
        actions = actions.child(button(
            format!("event-interested-{id}"),
            &if mine { format!("✓ {}", tr("Interested")) } else { tr("Interested").to_owned() },
            if mine { Tone::Primary } else { Tone::Plain },
            p,
            move |s, _| s.set_interested(&g, &id, !mine),
        ));
        list = list.child(
            col()
                .key(format!("event-{}", e.id))
                .w_full()
                .padding(sc(16.0))
                .gap(sc(6.0))
                .radius(sc(8.0))
                .fill(p.side)
                .child(line(if e.status == 2 { tr("Happening now").into() } else { format!("{when}{until}") }, if e.status == 2 { p.green } else { p.link }))
                .child(text(e.name.clone()).font(style(18.0, 700.0)).color(p.text).w_full().wrap())
                .child(line(place, p.muted))
                .children((!e.about.is_empty()).then(|| line(e.about.clone(), p.body)))
                .child(actions),
        );
    }
    list
}

pub(in crate::app) fn scene_events(s: &mut State) {
    scene_main(s);
    let event = |id: &str, name: &str, status: u64| {
        json!({"id": id, "guild_id": "100", "name": name, "description": "Bring a shader you like.", "status": status,
            "scheduled_start_time": "2027-02-03T18:30:00+00:00", "scheduled_end_time": "2027-02-03T20:00:00+00:00",
            "entity_metadata": {"location": "Town hall, room 2"}, "user_count": 12})
    };
    for v in [event("1", "Demo night", 1), event("2", "Office hours", 2)] {
        s.events_dispatch("GUILD_SCHEDULED_EVENT_CREATE", &v);
    }
    s.open_page("Events", |s, p| page(s, "100", p));
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    fn event(id: &str, start: &str) -> Value {
        json!({"id": id, "guild_id": "100", "name": id, "status": 1, "scheduled_start_time": start, "user_count": 1})
    }

    #[test]
    fn events_stay_in_order_and_count_interest_once() {
        let (mut s, mut rx) = testing::state();
        let me = s.session.me.as_ref().unwrap().id.clone();
        s.events_dispatch("GUILD_SCHEDULED_EVENT_CREATE", &event("b", "2027-02-01T00:00:00Z"));
        s.events_dispatch("GUILD_SCHEDULED_EVENT_CREATE", &event("a", "2027-01-01T00:00:00Z"));
        assert_eq!(s.upcoming("100").iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        s.set_interested("100", "a", true);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PUT", "/guilds/100/scheduled-events/a/users/@me"));
        s.answer_call(id, Ok(Value::Null), &mut Tx::default());
        s.events_dispatch("GUILD_SCHEDULED_EVENT_USER_ADD", &json!({"guild_id": "100", "guild_scheduled_event_id": "a", "user_id": me}));
        assert_eq!((s.upcoming("100")[0].interested, s.upcoming("100")[0].mine), (2, true));
        let mut done = event("a", "2027-01-01T00:00:00Z");
        done["status"] = json!(3);
        s.events_dispatch("GUILD_SCHEDULED_EVENT_UPDATE", &done);
        assert_eq!(s.upcoming("100").len(), 1);
        s.events_dispatch("GUILD_SCHEDULED_EVENT_DELETE", &json!({"guild_id": "100", "id": "b"}));
        assert!(s.upcoming("100").is_empty());
    }

    #[test]
    fn an_edited_event_sends_its_place_and_times() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.edit_event("100", None, &mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "an empty form isn't sent");
        let old = Event {
            id: "a".into(),
            guild: "100".into(),
            name: "Party".into(),
            location: Some("Here".into()),
            start: 1_800_000_000,
            end: Some(1_800_003_600),
            status: 1,
            ..Default::default()
        };
        s.edit_event("100", Some(old), &mut tx);
        s.submit_dialog(&mut tx);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        let body = r.body.unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PATCH", "/guilds/100/scheduled-events/a"));
        assert_eq!((body["entity_type"].as_u64(), &body["channel_id"], &body["entity_metadata"]["location"]), (Some(3), &Value::Null, &json!("Here")));
        assert_eq!(crate::model::epoch_seconds(body["scheduled_start_time"].as_str().unwrap()), Some(1_800_000_000));
    }
}
