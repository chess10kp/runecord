//! Context menus for messages, channels, servers and users.

use super::*;
use rune::{Align, PointerPress, Side};
use std::rc::Rc;

type Action = Rc<dyn Fn(&mut State, &mut Tx)>;

#[derive(Clone)]
pub enum MenuItem {
    Action {
        label: String,
        danger: bool,
        /// For one of several to choose from: whether it's the one in use.
        chosen: Option<bool>,
        run: Action,
    },
    /// Opens beside its item, on hover after a pause, a press, or Right/Enter.
    Sub {
        label: String,
        items: Vec<MenuItem>,
    },
    /// Something we may not do, and why when that isn't said elsewhere.
    Locked {
        label: String,
        why: String,
    },
    Separator,
}

impl MenuItem {
    pub fn locked(label: impl Into<String>, why: impl Into<String>) -> Self {
        Self::Locked { label: label.into(), why: why.into() }
    }

    pub fn new(label: impl Into<String>, run: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        Self::Action {
            label: label.into(),
            danger: false,
            chosen: None,
            run: Rc::new(run),
        }
    }

    /// One of several to choose from, checked while it's in use.
    pub fn choice(label: impl Into<String>, on: bool, run: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        Self::Action {
            label: label.into(),
            danger: false,
            chosen: Some(on),
            run: Rc::new(run),
        }
    }

    pub fn danger(label: impl Into<String>, run: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        Self::Action {
            label: label.into(),
            danger: true,
            chosen: None,
            run: Rc::new(run),
        }
    }

    pub fn sub(label: impl Into<String>, items: Vec<MenuItem>) -> Self {
        Self::Sub {
            label: label.into(),
            items,
        }
    }

    #[cfg(test)]
    pub fn run(&self, s: &mut State, tx: &mut Tx) {
        if let Self::Action { run, .. } = self {
            run.clone()(s, tx);
        }
    }

    #[cfg(test)]
    pub fn label(&self) -> &str {
        match self {
            Self::Action { label, .. } | Self::Sub { label, .. } | Self::Locked { label, .. } => label,
            Self::Separator => "",
        }
    }
}

/// How long the pointer rests on an item before its submenu opens, or an open one closes.
const HOVER_DELAY: f64 = 0.2;

pub struct Menu {
    at: [f32; 2],
    /// The root menu, then each open submenu beside the item it came from.
    levels: Vec<Level>,
    /// A hover waiting out [`HOVER_DELAY`]: its level, its item, and when it acts.
    pending: Option<(usize, usize, f64)>,
}

struct Level {
    items: Vec<MenuItem>,
    /// The item the arrow keys are on.
    selected: Option<usize>,
    /// The item of the level before that opened this one.
    parent: usize,
}

/// Drops submenus with nothing in them and separators with nothing to separate.
fn tidy(items: &mut Vec<MenuItem>) {
    for item in items.iter_mut() {
        if let MenuItem::Sub { items, .. } = item {
            tidy(items);
        }
    }
    items.retain(|item| !matches!(item, MenuItem::Sub { items, .. } if items.is_empty()));
    items.dedup_by(|b, a| matches!((a, b), (MenuItem::Separator, MenuItem::Separator)));
    if matches!(items.first(), Some(MenuItem::Separator)) {
        items.remove(0);
    }
    if matches!(items.last(), Some(MenuItem::Separator)) {
        items.pop();
    }
}

/// The items the arrow keys stop on.
fn stops(items: &[MenuItem]) -> Vec<usize> {
    (0..items.len()).filter(|&i| !matches!(items[i], MenuItem::Separator | MenuItem::Locked { .. })).collect()
}

fn item_key(level: usize, i: usize) -> String {
    if level == 0 { format!("menu-{i}") } else { format!("menu-{level}-{i}") }
}

fn list_key(level: usize) -> String {
    if level == 0 { "menu-list".to_owned() } else { format!("menu-list-{level}") }
}

