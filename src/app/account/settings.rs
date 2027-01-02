//! The account's sections of the settings: login details, two-factor, privacy, devices and connections.

use super::*;
use crate::app::settings::screen::{card, link, para, strong, switch};

/// What the sections show, fetched when they open.
#[derive(Default)]
pub(in crate::app) struct Data {
    me: Value,
    /// Why the login details couldn't be fetched.
    me_error: Option<String>,
    sessions: Option<Result<Value, String>>,
    connections: Option<Result<Value, String>>,
    privacy: Option<Result<Value, String>>,
}

type Slot = fn(&mut Data) -> &mut Option<Result<Value, String>>;

/// Two-factor needs a secret of this many base32 characters.
const SECRET_LEN: usize = 32;

const SERVICES: [(&str, &str); 16] = [
    ("github", "GitHub"),
    ("spotify", "Spotify"),
    ("steam", "Steam"),
    ("twitch", "Twitch"),
    ("youtube", "YouTube"),
    ("reddit", "Reddit"),
    ("twitter", "X"),
    ("bluesky", "Bluesky"),
    ("mastodon", "Mastodon"),
    ("battlenet", "Battle.net"),
    ("epicgames", "Epic Games"),
    ("riotgames", "Riot Games"),
    ("playstation", "PlayStation Network"),
    ("xbox", "Xbox"),
    ("roblox", "Roblox"),
    ("tiktok", "TikTok"),
];

fn new_secret() -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let random = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4(), uuid::Uuid::new_v4()];
    // Bytes 6 and 8 of a v4 id hold its version and variant.
    let bytes = random.iter().flat_map(|u| u.as_bytes().iter().enumerate()).filter(|(i, _)| *i != 6 && *i != 8);
    bytes.take(SECRET_LEN).map(|(_, b)| ALPHABET[usize::from(b % 32)] as char).collect()
}

fn codes_of(v: &Value) -> String {
    let list = v["backup_codes"].as_array().into_iter().flatten();
    list.filter(|c| c["consumed"] != true).filter_map(|c| c["code"].as_str()).collect::<Vec<_>>().join("\n")
}

impl State {
    /// Fetches what a section shows. What came last time stays on screen meanwhile.
    pub(in crate::app) fn load_account_page(&mut self, page: SettingsPage) {
        match page {
            SettingsPage::Account => {
                self.account.data.me_error = None;
                self.call(Request::get("/users/@me"), |s, result, _| match result {
                    Ok(v) => {
                        s.note_me(&v);
                        s.account.data.me = v;
                    }
                    Err(e) => s.account.data.me_error = Some(e),
                });
            }
            SettingsPage::Privacy => self.load_account("/users/@me/settings", |d| &mut d.privacy),
            SettingsPage::Devices => self.load_account("/auth/sessions", |d| &mut d.sessions),
            SettingsPage::Connections => self.load_account("/users/@me/connections", |d| &mut d.connections),
            SettingsPage::Apps => self.load_apps(),
            SettingsPage::Subscriptions => self.load_subscriptions(),
            SettingsPage::Billing => self.load_billing(),
            _ => {}
        }
    }

    fn load_account(&mut self, path: &str, slot: Slot) {
        // A new try shows that it is under way.
        let shown = slot(&mut self.account.data);
        if matches!(shown, Some(Err(_))) {
            *shown = None;
        }
        self.call(Request::get(path), move |s, result, _| *slot(&mut s.account.data) = Some(result));
    }

    /// Takes in changed account details; a new token replaces ours, which stopped working.
    fn account_changed(&mut self, v: &Value) {
        if let Some(token) = v["token"].as_str() {
            self.account.renewing = true;
            self.login(token.to_owned());
        }
        if v["id"].is_string() {
            self.note_me(v);
            self.account.data.me = v.clone();
        }
    }

    /// Discord ended our session. While our token is being replaced that is expected, and the
    /// new one logs in by itself.
    pub(in crate::app) fn session_ended(&mut self) {
        self.account.ended = true;
        self.settle_session();
    }

    pub(in crate::app) fn settle_session(&mut self) {
        if self.account.ended && !self.account.renewing && !self.calls.renewing() {
            self.logout();
            self.login.failed(tr("Your session ended. Log in again.").into());
        }
    }

