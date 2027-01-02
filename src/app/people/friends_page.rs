//! The Friends page: tabs, search and the list in the main pane, and what friends are doing beside it.

use super::friends::{BLOCKED, INCOMING, SENT, Tab};
use super::*;
use crate::app::dialog::{Tone, button};

/// The list's width, before scale, that fits the tabs in the header.
const ROOMY: f32 = 540.0;
/// From one row of the list to the next, before scale.
const PITCH: f32 = 60.0;

/// What fits around the friends list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct FriendsLayout {
    pub navigation: bool,
    pub active: bool,
    pub tabs_in_header: bool,
}

/// `width` is the window's, before scale; `navigation` is the rail's and sidebar's together.
pub(in crate::app) fn friends_layout(width: f32, navigation: f32) -> FriendsLayout {
    let shown = width >= shell::SINGLE_PANE;
    let room = if shown { width - navigation } else { width };
    let active = room >= ROOMY + resize::MEMBERS_WIDTH;
    FriendsLayout { navigation: shown, active, tabs_in_header: active || room >= ROOMY }
}

fn matches(r: &Relationship, query: &str) -> bool {
    r.user.as_ref().is_some_and(|u| {
        query.is_empty()
            || [r.nickname.as_deref().unwrap_or_default(), u.display(), &u.username].iter().any(|n| n.to_lowercase().contains(query))
    })
}

impl People {
    fn relationship(&self, id: &str) -> Option<&Relationship> {
        self.friend(id).or_else(|| self.friend_requests.iter().find(|r| r.friend_id() == id)).or_else(|| self.others.get(id))
    }

    fn others_of(&self, kind: u8) -> Vec<&Relationship> {
        let mut list: Vec<&Relationship> = self.others.values().filter(|r| r.kind == kind).collect();
        list.sort_by_cached_key(|r| r.user.as_ref().map(|u| u.display().to_lowercase()));
        list
    }
}

impl State {
    /// The people in the open tab whose names match the search.
    pub(in crate::app) fn friends_listed(&self) -> Vec<&Relationship> {
        let people = &self.people;
        let mut list: Vec<&Relationship> = match people.tab {
            Tab::All => people.friends.iter().collect(),
            Tab::Online => {
                people.friends.iter().filter(|r| !matches!(self.status_of(r.friend_id()), "offline" | "invisible")).collect()
            }
            Tab::Pending => people.friend_requests.iter().chain(people.others_of(SENT)).collect(),
            Tab::Blocked => people.others_of(BLOCKED),
        };
        let query = people.friend_query.text.trim().to_lowercase();
        list.retain(|r| matches(r, &query));
        list
    }
}

/// The page's tabs and the way to add someone.
pub(in crate::app) fn tabs_view(s: &State, p: &Pal) -> El {
    let tab = |tab: Tab, label: &str, count: usize| {
        let on = s.people.tab == tab;
        row()
            .key(format!("friends-tab-{tab:?}"))
            .role("tab")
            .label(if count > 0 { format!("{label} ({count})") } else { label.to_owned() })
            .a11y_selected(on)
            .focusable(true)
            .h(sc(28.0))
            .px(sc(8.0))
            .gap(sc(6.0))
            .center_y()
            .radius(control_radius())
            .chosen(on, p)
            .child(text(label.to_owned()).font(style(14.0, 500.0)).color(if on { p.text } else { p.muted }))
            .children(notify::badge_view(count as u64))
            .on_press(move |s: &mut State| s.people.tab = tab)
    };
    row()
        .flex_wrap()
        .gap(sc(8.0))
        .center_y()
        .child(tab(Tab::Online, tr("Online"), 0))
        .child(tab(Tab::All, tr("All"), 0))
        .child(tab(Tab::Pending, tr("Pending"), s.people.friend_requests().len()))
        .child(tab(Tab::Blocked, tr("Blocked"), 0))
        .child(button("add-friend", tr("Add friend"), Tone::Primary, p, |s, tx| s.ask_add_friend(tx)).h(sc(28.0)).radius(control_radius()))
}