impl Menu {
    /// Opens the submenu of item `i` on `level`, closing any deeper ones; false when it's no
    /// submenu. One already open from that item stays as it is.
    fn open_sub(&mut self, level: usize, i: usize) -> bool {
        self.pending = None;
        let Some(MenuItem::Sub { items, .. }) = self.levels.get(level).and_then(|l| l.items.get(i)) else {
            return false;
        };
        if items.is_empty() {
            return false;
        }
        if self.levels.get(level + 1).is_some_and(|l| l.parent == i) {
            self.levels[level].selected = Some(i);
            self.levels.truncate(level + 2);
            return true;
        }
        let items = items.clone();
        self.levels[level].selected = Some(i);
        self.levels.truncate(level + 1);
        self.levels.push(Level { items, selected: None, parent: i });
        true
    }

    /// Closes the deepest submenu, back on the item that opened it.
    fn close_sub(&mut self) {
        self.pending = None;
        if self.levels.len() > 1 {
            let child = self.levels.pop().expect("a submenu is open");
            self.levels.last_mut().expect("the root stays").selected = Some(child.parent);
        }
    }
}

impl State {
    /// Opens a menu at a window point; one without items doesn't open.
    pub fn open_menu(&mut self, at: PointerPress, mut items: Vec<MenuItem>) {
        tidy(&mut items);
        self.overlays.menu = (!items.is_empty()).then(|| Menu {
            at: [at.x, at.y],
            levels: vec![Level { items, selected: None, parent: 0 }],
            pending: None,
        });
    }

    /// Opens the menu of the control `key`: where the pointer pressed it, or under it when a key did.
    pub(super) fn open_menu_from(&mut self, key: impl Into<String>, items: Vec<MenuItem>, tx: &mut Tx) {
        match tx.press_point() {
            Some(press) => self.open_menu(press.window(), items),
            None => tx.read_layout(key, move |s: &mut State, rect, tx: &mut Tx| match rect {
                Some([x, y, _, h]) => s.open_menu(PointerPress { x, y: y + h }, items),
                // Gone since, as when a list moved on: in the window's middle it is still found.
                None => tx.read_layout("window", move |s: &mut State, rect, _| {
                    let [x, y, w, h] = rect.unwrap_or_default();
                    s.open_menu(PointerPress { x: x + w / 2.0, y: y + h / 3.0 }, items);
                }),
            }),
        }
    }

    fn choose_menu_item(&mut self, level: usize, i: usize, tx: &mut Tx) {
        let Some(menu) = &mut self.overlays.menu else { return };
        if let Some(MenuItem::Action { run, .. }) = menu.levels.get(level).and_then(|l| l.items.get(i)) {
            let run = run.clone();
            self.overlays.menu = None;
            run(self, tx);
        } else {
            menu.open_sub(level, i);
        }
    }

    /// The pointer entering or leaving item `i` of `level`: it's selected at once, and after
    /// [`HOVER_DELAY`] its submenu opens, or a submenu open from another item closes.
    fn hover_menu_item(&mut self, level: usize, i: usize, on: bool, tx: &mut Tx) {
        let now = self.now;
        let Some(menu) = &mut self.overlays.menu else { return };
        if !on {
            if menu.pending.is_some_and(|(l, n, _)| (l, n) == (level, i)) {
                menu.pending = None;
            }
            return;
        }
        let Some(lvl) = menu.levels.get_mut(level) else { return };
        lvl.selected = Some(i);
        let sub = matches!(lvl.items.get(i), Some(MenuItem::Sub { .. }));
        let child = menu.levels.get(level + 1).map(|l| l.parent);
        menu.pending = if child == Some(i) {
            None
        } else if sub || child.is_some() {
            tx.wake_after(std::time::Duration::from_secs_f64(HOVER_DELAY));
            Some((level, i, now + HOVER_DELAY))
        } else {
            None
        };
    }