    fn ask_username(&mut self, tx: &mut Tx) {
        let now = self.session.me.as_ref().map(|m| m.username.clone()).unwrap_or_default();
        let fields = vec![Field::text("name", tr("Username"), &now), Field::secret("password", tr("Current password"))];
        self.open_dialog(Dialog::new(tr("Change username"), tr("Save"), fields, |s, v, _| {
            let body = json!({"username": v.text("name").trim(), "password": v.text("password")});
            s.submit_call(Request::patch("/users/@me", body), |s, v, _| s.account_changed(&v));
        }), tx);
    }

    fn ask_password(&mut self, tx: &mut Tx) {
        let fields = vec![
            Field::secret("old", tr("Current password")),
            Field::secret("new", tr("New password (8 to 72 characters)")),
            Field::secret("again", tr("New password again")),
        ];
        self.open_dialog(Dialog::new(tr("Change password"), tr("Change"), fields, |s, v, _| {
            let new = v.text("new");
            if new != v.text("again") {
                return s.dialog_error(tr("The new passwords differ."));
            }
            if !(8..=72).contains(&new.chars().count()) {
                return s.dialog_error(tr("A password has 8 to 72 characters."));
            }
            let body = json!({"password": v.text("old"), "new_password": new});
            s.submit_call(Request::patch("/users/@me", body), |s, v, _| {
                s.account_changed(&v);
                s.toast(tr("Password changed: other devices are logged out"));
            });
        }), tx);
    }

    /// A verified address is changed with a code sent to it first.
    fn ask_email(&mut self, tx: &mut Tx) {
        if self.account.data.me["verified"] != true {
            return self.ask_new_email(None, tx);
        }
        self.call(Request::put("/users/@me/email", json!({})), |s, result, tx| {
            if let Err(e) = result {
                return s.overlays.notice = Some(tf!("Could not start changing the email: {e}", e = e));
            }
            let fields = vec![Field::note(tr("Discord sent a code to your current address.")), Field::text("code", tr("Code"), "")];
            s.open_dialog(Dialog::new(tr("Change email"), tr("Next"), fields, |s, v, _| {
                let body = json!({"code": v.text("code").trim()});
                s.submit_call(Request::post("/users/@me/email/verify-code", body), |s, v, tx| {
                    s.ask_new_email(v["token"].as_str().map(str::to_owned), tx)
                });
            }), tx);
        });
    }

    fn ask_new_email(&mut self, proof: Option<String>, tx: &mut Tx) {
        let fields = vec![Field::text("email", tr("New email"), ""), Field::secret("password", tr("Current password"))];
        self.open_dialog(Dialog::new(tr("Change email"), tr("Save"), fields, move |s, v, _| {
            let email = v.text("email").trim();
            if !email.contains('@') {
                return s.dialog_error(tr("Enter an email address."));
            }
            let mut body = json!({"email": email, "password": v.text("password")});
            if let Some(proof) = &proof {
                body["email_token"] = proof.clone().into();
            }
            s.submit_call(Request::patch("/users/@me", body), |s, v, _| {
                s.account_changed(&v);
                s.toast(tr("Open the link Discord sent to the new address"));
            });
        }), tx);
    }

    fn show_codes(&mut self, codes: String, tx: &mut Tx) {
        let copy = codes.clone();
        let fields = vec![Field::note(tr("Each code logs you in once without your phone. Keep them somewhere safe.")), Field::note(codes)];
        self.open_dialog(Dialog::new(tr("Backup codes"), tr("Copy"), fields, move |s, _, tx| {
            tx.copy(copy.clone());
            s.close_dialog();
            s.toast(tr("Backup codes copied"));
        }), tx);
    }

    /// Checks the password before showing a secret to set up.
    fn ask_totp(&mut self, tx: &mut Tx) {
        let fields = vec![Field::secret("password", tr("Password"))];
        self.open_dialog(Dialog::new(tr("Turn on two-factor login"), tr("Next"), fields, |s, v, _| {
            let password = v.text("password").to_owned();
            s.call(Request::post("/users/@me/mfa/totp/enable", json!({"password": password})), move |s, result, tx| {
                match result {
                    // A right password still fails, for want of the code.
                    Err(e) if e.contains("60005") || e.to_lowercase().contains("secret") => s.ask_totp_code(password, new_secret(), tx),
                    Err(e) => s.dialog_error(e),
                    Ok(v) => s.account_changed(&v),
                }
            });
        }), tx);
    }