pub(in crate::app) fn page_view(s: &State, p: &Pal, layout: FriendsLayout) -> El {
    let list = s.friends_listed();
    let tab = match s.people.tab {
        Tab::Online => tr("Online"),
        Tab::All => tr("All"),
        Tab::Pending => tr("Pending"),
        Tab::Blocked => tr("Blocked"),
    };
    let search = text_input(&s.people.friend_query, style(14.0, 400.0))
        .key("friends-search")
        .label(tr("Search friends"))
        .placeholder(tr("Search"), p.muted)
        .color(p.text)
        .w_full()
        .h(sc(36.0))
        .px(sc(12.0))
        .py(sc(8.0))
        .radius(control_radius())
        .fill(p.composer)
        .on_edit(|s: &mut State| &mut s.people.friend_query);
    let mut page = col()
        .key("friends-page")
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(sc(16.0))
        .pt(sc(12.0))
        .gap(sc(12.0))
        .children((!layout.tabs_in_header).then(|| tabs_view(s, p).w_full()))
        .child(search)
        .children(group_bar(s, p));
    page = if s.people.friends_loading() && !s.people.friends_loaded() {
        page.child(ghost_people(tr("Loading friends…"), PITCH - 2.0, 2.0, p).pt(style(12.0, 600.0).line_px() + sc(12.0)))
    } else if let Some(error) = s.people.friends_error() {
        page.child(
            text(tf!("Could not load friends: {error}", error = error)).font(style(14.0, 400.0)).color(p.danger).w_full().wrap(),
        )
        .child(row().child(button("friends-retry", tr("Retry"), Tone::Plain, p, |s, _| s.load_friends())))
    } else if list.is_empty() {
        page.child(words(
            match s.people.tab {
                _ if !s.people.friend_query.text.trim().is_empty() => tr("No one matches your search."),
                Tab::Online if !s.people.friends().is_empty() => tr("No friends are online."),
                Tab::Online | Tab::All => tr("No friends yet."),
                Tab::Pending => tr("No pending requests."),
                Tab::Blocked => tr("You haven't blocked anyone."),
            },
            p,
        ))
    } else {
        // Only rows near the viewport are built.
        let ids: Rc<[String]> = list.iter().map(|r| r.friend_id().to_owned()).collect();
        let (keys, colors) = (ids.clone(), p.clone());
        page.child(text(format!("{tab} — {}", ids.len())).font(style(12.0, 600.0)).color(p.muted)).child(
            col().w_full().grow(1.0).shrink().min_h(0.0).scroll(ScrollSpec::default()).child(
                arrow_list(col()).key("friend-rows").w_full().growth(rune::GrowthSpec::default()).virtual_rows(
                    ids.len(),
                    sc(PITCH),
                    move |_: &State, i| format!("friend-{}", keys[i]).into(),
                    move |s: &State, i| s.people.relationship(&ids[i]).map_or_else(el, |r| person_row(s, r, &colors)),
                ),
            )
            .slim_bar(p),
        )
    };
    row()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(page)
        .children(layout.active.then(|| divider_v(p.edge)))
        .children(layout.active.then(|| active_view(s, p)))
}

fn words(words: &str, p: &Pal) -> El {
    text(words.to_owned())
        .font(style(15.0, 400.0))
        .color(p.muted)
        .w_full()
        .align(rune::Align::Center)
        .wrap()
        .pt(sc(48.0))
}

