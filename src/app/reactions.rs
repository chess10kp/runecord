//! Who reacted to a message, and removing others' reactions.

mod actions;

use super::dialog::{Dialog, Tone, button};
use super::menu::MenuItem;
use super::*;
use crate::guild::perm;
use serde_json::Value;

const PAGE: usize = 100;
/// Reactions whose people are kept.
const MAX_LISTS: usize = 200;

#[derive(Default)]
struct Reactors {
    users: Vec<User>,
    loading: bool,
    done: bool,
    /// Normal reactions are listed first, then super reactions.
    burst: bool,
    after: Option<String>,
    error: Option<String>,
}

#[derive(Default)]
pub struct Reactions {
    /// By message id and emoji key.
    lists: HashMap<(String, String), Reactors>,
    /// The reaction the page shows, as (message, emoji key).
    open: Option<(String, String)>,
}

impl State {
    pub(super) fn message_reactions(&self, message: &str) -> &[Reaction] {
        self.current_messages()
            .iter()
            .find(|m| m.id == message)
            .map_or(&[], |m| &m.reactions)
    }

    /// Fetches the first people of a reaction, unless they're known.
    fn load_reactors(&mut self, message: &str, emoji: &str) {
        let key = (message.to_owned(), emoji.to_owned());
        if !self.reactions.lists.contains_key(&key) {
            self.load_more_reactors(message, emoji);
        }
    }

