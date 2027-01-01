//! The friends list, requests, blocking and ignoring.

use super::*;
use crate::app::dialog::{Tone, button};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Tab {
    #[default]
    Online,
    All,
    Pending,
    Blocked,
}

const FRIEND: u8 = 1;
const BLOCKED: u8 = 2;
const INCOMING: u8 = 3;
const SENT: u8 = 4;

impl People {
    /// Takes in one relationship, moving the person into the one list it now belongs in.
    pub(in crate::app) fn apply_relationship(&mut self, relationship: Relationship) {
        let id = relationship.friend_id().to_owned();
        if id.is_empty() {
            return;
        }
        if matches!(relationship.kind, BLOCKED | SENT) {
            self.others.insert(id.clone(), relationship.clone());
        } else {
            self.others.remove(&id);
        }
        self.friend_requests.retain(|r| r.friend_id() != id);
        self.pending_friend_updates.remove(&id);
        if relationship.kind != FRIEND {
            self.group_dm_selection.retain(|user| user.id != id);
        }
        match relationship.kind {
            INCOMING => self.friend_requests.push(relationship),
            FRIEND if relationship.user.is_some() => match self.friends.iter_mut().find(|r| r.friend_id() == id) {
                Some(existing) => *existing = relationship,
                None => self.friends.push(relationship),
            },
            FRIEND => {}
            _ => self.friends.retain(|r| r.friend_id() != id),
        }
        self.friends.sort_by_key(|r| r.user.as_ref().map(|u| u.display().to_lowercase()).unwrap_or_default());
        self.friends_loaded = true;
    }

    /// The person no longer has any relationship with us.
    pub(in crate::app) fn remove_relationship(&mut self, id: &str) {
        self.others.remove(id);
        self.ignored.remove(id);
        self.friends.retain(|r| r.friend_id() != id);
        self.friend_requests.retain(|r| r.friend_id() != id);
        self.group_dm_selection.retain(|user| user.id != id);
        self.pending_friend_updates.remove(id);
        self.friends_loaded = true;
    }

    /// The whole friends list, as loaded; a group DM keeps only people still friends.
    /// An answer to a load other than the latest is stale and ignored; a list that came
    /// with logging in (`None`) is always taken.
    pub(in crate::app) fn replace_friends(&mut self, request: Option<u64>, relationships: Vec<Relationship>) {
        if request.is_some_and(|r| r != self.friends_request) {
            return;
        }
        self.friends.clear();
        self.friend_requests.clear();
        for relationship in relationships {
            self.apply_relationship(relationship);
        }
        self.friends_loading = false;
        self.friends_loaded = true;
        self.friends_error = None;
        let friends = &self.friends;
        self.group_dm_selection.retain(|user| friends.iter().any(|r| r.friend_id() == user.id));
    }

    /// Starts loading the friends list and returns the request id; `None` while a load is
    /// already under way.
    pub(in crate::app) fn start_friends_load(&mut self) -> Option<u64> {
        if self.friends_loading {
            return None;
        }
        self.friends_request = self.friends_request.wrapping_add(1);
        self.friends_loading = true;
        self.friends_error = None;
        Some(self.friends_request)
    }

    /// The friends list is on its way without being asked for (it comes with logging in);
    /// it outdates any load still under way.
    pub(in crate::app) fn expect_friends(&mut self) {
        self.friends_request = self.friends_request.wrapping_add(1);
        self.friends_loading = true;
    }

    /// Takes a failure unless it answers a load other than the latest.
    pub(in crate::app) fn friends_failed(&mut self, request: Option<u64>, error: String) {
        if request.is_some_and(|r| r != self.friends_request) {
            return;
        }
        self.friends_loading = false;
        self.friends_error = Some(error);
    }

    /// Marks a request to us as being answered; false if it already is, or there is no one.
    pub(in crate::app) fn begin_friend_update(&mut self, id: &str) -> bool {
        !id.is_empty() && self.pending_friend_updates.insert(id.to_owned())
    }

