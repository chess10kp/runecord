//! Threads, forum posts and scheduled events.

pub(super) mod posts;

pub(super) mod archive;
pub(super) mod events;
pub(super) mod forum;

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

/// Threads by parent channel, forum loading, the post being written and thread extras.
///
/// A thread is listed once: among its parent's active threads or its archived ones.
#[derive(Default)]
pub struct Threads {
    /// Active threads keyed by their parent channel ID.
    active: HashMap<String, Vec<Channel>>,
    /// Archived threads keyed by their parent channel ID.
    archived: HashMap<String, Vec<Channel>>,
    archives: HashMap<String, archive::Archive>,
    forum_loaded: HashSet<String>,
    forum_loading: HashSet<String>,
    /// When each forum's posts were last asked for, on the tick clock.
    fetched_at: HashMap<String, f64>,
    post: Post,
    joined: HashSet<String>,
    forums: HashMap<String, forum::View>,
    /// First messages of forum posts; `None` when they were deleted.
    starters: HashMap<String, Option<Message>>,
    starters_asked: HashSet<String>,
    /// Forum posts on screen.
    visible_posts: HashSet<String>,
    events: HashMap<String, Vec<events::Event>>,
}

/// The forum post being written.
#[derive(Default)]
struct Post {
    open: bool,
    title: TextEdit,
    body: TextEdit,
    /// Tags picked for it.
    tags: HashSet<String>,
    sending: bool,
    error: Option<String>,
}

/// Latest activity first.
fn ordered(list: &mut [Channel]) {
    list.sort_by(|a, b| {
        snowflake_cmp(b.last_message_id.as_deref().unwrap_or(&b.id), a.last_message_id.as_deref().unwrap_or(&a.id))
            .then_with(|| snowflake_cmp(&b.id, &a.id))
    });
}

impl Threads {
    pub(super) fn thread(&self, id: &str) -> Option<&Channel> {
        self.all().find(|t| t.id == id)
    }

    fn thread_mut(&mut self, id: &str) -> Option<&mut Channel> {
        self.active.values_mut().chain(self.archived.values_mut()).flatten().find(|t| t.id == id)
    }

    /// Every known thread, active ones first.
    pub(super) fn all(&self) -> impl Iterator<Item = &Channel> {
        self.active.values().chain(self.archived.values()).flatten()
    }

    pub(super) fn active(&self, parent: &str) -> &[Channel] {
        self.active.get(parent).map(Vec::as_slice).unwrap_or_default()
    }

    pub(super) fn archived(&self, parent: &str) -> &[Channel] {
        self.archived.get(parent).map(Vec::as_slice).unwrap_or_default()
    }

    /// Whether active threads were ever listed for the channel, even none.
    pub(super) fn lists_active(&self, parent: &str) -> bool {
        self.active.contains_key(parent)
    }

    pub(super) fn active_parents(&self) -> impl Iterator<Item = &String> {
        self.active.keys()
    }

    /// Adds or updates a thread, keeping what the update leaves out, under its parent's
    /// active or archived threads as its metadata says.
    pub(super) fn upsert(&mut self, mut thread: Channel) {
        if let Some(old) = self.thread(&thread.id) {
            thread.parent_id = thread.parent_id.or_else(|| old.parent_id.clone());
            thread.name = thread.name.or_else(|| old.name.clone());
            thread.owner_id = thread.owner_id.or_else(|| old.owner_id.clone());
            thread.last_message_id = thread.last_message_id.or_else(|| old.last_message_id.clone());
            thread.message_count = thread.message_count.or(old.message_count);
            thread.member_count = thread.member_count.or(old.member_count);
            thread.thread_metadata = thread.thread_metadata.or_else(|| old.thread_metadata.clone());
            thread.starter_author = thread.starter_author.or_else(|| old.starter_author.clone());
        }
        let Some(parent) = thread.parent_id.clone() else { return };
        let archived = thread.thread_metadata.as_ref().is_some_and(|m| m.archived);
        self.unlist(&thread.id, None);
        let lists = if archived { &mut self.archived } else { &mut self.active };
        let list = lists.entry(parent).or_default();
        list.push(thread);
        ordered(list);
    }

