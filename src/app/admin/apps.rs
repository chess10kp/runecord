//! The App Directory: finding apps, what each one asks for, and adding one to the server.

use super::settings::*;
use super::*;

const PAGE: u64 = 20;
/// Discord leaves out a server's integrations past this many.
const LISTED: usize = 50;
/// What an app may ask for beside the permissions the Roles page offers.
const UNLISTED: [(u64, &str); 3] = [
    (1 << 41, "View Server Subscription Insights"),
    (1 << 47, "Use Clyde AI"),
    (1 << 53, "Mark Messages as Official"),
];

#[derive(Default)]
pub(super) struct Apps {
    query: TextEdit,
    /// What was last searched for; turning the page keeps to it.
    words: String,
    category: Option<u64>,
    categories: Vec<(u64, String)>,
    page: u64,
    pages: u64,
    found: Option<Result<Vec<Value>, String>>,
    /// The language all of these came in, as Discord names it; empty before the first visit.
    locale: &'static str,
    /// Counts searches, so that a slow answer to an old one is dropped.
    search: u64,
    /// The app whose details show instead of the results.
    open: Option<String>,
    details: HashMap<String, Result<Value, String>>,
    adding: Option<Adding>,
}

/// An app being added in the browser.
struct Adding {
    guild: String,
    app: String,
    name: String,
    /// The server's apps came again since, without this one.
    absent: bool,
}

impl Apps {
    /// Names what is on screen, as each page scrolls by itself.
    pub(super) fn section(&self) -> String {
        match &self.open {
            Some(id) => format!("-{id}"),
            None => format!("-{}", self.page),
        }
    }
}

/// How an app gets into a server.
#[derive(Debug, PartialEq)]
enum Install {
    /// Discord's authorization page.
    Discord(String),
    /// A page of the app's own, where the server is chosen.
    Own(String),
    Never(&'static str),
}

fn bits(v: &Value) -> Option<u64> {
    v.as_str().and_then(|t| t.parse().ok()).or_else(|| v.as_u64())
}

/// The scopes and permissions an app asks for when it is added to a server.
fn asks(app: &Value) -> Option<(Vec<&str>, u64)> {
    let server = &app["integration_types_config"]["0"]["oauth2_install_params"];
    [server, &app["install_params"]].into_iter().find_map(|p| {
        let scopes: Vec<&str> = p["scopes"].as_array()?.iter().filter_map(Value::as_str).collect();
        (!scopes.is_empty()).then(|| (scopes, bits(&p["permissions"]).unwrap_or(0)))
    })
}

fn install(app: &Value, guild: &str) -> Install {
    let public = app["integration_public"].as_bool().or(app["bot_public"].as_bool());
    if public == Some(false) {
        return Install::Never(tr("Only its owner can add this app to a server."));
    }
    // A supported place may be listed without any settings of its own.
    let places = app["integration_types_config"].as_object().filter(|t| !t.is_empty());
    if places.is_some_and(|t| !t.contains_key("0")) {
        return Install::Never(tr("This app can only be added to an account, not to a server."));
    }
    let mut url = format!("https://discord.com/oauth2/authorize?client_id={}", str_of(app, "id"));
    if let Some((scopes, permissions)) = asks(app) {
        url.push_str(&format!("&scope={}", crate::model::percent_encode(&scopes.join(" "))));
        if scopes.contains(&"bot") {
            url.push_str(&format!("&permissions={permissions}"));
        }
        // Anything about the account itself is handed to the app, which takes a code for it.
        if scopes.iter().any(|s| !["bot", "applications.commands"].contains(s)) {
            url.push_str("&response_type=code");
        }
    } else if let Some(own) = app["custom_install_url"].as_str().filter(|u| u.starts_with("https://")) {
        return Install::Own(own.to_owned());
    } else if places.is_none() {
        return Install::Never(tr("This app doesn't say how it is added to a server."));
    }
    url.push_str(&format!("&integration_type=0&guild_id={guild}&disable_guild_select=true"));
    Install::Discord(url)
}

/// The results' apps. Each comes inside an entry that says what kind it is.
fn apps_in(results: &Value) -> Vec<Value> {
    let list = match results {
        Value::Array(list) => list.as_slice(),
        one => std::slice::from_ref(one),
    };
    list.iter().map(|r| if r["data"].is_object() { &r["data"] } else { r }).filter(|a| a["id"].is_string()).cloned().collect()
}

fn icon(app: &Value) -> Option<String> {
    let hash = app["icon"].as_str()?;
    Some(format!("https://cdn.discordapp.com/app-icons/{}/{hash}.png?size=128", str_of(app, "id")))
}

fn summary(app: &Value) -> &str {
    let short = str_of(&app["directory_entry"], "short_description").trim();
    if short.is_empty() { str_of(app, "description").trim() } else { short }
}

fn servers(app: &Value) -> Option<u64> {
    app["directory_entry"]["guild_count"].as_u64()
}

impl State {
    /// Forgets what was found for another server; answers still on their way are dropped.
    pub(super) fn forget_apps(&mut self) {
        let search = self.admin.apps.search + 1;
        self.admin.apps = Apps { search, ..Apps::default() };
    }