    fn ask_totp_code(&mut self, password: String, secret: String, tx: &mut Tx) {
        let spaced = secret.as_bytes().chunks(4).filter_map(|c| std::str::from_utf8(c).ok()).collect::<Vec<_>>().join(" ");
        let fields = vec![
            Field::note(tr("Add this key to your authenticator app, then enter the code it shows.")),
            Field::note(spaced),
            Field::text("code", tr("6-digit code"), ""),
        ];
        self.open_dialog(Dialog::new(tr("Turn on two-factor login"), tr("Turn on"), fields, move |s, v, _| {
            let code: String = v.text("code").chars().filter(char::is_ascii_digit).collect();
            if code.len() != 6 {
                return s.dialog_error(tr("Enter the 6 digits your app shows."));
            }
            let body = json!({"password": password, "secret": secret, "code": code});
            s.submit_call(Request::post("/users/@me/mfa/totp/enable", body), |s, v, tx| {
                s.account_changed(&v);
                s.account.data.me["mfa_enabled"] = true.into();
                s.show_codes(codes_of(&v), tx);
            });
        }), tx);
    }

    fn ask_totp_off(&mut self, tx: &mut Tx) {
        let ask = tr("Your account will only need its password.");
        self.open_dialog(Dialog::confirm(tr("Turn off two-factor login"), ask, tr("Turn off"), |s, _, _| {
            s.submit_call(Request::post("/users/@me/mfa/totp/disable", json!({})), |s, v, _| {
                s.account_changed(&v);
                s.account.data.me["mfa_enabled"] = false.into();
            });
        }), tx);
    }

    /// Backup codes need the password and a key sent by email.
    fn ask_codes(&mut self, tx: &mut Tx) {
        let fields = vec![Field::secret("password", tr("Password"))];
        self.open_dialog(Dialog::new(tr("Backup codes"), tr("Next"), fields, |s, v, _| {
            let body = json!({"password": v.text("password")});
            s.submit_call(Request::post("/auth/verify/view-backup-codes-challenge", body), |s, challenge, tx| {
                let fields = vec![
                    Field::note(tr("Discord sent a key to your email.")),
                    Field::text("key", tr("Key"), ""),
                    Field::toggle("new", tr("Make new codes; the old ones stop working"), false),
                ];
                s.open_dialog(Dialog::new(tr("Backup codes"), tr("Show"), fields, move |s, v, _| {
                    let new = v.on("new");
                    let nonce = &challenge[if new { "regenerate_nonce" } else { "nonce" }];
                    let body = json!({"key": v.text("key").trim(), "nonce": nonce, "regenerate": new});
                    s.submit_call(Request::post("/users/@me/mfa/codes-verification", body), |s, v, tx| s.show_codes(codes_of(&v), tx));
                }), tx);
            });
        }), tx);
    }