    pub(in crate::app) fn friend_update_failed(&mut self, id: &str) {
        self.pending_friend_updates.remove(id);
    }

    /// Their request to us was accepted: they become a friend.
    pub(in crate::app) fn friend_request_accepted(&mut self, id: &str) {
        self.pending_friend_updates.remove(id);
        if let Some(mut relationship) = self.friend_requests.iter().find(|r| r.friend_id() == id).cloned() {
            relationship.kind = FRIEND;
            self.apply_relationship(relationship);
        }
    }

    pub(in crate::app) fn friend_request_declined(&mut self, id: &str) {
        self.pending_friend_updates.remove(id);
        self.friend_requests.retain(|r| r.friend_id() != id);
    }

    pub(in crate::app) fn set_friend_nickname(&mut self, id: &str, nickname: Option<String>) {
        if let Some(r) = self.friends.iter_mut().find(|r| r.friend_id() == id) {
            r.nickname = nickname;
        }
    }

    pub(in crate::app) fn friends(&self) -> &[Relationship] {
        &self.friends
    }

    pub(in crate::app) fn friend_users(&self) -> impl Iterator<Item = &User> {
        self.friends.iter().filter_map(|r| r.user.as_ref())
    }

    pub(in crate::app) fn friend(&self, id: &str) -> Option<&Relationship> {
        self.friends.iter().find(|r| r.friend_id() == id)
    }

    pub(in crate::app) fn is_friend(&self, id: &str) -> bool {
        self.friend(id).is_some()
    }

    /// Requests to us.
    pub(in crate::app) fn friend_requests(&self) -> &[Relationship] {
        &self.friend_requests
    }

    pub(in crate::app) fn friend_update_pending(&self, id: &str) -> bool {
        self.pending_friend_updates.contains(id)
    }

    pub(in crate::app) fn friends_loaded(&self) -> bool {
        self.friends_loaded
    }

    pub(in crate::app) fn friends_loading(&self) -> bool {
        self.friends_loading
    }

    pub(in crate::app) fn friends_error(&self) -> Option<&str> {
        self.friends_error.as_deref()
    }
}

