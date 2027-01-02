//! What local apps are doing, shown on the account next to its custom status.

use super::*;
use crate::games::{self, Game};
use crate::presence::{self, Reported};
use crate::app::settings::screen::{para, switch};
use party::flag;

/// Discord takes five status changes in 20 seconds; the rest is left for ours.
const EVERY: f64 = 6.0;

/// What Discord knows of an app that shares its activity.
#[derive(Default)]
struct App {
    name: String,
    /// Ids of its pictures, by name.
    pictures: HashMap<String, String>,
    /// Requests on their way.
    waiting: u8,
}

#[derive(Default)]
pub struct Activities {
    apps: HashMap<String, App>,
    /// Pictures from the web, as Discord's proxy names them; `None` when it doesn't.
    proxied: HashMap<String, Option<String>>,
    /// Whether the local socket was asked for.
    sharing: Option<bool>,
    /// The account the apps are told of.
    told: String,
    /// Names of games not to show, as in the configuration.
    hidden: Vec<String>,
    /// The revision, and whether we're in the background, private and looking for games.
    seen: Option<(u64, bool, bool, bool)>,
    /// Something they need has loaded.
    pub(super) stale: bool,
    /// The song we listen to along with someone.
    song: Option<Value>,
    pub(super) sent: Vec<Value>,
    sent_at: f64,
}

/// `v`'s text under `key`, short enough for Discord.
fn words(v: &Value, key: &str, most: usize) -> Option<Value> {
    let text = v[key].as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().take(most).collect::<String>().into())
}

fn web(url: &str) -> bool {
    url.len() <= 256 && (url.starts_with("https://") || url.starts_with("http://"))
}

impl Activities {
    /// Shows this song, or none; it goes out with the next change Discord takes.
    pub(super) fn set_song(&mut self, song: Option<Value>) {
        if self.song != song {
            self.song = song;
            self.stale = true;
        }
    }

    #[cfg(test)]
    pub(super) fn song(&self) -> Option<&Value> {
        self.song.as_ref()
    }
}

impl State {
    /// The name of an app that connected here, if Discord told it.
    pub(super) fn local_app_name(&self, app: &str) -> Option<&str> {
        self.people.activities.apps.get(app).map(|a| a.name.as_str()).filter(|n| !n.is_empty())
    }

    /// The activities the gateway is told of.
    pub(super) fn shared_activities(&self) -> &[Value] {
        &self.people.activities.sent
    }

