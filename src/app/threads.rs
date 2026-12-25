//! Threads, forum posts and scheduled events.

pub(super) mod events;
pub(super) mod forum;

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Threads {
    joined: HashSet<String>,
    /// People in a thread, loaded when its member list opens.
    members: HashMap<String, Vec<User>>,
    pub(super) forums: HashMap<String, forum::View>,
    /// Tags picked for the post being written.
    pub(super) post_tags: HashSet<String>,
    /// First messages of forum posts; `None` when they were deleted.
    starters: HashMap<String, Option<Message>>,
    starters_asked: HashSet<String>,
    events: HashMap<String, Vec<events::Event>>,
}

const DAYS: [(&str, &str); 4] = [("60", "1 hour"), ("1440", "1 day"), ("4320", "3 days"), ("10080", "1 week")];

impl State {
    pub(super) fn threads_dispatch(&mut self, kind: &str, data: &Value, _tx: &mut Tx) -> bool {
        let events = self.events_dispatch(kind, data);
        self.membership_dispatch(kind, data) || events
    }

    pub(super) fn threads_tick(&mut self, _tx: &mut Tx) -> bool {
        self.request_starters();
        false
    }

    fn membership_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let me = self.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
        let id = data["id"].as_str().unwrap_or_default().to_owned();
        match kind {
            // Every thread sent at login is one we're in.
            "READY" => {
                self.thread_tools.joined.clear();
                for t in data["guilds"].as_array().into_iter().flatten().flat_map(|g| g["threads"].as_array()).flatten() {
                    if let Ok(thread) = serde_json::from_value::<Channel>(t.clone()) {
                        self.thread_tools.joined.insert(thread.id.clone());
                        self.upsert_thread(thread);
                    }
                }
            }
            "THREAD_CREATE" | "THREAD_UPDATE" if data["member"].is_object() => {
                self.thread_tools.joined.insert(id);
            }
            "THREAD_MEMBER_UPDATE" => {
                self.thread_tools.joined.insert(id);
            }
            "THREAD_LIST_SYNC" => {
                for m in data["members"].as_array().into_iter().flatten() {
                    if let Some(t) = m["id"].as_str() {
                        self.thread_tools.joined.insert(t.to_owned());
                    }
                }
            }
            "THREAD_MEMBERS_UPDATE" => {
                let added = data["added_members"].as_array().into_iter().flatten();
                let removed = data["removed_member_ids"].as_array().into_iter().flatten();
                if added.clone().any(|m| m["user_id"] == me.as_str()) {
                    self.thread_tools.joined.insert(id.clone());
                }
                if removed.clone().any(|m| *m == me.as_str()) {
                    self.thread_tools.joined.remove(&id);
                }
                if let Some(list) = self.thread_tools.members.get_mut(&id) {
                    list.retain(|u| !removed.clone().any(|r| *r == u.id.as_str()));
                    for m in added {
                        if let Ok(user) = serde_json::from_value::<User>(m["member"]["user"].clone())
                            && !list.iter().any(|u| u.id == user.id)
                        {
                            list.push(user);
                        }
                    }
                }
                let count = data["member_count"].as_u64();
                let lists = self.threads.values_mut().chain(self.archived_threads.values_mut());
                if let (Some(t), Some(n)) = (lists.flatten().find(|t| t.id == id), count) {
                    t.member_count = Some(n as u32);
                }
            }
            "THREAD_DELETE" => _ = self.thread_tools.joined.remove(&id),
            _ => return false,
        }
        true
    }

    /// Threads listed under a channel in the sidebar: ours, and the open one.
    pub(super) fn sidebar_threads(&self, channel: &str) -> impl Iterator<Item = &Channel> {
        self.threads.get(channel).into_iter().flatten().filter(|t| {
            self.thread_tools.joined.contains(&t.id) || self.channel.as_deref() == Some(t.id.as_str())
        })
    }

    pub(super) fn threads_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        let Some(c) = self.channel(&m.channel_id) else { return };
        if c.is_thread() || c.is_dm() || !self.can(&c.id, perm::CREATE_PUBLIC_THREADS) {
            return;
        }
        // A thread started from a message has the message's id.
        if self.channel(&m.id).is_some() {
            let id = m.id.clone();
            items.push(MenuItem::new(tr("Open thread"), move |s, tx| s.open_channel(&id, tx)));
            return;
        }
        let (channel, message) = (c.id.clone(), m.id.clone());
        items.push(MenuItem::new(tr("Create thread"), move |s, tx| s.ask_new_thread(&channel, Some(&message), tx)));
    }

    /// Adds someone to the open thread.
    pub(super) fn threads_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        let Some(t) = self.current_channel().filter(|c| c.is_thread() && !self.is_closed_channel()) else { return };
        let path = format!("/channels/{}/thread-members/{}", t.id, user.id);
        items.push(MenuItem::new(tr("Add to this thread"), move |s, _| {
            s.call_or_notice(tr("Could not add them"), Request::put(path.clone(), json!({})));
        }));
    }

    pub(super) fn threads_channel_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        if !c.is_thread() {
            let any = self.can(&c.id, perm::CREATE_PUBLIC_THREADS) || self.can(&c.id, perm::CREATE_PRIVATE_THREADS);
            if matches!(c.kind, 0 | 5) && any {
                let id = c.id.clone();
                items.push(MenuItem::new(tr("Create thread"), move |s, tx| s.ask_new_thread(&id, None, tx)));
            }
            return;
        }
        let id = c.id.clone();
        if self.thread_tools.joined.contains(&id) {
            items.push(MenuItem::new(tr("Leave thread"), move |s, _| s.set_joined(&id, false)));
        } else {
            items.push(MenuItem::new(tr("Join thread"), move |s, _| s.set_joined(&id, true)));
        }
        let id = c.id.clone();
        items.push(MenuItem::new(tr("Thread members"), move |s, _| s.open_thread_members(&id)));
        let manage = self.can(&c.id, perm::MANAGE_THREADS);
        let meta = c.thread_metadata.clone().unwrap_or_default();
        // Its author may change an open thread that a moderator hasn't locked.
        if !manage && (meta.locked || !c.owner_id.as_deref().is_some_and(|o| self.is_me(o))) {
            return;
        }
        let thread = c.clone();
        items.push(MenuItem::new(tr("Edit thread"), move |s, tx| s.edit_thread(&thread, tx)));
        let patch = |label: &str, change: Value| {
            let id = c.id.clone();
            MenuItem::new(label, move |s, _| s.patch_thread(&id, change.clone()))
        };
        items.push(if meta.archived {
            patch(tr("Reopen thread"), json!({"archived": false}))
        } else {
            patch(tr("Archive thread"), json!({"archived": true}))
        });
        if manage {
            items.push(if meta.locked {
                patch(tr("Unlock thread"), json!({"locked": false}))
            } else {
                patch(tr("Lock thread"), json!({"locked": true}))
            });
            let (id, name) = (c.id.clone(), c.title());
            items.push(MenuItem::danger(tr("Delete thread"), move |s, tx| {
                let id = id.clone();
                let ask = tf!("Delete {name} and all its messages? This can't be undone.", name = name);
                s.open_dialog(Dialog::confirm(tr("Delete thread"), ask, tr("Delete"), move |s, _, _| {
                    let gone = id.clone();
                    s.submit_call(Request::delete(format!("/channels/{id}")), move |s, _, _| {
                        let parent = s.channel(&gone).and_then(|c| c.parent_id.clone());
                        s.remove_thread(&gone, parent.as_deref());
                    });
                }), tx);
            }));
        }
    }

    pub(super) fn threads_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        let g = guild.to_owned();
        items.push(MenuItem::new(tr("Events"), move |s, _| s.open_events(&g)));
    }

    fn set_joined(&mut self, id: &str, on: bool) {
        let path = format!("/channels/{id}/thread-members/@me");
        let request = if on { Request::put(path, json!({})) } else { Request::delete(path) };
        let id = id.to_owned();
        self.call(request, move |s, result, _| match result {
            Ok(_) if on => _ = s.thread_tools.joined.insert(id),
            Ok(_) => _ = s.thread_tools.joined.remove(&id),
            Err(e) if on => s.notice = Some(tf!("Could not join the thread: {e}", e = e)),
            Err(e) => s.notice = Some(tf!("Could not leave the thread: {e}", e = e)),
        });
    }

    fn patch_thread(&mut self, id: &str, change: Value) {
        self.call(Request::patch(format!("/channels/{id}"), change), |s, result, _| match result {
            Ok(v) => s.note_thread(&v),
            Err(e) => s.notice = Some(tf!("Could not change the thread: {e}", e = e)),
        });
    }

    fn note_thread(&mut self, v: &Value) {
        if let Ok(thread) = serde_json::from_value::<Channel>(v.clone())
            && thread.is_thread()
        {
            self.upsert_thread(thread);
        }
    }

    fn ask_new_thread(&mut self, channel: &str, message: Option<&str>, tx: &mut Tx) {
        let public = self.can(channel, perm::CREATE_PUBLIC_THREADS);
        let private = self.can(channel, perm::CREATE_PRIVATE_THREADS);
        let news = self.channel(channel).is_some_and(|c| c.kind == 5);
        let mut fields = vec![
            Field::text("name", tr("Thread name"), ""),
            Field::choice("archive", tr("Hide after no activity for"), DAYS.map(|(v, l)| (v, tr(l))), "4320"),
        ];
        // A thread from a message, or in an announcement channel, is always public.
        if message.is_none() && private && !news {
            fields.push(Field::toggle("private", tr("Private: only people you add can see it"), !public));
        }
        let path = match message {
            Some(m) => format!("/channels/{channel}/messages/{m}/threads"),
            None => format!("/channels/{channel}/threads"),
        };
        let from_channel = message.is_none();
        self.open_dialog(Dialog::new(tr("New thread"), tr("Create"), fields, move |s, v, _| {
            let name = v.text("name").trim();
            if !(1..=100).contains(&name.chars().count()) {
                return s.dialog_error(tr("A thread name has 1 to 100 characters."));
            }
            let archive: u64 = v.text("archive").parse().unwrap_or(4320);
            let mut body = json!({"name": name, "auto_archive_duration": archive});
            if from_channel {
                body["type"] = json!(if news { 10 } else if v.on("private") { 12 } else { 11 });
            }
            s.submit_call(Request::post(path.clone(), body), |s, v, tx| {
                s.note_thread(&v);
                if let Some(id) = v["id"].as_str() {
                    s.thread_tools.joined.insert(id.to_owned());
                    s.open_channel(id, tx);
                }
            });
        }), tx);
    }

    fn edit_thread(&mut self, c: &Channel, tx: &mut Tx) {
        let archive = c.thread_metadata.as_ref().and_then(|m| m.auto_archive_duration).unwrap_or(4320);
        let mut fields = vec![
            Field::text("name", tr("Name"), c.name.as_deref().unwrap_or_default()),
            Field::choice("archive", tr("Hide after no activity for"), DAYS.map(|(v, l)| (v, tr(l))), &archive.to_string()),
        ];
        let forum = c.parent_id.as_deref().and_then(|p| self.channel(p)).filter(|p| p.is_forum() && !p.available_tags.is_empty());
        let tagged = forum.is_some();
        if let Some(forum) = forum {
            fields.push(Field::checks("tags", tr("Tags (up to 5)"), self.tag_choices(forum, &|id| c.applied_tags.iter().any(|t| t == id))));
        }
        let id = c.id.clone();
        self.open_dialog(Dialog::new(tr("Edit thread"), tr("Save"), fields, move |s, v, _| {
            let name = v.text("name").trim();
            if !(1..=100).contains(&name.chars().count()) {
                return s.dialog_error(tr("A thread name has 1 to 100 characters."));
            }
            let archive: u64 = v.text("archive").parse().unwrap_or(4320);
            let mut body = json!({"name": name, "auto_archive_duration": archive});
            if tagged {
                if v.many("tags").len() > 5 {
                    return s.dialog_error(tr("Choose at most 5 tags."));
                }
                body["applied_tags"] = json!(v.many("tags"));
            }
            s.submit_call(Request::patch(format!("/channels/{id}"), body), |s, v, _| s.note_thread(&v));
        }), tx);
    }

    fn open_thread_members(&mut self, id: &str) {
        let thread = id.to_owned();
        self.call(Request::get(format!("/channels/{id}/thread-members?with_member=true&limit=100")), move |s, result, _| {
            match result {
                Ok(v) => {
                    let people = v.as_array().into_iter().flatten();
                    let people = people.filter_map(|m| serde_json::from_value(m["member"]["user"].clone()).ok()).collect();
                    s.thread_tools.members.insert(thread, people);
                }
                Err(e) => s.notice = Some(tf!("Could not load the thread's members: {e}", e = e)),
            }
        });
        let id = id.to_owned();
        self.open_page(tr("Thread members"), move |s, p| members_page(s, &id, p));
    }
}