    fn end_sessions(&mut self, hashes: Vec<String>) {
        self.call(Request::post("/auth/sessions/logout", json!({"session_id_hashes": hashes})), |s, result, _| match result {
            Ok(_) => {
                s.toast(tr("Logged out there"));
                s.load_account("/auth/sessions", |d| &mut d.sessions);
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not log it out: {e}", e = e)),
        });
    }

    fn change_connection(&mut self, request: Request) {
        self.call(request, |s, result, _| match result {
            Ok(_) => s.load_account("/users/@me/connections", |d| &mut d.connections),
            Err(e) => s.overlays.notice = Some(tf!("Could not change the connection: {e}", e = e)),
        });
    }

    /// Opens the page that links an account; `after` says what to do once that is done.
    pub(in crate::app) fn connect_service(&mut self, service: &str, after: &'static str) {
        self.call(Request::get(format!("/connections/{service}/authorize")), move |s, result, tx| match result {
            Ok(v) => match v["url"].as_str().filter(|u| u.starts_with("https://")) {
                Some(url) => {
                    if tx.open_url(url).is_ok() {
                        s.toast(after);
                    } else {
                        s.overlays.notice = Some(tr("No browser could be opened.").into());
                    }
                }
                None => s.overlays.notice = Some(tr("Discord sent no link for that service.").into()),
            },
            Err(e) => s.overlays.notice = Some(tf!("Could not start connecting: {e}", e = e)),
        });
    }

    fn change_privacy(&mut self, change: Value) {
        let show = |d: &mut Data, v: &Value| {
            if let Some(Ok(all)) = &mut d.privacy {
                for (k, x) in v.as_object().into_iter().flatten() {
                    all[k] = x.clone();
                }
            }
        };
        let before = match &self.account.data.privacy {
            Some(Ok(all)) => change.as_object().into_iter().flatten().map(|(k, _)| (k.clone(), all[k].clone())).collect(),
            _ => serde_json::Map::new(),
        };
        show(&mut self.account.data, &change);
        self.call(Request::patch("/users/@me/settings", change), move |s, result, _| {
            if let Err(e) = result {
                show(&mut s.account.data, &Value::Object(before));
                s.overlays.notice = Some(tf!("Could not save that: {e}", e = e));
            }
        });
    }

    /// Direct messages from one server's members, in its menu.
    pub(super) fn privacy_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        let g = guild.to_owned();
        items.push(MenuItem::new(tr("Direct messages from members"), move |s, _| {
            let g = g.clone();
            s.call(Request::get("/users/@me/settings"), move |s, result, tx| {
                let v = match result {
                    Ok(v) => v,
                    Err(e) => return s.overlays.notice = Some(tf!("Could not load your privacy settings: {e}", e = e)),
                };
                let blocked: Vec<String> = v["restricted_guilds"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect();
                let fields = vec![Field::toggle("allow", tr("People in this server can message you"), !blocked.contains(&g))];
                s.open_dialog(Dialog::new(tr("Direct messages"), tr("Save"), fields, move |s, v, _| {
                    let mut list: Vec<&String> = blocked.iter().filter(|b| **b != g).collect();
                    if !v.on("allow") {
                        list.push(&g);
                    }
                    s.submit_call(Request::patch("/users/@me/settings", json!({"restricted_guilds": list})), |s, _, _| s.toast(tr("Saved")));
                }), tx);
            });
        }));
    }
}

/// One thing with what can be done to it, which goes below where there is no room beside.
fn entry(key: &str, label: &str, value: &str, p: &Pal, actions: Vec<El>) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .min_h(sc(46.0))
        .px(sc(12.0))
        .py(sc(8.0))
        .gap(sc(8.0))
        .flex_wrap()
        .center_y()
        .radius(sc(6.0))
        .fill(p.side)
        .child(
            col()
                .grow(1.0)
                .flex_basis(sc(150.0))
                .min_w(0.0)
                .child(text(label.to_owned()).font(style(15.0, 600.0)).color(p.text).w_full().max_lines(1))
                .children((!value.is_empty()).then(|| text(value.to_owned()).font(style(13.0, 400.0)).color(p.muted).w_full().max_lines(1))),
        )
        .children(actions)
}

pub(super) fn failed(page: SettingsPage, error: &str, p: &Pal) -> El {
    col()
        .w_full()
        .gap(sc(12.0))
        .child(text(tf!("Could not load this: {e}", e = error)).font(style(14.0, 400.0)).color(p.danger).w_full().wrap())
        .child(row().child(button("settings-retry", tr("Retry"), Tone::Plain, p, move |s, _| s.load_account_page(page))))
}

/// What a section has fetched, or what stands in for it.
pub(super) fn fetched<'a, T>(slot: &'a Option<Result<T, String>>, page: SettingsPage, p: &Pal) -> Result<&'a T, El> {
    match slot {
        None => Err(para(tr("Loading…"), p)),
        Some(Err(e)) => Err(failed(page, e, p)),
        Some(Ok(v)) => Ok(v),
    }
}

/// An address with most of its name hidden, as this page may be on a shared screen.
fn masked(email: &str) -> String {
    match email.split_once('@') {
        Some((name, host)) => format!("{}…@{host}", name.chars().next().unwrap_or('…')),
        None => email.to_owned(),
    }
}

fn private(s: &State, v: String) -> String {
    if s.hides_personal() { tr("Hidden by streamer mode").to_owned() } else { v }
}