impl State {
    pub(super) fn relations_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let flag = |s: &mut State, r: &Value| {
            if let Some(id) = r["id"].as_str() {
                match r["user_ignored"].as_bool() {
                    Some(true) => _ = s.people.ignored.insert(id.to_owned()),
                    Some(false) => _ = s.people.ignored.remove(id),
                    None => {}
                }
            }
        };
        match kind {
            "READY" => {
                self.people.others.clear();
                self.people.ignored.clear();
                let users: HashMap<&str, &Value> = data["users"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|u| Some((u["id"].as_str()?, u)))
                    .collect();
                for r in data["relationships"].as_array().into_iter().flatten() {
                    flag(self, r);
                    let Ok(mut parsed) = serde_json::from_value::<Relationship>(r.clone()) else { continue };
                    let id = r["user_id"].as_str().or_else(|| r["id"].as_str()).unwrap_or_default();
                    if parsed.user.is_none() {
                        parsed.user = users.get(id).and_then(|u| serde_json::from_value((*u).clone()).ok());
                    }
                    if parsed.user.is_some() {
                        self.people.apply_relationship(parsed);
                    }
                }
                true
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
                flag(self, data);
                // An update carries only what changed.
                if let (Some(id), Some(nick)) = (data["id"].as_str(), data.get("nickname")) {
                    self.people.set_friend_nickname(id, nick.as_str().map(str::to_owned));
                }
                true
            }
            _ => false,
        }
    }

    pub(in crate::app) fn is_blocked(&self, user: &str) -> bool {
        self.people.others.get(user).is_some_and(|r| r.kind == BLOCKED)
    }

    /// Whether someone's messages stay covered and silent.
    pub(in crate::app) fn is_hidden(&self, user: &str) -> bool {
        self.is_blocked(user) || self.people.ignored.contains(user)
    }

    pub(in crate::app) fn run_shown(&self, first: &str) -> bool {
        self.people.shown_blocked.contains(first)
    }

    fn relation_call(&mut self, method: &'static str, user: &User, body: Option<Value>, done: &'static str) {
        let mut request = Request::new(method, format!("/users/@me/relationships/{}", user.id));
        if let Some(b) = body.clone() {
            request = request.body(b);
        }
        let user = user.clone();
        self.call(request, move |s, result, _| match result {
            Ok(_) => {
                // The gateway repeats this; doing it here covers a gateway that is reconnecting.
                let kind = body.as_ref().and_then(|b| b["type"].as_u64()).unwrap_or(0) as u8;
                let id = user.id.clone();
                if kind == 0 {
                    s.people.remove_relationship(&id);
                } else {
                    s.people.apply_relationship(Relationship { id, kind, user: Some(user), nickname: None });
                }
                s.toast(done);
            }
            Err(e) => s.overlays.notice = Some(e),
        });
    }

    pub(super) fn relation_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        let friend = self.people.is_friend(&user.id);
        let asked = self.people.friend_requests().iter().any(|r| r.friend_id() == user.id);
        let sent = self.people.others.get(&user.id).is_some_and(|r| r.kind == SENT);
        let blocked = self.is_blocked(&user.id);
        let u = user.clone();
        if friend {
            let v = user.clone();
            items.push(MenuItem::new(tr("Set a friend nickname"), move |s, tx| s.edit_friend_nickname(&v, tx)));
            items.push(MenuItem::danger(tr("Remove friend"), move |s, tx| {
                let v = u.clone();
                let ask = tf!("Remove {display} from your friends?", display = u.display());
                s.open_dialog(Dialog::confirm(tr("Remove friend"), ask, tr("Remove"), move |s, _, _| {
                    s.close_dialog();
                    s.relation_call("DELETE", &v, None, tr("Friend removed"))
                }), tx);
            }));
        } else if asked {
            let v = user.id.clone();
            items.push(MenuItem::new(tr("Accept friend request"), move |s, _| s.respond_friend_request(&v, true)));
        } else if sent {
            items.push(MenuItem::new(tr("Cancel friend request"), move |s, _| s.relation_call("DELETE", &u, None, tr("Request cancelled"))));
        } else if !user.bot && !blocked {
            items.push(MenuItem::new(tr("Add friend"), move |s, _| s.relation_call("PUT", &u, Some(json!({"type": FRIEND})), tr("Friend request sent"))));
        }
        let u = user.clone();
        if self.people.ignored.contains(&user.id) {
            items.push(MenuItem::new(tr("Stop ignoring"), move |s, _| s.set_ignored(&u.id, false)));
        } else if !blocked {
            items.push(MenuItem::new(tr("Ignore"), move |s, _| s.set_ignored(&u.id, true)));
        }
        let u = user.clone();
        if blocked {
            items.push(MenuItem::new(tr("Unblock"), move |s, _| s.relation_call("DELETE", &u, None, tr("Unblocked"))));
        } else {
            items.push(MenuItem::danger(tr("Block"), move |s, tx| {
                let v = u.clone();
                let ask = tf!("Block {display}? They can't message you, and their messages in servers are hidden.", display = u.display());
                s.open_dialog(Dialog::confirm(tr("Block"), ask, tr("Block"), move |s, _, _| {
                    s.close_dialog();
                    s.relation_call("PUT", &v, Some(json!({"type": BLOCKED})), tr("Blocked"))
                }), tx);
            }));
        }
    }

    fn set_ignored(&mut self, id: &str, on: bool) {
        let path = format!("/users/@me/relationships/{id}/ignore");
        let request = if on { Request::put(path, json!({})) } else { Request::delete(path) };
        let id = id.to_owned();
        self.call(request, move |s, result, _| match result {
            Ok(_) if on => {
                s.people.ignored.insert(id);
                s.toast(tr("Ignored: their messages are hidden and silent"));
            }
            Ok(_) => _ = s.people.ignored.remove(&id),
            Err(e) => s.overlays.notice = Some(e),
        });
    }

    fn edit_friend_nickname(&mut self, user: &User, tx: &mut Tx) {
        let id = user.id.clone();
        let now = self.people.friend(&id).and_then(|r| r.nickname.clone());
        let fields = vec![Field::text("nick", tr("Only you see it"), &now.unwrap_or_default())];
        self.open_dialog(Dialog::new(tf!("Nickname for {display}", display = user.display()), tr("Save"), fields, move |s, v, _| {
            let nick = Some(v.text("nick").trim().to_owned()).filter(|n| !n.is_empty());
            let id = id.clone();
            s.submit_call(Request::patch(format!("/users/@me/relationships/{id}"), json!({"nickname": nick})), move |s, _, _| {
                s.people.set_friend_nickname(&id, nick);
            });
        }), tx);
    }

    pub(in crate::app) fn ask_add_friend(&mut self, tx: &mut Tx) {
        let fields = vec![Field::text("name", tr("Username"), "")];
        self.open_dialog(Dialog::new(tr("Add a friend"), tr("Send request"), fields, |s, v, _| {
            let typed = v.text("name").trim().trim_start_matches('@').to_owned();
            if typed.is_empty() {
                return s.dialog_error(tr("Enter a username."));
            }
            // Bots and old accounts still have a four-digit tag.
            let (name, tag) = match typed.rsplit_once('#') {
                Some((n, t)) if t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit()) => (n.to_owned(), Some(t.to_owned())),
                _ => (typed, None),
            };
            let body = json!({"username": name, "discriminator": tag});
            s.submit_call(Request::post("/users/@me/relationships", body), |s, _, _| s.toast(tr("Friend request sent")));
        }), tx);
    }
}