    /// Forgets a thread, returning its parent when known.
    pub(super) fn remove(&mut self, id: &str, parent: Option<&str>) -> Option<String> {
        let parent = parent.map(str::to_owned).or_else(|| {
            self.active
                .iter()
                .chain(self.archived.iter())
                .find_map(|(parent, list)| list.iter().any(|t| t.id == id).then(|| parent.clone()))
        });
        self.unlist(id, parent.as_deref());
        parent
    }

    /// Takes a thread out of both lists, of one parent when given.
    fn unlist(&mut self, id: &str, parent: Option<&str>) {
        for (p, list) in self.active.iter_mut().chain(self.archived.iter_mut()) {
            if parent.is_none_or(|parent| parent == p) {
                list.retain(|t| t.id != id);
            }
        }
    }

    /// Records who started a post, from its first message.
    fn set_starter_author(&mut self, id: &str, author: User) {
        if let Some(thread) = self.thread_mut(id) {
            thread.starter_author = Some(author);
        }
    }

    /// Notes a message in a thread: its latest message, count and starter.
    pub(super) fn note_message(&mut self, message: &Message, increment: bool) {
        let Some(thread) = self.thread_mut(&message.channel_id) else { return };
        if thread.last_message_id.as_deref().is_none_or(|id| snowflake_cmp(id, &message.id).is_lt()) {
            thread.last_message_id = Some(message.id.clone());
        }
        if increment {
            thread.message_count = Some(thread.message_count.unwrap_or(0).saturating_add(1));
        }
        if message.id == thread.id {
            thread.starter_author = Some(message.author.clone());
            thread.owner_id = Some(message.author.id.clone());
        }
        let parent = thread.parent_id.clone();
        if let Some(list) = parent.and_then(|p| self.active.get_mut(&p)) {
            ordered(list);
        }
        if let Some(list) = self.archived.values_mut().find(|l| l.iter().any(|t| t.id == message.channel_id)) {
            ordered(list);
        }
    }

    pub(super) fn set_member_count(&mut self, id: &str, count: u32) {
        if let Some(t) = self.thread_mut(id) {
            t.member_count = Some(count);
        }
    }

    /// Takes the complete list of a channel's active threads, which ends its loading.
    pub(super) fn load_forum(&mut self, parent: &str, mut threads: Vec<Channel>) {
        let old = self.active(parent).iter().chain(self.archived(parent));
        let authors: HashMap<&str, &User> =
            old.filter_map(|t| Some((t.id.as_str(), t.starter_author.as_ref()?))).collect();
        for thread in &mut threads {
            if thread.starter_author.is_none() {
                thread.starter_author = authors.get(thread.id.as_str()).map(|&u| u.clone());
            }
        }
        if let Some(archived) = self.archived.get_mut(parent) {
            archived.retain(|a| threads.iter().all(|t| t.id != a.id));
        }
        ordered(&mut threads);
        self.active.insert(parent.to_owned(), threads);
        self.forum_loaded.insert(parent.to_owned());
        self.forum_loading.remove(parent);
    }

    pub(super) fn archive(&self, channel: &str) -> Option<&archive::Archive> {
        self.archives.get(channel)
    }

    /// Forgets a channel's active threads.
    pub(super) fn forget_active(&mut self, parent: &str) {
        self.active.remove(parent);
    }

    /// Forgets every thread list, archive and forum load, as when signing out.
    pub(super) fn forget_lists(&mut self) {
        self.active.clear();
        self.archived.clear();
        self.archives.clear();
        self.forget_forum_loads();
    }

    /// Forum lists may have missed changes: each is loaded again when opened.
    pub(super) fn forget_forum_loads(&mut self) {
        self.forum_loaded.clear();
        self.forum_loading.clear();
    }

    pub(super) fn start_forum_load(&mut self, forum: &str, now: f64) {
        self.forum_loading.insert(forum.to_owned());
        self.fetched_at.insert(forum.to_owned(), now);
    }

    pub(super) fn forum_load_failed(&mut self, forum: &str) {
        self.forum_loading.remove(forum);
    }