    fn load_more_reactors(&mut self, message: &str, emoji: &str) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        if self.reactions.lists.len() >= MAX_LISTS {
            self.reactions.lists.clear();
        }
        let key = (message.to_owned(), emoji.to_owned());
        let list = self.reactions.lists.entry(key.clone()).or_default();
        if list.loading || list.done {
            return;
        }
        list.loading = true;
        list.error = None;
        let (burst, after) = (list.burst, list.after.clone());
        let mut path = format!(
            "/channels/{channel}/messages/{message}/reactions/{emoji}?limit={PAGE}&type={}",
            u8::from(burst)
        );
        if let Some(after) = &after {
            path.push_str(&format!("&after={after}"));
        }
        self.call(Request::get(path), move |s, result, _| {
            let Some(list) = s.reactions.lists.get_mut(&key) else {
                return;
            };
            // The list was dropped and asked for again meanwhile.
            if !list.loading || list.burst != burst || list.after != after {
                return;
            }
            list.loading = false;
            match result {
                Ok(v) => {
                    let users: Vec<User> = v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|u| serde_json::from_value(u.clone()).ok())
                        .collect();
                    let full = v.as_array().is_some_and(|l| l.len() >= PAGE);
                    list.after = users.last().map(|u| u.id.clone()).filter(|_| full);
                    for user in users {
                        if list.users.iter().all(|u| u.id != user.id) {
                            list.users.push(user);
                        }
                    }
                    if !full {
                        list.done = burst;
                        list.burst = true;
                        if !burst {
                            s.load_more_reactors(&key.0, &key.1);
                        }
                    }
                }
                Err(e) => list.error = Some(e),
            }
        });
    }

    /// Reactions of a message changed: its lists are out of date.
    pub(super) fn reactions_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        if !kind.starts_with("MESSAGE_REACTION_") {
            return false;
        }
        let Some(message) = data["message_id"].as_str() else {
            return false;
        };
        self.reactions.lists.retain(|(m, _), _| m != message);
        if let Some((m, emoji)) = self.reactions.open.clone()
            && m == message
        {
            // Discord sends reactions one by one; the shown list follows them.
            self.load_reactors(&m, &emoji);
        }
        true
    }

    fn open_reactions(&mut self, message: &str, emoji: &str) {
        self.load_reactors(message, emoji);
        self.reactions.open = Some((message.to_owned(), emoji.to_owned()));
        self.open_page(tr("Reactions"), page);
    }

    /// Whether others' reactions can be removed here.
    fn can_clear_reactions(&self) -> bool {
        self.location.channel
            .as_deref()
            .is_some_and(|c| self.channel_guild(c).is_some() && self.can(c, perm::MANAGE_MESSAGES))
    }

    /// `tail` is empty for every reaction, `/{emoji}` or `/{emoji}/{user}`.
    fn remove_reactions(&mut self, message: &str, tail: &str) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        self.call_or_notice(
            tr("Removing the reaction"),
            Request::delete(format!("/channels/{channel}/messages/{message}/reactions{tail}")),
        );
    }

    fn confirm_remove_all_reactions(&mut self, message: &str, tx: &mut Tx) {
        let message = message.to_owned();
        self.open_dialog(
            Dialog::confirm(
                tr("Remove all reactions"),
                tr("Remove everyone's reactions from this message?"),
                tr("Remove"),
                move |s, _, _| {
                    s.close_dialog();
                    s.remove_reactions(&message, "");
                },
            ),
            tx,
        );
    }

    pub(super) fn reactions_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        let Some(first) = m.reactions.first() else {
            return;
        };
        let (id, emoji) = (m.id.clone(), first.emoji.api_key());
        items.push(MenuItem::new(tr("View reactions"), move |s, _| s.open_reactions(&id, &emoji)));
        if self.can_clear_reactions() {
            let id = m.id.clone();
            items.push(MenuItem::danger(tr("Remove all reactions"), move |s, tx| {
                s.confirm_remove_all_reactions(&id, tx)
            }));
        }
    }

    fn reaction_menu(&self, message: &str, emoji: &str) -> Vec<MenuItem> {
        let (m, e) = (message.to_owned(), emoji.to_owned());
        let mut items = vec![MenuItem::new(tr("See who reacted"), move |s, _| s.open_reactions(&m, &e))];
        if let Some(r) = self.message_reactions(message).iter().find(|r| r.emoji.api_key() == emoji)
            && (r.me_burst || self.has_nitro())
        {
            let label = if r.me_burst { tr("Remove my super reaction") } else { tr("Add a super reaction") };
            let (m, e) = (message.to_owned(), r.emoji.clone());
            items.push(MenuItem::new(label, move |s, _| s.react(&m, &e, true)));
        }
        if self.can_clear_reactions() {
            let (m, e) = (message.to_owned(), emoji.to_owned());
            items.push(MenuItem::danger(tr("Remove this reaction for everyone"), move |s, _| {
                s.remove_reactions(&m, &format!("/{e}"))
            }));
            let m = message.to_owned();
            items.push(MenuItem::danger(tr("Remove all reactions"), move |s, tx| {
                s.confirm_remove_all_reactions(&m, tx)
            }));
        }
        items
    }

    /// "Ann, Bob and 3 others reacted with 🎉".
    fn reaction_tooltip(&self, message: &str, r: &Reaction) -> String {
        let label = r.emoji.label();
        let key = (message.to_owned(), r.emoji.api_key());
        let users = self.reactions.lists.get(&key).map_or(&[][..], |l| &l.users);
        let names: Vec<&str> = users.iter().take(3).map(User::display).collect();
        let others = (r.count as usize).saturating_sub(names.len());
        let who = match (names.as_slice(), others) {
            ([], _) => return label,
            (names, 0) if names.len() > 1 => {
                tf!("{join} and {len}", join = names[..names.len() - 1].join(", "), len = names[names.len() - 1])
            }
            (names, 0) => names[0].to_owned(),
            (names, 1) => tf!("{join} and 1 other", join = names.join(", ")),
            (names, n) => tf!("{join} and {n} others", join = names.join(", "), n = n),
        };
        tf!("{who} reacted with {label}", who = who, label = label)
    }
}

/// The color of a reaction's super reactions.
pub(super) fn burst_color(r: &Reaction) -> Option<Color> {
    if r.count_details.burst == 0 {
        return None;
    }
    rune::hex(r.burst_colors.first()?)
}

