use super::*;

impl State {
    pub fn close_panel(&mut self) {
        self.location.panel = None;
        self.search.cancel();
    }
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
/// Windows below this width, before scale, show a page with its own way back instead of the navigation.
pub(super) const SINGLE_PANE: f32 = 544.0;

impl State {
    pub(super) fn is_narrow(&self) -> bool {
        self.admin.width.get() < NARROW
    }

    pub(super) fn is_single_pane(&self) -> bool {
        self.admin.width.get() < SINGLE_PANE
    }
}

pub(super) fn responsive_layout(width: f32, cfg: &Config) -> ResponsiveLayout {
    let scale = cfg.scale;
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

fn main_view(s: &State, dark: bool, layout: ResponsiveLayout) -> El {
    let p = pal(crate::config::get().theme, dark);
    let cur = s.current_channel();
    let title = cur.map(|c| c.title());
    let is_dm = cur.is_some_and(|c| c.is_dm());
    let is_forum = cur.is_some_and(Channel::is_forum);
    let is_thread = cur.is_some_and(Channel::is_thread);
    let read_only = s.is_read_only_channel();
    let thread_parent = cur
        .filter(|c| c.is_thread())
        .and_then(|c| c.parent_id.as_deref())
        .and_then(|id| s.channel(id));
    let narrow = s.is_narrow();
    let scale = crate::config::get().scale;
    let friends = (s.location.guild.as_deref() == Some(FRIENDS))
        .then(|| people::friends_page::friends_layout(s.admin.width.get(), (layout.rail_width + layout.sidebar_width) / scale));
    let mut head = row()
        .w_full()
        .h(sc(48.0))
        .px(sc(16.0))
        .gap(sc(if narrow { 4.0 } else { 8.0 }))
        .center_y();
    if let Some(parent) = thread_parent {
        let parent_id = parent.id.clone();
        head = head.child(
            el().key("thread-back")
                .role("button")
                .label(tf!("Back to {title}", title = parent.title()))
                .h(sc(30.0))
                .px(sc(8.0))
                .center()
                .radius(sc(4.0))
                .hover(p.hover)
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
            icons::icon_button("back-to-dms", tr("Direct Messages"), &icons::BACK, false, &p, |s, tx| s.visit_guild(DMS, tx))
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
        .children(friends.filter(|f| f.tabs_in_header).map(|_| people::friends_page::tabs_view(s, &p)))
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
            head = head.child(icons::icon_button("private-voice", action, glyph, active || call_available, &p, move |s, _| {
                if active { s.disconnect_voice() } else { s.start_call(&channel_id) }
            }));
        }
    }
    if layout.members_available && friends.is_none() {
        let on = crate::config::get().show_members;
        head = head.child(icons::icon_button("members-toggle", tr("Toggle members"), &icons::PEOPLE, on, &p, |s, _| {
            tweak(s, |c| c.show_members = !c.show_members)
        }));
    }
    if s.current_search_target().is_some() {
        let on = s.location.panel == Some(ChannelPanel::Search);
        head = head.child(icons::icon_button("search-open", tr("Search messages"), &icons::SEARCH, on, &p, |s, tx| s.open_search(tx)));
    }
    if s.location.channel.is_some() {
        let on = s.location.panel == Some(ChannelPanel::Pins);
        head = head.child(icons::icon_button("pins-open", tr("Pinned messages"), &icons::PIN, on, &p, |s, tx| s.open_pins(tx)));
    }
    if cur.is_some_and(|channel| matches!(channel.kind, 0 | 5 | 15 | 16)) {
        let on = s.location.panel == Some(ChannelPanel::ArchivedThreads);
        head = head.child(icons::icon_button("archived-open", tr("Browse archived threads"), &icons::THREADS, on, &p, |s, tx| s.open_archived_threads(tx)));
    }
    if let Some(c) = cur {
        let id = c.id.clone();
        head = head.child(icons::icon_button("channel-more", tr("More"), &icons::MORE, false, &p, move |s, tx| {
            let at = tx.press_point().map_or(rune::PointerPress { x: 700.0, y: 40.0 }, |p| p.window());
            s.open_menu(at, s.channel_menu(&id))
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
        .grow(1.0)
        .shrink()
        .h_full()
        .fill(p.chat)
        .radius(sc(8.0))
        .min_w(0.0)
        .child(head)
        .child(divider(p.edge))
        .children(video::dock_view(s, &p));
    main = match s.location.panel {
        Some(ChannelPanel::Search) => main.child(search_panel(s, &p)),
        Some(ChannelPanel::Pins) => main.child(pins_panel(s, &p)),
        Some(ChannelPanel::ArchivedThreads) => main.child(archived_threads_panel(s, &p)),
        None if title.is_none() => main.child(match friends {
            Some(layout) => people::friends_page::page_view(s, &p, layout),
            None => col()
                .w_full()
                .grow(1.0)
                .center()
                .gap(sc(8.0))
                .child(
                    text(tr("Pick a conversation"))
                        .font(style(24.0, 700.0))
                        .color(p.text),
                )
                .child(
                    text(tr("Choose a server and channel, or open a direct message."))
                        .font(style(16.0, 400.0))
                        .color(p.muted)
                        .align(rune::Align::Center)
                        .max_w_full()
                        .wrap(),
                ),
        }),
        None if s.age_gate().is_some() => main.children(s.age_gate().map(|c| servers::access::age_view(c, &p))),
        None if is_forum => main.child(forum_view(s, &p)),
        None => main.child(messages_view(s, &p)),
    };
    let mut footer = col().w_full().px(sc(16.0)).gap(sc(8.0)).children(admin::moderation::selection_bar(s, &p));
    if let Some(banner) = notification_banner(s, &p) {
        footer = footer.child(banner);
    }
    footer = footer.children(notice_view(s, &p));
    let can_send = s.can_send() && !read_only;
    let placeholder = match (&title, is_dm) {
        _ if s.slow_left() > 0 => tf!("Slowmode: wait {slow_left}", slow_left = servers::access::span(s.slow_left())),
        // The channel's name would wrap.
        (Some(_), _) if narrow => tr("Message").into(),
        (Some(t), true) => tf!("Message @{t}", t = t),
        (Some(t), false) => tf!("Message #{t}", t = t),
        _ => tr("Select a channel to chat").into(),
    };
    let bar = if is_forum {
        row()
            .w_full()
            .min_h(sc(40.0))
            .py(sc(8.0))
            .px(sc(12.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.composer)
            .child(
                text(tr("Choose a post to read its conversation."))
                    .font(style(13.0, 500.0))
                    .color(p.muted)
                    .w_full()
                    .wrap(),
            )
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
                dialog::button("read-rules", tr("Read the rules"), dialog::Tone::Primary, &p, move |s, _| s.open_rules(&g))
            }))
    } else {
        let text_style = body_style();
        let line = text_style.line_px();
        let field = text_input(s.composing.draft(), text_style)
            .key("composer")
            .label(tr("Message"))
            .placeholder(placeholder, p.muted)
            .color(p.text)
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
        let composer = auto_grow(field, 1, COMPOSER_MAX_LINES)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .min_h(sc(44.0))
            .max_h(COMPOSER_MAX_LINES as f32 * line + sc(24.0));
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
                    .size(sc(32.0), sc(32.0))
                    .ml(6.0)
                    .center()
                    .radius(sc(4.0))
                    .hover(p.hover)
                    .child(rune::icon(&icons::PLUS, sc(20.0)).color(p.muted))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        let at = tx.press_point().map_or(rune::PointerPress { x: 320.0, y: 560.0 }, |p| p.window());
                        s.open_menu(at, s.attach_menu())
                    }),
            );
        }
        bar = bar.child(composer);
        if s.location.channel.is_some() {
            bar = bar.child(composer_tools(s, &p));
        }
        if can_send {
            bar = bar.child(
                el().key("send")
                    .role("button")
                    .label(tr("Send"))
                    .h(sc(32.0))
                    .px(sc(14.0))
                    .mr(6.0)
                    .center()
                    .radius(sc(4.0))
                    .fill(p.blurple)
                    .hover(p.blurple_hover)
                    .child(text(tr("Send")).font(style(14.0, 600.0)).color(Color::WHITE))
                    .on_press(|s: &mut State, tx: &mut Tx| s.send_draft(tx)),
            );
        }
        bar
    };
    if let Some(t) = s.reply_target().filter(|_| friends.is_none()) {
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
                        .grow(1.0),
                )
                .child(composing::ping_toggle(s, &p))
                .child(
                    el().key("reply-cancel")
                        .role("button")
                        .label(tr("Cancel reply"))
                        .h(sc(24.0))
                        .px(sc(6.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.selected)
                        .child(text("✕").font(style(13.0, 600.0)).color(p.muted))
                        .on_press(|s: &mut State| {
                            s.composing.take_reply();
                        }),
                ),
        );
    }
    if !is_forum
        && !read_only
        && let Some(files) = composer_attachments(s, &p)
    {
        footer = footer.child(files);
    }
    if s.composing.emoji_picker.as_ref().is_some_and(|picker| picker.message.is_none()) {
        footer = footer.child(
            composing::emoji::picker_view(s, &p),
        );
    }
    if let Some(picker) = content::sticker_picker_view(s, &p) {
        footer = footer.child(picker);
    }
    if let Some(picker) = composing::gifs::picker_view(s, &p) {
        footer = footer.child(picker);
    }
    if let Some(hints) = composing::hints_view(s, &p) {
        footer = footer.child(hints);
    }
    if let Some(popup) = slash::popup_view(s, &p) {
        footer = footer.child(popup);
    }
    let bar = media::recording_view(s, &p).unwrap_or(bar);
    if friends.is_none() {
        footer = footer.child(bar);
    }
    if !is_forum && !read_only && friends.is_none() {
        footer = footer.child(
            el().h(sc(20.0)).px(sc(4.0)).center_y().child(
                text(s.command_status().unwrap_or_else(|| s.typing_line()))
                    .font(style(12.0, 600.0))
                    .color(p.muted),
            ),
        );
    }
    if s.location.panel.is_none() {
        main = main.child(footer);
    }

    // A narrow window gives the call and the friends page all its room; their back buttons return here.
    let beside = if s.call_shown() { !s.is_single_pane() } else { friends.is_none_or(|f| f.navigation) };
    let left = col()
        .key("nav-column")
        .w(layout.rail_width + layout.sidebar_width)
        .h_full()
        .child(
            row()
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .child(rail_view(s, &p, layout.rail_width))
                .child(sidebar_view(s, &p, layout.sidebar_width)),
        )
        .child(el().w_full().px(sc(8.0)).pt(sc(4.0)).pb(sc(8.0)).child(navigation::sidebar::account_panel(s, &p)));
    let mut body = row()
        .key("app-body")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .children(beside.then_some(left))
        .children(beside.then(|| s.sidebar_divider(&p, layout)))
        .child(if s.call_shown() { video::call_view(s, &p) } else { main });
    // Who is in the call matters there, not who is in the channel behind it.
    if layout.members_visible
        && !s.call_shown()
        && let Some(members) = members_view(s, &p, sc(resize::MEMBERS_WIDTH))
    {
        body = body.child(divider_v(p.edge)).child(members);
    }
    col()
        .key("app-root")
        .w_full()
        .h_full()
        .fill(p.rail)
        // Files dragged in from a file manager, or pasted while no text field has focus.
        .on_drop_files(|s: &mut State, files, _| {
            if s.can_attach() {
                s.add_attachment_paths(files.to_vec());
            }
        })
        .on_paste_content(|s: &mut State, content, _| {
            s.paste_attachments(content);
        })
        .child(top_bar(s, &p))
        .child(body)
}