pub(in crate::app) fn login_page(s: &State, p: &Pal) -> El {
    let d = &s.account.data;
    let out = col().w_full().gap(sc(8.0));
    let out = out.children(s.session.me.as_ref().map(|me| {
        card(p)
            .child(
                row()
                    .w_full()
                    .padding(sc(16.0))
                    .gap(sc(16.0))
                    .center_y()
                    .child(avatar(s, me.display(), &me.id, 64.0, me.avatar_url(), p))
                    .child(strong(me.display(), p).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                    .child(button("account-profile", tr("Edit profile"), Tone::Primary, p, |s, _| s.edit_profile(None))),
            )
            .mb(sc(12.0))
    }));
    if d.me.is_null() {
        return out.child(match &d.me_error {
            Some(e) => failed(SettingsPage::Account, e, p),
            None => para(tr("Loading…"), p),
        });
    }
    let get = |k: &str| d.me[k].as_str().unwrap_or_default();
    let act = |key: &str, label: &str, press: fn(&mut State, &mut Tx)| button(key.to_owned(), label, Tone::Plain, p, press);
    let email = private(s, masked(get("email")));
    let checked = if d.me["verified"] == true { "" } else { tr(" (not confirmed)") };
    let two = d.me["mfa_enabled"] == true;
    let actions = if two {
        vec![act("mfa-codes", tr("Backup codes"), |s, tx| s.ask_codes(tx)), act("mfa-off", tr("Turn off"), |s, tx| s.ask_totp_off(tx))]
    } else {
        vec![act("mfa-on", tr("Turn on"), |s, tx| s.ask_totp(tx))]
    };
    out.child(entry("account-username", tr("Username"), get("username"), p, vec![act("change-username", tr("Change"), |s, tx| s.ask_username(tx))]))
        .child(entry("account-email", tr("Email"), &format!("{email}{checked}"), p, vec![act("change-email", tr("Change"), |s, tx| s.ask_email(tx))]))
        .child(entry("account-password", tr("Password"), "", p, vec![act("change-password", tr("Change"), |s, tx| s.ask_password(tx))]))
        .child(entry("account-mfa", tr("Two-factor login"), if two { tr("On") } else { tr("Off") }, p, actions))
}

pub(in crate::app) fn privacy_page(s: &State, p: &Pal) -> El {
    let activity = people::activity::settings_rows(p);
    let v = match fetched(&s.account.data.privacy, SettingsPage::Privacy, p) {
        Err(note) => return setting_list(std::iter::once(note.pb(sc(12.0))).chain(activity), p),
        Ok(v) => v,
    };
    let flag = |key: &'static str, label: &str, on: bool, change: Value| {
        setting_row(label, "", p, switch(key, label, on, move |s: &mut State, _: &mut Tx| s.change_privacy(change.clone())))
    };
    let open = v["default_guilds_restricted"] != true;
    let from = |k: &str| v["friend_source_flags"][k] == true;
    let friends = |k: &str| {
        let mut flags = json!({"all": from("all"), "mutual_friends": from("all") || from("mutual_friends"), "mutual_guilds": from("all") || from("mutual_guilds")});
        let on = flags[k] == true;
        flags[k] = json!(!on);
        // "Everyone" stands for all three.
        if k == "all" && !on {
            flags = json!({"all": true, "mutual_friends": true, "mutual_guilds": true});
        } else if k != "all" {
            flags["all"] = false.into();
        }
        json!({"friend_source_flags": flags})
    };
    let rows = [
        flag("privacy-dms", tr("Members of servers you join can message you"), open, json!({"default_guilds_restricted": open})),
        flag("privacy-all", tr("Everyone can send you friend requests"), from("all"), friends("all")),
        flag("privacy-friends", tr("Friends of friends can send you friend requests"), from("all") || from("mutual_friends"), friends("mutual_friends")),
        flag("privacy-guilds", tr("Server members can send you friend requests"), from("all") || from("mutual_guilds"), friends("mutual_guilds")),
    ];
    setting_list(rows.into_iter().chain(activity), p)
}