    /// Acts on a hover that rested long enough; true when the menu changed.
    pub(super) fn menu_tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(menu) = &mut self.overlays.menu else { return false };
        let Some((level, i, due)) = menu.pending else { return false };
        if due > now {
            tx.wake_after(std::time::Duration::from_secs_f64(due - now));
            return false;
        }
        menu.pending = None;
        if level >= menu.levels.len() {
            return false;
        }
        if !menu.open_sub(level, i) {
            menu.levels.truncate(level + 1);
        }
        true
    }

    /// Keys while a menu is open; they work on the deepest open level.
    pub(super) fn menu_key(&mut self, ev: &KeyEvent, tx: &mut Tx) {
        let Some(menu) = &mut self.overlays.menu else { return };
        let level = menu.levels.len() - 1;
        let press = ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ");
        match ev.key {
            Key::Escape if level == 0 => self.overlays.menu = None,
            Key::Escape | Key::Left => menu.close_sub(),
            _ if press || ev.key == Key::Right => {
                let Some(i) = menu.levels[level].selected else { return };
                if menu.open_sub(level, i) {
                    let child = level + 1;
                    let first = stops(&menu.levels[child].items).first().copied();
                    menu.levels[child].selected = first;
                    if let Some(first) = first {
                        tx.scroll_into_view_in(list_key(child), item_key(child, first));
                    }
                } else if press {
                    self.choose_menu_item(level, i, tx);
                }
            }
            Key::Down | Key::Up | Key::Home | Key::End => {
                menu.pending = None;
                let lvl = &mut menu.levels[level];
                let stops = stops(&lvl.items);
                let n = stops.len();
                if n == 0 {
                    return;
                }
                let at = lvl.selected.and_then(|s| stops.iter().position(|&x| x == s));
                let next = match ev.key {
                    Key::Down => at.map_or(0, |a| (a + 1) % n),
                    Key::Up => at.map_or(n - 1, |a| (a + n - 1) % n),
                    Key::Home => 0,
                    _ => n - 1,
                };
                lvl.selected = Some(stops[next]);
                tx.scroll_into_view_in(list_key(level), item_key(level, stops[next]));
            }
            _ => {}
        }
    }

    /// What can be done with a loaded message of the open channel.
    pub fn message_menu(&self, id: &str) -> Vec<MenuItem> {
        let Some(m) = self.current_messages().iter().find(|m| m.id == id) else {
            return Vec::new();
        };
        if m.is_ephemeral() {
            let id = m.id.clone();
            return vec![MenuItem::new(tr("Dismiss"), move |s, _| s.dismiss_message(&id))];
        }
        let mut items = Vec::new();
        let item = |label: &str, run: fn(&mut State, &str, &mut Tx)| {
            let id = m.id.clone();
            MenuItem::new(label, move |s, tx| run(s, &id, tx))
        };
        if self.can_react() {
            items.push(item(tr("Add reaction"), |s, id, tx| s.toggle_emoji_picker(id, tx)));
        }
        if !self.is_read_only_channel() {
            items.push(item(tr("Reply"), |s, id, tx| s.start_reply(id, tx)));
            if self.is_mine(m) {
                items.push(item(tr("Edit message"), |s, id, tx| s.start_edit(id, tx)));
            }
        }
        if pin_action_available(self, m) {
            let label = if self.is_pinned(m) { tr("Unpin message") } else { tr("Pin message") };
            items.push(item(label, |s, id, _| s.toggle_pin(id)));
        }
        items.push(MenuItem::Separator);
        if !m.content.is_empty() {
            items.push(item(tr("Copy text"), |s, id, tx| {
                s.copy_message_text(id, tx);
            }));
        }
        items.push(item(tr("Copy message link"), |s, id, tx| s.copy_message_link(id, tx)));
        items.push(item(tr("Mark unread"), |s, id, _| s.mark_unread_from(id)));
        let author = m.author.clone();
        items.push(MenuItem::sub(
            m.author.display().to_owned(),
            self.user_menu(&author),
        ));
        items.push(MenuItem::Separator);
        self.feature_message_items(m, &mut items);
        items.push(MenuItem::Separator);
        if !self.is_closed_channel() && (self.is_mine(m) || self.can_moderate()) {
            let id = m.id.clone();
            items.push(MenuItem::danger(tr("Delete message"), move |s, tx| s.ask_delete_message(&id, tx)));
        }
        items.push(item(tr("Copy message ID"), |_, id, tx| tx.copy(id)));
        items
    }

    pub fn user_menu(&self, user: &User) -> Vec<MenuItem> {
        let mut items = Vec::new();
        let u = user.clone();
        items.push(MenuItem::new(tr("Profile"), move |s, _| s.show_profile(u.clone())));
        if self.session.me.as_ref().is_none_or(|me| me.id != user.id) {
            let u = user.clone();
            items.push(MenuItem::new(tr("Message"), move |s, tx| s.open_dm_for(&u, tx)));
        }
        items.push(MenuItem::Separator);
        self.feature_user_items(user, &mut items);
        items.push(MenuItem::Separator);
        let id = user.id.clone();
        items.push(MenuItem::new(tr("Copy user ID"), move |_, tx| tx.copy(id.clone())));
        items
    }

    pub fn channel_menu(&self, id: &str) -> Vec<MenuItem> {
        let Some(c) = self.channel(id) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        if !c.is_category() && !c.is_voice() {
            if self.has_unread(c) {
                let id = id.to_owned();
                items.push(MenuItem::new(tr("Mark as read"), move |s, _| s.mark_read([id.clone()])));
            }
        }
        if let Some(user) = c.recipients.first().filter(|_| c.kind == 1) {
            items.push(MenuItem::Separator);
            let u = user.clone();
            items.push(MenuItem::new(tr("Profile"), move |s, _| s.show_profile(u.clone())));
        }
        items.push(MenuItem::Separator);
        self.feature_channel_items(c, &mut items);
        items.push(MenuItem::Separator);
        let guild = self.channel_guild(id).unwrap_or("@me");
        let link = format!("https://discord.com/channels/{guild}/{id}");
        items.push(MenuItem::new(tr("Copy link"), move |_, tx| tx.copy(link.clone())));
        let id = id.to_owned();
        items.push(MenuItem::new(tr("Copy channel ID"), move |_, tx| tx.copy(id.clone())));
        items
    }

    pub fn guild_menu(&self, id: &str) -> Vec<MenuItem> {
        let mut items = Vec::new();
        let guild = id.to_owned();
        items.push(MenuItem::new(tr("Mark as read"), move |s, _| {
            let ids = s.guild_channel_ids(&guild);
            s.mark_read(ids);
        }));
        items.push(MenuItem::Separator);
        self.feature_guild_items(id, &mut items);
        items.push(MenuItem::Separator);
        let id = id.to_owned();
        items.push(MenuItem::new(tr("Copy server ID"), move |_, tx| tx.copy(id.clone())));
        items
    }

    /// Entries features add to a message's menu.
    fn feature_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        self.reactions_message_items(m, items);
        self.content_message_items(m, items);
        self.components_message_items(m, items);
        self.reading_message_items(m, items);
        self.composing_message_items(m, items);
        self.media_message_items(m, items);
        self.notify_message_items(m, items);
        self.people_message_items(m, items);
        self.servers_message_items(m, items);
        self.threads_message_items(m, items);
        self.admin_message_items(m, items);
        self.account_message_items(m, items);
    }

    /// Entries features add to a user's menu.
    fn feature_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        self.content_user_items(user, items);
        self.components_user_items(user, items);
        self.reading_user_items(user, items);
        self.composing_user_items(user, items);
        self.media_user_items(user, items);
        self.notify_user_items(user, items);
        self.people_user_items(user, items);
        self.servers_user_items(user, items);
        self.threads_user_items(user, items);
        self.admin_user_items(user, items);
        self.account_user_items(user, items);
        self.voice_user_items(user, items);
        self.call_user_items(user, items);
    }

    /// Entries features add to a channel's menu.
    fn feature_channel_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        self.call_channel_items(c, items);
        self.content_channel_items(c, items);
        self.components_channel_items(c, items);
        self.reading_channel_items(c, items);
        self.composing_channel_items(c, items);
        self.media_channel_items(c, items);
        self.notify_channel_items(c, items);
        self.people_channel_items(c, items);
        self.servers_channel_items(c, items);
        self.threads_channel_items(c, items);
        self.admin_channel_items(c, items);
        self.account_channel_items(c, items);
    }

    /// Entries features add to a server's menu.
    fn feature_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        self.content_guild_items(guild, items);
        self.components_guild_items(guild, items);
        self.reading_guild_items(guild, items);
        self.composing_guild_items(guild, items);
        self.media_guild_items(guild, items);
        self.notify_guild_items(guild, items);
        self.people_guild_items(guild, items);
        self.servers_guild_items(guild, items);
        self.threads_guild_items(guild, items);
        self.admin_guild_items(guild, items);
        self.account_guild_items(guild, items);
    }
}