/// What went wrong last, until it is dismissed.
pub(super) fn notice_view(s: &State, p: &Pal) -> Option<El> {
    let n = s.overlays.notice.as_ref()?;
    Some(
        el().key("notice")
            .role("button")
            .label(tr("Dismiss"))
            .w_full()
            .padding(sc(12.0))
            .radius(sc(4.0))
            .fill(p.danger.alpha(0.14))
            .hover(p.danger.alpha(0.22))
            .child(
                text(tf!("{n}  (click to dismiss)", n = n))
                    .font(style(14.0, 500.0))
                    .color(p.danger)
                    .w_full()
                    .wrap(),
            )
            .on_press(|s: &mut State| s.overlays.notice = None),
    )
}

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
            .hover(p.hover)
            .child(text(glyph.to_owned()).font(style(16.0, 600.0)).color(p.muted))
            .on_press(move |s: &mut State, tx: &mut Tx| s.travel(forward, tx))
    };
    row()
        .key("top-bar")
        .w_full()
        .h(sc(32.0))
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
        .child(el().w(sc(48.0)))
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = theme::is_dark(crate::config::get().theme, cx.system_dark());
    let cfg = crate::config::get();
    let [width, height] = cx
        .layout_size("app-root")
        .unwrap_or([1040.0, 700.0]);
    s.content.hold_still(cx.system_reduced_motion());
    s.admin.width.set(width / cfg.scale);
    s.note_window_height(height / cfg.scale);
    if s.call_seen()
        && let Some([w, h]) = cx.layout_size("call-stage")
    {
        s.note_call_room([w / cfg.scale, h / cfg.scale]);
    }
    let layout = s.desktop_layout(width, &cfg);
    let base = match s.location.screen {
        Screen::Login => login_view(s, dark),
        Screen::Main => main_view(s, dark, layout),
        Screen::Settings => settings_view(s, dark),
    };
    let p = pal(cfg.theme, dark);
    let mut overlays = Vec::new();
    // Under the rest: what its controls open has to show over it.
    overlays.extend(video::full_view(s, &p));
    if s.location.screen == Screen::Main && s.people.profile().is_some() {
        overlays.push(profile_view(s, dark, [width, height]));
    }
    overlays.extend(s.overlays.pages.last().map(|page| dialog::page_view(s, page, &p, width)));
    overlays.extend(media::viewer_view(s, &p, [width, height]));
    overlays.extend(s.overlays.dialog.as_ref().map(|d| dialog::dialog_view(d, &p, height)));
    if s.location.screen == Screen::Main && s.palette.shortcuts_open {
        overlays.push(shortcuts::help_view(dark, height));
    } else if s.location.screen == Screen::Main && s.palette.switcher.is_some() {
        overlays.push(shortcuts::palette::view(s, dark, height));
    }
    overlays.extend(calls::ring_view(s, &p));
    overlays.extend(s.overlays.menu.as_ref().map(|menu| menu::view(menu, &p)));
    overlays.extend(s.overlays.toast.as_ref().map(|(message, _)| rest::toast_view(message, &p)));
    let root = if overlays.is_empty() {
        base
    } else {
        el().w_full().h_full().child(base).children(overlays)
    };
    root.on_window_focus(|s: &mut State, on, _| s.window_focus(on))
}