    pub(super) fn forum_loading(&self, forum: &str) -> bool {
        self.forum_loading.contains(forum)
    }

    pub(super) fn forum_loaded(&self, forum: &str) -> bool {
        self.forum_loaded.contains(forum)
    }

    /// Loaded, and asked for less than `keep` ago.
    pub(super) fn forum_fresh(&self, forum: &str, now: f64, keep: f64) -> bool {
        self.forum_loaded(forum) && self.fetched_at.get(forum).is_some_and(|at| now - at < keep)
    }

    pub(super) fn writing_post(&self) -> bool {
        self.post.open
    }

    pub(super) fn post_sending(&self) -> bool {
        self.post.sending
    }

    pub(super) fn post_error(&self) -> Option<&str> {
        self.post.error.as_deref()
    }

    pub(super) fn post_title(&self) -> &TextEdit {
        &self.post.title
    }

    pub(super) fn post_title_mut(&mut self) -> &mut TextEdit {
        &mut self.post.title
    }

    pub(super) fn post_body(&self) -> &TextEdit {
        &self.post.body
    }

    pub(super) fn post_body_mut(&mut self) -> &mut TextEdit {
        &mut self.post.body
    }

    /// Opens an empty post form, keeping picked tags; not while a post is being sent.
    pub(super) fn open_post(&mut self) {
        if self.post.sending {
            return;
        }
        self.post.open = true;
        self.post.title.clear();
        self.post.body.clear();
        self.post.error = None;
    }

    /// Closes and empties the post form, unless it is being sent: false then.
    pub(super) fn cancel_post(&mut self) -> bool {
        if self.post.sending {
            return false;
        }
        self.reset_post();
        true
    }

    fn reset_post(&mut self) {
        self.post.open = false;
        self.post.sending = false;
        self.post.title.clear();
        self.post.body.clear();
        self.post.tags.clear();
        self.post.error = None;
    }

    pub(super) fn reject_post(&mut self, error: String) {
        self.post.error = Some(error);
    }

    /// Marks the open post as on its way, returning its tags; `None` when no post can be sent.
    pub(super) fn send_post(&mut self) -> Option<Vec<String>> {
        if !self.post.open || self.post.sending {
            return None;
        }
        self.post.error = None;
        self.post.sending = true;
        Some(self.post.tags.iter().cloned().collect())
    }

    pub(super) fn post_sent(&mut self) {
        self.reset_post();
    }

