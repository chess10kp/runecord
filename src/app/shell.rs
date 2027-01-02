use super::*;
use people::friends_page::FriendsLayout;

/// What the chat keeps when a panel opens beside it, before scale.
const CHAT_MIN: f32 = 380.0;
/// The narrowest and widest a panel beside the chat gets, before scale.
const PANEL_MIN: f32 = 320.0;
const PANEL_MAX: f32 = 420.0;

/// Where the open panel goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PanelPlace {
    /// Beside the chat in place of the members, this wide before scale.
    Beside(f32),
    /// Over the chat, as both don't fit.
    Cover,
    /// Out of sight, while the chat shows a message opened from it.
    Behind,
}

/// The width of a panel beside the chat, if the `room` next to the navigation is enough for both.
fn panel_width(room: f32) -> Option<f32> {
    let spare = room - CHAT_MIN;
    (spare >= PANEL_MIN).then_some(spare.min(PANEL_MAX))
}

impl State {
    pub fn show_panel(&mut self, panel: ChannelPanel) {
        self.location.panel = Some(panel);
        self.location.panel_behind = false;
        self.location.panel_jump = None;
    }

    pub fn close_panel(&mut self) {
        self.location.panel = None;
        self.location.panel_behind = false;
        self.location.panel_jump = None;
        self.search.cancel();
    }

    /// Notes what has the keyboard, for [`Self::leave_panel`] to give it back.
    pub(super) fn enter_panel(&mut self, tx: &Tx) {
        if self.location.panel.is_none() {
            self.location.panel_return = tx.focused().map(str::to_owned);
        }
    }

    /// Closes the panel, back where the keyboard was when it opened.
    pub(super) fn leave_panel(&mut self, tx: &mut Tx) {
        self.close_panel();
        let back = self.location.panel_return.take();
        tx.focus(back.unwrap_or_else(|| "composer".to_owned()), tx.by_keys());
    }

    pub(super) fn panel_place(&self) -> Option<PanelPlace> {
        self.location.panel?;
        let cfg = crate::config::get();
        let width = self.admin.width.get();
        let layout = self.desktop_layout(sc(width), &cfg);
        let room = width - (layout.rail_width + layout.sidebar_width) / sc(1.0);
        Some(match panel_width(room) {
            Some(width) => PanelPlace::Beside(width),
            None if self.location.panel_behind => PanelPlace::Behind,
            None => PanelPlace::Cover,
        })
    }

    /// A panel or the navigation hides the chat and its message box.
    pub(super) fn chat_covered(&self) -> bool {
        self.panel_place() == Some(PanelPlace::Cover) || self.chat_behind()
    }

    /// The navigation is in the open channel's place.
    pub(super) fn chat_behind(&self) -> bool {
        self.location.behind.is_some() && self.is_single_pane() && !self.navigation_hidden()
    }

    /// Nothing of the open channel shows: a panel, the navigation, a call, a page or a question is
    /// in its place.
    pub(super) fn chat_hidden(&self) -> bool {
        self.chat_covered()
            || self.call_shown()
            || self.fills_screen()
            || !self.overlays.pages.is_empty()
            || self.age_gate().is_some()
    }

    /// Opens a panel, returns to it from a message opened there, or closes it.
    pub(super) fn toggle_panel(&mut self, panel: ChannelPanel, open: fn(&mut State, &mut Tx), tx: &mut Tx) {
        if self.location.panel != Some(panel) {
            open(self, tx);
        } else if self.panel_place() == Some(PanelPlace::Behind) {
            self.return_to_panel(tx);
        } else {
            self.leave_panel(tx);
        }
    }

    /// Opens a message listed in the panel. The panel stays for the next one, behind the chat
    /// where both don't fit.
    pub(super) fn jump_from_panel(&mut self, channel: &str, message: &str, tx: &mut Tx) {
        self.location.panel_behind = true;
        self.location.panel_jump = Some(message.to_owned());
        self.show_message(channel, message, tx);
    }

    /// Shows the panel again at the message last opened from it.
    fn return_to_panel(&mut self, tx: &mut Tx) {
        self.location.panel_behind = false;
        let list = if self.location.panel == Some(ChannelPanel::Pins) { "pinned" } else { "search-result" };
        if let Some(message) = &self.location.panel_jump {
            let key = format!("{list}-{message}");
            tx.scroll_into_view(key.clone());
            tx.focus_when_shown(key, true);
        }
    }

    /// Shows or hides the members; a panel in their place makes room for them.
    pub(super) fn toggle_members(&mut self) {
        let in_place = !matches!(self.panel_place(), None | Some(PanelPlace::Behind));
        if in_place {
            self.close_panel();
        }
        if !(in_place && crate::config::get().show_members) {
            tweak(self, |c| c.show_members = !c.show_members);
        }
    }
}

