//! Moderation, and server, channel and role settings.

mod channels;
pub(super) mod log;
pub(super) mod moderation;
mod roles;
pub(super) mod settings;

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Admin {
    /// What Discord sent for each settings list, by path.
    lists: HashMap<String, Result<Value, String>>,
    tab: settings::Tab,
    /// Messages picked for deleting together, of one channel.
    selected: Vec<String>,
    selected_in: String,
}

impl State {
    pub(super) fn admin_dispatch(&mut self, _kind: &str, _data: &Value, _tx: &mut Tx) -> bool {
        false
    }

    pub(super) fn admin_tick(&mut self, _tx: &mut Tx) -> bool {
        false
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
        self.call(Request::get(path.clone()), move |s, result, _| _ = s.admin.lists.insert(path, result));
    }

    /// Makes a change, then fetches `list` again.
    fn change_list(&mut self, request: Request, list: &str) {
        let list = list.to_owned();
        self.call(request, move |s, result, _| match result {
            Ok(_) => s.load_list(list),
            Err(e) => s.notice = Some(e),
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

/// A list's rows, or what stands in for them.
fn rows<'a>(s: &'a State, path: &str, empty: &str, p: &Pal) -> Result<Vec<&'a Value>, El> {
    let note = |t: String| text(t).font(style(14.0, 400.0)).color(p.muted).w_full().wrap();
    match s.admin.lists.get(path) {
        None => Err(note(tr("Loading…").into())),
        Some(Err(e)) => Err(note(tf!("Could not load this: {e}", e = e))),
        Some(Ok(v)) => {
            let list: Vec<&Value> = v.as_array().into_iter().flatten().collect();
            if list.is_empty() { Err(note(empty.to_owned())) } else { Ok(list) }
        }
    }
}

/// A named row with buttons at its end.
fn line(key: String, name: &str, hint: &str, p: &Pal, actions: Vec<El>) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(sc(48.0))
        .px(sc(12.0))
        .py(sc(6.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(6.0))
        .fill(p.side)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(name.to_owned()).font(style(15.0, 600.0)).color(p.text))
                .children((!hint.is_empty()).then(|| text(hint.to_owned()).font(style(12.0, 400.0)).color(p.muted))),
        )
        .children(actions)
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
        s.guild_info.insert("100".into(), GuildInfo { roles, my_roles: vec!["5".into()], owner_id: Some("1000".into()), ..Default::default() });
    }
}
