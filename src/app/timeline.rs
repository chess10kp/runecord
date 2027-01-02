use super::*;

impl State {
    /// Whether `id` in the open channel is an application's reply that only we can see.
    pub(super) fn is_ephemeral(&self, id: &str) -> bool {
        self.current_messages()
            .iter()
            .any(|m| m.id == id && m.is_ephemeral())
    }

    /// Removes an ephemeral reply, which exists only here.
    pub fn dismiss_message(&mut self, id: &str) {
        if let Some(c) = &self.location.channel {
            self.timeline.messages.retain(c, |m| m.id != id);
        }
        self.drop_marks(id);
    }

    /// A message that is gone is neither selected nor pointed at.
    fn drop_marks(&mut self, id: &str) {
        for mark in [&mut self.timeline.selected_message, &mut self.content.pointed] {
            mark.take_if(|m| m.as_str() == id);
        }
    }

    pub(super) fn remove_message(&mut self, channel: &str, id: &str) {
        self.timeline.messages.retain(channel, |m| m.id != id);
        self.composing.stop_editing(id);
        self.drop_marks(id);
    }

    /// Reserve a history slot even for an empty page. Prefer evicting unsolicited
    /// gateway traffic over a channel the user actually visited.
    pub(super) fn reserve_history(&mut self, channel: &str) {
        let open = self.location.channel.as_deref();
        let rank = |id: &str| self.navigation.recents().iter().take(HISTORY_CHANNELS)
            .position(|v| v.channel == id).unwrap_or(HISTORY_CHANNELS);
        if let Some(id) = self.timeline.messages.reserve(channel, open, rank) {
            self.forget_history(&id);
        }
    }

    pub(super) fn forget_history(&mut self, channel: &str) {
        self.timeline.messages.remove(channel);
        self.timeline.history_loaded.remove(channel);
        self.timeline.exhausted.remove(channel);
    }

    /// The loaded history reaches the newest message known. Servers this session hasn't opened
    /// only report that id, not the messages.
    pub(super) fn history_current(&self, channel: &str) -> bool {
        self.timeline.history_loaded.contains(channel)
            && self
                .timeline.messages
                .get(channel)
                .and_then(|list| list.iter().rev().find(|m| !m.is_ephemeral()))
                .map_or_else(|| self.unread.latest(channel).is_none(), |last| {
                    self.unread
                        .latest(channel)
                        .is_none_or(|latest| !snowflake_cmp(latest, &last.id).is_gt())
                })
    }

    /// A new gateway session doesn't replay what happened since the last one, so loaded
    /// histories may have gaps: only the open channel's stays on screen until it is fetched again.
    pub(super) fn forget_missed(&mut self) {
        let open = self.location.channel.clone();
        self.timeline.messages.retain_channels(|c| Some(c) == open.as_deref());
        self.timeline.history_loaded.retain(|c| Some(c) == open.as_ref());
        self.timeline.exhausted.retain(|c| Some(c) == open.as_ref());
        self.thread_tools.forget_forum_loads();
        let Some(open) = open else { return };
        if self.channel(&open).is_some_and(Channel::is_forum) {
            self.fetch_forum(&open);
        } else if !self.timeline.viewing_around {
            self.timeline.history_loaded.remove(&open);
            self.timeline.stale_history = Some(open.clone());
            // Even with a request on its way: that one may have been answered too early.
            self.reading.fetching.insert(open.clone());
            self.cmd(Cmd::OpenChannel(open));
        }
    }