/// Tabs and actions over the friends list.
pub(in crate::app) fn tabs_view(s: &State, p: &Pal) -> El {
    let tab = |tab: Tab, label: &str, count: usize| {
        let on = s.people.tab == tab;
        let label = if count > 0 { format!("{label} ({count})") } else { label.to_owned() };
        el().key(format!("friends-tab-{tab:?}"))
            .role("tab")
            .label(label.clone())
            .a11y_selected(on)
            .focusable(true)
            .h(sc(28.0))
            .px(sc(6.0))
            .center()
            .radius(sc(4.0))
            .fill(if on { p.selected } else { Color::TRANSPARENT })
            .hover(p.hover)
            .child(text(label).font(style(12.0, 600.0)).color(if on { p.text } else { p.muted }))
            .on_press(move |s: &mut State| s.people.tab = tab)
    };
    col()
        .w_full()
        .gap(sc(6.0))
        .child(button("add-friend", tr("Add friend"), Tone::Primary, p, |s, tx| s.ask_add_friend(tx)))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(sc(2.0))
                .child(tab(Tab::Online, tr("Online"), 0))
                .child(tab(Tab::All, tr("All"), 0))
                .child(tab(Tab::Pending, tr("Pending"), s.people.friend_requests().len()))
                .child(tab(Tab::Blocked, tr("Blocked"), 0)),
        )
}

impl State {
    /// Whether the friend is listed in the open tab.
    pub(in crate::app) fn friend_listed(&self, id: &str) -> bool {
        match self.people.tab {
            Tab::All => true,
            Tab::Online => !matches!(self.status_of(id), "offline" | "invisible"),
            Tab::Pending | Tab::Blocked => false,
        }
    }

    pub(in crate::app) fn friends_tab_is_pending(&self) -> bool {
        self.people.tab == Tab::Pending
    }