/// Adds the who-reacted tooltip and menu to a reaction under a message.
pub(super) fn chip_details(s: &State, chip: El, message: &str, r: &Reaction) -> El {
    let (m, e) = (message.to_owned(), r.emoji.api_key());
    let (menu_m, menu_e) = (m.clone(), e.clone());
    chip.help(s.reaction_tooltip(message, r))
        .on_hover(move |s: &mut State| s.load_reactors(&m, &e))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| {
            s.open_menu(at, s.reaction_menu(&menu_m, &menu_e))
        })
}

fn page(s: &State, p: &Pal) -> El {
    let Some((message, emoji)) = &s.reactions.open else {
        return el();
    };
    let reactions = s.message_reactions(message);
    let mut tabs = arrow_list(col()).role("tablist").label(tr("Reactions")).w(sc(150.0)).gap(sc(2.0));
    for r in reactions {
        let key = r.emoji.api_key();
        let on = key == *emoji;
        let glyph = match r.emoji.image_url().and_then(|u| s.assets.images.get(&u)) {
            Some(img) => el().size(sc(20.0), sc(20.0)).pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => text(r.emoji.label()).font(style(16.0, 500.0)).color(p.text),
        };
        let m = message.clone();
        tabs = tabs.child(
            row()
                .key(format!("reaction-tab-{key}"))
                .role("tab")
                .label(format!("{}, {}", r.emoji.label(), r.count))
                .focusable(true)
                .focus_selected(on)
                .a11y_selected(on)
                .w_full()
                .h(sc(36.0))
                .px(sc(10.0))
                .gap(sc(8.0))
                .center_y()
                .radius(sc(4.0))
                .chosen(on, p)
                .child(glyph)
                .child(text(r.count.to_string()).font(style(14.0, 600.0)).color(p.muted))
                .on_press(move |s: &mut State| {
                    s.load_reactors(&m, &key);
                    s.reactions.open = Some((m.clone(), key.clone()));
                }),
        );
    }
    let mut people = col().grow(1.0).shrink().gap(sc(2.0));
    let note = |t: &str, color| text(t.to_owned()).font(style(14.0, 400.0)).color(color).padding(sc(8.0));
    if reactions.is_empty() {
        people = people.child(note(tr("No reactions left."), p.muted));
    }
    let clear = s.can_clear_reactions();
    let key = (message.clone(), emoji.clone());
    if let Some(list) = s.reactions.lists.get(&key).filter(|_| !reactions.is_empty()) {
        for u in &list.users {
            let user = u.clone();
            let mut line = row()
                .w_full()
                .h(sc(44.0))
                .px(sc(8.0))
                .gap(sc(10.0))
                .center_y()
                .child(avatar(s, u.display(), &u.id, 32.0, u.avatar_url(), p))
                .child(
                    el().key(format!("reactor-{}", u.id))
                        .role("button")
                        .label(tf!("View {display}'s profile", display = u.display()))
                        .focusable(true)
                        .grow(1.0)
                        .min_w(0.0)
                        .radius(sc(4.0))
                        .reacts(p.hover)
                        .child(text(u.display().to_owned()).font(style(15.0, 500.0)).color(p.text).truncate())
                        .on_press(move |s: &mut State| {
                            s.close_page();
                            s.show_profile(user.clone());
                        }),
                );
            if clear || s.session.me.as_ref().is_some_and(|me| me.id == u.id) {
                let who = if s.session.me.as_ref().is_some_and(|me| me.id == u.id) { "@me" } else { &u.id };
                let (m, tail) = (message.clone(), format!("/{emoji}/{who}"));
                line = line.child(button(
                    format!("reactor-remove-{}", u.id),
                    tr("Remove"),
                    Tone::Plain,
                    p,
                    move |s, _| s.remove_reactions(&m, &tail),
                ));
            }
            people = people.child(line);
        }
        if list.loading {
            people = people.child(note(tr("Loading…"), p.muted));
        } else if !list.done {
            if let Some(e) = &list.error {
                people = people.child(note(e, p.danger));
            }
            let (m, e) = key;
            let label = if list.error.is_some() { tr("Try again") } else { tr("Load more") };
            people = people.child(button("reactors-more", label, Tone::Plain, p, move |s, _| {
                s.load_more_reactors(&m, &e)
            }));
        }
    }
    row().w_full().gap(sc(16.0)).child(tabs).child(people)
}