    pub fn load_older(&mut self) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        let Some(before) = self
            .timeline.messages
            .get(&channel)
            .and_then(|l| l.first())
            .map(|m| m.id.clone())
        else {
            return;
        };
        if self.timeline.loading_older || self.timeline.exhausted.contains(&channel) {
            return;
        }
        self.timeline.loading_older = true;
        self.cmd(Cmd::LoadOlder { channel, before });
    }

    /// The open panel is about another conversation than `channel`, or hides it.
    pub(super) fn leaves_panel(&self, channel: &str) -> bool {
        self.location.channel.as_deref() != Some(channel) || self.chat_covered()
    }

    /// Opens a message's channel with the messages around it.
    pub fn jump_to_message(&mut self, channel: &str, message: &str, guild: Option<&str>) {
        if self.leaves_panel(channel) {
            self.close_panel();
        }
        self.load_around(channel, message, guild);
    }

    /// Opens the result's channel and fetches nearby history before revealing the target row.
    pub(super) fn load_around(&mut self, channel: &str, message: &str, guild: Option<&str>) {
        if self
            .notify.current
            .as_ref()
            .is_some_and(|n| n.channel_id == channel)
        {
            self.notify.current = None;
        }
        self.game_overlay.forget(channel);
        if let Some(guild) = guild.filter(|g| *g != DMS) {
            if self.location.guild.as_deref() != Some(guild) {
                self.location.guild = Some(guild.to_owned());
                self.set_channel(None);
            }
            if self.channels.get(guild).is_none() {
                self.cmd(Cmd::OpenGuild(guild.to_owned()));
            }
        }
        if self.location.channel.as_deref() != Some(channel) {
            self.assets.players.clear();
        }
        self.set_channel(Some(channel.to_owned()));
        self.timeline.selected_message = None;
        self.timeline.viewing_around = true;
        self.reset_scroll_state();
        self.record_visit();
        self.timeline.loading_older = false;
        self.timeline.exhausted.remove(channel);
        self.timeline.jump_request = self.timeline.jump_request.wrapping_add(1);
        if let Some(guild) = self.location.guild.clone().filter(|g| g != DMS) {
            self.subscribe(guild, channel.to_owned());
        }
        self.cmd(Cmd::OpenAround {
            channel: channel.to_owned(),
            message: message.to_owned(),
            request: self.timeline.jump_request,
        });
    }

    pub(super) fn is_mine(&self, m: &Message) -> bool {
        self.session.me.as_ref().is_some_and(|u| u.id == m.author.id)
    }

    pub(super) fn apply_update(
        &mut self,
        channel: &str,
        id: &str,
        content: Option<String>,
        edited: Option<String>,
        pinned: Option<bool>,
        embeds: Option<Vec<Embed>>,
    ) {
        self.timeline.messages.update(channel, id, |m| {
            if let Some(c) = content {
                m.content = c;
            }
            if edited.is_some() {
                m.edited_timestamp = edited;
            }
            if let Some(embeds) = embeds {
                m.embeds = embeds;
            }
        });
        if let Some(pinned) = pinned {
            self.set_pin_state(channel, id, pinned);
        }
    }

    pub(super) fn insert_message(&mut self, m: Message) -> bool {
        // Ephemeral replies exist only here: they never move read state.
        if !m.is_ephemeral() {
            self.unread.note_latest(&m.channel_id, &m.id);
        }
        if let Some(pinned) = m.pinned {
            self.set_pin_state(&m.channel_id, &m.id, pinned);
        }
        self.reserve_history(&m.channel_id);
        let keep = if self.location.channel.as_ref() == Some(&m.channel_id) { KEEP } else { BACKGROUND_KEEP };
        let channel = m.channel_id.clone();
        let done = self.timeline.messages.insert(m, keep);
        if done.trimmed {
            self.timeline.exhausted.remove(&channel);
        }
        done.added
    }

    pub(super) fn visible_history(&self) -> impl Iterator<Item = &Message> {
        let list = self.current_messages();
        self.timeline.visible_messages.iter().filter_map(move |id| {
            list.binary_search_by(|m| snowflake_cmp(&m.id, id)).ok().map(|at| &list[at])
        })
    }

    pub(in crate::app) fn receive_history(&mut self, channel: String, messages: Vec<Message>, tx: &mut Tx) {
        self.reading.fetching.remove(&channel);
        // Around an older message the newest page would hide the gap between them.
        if self.timeline.viewing_around && self.location.channel.as_deref() == Some(channel.as_str()) {
            return;
        }
        if let Some(starter) = messages.iter().find(|m| m.id == channel) {
            self.thread_tools.note_message(starter, false);
        }
        let refetched = self.timeline.stale_history.take_if(|c| *c == channel).is_some();
        self.reserve_history(&channel);
        let mut known: Vec<Message> = self.timeline.messages.take(&channel);
        // Older messages stay only when the new page reaches them: a gap would not show.
        let joined = messages.first().is_some_and(|m| known.iter().any(|k| k.id == m.id));
        if refetched && !joined {
            let newest = messages.last().map(|m| m.id.clone());
            known.retain(|m| {
                m.is_ephemeral() || newest.as_ref().is_some_and(|n| snowflake_cmp(&m.id, n).is_gt())
            });
            self.timeline.exhausted.remove(&channel);
        }
        for m in messages.into_iter().chain(known) {
            self.insert_message(m);
        }
        self.timeline.history_loaded.insert(channel.clone());
        if self.location.channel.as_deref() == Some(channel.as_str()) {
            self.request_ack(&channel);
            if !(refetched && joined) {
                self.scroll_to_newest(tx);
            }
        }
    }

    pub(in crate::app) fn receive_message(&mut self, m: Message, tx: &mut Tx) {
        self.typing.stop(&m.channel_id, &m.author.id);
        let channel_id = m.channel_id.clone();
        let guild_id = m.guild_id.clone();
        let message_id = m.id.clone();
        let author = m.author.display().to_owned();
        let channel_name = self
            .channel(&channel_id)
            .map(Channel::title)
            .unwrap_or_else(|| channel_id.clone());
        let is_mention = self.mentions_me(&m);
        let is_dm = self.is_dm_message(&m);
        let preview = notification_preview(self, &m);
        let here = self.location.channel.as_deref() == Some(m.channel_id.as_str());
        let is_new = !self.timeline.messages.holds(&channel_id, &message_id);
        let marked_unread = is_new && !self.is_hidden(&m.author.id) && self.mark_unread(&m);
        let ephemeral = m.is_ephemeral();
        if !ephemeral {
            self.thread_tools.note_message(&m, is_new);
        }
        let mine = self.is_mine(&m);
        // Streamer mode shows no banner, and a stream would carry the voice.
        let heard = is_new && !mine && !self.is_hidden(&m.author.id) && !self.unread.window_unfocused && !m.is_ephemeral() && !self.hides_personal();
        // Around an older message the newest ones aren't loaded: adding this one would
        // hide the gap. It loads on the way back to the present.
        let away = here && self.timeline.viewing_around && !ephemeral;
        if away {
            self.unread.note_latest(&channel_id, &message_id);
        }
        let inserted = !away && self.insert_message(m);
        if is_dm && !ephemeral {
            self.note_dm_message(&channel_id, &message_id);
        }
        if (inserted || away)
            && marked_unread
            && self.may_alert(&channel_id, is_mention, is_dm)
            && self.notify.mode.includes(is_dm, is_mention)
        {
            let notification = IncomingNotification {
                channel_id: channel_id.clone(),
                guild_id,
                message_id,
                channel_name,
                author,
                preview,
                is_dm,
                is_mention,
                expires_at: self.now + 5.0,
                account: None,
            };
            self.post_system_notification(&notification);
            crate::worker::sounds::play(crate::worker::sounds::Sound::Message);
            self.game_overlay.note(notification.clone());
            if heard {
                tx.announce(tf!("{author} in {channel}: {preview}", author = notification.author, channel = notification.channel_name, preview = notification.preview), rune::LiveRegion::Polite);
            }
            self.notify.current = Some(notification);
        } else if heard && inserted && here && !self.chat_hidden() {
            tx.announce(format!("{author}: {preview}"), rune::LiveRegion::Polite);
        }
        if here && !away {
            self.ack_soon(tx);
            // The list follows its end by itself unless scrolled up to read.
            if mine {
                self.scroll_to_newest(tx);
            }
        }
    }
}