    pub(in crate::app) fn friends_tab_is_list(&self) -> bool {
        matches!(self.people.tab, Tab::Online | Tab::All)
    }
}

/// Requests we sent, or people we blocked, in their tabs.
pub(in crate::app) fn others_view(s: &State, p: &Pal) -> Vec<El> {
    let kind = match s.people.tab {
        Tab::Pending => SENT,
        Tab::Blocked => BLOCKED,
        Tab::Online if !s.people.friends().iter().any(|r| s.friend_listed(r.friend_id())) => {
            return vec![text(tr("No friends are online.")).font(style(14.0, 400.0)).color(p.muted).padding(sc(8.0))];
        }
        _ => return Vec::new(),
    };
    let mut list: Vec<&User> = s.people.others.values().filter(|r| r.kind == kind).filter_map(|r| r.user.as_ref()).collect();
    list.sort_by_key(|u| u.display().to_lowercase());
    if list.is_empty() && (kind == BLOCKED || s.people.friend_requests().is_empty()) {
        let words = if kind == BLOCKED { tr("You haven't blocked anyone.") } else { tr("No pending requests.") };
        return vec![text(words).font(style(14.0, 400.0)).color(p.muted).padding(sc(8.0))];
    }
    list.into_iter()
        .map(|u| {
            let (label, done) = if kind == SENT { (tr("Cancel"), tr("Request cancelled")) } else { (tr("Unblock"), tr("Unblocked")) };
            let target = u.clone();
            row()
                .w_full()
                .h(sc(44.0))
                .gap(sc(8.0))
                .center_y()
                .child(avatar(s, u.display(), &u.id, 30.0, u.avatar_url(), p))
                .child(text(u.display().to_owned()).font(style(15.0, 500.0)).color(p.text).grow(1.0))
                .child(button(format!("other-{}", u.id), label, Tone::Plain, p, move |s, _| s.relation_call("DELETE", &target, None, done)))
        })
        .collect()
}

/// Stands for a run of messages from blocked or ignored people.
pub(in crate::app) fn hidden_run(first: &str, count: usize, p: &Pal) -> El {
    let open = first.to_owned();
    let label = if count == 1 { tr("1 hidden message").to_owned() } else { tf!("{count} hidden messages", count = count) };
    row().w_full().px(sc(16.0)).py(sc(4.0)).child(
        el().key(format!("hidden-{first}"))
            .role("button")
            .label(tf!("Show {label}", label = label))
            .focusable(true)
            .px(sc(8.0))
            .h(sc(26.0))
            .center()
            .radius(sc(4.0))
            .hover(p.hover)
            .child(text(tf!("{label} · Show", label = label)).font(style(13.0, 500.0)).color(p.muted))
            .on_press(move |s: &mut State| _ = s.people.shown_blocked.insert(open.clone())),
    )
}

pub(in crate::app) fn scene_pending(s: &mut State) {
    scene_friends(s);
    s.people.tab = Tab::Pending;
    let sent = Relationship { id: "31".into(), kind: SENT, user: Some(demo_user("31", "Dana")), nickname: None };
    s.people.apply_relationship(sent);
}

