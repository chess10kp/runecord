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

impl State {
    pub(super) fn is_narrow(&self) -> bool {
        self.admin.width.get() < NARROW
    }

    // On phone-sized windows even the compact rail and sidebar leave less than a
    // search field and three tabs. Give the picker the chat width until dismissal.
    pub(super) fn picker_needs_full_width(&self) -> bool {
        self.admin.width.get() < 544.0
            && (self.composing.emoji_picker.is_some() || self.composer_picker_open())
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

/// The column under the messages: moderation selection, notification banner and notice.
fn footer_column(s: &State, p: &Pal) -> El {
    let mut footer = col().w_full().px(sc(16.0)).gap(sc(8.0)).children(admin::moderation::selection_bar(s, p));
    if let Some(banner) = notification_banner(s, p) {
        footer = footer.child(banner);
    }
    if let Some(n) = &s.overlays.notice {
        footer = footer.child(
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
        );
    }
    footer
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
                dialog::button("read-rules", tr("Read the rules"), dialog::Tone::Primary, p, move |s, _| s.open_rules(&g))
            }))
    } else {
        let text_style = body_style();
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
            bar = bar.child(composer_tools(s, p));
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
    }
}

fn main_view(s: &State, dark: bool, layout: ResponsiveLayout, height: f32) -> El {
    let budget = footer_budget(height, body_style().line_px());
    let p = pal(crate::config::get().theme, dark);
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
    head = head
        .child(
            text(title.clone().unwrap_or_else(|| "runecord".into()))
                .font(style(16.0, 700.0))
                .color(p.text)
                .max_lines(1)
                .shrink()
                .min_w(0.0),
        )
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
            let action = if active { tr("Leave call") } else if call_available { tr("Join call") } else { tr("Call") };
            head = head.child(
                el().key("private-voice")
                    .role("button")
                    .label(action)
                    .h(sc(28.0))
                    .px(sc(10.0))
                    .center()
                    .radius(sc(4.0))
                    .fill(if active {
                        p.selected
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(p.hover)
                    .child(
                        text(action)
                            .font(style(13.0, 600.0))
                            .color(if active { p.link } else { p.muted }),
                    )
                    .on_press(move |s: &mut State| if active { s.disconnect_voice() } else { s.start_call(&channel_id) }),
            );
        }
    }
    if layout.members_available && s.location.guild.as_deref() != Some(FRIENDS) {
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
        .child(head)
        .child(divider(p.edge));
    main = match s.location.panel {
        Some(ChannelPanel::Search) => main.child(search_panel(s, &p)),
        Some(ChannelPanel::Pins) => main.child(pins_panel(s, &p)),
        Some(ChannelPanel::ArchivedThreads) => main.child(archived_threads_panel(s, &p)),
        None if title.is_none() => main.child(
            col()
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
        ),
        None if s.age_gate().is_some() => main.children(s.age_gate().map(|c| servers::access::age_view(c, &p))),
        None if is_forum => main.child(forum_view(s, &p)),
        None => main.child(messages_view(s, &p)),
    };
    let mut footer = footer_column(s, &p);
    let bar = composer_bar(s, &p, budget);
    let mut extras = budget.extras;
    if let Some(t) = s.reply_target() {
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
    let files = (!is_forum && !read_only).then(|| composer_attachments(s, &p)).flatten();
    let picker = if s.composing.emoji_picker.as_ref().is_some_and(|e| e.message.is_none()) {
        Some(composing::emoji::picker_view(s, &p))
    } else {
        content::sticker_picker_view(s, &p).or_else(|| composing::gifs::picker_view(s, &p))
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
                el().key(key).role("tab").label(label).focusable(true).focus_selected(active)
                    .h(sc(28.0)).px(sc(8.0)).center().radius(sc(4.0))
                    .fill(if active { p.selected } else { Color::TRANSPARENT }).hover(p.hover)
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
                .child(tabs).child(panel),
        )
    }).or_else(|| composing::hints_view(s, &p, rest))
        .or_else(|| slash::popup_view(s, &p, rest));
    if let Some(files) = files {
        let files_h = if above.is_none() { extras } else { files_h };
        footer = footer.child(
            el().key("upload-files").w_full().max_h(files_h).scroll(ScrollSpec::default()).child(files),
        );
    }
    footer = footer.children(above);
    let mut bar = media::recording_view(s, &p).unwrap_or(bar);
    // Feedback for files dragged over the window sits in the box and the line under it, not
    // over the messages.
    let drag = s.composing.file_drag.map(|drag| match drag {
        composing::FileDrag::Accepted { files: 0 } => (tr("Drop to attach files").to_owned(), p.link),
        composing::FileDrag::Accepted { files: 1 } => (tr("Drop to attach 1 file").to_owned(), p.link),
        composing::FileDrag::Accepted { files } => (tf!("Drop to attach {files} files", files = files), p.link),
        composing::FileDrag::Rejected => (tr("You can't attach files here.").to_owned(), p.danger),
    });
    if let Some((_, color)) = &drag {
        bar = bar.border(2.0, *color);
    }
    footer = footer.child(bar);
    if let Some((line, color)) = drag {
        let note = el().key("drop-feedback").role("status").h(sc(20.0)).px(sc(4.0)).center_y().child(
            text(line).font(style(12.0, 600.0)).color(color).max_lines(1),
        );
        if s.location.panel.is_some() {
            main = main.child(note);
        } else {
            footer = footer.child(note);
        }
    } else if !is_forum && !read_only {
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

    let mut root = row()
        .key("app-root")
        .w_full()
        .h_full()
        .fill(p.chat)
        // Files dragged in from a file manager, or pasted while no text field has focus. A drag
        // where nothing can be attached is stopped here, to say so.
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
        .on_paste_content(|s: &mut State, content, _| {
            s.paste_attachments(content);
        });
    if !s.picker_needs_full_width() {
        root = root.child(rail_view(s, &p, layout.rail_width))
            .child(sidebar_view(s, &p, layout.sidebar_width))
            .child(divider_v(p.edge));
    }
    root = root.child(if s.call_shown() { video::call_view(s, &p) } else { main });
    if layout.members_visible
        && let Some(members) = members_view(s, &p, sc(240.0))
    {
        root = root.child(divider_v(p.edge)).child(members);
    }
    root
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = theme::is_dark(crate::config::get().theme, cx.system_dark());
    let cfg = crate::config::get();
    let [width, height] = cx
        .layout_size("app-root")
        .unwrap_or([1040.0, 700.0]);
    s.content.hold_still(cx.system_reduced_motion());
    s.admin.width.set(width / cfg.scale);
    let layout = responsive_layout(width, &cfg);
    let base = match s.location.screen {
        Screen::Login => login_view(s, dark),
        Screen::Main => main_view(s, dark, layout, height),
        Screen::Settings => settings_view(s, dark),
    };
    let p = pal(cfg.theme, dark);
    let mut overlays = Vec::new();
    if s.location.screen == Screen::Main && s.people.profile().is_some() {
        overlays.push(profile_view(s, dark, height));
    }
    overlays.extend(s.overlays.pages.last().map(|page| dialog::page_view(s, page, &p, width)));
    overlays.extend(media::viewer_view(s, &p, [width, height]));
    overlays.extend(s.overlays.dialog.as_ref().map(|d| dialog::dialog_view(d, &p, height)));
    if s.location.screen == Screen::Main && s.palette.shortcuts_open {
        overlays.push(shortcuts::help_view(dark, height));
    } else if s.location.screen == Screen::Main && s.palette.switcher.is_some() {
        overlays.push(shortcuts::palette::view(s, dark, height));
    }
    overlays.extend(video::full_view(s, &p));
    overlays.extend(calls::ring_view(s, &p));
    overlays.extend(s.overlays.menu.as_ref().map(|menu| menu::view(menu, &p)));
    overlays.extend(s.overlays.toast.as_ref().map(|(message, _)| rest::toast_view(message, &p)));
    let root = if overlays.is_empty() {
        base
    } else {
        el().w_full().h_full().child(base).children(overlays)
    };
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