    pub(super) fn open_apps(&mut self) {
        self.admin.apps.open = None;
        self.admin.apps.locale = i18n::locale();
        if self.admin.apps.categories.is_empty() {
            self.load_categories();
        }
        if !matches!(self.admin.apps.found, Some(Ok(_))) {
            self.search_apps(1);
        }
    }

    fn load_categories(&mut self) {
        let locale = self.admin.apps.locale;
        self.call(Request::get(format!("/application-directory-static/categories?locale={locale}")), move |s, result, _| {
            if s.admin.apps.locale != locale {
                return;
            }
            // Without them the search still works.
            let list = result.unwrap_or_default();
            let named = list.as_array().into_iter().flatten().filter_map(|c| Some((c["id"].as_u64()?, c["name"].as_str()?.to_owned())));
            s.admin.apps.categories = named.collect();
        });
    }

    /// Discord translates the directory itself, so another language means asking again.
    pub(in crate::app) fn apps_language(&mut self, locale: &'static str) {
        let a = &mut self.admin.apps;
        if a.locale.is_empty() || a.locale == locale {
            return;
        }
        a.locale = locale;
        a.categories.clear();
        a.details.clear();
        a.found = None;
        a.search += 1;
        let (open, page) = (a.open.clone(), a.page);
        // The language is chosen in the account's settings, which lie over the server's.
        if self.admin.tab == Tab::Apps && self.overlays.pages.iter().any(|p| p.kind == dialog::PageKind::ServerSettings) {
            self.load_categories();
            self.search_apps(page.max(1));
            if let Some(id) = open {
                self.open_app(&id);
            }
        }
    }

    fn search_words(&mut self) {
        let a = &mut self.admin.apps;
        a.words = a.query.text.trim().chars().take(100).collect();
        self.search_apps(1);
    }

    fn search_apps(&mut self, page: u64) {
        let guild = &self.admin.guild;
        let a = &mut self.admin.apps;
        a.page = page;
        a.found = None;
        a.search += 1;
        let search = a.search;
        let mut path = format!("/application-directory-static/search?guild_id={guild}&page={page}&page_size={PAGE}&source=1&locale={}", a.locale);
        if !a.words.is_empty() {
            path.push_str(&format!("&query={}", crate::model::percent_encode(&a.words)));
        }
        if let Some(id) = a.category {
            path.push_str(&format!("&category_id={id}"));
        }
        self.call(Request::get(path), move |s, result, _| {
            let a = &mut s.admin.apps;
            if a.search != search {
                return;
            }
            a.found = Some(result.map(|v| {
                a.pages = v["num_pages"].as_u64().unwrap_or(page);
                apps_in(&v["results"])
            }));
        });
    }

    fn open_app(&mut self, id: &str) {
        self.admin.apps.open = Some(id.to_owned());
        if matches!(self.admin.apps.details.get(id), Some(Ok(_))) {
            return;
        }
        self.admin.apps.details.remove(id);
        let id = id.to_owned();
        let locale = self.admin.apps.locale;
        let path = format!("/application-directory-static/applications/{id}?locale={locale}");
        self.call(Request::get(path), move |s, result, _| {
            if s.admin.apps.locale == locale {
                s.admin.apps.details.insert(id, result);
            }
        });
    }

    /// Whether the server has an app, as far as its list says.
    fn has_app(&self, guild: &str, app: &str) -> bool {
        let list = self.admin.lists.get(&format!("/guilds/{guild}/integrations")).and_then(|r| r.as_ref().ok());
        list.and_then(Value::as_array).is_some_and(|l| l.iter().any(|i| i["application"]["id"] == app))
    }

