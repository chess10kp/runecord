//! Moderation, and server, channel and role settings.

pub(super) mod channels;
pub(super) mod log;
mod members;
pub(super) mod moderation;
mod onboarding;
mod pages;
mod roles;
pub(super) mod settings;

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

impl State {
    pub(super) fn admin_dispatch(&mut self, _kind: &str, _data: &Value, _tx: &mut Tx) -> bool {
        false
    }

    pub(super) fn admin_tick(&mut self, tx: &mut Tx) -> bool {
        if self.overlays.pages.is_empty() {
            return false;
        }
        if self.admin.tab == settings::Tab::Members {
            self.members_tick(tx);
        }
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