/// The people picked for a new group DM so far.
fn group_bar(s: &State, p: &Pal) -> Option<El> {
    let count = s.people.group_dm_count();
    (count > 0).then(|| {
        let label = if s.people.group_dm_creating() {
            tr("Creating…").to_owned()
        } else {
            tf!("New group DM ({len}/{MAX_GROUP_DM_RECIPIENTS})", len = count, MAX_GROUP_DM_RECIPIENTS = MAX_GROUP_DM_RECIPIENTS)
        };
        row()
            .w_full()
            .gap(sc(8.0))
            .center_y()
            .child(
                text(if count < 2 { tr("Pick at least one more friend.") } else { "" })
                    .font(style(13.0, 400.0))
                    .color(p.muted)
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
            .children((count >= 2).then(|| button("create-group-dm", &label, Tone::Primary, p, |s, _| s.create_group_dm())))
    })
}

fn person_row(s: &State, r: &Relationship, p: &Pal) -> El {
    let Some(user) = &r.user else { return el() };
    let name = r.nickname.as_deref().unwrap_or(user.display());
    let under = match r.kind {
        INCOMING => tr("Incoming friend request"),
        SENT => tr("Outgoing friend request"),
        BLOCKED => tr("Blocked"),
        _ => s.doing(&user.id).unwrap_or_else(|| status::label(s.status_of(&user.id))),
    };
    let stranger = matches!(r.kind, INCOMING | SENT | BLOCKED);
    let (target, menu) = (user.clone(), user.clone());
    let who = row()
        .key(format!("friend-open-{}", user.id))
        .role("button")
        .label(if stranger { tf!("View {name}'s profile", name = name) } else { tf!("Open DM with {name}", name = name) })
        .focusable(true)
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(sc(8.0))
        .gap(sc(12.0))
        .center_y()
        .radius(control_radius())
        .reacts(p.hover)
        .child(status::face(s, user, 32.0, p))
        .child(status::name_and_doing(name, Some(under), p.text, p))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if stranger { s.show_profile_at(target.clone(), tx) } else { s.open_dm_for(&target, tx) }
        });
    // Tab reaches the buttons from the row the keyboard is on.
    let here = s.access.in_row(&user.id);
    let (row_key, buttons) = (user.id.clone(), actions(s, r.kind, user, name, p));
    row()
        .w_full()
        .h(sc(PITCH - 2.0))
        .gap(sc(4.0))
        .center_y()
        .child(who)
        .children(buttons.into_iter().map(|b| b.focus_group_item(false).tab_index(if here { 0 } else { -1 })))
        .on_focus_within_change(move |s: &mut State, on, tx: &mut Tx| s.access.note_row(&row_key, on, tx))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&menu)))
}

fn actions(s: &State, kind: u8, user: &User, name: &str, p: &Pal) -> Vec<El> {
    let id = &user.id;
    let target = user.clone();
    match kind {
        INCOMING if s.people.friend_update_pending(id) => {
            vec![text(tr("Working…")).font(style(13.0, 500.0)).color(p.muted).px(sc(8.0))]
        }
        INCOMING => {
            let (accept, decline) = (id.clone(), id.clone());
            vec![
                icons::icon_button(format!("accept-{id}"), &tf!("Accept {name}'s friend request", name = name), &icons::CHECK, false, p, move |s, _| {
                    s.respond_friend_request(&accept, true)
                }),
                icons::icon_button(format!("decline-{id}"), &tf!("Decline {name}'s friend request", name = name), &icons::CLOSE, false, p, move |s, _| {
                    s.respond_friend_request(&decline, false)
                }),
            ]
        }
        SENT => vec![button(format!("other-{id}"), tr("Cancel"), Tone::Plain, p, move |s, _| s.drop_relation(&target, tr("Request cancelled")))],
        BLOCKED => vec![button(format!("other-{id}"), tr("Unblock"), Tone::Plain, p, move |s, _| s.drop_relation(&target, tr("Unblocked")))],
        _ => {
            let picked = s.people.in_group_dm(id);
            let pick = if picked {
                tf!("Remove {name} from group DM selection", name = name)
            } else {
                tf!("Add {name} to group DM selection", name = name)
            };
            let (friend, menu) = (user.clone(), user.clone());
            vec![
                icons::icon_button(format!("friend-message-{id}"), tr("Message"), &icons::MESSAGE, false, p, move |s, tx| s.open_dm_for(&target, tx)),
                icons::icon_button(format!("group-select-{id}"), &pick, if picked { &icons::CHECK } else { &icons::INVITE }, picked, p, move |s, _| {
                    s.toggle_group_dm_member(&friend)
                }),
                icons::icon_button(format!("friend-more-{id}"), tr("More"), &icons::MORE, false, p, move |s, tx| {
                    s.open_menu_from(format!("friend-more-{}", menu.id), s.user_menu(&menu), tx)
                }),
            ]
        }
    }
}