    fn add_app(&mut self, guild: &str, app: &str, name: &str, url: &str, tx: &mut Tx) {
        if tx.open_url(url).is_ok() {
            self.admin.apps.adding = Some(Adding { guild: guild.to_owned(), app: app.to_owned(), name: name.to_owned(), absent: false });
        } else {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }

    /// Fetches the server's apps again. A failure leaves the ones known before.
    fn check_apps(&mut self) {
        let guild = self.admin.guild.clone();
        let path = format!("/guilds/{guild}/integrations");
        self.call(Request::get(path.clone()), move |s, result, _| {
            let fresh = result.is_ok();
            match result {
                Ok(list) => drop(s.admin.lists.insert(path, Ok(list))),
                Err(e) => {
                    s.overlays.notice = Some(tf!("Could not check which apps are installed: {e}", e = e));
                    s.admin.lists.entry(path).or_insert(Err(e));
                }
            }
            let Some(mut adding) = s.admin.apps.adding.take_if(|a| a.guild == guild) else { return };
            if s.has_app(&guild, &adding.app) {
                s.toast(tf!("{name} was added", name = adding.name));
            } else {
                adding.absent = fresh;
                s.admin.apps.adding = Some(adding);
            }
        });
    }

    /// The window is in front again, maybe after adding an app in the browser.
    pub(in crate::app) fn apps_returned(&mut self) {
        let open = self.overlays.pages.last().is_some_and(|p| p.kind == dialog::PageKind::ServerSettings);
        if open && self.admin.apps.adding.as_ref().is_some_and(|a| a.guild == self.admin.guild) {
            self.check_apps();
        }
    }

    /// Another device or the browser changed the apps of the server on screen.
    pub(super) fn apps_changed(&mut self, guild: &Value) {
        let open = self.overlays.pages.last().is_some_and(|p| p.kind == dialog::PageKind::ServerSettings);
        let shown = matches!(self.admin.tab, Tab::Apps | Tab::Integrations) && *guild == self.admin.guild.as_str();
        if open && shown && self.powers(&self.admin.guild) & perm::MANAGE_GUILD != 0 {
            self.check_apps();
        }
    }
}

// What is on screen

fn face(s: &State, app: &Value, size: f32, p: &Pal) -> El {
    avatar(s, str_of(app, "name"), str_of(app, "id"), size, icon(app), p)
}

fn badge(words: &str, color: Color, p: &Pal) -> El {
    el().px(sc(8.0)).py(sc(3.0)).radius(control_radius()).fill(p.panel).child(text(words.to_owned()).font(style(12.0, 600.0)).color(color))
}

/// Short facts beside each other, on more lines where they don't fit.
fn badges(list: impl IntoIterator<Item = El>) -> El {
    row().w_full().flex_wrap().gap(sc(6.0)).children(list)
}

fn facts(s: &State, guild: &str, app: &Value, p: &Pal) -> El {
    let mut out = Vec::new();
    if s.has_app(guild, str_of(app, "id")) {
        out.push(badge(tr("Installed"), p.green, p));
    }
    if app["is_verified"] == true {
        out.push(badge(tr("Verified"), p.link, p));
    }
    out.extend(servers(app).map(|n| {
        let words = if n == 1 { tr("In 1 server").to_owned() } else { tf!("In {n} servers", n = i18n::number(n)) };
        badge(&words, p.muted, p)
    }));
    badges(out)
}

/// What went wrong and another try.
fn failed(key: &str, e: &str, p: &Pal, again: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    col()
        .w_full()
        .gap(sc(12.0))
        .child(text(tf!("Could not load this: {e}", e = e)).role("status").font(style(14.0, 400.0)).color(p.danger).w_full().wrap())
        .child(row().child(button(key, tr("Retry"), Tone::Plain, p, again)))
}

fn card_of(s: &State, guild: &str, app: &Value, p: &Pal) -> El {
    let (id, name) = (str_of(app, "id").to_owned(), str_of(app, "name"));
    row()
        .key(format!("app-{id}"))
        .role("button")
        .label(name.to_owned())
        .focusable(true)
        .w_full()
        .padding(sc(14.0))
        .gap(sc(14.0))
        .radius(control_radius())
        .fill(p.side)
        .border(1.0, p.edge)
        .hover(p.hover)
        .child(face(s, app, 48.0, p))
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(6.0))
                .child(text(name.to_owned()).font(style(16.0, 600.0)).color(p.text).w_full().max_lines(1))
                .child(text(summary(app).to_owned()).font(style(14.0, 400.0)).color(p.body).w_full().wrap().max_lines(2))
                .child(facts(s, guild, app, p)),
        )
        .on_press(move |s: &mut State| s.open_app(&id))
}

pub(super) fn view(s: &State, guild: &str, p: &Pal) -> El {
    let a = &s.admin.apps;
    if let Some(id) = &a.open {
        return details(s, guild, id, p);
    }
    let search = row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .child(
            text_input(&a.query, body_style())
                .key("apps-search")
                .label(tr("Search apps"))
                .placeholder(tr("Search apps"), p.muted)
                .color(p.text)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .padding(sc(10.0))
                .radius(control_radius())
                .fill(p.input)
                .on_edit(|s: &mut State| &mut s.admin.apps.query)
                .on_submit(|s: &mut State, _: &mut Tx| s.search_words()),
        )
        .child(button("apps-go", tr("Search"), Tone::Primary, p, |s, _| s.search_words()));
    let chip = |key: String, name: &str, id: Option<u64>| {
        segment(&key, name, a.category == id, p, move |s: &mut State| {
            s.admin.apps.category = id;
            s.search_apps(1);
        })
    };
    let chips = badges(std::iter::once(chip("apps-all".into(), tr("All"), None)).chain(a.categories.iter().map(|(id, name)| chip(format!("apps-category-{id}"), name, Some(*id)))));
    let out = sheet()
        .child(title(tr("App Directory"), p))
        .child(para(tr("Find apps for your server and see what they ask for before you add them."), p))
        .child(search)
        .child(chips);
    let list = match &a.found {
        None => return out.child(para(tr("Loading…"), p)),
        Some(Err(e)) => return out.child(failed("apps-retry", e, p, |s, _| s.search_apps(s.admin.apps.page.max(1)))),
        Some(Ok(list)) => list,
    };
    let out = if list.is_empty() {
        out.child(para(tr("No apps match."), p))
    } else {
        out.child(col().w_full().gap(sc(8.0)).children(list.iter().map(|app| card_of(s, guild, app, p))))
    };
    let (page, pages) = (a.page, a.pages.max(a.page));
    let turn = |key: &str, label: &str, to: u64, on: bool| locked(button(key, label, Tone::Plain, p, move |s, _| s.search_apps(to)), !on);
    out.children((pages > 1).then(|| {
        row()
            .w_full()
            .justify_center()
            .center_y()
            .gap(sc(10.0))
            .child(turn("apps-previous", tr("Previous"), page.saturating_sub(1), page > 1))
            .child(text(tf!("{page} of {pages}", page = page, pages = pages)).key("apps-page").font(style(14.0, 500.0)).color(p.muted))
            .child(turn("apps-next", tr("Next"), page + 1, page < pages))
    }))
}