/// Anyone may attempt to pin; Discord enforces channel permissions on the request.
pub(super) fn pin_action_available(s: &State, m: &Message) -> bool {
    !m.id.is_empty()
        && !m.channel_id.is_empty()
        && s.location.channel.as_deref() == Some(m.channel_id.as_str())
        && !s.is_closed_channel()
        && (s.can(&m.channel_id, perm::PIN_MESSAGES) || s.can(&m.channel_id, perm::MANAGE_MESSAGES))
}

/// "Ann used /ping" above an application's reply to a command.
fn invocation_line(m: &Message, p: &Pal) -> Option<El> {
    let (user, command) = m.invocation()?;
    Some(
        row()
            .gap(sc(6.0))
            .center_y()
            .child(text("↳").font(style(13.0, 500.0)).color(p.muted))
            .child(
                text(tf!("{display} used", display = user.display()))
                    .font(style(13.0, 500.0))
                    .color(p.muted),
            )
            .child(
                text(format!("/{command}"))
                    .font(style(13.0, 600.0))
                    .color(p.link),
            ),
    )
}

/// "Only you can see this · Dismiss" under an application's private reply.
pub(super) fn ephemeral_footer(m: &Message, p: &Pal) -> El {
    let id = m.id.clone();
    row()
        .gap(sc(6.0))
        .center_y()
        .child(
            text(tr("Only you can see this ·"))
                .font(style(12.0, 400.0))
                .color(p.muted),
        )
        .child(
            el().key(format!("dismiss-{}", m.id))
                .role("button")
                .label(tr("Dismiss message"))
                .focusable(true)
                .radius(sc(3.0))
                .reacts(p.selected)
                .child(text(tr("Dismiss")).font(style(12.0, 600.0)).color(p.link))
                .on_press(move |s: &mut State| s.dismiss_message(&id)),
        )
}