pub(in crate::app) fn devices_page(s: &State, p: &Pal) -> El {
    let v = match fetched(&s.account.data.sessions, SettingsPage::Devices, p) {
        Err(note) => return note,
        Ok(v) => v,
    };
    let list = v["user_sessions"].as_array().map_or(&[][..], Vec::as_slice);
    if list.is_empty() {
        return para(tr("No other devices are logged in."), p);
    }
    let hidden = s.hides_personal();
    let rows = list.iter().map(|x| {
        let info = &x["client_info"];
        let part = |k: &str| info[k].as_str().unwrap_or(tr("Unknown")).to_owned();
        let used = x["approx_last_used_time"].as_str().and_then(crate::model::epoch_seconds);
        let ago = used.map(|t| markdown::relative(t - chrono::Utc::now().timestamp())).unwrap_or_default();
        let hash = x["id_hash"].as_str().unwrap_or_default().to_owned();
        let key = format!("session-{hash}");
        let end = button(format!("session-end-{hash}"), tr("Log out"), Tone::Plain, p, move |s, _| s.end_sessions(vec![hash.clone()]));
        entry(&key, &tf!("{part} on {part2}", part = part("platform"), part2 = part("os")), &if hidden { ago } else { format!("{} · {ago}", part("location")) }, p, vec![end])
    });
    let out = col().w_full().gap(sc(8.0)).children(rows);
    let hashes: Vec<String> = list.iter().filter_map(|x| x["id_hash"].as_str().map(str::to_owned)).collect();
    if hashes.len() < 2 {
        return out;
    }
    out.child(row().pt(sc(8.0)).child(button("session-end-all", tr("Log out everywhere"), Tone::Danger, p, move |s, tx| {
        let hashes = hashes.clone();
        let ask = tr("This logs out every device in the list, this one too if it's there.");
        s.open_dialog(Dialog::confirm(tr("Log out everywhere"), ask, tr("Log out"), move |s, _, _| {
            s.close_dialog();
            // Discord takes 64 at a time.
            for some in hashes.chunks(64) {
                s.end_sessions(some.to_vec());
            }
        }), tx)
    })))
}

pub(in crate::app) fn connections_page(s: &State, p: &Pal) -> El {
    let add = row().pt(sc(8.0)).child(button("connection-add", tr("Connect a service"), Tone::Primary, p, |s, tx| {
        let at = tx.press_point().map_or(rune::PointerPress { x: 300.0, y: 300.0 }, |p| p.window());
        s.open_menu(at, SERVICES.iter().map(|&(id, name)| MenuItem::new(name, move |s, _| s.connect_service(id, tr("Finish in your browser, then open this page again")))).collect())
    }));
    let out = col()
        .w_full()
        .gap(sc(8.0))
        .child(para(tr("Services you linked to your account, like Spotify or Steam, which you can show on your profile. Apps and websites you gave access to your account are under Authorized apps."), p))
        .child(row().child(link("connections-apps", tr("Open Authorized apps"), p.link, |s, _| s.open_settings_page(SettingsPage::Apps)).px(0.0)));
    let v = match fetched(&s.account.data.connections, SettingsPage::Connections, p) {
        Err(note) => return out.child(note),
        Ok(v) => v,
    };
    let list = v.as_array().map_or(&[][..], Vec::as_slice);
    if list.is_empty() {
        return out.child(para(tr("No accounts are connected yet."), p)).child(add);
    }
    out.children(list.iter().map(|c| {
        let of = |k: &str| c[k].as_str().unwrap_or_default().to_owned();
        let path = format!("/users/@me/connections/{}/{}", of("type"), of("id"));
        let shown = c["visibility"].as_u64().unwrap_or(0) != 0;
        let service = SERVICES.iter().find(|s| s.0 == of("type")).map_or(of("type"), |s| s.1.to_owned());
        let flip = {
            let path = path.clone();
            button(format!("connection-show-{}", of("id")), if shown { tr("Hide from profile") } else { tr("Show on profile") }, Tone::Plain, p, move |s, _| {
                s.change_connection(Request::patch(path.clone(), json!({"visibility": u8::from(!shown)})))
            })
        };
        let remove = button(format!("connection-remove-{}", of("id")), tr("Remove"), Tone::Plain, p, move |s, _| s.change_connection(Request::delete(path.clone())));
        entry(&format!("connection-{}", of("id")), &service, &private(s, of("name")), p, vec![flip, remove])
    }))
    .child(add)
}

fn scene_data(s: &mut State, page: SettingsPage) {
    scene_main(s);
    s.open_settings_page(page);
    s.account.data = Data {
        me: json!({"username": "ann", "email": "ann@example.com", "verified": true, "mfa_enabled": true}),
        me_error: None,
        sessions: Some(Ok(json!({"user_sessions": [
            {"id_hash": "a", "approx_last_used_time": "2026-12-24T10:00:00+00:00", "client_info": {"os": "Linux", "platform": "Discord Client", "location": "Oslo, Norway"}},
            {"id_hash": "b", "approx_last_used_time": "2026-12-20T10:00:00+00:00", "client_info": {"os": "Android", "platform": "Discord Android", "location": "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch, Wales"}}]}))),
        connections: Some(Ok(json!([
            {"id": "1", "type": "github", "name": "ann-codes", "visibility": 1},
            {"id": "2", "type": "steam", "name": "The Shader Wizard of the Northern Reaches", "visibility": 0}]))),
        privacy: Some(Ok(json!({"default_guilds_restricted": false, "friend_source_flags": {"mutual_friends": true}}))),
    };
}