/// The button that adds the app, or why there is none.
fn adding(s: &State, guild: &str, app: &Value, p: &Pal) -> El {
    let (id, name) = (str_of(app, "id").to_owned(), str_of(app, "name").to_owned());
    if s.powers(guild) & perm::MANAGE_GUILD == 0 {
        return lock_note(tr("You need the Manage Server permission to add apps to this server."), p);
    }
    if s.has_app(guild, &id) {
        return card(p).padding(sc(16.0)).gap(sc(12.0)).child(para(tr("This app is in your server."), p)).child(row().child(button("app-manage", tr("Manage in Integrations"), Tone::Plain, p, |s, _| s.open_tab(Tab::Integrations))));
    }
    let (url, hint) = match install(app, guild) {
        Install::Never(why) => return lock_note(why, p),
        Install::Discord(url) => (url, tr("Discord's page opens in your browser. Nothing is added until you agree there.")),
        Install::Own(url) => (url, tr("This app has its own page for being added. Choose this server there.")),
    };
    let trying = s.admin.apps.adding.as_ref().filter(|a| a.guild == guild && a.app == id);
    let known = s.admin.lists.get(&format!("/guilds/{guild}/integrations"));
    let full = matches!(known, Some(Ok(list)) if list.as_array().is_some_and(|l| l.len() >= LISTED));
    let doubt = match known {
        Some(Err(e)) => Some(tf!("Could not check which apps are installed: {e}", e = e)),
        _ => full.then(|| tr("Discord doesn't list all of this server's apps, so this one may be in it already.").to_owned()),
    };
    let status = match trying {
        _ if known.is_none() => Some(tr("Checking which apps are installed…")),
        // A list that isn't whole can't tell that the app is missing.
        Some(a) if a.absent => (!full).then(|| tr("This app isn't in the server yet. If you didn't finish, open the page again.")),
        Some(_) => Some(tr("Finish in your browser. Your apps are checked again when you come back.")),
        None => None,
    };
    let check = trying.is_some() || !matches!(known, Some(Ok(_)));
    let label = if trying.is_some() { tr("Open the page again") } else { tr("Add to Server") };
    let g = guild.to_owned();
    let add = button("app-add", label, Tone::Primary, p, move |s, tx| s.add_app(&g, &id, &name, &url, tx));
    card(p)
        .padding(sc(16.0))
        .gap(sc(12.0))
        .child(para(hint, p))
        .children(status.map(|words| text(words).key("app-status").role("status").font(style(14.0, 500.0)).color(p.text).w_full().wrap()))
        .children(doubt.map(|d| para(d, p)))
        .child(badges([locked(add, known.is_none())].into_iter().chain(check.then(|| button("app-check", tr("Check now"), Tone::Plain, p, |s, _| s.check_apps())))))
}

/// What a scope lets the app do, in plain words; rare ones keep Discord's name.
fn scope_words(scope: &str) -> String {
    match scope {
        "bot" => tr("Adds its bot to the server").into(),
        "applications.commands" => tr("Adds its commands to the server").into(),
        "identify" => tr("Sees your username and picture").into(),
        "email" => tr("Sees your email address").into(),
        "guilds" => tr("Sees which servers you are in").into(),
        "guilds.join" => tr("Can put you in servers").into(),
        "connections" => tr("Sees your connected accounts").into(),
        "webhook.incoming" => tr("Makes a webhook that posts in a channel").into(),
        other => other.to_owned(),
    }
}

fn permissions(app: &Value, p: &Pal) -> El {
    let Some((scopes, wanted)) = asks(app) else {
        return para(tr("The app's own page says what it asks for."), p);
    };
    let wanted = if scopes.contains(&"bot") { wanted } else { 0 };
    let line = |words: String, color: Color| {
        row()
            .w_full()
            .gap(sc(8.0))
            .child(text("•").font(style(14.0, 700.0)).color(p.muted))
            .child(text(words).font(style(14.0, 400.0)).color(color).w(0.0).grow(1.0).min_w(0.0).wrap())
    };
    let mut named = roles::named_permissions(wanted);
    named.extend(UNLISTED.into_iter().filter(|e| wanted & e.0 != 0));
    let known = named.iter().fold(0, |all, n| all | n.0);
    let rest = (wanted & !known).count_ones();
    let mut out = col().w_full().gap(sc(6.0)).children(scopes.iter().map(|s| line(scope_words(s), p.body)));
    if wanted == 0 {
        return out.child(line(tr("Asks for no permissions in the server").into(), p.body));
    }
    out = out.child(strong(tr("In the server it may"), p).pt(sc(8.0)));
    out = out.children(named.into_iter().map(|(bit, name)| line(tr(name).into(), if bit == perm::ADMINISTRATOR { p.danger } else { p.body })));
    out.children((rest > 0).then(|| line(tf!("{n} newer permissions runecord can't name", n = rest), p.body)))
}