/// Friends playing, watching or listening to something.
fn active_view(s: &State, p: &Pal) -> El {
    let cards: Vec<El> = s
        .people
        .friends
        .iter()
        .filter_map(|r| {
            let (user, doing) = (r.user.as_ref()?, s.presence(r.friend_id())?.playing()?);
            let name = r.nickname.as_deref().unwrap_or(user.display());
            let target = user.clone();
            Some(
                row()
                    .key(format!("active-{}", user.id))
                    .role("button")
                    .label(tf!("View {name}'s profile", name = name))
                    .focusable(true)
                    .w_full()
                    .padding(sc(12.0))
                    .gap(sc(12.0))
                    .center_y()
                    .radius(sc(8.0))
                    .fill(p.side)
                    .reacts(p.hover)
                    .child(status::face(s, user, 32.0, p))
                    .child(status::name_and_doing(name, Some(doing), p.text, p))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.show_profile_at(target.clone(), tx)),
            )
        })
        .collect();
    let mut view = col()
        .key("active-now")
        .w(sc(resize::MEMBERS_WIDTH))
        .h_full()
        .padding(sc(16.0))
        .gap(sc(12.0))
        .scroll(ScrollSpec::default())
        .child(text(tr("Active now")).font(style(18.0, 700.0)).color(p.text));
    if cards.is_empty() {
        let line = |words: &str, size, weight, color| {
            text(words.to_owned()).font(style(size, weight)).color(color).w_full().align(rune::Align::Center).wrap()
        };
        view = view
            .child(line(tr("It's quiet for now…"), 15.0, 600.0, p.text))
            .child(line(tr("When a friend starts a game or another activity, it shows here."), 13.0, 400.0, p.muted));
    }
    view.children(cards).slim_bar(p)
}

/// Every kind of row: a long name, an offline friend, friends busy with something, and a group DM.
pub(in crate::app) fn scene_friends_all(s: &mut State) {
    scene_friends(s);
    let long = demo_user("30", "Maximiliana Featherstonehaugh-Cholmondeley of the Northern Reaches");
    for user in [demo_user("32", "Zed"), long] {
        s.people.apply_relationship(Relationship { id: user.id.clone(), kind: 1, user: Some(user), nickname: None });
    }
    status::scene_presences(s);
    s.people.presences.remove("32");
    s.people.tab = Tab::All;
    let dm = |id: &str, kind, recipients| Channel { id: id.into(), kind, recipients, ..Default::default() };
    let (bob, cleo) = (demo_user("9", "Bob"), demo_user("8", "Cleo"));
    s.location.dms = vec![dm("70", 1, vec![bob.clone()]), dm("71", 3, vec![bob, cleo]), dm("72", 1, vec![demo_user("32", "Zed")])];
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    fn names(s: &State) -> Vec<&str> {
        s.friends_listed().iter().map(|r| r.user.as_ref().unwrap().display()).collect()
    }

    #[test]
    fn tabs_and_search_choose_who_is_listed() {
        let (mut s, _rx) = testing::state();
        let mut rel = |id: &str, name: &str, kind, nickname: Option<&str>| {
            let user = Some(demo_user(id, name));
            s.people.apply_relationship(Relationship { id: id.into(), kind, user, nickname: nickname.map(str::to_owned) });
        };
        // Not one of the scene's members, who have a status already.
        rel("41", "Cleo", 1, Some("Captain"));
        rel("9", "Bob", 1, None);
        rel("31", "Zoe", SENT, None);
        rel("32", "Dana", SENT, None);
        rel("33", "Eve", INCOMING, None);
        rel("34", "Mallory", BLOCKED, None);
        s.presence_dispatch("PRESENCE_UPDATE", &json!({"user": {"id": "9"}, "status": "dnd"}));
        assert_eq!(names(&s), ["Bob"], "offline friends are not online");
        s.people.tab = Tab::All;
        assert_eq!(names(&s), ["Bob", "Cleo"]);
        s.people.friend_query = TextEdit::new(" CAPT ".to_owned());
        assert_eq!(names(&s), ["Cleo"], "nicknames match in any case");
        s.people.friend_query = TextEdit::new(String::new());
        s.people.tab = Tab::Pending;
        assert_eq!(names(&s), ["Eve", "Dana", "Zoe"], "requests to us come first");
        s.people.tab = Tab::Blocked;
        assert_eq!(names(&s), ["Mallory"]);
    }

    #[test]
    fn the_list_keeps_its_room_before_anything_beside_it() {
        let at = |width| friends_layout(width, 312.0);
        assert_eq!(at(1280.0), FriendsLayout { navigation: true, active: true, tabs_in_header: true });
        assert_eq!(at(1000.0), FriendsLayout { navigation: true, active: false, tabs_in_header: true });
        assert_eq!(at(700.0), FriendsLayout { navigation: true, active: false, tabs_in_header: false });
        assert_eq!(at(360.0), FriendsLayout { navigation: false, active: false, tabs_in_header: false });
    }
}