/// A panel's title and close button; its content goes under them.
pub(super) fn panel_frame(title: &str, close: &str, close_label: &str, p: &Pal) -> El {
    col()
        .w_full()
        .h_full()
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .pl(sc(16.0))
                .pr(sc(8.0))
                .gap(sc(8.0))
                .center_y()
                .child(text(title.to_owned()).font(style(16.0, 700.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                .child(icons::icon_button(close, close_label, &icons::CLOSE, false, p, |s, tx| s.leave_panel(tx))),
        )
        .child(divider(p.edge))
}

fn panel_view(s: &State, panel: ChannelPanel, p: &Pal) -> El {
    match panel {
        ChannelPanel::Search => search_panel(s, p),
        ChannelPanel::Pins => pins_panel(s, p),
        ChannelPanel::ArchivedThreads => archived_threads_panel(s, p),
    }
    .key("side-panel")
    .role("complementary")
    .label(match panel {
        ChannelPanel::Search => tr("Search messages"),
        ChannelPanel::Pins => tr("Pinned messages"),
        ChannelPanel::ArchivedThreads => tr("Archived threads"),
    })
    .fill(p.side)
    .radius(sc(8.0))
}

/// First line of the channel topic, shortened.
fn topic_line(c: Option<&Channel>) -> String {
    let t = c
        .and_then(|c| c.topic.as_deref())
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    if t.chars().count() > 90 {
        format!("{}…", t.chars().take(90).collect::<String>())
    } else {
        t.to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ResponsiveLayout {
    pub(super) rail_width: f32,
    pub(super) sidebar_width: f32,
    pub(super) members_available: bool,
    pub(super) members_visible: bool,
}

/// Windows below this width, before scale, get the tightest layout.
const NARROW: f32 = 680.0;
/// Windows below this width, before scale, show either the navigation or what it leads to, with a
/// way back.
pub(super) const SINGLE_PANE: f32 = 544.0;

impl State {
    pub(super) fn is_narrow(&self) -> bool {
        self.admin.width.get() < NARROW
    }

    pub(super) fn is_single_pane(&self) -> bool {
        self.admin.width.get() < SINGLE_PANE
    }

    /// A narrow window gives all its room to what is open, until its way back shows the navigation
    /// again.
    pub(super) fn navigation_hidden(&self) -> bool {
        self.is_single_pane()
            && (self.call_shown()
                || self.location.guild.as_deref() == Some(FRIENDS)
                || matches!(self.panel_place(), Some(PanelPlace::Cover | PanelPlace::Behind))
                || self.composing.emoji_picker.is_some()
                || self.composer_picker_open()
                || self.location.channel.is_some() && self.location.behind.is_none())
    }
}

pub(super) fn responsive_layout(width: f32, cfg: &Config) -> ResponsiveLayout {
    let scale = fit_scale(cfg.scale);
    let narrow = width < 900.0 * scale;
    let compact = width < NARROW * scale;
    ResponsiveLayout {
        rail_width: (if compact { 64.0 } else { cfg.rail_width }) * scale,
        sidebar_width: (if compact {
            160.0
        } else if narrow {
            200.0
        } else {
            cfg.sidebar_width
        }) * scale,
        members_available: !narrow,
        members_visible: !narrow && cfg.show_members,
    }
}

/// What the main pane shares the window with.
struct Pane {
    friends: Option<FriendsLayout>,
    panel: Option<PanelPlace>,
    /// The navigation is hidden, as the pane has its own way back.
    alone: bool,
    /// The pane's width, before scale.
    room: f32,
    budget: FooterBudget,
}

/// The latest alert, and what went wrong last until it is clicked away. Whatever covers the rest
/// of the window shows these.
pub(super) fn alerts_view(s: &State, p: &Pal) -> Vec<El> {
    let notice = s.overlays.notice.as_ref().map(|n| {
        el().key("notice")
            .role("button")
            .label(tf!("{n}  (click to dismiss)", n = n))
            .focusable(true)
            .w_full()
            .padding(sc(12.0))
            .radius(sc(4.0))
            .fill(p.wash(p.danger, 0.14))
            .reacts(p.wash_hover(p.danger, 0.22))
            .child(text(tf!("{n}  (click to dismiss)", n = n)).font(style(14.0, 500.0)).color(p.danger).w_full().wrap())
            .on_press(|s: &mut State| s.overlays.notice = None)
    });
    notification_banner(s, p).into_iter().chain(notice).collect()
}

/// The alerts in the main pane, unless a page or a call over the whole window shows them itself.
pub(super) fn pane_alerts(s: &State, p: &Pal) -> Vec<El> {
    if s.overlays.pages.is_empty() && !s.fills_screen() { alerts_view(s, p) } else { Vec::new() }
}

/// The least of the timeline kept above the message box: the newest message and a bit more.
const TIMELINE_MIN: f32 = 96.0;
/// The shortest a list opening above the message box gets: two suggestions.
const EXTRAS_MIN: f32 = 80.0;

/// What the message box and what opens above it may take in a window `height` tall, so the
/// newest messages and the box stay in view however tall the draft, files and suggestions get.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FooterBudget {
    /// The box's viewport, its padding included.
    pub(super) composer: f32,
    /// How many lines of the draft show before it scrolls.
    pub(super) lines: usize,
    /// Files, suggestions and pickers above the box, together.
    pub(super) extras: f32,
}

/// Splits what the header, the status line and the least of the timeline leave: the draft
/// takes up to half, the rest goes above it.
pub(super) fn footer_budget(height: f32, line: f32) -> FooterBudget {
    // The header and its divider, the status line, and the gaps around the box.
    let fixed = sc(48.0 + 1.0 + TIMELINE_MIN + 20.0 + 3.0 * 8.0);
    let room = (height - fixed).max(0.0);
    let padding = sc(24.0);
    let least = (line + padding).max(sc(44.0));
    let most = COMPOSER_MAX_LINES as f32 * line + padding;
    let lines = (((room * 0.5).clamp(least, most) - padding) / line).floor().max(1.0) as usize;
    let composer = (lines as f32 * line + padding).max(least);
    FooterBudget { composer, lines, extras: (room - composer).max(sc(EXTRAS_MIN)) }
}

/// The message box, or the note standing in for it where posting is impossible.
fn composer_bar(s: &State, p: &Pal, budget: FooterBudget) -> El {
    let cur = s.current_channel();
    let title = cur.map(|c| c.title());
    let is_dm = cur.is_some_and(|c| c.is_dm());
    let is_forum = cur.is_some_and(Channel::is_forum);
    let is_thread = cur.is_some_and(Channel::is_thread);
    let read_only = s.is_read_only_channel();
    let narrow = s.is_narrow();
    let can_send = s.can_send() && !read_only;
    let placeholder = match (&title, is_dm) {
        _ if s.slow_left() > 0 => tf!("Slowmode: wait {slow_left}", slow_left = servers::access::span(s.slow_left())),
        // The channel's name would wrap.
        (Some(_), _) if narrow => tr("Message").into(),
        (Some(t), true) => tf!("Message @{t}", t = t),
        (Some(t), false) => tf!("Message #{t}", t = t),
        _ => tr("Select a channel to chat").into(),
    };
    if is_forum {
        // Posts are written in the form above their list.
        el()
    } else if read_only {
        row()
            .w_full()
            .min_h(sc(40.0))
            .py(sc(8.0))
            .px(sc(12.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.composer)
            .child(
                text(if let Some(reason) = s.closed_reason() {
                    reason
                } else if is_thread {
                    if cur
                        .and_then(|channel| channel.thread_metadata.as_ref())
                        .is_some_and(|metadata| metadata.archived)
                    {
                        tr("Archived threads are read-only.").to_owned()
                    } else {
                        tr("This thread is locked and read-only.").to_owned()
                    }
                } else {
                    tr("This channel is read-only.").to_owned()
                })
                .font(style(13.0, 500.0))
                .color(p.muted)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
            )
            .children(s.rules_wanted().map(|g| {
                let g = g.to_owned();
                dialog::button("read-rules", tr("Read the rules"), dialog::Tone::Primary, p, move |s, _| s.open_rules(&g))
            }))
    } else {
        let text_style = body_style();
        let field = text_input(s.composing.draft(), text_style)
            .key("composer")
            .label(tr("Message"))
            .active_descendant(s.active_hint().or_else(|| s.active_command()).unwrap_or_default())
            .placeholder(placeholder, p.muted)
            .color(p.text)
            .pill_colors(p.blurple.alpha(0.3), Some(p.text))
            .w_full()
            .padding(sc(12.0))
            .spellcheck(crate::config::get().spellcheck)
            .spellcheck_skip(composing::spelling::skipped(&s.composing.draft().text))
            .on_edit(|s: &mut State| s.composing.draft_mut())
            .on_input_change(|s: &mut State, tx: &mut Tx| {
                s.sync_commands(tx);
                s.composer_edited();
            })
            .on_input_selection(|s: &mut State, tx: &mut Tx| s.sync_commands(tx))
            .on_input_paste(|s: &mut State, content, _| s.paste_attachments(content))
            .on_submit(|s: &mut State, tx: &mut Tx| s.send_draft(tx));
        // Grows with each wrapped or hard line, then scrolls with the caret kept in view. The
        // viewport's bounds include the field's padding.
        let composer = auto_grow(field, 1, budget.lines)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .min_h(sc(44.0))
            .max_h(budget.composer);
        let mut bar = row()
            .key("composer-bar")
            .w_full()
            .min_h(sc(44.0))
            .gap(sc(6.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.composer);
        if s.location.channel.is_some() && s.can_attach() {
            bar = bar.child(
                el().key("attach")
                    .role("button")
                    .label(tr("Attach files and more"))
                    .help(tr("Attach files and more (Ctrl+O uploads)"))
                    .has_popup(rune::HasPopup::Menu)
                    .focusable(true)
                    .keyboard_focus_only()
                    .size(sc(32.0), sc(32.0))
                    .ml(6.0)
                    .center()
                    .radius(sc(4.0))
                    .reacts(p.selected)
                    .child(rune::icon(&icons::PLUS, sc(20.0)).color(p.muted))
                    .on_press(|s: &mut State, tx: &mut Tx| s.open_menu_from("attach", s.attach_menu(), tx)),
            );
        }
        bar = bar.child(composer);
        if s.location.channel.is_some() {
            bar = bar.child(composer_tools(s, p));
        }
        if can_send {
            bar = bar.child(
                el().key("send")
                    .role("button")
                    .label(tr("Send"))
                    .focusable(true)
                    .keyboard_focus_only()
                    .h(sc(32.0))
                    .px(sc(14.0))
                    .mr(6.0)
                    .center()
                    .radius(sc(4.0))
                    .fill(p.blurple)
                    .reacts_deep(p.blurple_hover)
                    .child(text(tr("Send")).font(style(14.0, 600.0)).color(Color::WHITE))
                    .on_press(|s: &mut State, tx: &mut Tx| s.send_draft(tx)),
            );
        }
        bar
    }
}

/// The channel's header, its content and the message box.
fn chat_view(s: &State, p: &Pal, layout: ResponsiveLayout, pane: Pane) -> El {
    let Pane { friends, panel, alone, room, budget } = pane;
    let cur = s.current_channel();
    let title = cur.map(|c| c.title());
    let is_dm = cur.is_some_and(|c| c.is_dm());
    let is_forum = cur.is_some_and(Channel::is_forum);
    let read_only = s.is_read_only_channel();
    let thread_parent = cur
        .filter(|c| c.is_thread())
        .and_then(|c| c.parent_id.as_deref())
        .and_then(|id| s.channel(id));
    let narrow = s.is_narrow();
    let mut head = row()
        .w_full()
        .h(sc(48.0))
        .px(sc(16.0))
        .gap(sc(if narrow { 4.0 } else { 8.0 }))
        .center_y();
    let behind = s.location.panel.filter(|_| panel == Some(PanelPlace::Behind));
    if let Some(panel) = behind {
        let label = if panel == ChannelPanel::Pins { tr("Back to pinned messages") } else { tr("Back to search results") };
        head = head.child(icons::icon_button("panel-back", label, &icons::BACK, false, p, |s, tx| s.return_to_panel(tx)));
    } else if alone && cur.is_some() && thread_parent.is_none() {
        let label = if is_dm { tr("Direct Messages") } else { tr("Back to channels") };
        head = head.child(icons::icon_button("back-to-channels", label, &icons::BACK, false, p, |s, tx| s.show_navigation(tx)));
    }
    if let Some(parent) = thread_parent.filter(|_| behind.is_none()) {
        let parent_id = parent.id.clone();
        head = head.child(
            el().key("thread-back")
                .role("button")
                .label(tf!("Back to {title}", title = parent.title()))
                .focusable(true)
                .h(sc(30.0))
                .px(sc(8.0))
                .center()
                .radius(sc(4.0))
                .reacts(p.hover)
                .child(
                    text(if narrow { "‹".to_owned() } else { format!("‹ {}", parent.title()) })
                        .font(style(13.0, 600.0))
                        .color(p.link)
                        .max_lines(1)
                        .max_w(sc(240.0)),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&parent_id, tx)),
        );
    } else if title.is_some() && !is_dm {
        head = head.child(
            text(if is_forum { "▤" } else { "#" })
                .font(style(if is_forum { 18.0 } else { 24.0 }, 500.0))
                .color(p.muted),
        );
    }
    if let Some(layout) = friends {
        head = head.child(if layout.navigation {
            rune::icon(&icons::PEOPLE, sc(22.0)).color(p.muted)
        } else {
            icons::icon_button("back-to-dms", tr("Direct Messages"), &icons::BACK, false, p, |s, _| s.open_guild(DMS))
        });
    }
    head = head
        .child(
            text(title.clone().unwrap_or_else(|| if friends.is_some() { tr("Friends").into() } else { "runecord".into() }))
                .font(style(16.0, 700.0))
                .color(p.text)
                .max_lines(1)
                .shrink()
                .min_w(0.0),
        )
        .children(friends.filter(|f| f.tabs_in_header).map(|_| people::friends_page::tabs_view(s, p)))
        // The topic only where the name leaves room.
        .child(
            text(if narrow { String::new() } else { topic_line(cur) })
                .font(style(13.0, 400.0))
                .color(p.muted)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .max_lines(1),
        );
    if is_dm && let Some(channel) = cur {
        let channel_id = channel.id.clone();
        let active = s.voice_call.is_in(&channel_id);
        let call_available = s.voice_call.anyone_in(&channel_id);
        if s.session.worker.is_some() {
            let (action, glyph) = if active {
                (tr("Leave call"), &icons::HANG_UP)
            } else if call_available {
                (tr("Join call"), &icons::PHONE)
            } else {
                (tr("Call"), &icons::PHONE)
            };
            head = head.child(icons::icon_button("private-voice", action, glyph, active || call_available, p, move |s, _| {
                if active { s.disconnect_voice() } else { s.start_call(&channel_id) }
            }));
        }
    }
    if layout.members_available && friends.is_none() {
        let in_place = matches!(panel, Some(PanelPlace::Beside(_)));
        let on = crate::config::get().show_members && !in_place;
        head = head.child(icons::icon_button("members-toggle", tr("Toggle members"), &icons::PEOPLE, on, p, |s, _| s.toggle_members()));
    }
    if s.current_search_target().is_some() {
        let on = s.location.panel == Some(ChannelPanel::Search);
        head = head.child(icons::icon_button("search-open", tr("Search messages"), &icons::SEARCH, on, p, |s, tx| {
            s.toggle_panel(ChannelPanel::Search, State::open_search, tx)
        }));
    }
    if s.location.channel.is_some() {
        let on = s.location.panel == Some(ChannelPanel::Pins);
        head = head.child(icons::icon_button("pins-open", tr("Pinned messages"), &icons::PIN, on, p, |s, tx| {
            s.toggle_panel(ChannelPanel::Pins, State::open_pins, tx)
        }));
    }
    if cur.is_some_and(|channel| matches!(channel.kind, 0 | 5 | 15 | 16)) {
        let on = s.location.panel == Some(ChannelPanel::ArchivedThreads);
        head = head.child(icons::icon_button("archived-open", tr("Browse archived threads"), &icons::THREADS, on, p, |s, tx| {
            s.toggle_panel(ChannelPanel::ArchivedThreads, State::open_archived_threads, tx)
        }));
    }
    if let Some(c) = cur {
        let id = c.id.clone();
        head = head.child(icons::icon_button("channel-more", tr("More"), &icons::MORE, false, p, move |s, tx| {
            s.open_menu_from("channel-more", s.channel_menu(&id), tx)
        }));
    }
    if !s.session.online {
        head = head.child(
            row()
                .gap(sc(6.0))
                .center_y()
                .child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(p.muted))
                .child(text(tr("Offline")).font(style(13.0, 500.0)).color(p.muted)),
        );
    }

    let mut main = col()
        // The same place in the tree with and without the navigation beside it.
        .key("chat")
        .role("main")
        .label(title.clone().unwrap_or_else(|| tr("Friends").to_owned()))
        .grow(1.0)
        .shrink()
        .h_full()
        .fill(p.chat)
        .radius(sc(8.0))
        .min_w(0.0)
        .child(head)
        .child(divider(p.edge))
        .children(video::dock_view(s, p));
    main = if title.is_none() {
        main.child(match friends {
            Some(layout) => people::friends_page::page_view(s, p, layout),
            None => col()
                .w_full()
                .grow(1.0)
                .center()
                .gap(sc(8.0))
                .child(
                    text(tr("Pick a conversation"))
                        .font(style(24.0, 700.0))
                        .color(p.text)
                        .align(rune::Align::Center)
                        .max_w_full()
                        .wrap(),
                )
                .child(
                    text(tr("Choose a server and channel, or open a direct message."))
                        .font(style(16.0, 400.0))
                        .color(p.muted)
                        .align(rune::Align::Center)
                        .max_w_full()
                        .wrap(),
                ),
        })
    } else if let Some(c) = s.age_gate() {
        main.child(servers::access::age_view(c, p))
    } else if is_forum {
        main.child(forum_view(s, p, room))
    } else {
        main.child(messages_view(s, p))
    };
    let mut footer = col()
        .w_full()
        .px(sc(16.0))
        .gap(sc(8.0))
        .children(admin::moderation::selection_bar(s, p))
        .children(pane_alerts(s, p));
    let bar = composer_bar(s, p, budget);
    let mut extras = budget.extras;
    if let Some(t) = s.reply_target().filter(|_| friends.is_none()) {
        extras = (extras - sc(40.0)).max(sc(EXTRAS_MIN));
        footer = footer.child(
            row()
                .w_full()
                .h(sc(32.0))
                .px(sc(12.0))
                .gap(sc(8.0))
                .center_y()
                .radius(sc(6.0))
                .fill(p.hover)
                .child(
                    text(tf!("Replying to {display}", display = t.author.display()))
                        .font(style(13.0, 500.0))
                        .color(p.muted)
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .max_lines(1),
                )
                .child(composing::ping_toggle(s, p))
                .child(
                    el().key("reply-cancel")
                        .role("button")
                        .label(tr("Cancel reply"))
                        .focusable(true)
                        .keyboard_focus_only()
                        .h(sc(24.0))
                        .px(sc(6.0))
                        .center()
                        .radius(sc(4.0))
                        .reacts(p.selected)
                        .child(text("✕").font(style(13.0, 600.0)).color(p.muted))
                        .on_press(|s: &mut State| {
                            s.composing.take_reply();
                        }),
                ),
        );
    }
    let files = (!is_forum && !read_only).then(|| composer_attachments(s, p)).flatten();
    let picker = if s.composing.emoji_picker.as_ref().is_some_and(|e| e.message.is_none()) {
        Some(composing::emoji::picker_view(s, p))
    } else {
        content::sticker_picker_view(s, p).or_else(|| composing::gifs::picker_view(s, p))
    };
    // A picker owns the search surface until dismissed. Don't compete with draft hints.
    let files_h = if files.is_some() {
        let row = sc(50.0);
        (s.composing.attachments().len() as f32 * row).min((extras * 0.4).max(row))
    } else {
        0.0
    };
    let rest = if files.is_some() { (extras - files_h - sc(8.0)).max(sc(EXTRAS_MIN)) } else { extras };
    let above = picker.map(|panel| {
        let tabs = row()
            .role("tablist")
            .focus_group()
            .focus_group_axis(rune::FocusGroupAxis::Horizontal)
            .w_full().gap(sc(4.0)).padding(sc(6.0)).fill(p.panel)
            .children([
                ("picker-gifs", tr("GIFs"), s.composing.gifs.is_some()),
                ("picker-stickers", tr("Stickers"), s.sticker_picker_open()),
                ("picker-emoji", tr("Emoji"), s.composing.emoji_picker.is_some()),
            ].into_iter().map(|(key, label, active)| {
                el().key(key).role("tab").label(label).focusable(true).focus_selected(active).a11y_selected(active)
                    .h(sc(28.0)).px(sc(8.0)).center().radius(sc(4.0))
                    .chosen(active, p)
                    .child(text(label).font(style(13.0, 600.0)).color(if active { p.text } else { p.muted }))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if active { return; }
                        match key {
                            "picker-gifs" => s.toggle_gif_picker_from(PickerOrigin::Gifs, tx),
                            "picker-stickers" => s.toggle_sticker_picker_from(PickerOrigin::Stickers, tx),
                            _ => s.show_emoji_picker_from(None, PickerOrigin::Emoji, tx),
                        }
                    })
            }));
        row().w_full().justify_end().child(
            col().key("composer-picker").w_full().max_w(sc(440.0)).max_h(rest)
                .radius(sc(8.0)).fill(p.panel).scroll(ScrollSpec::default())
                .child(tabs).child(panel).slim_bar(p),
        )
    }).or_else(|| composing::hints_view(s, p, rest))
        .or_else(|| slash::popup_view(s, p, rest));
    if let Some(files) = files {
        let files_h = if above.is_none() { extras } else { files_h };
        footer = footer.child(
            el().key("upload-files").w_full().max_h(files_h).scroll(ScrollSpec::default()).child(files).slim_bar(p),
        );
    }
    footer = footer.children(above);
    let drag = drag_note(s, p);
    if friends.is_none() {
        let bar = media::recording_view(s, p).unwrap_or(bar);
        footer = footer.child(match &drag {
            Some((_, color)) if !is_forum => bar.border(2.0, *color),
            _ => bar,
        });
    }
    // Feedback for files dragged over the window sits in the box and the line under it, not
    // over the messages.
    if let Some((note, _)) = drag {
        footer = footer.child(note);
    } else if !is_forum && !read_only && friends.is_none() {
        footer = footer.child(
            el().h(sc(20.0)).px(sc(4.0)).center_y().child(
                text(s.command_status().unwrap_or_else(|| s.typing_line()))
                    .font(style(12.0, 600.0))
                    .color(p.muted),
            ),
        );
    }
    main.child(footer)
}

/// What dropping the files dragged over the window does, and its colour.
fn drag_note(s: &State, p: &Pal) -> Option<(El, Color)> {
    let (line, color) = match s.composing.file_drag? {
        composing::FileDrag::Accepted { files: 0 } => (tr("Drop to attach files").to_owned(), p.link),
        composing::FileDrag::Accepted { files: 1 } => (tr("Drop to attach 1 file").to_owned(), p.link),
        composing::FileDrag::Accepted { files } => (tf!("Drop to attach {files} files", files = files), p.link),
        composing::FileDrag::Rejected => (tr("You can't attach files here.").to_owned(), p.danger),
    };
    let note = el().key("drop-feedback").role("status").h(sc(20.0)).px(sc(4.0)).center_y().child(
        text(line).font(style(12.0, 600.0)).color(color).max_lines(1),
    );
    Some((note, color))
}

/// `height` is the window's.
fn main_view(s: &State, dark: bool, layout: ResponsiveLayout, height: f32) -> El {
    let p = pal(crate::config::get().theme, dark);
    let width = s.admin.width.get();
    let navigation = (layout.rail_width + layout.sidebar_width) / sc(1.0);
    let friends = (s.location.guild.as_deref() == Some(FRIENDS)).then(|| people::friends_page::friends_layout(width, navigation));
    let calling = s.call_shown();
    let place = s.panel_place();
    let alone = s.navigation_hidden();
    // With room for one of the two, the navigation has the window until something is open.
    let only = s.is_single_pane() && !alone;
    let sidebar_width = if only { sc(width) - layout.rail_width } else { layout.sidebar_width };
    let left = (!alone).then(|| {
        col()
            .key("nav-column")
            .w(layout.rail_width + sidebar_width)
            .h_full()
            .child(
                row()
                    .w_full()
                    .grow(1.0)
                    .shrink()
                    .min_h(0.0)
                    .child(rail_view(s, &p, layout.rail_width))
                    .child(sidebar_view(s, &p, sidebar_width)),
            )
            .children(only.then(|| col().w_full().px(sc(8.0)).gap(sc(8.0)).children(pane_alerts(s, &p))))
            .child(el().w_full().px(sc(8.0)).pt(sc(4.0)).pb(sc(8.0)).child(navigation::sidebar::account_panel(s, &p)))
    });
    // An open panel takes the members' place. A call has neither: who is in it matters there.
    let panel = s.location.panel.filter(|_| !calling);
    let aside = match (panel, place) {
        (Some(panel), Some(PanelPlace::Beside(width))) => Some((panel_view(s, panel, &p).w(sc(width)), width)),
        (Some(_), Some(PanelPlace::Cover)) => None,
        _ if layout.members_visible && !calling => members_view(s, &p, sc(resize::MEMBERS_WIDTH)).map(|view| (view, resize::MEMBERS_WIDTH)),
        _ => None,
    };
    let main = match panel {
        _ if only => None,
        _ if calling => Some(video::call_view(s, &p)),
        Some(panel) if place == Some(PanelPlace::Cover) => Some(col()
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .children(video::dock_view(s, &p))
            .child(panel_view(s, panel, &p).h(0.0).grow(1.0).min_h(0.0))
            .child(col().w_full().px(sc(16.0)).gap(sc(8.0)).children(pane_alerts(s, &p)).children(drag_note(s, &p).map(|(note, _)| note)))),
        _ => {
            let beside = aside.as_ref().map_or(0.0, |a| a.1) + if alone { 0.0 } else { navigation };
            let budget = footer_budget(height - sc(TOP_BAR) - video::dock_height(s), body_style().line_px());
            Some(chat_view(s, &p, layout, Pane { friends, panel: place, alone, room: width - beside, budget }))
        }
    };
    let mut body = row()
        .key("app-body")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .children(left)
        .children((!s.is_single_pane()).then(|| s.sidebar_divider(&p, layout)))
        .children(main);
    if let Some((aside, _)) = aside {
        body = body.child(divider_v(p.edge)).child(aside);
    }
    col()
        .key("app-root")
        // Channels, panels and lists change at once; only what lies over the window moves.
        .instant_changes()
        .w_full()
        .h_full()
        .fill(p.rail)
        // Files dragged in from a file manager. A drag where nothing can be attached is stopped
        // here, to say so.
        .on_drop_files(|s: &mut State, files, _| {
            s.composing.file_drag = None;
            s.add_attachment_paths(files.to_vec());
        })
        .accepts_drag(|s: &State, _| s.can_attach())
        .on_drop_hover(|s: &mut State, over, tx: &mut Tx| {
            let files = tx.drag_paths().map_or(0, <[_]>::len);
            s.composing.file_drag = over.then_some(composing::FileDrag::Accepted { files });
        })
        .on_drop_rejected(|s: &mut State, _, _| s.composing.file_drag = None)
        .on_drop_rejected_hover(|s: &mut State, over, _| {
            s.composing.file_drag = over.then_some(composing::FileDrag::Rejected);
        })
        .child(top_bar(s, &p))
        .child(body)
}

/// How tall the window's own title bar is, before scale.
const TOP_BAR: f32 = 32.0;

/// The window's own title bar: visit history and where you are.
fn top_bar(s: &State, p: &Pal) -> El {
    let here = s.current_channel().map(|c| c.title());
    let place = match s.location.guild.as_deref() {
        Some(FRIENDS) => tr("Friends").to_owned(),
        Some(DMS) | None => tr("Direct Messages").to_owned(),
        Some(id) => s.guilds.get(id).map(|g| g.name.clone()).unwrap_or_default(),
    };
    let title = match here {
        Some(c) if !place.is_empty() => format!("{place} · {c}"),
        Some(c) => c,
        None => place,
    };
    let arrow = |key: &str, label: &str, glyph: &str, forward: bool| {
        el().key(key.to_owned())
            .role("button")
            .label(label.to_owned())
            .help(label.to_owned())
            .focusable(true)
            .size(sc(24.0), sc(24.0))
            .center()
            .radius(control_radius())
            .reacts(p.selected)
            .child(text(glyph.to_owned()).font(style(16.0, 600.0)).color(p.muted))
            .on_press(move |s: &mut State, tx: &mut Tx| s.travel(forward, tx))
    };
    row()
        .key("top-bar")
        .w_full()
        .h(sc(TOP_BAR))
        .px(sc(8.0))
        .gap(sc(2.0))
        .center_y()
        .child(arrow("nav-back", tr("Go back"), "‹", false))
        .child(arrow("nav-forward", tr("Go forward"), "›", true))
        .child(
            text(title)
                .font(style(13.0, 600.0))
                .color(p.text)
                .max_lines(1)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .align(rune::Align::Center),
        )
        // Balances the arrows so the title sits centred.
        .child(el().w(sc(24.0)))
        .child(inbox::button(s, p))
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = theme::is_dark(crate::config::get().theme, cx.system_dark());
    let cfg = crate::config::get();
    let [width, height] = cx
        .layout_size("app-root")
        .unwrap_or([1040.0, 700.0]);
    note_width(width);
    let scale = fit_scale(cfg.scale);
    access::prepare(s, cx, dark);
    s.admin.width.set(width / scale);
    s.settings.dark.set(dark);
    s.note_window_height(height / scale);
    if s.call_seen()
        && let Some([w, h]) = cx.layout_size("call-stage")
    {
        s.note_call_room([w / scale, h / scale]);
    }
    let layout = s.desktop_layout(width, &cfg);
    let base = match s.location.screen {
        Screen::Login => login_view(s, dark),
        Screen::Main => main_view(s, dark, layout, height),
    };
    let p = pal(cfg.theme, dark);
    // Always inside the same frame, so that opening the first overlay leaves the window under it
    // as it is, and the last one to close still has a place to fade out in.
    let mut overlays = Vec::new();
    // Under the rest: what its controls open has to show over it.
    overlays.extend(video::full_view(s, &p));
    if s.location.screen == Screen::Main && s.people.profile().is_some() {
        overlays.push(profile_view(s, dark, [width, height]));
    }
    if s.location.screen == Screen::Main && s.palette.inbox.is_some() {
        overlays.push(inbox::view(s, &p, [width, height]));
    }
    overlays.extend(s.overlays.pages.last().map(|page| dialog::page_view(s, page, &p, width)));
    overlays.extend(media::viewer_view(s, &p, [width, height]));
    overlays.extend(s.overlays.dialog.as_ref().map(|d| dialog::dialog_view(d, &p, height)));
    if s.location.screen == Screen::Main && s.palette.shortcuts_open {
        overlays.push(shortcuts::help_view(dark, height));
    } else if s.location.screen == Screen::Main && s.palette.switcher.is_some() {
        overlays.push(shortcuts::palette::view(s, dark, height));
    }
    let uncovered = s.location.screen == Screen::Main && overlays.is_empty() && s.overlays.menu.is_none();
    overlays.extend(calls::ring_view(s, &p));
    overlays.extend(s.overlays.menu.as_ref().map(|menu| menu::view(menu, &p)));
    overlays.extend(s.overlays.toast.as_ref().map(|(message, _)| rest::toast_view(message, &p)));
    // Also with nothing over it: what has the keyboard is found again by its place in the tree.
    let mut root = el().key("window").w_full().h_full().child(base).children(overlays);
    if uncovered {
        // Files pasted while no text field has focus: only the outermost element hears of those.
        root = root.on_paste_content(|s: &mut State, content, _| {
            s.paste_attachments(content);
        });
    }
    // Hover can still point at the previous button during a panel transition. Use the
    // actual press and the visible viewport, not the scrolled content behind the draft.
    let picker = s.picker_targets().map(|(key, toggles)| {
        let toggles: Vec<_> = toggles.iter().filter_map(|t| cx.window_layout(t)).collect();
        (key, toggles)
    });
    let root = if let Some((key, toggles)) = picker {
        let panel = cx.window_layout(key);
        root.on_any_press(move |s: &mut State, _, pt, _| {
            let inside = |&[x, y, w, h]: &[f32; 4]| {
                (x..x + w).contains(&pt.window_x) && (y..y + h).contains(&pt.window_y)
            };
            if !panel.as_ref().is_some_and(inside) && !toggles.iter().any(inside) {
                s.hide_picker();
            }
        })
    } else {
        root
    };
    root.on_window_focus(|s: &mut State, on, _| s.window_focus(on))
}