/// A link of the app's, as wide as the page so that a long name is cut short.
fn outside(key: String, label: &str, url: String, p: &Pal) -> El {
    row()
        .key(key)
        .role("link")
        .label(label.to_owned())
        .help(url.clone())
        .focusable(true)
        .w_full()
        .min_h(sc(32.0))
        .gap(sc(8.0))
        .center_y()
        .radius(control_radius())
        .hover(p.hover)
        .child(text(label.to_owned()).font(style(14.0, 500.0)).color(p.link).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
        .child(text("↗").font(style(14.0, 600.0)).color(p.muted))
        .on_press(move |s: &mut State, tx: &mut Tx| s.follow_link(&url, tx))
}

fn pictures(s: &State, app: &Value) -> Vec<El> {
    let items = app["directory_entry"]["carousel_items"].as_array().into_iter().flatten();
    let stills = items.filter(|i| i["type"] == 1).filter_map(|i| ["proxy_url", "url"].iter().filter_map(|k| i[*k].as_str()).find(|u| worker::is_cdn(u)));
    stills
        .enumerate()
        .map(|(n, url)| {
            let frame = el().key(format!("app-picture-{n}")).role("img").label(tf!("Picture {n}", n = n + 1)).w(sc(300.0)).max_w_full().h(sc(169.0)).radius(control_radius());
            let frame = match s.assets.images.get(url) {
                Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => frame.fill(c("#80848e").alpha(0.2)),
            };
            composing::emoji::wanting(frame, url.to_owned())
        })
        .collect()
}

fn details(s: &State, guild: &str, id: &str, p: &Pal) -> El {
    let a = &s.admin.apps;
    let out = sheet().child(row().child(link("app-back", tr("‹ App Directory"), p.link, |s, _| s.admin.apps.open = None).px(0.0)));
    let app = match a.details.get(id) {
        None => return out.child(para(tr("Loading…"), p)),
        Some(Err(e)) => {
            let id = id.to_owned();
            return out.child(failed("app-retry", e, p, move |s, _| s.open_app(&id)));
        }
        Some(Ok(app)) => app,
    };
    let entry = &app["directory_entry"];
    let named = |v: &Value| -> Vec<String> {
        let list = match v {
            Value::Array(list) => list.as_slice(),
            one => std::slice::from_ref(one),
        };
        list.iter().filter_map(|c| c.as_str().or(c["name"].as_str())).map(str::to_owned).collect()
    };
    let mut kinds = named(&app["categories"]);
    kinds.extend(named(&app["tags"]));
    let head = row()
        .w_full()
        .gap(sc(16.0))
        .center_y()
        .child(face(s, app, 64.0, p))
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(8.0))
                .child(title(str_of(app, "name"), p).w_full().wrap())
                .child(facts(s, guild, app, p)),
        );
    let long = str_of(entry, "detailed_description").trim();
    let about = if long.is_empty() { summary(app) } else { long };
    let mut out = out
        .child(head)
        .child(adding(s, guild, app, p))
        .children((!kinds.is_empty()).then(|| badges(kinds.iter().map(|k| badge(k, p.body, p)))))
        .children((!about.is_empty()).then(|| markdown_el(s, &format!("app-{id}"), about, &[], p)));
    let stills = pictures(s, app);
    if !stills.is_empty() {
        out = out.child(row().w_full().flex_wrap().gap(sc(8.0)).children(stills));
    }
    out = out.child(part(tr("What it asks for"), "", p, permissions(app, p)));
    let commands: Vec<&Value> = entry["popular_application_commands"].as_array().into_iter().flatten().filter(|c| c["name"].is_string()).collect();
    if !commands.is_empty() {
        let line = |c: &&Value| {
            // The others are in the menus of people and messages.
            let slash = if c["type"].as_u64().unwrap_or(1) == 1 { "/" } else { "" };
            col()
                .w_full()
                .gap(sc(2.0))
                .child(text(format!("{slash}{}", str_of(c, "name"))).font(style(14.0, 600.0)).color(p.text).w_full().wrap())
                .children(Some(str_of(c, "description")).filter(|d| !d.is_empty()).map(|d| para(d, p)))
        };
        out = out.child(part(tr("Popular commands"), "", p, col().w_full().gap(sc(10.0)).children(commands.iter().map(line))));
    }
    let own = entry["external_urls"].as_array().into_iter().flatten().filter_map(|u| Some((u["name"].as_str()?, u["url"].as_str()?)));
    let films = entry["carousel_items"].as_array().into_iter().flatten().filter(|i| i["type"] == 2).filter_map(|i| Some((tr("Watch a video"), i["url"].as_str()?)));
    let terms = [(tr("Terms of Service"), "terms_of_service_url"), (tr("Privacy Policy"), "privacy_policy_url")].into_iter().filter_map(|(name, key)| Some((name, app[key].as_str()?)));
    let page = format!("https://discord.com/application-directory/{id}");
    let links = own.chain(films).chain(terms).filter(|l| is_web_url(l.1)).chain([(tr("Open on Discord's website"), page.as_str())]);
    out.child(part(tr("Links"), "", p, col().w_full().children(links.enumerate().map(|(n, (name, url))| outside(format!("app-link-{n}"), name, url.to_owned(), p)))))
}

// Scenes