fn members_page(s: &State, id: &str, p: &Pal) -> El {
    let mut list = col().w_full().max_w(sc(560.0)).gap(sc(4.0));
    let Some(people) = s.thread_tools.members.get(id) else {
        return list.child(text(tr("Loading…")).font(style(14.0, 400.0)).color(p.muted));
    };
    let may_remove = s.can(id, perm::MANAGE_THREADS);
    for u in people {
        let (profile, path) = (u.clone(), format!("/channels/{id}/thread-members/{}", u.id));
        let person = row()
            .key(format!("thread-member-{}", u.id))
            .role("button")
            .label(tf!("View {display}'s profile", display = u.display()))
            .grow(1.0)
            .h(sc(44.0))
            .px(sc(8.0))
            .gap(sc(10.0))
            .center_y()
            .radius(sc(4.0))
            .hover(p.hover)
            .child(people::status::face(s, u, 32.0, p))
            .child(text(u.display().to_owned()).font(style(15.0, 500.0)).color(p.text))
            .on_press(move |s: &mut State| s.show_profile(profile.clone()));
        let remove = (may_remove && !s.is_me(&u.id)).then(|| {
            button(format!("thread-remove-{}", u.id), tr("Remove"), Tone::Plain, p, move |s, _| {
                s.call_or_notice(tr("Could not remove them"), Request::delete(path.clone()))
            })
        });
        list = list.child(row().w_full().gap(sc(8.0)).center_y().child(person).children(remove));
    }
    list
}

