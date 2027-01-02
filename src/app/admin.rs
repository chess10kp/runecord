//! Moderation, and server, channel and role settings.

pub(super) mod apps;
pub(super) mod boosts;
pub(super) mod channels;
pub(super) mod log;
mod members;
pub(super) mod moderation;
pub(super) mod monetization;
mod onboarding;
mod pages;
mod roles;
pub(super) mod settings;
pub(super) mod subscriptions;

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Admin {
    /// How wide the window is, before scale; pages leave columns out of a narrow one.
    pub(super) width: std::cell::Cell<f32>,
    /// What Discord sent for each settings list, by path.
    lists: HashMap<String, Result<Value, String>>,
    tab: settings::Tab,
    /// The server whose settings are open.
    guild: String,
    draft: settings::Draft,
    apps: apps::Apps,
    boosts: boosts::Boosts,
    reload: Reload,
    /// The bar flashes until then: leaving would lose changes.
    nag_until: f64,
    /// The open page's search box.
    find: TextEdit,
    /// The role being edited, instead of the list.
    role: Option<String>,
    role_tab: roles::RoleTab,
    /// The entry showing its details.
    open_row: Option<String>,
    /// The page inside the page, like Integrations' webhooks.
    sub: bool,
    /// Members: what was last searched for, the box's text at the last tick, and since when.
    searched: (String, f64),
    seen: String,
    typed_at: Option<f64>,
    /// When to ask for the members again, while Discord is indexing them.
    again_at: Option<f64>,
    sort: u64,
    page: usize,
    /// The audit log's filters, and whether older entries may follow.
    log_user: Option<String>,
    log_action: Option<u64>,
    log_more: bool,
    /// Messages picked for deleting together, of one channel.
    selected: Vec<String>,
    selected_in: String,
}

/// When a page that shows what is also changed elsewhere is loaded again.
#[derive(Default)]
struct Reload {
    /// Discord's page was opened from here, so what we show may be out of date.
    away: bool,
    /// It waits while another page is on top.
    at: Option<f64>,
}

impl State {
    pub(super) fn admin_dispatch(&mut self, kind: &str, data: &Value, tx: &mut Tx) -> bool {
        if kind == "GUILD_INTEGRATIONS_UPDATE" {
            self.apps_changed(&data["guild_id"]);
        }
        let stale = match self.admin.tab {
            settings::Tab::BoostStatus => boosts::changed_by(kind, data, &self.admin.guild),
            settings::Tab::Subscriptions | settings::Tab::Monetization => kind == "USER_SUBSCRIPTIONS_UPDATE",
            _ => false,
        };
        if stale && self.server_settings_open() {
            // One change sends several of these.
            self.admin.reload.at = Some(self.now + 1.0);
            tx.wake_after(std::time::Duration::from_secs(1));
        }
        false
    }

    pub(super) fn admin_tick(&mut self, tx: &mut Tx) -> bool {
        if self.overlays.pages.is_empty() {
            return false;
        }
        if self.admin.tab == settings::Tab::Members {
            self.members_tick(tx);
        }
        self.reload_tick(tx);
        if self.admin.nag_until == 0.0 {
            return false;
        }
        if self.now < self.admin.nag_until {
            tx.wake_after(std::time::Duration::from_secs_f64(self.admin.nag_until - self.now));
            return false;
        }
        self.admin.nag_until = 0.0;
        true
    }

    fn server_settings_on_top(&self) -> bool {
        self.overlays.pages.last().is_some_and(|p| p.kind == dialog::PageKind::ServerSettings)
    }

    /// The settings are open, maybe with another page over them.
    fn server_settings_open(&self) -> bool {
        self.overlays.pages.iter().any(|p| p.kind == dialog::PageKind::ServerSettings)
    }

    /// Loads boosts or subscriptions again if they are on screen, now or once nothing covers them.
    fn reload_page(&mut self) {
        self.admin.reload.at = None;
        let load = match self.admin.tab {
            settings::Tab::BoostStatus => Self::load_boosts,
            settings::Tab::Subscriptions => Self::load_tier_page,
            settings::Tab::Monetization => Self::load_monetization,
            _ => return,
        };
        if self.server_settings_on_top() {
            load(self);
        } else if self.server_settings_open() {
            self.admin.reload.at = Some(self.now);
        }
    }

    fn reload_tick(&mut self, tx: &mut Tx) {
        let Some(at) = self.admin.reload.at else { return };
        if !self.server_settings_open() {
            self.admin.reload.at = None;
        } else if self.server_settings_on_top() {
            if self.now < at {
                return tx.wake_after(std::time::Duration::from_secs_f64(at - self.now));
            }
            self.reload_page();
        }
    }