fn sample() -> Value {
    json!({"id": "900", "name": "Palette Keeper", "description": "Keeps colour palettes.", "icon": null, "is_verified": true, "integration_public": true,
        "tags": ["Design", "Utility"], "categories": [{"id": 4, "name": "Utilities"}],
        "terms_of_service_url": "https://example.com/terms", "privacy_policy_url": "https://example.com/privacy",
        "integration_types_config": {"0": {"oauth2_install_params": {"scopes": ["bot", "applications.commands"], "permissions": "268454912"}}},
        "directory_entry": {"guild_count": 48210, "short_description": "Save, share and vote on colour palettes without leaving the channel.",
            "detailed_description": "**Palette Keeper** keeps your server's colours together.\n\nDrop a picture to pull its palette, vote on favourites, and export them for your editor.",
            "carousel_items": [{"type": 1, "url": "https://example.com/a.png", "proxy_url": "https://media.discordapp.net/a.png"}, {"type": 2, "url": "https://example.com/film", "proxy_url": ""}],
            "external_urls": [{"name": "Website", "url": "https://example.com"}],
            "popular_application_commands": [{"id": "1", "type": 1, "name": "palette", "description": "Pull the colours out of a picture"}, {"id": "2", "type": 3, "name": "Save colours", "description": ""}]}})
}

fn others() -> [Value; 2] {
    [
        json!({"id": "901", "name": "The Extremely Thorough Moderation and Record Keeping Assistant", "icon": null, "is_verified": false, "directory_entry": {"guild_count": 912, "short_description": "Warnings, notes and timeouts with a record of every decision your moderators ever made."}}),
        json!({"id": "902", "name": "Dice", "icon": null, "is_verified": true, "directory_entry": {"guild_count": 1204553, "short_description": "Rolls dice."}}),
    ]
}

/// The directory for someone with `powers` in the server.
fn scene_with(s: &mut State, powers: u64) {
    scene_restricted(s, Tab::Apps, powers);
    if powers & perm::MANAGE_GUILD != 0 {
        s.admin.lists.insert("/guilds/100/integrations".into(), Ok(json!([{"id": "1", "name": "Dice", "type": "discord", "application": {"id": "902", "name": "Dice"}}])));
    }
    let [thorough, dice] = others();
    s.admin.apps = Apps {
        categories: vec![(4, "Utilities".into()), (6, "Moderation and Tools".into()), (1, "Entertainment".into()), (2, "Games".into()), (8, "Social".into())],
        page: 2,
        pages: 12,
        found: Some(Ok(vec![sample(), thorough, dice.clone()])),
        ..Apps::default()
    };
    s.admin.apps.details.insert("900".into(), Ok(sample()));
    s.admin.apps.details.insert("902".into(), Ok(dice));
}

pub(in crate::app) fn scene_list(s: &mut State) {
    scene_with(s, perm::MANAGE_GUILD);
}

pub(in crate::app) fn scene_loading(s: &mut State) {
    scene_list(s);
    s.admin.apps.found = None;
}

pub(in crate::app) fn scene_empty(s: &mut State) {
    scene_list(s);
    s.admin.apps.query = TextEdit::new("zzz");
    (s.admin.apps.page, s.admin.apps.pages, s.admin.apps.found) = (1, 0, Some(Ok(Vec::new())));
}

pub(in crate::app) fn scene_error(s: &mut State) {
    scene_list(s);
    s.admin.apps.found = Some(Err("HTTP 503: upstream connect error".into()));
}

pub(in crate::app) fn scene_details(s: &mut State) {
    scene_list(s);
    s.admin.apps.open = Some("900".into());
}

/// Just opened: the app may be in the server already.
pub(in crate::app) fn scene_checking(s: &mut State) {
    scene_details(s);
    s.admin.lists.remove("/guilds/100/integrations");
}

/// Back from the browser without having added it.
pub(in crate::app) fn scene_unfinished(s: &mut State) {
    scene_adding(s);
    if let Some(adding) = &mut s.admin.apps.adding {
        adding.absent = true;
    }
}

pub(in crate::app) fn scene_details_loading(s: &mut State) {
    scene_details(s);
    s.admin.apps.details.clear();
}

pub(in crate::app) fn scene_details_error(s: &mut State) {
    scene_details(s);
    s.admin.apps.details.insert("900".into(), Err("HTTP 404: Unknown Application".into()));
}

pub(in crate::app) fn scene_adding(s: &mut State) {
    scene_details(s);
    s.admin.apps.adding = Some(Adding { guild: "100".into(), app: "900".into(), name: "Palette Keeper".into(), absent: false });
}

pub(in crate::app) fn scene_installed(s: &mut State) {
    scene_list(s);
    s.admin.apps.open = Some("902".into());
}