    /// The post wasn't created: the form stays as written, showing the error when given.
    pub(super) fn post_failed(&mut self, error: Option<String>) {
        self.post.sending = false;
        if error.is_some() {
            self.post.error = error;
        }
    }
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
        let me = self.session.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
        let id = data["id"].as_str().unwrap_or_default().to_owned();
        match kind {
            // Every thread sent at login is one we're in.
            "READY" => {
                self.thread_tools.joined.clear();
                for t in data["guilds"].as_array().into_iter().flatten().flat_map(|g| g["threads"].as_array()).flatten() {
                    if let Ok(thread) = serde_json::from_value::<Channel>(t.clone()) {
                        self.thread_tools.joined.insert(thread.id.clone());
                        self.thread_tools.upsert(thread);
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
                let mut added = data["added_members"].as_array().into_iter().flatten();
                let mut removed = data["removed_member_ids"].as_array().into_iter().flatten();
                if added.any(|m| m["user_id"] == me.as_str()) {
                    self.thread_tools.joined.insert(id.clone());
                }
                if removed.any(|m| *m == me.as_str()) {
                    self.thread_tools.joined.remove(&id);
                }
                if let Some(n) = data["member_count"].as_u64() {
                    self.thread_tools.set_member_count(&id, n as u32);
                }
            }
            "THREAD_DELETE" => _ = self.thread_tools.joined.remove(&id),
            _ => return false,
        }
        true
    }

    /// Threads listed under a channel in the sidebar: ours, and the open one.
    pub(super) fn sidebar_threads(&self, channel: &str) -> impl Iterator<Item = &Channel> {
        self.thread_tools.active(channel).iter().filter(|t| {
            self.thread_tools.joined.contains(&t.id) || self.location.channel.as_deref() == Some(t.id.as_str())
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
            Err(e) if on => s.overlays.notice = Some(tf!("Could not join the thread: {e}", e = e)),
            Err(e) => s.overlays.notice = Some(tf!("Could not leave the thread: {e}", e = e)),
        });
    }

    fn patch_thread(&mut self, id: &str, change: Value) {
        self.call(Request::patch(format!("/channels/{id}"), change), |s, result, _| match result {
            Ok(v) => s.note_thread(&v),
            Err(e) => s.overlays.notice = Some(tf!("Could not change the thread: {e}", e = e)),
        });
    }

    fn note_thread(&mut self, v: &Value) {
        if let Ok(thread) = serde_json::from_value::<Channel>(v.clone())
            && thread.is_thread()
        {
            self.thread_tools.upsert(thread);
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
    s.thread_tools.active.insert("20".into(), vec![thread("61", "Release checklist"), thread("62", "Off topic")]);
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
        let m = s.timeline.messages["20"][0].clone();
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
        let me = s.session.me.as_ref().unwrap().id.clone();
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
        s.guilds.set_info("100".into(), GuildInfo { roles: vec![role], ..Default::default() });
        assert_eq!(labels(&s), ["Leave thread"]);
        s.guilds.info_mut("100").unwrap().roles[0].permissions |= perm::MANAGE_THREADS;
        assert_eq!(labels(&s), ["Leave thread", "Edit thread", "Archive thread", "Lock thread", "Delete thread"]);
        s.membership_dispatch("THREAD_MEMBERS_UPDATE", &json!({"id": "61", "removed_member_ids": [me]}));
        assert_eq!(s.sidebar_threads("20").count(), 0);
    }

    fn thread(id: &str, archived: bool) -> Channel {
        let thread_metadata = Some(ThreadMetadata { archived, ..Default::default() });
        Channel { id: id.into(), kind: 11, parent_id: Some("20".into()), thread_metadata, ..Default::default() }
    }

    #[test]
    fn a_thread_moves_between_active_and_archived_and_is_never_in_both() {
        let mut t = Threads::default();
        t.upsert(thread("61", false));
        t.upsert(thread("61", true));
        assert!(t.active("20").is_empty() && t.archived("20").len() == 1);
        t.load_forum("20", vec![thread("61", false)]);
        assert!(t.archived("20").is_empty() && t.active("20").len() == 1);
        assert_eq!(t.remove("61", None).as_deref(), Some("20"));
        assert!(t.thread("61").is_none());
    }

    #[test]
    fn loading_a_forum_ends_its_loading_and_keeps_known_starters() {
        let mut t = Threads::default();
        t.upsert(Channel { starter_author: Some(demo_user("9", "Bob")), ..thread("61", true) });
        t.start_forum_load("20", 0.0);
        assert!(t.forum_loading("20") && !t.forum_fresh("20", 1.0, 10.0));
        t.load_forum("20", vec![thread("61", false)]);
        assert!(!t.forum_loading("20") && t.forum_fresh("20", 1.0, 10.0) && !t.forum_fresh("20", 10.0, 10.0));
        assert_eq!(t.thread("61").unwrap().starter_author.as_ref().unwrap().id, "9");
    }

    #[test]
    fn a_post_being_sent_cannot_be_reopened_or_cancelled_and_success_resets_it() {
        let mut t = Threads::default();
        assert!(t.send_post().is_none(), "no post is open");
        t.open_post();
        t.post_title_mut().text = "title".into();
        t.post.tags.insert("a".into());
        assert_eq!(t.send_post(), Some(vec!["a".to_owned()]));
        assert!(t.send_post().is_none() && !t.cancel_post());
        t.open_post();
        assert_eq!(t.post_title().text, "title");
        t.post_failed(Some("denied".into()));
        assert!(t.writing_post() && t.post_error() == Some("denied"));
        t.send_post();
        t.post_sent();
        assert!(!t.writing_post() && !t.post_sending() && t.post_error().is_none() && t.post_title().text.is_empty());
        assert!(t.post.tags.is_empty());
    }
}