/// The "replying to" line above a reply.
fn reply_preview(s: &State, m: &Message, p: &Pal) -> Option<El> {
    if m.kind == 21 {
        return None;
    }
    let r = m.referenced_message.as_deref()?;
    let snippet = match message_words(s, r) {
        Some(words) => shorten(words, 90),
        None if !r.attachments.is_empty() => tr("Click to see attachment").into(),
        None => String::new(),
    };
    let (channel, id) = (m.channel_id.clone(), r.id.clone());
    Some(
        row()
            .key(format!("reply-to-{}", m.id))
            .focusable(true)
            .keyboard_focus_only()
            .role("button")
            .label(tf!("Go to {display}'s message", display = r.author.display()))
            .radius(sc(3.0))
            .reacts(p.hover)
            .on_press(move |s: &mut State, tx: &mut Tx| s.go_to_message(&channel, &id, tx))
            .gap(sc(6.0))
            .center_y()
            .child(text("↳").font(style(13.0, 500.0)).color(p.muted))
            .child(
                text(format!("@{}", s.name_here(&r.author)))
                    .font(style(13.0, 600.0))
                    .color(s.color_here(&r.author.id).map_or(p.muted, |c| p.legible(c))),
            )
            .child(text(snippet).font(style(13.0, 400.0)).color(p.muted).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
            .w_full(),
    )
}

fn date_separator(label: &str, p: &Pal) -> El {
    row()
        .w_full()
        .px(sc(16.0))
        .py(sc(10.0))
        .gap(sc(10.0))
        .center_y()
        .child(el().grow(1.0).h(sc(1.0)).fill(p.edge))
        .child(
            text(label.to_owned())
                .font(style(12.0, 600.0))
                .color(p.muted),
        )
        .child(el().grow(1.0).h(sc(1.0)).fill(p.edge))
}

use timeline_rows::Line;

fn line_key(line: &Line, all: &[Message]) -> String {
    let id = |at: &usize| all.get(*at).map_or("", |m| m.id.as_str());
    match line {
        Line::Older => "older".into(),
        Line::Hidden { at, .. } => format!("hidden-{}", id(at)),
        Line::Date { at } => format!("date-{}", id(at)),
        Line::Divider => "divider".into(),
        Line::Gap { at } => format!("gap-{}", id(at)),
        Line::Message { at, .. } => format!("msg-{}", id(at)),
        Line::Newer => "newer".into(),
    }
}

/// Width of compact mode's timestamp column.
const STAMP_W: f32 = 44.0;

/// The height of one line of message text, so things beside it centre on its first line.
fn first_line_h() -> f32 {
    body_style().line_px()
}

/// A message's time beside its first line. A grouped follow-up only shows it when the message
/// is hovered or selected.
fn stamp(m: &Message, w: f32, always: bool, p: &Pal) -> El {
    el().key(format!("time-{}", m.id))
        .w(sc(w))
        .h(first_line_h())
        .center()
        .group_opacity(if always { 1.0 } else { 0.0 }, 1.0)
        .child(text(m.clock()).font(style(11.0, 400.0)).color(p.muted).max_lines(1))
}

fn message_row(s: &State, m: &Message, first: bool, p: &Pal) -> El {
    let cfg = crate::config::get();
    let selected = s.timeline.selected_message.as_deref() == Some(m.id.as_str()) || s.is_selected(&m.id);
    // Replies and command invocations sit above the row; in cozy mode they start at the
    // avatar's centre, in compact mode at the author block (including any badges).
    let indent = if cfg.compact { STAMP_W + 8.0 } else { cfg.avatar_size / 2.0 };
    let above = reply_preview(s, m, p)
        .into_iter()
        .chain(if first { invocation_line(m, p) } else { None })
        .map(|a| row().w_full().pl(sc(indent)).child(a));
    let main = if cfg.compact {
        let lead = (!m.is_notice()).then(|| Lead {
            name: s.name_here(&m.author).to_owned(),
            color: s.color_here(&m.author.id).map_or(p.text, |c| p.legible(c)),
            user: m.author.id.clone(),
        });
        let marks = lead.as_ref().and_then(|_| {
            let role = s.role_mark(&m.author.id, p);
            let tag = people::flair::tag(s, &m.author, p);
            (role.is_some() || tag.is_some()).then(|| {
                row().h(first_line_h()).gap(sc(4.0)).center_y().children(role).children(tag)
            })
        });
        row()
            .w_full()
            .gap(sc(8.0))
            .child(stamp(m, STAMP_W, first || selected, p))
            .children(marks)
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(sc(2.0))
                    .children(m.is_notice().then(|| content::notice_view(m, p)))
                    .child(message_body_led(s, m, p, lead.as_ref())),
            )
    } else if first {
        let side = if m.is_notice() {
            el().w(sc(cfg.avatar_size))
        } else {
            let picture = avatar(s, m.author.display(), &m.author.id, cfg.avatar_size, s.avatar_url_here(&m.author), p);
            people::flair::decorated(s, &m.author, cfg.avatar_size, picture)
        };
        row().w_full().gap(sc(16.0)).child(side).child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(2.0))
                .child(if m.is_notice() { content::notice_view(m, p) } else { name_row(s, m, p) })
                .child(message_body(s, m, p)),
        )
    } else {
        row()
            .w_full()
            .gap(sc(16.0))
            .child(stamp(m, cfg.avatar_size, selected, p))
            .child(col().w(0.0).grow(1.0).min_w(0.0).child(message_body(s, m, p)))
    };
    let id = m.id.clone();
    // What is open inside the message keeps its Tab stops; the others are reached from the
    // selected message.
    let busy = s.composing.editing().is_some_and(|e| e.id == m.id)
        || s.composing.emoji_picker.as_ref().is_some_and(|e| e.message.as_deref() == Some(m.id.as_str()));
    let inside = busy || s.timeline.selected_message.as_deref() == Some(m.id.as_str());
    let last = s.current_messages().last().is_some_and(|l| l.id == m.id);
    let (enter, point) = (m.id.clone(), m.id.clone());
    let said = search::card::shown_text(s, m);
    let line = ring_inside(keyed(col()), p)
        .key(format!("msg-{}", m.id))
        .role("article")
        .label(tf!("{author}, {time}: {text}", author = s.name_here(&m.author), time = m.clock(), text = said))
        .focus_selected(last)
        .on_focus_within_change(move |s: &mut State, on, tx: &mut Tx| {
            let selected = &mut s.timeline.selected_message;
            if on && tx.focus_visible() && !tx.text_focused() {
                *selected = Some(enter.clone());
            } else if !on && selected.as_ref() == Some(&enter) {
                *selected = None;
            }
        })
        .w_full()
        .px(sc(16.0))
        .py(sc(if first { 2.0 } else { 1.0 }))
        .gap(sc(4.0))
        .hover(p.hover.alpha(0.5))
        .hover_group()
        .children(above)
        .child(main)
        .children(message_toolbar::view(s, m, p))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.message_menu(&id)));
    let line = if inside { line } else { skip_inside(line) };
    let line = if still() {
        line.on_hover_change(move |s: &mut State, on, tx: &mut Tx| {
            if on {
                s.content.pointed = Some(point.clone());
                // A sticker starts moving.
                tx.wake_after(std::time::Duration::ZERO);
            } else if s.content.pointed.as_ref() == Some(&point) {
                s.content.pointed = None;
            }
        })
    } else {
        line
    };
    if selected {
        line.fill(p.selected)
    } else if s.is_flashing(&m.id) {
        line.fill(p.wash(p.blurple, 0.25))
    } else if s.mentions_me(m) {
        line.fill(c("#f0b232").alpha(0.1)).child(
            el().pin(Some(0.0), Some(0.0), None, Some(0.0)).w(sc(3.0)).fill(c("#f0b232")),
        )
    } else {
        line
    }
}