pub(super) fn view(menu: &Menu, p: &Pal) -> El {
    let [x, y] = menu.at;
    let mut root = popup(el())
        .key("menu")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .preserve_focus_on_press(true)
        .on_background_press(|s: &mut State| s.overlays.menu = None)
        .on_secondary_press(|s: &mut State, _, _: &mut Tx| s.overlays.menu = None)
        // Pages and dialogs make everything else inert.
        .modal_exempt(true)
        .child(panel(menu, 0, p).anchored_rect_fit([x, y, 0.0, 0.0], Side::Bottom, Align::Start, 2.0));
    // Each submenu beside its item, flipping to the left and shrinking to scroll when it doesn't fit.
    for (level, lvl) in menu.levels.iter().enumerate().skip(1) {
        let anchor = item_key(level - 1, lvl.parent);
        root = root.child(panel(menu, level, p).anchored_fit(anchor, Side::Right, Align::Start, sc(8.0)));
    }
    root
}

fn panel(menu: &Menu, level: usize, p: &Pal) -> El {
    let lvl = &menu.levels[level];
    let mut list = col()
        .key(list_key(level))
        .role("menu")
        .label(match level {
            0 => tr("Menu"),
            _ => match &menu.levels[level - 1].items[lvl.parent] {
                MenuItem::Sub { label, .. } => label.as_str(),
                _ => "",
            },
        }.to_owned())
        .w(sc(220.0))
        .shrink()
        .min_h(0.0)
        .padding(sc(6.0))
        .scroll(ScrollSpec::default());
    for (i, item) in lvl.items.iter().enumerate() {
        let (label, color, more, chosen) = match item {
            MenuItem::Separator => {
                list = list.child(el().w_full().py(sc(4.0)).child(divider(p.edge)));
                continue;
            }
            MenuItem::Action { label, danger, chosen, .. } => {
                (label, if *danger { p.danger } else { p.text }, false, *chosen)
            }
            MenuItem::Sub { label, .. } => (label, p.text, true, None),
            MenuItem::Locked { label, why } => {
                list = list.child(
                    col()
                        .key(item_key(level, i))
                        .role("menuitem")
                        .label(label.clone())
                        .disabled(true)
                        .w_full()
                        .min_h(sc(32.0))
                        .px(sc(8.0))
                        .justify_center()
                        .child(text(label.clone()).font(style(14.0, 500.0)).color(p.muted).layer_opacity(0.6))
                        .children((!why.is_empty()).then(|| text(why.clone()).font(style(12.0, 400.0)).color(p.muted).w_full().wrap().pb(sc(4.0)))),
                );
                continue;
            }
        };
        let open = more && menu.levels.get(level + 1).is_some_and(|l| l.parent == i);
        let mut line = match chosen {
            Some(on) => row().role("menuitemradio").checked(on),
            None => row().role("menuitem"),
        };
        line = line.label(label.clone());
        let words = if chosen == Some(true) { format!("✓ {label}") } else { label.clone() };
        if more {
            line = line.has_popup(rune::HasPopup::Menu).expanded(open);
        }
        // The keyboard stays on what opened the menu, so the reader is told where it really is.
        if level + 1 == menu.levels.len() && lvl.selected == Some(i) {
            line = line.a11y_focused();
        }
        list = list.child(
            line.key(item_key(level, i))
                .preserve_focus_on_press(true)
                .w_full()
                .h(sc(32.0))
                .px(sc(8.0))
                .center_y()
                .radius(sc(4.0))
                .fill(if lvl.selected == Some(i) || open { p.selected } else { Color::TRANSPARENT })
                .reacts(p.selected)
                .child(text(words).font(style(14.0, 500.0)).color(color)
                    .grow(1.0).min_w(0.0).max_lines(1).help_when_truncated(label.clone()))
                .children(more.then(|| text("›").font(style(16.0, 500.0)).color(p.muted)))
                .on_hover_change(move |s: &mut State, on, tx: &mut Tx| s.hover_menu_item(level, i, on, tx))
                .on_press(move |s: &mut State, tx: &mut Tx| s.choose_menu_item(level, i, tx)),
        );
    }
    if level + 1 == menu.levels.len() && lvl.selected.is_none() {
        list = list.a11y_focused();
    }
    col()
        .role("group")
        .radius(sc(8.0))
        .fill(p.panel)
        .border(1.0, p.edge)
        .min_h(0.0)
        .preserve_focus_on_press(true)
        .on_background_press(|_: &mut State| {})
        .child(list.slim_bar(p))
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    fn labels(items: &[MenuItem]) -> Vec<&str> {
        items.iter().map(MenuItem::label).filter(|l| !l.is_empty()).collect()
    }

    fn press(key: Key) -> KeyEvent {
        KeyEvent {
            key,
            mods: Default::default(),
        }
    }

    #[test]
    fn only_my_messages_offer_edit_and_delete() {
        let (mut s, _rx) = testing::state();
        let me = s.session.me.clone().unwrap().id;
        let channel = s.location.channel.clone().unwrap();
        let list = &s.timeline.messages[channel.as_str()];
        let mine = list.iter().find(|m| m.author.id == me).map(|m| m.id.clone());
        let other = list.iter().find(|m| m.author.id != me).unwrap().id.clone();
        let theirs = s.message_menu(&other);
        assert!(labels(&theirs).contains(&"Copy message link"));
        assert!(!labels(&theirs).contains(&"Delete message"));
        if let Some(mine) = mine {
            assert!(labels(&s.message_menu(&mine)).contains(&"Delete message"));
        }
        s.open_menu(PointerPress { x: 5.0, y: 5.0 }, vec![MenuItem::Separator]);
        assert!(s.overlays.menu.is_none(), "a menu needs an item");
    }

    #[test]
    fn arrows_skip_separators_and_enter_opens_a_submenu_then_runs() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let at = PointerPress { x: 5.0, y: 5.0 };
        let run = |t: &'static str| MenuItem::new(t, move |s: &mut State, _: &mut Tx| s.toast(t));
        s.open_menu(
            at,
            vec![
                MenuItem::Separator,
                run("a"),
                MenuItem::Separator,
                MenuItem::Separator,
                MenuItem::sub("more", vec![run("b"), run("c")]),
                MenuItem::Separator,
            ],
        );
        assert_eq!(s.overlays.menu.as_ref().unwrap().levels[0].items.len(), 3);
        for key in [Key::Down, Key::Down, Key::Enter, Key::Up, Key::Enter] {
            s.menu_key(&press(key), &mut tx);
        }
        assert_eq!(s.overlays.toast.as_ref().unwrap().0, "c");
        assert!(s.overlays.menu.is_none());
    }

    fn run(t: &'static str) -> MenuItem {
        MenuItem::new(t, move |s: &mut State, _: &mut Tx| s.toast(t))
    }

    fn depth(s: &State) -> usize {
        s.overlays.menu.as_ref().map_or(0, |m| m.levels.len())
    }

    fn selected(s: &State, level: usize) -> Option<usize> {
        s.overlays.menu.as_ref().unwrap().levels[level].selected
    }

    #[test]
    fn empty_submenus_never_show() {
        let (mut s, _rx) = testing::state();
        let at = PointerPress { x: 5.0, y: 5.0 };
        s.open_menu(
            at,
            vec![
                MenuItem::sub("none", vec![MenuItem::Separator]),
                MenuItem::Separator,
                run("a"),
                MenuItem::Separator,
                MenuItem::sub("nested", vec![MenuItem::sub("deeper", Vec::new())]),
            ],
        );
        assert_eq!(labels(&s.overlays.menu.as_ref().unwrap().levels[0].items), ["a"]);
        s.open_menu(at, vec![MenuItem::sub("none", Vec::new())]);
        assert!(s.overlays.menu.is_none(), "only empty submenus make no menu");
    }

    #[test]
    fn keys_work_on_the_deepest_level_and_return_to_the_parent_item() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let inner = MenuItem::sub("inner", vec![run("x"), run("y")]);
        let outer = MenuItem::sub("outer", vec![run("b"), MenuItem::Separator, inner, run("c")]);
        s.open_menu(PointerPress { x: 5.0, y: 5.0 }, vec![run("a"), outer, run("d")]);
        let key = |s: &mut State, tx: &mut Tx, k| s.menu_key(&press(k), tx);
        key(&mut s, &mut tx, Key::End);
        assert_eq!(selected(&s, 0), Some(2));
        key(&mut s, &mut tx, Key::Right);
        assert_eq!(depth(&s), 1, "an action has no submenu");
        key(&mut s, &mut tx, Key::Home);
        key(&mut s, &mut tx, Key::Down);
        key(&mut s, &mut tx, Key::Right);
        assert_eq!((depth(&s), selected(&s, 1)), (2, Some(0)));
        key(&mut s, &mut tx, Key::End);
        assert_eq!(selected(&s, 1), Some(3));
        key(&mut s, &mut tx, Key::Up);
        key(&mut s, &mut tx, Key::Enter);
        assert_eq!((depth(&s), selected(&s, 2)), (3, Some(0)));
        key(&mut s, &mut tx, Key::Left);
        assert_eq!((depth(&s), selected(&s, 1)), (2, Some(2)));
        key(&mut s, &mut tx, Key::Escape);
        assert_eq!((depth(&s), selected(&s, 0)), (1, Some(1)));
        key(&mut s, &mut tx, Key::Left);
        assert_eq!(depth(&s), 1, "Left keeps the root open");
        key(&mut s, &mut tx, Key::Escape);
        assert!(s.overlays.menu.is_none());
    }

    #[test]
    fn hover_opens_and_closes_submenus_after_a_pause() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.now = 10.0;
        s.open_menu(
            PointerPress { x: 5.0, y: 5.0 },
            vec![run("a"), MenuItem::sub("more", vec![run("b")]), run("c")],
        );
        s.hover_menu_item(0, 1, true, &mut tx);
        assert!(!s.menu_tick(10.1, &mut tx));
        assert_eq!(depth(&s), 1, "not before the pause");
        assert!(s.menu_tick(10.0 + HOVER_DELAY, &mut tx));
        assert_eq!(depth(&s), 2);
        // Passing over another item on the way in doesn't close it.
        s.now = 11.0;
        s.hover_menu_item(0, 2, true, &mut tx);
        s.hover_menu_item(0, 2, false, &mut tx);
        s.hover_menu_item(1, 0, true, &mut tx);
        assert!(!s.menu_tick(12.0, &mut tx));
        assert_eq!(depth(&s), 2);
        // Resting on another item does.
        s.hover_menu_item(0, 0, true, &mut tx);
        assert!(s.menu_tick(12.0, &mut tx));
        assert_eq!(depth(&s), 1);
        // A press opens at once, and choosing an action closes every level.
        s.choose_menu_item(0, 1, &mut tx);
        assert_eq!(depth(&s), 2);
        s.choose_menu_item(1, 0, &mut tx);
        assert_eq!(s.overlays.toast.as_ref().unwrap().0, "b");
        assert!(s.overlays.menu.is_none());
    }
}