    /// Follows the local apps, and says when the status has to be announced again.
    pub(super) fn activities_tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        let cfg = crate::config::get();
        let share = cfg.rich_presence;
        if !self.is_behind() && self.people.activities.sharing != Some(share) {
            self.people.activities.sharing = Some(share);
            presence::share(share);
        }
        let detect = self.looks_for_games(&cfg);
        if !self.is_behind() {
            // The overlay needs to know of games too, but shows them to nobody.
            games::watch(detect || (cfg.overlay && self.session.me.is_some()));
        }
        if self.people.activities.hidden != cfg.hidden_games {
            self.people.activities.hidden.clone_from(&cfg.hidden_games);
            self.people.activities.stale = true;
        }
        let state = (presence::revision(), self.is_behind(), self.hides_activity(), detect);
        if state.1 {
            self.people.activities.told.clear();
        } else if let Some(me) = self.session.me.as_ref().filter(|me| self.people.activities.told != me.id) {
            presence::set_user(json!({"id": me.id, "username": me.username, "global_name": me.global_name, "discriminator": "0", "avatar": me.avatar, "bot": false, "flags": 0, "premium_type": me.premium_type}));
            self.people.activities.told = me.id.clone();
        }
        let shared = &mut self.people.activities;
        if (shared.seen == Some(state) && !shared.stale) || !self.session.online {
            return false;
        }
        if now - shared.sent_at < EVERY {
            tx.wake_after(std::time::Duration::from_secs_f64(EVERY - (now - shared.sent_at)));
            return false;
        }
        shared.seen = Some(state);
        shared.stale = false;
        // Only the account in front plays, and games found for the overlay alone stay here.
        let running = if detect { games::current() } else { Vec::new() };
        let wanted = if state.1 { Vec::new() } else { self.wanted_activities(&presence::current(), running) };
        let shared = &mut self.people.activities;
        if shared.sent == wanted {
            return false;
        }
        shared.sent = wanted;
        shared.sent_at = now;
        true
    }

    /// Nobody sees what an invisible account plays, and one that hides its activity says so in
    /// its settings, which have to be known first.
    fn looks_for_games(&self, cfg: &Config) -> bool {
        cfg.detect_games
            && self.session.me.is_some()
            && self.synced(settings_proto::Kind::General).is_some()
            && !self.hides_activity()
            && self.own_status() != "invisible"
    }

    /// What the account shows: what apps report, a game that reports nothing, and the song we
    /// listen to along with someone. `running` are the games found here that may be shown.
    fn wanted_activities(&mut self, reported: &[Reported], running: Vec<Game>) -> Vec<Value> {
        if self.hides_activity() {
            return Vec::new();
        }
        let mut list = self.describe(reported);
        // An app being looked up may turn out to be the game; its answer brings us back here.
        if self.people.activities.apps.values().all(|a| a.waiting == 0) {
            list.extend(game_to_show(running, &list, &self.people.activities.hidden));
        }
        list.extend(self.people.activities.song.clone());
        list
    }

    /// The names of the games running here, for the overlay, and whether all of them are known.
    /// Asks Discord nothing: an account that hides its activity doesn't tell it of apps either.
    pub(in crate::app) fn games_here(&self, reported: &[Reported], running: Vec<Game>) -> (game_overlay::Running, bool) {
        let mut here = game_overlay::Running { found: running.into_iter().map(|g| g.name).collect(), reported: Vec::new() };
        let mut known = true;
        // Listening to something or watching it isn't playing, nor is being connected.
        let plays = |a: &Value| a.is_object() && !matches!(a["type"].as_u64(), Some(2 | 3));
        for Reported { app, activity, .. } in reported.iter().filter(|r| plays(&r.activity)) {
            let looked_up = self.people.activities.apps.get(app).filter(|a| a.waiting == 0);
            let name = words(activity, "name", 128).and_then(|n| n.as_str().map(str::to_owned));
            match name.or_else(|| looked_up.map(|a| a.name.clone()).filter(|n| !n.is_empty())) {
                Some(name) => here.reported.push(name),
                None if looked_up.is_some() || self.hides_activity() => {
                    here.reported.push(tf!("App {id}", id = app));
                    known &= looked_up.is_some();
                }
                // Sharing it looks up the name.
                None => known = false,
            }
        }
        (here, known)
    }

    /// Activities as the gateway takes them. Those of apps still being looked up are left out.
    fn describe(&mut self, current: &[Reported]) -> Vec<Value> {
        current.iter().filter(|r| r.activity.is_object()).filter_map(|r| self.describe_one(r)).collect()
    }

    fn describe_one(&mut self, told: &Reported) -> Option<Value> {
        let (app, a) = (told.app.as_str(), &told.activity);
        if !self.people.activities.apps.contains_key(app) {
            self.look_up(app);
        }
        self.proxy(app, a);
        let shared = &self.people.activities;
        let known = shared.apps.get(app).filter(|k| k.waiting == 0)?;
        let name = words(a, "name", 128).unwrap_or_else(|| known.name.clone().into());
        if name.as_str().is_none_or(str::is_empty) {
            return None;
        }
        let kind = a["type"].as_u64().filter(|k| matches!(k, 0 | 2 | 3 | 5)).unwrap_or(0);
        let mut out = json!({"name": name, "type": kind, "application_id": app});
        for (key, most) in [("details", 128), ("state", 128)] {
            if let Some(text) = words(a, key, most) {
                out[key] = text;
            }
        }
        for key in ["details_url", "state_url"] {
            if let Some(url) = a[key].as_str().filter(|u| web(u)) {
                out[key] = url.into();
            }
        }
        if a["status_display_type"].is_u64() {
            out["status_display_type"] = a["status_display_type"].clone();
        }
        for key in ["start", "end"] {
            // Older apps give seconds.
            if let Some(t) = a["timestamps"][key].as_u64().filter(|t| *t > 0) {
                out["timestamps"][key] = if t < 100_000_000_000 { t * 1000 } else { t }.into();
            }
        }
        for (picture, text) in [("large_image", "large_text"), ("small_image", "small_text")] {
            let Some(wanted) = a["assets"][picture].as_str() else { continue };
            let id = if web(wanted) {
                shared.proxied.get(wanted).cloned().flatten()
            } else if wanted.starts_with("mp:") || wanted.parse::<u64>().is_ok() {
                Some(wanted.to_owned())
            } else {
                known.pictures.get(&wanted.to_lowercase()).cloned()
            };
            if let Some(id) = id {
                out["assets"][picture] = id.into();
                if let Some(text) = words(&a["assets"], text, 128) {
                    out["assets"][picture.replace("image", "text")] = text;
                }
            }
        }
        let party = words(&a["party"], "id", 128);
        if let Some(size) = a["party"]["size"].as_array().filter(|s| s.len() == 2 && s.iter().all(Value::is_u64)) {
            out["party"] = json!({"id": party.clone().unwrap_or_else(|| app.into()), "size": size});
        } else if let Some(id) = &party {
            out["party"] = json!({"id": id});
        }
        // The flags say what others may do; Discord keeps the secrets and hands them to who may.
        let mut flags = if a["instance"] == true { flag::INSTANCE } else { 0 };
        if let Some(secret) = told.secrets.join.as_ref().filter(|_| party.is_some()) {
            out["secrets"]["join"] = secret.expose().into();
            flags |= flag::JOIN;
            if a["party"]["privacy"] == 1 {
                flags |= self.open_to();
            }
        }
        if let Some(secret) = &told.secrets.spectate {
            out["secrets"]["spectate"] = secret.expose().into();
            flags |= flag::SPECTATE;
        }
        if flags != 0 {
            out["flags"] = flags.into();
        }
        let buttons: Vec<(Value, &str)> = a["buttons"].as_array().into_iter().flatten()
            .filter_map(|b| Some((words(b, "label", 32)?, b["url"].as_str().filter(|u| web(u))?))).take(2).collect();
        if !buttons.is_empty() {
            out["buttons"] = buttons.iter().map(|b| b.0.clone()).collect();
            out["metadata"] = json!({"button_urls": buttons.iter().map(|b| b.1).collect::<Vec<_>>()});
        }
        Some(out)
    }

    /// Asks for the name and the pictures of an app, once.
    fn look_up(&mut self, app: &str) {
        self.people.activities.apps.insert(app.to_owned(), App { waiting: 2, ..Default::default() });
        let done = |s: &mut State, app: &str, take: &dyn Fn(&mut App)| {
            let shared = &mut s.people.activities;
            if let Some(known) = shared.apps.get_mut(app) {
                take(known);
                known.waiting -= 1;
                shared.stale = true;
            }
        };
        let id = app.to_owned();
        self.call(Request::get(format!("/applications/{app}/rpc")), move |s, result, _| {
            let name = result.ok().and_then(|v| v["name"].as_str().map(str::to_owned)).unwrap_or_default();
            done(s, &id, &|k| k.name.clone_from(&name));
        });
        let id = app.to_owned();
        self.call(Request::get(format!("/oauth2/applications/{app}/assets")), move |s, result, _| {
            let list = result.unwrap_or_default();
            done(s, &id, &|k| {
                k.pictures = list.as_array().into_iter().flatten()
                    .filter_map(|p| Some((p["name"].as_str()?.to_lowercase(), p["id"].as_str()?.to_owned()))).collect();
            });
        });
    }

    /// Has Discord fetch the pictures an activity takes from the web.
    fn proxy(&mut self, app: &str, a: &Value) {
        const MOST: usize = 500;
        let shared = &mut self.people.activities;
        if shared.proxied.len() > MOST {
            shared.proxied.clear();
        }
        let mut urls: Vec<String> = Vec::new();
        for key in ["large_image", "small_image"] {
            if let Some(url) = a["assets"][key].as_str().filter(|u| web(u))
                && !shared.proxied.contains_key(url)
            {
                shared.proxied.insert(url.to_owned(), None);
                urls.push(url.to_owned());
            }
        }
        if urls.is_empty() {
            return;
        }
        self.call(Request::post(format!("/applications/{app}/external-assets"), json!({"urls": urls})), |s, result, _| {
            // Without its picture the activity is still worth showing.
            let Ok(list) = result else { return };
            for found in list.as_array().into_iter().flatten() {
                if let (Some(url), Some(path)) = (found["url"].as_str(), found["external_asset_path"].as_str()) {
                    s.people.activities.proxied.insert(url.to_owned(), Some(format!("mp:{path}")));
                }
            }
            s.people.activities.stale = true;
        });
    }
}