/// Who wrote a message and when, above the first of a group in cozy mode.
fn name_row(s: &State, m: &Message, p: &Pal) -> El {
    let author = m.author.clone();
    row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .child(
            keyed(el())
                .role("button")
                .label(tf!("View {display}'s profile", display = author.display()))
                .reacts(p.hover)
                .radius(sc(3.0))
                .min_w(0.0)
                .shrink()
                .child(
                    text(s.name_here(&author).to_owned())
                        .font(style(crate::config::get().font_size, 600.0))
                        .color(s.color_here(&author.id).map_or(p.text, |c| p.legible(c)))
                        .max_lines(1),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.show_profile_at(author.clone(), tx)),
        )
        .children(s.role_mark(&m.author.id, p))
        .children(people::flair::tag(s, &m.author, p))
        .child(text(m.clock()).font(style(12.0, 400.0)).color(p.muted).max_lines(1))
}

pub(super) fn messages_view(s: &State, p: &Pal) -> El {
    let all = s.current_messages();
    let Some(channel) = s.location.channel.as_deref().filter(|_| !all.is_empty()) else {
        return reading::empty_view(s, p);
    };
    let lines = s.timeline.rows.get(timeline_rows::Inputs {
        channel,
        revision: s.timeline.messages.revision(channel),
        messages: all,
        divider: s.unread_divider().map(|(id, _)| id),
        around: s.timeline.viewing_around,
        hidden: |user: &str| s.is_hidden(user),
        shown: |first: &str| s.run_shown(first),
    });
    let (keys, shown, colors) = (lines.clone(), lines.clone(), p.clone());
    let rows = arrow_list(col())
        .key("rows")
        .role("feed")
        .label(tr("Messages"))
        .w_full()
        .max_w(sc(960.0))
        .py(sc(16.0))
        .growth(rune::GrowthSpec::default())
        .instant_changes()
        .virtual_rows(
            lines.len(),
            sc(32.0),
            move |s: &State, i| line_key(&keys[i], s.current_messages()).into(),
            move |s: &State, i| {
                let (p, all) = (&colors, s.current_messages());
                match &lines[i] {
                    Line::Older => reading::older_view(s, p),
                    Line::Hidden { at, count } => match all.get(*at) {
                        Some(m) => people::friends::hidden_run(&m.id, *count, p),
                        None => el(),
                    },
                    Line::Date { at } => all.get(*at).map_or_else(el, |m| date_separator(&m.date_label(), p)),
                    Line::Divider => reading::divider_view(p),
                    Line::Gap { .. } => el().h(sc(crate::config::get().message_spacing)),
                    Line::Message { at, first } => all.get(*at).map_or_else(el, |m| {
                        let here = |id: &Option<String>| id.as_deref() == Some(m.id.as_str());
                        let lively = here(&s.content.pointed) || here(&s.timeline.selected_message);
                        s.assets.images.drawing(lively, || message_row(s, m, *first, p))
                    }),
                    Line::Newer => reading::newer_view(s, p),
                }
            },
        )
        // Enough beyond the screen to scroll into; more slows down opening a channel.
        .virtual_overscan(0.5, 0.25)
        .on_visible_rows(move |s: &mut State, rows| {
            let on = shown.get(rows).unwrap_or_default();
            let all = s.current_messages();
            let messages = on.iter().filter_map(|line| match line {
                Line::Message { at, .. } => all.get(*at).map(|m| m.id.clone()),
                _ => None,
            });
            let messages = messages.collect();
            s.note_visible(messages, on.iter().any(|line| matches!(line, Line::Divider)))
        });
    let list = col()
        .key(s.list_key())
        .w_full()
        .grow(1.0)
        .shrink()
        // Around an older message the end isn't the present, so it isn't followed.
        .scroll(ScrollSpec { stick_bottom: !s.timeline.viewing_around })
        .scroll_edge_fade(16.0)
        // Another channel's list replaces this one at once, rather than cross-fading with it.
        .transition(rune::Transition::none())
        .mount_whole()
        .child(row().w_full().justify_center().child(rows));
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .children(reading::unread_bar(s, p))
        // Within the rows' margin, so the text keeps its width.
        .child(reading::observe_scroll(list).wide_bar(p))
}

