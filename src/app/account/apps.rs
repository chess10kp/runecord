//! Apps and websites that may use the account, and taking that back.

use super::scopes;
use super::settings::fetched;
use super::*;
use crate::app::settings::screen::{card, link, para, strong};

/// An app the user let in, with what it may do.
pub(in crate::app) struct Grant {
    /// What removing it takes; `None` when Discord left it out.
    id: Option<String>,
    app: String,
    name: String,
    description: String,
    icon: Option<String>,
    scopes: Vec<String>,
    /// Some of what it may do couldn't be read.
    unclear: bool,
}

/// Keeps entries with parts missing: leaving one out would hide an app that has access.
fn read(v: &Value) -> Result<Vec<Grant>, String> {
    let list = v.as_array().ok_or_else(|| tr("Discord's answer made no sense.").to_owned())?;
    let grants = list.iter().map(|v| {
        let app = &v["application"];
        let part = |k: &str| app[k].as_str().unwrap_or_default().trim().to_owned();
        let name = Some(part("name")).filter(|n| !n.is_empty());
        let icon = app["icon"].as_str().filter(|h| !h.is_empty());
        let listed = v["scopes"].as_array();
        let scopes: Vec<String> = listed.into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
        Grant {
            id: v["id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned),
            icon: icon.map(|hash| format!("https://cdn.discordapp.com/app-icons/{}/{hash}.png?size=64", part("id"))),
            app: part("id"),
            name: name.unwrap_or_else(|| tr("Unknown app").to_owned()),
            description: part("description"),
            unclear: listed.is_none_or(|l| l.len() != scopes.len()),
            scopes,
        }
    });
    Ok(grants.collect())
}

impl State {
    pub(super) fn load_apps(&mut self) {
        // A new try shows that it is under way.
        if matches!(self.account.apps, Some(Err(_))) {
            self.account.apps = None;
        }
        self.call(Request::get("/oauth2/tokens"), |s, result, _| s.account.apps = Some(result.and_then(|v| read(&v))));
    }

    /// An app was let in or removed somewhere else.
    pub(super) fn apps_dispatch(&mut self, kind: &str) {
        if matches!(kind, "OAUTH2_TOKEN_CREATE" | "OAUTH2_TOKEN_DELETE") && self.settings_page() == Some(SettingsPage::Apps) {
            self.load_apps();
        }
    }

    fn ask_deauthorize(&mut self, id: &str, tx: &mut Tx) {
        let Some(Ok(list)) = &self.account.apps else { return };
        let Some(grant) = list.iter().find(|g| g.id.as_deref() == Some(id)) else { return };
        let name = grant.name.clone();
        let mut ask = tf!("{name} loses the access to your account shown here. What it already saved about you stays with it, and a bot or webhook it added to a server stays there. To use it again, you have to authorize it again.", name = name);
        if grant.scopes.iter().any(|s| s == "applications.commands") {
            ask = format!("{ask} {}", tr("If you added its commands to your account, they go too."));
        }
        let id = id.to_owned();
        self.open_dialog(Dialog::confirm(tf!("Deauthorize {name}?", name = name), ask, tr("Deauthorize"), move |s, _, _| {
            let (id, name) = (id.clone(), name.clone());
            s.submit_call(Request::delete(format!("/oauth2/tokens/{id}")), move |s, _, _| {
                if let Some(Ok(list)) = &mut s.account.apps {
                    list.retain(|g| g.id.as_ref() != Some(&id));
                }
                s.toast(tf!("{name} lost this access to your account", name = name));
                s.load_apps();
            });
        }), tx);
    }
}

fn grant_view(s: &State, n: usize, g: &Grant, p: &Pal) -> El {
    let allowed = |words: String| {
        row()
            .w_full()
            .gap(sc(8.0))
            .child(text("•").font(style(14.0, 400.0)).color(p.muted))
            .child(text(words).font(style(14.0, 400.0)).color(p.body).w(0.0).grow(1.0).min_w(0.0).wrap_anywhere())
    };
    let may = (!g.scopes.is_empty()).then(|| {
        col().w_full().gap(sc(4.0)).child(field_label(tr("It can"), p)).children(scopes::allowed(&g.scopes).into_iter().map(allowed))
    });
    let note = if g.unclear {
        Some(tr("Discord's answer left out some of what it may do, so it may be able to do more than is shown here."))
    } else {
        g.scopes.is_empty().then(|| tr("Discord lists no permissions for it."))
    };
    let end = match g.id.clone() {
        Some(id) => row().child(
            button(format!("app-revoke-{id}"), tr("Deauthorize"), Tone::Danger, p, move |s, tx| s.ask_deauthorize(&id, tx))
                .label(tf!("Deauthorize {name}", name = g.name)),
        ),
        None => para(tr("Discord's answer left out what it takes to deauthorize this app here. Use Discord's own app or website for it."), p),
    };
    card(p)
        .key(g.id.as_ref().map_or_else(|| format!("app-unknown-{n}"), |id| format!("app-{id}")))
        .role("group")
        .label(g.name.clone())
        .padding(sc(16.0))
        .gap(sc(12.0))
        .child(
            row()
                .w_full()
                .gap(sc(12.0))
                .center_y()
                .child(avatar(s, &g.name, &g.app, 44.0, g.icon.clone(), p))
                .child(strong(&g.name, p).w(0.0).grow(1.0).min_w(0.0).max_lines(1)),
        )
        .children((!g.description.is_empty()).then(|| para(g.description.clone(), p).wrap_anywhere()))
        .children(may)
        .children(note.map(|words| para(words, p)))
        .child(end)
}

pub(in crate::app) fn page(s: &State, p: &Pal) -> El {
    let out = col()
        .w_full()
        .gap(sc(12.0))
        .child(para(tr("Apps and websites you gave access to your Discord account. Services you linked to show on your profile are under Connections."), p))
        .child(row().child(link("apps-connections", tr("Open Connections"), p.link, |s, _| s.open_settings_page(SettingsPage::Connections)).px(0.0)));
    match fetched(&s.account.apps, SettingsPage::Apps, p) {
        Err(note) => out.child(note),
        Ok(list) if list.is_empty() => out.child(para(tr("No apps can use your account."), p)),
        Ok(list) => out
            .child(para(tr("Discord lists only the newest access you gave each app. An earlier one may have allowed more."), p))
            .children(list.iter().enumerate().map(|(n, g)| grant_view(s, n, g, p))),
    }
}

pub(in crate::app) fn scene_apps(s: &mut State) {
    scene_main(s);
    s.open_settings_page(SettingsPage::Apps);
    let grants = json!([
        {"id": "1", "scopes": ["identify", "guilds", "email", "connections"],
            "application": {"id": "11", "name": "Level Tracker", "icon": null, "description": "Keeps your levels from every server in one place."}},
        {"id": "2", "scopes": ["applications.commands"],
            "application": {"id": "12", "name": "Reminders of the Northern Reaches and Beyond", "icon": null, "description": ""}},
        {"id": "3", "scopes": ["sdk.social_layer", "a_permission.runecord_has_never_heard_of.write"],
            "application": {"id": "13", "name": "Starfall", "icon": null, "description": "A co-op game about landing on things."}}]);
    s.account.apps = Some(read(&grants));
}

pub(in crate::app) fn scene_incomplete(s: &mut State) {
    scene_apps(s);
    let grants = json!([
        {"scopes": ["identify"], "application": {"id": "11", "name": "Level Tracker"}},
        {"id": "2", "scopes": "identify", "application": {"id": "12", "name": "Starfall"}},
        {"id": "3", "scopes": ["email", 7]}]);
    s.account.apps = Some(read(&grants));
}

pub(in crate::app) fn scene_loading(s: &mut State) {
    scene_apps(s);
    s.account.apps = None;
}

pub(in crate::app) fn scene_empty(s: &mut State) {
    scene_apps(s);
    s.account.apps = Some(Ok(Vec::new()));
}

pub(in crate::app) fn scene_error(s: &mut State) {
    scene_apps(s);
    s.account.apps = Some(Err("HTTP 503: upstream connect error".into()));
}

pub(in crate::app) fn scene_deauthorize(s: &mut State) {
    scene_apps(s);
    s.ask_deauthorize("2", &mut Tx::default());
}

pub(in crate::app) fn scene_refused(s: &mut State) {
    scene_deauthorize(s);
    s.dialog_error("HTTP 503: upstream connect error");
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    fn names(s: &State) -> Vec<&str> {
        match &s.account.apps {
            Some(Ok(list)) => list.iter().map(|g| g.name.as_str()).collect(),
            _ => Vec::new(),
        }
    }

    fn grants() -> Value {
        json!([{"id": "1", "scopes": ["identify"], "application": {"id": "11", "name": "Tracker"}},
            {"id": "2", "scopes": [], "application": {"id": "12", "name": "Starfall"}}])
    }

    fn texts(s: State) -> Vec<String> {
        let mut rt = rune::Runtime::new(s, view, (1040.0, 1600.0), rune::Env::new(true, 1.0));
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    #[test]
    fn each_app_shows_what_it_may_do_and_unknown_permissions_keep_their_name() {
        let mut s = State::default();
        scene_apps(&mut s);
        let shown = texts(s);
        for words in ["Level Tracker", "See your email address and whether it's verified", "Starfall", "Another permission: a_permission.runecord_has_never_heard_of.write"] {
            assert!(shown.iter().any(|t| t == words), "{words}: {shown:?}");
        }
    }

    #[test]
    fn an_app_stays_listed_until_discord_removed_it() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_settings_page(SettingsPage::Apps);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("GET", "/oauth2/tokens"));
        s.answer_call(id, Ok(grants()), &mut tx);
        s.ask_deauthorize("1", &mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "it asks first");
        s.submit_dialog(&mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("DELETE", "/oauth2/tokens/1"));
        s.answer_call(id, Err("HTTP 500: no".into()), &mut tx);
        assert_eq!(names(&s), ["Tracker", "Starfall"]);
        assert_eq!(s.overlays.dialog.as_ref().unwrap().error.as_deref(), Some("HTTP 500: no"));

        s.submit_dialog(&mut tx);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert!(s.overlays.dialog.is_none());
        assert_eq!(names(&s), ["Starfall"]);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("GET", "/oauth2/tokens"), "the list is fetched again");
        s.answer_call(id, Ok(json!([])), &mut tx);
        assert!(names(&s).is_empty());
        assert!(texts(s).iter().any(|t| t == "No apps can use your account."));
    }

    #[test]
    fn a_list_that_did_not_load_says_so_and_can_be_tried_again() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_settings_page(SettingsPage::Apps);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"message": "?"})), &mut tx);
        assert!(matches!(s.account.apps, Some(Err(_))), "an odd answer isn't an empty list");
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        rt.settle_all();
        rt.click("settings-retry");
        let (id, _) = testing::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(grants()), tx));
        assert_eq!(names(&rt.state), ["Tracker", "Starfall"]);
    }

    #[test]
    fn an_app_let_in_or_removed_elsewhere_shows_while_the_list_is_open() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.apply_dispatch("OAUTH2_TOKEN_CREATE", &json!({"id": "9"}), &mut tx);
        assert!(testing::next_call(&mut rx).is_none());
        s.open_settings_page(SettingsPage::Apps);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(grants()), &mut tx);
        s.apply_dispatch("OAUTH2_TOKEN_CREATE", &json!({"id": "9"}), &mut tx);
        assert_eq!(testing::next_call(&mut rx).unwrap().1.path, "/oauth2/tokens");
        s.apply_dispatch("OAUTH2_TOKEN_DELETE", &json!({"id": "1", "application_id": "11"}), &mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("GET", "/oauth2/tokens"));
        s.answer_call(id, Ok(json!([grants()[1]])), &mut tx);
        assert_eq!(names(&s), ["Starfall"]);
    }

    #[test]
    fn an_entry_with_parts_missing_is_shown_and_says_what_is_missing() {
        let mut s = State::default();
        scene_incomplete(&mut s);
        assert_eq!(names(&s), ["Level Tracker", "Starfall", "Unknown app"]);
        let shown = texts(s);
        let times = |start: &str| shown.iter().filter(|t| t.starts_with(start)).count();
        assert_eq!(times("Discord's answer left out what it takes to deauthorize"), 1, "{shown:?}");
        assert_eq!(times("Discord's answer left out some of what it may do"), 2, "{shown:?}");
        assert_eq!(times("Discord lists no permissions"), 0, "{shown:?}");
        assert_eq!(times("See your email address"), 1, "what could be read still shows");
        assert_eq!(shown.iter().filter(|t| *t == "Deauthorize").count(), 2);
    }
}