pub(super) fn scene_sidebar_threads(s: &mut State) {
    scene_main(s);
    let thread = |id: &str, name: &str| Channel {
        id: id.into(),
        kind: 11,
        name: Some(name.into()),
        parent_id: Some("20".into()),
        ..Default::default()
    };
    s.threads.insert("20".into(), vec![thread("61", "Release checklist"), thread("62", "Off topic")]);
    s.thread_tools.joined.extend(["61".to_owned(), "62".to_owned()]);
    let menu = s.channel_menu("61");
    s.open_menu(rune::PointerPress { x: 180.0, y: 140.0 }, menu);
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    #[test]
    fn a_thread_from_a_message_opens_and_is_joined() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let m = s.messages["20"][0].clone();
        let mut items = Vec::new();
        s.threads_message_items(&m, &mut items);
        items[0].run(&mut s, &mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "it needs a name");
        s.close_dialog();
        s.call(Request::post(format!("/channels/20/messages/{}/threads", m.id), json!({})), |s, v, _| s.note_thread(&v.unwrap()));
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"id": m.id, "type": 11, "name": "t", "parent_id": "20"})), &mut tx);
        s.thread_tools.joined.insert(m.id.clone());
        assert_eq!(s.sidebar_threads("20").count(), 1);
        items.clear();
        s.threads_message_items(&m, &mut items);
        assert_eq!(items[0].label(), "Open thread");
    }

    #[test]
    fn membership_follows_the_gateway_and_managing_needs_rights() {
        let (mut s, _rx) = testing::state();
        let me = s.me.as_ref().unwrap().id.clone();
        s.note_thread(&json!({"id": "61", "type": 11, "name": "t", "parent_id": "20", "owner_id": "9"}));
        s.membership_dispatch("THREAD_MEMBERS_UPDATE", &json!({"id": "61", "member_count": 4, "added_members": [{"user_id": me}]}));
        assert_eq!(s.channel("61").unwrap().member_count, Some(4));
        assert_eq!(s.sidebar_threads("20").count(), 1);
        let labels = |s: &State| {
            let mut items = Vec::new();
            s.threads_channel_items(&s.channel("61").unwrap().clone(), &mut items);
            items.iter().map(|i| i.label().to_owned()).collect::<Vec<_>>()
        };
        let role = crate::model::GuildRole { id: "100".into(), permissions: perm::VIEW_CHANNEL, ..Default::default() };
        s.guild_info.insert("100".into(), GuildInfo { roles: vec![role], ..Default::default() });
        assert_eq!(labels(&s), ["Leave thread", "Thread members"]);
        s.guild_info.get_mut("100").unwrap().roles[0].permissions |= perm::MANAGE_THREADS;
        assert_eq!(labels(&s), ["Leave thread", "Thread members", "Edit thread", "Archive thread", "Lock thread", "Delete thread"]);
        s.membership_dispatch("THREAD_MEMBERS_UPDATE", &json!({"id": "61", "removed_member_ids": [me]}));
        assert_eq!(s.sidebar_threads("20").count(), 0);
    }
}