#[cfg(test)]
mod tests {
    use super::super::{scene_main, tests::settle, view as app_view};
    use super::*;

    /// #general, where Bob's 12 replies to his 11 and Ann's 15 follows her 14.
    fn window(setup: impl FnOnce(&mut State)) -> rune::Runtime<State> {
        let mut s = State::default();
        scene_main(&mut s);
        setup(&mut s);
        let mut rt = rune::Runtime::new(s, app_view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt
    }

    fn find(rt: &rune::Runtime<State>, key: &str) -> rune::ElementInfo {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no {key}"))
    }

    #[test]
    fn a_reply_preview_sits_above_the_avatar_and_name_starting_at_the_avatar() {
        let rt = window(|s| {
            s.timeline.messages.edit("20", |list| list.truncate(2)).unwrap();
        });
        let row = find(&rt, "msg-12").rect;
        let reply = find(&rt, "reply-to-12").rect;
        let body = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref().is_some_and(|t| t.contains("one pass")))
            .expect("reply text")
            .rect;
        let avatar = crate::config::get().avatar_size;
        assert!(reply[1] + reply[3] <= body[1], "preview above the text: {reply:?} {body:?}");
        assert!(reply[1] - row[1] < 8.0, "preview starts the row: {reply:?} {row:?}");
        assert!(reply[0] > row[0] + 16.0 && reply[0] < row[0] + 16.0 + avatar, "starts under the avatar: {reply:?} {row:?}");
    }

    #[test]
    fn a_grouped_follow_up_shows_its_time_only_when_hovered_or_selected() {
        let mut rt = window(|_| {});
        assert_eq!(find(&rt, "time-15").opacity, 0.0);

        let row = find(&rt, "msg-15").rect;
        rt.pointer_move(row[0] + 300.0, row[1] + row[3] / 2.0);
        settle(&mut rt);
        assert_eq!(find(&rt, "time-15").opacity, 1.0);
        // The time sits in the avatar gutter, left of the text.
        let time = find(&rt, "time-15").rect;
        assert!(time[0] + time[2] <= row[0] + 16.0 + crate::config::get().avatar_size + 0.5);

        rt.pointer_move(1.0, 1.0);
        // Rune fades the hover group out over multiple frames.
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(find(&rt, "time-15").opacity, 0.0);
        rt.state.timeline.selected_message = Some("15".into());
        settle(&mut rt);
        assert_eq!(find(&rt, "time-15").opacity, 1.0);
    }
}