/// The game to show: the last started that isn't hidden, unless it tells what it's doing itself.
fn game_to_show(running: Vec<Game>, told: &[Value], hidden: &[String]) -> Option<Value> {
    let game = running.into_iter().rev().find(|g| !hidden.contains(&g.name))?;
    let tells = |a: &Value| a["application_id"] == game.id.as_str() || a["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&game.name));
    (!told.iter().any(tells))
        .then(|| json!({"name": game.name, "type": 0, "application_id": game.id, "timestamps": {"start": game.since}}))
}

/// The privacy settings about what runs here: whether apps and games show, and which games don't.
pub(in crate::app) fn settings_rows(p: &Pal) -> Vec<El> {
    let cfg = crate::config::get();
    let mut rows = vec![
        flag_row(
            "rich-presence",
            tr("Activity from local apps"),
            tr("Shows on your account what games and players on this computer report."),
            cfg.rich_presence,
            p,
            |c| c.rich_presence = !c.rich_presence,
        ),
        flag_row(
            "detect-games",
            tr("Find running games"),
            tr("Looks for running games that don't report themselves, and shows the last one started. Nothing else that runs here is sent."),
            cfg.detect_games,
            p,
            |c| c.detect_games = !c.detect_games,
        ),
    ];
    if cfg.detect_games {
        let running = games::current();
        let names = running.iter().map(|g| g.name.as_str()).collect();
        rows.extend(game_rows("game", names, &cfg.hidden_games, p, |name| tf!("Show {name} on your account", name = name), |c| &mut c.hidden_games));
    }
    rows
}

/// A switch for each running or hidden game, off for the hidden ones. `label` says what it turns on.
pub(in crate::app) fn game_rows<'a>(
    key: &str,
    running: Vec<&'a str>,
    hidden: &'a [String],
    p: &Pal,
    label: fn(&str) -> String,
    list: fn(&mut Config) -> &mut Vec<String>,
) -> Vec<El> {
    let mut names = running;
    names.extend(hidden.iter().map(String::as_str));
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return vec![para(tr("No game found. Start one to choose whether it's shown."), p).py(sc(12.0))];
    }
    let row_of = |name: &str| {
        let game = name.to_owned();
        let shown = !hidden.iter().any(|h| h == name);
        let control = switch(format!("{key}-{name}"), &label(name), shown, p, move |s, _| {
            tweak(s, |c| {
                let list = list(c);
                match list.iter().position(|h| *h == game) {
                    Some(at) => _ = list.remove(at),
                    None => list.push(game.clone()),
                }
            })
        });
        setting_row(name, "", p, control)
    };
    names.into_iter().map(row_of).collect()
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn an_activity_gets_its_apps_name_and_pictures_and_loses_what_discord_refuses() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let activity = json!({"details": "Editing main.rs", "state": "", "type": 4, "timestamps": {"start": 1_700_000_000},
            "assets": {"large_image": "Rust", "large_text": "Rust", "small_image": "https://x.example/a.png"},
            "party": {"id": "p", "size": [1, 4]}, "secrets": {"join": "s"},
            "buttons": [{"label": "Look", "url": "https://x.example"}, {"label": "Bad", "url": "file:///etc/passwd"}]});
        let current = [presence::testing::reported("77", activity, &[])];
        assert!(s.describe(&current).is_empty(), "its name isn't known yet");
        let calls: Vec<_> = std::iter::from_fn(|| testing::next_call(&mut rx)).collect();
        let paths: Vec<&str> = calls.iter().map(|c| c.1.path.as_str()).collect();
        assert_eq!(paths, ["/applications/77/rpc", "/oauth2/applications/77/assets", "/applications/77/external-assets"]);
        s.answer_call(calls[0].0, Ok(json!({"id": "77", "name": "Zed"})), &mut tx);
        s.answer_call(calls[1].0, Ok(json!([{"id": "5", "type": 1, "name": "rust"}])), &mut tx);
        s.answer_call(calls[2].0, Ok(json!([{"url": "https://x.example/a.png", "external_asset_path": "external/abc/a.png"}])), &mut tx);
        assert_eq!(s.describe(&current), [json!({"name": "Zed", "type": 0, "application_id": "77", "details": "Editing main.rs",
            "timestamps": {"start": 1_700_000_000_000_u64},
            "assets": {"large_image": "5", "large_text": "Rust", "small_image": "mp:external/abc/a.png"},
            "party": {"id": "p", "size": [1, 4]}, "secrets": {"join": "s"}, "flags": 2,
            "buttons": ["Look"], "metadata": {"button_urls": ["https://x.example"]}})]);
        assert!(testing::next_call(&mut rx).is_none(), "nothing is asked for twice");
    }

    #[test]
    fn an_activity_says_what_others_may_do_only_with_what_it_takes() {
        let (mut s, _rx) = testing::state();
        s.people.activities.apps.insert("77".into(), App { name: "Rift".into(), ..Default::default() });
        let mut flags = |activity: Value| {
            let shown = s.describe(&[presence::testing::reported("77", activity, &[])]).remove(0);
            (shown["flags"].as_u64().unwrap_or(0), shown["party"]["id"].clone(), shown["secrets"].clone())
        };
        assert_eq!(flags(json!({"party": {"id": "p"}, "instance": true})), (flag::INSTANCE, json!("p"), Value::Null));
        assert_eq!(flags(json!({"party": {"size": [1, 2]}, "secrets": {"join": "s"}})), (0, json!("77"), Value::Null), "no party to join");
        assert_eq!(flags(json!({"secrets": {"spectate": "w"}})), (flag::SPECTATE, Value::Null, json!({"spectate": "w"})));
        let open = json!({"party": {"id": "p", "privacy": 1}, "secrets": {"join": "s"}});
        assert_eq!(flags(open.clone()).0, flag::JOIN, "who may walk in isn't known yet");
        // Friends may by default; people in the same voice channel were ruled out.
        let (mut all, mut privacy) = (crate::proto::Msg::default(), crate::proto::Msg::default());
        privacy.set(2, crate::proto::Wire::Bytes(Vec::new()));
        all.set_msg(8, &privacy);
        settings_proto::set_for_test(&mut s, settings_proto::Kind::General, all);
        let shown = s.describe(&[presence::testing::reported("77", open, &[])]).remove(0);
        assert_eq!(shown["flags"], flag::JOIN | flag::FRIENDS);
    }

    #[test]
    fn a_found_game_shows_unless_hidden_or_reported_by_itself() {
        let game = |id: &str, name: &str, since| Game { id: id.into(), name: name.into(), since };
        let running = || vec![game("1", "Overwatch", 1000), game("2", "Factorio", 2000)];
        let shown = |told: &[Value], hidden: &[&str]| {
            let hidden: Vec<String> = hidden.iter().map(|h| (*h).to_owned()).collect();
            game_to_show(running(), told, &hidden).map(|a| a["name"].as_str().unwrap().to_owned())
        };
        assert_eq!(game_to_show(running(), &[], &[]), Some(json!({"name": "Factorio", "type": 0, "application_id": "2", "timestamps": {"start": 2000}})));
        assert_eq!(shown(&[], &["Factorio"]).as_deref(), Some("Overwatch"));
        assert_eq!(shown(&[], &["Factorio", "Overwatch"]), None);
        assert_eq!(shown(&[json!({"name": "FACTORIO", "application_id": "99"})], &[]), None, "the game tells more itself");
        assert_eq!(shown(&[json!({"name": "Zed", "application_id": "77"})], &[]).as_deref(), Some("Factorio"), "an editor isn't the game");
        assert_eq!(shown(&[json!({"name": "Factorio", "application_id": "2"})], &[]), None, "nor is an older one added next to it");
    }

    #[test]
    fn an_account_that_hides_its_activity_shares_none() {
        let (mut s, mut rx) = testing::state();
        s.session.online = true;
        s.people.activities.apps.insert("77".into(), App { name: "Zed".into(), ..Default::default() });
        let report = [presence::testing::reported("77", json!({"details": "x"}), &[])];
        s.people.activities.set_song(Some(json!({"name": "Spotify", "type": 2})));
        assert_eq!(s.wanted_activities(&report, Vec::new()).len(), 2);
        for (value, private) in [(vec![], true), (vec![8, 1], false)] {
            let mut status = crate::proto::Msg::default();
            status.set(3, crate::proto::Wire::Bytes(value));
            let mut all = crate::proto::Msg::default();
            all.set_msg(11, &status);
            use base64::Engine;
            let all = base64::engine::general_purpose::STANDARD.encode(all.encode());
            let data = json!({"user_settings_proto": all});
            s.synced_dispatch("READY", &data);
            s.presence_dispatch("READY", &data);
            assert_eq!(s.wanted_activities(&report, Vec::new()).is_empty(), private);
        }
        while rx.try_recv().is_ok() {}
    }

    #[test]
    fn the_overlay_knows_games_by_name() {
        let (mut s, mut rx) = testing::state();
        let running = || vec![Game { id: "2".into(), name: "Factorio".into(), since: 2000 }];
        let told = presence::testing::reported;
        let reported = [
            told("66", Value::Null, &[]),
            told("77", json!({"details": "x"}), &[]),
            told("88", json!({"name": "Songs", "type": 2}), &[]),
            told("99", json!({"name": "Doom"}), &[]),
        ];
        let named = |s: &State| {
            let (here, known) = s.games_here(&reported, running());
            assert_eq!(here.found, ["Factorio"]);
            (here.reported.join(", "), known)
        };
        assert_eq!(named(&s), ("Doom".to_owned(), false), "its name is on the way");
        s.people.own.private = true;
        assert_eq!(named(&s), ("App 77, Doom".to_owned(), false));
        assert!(testing::next_call(&mut rx).is_none(), "nothing is asked for the overlay");
        s.people.activities.apps.insert("77".into(), App::default());
        assert_eq!(named(&s), ("App 77, Doom".to_owned(), true), "Discord doesn't know it");
        s.people.activities.apps.insert("77".into(), App { name: "Zed".into(), ..Default::default() });
        assert_eq!(named(&s), ("Zed, Doom".to_owned(), true));
    }

    #[test]
    fn games_are_only_looked_for_when_they_may_be_shown() {
        let cfg = Config { detect_games: true, ..Default::default() };
        let (mut s, _rx) = testing::state();
        assert!(!s.looks_for_games(&cfg), "the account's settings aren't known yet");
        s.synced_dispatch("READY", &json!({"user_settings_proto": ""}));
        assert!(s.looks_for_games(&cfg));
        assert!(!s.looks_for_games(&Config::default()), "off unless turned on");
        s.people.own.status = "invisible".into();
        assert!(!s.looks_for_games(&cfg));
        s.people.own.status = "online".into();
        s.people.own.private = true;
        assert!(!s.looks_for_games(&cfg));
        s.people.own.private = false;
        s.session.me = None;
        assert!(!s.looks_for_games(&cfg), "logged out");
    }
}