    /// Paying and setting up happen on Discord's own pages.
    fn open_official(&mut self, url: &str, tx: &mut Tx) {
        if tx.open_url(url).is_ok() {
            self.admin.reload.away = true;
        } else {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }

    /// The window is in front again, maybe after a visit to one of Discord's pages.
    pub(super) fn admin_returned(&mut self) {
        self.apps_returned();
        if std::mem::take(&mut self.admin.reload.away) {
            self.reload_page();
        }
    }

    /// Closes the page on top as the user asks, unless it holds unsaved changes.
    pub(super) fn leave_page(&mut self) {
        if self.keeps_draft() {
            return;
        }
        self.close_page();
    }

    pub(super) fn admin_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        self.select_items(m, items);
    }

    pub(super) fn admin_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        self.moderation_items(user, items);
    }

    pub(super) fn admin_channel_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        self.channel_admin_items(c, items);
    }

    pub(super) fn admin_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        self.settings_items(guild, items);
        self.boost_items(guild, items);
        self.subscription_items(guild, items);
    }

    /// Fetches a settings list again; the last one stays on screen meanwhile.
    fn load_list(&mut self, path: impl Into<String>) {
        let path = path.into();
        self.call(Request::get(path.clone()), move |s, result, _| {
            let result = match result {
                // A server that never had rules has no form.
                Err(e) if path.ends_with("/member-verification") && e.starts_with("HTTP 404") => Ok(Value::Null),
                r => r,
            };
            s.admin.lists.insert(path, result);
            s.settle_draft();
        });
    }

    /// Makes a change, then fetches `list` again.
    fn change_list(&mut self, request: Request, list: &str) {
        let list = list.to_owned();
        self.call(request, move |s, result, _| match result {
            Ok(_) => s.load_list(list),
            Err(e) => s.overlays.notice = Some(e),
        });
    }

    /// The open form's request, then `list` again.
    fn submit_to_list(&mut self, request: Request, list: &str) {
        let list = list.to_owned();
        self.submit_call(request, move |s, _, _| s.load_list(list));
    }

    /// Asks before a deletion.
    fn ask_delete(&mut self, title: &str, question: String, request: Request, list: &str, tx: &mut Tx) {
        let list = list.to_owned();
        self.open_dialog(Dialog::confirm(title, question, tr("Delete"), move |s, _, _| s.submit_to_list(request.clone(), &list)), tx);
    }
}

fn seconds(v: &Value) -> Option<i64> {
    crate::model::epoch_seconds(v.as_str()?)
}

fn local(at: i64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&chrono::Local)
}

fn day(at: i64) -> String {
    i18n::date(&local(at), "%B %-d, %Y")
}

/// For scenes.
fn in_days(days: i64) -> String {
    (crate::clock::now() + chrono::Duration::days(days)).to_rfc3339()
}

fn wrapped(list: impl IntoIterator<Item = El>) -> El {
    row().w_full().flex_wrap().gap(sc(8.0)).children(list)
}

fn badge(words: &str, color: Color, p: &Pal) -> El {
    el().px(sc(8.0)).py(sc(3.0)).radius(control_radius()).fill(p.panel).child(text(words.to_owned()).font(style(12.0, 600.0)).color(color))
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// Why `path` didn't load, and a way to ask again.
fn list_failed(path: &str, error: &str, p: &Pal) -> El {
    let path = path.to_owned();
    failed(format!("retry-{path}"), tf!("Could not load this: {e}", e = error), p, move |s, _| {
        s.admin.lists.remove(&path);
        // These are kept by a name of their own, as they are searches.
        if path == log::log_path(&s.admin.guild) {
            s.load_log(false);
        } else if path == members::list_key(&s.admin.guild) {
            s.search_members();
        } else if path == s.members_key() {
            s.load_role_members();
        } else if path == s.tiers_path(&s.admin.guild) {
            s.load_tiers();
        } else {
            s.load_list(path.clone());
        }
    })
}

/// A list's rows, or what stands in for them.
fn rows<'a>(s: &'a State, path: &str, empty: &str, p: &Pal) -> Result<Vec<&'a Value>, El> {
    let note = |t: String| text(t).font(style(14.0, 400.0)).color(p.muted).w_full().wrap();
    match s.admin.lists.get(path) {
        None => Err(note(tr("Loading…").into())),
        Some(Err(e)) => Err(list_failed(path, e, p)),
        Some(Ok(v)) => {
            let list: Vec<&Value> = v.as_array().into_iter().flatten().collect();
            if list.is_empty() { Err(note(empty.to_owned())) } else { Ok(list) }
        }
    }
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;

    /// The state with us in server 100 under a role with `bits` at position 5.
    pub fn with_role(s: &mut State, bits: u64) {
        let role = |id: &str, position: i32, permissions: u64| crate::model::GuildRole {
            id: id.into(),
            name: format!("role{id}"),
            position,
            permissions,
            ..Default::default()
        };
        let roles = vec![role("100", 0, perm::VIEW_CHANNEL | perm::SEND_MESSAGES), role("5", 5, bits), role("9", 9, 0), role("2", 2, 0)];
        s.guilds.set_info("100".into(), GuildInfo { roles, my_roles: vec!["5".into()], owner_id: Some("1000".into()), ..Default::default() });
    }
}
