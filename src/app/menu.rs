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
        run: Action,
    },
    /// Opens in place of the menu.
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
            run: Rc::new(run),
        }
    }

    pub fn danger(label: impl Into<String>, run: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        Self::Action {
            label: label.into(),
            danger: true,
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

pub struct Menu {
    at: [f32; 2],
    pub items: Vec<MenuItem>,
    /// The item the arrow keys are on.
    selected: Option<usize>,
}

impl State {
    /// Opens a menu at a window point; one without items doesn't open.
    pub fn open_menu(&mut self, at: PointerPress, mut items: Vec<MenuItem>) {
        // Sections that turned out empty leave no stray lines.
        items.dedup_by(|b, a| matches!((a, b), (MenuItem::Separator, MenuItem::Separator)));
        if matches!(items.first(), Some(MenuItem::Separator)) {
            items.remove(0);
        }
        if matches!(items.last(), Some(MenuItem::Separator)) {
            items.pop();
        }
        self.overlays.menu = (!items.is_empty()).then_some(Menu {
            at: [at.x, at.y],
            items,
            selected: None,
        });
    }

    fn choose_menu_item(&mut self, i: usize, tx: &mut Tx) {
        let Some(menu) = &mut self.overlays.menu else { return };
        match menu.items.get(i).cloned() {
            Some(MenuItem::Action { run, .. }) => {
                self.overlays.menu = None;
                run(self, tx);
            }
            Some(MenuItem::Sub { items, .. }) => {
                menu.items = items;
                menu.selected = None;
            }
            Some(MenuItem::Separator | MenuItem::Locked { .. }) | None => {}
        }
    }

    pub(super) fn menu_key(&mut self, ev: &KeyEvent, tx: &mut Tx) {
        let Some(menu) = &mut self.overlays.menu else { return };
        let stops: Vec<usize> = (0..menu.items.len())
            .filter(|&i| !matches!(menu.items[i], MenuItem::Separator | MenuItem::Locked { .. }))
            .collect();
        let at = menu.selected.and_then(|i| stops.iter().position(|&s| s == i));
        match ev.key {
            Key::Escape => self.overlays.menu = None,
            Key::Down => menu.selected = at.map_or(stops.first(), |a| stops.get((a + 1) % stops.len())).copied(),
            Key::Up => {
                menu.selected = stops
                    .get(at.unwrap_or(0).checked_sub(1).unwrap_or(stops.len() - 1))
                    .copied()
            }
            Key::Enter => {
                if let Some(i) = menu.selected {
                    self.choose_menu_item(i, tx);
                }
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
    let mut list = col()
        .key("menu-list")
        .role("menu")
        .w(sc(220.0))
        .shrink()
        .min_h(0.0)
        .padding(sc(6.0))
        .scroll(ScrollSpec::default());
    for (i, item) in menu.items.iter().enumerate() {
        let (label, color, more) = match item {
            MenuItem::Separator => {
                list = list.child(el().w_full().py(sc(4.0)).child(divider(p.edge)));
                continue;
            }
            MenuItem::Action { label, danger, .. } => {
                (label, if *danger { p.danger } else { p.text }, false)
            }
            MenuItem::Sub { label, .. } => (label, p.text, true),
            MenuItem::Locked { label, why } => {
                list = list.child(
                    col()
                        .key(format!("menu-{i}"))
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
        list = list.child(
            row()
                .key(format!("menu-{i}"))
                .role("menuitem")
                .label(label.clone())
                .w_full()
                .h(sc(32.0))
                .px(sc(8.0))
                .center_y()
                .radius(sc(4.0))
                .fill(if menu.selected == Some(i) { p.selected } else { Color::TRANSPARENT })
                .hover(p.selected)
                .child(text(label.clone()).font(style(14.0, 500.0)).color(color).grow(1.0))
                .children(more.then(|| text("›").font(style(16.0, 500.0)).color(p.muted)))
                .on_press(move |s: &mut State, tx: &mut Tx| s.choose_menu_item(i, tx)),
        );
    }
    let [x, y] = menu.at;
    el().key("menu")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|s: &mut State| s.overlays.menu = None)
        .on_secondary_press(|s: &mut State, _, _: &mut Tx| s.overlays.menu = None)
        // Pages and dialogs make everything else inert.
        .modal_exempt(true)
        .child(
            col()
                .radius(sc(8.0))
                .fill(p.panel)
                .border(1.0, p.edge)
                .child(list)
                .anchored_rect_fit([x, y, 0.0, 0.0], Side::Bottom, Align::Start, 2.0),
        )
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
        assert_eq!(s.overlays.menu.as_ref().unwrap().items.len(), 3);
        for key in [Key::Down, Key::Down, Key::Enter, Key::Up, Key::Enter] {
            s.menu_key(&press(key), &mut tx);
        }
        assert_eq!(s.overlays.toast.as_ref().unwrap().0, "c");
        assert!(s.overlays.menu.is_none());
    }
}