/// Managing webhooks opens the directory, but doesn't let anyone add apps.
pub(in crate::app) fn scene_locked(s: &mut State) {
    scene_with(s, perm::MANAGE_WEBHOOKS);
    s.admin.apps.open = Some("900".into());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::*;

    fn runtime(s: State) -> rune::Runtime<State> {
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 1600.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt
    }

    fn settle(rt: &mut rune::Runtime<State>) {
        for _ in 0..3 {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
    }

    fn shows(rt: &rune::Runtime<State>, key: &str) -> bool {
        rt.elements().iter().any(|e| e.key.as_deref() == Some(key))
    }

    fn says(rt: &rune::Runtime<State>, words: &str) -> bool {
        rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(words)))
    }

    #[test]
    fn searching_keeps_its_words_over_pages_and_drops_old_answers() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_restricted(&mut s, Tab::Apps, perm::MANAGE_WEBHOOKS);
        s.open_tab(Tab::Apps);
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/application-directory-static/categories?locale=en-US");
        s.answer_call(id, Ok(json!([{"id": 4, "name": "Utilities"}])), &mut tx);
        let (old, _) = calls::next_call(&mut rx).unwrap();
        s.admin.apps.query.text = " colour tools ".into();
        s.admin.apps.category = Some(4);
        s.search_words();
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert!(r.path.contains("guild_id=100&page=1&page_size=20") && r.path.ends_with("&query=colour%20tools&category_id=4"), "{}", r.path);
        s.answer_call(old, Ok(json!({"results": [{"type": 1, "data": {"id": "1"}}], "num_pages": 1})), &mut tx);
        assert!(s.admin.apps.found.is_none(), "an answer to the search before");
        s.answer_call(id, Ok(json!({"results": [{"type": 1, "data": sample()}, {"type": 2}], "num_pages": 2})), &mut tx);
        assert_eq!(s.admin.apps.found.as_ref().unwrap().as_ref().unwrap().len(), 1);
        // Words typed but not searched for don't change what the next page is of.
        s.admin.apps.query.text = "other".into();
        let mut rt = runtime(s);
        rt.click("apps-next");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert!(r.path.contains("&page=2&") && r.path.contains("query=colour%20tools"));
        rt.update(|s, tx| s.answer_call(id, Err("HTTP 500: oops".into()), tx));
        settle(&mut rt);
        assert!(says(&rt, "HTTP 500: oops"));
        rt.click("apps-retry");
        assert!(calls::next_call(&mut rx).unwrap().1.path.contains("&page=2&"));
    }

    #[test]
    fn an_answer_for_the_server_before_is_dropped() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        let search = |rx: &mut _| std::iter::from_fn(|| calls::next_call(rx)).filter(|c| c.1.path.contains("/search?guild_id=")).last().unwrap();
        s.open_settings("100", Tab::Apps, &mut tx);
        let (old, r) = search(&mut rx);
        assert!(r.path.contains("guild_id=100&"));
        s.open_settings("101", Tab::Apps, &mut tx);
        let (new, r) = search(&mut rx);
        assert!(r.path.contains("guild_id=101&"));
        s.answer_call(old, Ok(json!({"results": [{"type": 1, "data": sample()}], "num_pages": 1})), &mut tx);
        assert!(s.admin.apps.found.is_none());
        let [_, dice] = others();
        s.answer_call(new, Ok(json!({"results": [{"type": 1, "data": dice}], "num_pages": 1})), &mut tx);
        assert_eq!(s.admin.apps.found.as_ref().unwrap().as_ref().unwrap()[0]["id"], "902");
    }

    #[test]
    fn another_language_asks_discord_again_for_what_it_translates() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        let asked = |rx: &mut _| -> Vec<(u64, String)> { std::iter::from_fn(|| calls::next_call(rx)).map(|c| (c.0, c.1.path)).collect() };
        scene_restricted(&mut s, Tab::Apps, perm::MANAGE_WEBHOOKS);
        s.open_tab(Tab::Apps);
        s.open_app("900");
        let old = asked(&mut rx);
        assert_eq!(old.len(), 3);
        s.apps_language("en-US");
        assert!(asked(&mut rx).is_empty(), "the same language");
        s.open_settings_page(crate::app::SettingsPage::Language);
        asked(&mut rx);
        s.apps_language("es-ES");
        let new = asked(&mut rx);
        assert!(new.len() == 3 && new.iter().all(|c| c.1.contains("locale=es-ES")), "{new:?}");
        let answer = |path: &str, name: &str| {
            let app = json!({"id": "900", "name": name});
            if path.contains("/categories") {
                json!([{"id": 4, "name": name}])
            } else if path.contains("/search") {
                json!({"results": [{"type": 1, "data": app}], "num_pages": 1})
            } else {
                app
            }
        };
        // The old language's answers come last.
        for (calls, name) in [(new, "Utilidades"), (old, "Utilities")] {
            for (id, path) in calls {
                s.answer_call(id, Ok(answer(&path, name)), &mut tx);
            }
        }
        let a = &s.admin.apps;
        assert_eq!(a.categories, [(4, "Utilidades".to_owned())]);
        assert_eq!(a.found.as_ref().unwrap().as_ref().unwrap()[0]["name"], "Utilidades");
        assert_eq!(a.details["900"].as_ref().unwrap()["name"], "Utilidades");
    }

    #[test]
    fn an_app_is_offered_only_once_the_installed_ones_are_known() {
        let (mut s, mut rx) = calls::state();
        scene_checking(&mut s);
        let mut rt = runtime(s);
        let offered = |rt: &rune::Runtime<State>| rt.elements().iter().any(|e| e.key.as_deref() == Some("app-add") && !e.disabled);
        assert!(!offered(&rt) && says(&rt, "Checking which apps are installed"));
        rt.click("app-check");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(json!([])), tx));
        settle(&mut rt);
        assert!(offered(&rt) && !says(&rt, "Checking which apps are installed"));
    }

    #[test]
    fn a_cut_off_list_never_says_the_app_is_missing() {
        let (mut s, _rx) = calls::state();
        scene_unfinished(&mut s);
        let many: Vec<Value> = (0..LISTED).map(|n| json!({"id": n.to_string(), "application": {"id": format!("7{n}")}})).collect();
        s.admin.lists.insert("/guilds/100/integrations".into(), Ok(many.into()));
        let rt = runtime(s);
        assert!(says(&rt, "may be in it already") && !says(&rt, "isn't in the server yet"));
    }

    #[test]
    fn adding_opens_discords_page_and_coming_back_shows_the_app_as_installed() {
        let (mut s, mut rx) = calls::state();
        scene_details(&mut s);
        let mut rt = runtime(s);
        rt.click("app-add");
        assert_eq!(rt.take_url_requests(), ["https://discord.com/oauth2/authorize?client_id=900&scope=bot%20applications.commands&permissions=268454912&integration_type=0&guild_id=100&disable_guild_select=true"]);
        settle(&mut rt);
        assert!(says(&rt, "Finish in your browser") && calls::next_call(&mut rx).is_none());
        // Back too early: nothing was added yet, and a failed check can't tell.
        for (answer, words) in [(Ok(json!([])), "isn't in the server yet"), (Err("network error: timed out".into()), "Finish in your browser")] {
            rt.update(|s, _| s.window_focus(true));
            let (id, r) = calls::next_call(&mut rx).unwrap();
            assert_eq!(r.path, "/guilds/100/integrations");
            rt.update(|s, tx| s.answer_call(id, answer, tx));
            settle(&mut rt);
            assert!(says(&rt, words) && shows(&rt, "app-add"), "{words}");
        }
        rt.update(|s, _| s.window_focus(true));
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(json!([{"id": "5", "name": "Palette Keeper", "application": {"id": "900"}}])), tx));
        settle(&mut rt);
        assert!(shows(&rt, "app-manage") && !shows(&rt, "app-add") && !shows(&rt, "app-status"));
        assert!(rt.state.overlays.toast.as_ref().unwrap().0.contains("Palette Keeper"));
        rt.update(|s, _| s.window_focus(true));
        assert!(calls::next_call(&mut rx).is_none(), "nothing is being added any more");
    }

    #[test]
    fn only_those_who_manage_the_server_can_add_an_app() {
        let (mut s, _rx) = calls::state();
        scene_locked(&mut s);
        let rt = runtime(s);
        assert!(!shows(&rt, "app-add") && says(&rt, "Manage Server permission"));
        assert!(says(&rt, "Palette Keeper"), "what it is and asks for still shows");
    }

    #[test]
    fn each_way_of_being_added_is_told_apart() {
        let of = |more: Value| {
            let mut app = json!({"id": "9"});
            for (k, v) in more.as_object().unwrap() {
                app[k] = v.clone();
            }
            install(&app, "100")
        };
        assert!(matches!(of(json!({"integration_public": false, "install_params": {"scopes": ["bot"], "permissions": "8"}})), Install::Never(_)));
        assert!(matches!(of(json!({"integration_types_config": {"1": {}}, "install_params": {"scopes": ["applications.commands"], "permissions": "0"}})), Install::Never(_)));
        assert!(matches!(of(json!({})), Install::Never(_)));
        assert_eq!(of(json!({"custom_install_url": "https://example.com/add"})), Install::Own("https://example.com/add".into()));
        assert!(matches!(of(json!({"custom_install_url": "javascript:alert(1)"})), Install::Never(_)));
        let Install::Discord(url) = of(json!({"install_params": {"scopes": ["applications.commands", "identify"], "permissions": "8"}})) else { panic!() };
        assert!(url.contains("&response_type=code") && !url.contains("permissions=") && url.contains("&guild_id=100"), "{url}");
        let Install::Discord(url) = of(json!({"integration_types_config": {"0": null}})) else { panic!() };
        assert!(!url.contains("scope="), "{url}");
    }

    #[test]
    fn permissions_are_named_and_the_unknown_ones_counted() {
        let (mut s, _rx) = calls::state();
        scene_details(&mut s);
        let Some(Ok(app)) = s.admin.apps.details.get_mut("900") else { panic!() };
        // All that Discord documents, and one it doesn't.
        app["integration_types_config"]["0"]["oauth2_install_params"]["permissions"] = (((1u64 << 54) - 1) | (1 << 62)).to_string().into();
        let rt = runtime(s);
        for name in ["Administrator", "View Server Subscription Insights", "Mark Messages as Official", "1 newer permissions"] {
            assert!(says(&rt, name), "{name}");
        }
    }

    #[test]
    fn a_change_seen_elsewhere_refreshes_only_the_server_on_screen() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_list(&mut s);
        s.admin_dispatch("GUILD_INTEGRATIONS_UPDATE", &json!({"guild_id": "101"}), &mut tx);
        assert!(calls::next_call(&mut rx).is_none());
        s.admin_dispatch("GUILD_INTEGRATIONS_UPDATE", &json!({"guild_id": "100"}), &mut tx);
        assert_eq!(calls::next_call(&mut rx).unwrap().1.path, "/guilds/100/integrations");
    }
}