pub(super) fn scene_reaction_users(s: &mut State) {
    scene_main(s);
    let Some((m, r)) = s
        .current_messages()
        .iter()
        .find_map(|m| Some((m.id.clone(), m.reactions.first()?.emoji.api_key())))
    else {
        return;
    };
    s.reactions.lists.insert(
        (m.clone(), r.clone()),
        Reactors {
            users: vec![demo_user("1", "Ann"), demo_user("9", "Bob"), demo_user("8", "Cleo")],
            done: true,
            ..Default::default()
        },
    );
    s.open_reactions(&m, &r);
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use serde_json::json;

    fn reacted(s: &State) -> (String, Reaction) {
        let m = s.current_messages().iter().find(|m| !m.reactions.is_empty()).unwrap();
        (m.id.clone(), m.reactions[0].clone())
    }

    #[test]
    fn people_load_once_with_super_reactions_and_name_the_tooltip() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let (m, r) = reacted(&s);
        let key = r.emoji.api_key();
        s.load_reactors(&m, &key);
        s.load_reactors(&m, &key);
        let (id, request) = testing::next_call(&mut rx).unwrap();
        assert_eq!(request.path, format!("/channels/20/messages/{m}/reactions/{key}?limit=100&type=0"));
        assert!(testing::next_call(&mut rx).is_none());
        s.answer_call(id, Ok(json!([{"id": "1", "username": "ann"}, {"id": "9", "username": "bob"}])), &mut tx);
        let (id, request) = testing::next_call(&mut rx).unwrap();
        assert!(request.path.ends_with("type=1"));
        s.answer_call(id, Ok(json!([])), &mut tx);
        let r = Reaction { count: 3, ..r };
        let tip = s.reaction_tooltip(&m, &r);
        assert!(tip.starts_with("ann, bob and 1 other reacted with"), "{tip}");

        s.reactions_dispatch("MESSAGE_REACTION_ADD", &json!({"message_id": m}));
        assert_eq!(s.reaction_tooltip(&m, &r), r.emoji.label(), "a change makes the list stale");
    }

    #[test]
    fn a_full_page_continues_after_its_last_person() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let (m, r) = reacted(&s);
        let key = r.emoji.api_key();
        s.load_reactors(&m, &key);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        let users: Vec<Value> = (0..100).map(|i| json!({"id": format!("{}", 500 + i), "username": "u"})).collect();
        s.answer_call(id, Ok(json!(users)), &mut tx);
        assert!(testing::next_call(&mut rx).is_none());
        s.load_more_reactors(&m, &key);
        assert!(testing::next_call(&mut rx).unwrap().1.path.ends_with("type=0&after=599"));
    }

    #[test]
    fn removing_others_reactions_needs_manage_messages() {
        let (mut s, mut rx) = testing::state();
        let (m, r) = reacted(&s);
        let key = r.emoji.api_key();
        assert_eq!(s.reaction_menu(&m, &key).len(), 3, "unknown roles: Discord decides");
        let everyone = crate::model::GuildRole {
            id: "100".into(),
            permissions: perm::VIEW_CHANNEL | perm::SEND_MESSAGES,
            ..Default::default()
        };
        s.guilds.set_info("100".into(), GuildInfo { roles: vec![everyone], ..Default::default() });
        assert_eq!(s.reaction_menu(&m, &key).len(), 1);
        s.remove_reactions(&m, &format!("/{key}/9"));
        let (_, request) = testing::next_call(&mut rx).unwrap();
        assert_eq!(request.method, "DELETE");
        assert_eq!(request.path, format!("/channels/20/messages/{m}/reactions/{key}/9"));
    }
}