pub(in crate::app) fn scene_blocked(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.timeline.messages.edit("20", |l| l.truncate(4)).expect("scene channel");
    let user = s.timeline.messages["20"][0].author.clone();
    s.people.apply_relationship(Relationship { id: user.id.clone(), kind: BLOCKED, user: Some(user), nickname: None });
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn blocking_hides_messages_and_silences_them_until_unblocked() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let bob = demo_user("9", "Bob");
        s.relation_call("PUT", &bob, Some(json!({"type": 2})), "Blocked");
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PUT", "/users/@me/relationships/9", json!({"type": 2})));
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert!(s.is_blocked("9") && s.is_hidden("9"));
        let m = json!({"id": "9000", "channel_id": "22", "guild_id": "100", "content": "x", "author": {"id": "9", "username": "bob"},
            "mention_everyone": true, "timestamp": "2026-12-20T05:59:03+00:00"});
        s.unread.clear_unread();
        s.apply(Event::Message(serde_json::from_value(m).unwrap()), &mut tx);
        assert!(!s.channel_unread("22") && s.badge("22") == 0 && s.notify.current.is_none());
        s.relation_call("DELETE", &bob, None, "Unblocked");
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert!(!s.is_hidden("9"));
    }

    #[test]
    fn a_refused_friend_request_stays_in_the_dialog_with_the_reason() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.ask_add_friend(&mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "an empty name isn't sent");
        s.relations_dispatch("READY", &json!({"users": [{"id": "5", "username": "eve"}],
            "relationships": [{"id": "5", "user_id": "5", "type": 1, "nickname": "E"}, {"id": "6", "type": 2, "user": {"id": "6", "username": "x"}, "user_ignored": true}]}));
        assert_eq!(s.people.friends()[0].nickname.as_deref(), Some("E"));
        assert!(s.is_blocked("6"));
        s.relations_dispatch("RELATIONSHIP_UPDATE", &json!({"id": "5", "nickname": null, "user_ignored": true}));
        assert!(s.people.friends()[0].nickname.is_none() && s.is_hidden("5"));
    }

    fn rel(id: &str, kind: u8) -> Relationship {
        Relationship { id: id.into(), kind, user: Some(demo_user(id, id)), nickname: None }
    }

    #[test]
    fn a_relationship_lives_in_one_list_at_a_time() {
        let mut people = People::default();
        people.apply_relationship(rel("7", INCOMING));
        assert_eq!(people.friend_requests().len(), 1);
        people.apply_relationship(rel("7", FRIEND));
        assert!(people.is_friend("7") && people.friend_requests().is_empty());
        people.apply_relationship(rel("7", BLOCKED));
        assert!(!people.is_friend("7") && people.others.contains_key("7"));
        people.apply_relationship(rel("7", FRIEND));
        assert!(people.is_friend("7") && !people.others.contains_key("7"));
    }

    #[test]
    fn removing_a_relationship_forgets_the_person_everywhere() {
        let mut people = People::default();
        people.apply_relationship(rel("7", FRIEND));
        people.apply_relationship(rel("8", INCOMING));
        people.ignored.insert("7".into());
        people.toggle_group_dm_member(&demo_user("7", "7"));
        assert!(people.begin_friend_update("8"));
        people.remove_relationship("7");
        people.remove_relationship("8");
        assert!(people.friends().is_empty() && people.friend_requests().is_empty() && people.ignored.is_empty());
        assert!(people.group_dm_count() == 0 && !people.friend_update_pending("8"));
    }

    #[test]
    fn only_the_latest_friends_load_is_taken() {
        let mut people = People::default();
        let old = people.start_friends_load().unwrap();
        assert_eq!(people.start_friends_load(), None, "one load at a time");
        people.friends_failed(Some(old), "offline".into());
        let new = people.start_friends_load().unwrap();
        people.replace_friends(Some(new), vec![rel("7", FRIEND)]);
        people.replace_friends(Some(old), vec![rel("8", FRIEND)]);
        people.friends_failed(Some(old), "late".into());
        assert!(people.is_friend("7") && !people.is_friend("8") && people.friends_error().is_none());
        let pending = people.start_friends_load().unwrap();
        people.expect_friends();
        people.replace_friends(Some(pending), vec![rel("8", FRIEND)]);
        assert!(people.friends_loading() && !people.is_friend("8"), "logging in again outdates the load");
        people.replace_friends(None, vec![rel("9", FRIEND)]);
        assert!(people.is_friend("9") && !people.is_friend("7") && !people.friends_loading());
        assert_eq!(people.for_next_login().friends_request, people.friends_request, "a new login keeps counting");
    }
}
