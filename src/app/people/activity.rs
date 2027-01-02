//! What local apps are doing, shown on the account next to its custom status.

use super::*;
use crate::presence;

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
    seen: Option<(u64, bool)>,
    /// Something they need has loaded.
    stale: bool,
    /// The song we listen to along with someone.
    song: Option<Value>,
    sent: Vec<Value>,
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
    /// The activities the gateway is told of.
    pub(super) fn shared_activities(&self) -> &[Value] {
        &self.people.activities.sent
    }

    /// Follows the local apps, and says when the status has to be announced again.
    pub(super) fn activities_tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        let share = crate::config::get().rich_presence;
        if !self.is_behind() && self.people.activities.sharing != Some(share) {
            self.people.activities.sharing = Some(share);
            presence::share(share);
        }
        let state = (presence::revision(), self.is_behind());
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
        // Only the account in front plays.
        let mut wanted = if state.1 { Vec::new() } else { self.describe(presence::current()) };
        wanted.extend(self.people.activities.song.clone());
        let shared = &mut self.people.activities;
        if shared.sent == wanted {
            return false;
        }
        shared.sent = wanted;
        shared.sent_at = now;
        true
    }

    /// Activities as the gateway takes them. Those of apps still being looked up are left out.
    fn describe(&mut self, current: Vec<(String, Value)>) -> Vec<Value> {
        current.iter().filter_map(|(app, activity)| self.describe_one(app, activity)).collect()
    }

    fn describe_one(&mut self, app: &str, a: &Value) -> Option<Value> {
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
        if let Some(size) = a["party"]["size"].as_array().filter(|s| s.len() == 2 && s.iter().all(Value::is_u64)) {
            out["party"] = json!({"id": words(&a["party"], "id", 128).unwrap_or_else(|| app.into()), "size": size});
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
        let current = || vec![("77".to_owned(), activity.clone())];
        assert!(s.describe(current()).is_empty(), "its name isn't known yet");
        let calls: Vec<_> = std::iter::from_fn(|| testing::next_call(&mut rx)).collect();
        let paths: Vec<&str> = calls.iter().map(|c| c.1.path.as_str()).collect();
        assert_eq!(paths, ["/applications/77/rpc", "/oauth2/applications/77/assets", "/applications/77/external-assets"]);
        s.answer_call(calls[0].0, Ok(json!({"id": "77", "name": "Zed"})), &mut tx);
        s.answer_call(calls[1].0, Ok(json!([{"id": "5", "type": 1, "name": "rust"}])), &mut tx);
        s.answer_call(calls[2].0, Ok(json!([{"url": "https://x.example/a.png", "external_asset_path": "external/abc/a.png"}])), &mut tx);
        assert_eq!(s.describe(current()), [json!({"name": "Zed", "type": 0, "application_id": "77", "details": "Editing main.rs",
            "timestamps": {"start": 1_700_000_000_000_u64},
            "assets": {"large_image": "5", "large_text": "Rust", "small_image": "mp:external/abc/a.png"},
            "party": {"id": "p", "size": [1, 4]},
            "buttons": ["Look"], "metadata": {"button_urls": ["https://x.example"]}})]);
        assert!(testing::next_call(&mut rx).is_none(), "nothing is asked for twice");
    }
}