pub(in crate::app) fn scene_account(s: &mut State) {
    scene_data(s, SettingsPage::Account);
}

pub(in crate::app) fn scene_privacy(s: &mut State) {
    scene_data(s, SettingsPage::Privacy);
}

pub(in crate::app) fn scene_devices(s: &mut State) {
    scene_data(s, SettingsPage::Devices);
}

pub(in crate::app) fn scene_connections(s: &mut State) {
    scene_data(s, SettingsPage::Connections);
}

pub(in crate::app) fn scene_connections_empty(s: &mut State) {
    scene_connections(s);
    s.account.data.connections = Some(Ok(json!([])));
}

pub(in crate::app) fn scene_devices_loading(s: &mut State) {
    scene_devices(s);
    s.account.data.sessions = None;
}

pub(in crate::app) fn scene_devices_error(s: &mut State) {
    scene_devices(s);
    s.account.data.sessions = Some(Err("HTTP 503: upstream connect error".into()));
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn a_changed_password_logs_in_with_the_new_token() {
        let (mut s, mut rx) = testing::state();
        s.account_changed(&json!({"id": s.session.me.as_ref().unwrap().id, "username": "ann2", "token": "new"}));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Login(t)) if t == "new"));
        assert_eq!(s.session.me.as_ref().unwrap().username, "ann2");
    }

    #[test]
    fn the_old_session_ending_during_a_password_change_does_not_log_out() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let me = s.session.me.clone().unwrap();
        let change = |s: &mut State| s.call(Request::patch("/users/@me", json!({"new_password": "x"})), |s, r, _| {
            if let Ok(v) = r {
                s.account_changed(&v);
            }
        });
        change(&mut s);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.apply(Event::LoggedOut, &mut tx);
        assert!(s.session.me.is_some(), "the answer with the new token is still coming");
        s.answer_call(id, Ok(json!({"token": "new"})), &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Login(t)) if t == "new"));
        s.apply(Event::LoggedOut, &mut tx);
        assert!(s.session.me.is_some());
        s.apply(Event::LoggedIn { user: me, token: "new".into() }, &mut tx);
        // A refused change leaves a session that really ended.
        change(&mut s);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.apply(Event::LoggedOut, &mut tx);
        s.answer_call(id, Err("no".into()), &mut tx);
        assert!(s.session.me.is_none() && s.login.error().is_some());
    }

    #[test]
    fn two_factor_checks_the_password_before_showing_a_key() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.ask_totp(&mut tx);
        s.submit_dialog(&mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap(), json!({"password": ""}));
        s.answer_call(id, Err("Password does not match".into()), &mut tx);
        assert!(s.overlays.dialog.as_ref().unwrap().error.is_some());
        s.submit_dialog(&mut tx);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Err("Invalid two-factor secret".into()), &mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "the code is missing");
        let secret = new_secret();
        assert!(secret.len() == SECRET_LEN && secret.bytes().all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b)));
        assert_ne!(secret, new_secret());
        assert_eq!(codes_of(&json!({"backup_codes": [{"code": "a", "consumed": false}, {"code": "b", "consumed": true}]})), "a");
    }

    #[test]
    fn privacy_shows_at_once_and_goes_back_when_refused() {
        let (mut s, mut rx) = testing::state();
        s.account.data.privacy = Some(Ok(json!({"default_guilds_restricted": false, "other": 1})));
        s.change_privacy(json!({"default_guilds_restricted": true}));
        let shown = |s: &State| s.account.data.privacy.clone().unwrap().unwrap()["default_guilds_restricted"] == true;
        assert!(shown(&s));
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.body.unwrap()), ("PATCH", json!({"default_guilds_restricted": true})));
        s.answer_call(id, Err("no".into()), &mut Tx::default());
        assert!(!shown(&s));
        assert_eq!(masked("ann@example.com"), "a…@example.com");
    }
}
