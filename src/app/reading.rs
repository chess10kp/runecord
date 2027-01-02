//! In-app links and jumps, spoilers, the unread divider, and loading history on scroll.

use super::dialog::{Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::Value;
use std::hash::{Hash, Hasher};

/// Older messages load once the list's top is this close: well before it can be seen.
const NEAR_TOP: f32 = 1500.0;
const NEAR_BOTTOM: f32 = 600.0;
const PAGE: usize = 50;
/// Seconds the pointer rests on a channel before its messages are fetched.
const HOVER: f64 = 0.08;

struct UnreadWindow {
    revision: u64,
    marker: String,
    me: Option<String>,
    divider: Option<(usize, usize)>,
}

#[derive(Default)]
pub struct Reading {
    revealed: HashSet<u64>,
    /// The message list stands near its top or bottom.
    near_top: bool,
    near_bottom: bool,
    /// When the next page may load: the last one needs a frame to move the list first.
    settled_at: f64,
    older_error: Option<String>,
    loading_newer: bool,
    newer_error: Option<String>,
    pub(super) divider_visible: bool,
    /// The message just jumped to, tinted until then.
    flash: Option<(String, f64)>,
    refreshed_at: f64,
    relative_times: Option<(u64, bool)>,
    unread_window: std::cell::RefCell<Option<UnreadWindow>>,
    /// Channels whose newest messages are on their way.
    pub(super) fetching: HashSet<String>,
    /// Why the open channel's messages didn't load.
    history_error: Option<String>,
    /// The channel under the pointer and when to fetch it.
    hovered: Option<(String, f64)>,
}

/// A Discord link's server, channel and message.
pub(super) fn parse_link(url: &str) -> Option<(&str, &str, Option<&str>)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if !matches!(
        host,
        "discord.com" | "ptb.discord.com" | "canary.discord.com" | "discordapp.com" | "www.discord.com"
    ) {
        return None;
    }
    let mut parts = path.split(['?', '#']).next()?.trim_end_matches('/').split('/');
    let id = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if parts.next()? != "channels" {
        return None;
    }
    let guild = parts.next().filter(|g| *g == "@me" || id(g))?;
    let channel = parts.next().filter(|c| id(c))?;
    let message = parts.next();
    (message.is_none_or(id) && parts.next().is_none()).then_some((guild, channel, message))
}

/// Identifies one spoiler: where it is, its text and its number.
pub(super) fn spoiler_key(scope: &str, src: &str, spoiler: u16) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    (scope, src, spoiler).hash(&mut h);
    h.finish()
}

impl State {
    pub(super) fn spoiler_hidden(&self, scope: &str, src: &str, spoiler: u16) -> bool {
        spoiler != 0 && !self.reading.revealed.contains(&spoiler_key(scope, src, spoiler))
    }

    /// The key that shows a covered attachment, embed or spoiler.
    pub(super) fn cover_key(scope: &str, what: &str) -> u64 {
        spoiler_key(scope, what, 0)
    }

    pub(super) fn is_covered(&self, key: u64) -> bool {
        !self.reading.revealed.contains(&key)
    }

    pub(super) fn uncover(&mut self, key: u64) {
        self.reading.revealed.insert(key);
    }

    /// The still hidden spoiler holding `url` in a message's text, if one does.
    pub(super) fn spoilered_link(&self, scope: &str, content: &str, url: &str) -> Option<u64> {
        if !content.contains("||") {
            return None;
        }
        let mut found = None;
        markdown::each_text(content, &mut |src| {
            let (shown, runs) = markdown::parse(src, &|_, _| None);
            for r in &runs {
                let target = r.href.as_deref().unwrap_or(&shown[r.start..r.end]);
                if r.flags.link && target == url && self.spoiler_hidden(scope, src, r.flags.spoiler) {
                    found = Some(spoiler_key(scope, src, r.flags.spoiler));
                }
            }
        });
        found
    }

    /// What a mention or Discord link in a message is called.
    pub(super) fn mention_name(&self, kind: char, id: &str, mentions: &[User]) -> Option<String> {
        match kind {
            '@' => mentions
                .iter()
                .find(|u| u.id == id)
                .or_else(|| self.known_user(id))
                .map(|u| self.name_here(u).to_owned()),
            '#' => self.channel(id).map(Channel::title),
            '&' => self.role(id).map(|r| r.name.clone()),
            'L' => {
                let (_, channel, message) = parse_link(id)?;
                let label = channel_label(self, self.channel(channel)?.id.as_str());
                Some(if message.is_some() { tf!("{label} › message", label = label) } else { label })
            }
            _ => None,
        }
    }

    pub(super) fn role(&self, id: &str) -> Option<&crate::model::GuildRole> {
        let open = self.location.guild.as_ref().and_then(|g| self.guilds.info(g));
        open.into_iter()
            .chain(self.guilds.infos())
            .flat_map(|g| g.roles.iter())
            .find(|r| r.id == id)
    }

    /// A user met in the open server, a DM, the friends list or a loaded message.
    pub(super) fn known_user(&self, id: &str) -> Option<&User> {
        let members = self.location.guild.as_ref().and_then(|g| self.guilds.members(g));
        members
            .into_iter()
            .flatten()
            .filter_map(|m| match m {
                MemberItem::Member { user, .. } => Some(user),
                MemberItem::Group { .. } => None,
            })
            .chain(self.session.me.iter())
            .chain(self.location.dms.iter().flat_map(|c| c.recipients.iter()))
            .chain(self.people.friend_users())
            .chain(self.current_messages().iter().map(|m| &m.author))
            .find(|u| u.id == id)
    }

    /// Opens a page outside the app in the browser, or says why not. Some of their addresses hold a
    /// code or a key, so they stay out of logs.
    pub(super) fn open_web(&mut self, url: &str, tx: &mut Tx) -> bool {
        let open = tx.open_url_redacted(url).is_ok();
        if !open {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
        open
    }

    /// Follows a link in a message: spoilers, mentions and Discord links act in the app, and
    /// others open in the browser.
    pub fn follow_link(&mut self, url: &str, tx: &mut Tx) {
        if let Some(code) = servers::invites::parse_invite(url) {
            return self.open_invite(code);
        }
        if let Some(code) = crate::gift::parse(url) {
            return self.open_gift(code);
        }
        if let Some(key) = url.strip_prefix("spoiler:").and_then(|k| k.parse().ok()) {
            self.reading.revealed.insert(key);
        } else if let Some(id) = url.strip_prefix("mention:@") {
            let mentioned = || {
                let list = self.current_messages().iter();
                list.flat_map(|m| m.mentions.iter()).find(|u| u.id == id)
            };
            let user = self.known_user(id).or_else(mentioned).cloned();
            let user = user.unwrap_or_else(|| User { id: id.to_owned(), ..Default::default() });
            self.show_profile_at(user, tx);
        } else if let Some(id) = url.strip_prefix("mention:#") {
            self.go_to(None, id, None, tx);
        } else if url.starts_with("mention:") {
            // Roles have nothing to open.
        } else if let Some((guild, channel, message)) = parse_link(url) {
            let known = self.channel(channel).is_some() || self.guilds.list().iter().any(|g| g.id == guild);
            if known {
                self.go_to(Some(guild), channel, message, tx);
            } else {
                let _ = tx.open_url(url);
            }
        } else {
            let _ = tx.open_url(url);
        }
    }

    /// Opens a channel or thread of any server, or a message in it.
    pub(super) fn go_to(&mut self, guild: Option<&str>, channel: &str, message: Option<&str>, tx: &mut Tx) {
        let Some(c) = self.channel(channel) else {
            return self.fetch_and_go(guild, channel, message);
        };
        let place = if c.is_dm() {
            DMS.to_owned()
        } else {
            match self.channel_guild(channel).or(guild) {
                Some(g) => g.to_owned(),
                None => return self.toast(tr("You can't open that channel.")),
            }
        };
        // A channel that had to be fetched can arrive once a page has changes.
        if self.keeps_draft() {
            return;
        }
        self.close_all_pages();
        if let Some(message) = message {
            if self.location.guild.as_deref() != Some(place.as_str()) {
                self.open_guild(&place);
            }
            return self.go_to_message(channel, message, tx);
        }
        self.pick(
            Target::Channel {
                guild: place,
                id: channel.to_owned(),
            },
            tx,
        );
    }

    /// Threads outside the active list aren't known until asked for.
    fn fetch_and_go(&mut self, guild: Option<&str>, channel: &str, message: Option<&str>) {
        let (guild, message) = (guild.map(str::to_owned), message.map(str::to_owned));
        self.call(Request::get(format!("/channels/{channel}")), move |s, result, tx| {
            let found = result.and_then(|v| {
                let guild = v["guild_id"].as_str().map(str::to_owned).or(guild);
                let c = serde_json::from_value::<Channel>(v).map_err(|e| e.to_string())?;
                Ok((guild, c))
            });
            match found {
                Ok((guild, c)) => {
                    let id = c.id.clone();
                    if c.is_thread() {
                        s.thread_tools.upsert(c);
                    } else if let Some(guild) = guild.as_deref() {
                        s.channels.upsert(guild, c);
                    }
                    if s.channel(&id).is_some() {
                        s.go_to(guild.as_deref(), &id, message.as_deref(), tx);
                    } else {
                        s.toast(tr("You can't open that channel."));
                    }
                }
                Err(_) => s.toast(tr("You don't have access to that channel.")),
            }
        });
    }

    pub(super) fn close_all_pages(&mut self) {
        self.overlays.pages.clear();
        self.left_family();
        self.overlays.dialog = None;
        self.close_profile();
    }

    /// Shows one message of a conversation; a panel in front of it closes.
    pub(super) fn go_to_message(&mut self, channel: &str, message: &str, tx: &mut Tx) {
        if self.leaves_panel(channel) {
            self.close_panel();
        }
        self.show_message(channel, message, tx);
    }

    /// Scrolls to a message when it's loaded, else loads the messages around it.
    pub(super) fn show_message(&mut self, channel: &str, message: &str, tx: &mut Tx) {
        let loaded = self.location.channel.as_deref() == Some(channel)
            && self.current_messages().iter().any(|m| m.id == message);
        if loaded {
            self.location.behind = None;
            tx.scroll_center(format!("msg-{message}"));
        } else {
            let guild = self.location.guild.clone();
            self.load_around(channel, message, guild.as_deref());
        }
        self.reading.flash = Some((message.to_owned(), self.now + 2.0));
        tx.wake_after(std::time::Duration::from_secs(2));
    }

    pub(super) fn is_flashing(&self, message: &str) -> bool {
        self.reading.flash.as_ref().is_some_and(|f| f.0 == message)
    }

    /// The open message list's key. Each channel has its own, so it opens at its end.
    pub(super) fn list_key(&self) -> String {
        format!("messages-{}", self.location.channel.as_deref().unwrap_or_default())
    }

    pub(super) fn scroll_to_newest(&self, tx: &mut Tx) {
        tx.scroll_to_bottom_instant(self.list_key());
    }

    /// Asks for a channel's newest messages, unless they are on their way.
    pub(super) fn fetch_history(&mut self, channel: &str) {
        if self.reading.fetching.insert(channel.to_owned()) {
            self.cmd(Cmd::OpenChannel(channel.to_owned()));
        }
    }

    /// The open channel's messages didn't load. Over messages already there it is only a notice.
    pub(super) fn history_failed(&mut self, error: String) {
        if self.current_messages().is_empty() {
            self.reading.history_error = Some(error);
        } else {
            self.overlays.notice = Some(error);
        }
    }

    /// The pointer came onto a channel in the sidebar, or left it.
    fn hover_channel(&mut self, channel: &str, on: bool, tx: &mut Tx) {
        if on {
            self.reading.hovered = Some((channel.to_owned(), tx.clock() + HOVER));
            tx.wake_after(std::time::Duration::from_secs_f64(HOVER));
        } else if self.reading.hovered.as_ref().is_some_and(|h| h.0 == channel) {
            self.reading.hovered = None;
        }
    }

    /// Fetches the channel the pointer rests on, so it is there when it's pressed.
    fn prefetch_hovered(&mut self, tx: &mut Tx) {
        let Some((_, due)) = &self.reading.hovered else { return };
        let wait = due - self.now;
        if wait > 0.0 {
            return tx.wake_after(std::time::Duration::from_secs_f64(wait));
        }
        let Some((id, _)) = self.reading.hovered.take() else { return };
        let readable = self.channel(&id).is_some_and(|c| c.is_textual() && !c.is_forum() && self.visible(c));
        if readable && !self.history_current(&id) {
            self.fetch_history(&id);
        }
    }

    /// Forgets where the list stood when another channel opens.
    pub(super) fn reset_scroll_state(&mut self) {
        self.reading.near_top = false;
        self.reading.near_bottom = false;
        self.reading.older_error = None;
        self.reading.newer_error = None;
        self.reading.history_error = None;
        self.reading.loading_newer = false;
        self.reading.divider_visible = false;
        self.reading.settled_at = self.now + 0.3;
    }

    pub(super) fn older_failed(&mut self, channel: &str, error: String) {
        if self.location.channel.as_deref() == Some(channel) {
            self.timeline.loading_older = false;
            self.reading.older_error = Some(error);
        }
    }

    /// An older page arrives: the message on top of the screen stays where it is.
    pub(super) fn older_loaded(&mut self, tx: &mut Tx) {
        // The first message can lose its header to the group above it; the second doesn't move.
        let mut on_screen = self.current_messages().iter().filter(|m| self.timeline.visible_messages.contains(&m.id));
        let first = on_screen.next();
        if let Some(m) = on_screen.next().or(first) {
            tx.keep_on_screen(format!("msg-{}", m.id));
        }
        self.reading.settled_at = self.now + 0.1;
    }

    fn load_newer(&mut self) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        let Some(last) = self.current_messages().last().map(|m| m.id.clone()) else {
            return;
        };
        if self.reading.loading_newer {
            return;
        }
        self.reading.loading_newer = true;
        self.reading.newer_error = None;
        let request = self.timeline.jump_request;
        let path = format!("/channels/{channel}/messages?limit={PAGE}&after={last}");
        self.call(Request::get(path), move |s, result, _| {
            if s.timeline.jump_request != request || s.location.channel.as_deref() != Some(channel.as_str()) {
                return;
            }
            s.reading.loading_newer = false;
            s.reading.settled_at = s.now + 0.3;
            match result {
                Ok(v) => {
                    let page: Vec<Value> = v.as_array().cloned().unwrap_or_default();
                    let done = page.len() < PAGE;
                    if done {
                        s.timeline.viewing_around = false;
                    }
                    for m in page {
                        if let Ok(m) = serde_json::from_value(m) {
                            s.insert_message(m);
                        }
                    }
                    s.request_images();
                }
                Err(e) => s.reading.newer_error = Some(e),
            }
        });
    }

    pub(super) fn reading_dispatch(&mut self, _kind: &str, _data: &Value, _tx: &mut Tx) -> bool {
        false
    }

    pub(super) fn reading_tick(&mut self, tx: &mut Tx) -> bool {
        self.prefetch_hovered(tx);
        let mut changed = false;
        if self.reading.flash.as_ref().is_some_and(|f| f.1 <= self.now) {
            self.reading.flash = None;
            changed = true;
        }
        let wants_older = self.reading.near_top
            && !self.timeline.loading_older
            && self.reading.older_error.is_none()
            // Past the limit a page would be dropped again.
            && self.current_messages().len() < KEEP
            && self.location.channel.as_ref().is_some_and(|c| {
                self.timeline.history_loaded.contains(c) && !self.timeline.exhausted.contains(c)
            });
        let wants_newer = self.reading.near_bottom
            && self.timeline.viewing_around
            && !self.reading.loading_newer
            && self.reading.newer_error.is_none()
            && !self.current_messages().is_empty();
        if (wants_older || wants_newer) && !self.chat_covered() {
            let wait = self.reading.settled_at - self.now;
            if wait > 0.0 {
                tx.wake_after(std::time::Duration::from_secs_f64(wait + 0.01));
            } else {
                if wants_older {
                    self.load_older();
                }
                if wants_newer {
                    self.load_newer();
                }
                changed = true;
            }
        }
        // "3 minutes ago" stays right.
        if self.has_relative_times() {
            if self.now - self.reading.refreshed_at >= 15.0 {
                self.reading.refreshed_at = self.now;
                changed = true;
            }
            tx.wake_after(std::time::Duration::from_secs(15));
        }
        changed
    }

    fn has_relative_times(&mut self) -> bool {
        // Posts show when they were last active.
        if self.current_channel().is_some_and(Channel::is_forum) {
            return true;
        }
        let Some(channel) = self.location.channel.as_deref() else { return false };
        let revision = self.timeline.messages.revision(channel);
        if let Some((cached, present)) = self.reading.relative_times
            && cached == revision
        {
            return present;
        }
        let present = self.current_messages().iter().any(|m| {
            m.content.contains("<t:") && m.content.contains(":R>")
        });
        self.reading.relative_times = Some((revision, present));
        present
    }

    /// The first unread message of the open channel, when it's loaded, and how many follow.
    pub(super) fn unread_divider(&self) -> Option<(&str, usize)> {
        let marker = self.timeline.unread_from.as_deref()?;
        let list = self.current_messages();
        let revision = self.timeline.messages.revision(self.location.channel.as_deref()?);
        let me = self.session.me.as_ref().map(|u| u.id.as_str());
        let mut cached = self.reading.unread_window.borrow_mut();
        let window = match cached.as_ref() {
            Some(w) if w.revision == revision && w.marker == marker && w.me.as_deref() == me => w,
            _ => {
                let mut unread = list.iter().enumerate().filter(|(_, m)| {
                    !m.is_ephemeral() && !self.is_mine(m) && snowflake_cmp(&m.id, marker).is_gt()
                });
                let divider = unread.next().map(|(at, _)| (at, 1 + unread.count()));
                cached.insert(UnreadWindow {
                    revision,
                    marker: marker.to_owned(),
                    me: me.map(str::to_owned),
                    divider,
                })
            }
        };
        let (at, count) = window.divider?;
        Some((&list[at].id, count))
    }

    pub(super) fn reading_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn reading_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn reading_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn reading_guild_items(&self, _guild: &str, _items: &mut Vec<MenuItem>) {}
}

pub(super) fn divider_view(p: &Pal) -> El {
    row()
        .key("unread-divider")
        .role("separator")
        .label(tr("New messages"))
        .w_full()
        .px(sc(16.0))
        .py(sc(4.0))
        .center_y()
        .child(el().grow(1.0).h(sc(1.0)).fill(p.danger))
        .child(
            el().px(sc(6.0))
                .radius(sc(4.0))
                .fill(p.danger)
                .child(text("NEW").font(style(11.0, 700.0)).color(Color::WHITE)),
        )
}

/// "12 new messages · Mark as read", while the divider is out of view.
pub(super) fn unread_bar(s: &State, p: &Pal) -> Option<El> {
    if s.reading.divider_visible {
        return None;
    }
    let marker = s.timeline.unread_from.as_deref()?;
    let (_, count) = s.unread_divider()?;
    let more = s.location.channel.as_ref().is_some_and(|c| !s.timeline.exhausted.contains(c))
        && s.current_messages()
            .first()
            .is_some_and(|m| snowflake_cmp(&m.id, marker).is_gt());
    let label = match (count, more) {
        (n, true) => tf!("{n}+ new messages", n = n),
        (1, false) => tr("1 new message").into(),
        (n, false) => tf!("{n} new messages", n = n),
    };
    Some(
        row()
            .key("unread-bar")
            .w_full()
            .h(sc(32.0))
            .px(sc(16.0))
            .gap(sc(8.0))
            .center_y()
            .fill(p.blurple)
            .child(
                keyed(el())
                    .key("unread-jump")
                    .role("button")
                    .label(tf!("{label}: go to the first", label = label))
                    .grow(1.0)
                    .radius(sc(4.0))
                    .reacts_deep(p.blurple_hover)
                    .child(text(label).font(style(13.0, 600.0)).color(Color::WHITE))
                    .on_press(|s: &mut State, tx: &mut Tx| s.jump_to_oldest_unread(tx)),
            )
            .child(
                keyed(el())
                    .key("unread-read")
                    .role("button")
                    .label(tr("Mark as read"))
                    .radius(sc(4.0))
                    .reacts_deep(p.blurple_hover)
                    .child(text(tr("Mark as read")).font(style(13.0, 600.0)).color(Color::WHITE))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        s.mark_channel_read(tx);
                    }),
            ),
    )
}

/// The row above the first loaded message.
pub(super) fn older_view(s: &State, p: &Pal) -> El {
    let line = row().w_full().center().gap(sc(8.0)).py(sc(8.0)).no_scroll_anchor();
    let note = |t: &str| text(t.to_owned()).font(style(13.0, 500.0)).color(p.muted);
    if s.location.channel.as_ref().is_some_and(|c| s.timeline.exhausted.contains(c)) {
        return line.child(note(tr("This is the start of the conversation.")));
    }
    if let Some(e) = &s.reading.older_error {
        return line
            .child(note(&tf!("Older messages didn't load: {e}", e = e)))
            .child(button("load-older", tr("Try again"), Tone::Plain, p, |s, _| {
                s.reading.older_error = None;
                s.load_older();
            }));
    }
    // Keeps its height while loading, so nothing moves.
    line.h(sc(40.0))
        .child(note(if s.timeline.loading_older { tr("Loading older messages…") } else { "" }))
}

/// In place of the messages while there are none: on their way, failed, or really none.
pub(super) fn empty_view(s: &State, p: &Pal) -> El {
    // Its own key, so the messages arrive as a new list, which mounts at once.
    let area = col().key(format!("no-{}", s.list_key())).transition(rune::Transition::none()).mount_whole();
    let area = area.w_full().grow(1.0).shrink().min_h(0.0).center().gap(sc(12.0)).padding(sc(16.0));
    let note = |t: &str| text(t.to_owned()).font(style(16.0, 400.0)).color(p.muted);
    if let Some(e) = &s.reading.history_error {
        return area
            .child(note(&tf!("Messages didn't load: {e}", e = e)))
            .child(button("load-history", tr("Try again"), Tone::Plain, p, |s, tx| {
                if let Some(channel) = s.location.channel.clone() {
                    s.open_channel(&channel, tx);
                }
            }));
    }
    if s.timeline.viewing_around || s.location.channel.as_ref().is_some_and(|c| !s.timeline.history_loaded.contains(c)) {
        // The newest sits at the bottom, as the messages will.
        return area.padding(0.0).justify_end().clip_soft(0.0).child(ghost_messages(tr("Loading messages…"), p));
    }
    area.child(note(tr("No messages yet. Say hi!")))
}

/// The row under the last message while looking at older ones.
pub(super) fn newer_view(s: &State, p: &Pal) -> El {
    let mut line = row().w_full().center().gap(sc(8.0)).py(sc(8.0));
    if let Some(e) = &s.reading.newer_error {
        line = line
            .child(
                text(tf!("Newer messages didn't load: {e}", e = e))
                    .font(style(13.0, 500.0))
                    .color(p.muted),
            )
            .child(button("load-newer", tr("Try again"), Tone::Plain, p, |s, _| s.load_newer()));
    }
    line.child(button("jump-present", tr("Jump to present"), Tone::Plain, p, |s, tx| {
        s.jump_to_present(tx)
    }))
}

pub(super) fn observe_scroll(list: El) -> El {
    list.scroll_anchor()
        .on_near_top(NEAR_TOP, |s: &mut State, near| s.reading.near_top = near)
        .on_scroll_tail_gap(NEAR_BOTTOM, |s: &mut State, away| s.reading.near_bottom = !away)
}

/// Fetches `channel` when the pointer rests on its row.
pub(super) fn prefetching(row: El, channel: &str) -> El {
    let id = channel.to_owned();
    row.on_hover_change(move |s: &mut State, on, tx: &mut Tx| {
        tx.live_only();
        s.hover_channel(&id, on, tx);
    })
}

/// A fenced code block.
pub(super) fn code_view(lang: Option<&str>, code: String, p: &Pal) -> El {
    let mut card = col()
        .w_full()
        .gap(sc(4.0))
        .padding(sc(10.0))
        .radius(sc(6.0))
        .fill(p.rail)
        .border(1.0, p.hover);
    if let Some(l) = lang {
        card = card.child(text(l.to_owned()).font(style(11.0, 600.0)).color(p.muted));
    }
    let mut code_style = style(cfg_code_size(), 400.0);
    code_style.line_height = code_style.size * 1.4;
    let mut spans = Vec::new();
    if !code.is_empty() {
        spans.push(Span::new(0, code.len()).mono());
    }
    spans.extend(
        markdown::highlight_code(lang, &code)
            .into_iter()
            .map(|run| Span::new(run.start, run.end).color(code_color(run.kind, p))),
    );
    card.child(
        rich(code, spans)
            .font(code_style)
            .color(p.body)
            .w_full()
            .wrap_anywhere(),
    )
}

/// A message's text as blocks. `scope` tells its spoilers from others with the same words.
pub(super) fn prose(s: &State, scope: &str, content: &str, mentions: &[User], p: &Pal) -> Vec<El> {
    prose_led(s, scope, content, mentions, p, None)
}

/// [`prose`] starting with `lead`: inside the first block when that is plain text, so the text
/// wraps under it, otherwise on a line of its own above.
pub(super) fn prose_led(
    s: &State,
    scope: &str,
    content: &str,
    mentions: &[User],
    p: &Pal,
    mut lead: Option<&Lead>,
) -> Vec<El> {
    use markdown::Block;
    let line = |src: &str| markdown_el(s, scope, src, mentions, p);
    let mut alone = None;
    let mut out: Vec<El> = markdown::blocks(content)
        .into_iter()
        .filter_map(|block| {
            if matches!(&block, Block::Text(t) if t.is_empty()) {
                return None;
            }
            let led = lead.take();
            if !matches!(block, Block::Text(_)) {
                alone = alone.or(led);
            }
            Some(match block {
                Block::Text(t) => markdown_el_led(s, scope, &t, mentions, p, led),
                Block::Code { lang, body } => code_view(lang.as_deref(), body, p),
                Block::Heading(level, t) => {
                    let size = crate::config::get().font_size;
                    let size = size * [1.5, 1.25, 1.1][usize::from(level - 1).min(2)];
                    line(&t).font(style(size, 700.0)).color(p.text).pt(sc(4.0))
                }
                Block::Subtext(t) => line(&t).font(style(13.0, 400.0)).color(p.muted),
                Block::Quote(q) => row()
                    .role("blockquote")
                    .w_full()
                    .gap(sc(10.0))
                    .child(el().w(sc(4.0)).h_full().radius(sc(2.0)).fill(p.muted))
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .gap(sc(4.0))
                            .children(prose(s, scope, &q, mentions, p)),
                    ),
                Block::List(items) => col().w_full().gap(sc(2.0)).children(items.iter().map(|i| {
                    row()
                        .w_full()
                        .pl(sc(8.0 + 18.0 * i.depth as f32))
                        .gap(sc(8.0))
                        .child(text(i.marker.clone()).font(body_style()).color(p.muted))
                        .child(line(&i.text).grow(1.0).shrink())
                })),
            })
        })
        .collect();
    if let Some(l) = alone.or(lead) {
        out.insert(0, markdown_el_led(s, scope, "", mentions, p, Some(l)));
    }
    out
}

/// Covers something spoilered until it's pressed.
pub(super) fn cover(key: u64, p: &Pal) -> El {
    keyed(el())
        .key(format!("cover-{key}"))
        .role("button")
        .label(tr("Show spoiler"))
        .px(sc(14.0))
        .h(sc(44.0))
        .center()
        .radius(sc(8.0))
        .fill(p.rail)
        .reacts(p.selected)
        .child(text("SPOILER").font(style(13.0, 700.0)).color(p.text))
        .on_press(move |s: &mut State| s.uncover(key))
}

pub(super) fn scene_markdown(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let mut list = s.timeline.messages.take("20");
    list.truncate(1);
    list[0].content = "# Release day\n## What changed\n- Faster **startup**\n- New pickers\n  - emoji\n  - stickers\n1. Read the notes\n2. Try it\n-# Sent from a test build\nThe answer is ||forty-two||, and it shipped <t:1766700000:F>.\n>>> Quoted from here\n### on, with `code`\nand the rest.".into();
    s.timeline.messages.replace("20", list);
}

pub(super) fn scene_mentions(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.guilds.info_entry("100".into()).roles.push(crate::model::GuildRole {
        id: "500".into(),
        name: "Designers".into(),
        color: 0xe9_1e63,
        permissions: crate::guild::perm::ALL,
        ..Default::default()
    });
    let mut list = s.timeline.messages.take("20");
    list.truncate(2);
    list[1].content = "Hi <@9>, <@&500> meet in <#22>. Context: https://discord.com/channels/100/20/5 (and <#404> is gone).".into();
    s.timeline.messages.replace("20", list);
}

pub(super) fn scene_new_divider(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let mut list = s.timeline.messages.take("20");
    list.truncate(3);
    s.timeline.unread_from = Some(list[0].id.clone());
    s.timeline.messages.replace("20", list);
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use serde_json::json;

    fn commands(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<Cmd> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[test]
    fn only_discord_channel_links_are_followed_in_the_app() {
        assert_eq!(parse_link("https://discord.com/channels/1/2/3"), Some(("1", "2", Some("3"))));
        assert_eq!(parse_link("https://ptb.discord.com/channels/@me/2/"), Some(("@me", "2", None)));
        for url in [
            "https://discord.com.evil.io/channels/1/2",
            "https://discord.com/invite/x",
            "https://discord.com/channels/1/2/3/4",
            "https://discord.com/channels/1/x",
            "http://discord.com/channels/1/2",
        ] {
            assert_eq!(parse_link(url), None, "{url}");
        }
    }

    #[test]
    fn links_and_mentions_open_channels_messages_and_profiles() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.follow_link("mention:#22", &mut tx);
        assert_eq!(s.location.channel.as_deref(), Some("22"));
        commands(&mut rx);
        s.follow_link("https://discord.com/channels/100/20/77", &mut tx);
        assert_eq!(s.location.channel.as_deref(), Some("20"));
        assert!(commands(&mut rx).iter().any(|c| matches!(c, Cmd::OpenAround { message, .. } if message == "77")));
        s.follow_link("mention:@9", &mut tx);
        assert_eq!(s.people.profile().unwrap().display(), "Bob");
    }

    #[test]
    fn a_link_to_an_unlisted_thread_fetches_it_first() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.follow_link("https://discord.com/channels/100/555/77", &mut tx);
        let (id, request) = testing::next_call(&mut rx).unwrap();
        assert_eq!(request.path, "/channels/555");
        let thread = json!({"id": "555", "type": 11, "guild_id": "100", "parent_id": "20", "name": "Old"});
        s.answer_call(id, Ok(thread), &mut tx);
        assert_eq!(s.location.channel.as_deref(), Some("555"));
        s.follow_link("mention:#666", &mut tx);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Err("404".into()), &mut tx);
        assert_eq!(s.location.channel.as_deref(), Some("555"));
        assert!(s.overlays.toast.is_some());
    }

    #[test]
    fn a_spoiler_and_the_preview_of_its_link_show_together() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let text = "see ||https://x.io/a|| and https://y.io";
        let key = s.spoilered_link("m1", text, "https://x.io/a").unwrap();
        assert!(s.spoilered_link("m1", text, "https://y.io").is_none());
        s.follow_link(&format!("spoiler:{key}"), &mut tx);
        assert!(s.spoilered_link("m1", text, "https://x.io/a").is_none());
        assert!(s.spoilered_link("m2", text, "https://x.io/a").is_some(), "another message keeps its own");
        assert!(!s.spoiler_hidden("m1", text, 1));
    }

    fn numbered(ids: std::ops::Range<u64>) -> Vec<Message> {
        ids.map(|i| Message {
            id: i.to_string(),
            channel_id: "20".into(),
            author: demo_user("9", "Bob"),
            content: format!("message {i}\nsecond line"),
            timestamp: "2026-12-20T05:59:03+00:00".into(),
            ..Default::default()
        })
        .collect()
    }

    #[test]
    fn older_messages_load_near_the_top_and_the_view_stays_put() {
        let (mut s, mut rx) = testing::state();
        s.composing.take_reply();
        s.timeline.messages.replace("20".into(), numbered(1000..1050));
        s.timeline.history_loaded.insert("20".into());
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        let mut now = 0.0;
        let mut frames = |rt: &mut rune::Runtime<State>| {
            for _ in 0..30 {
                now += 1.0 / 30.0;
                rt.update(|s, tx| {
                    s.now = now;
                    s.reading_tick(tx);
                });
                rt.frame(1.0 / 30.0);
            }
        };
        let loads = |rx: &mut _| {
            let older = |c: &Cmd| matches!(c, Cmd::LoadOlder { before, .. } if before == "1000" || before == "950");
            commands(rx).iter().filter(|c| older(c)).count()
        };
        frames(&mut rt);
        assert_eq!(loads(&mut rx), 0, "opened at the bottom");
        rt.update(|_, tx| tx.scroll_to_instant("messages-20", 0.0, 100.0));
        frames(&mut rt);
        assert_eq!(loads(&mut rx), 1);
        let y = |rt: &rune::Runtime<State>| {
            let row = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("msg-1003"));
            row.expect("message row").rect[1]
        };
        let before = y(&rt);
        rt.update(|s, tx| {
            let older = Event::Older { channel: "20".into(), messages: numbered(950..1000), done: false };
            s.apply(older, tx);
        });
        frames(&mut rt);
        assert!((y(&rt) - before).abs() < 2.0, "{before} -> {}", y(&rt));
        assert_eq!(loads(&mut rx), 0, "one page per approach");
    }

    #[test]
    fn a_failed_page_waits_for_a_retry() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.timeline.history_loaded.insert("20".into());
        s.reading.near_top = true;
        s.now = 10.0;
        s.reading_tick(&mut tx);
        assert!(matches!(commands(&mut rx)[..], [Cmd::LoadOlder { .. }]));
        s.apply(Event::OlderFailed { channel: "20".into(), error: "offline".into() }, &mut tx);
        s.reading_tick(&mut tx);
        assert!(commands(&mut rx).is_empty() && !s.timeline.loading_older);
    }

    #[test]
    fn newer_messages_continue_to_the_present_without_gaps() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.timeline.messages.replace("20".into(), numbered(100..110));
        s.timeline.viewing_around = true;
        s.reading.near_bottom = true;
        s.now = 10.0;
        let mut live = numbered(900..901).remove(0);
        live.author = demo_user("9", "Bob");
        s.apply(Event::Message(live), &mut tx);
        assert_eq!(s.current_messages().last().unwrap().id, "109", "a live message would leave a gap");
        s.reading_tick(&mut tx);
        let (id, request) = testing::next_call(&mut rx).unwrap();
        assert_eq!(request.path, "/channels/20/messages?limit=50&after=109");
        let page = json!([{"id": "110", "channel_id": "20", "author": {"id": "9"}}, {"id": "900", "channel_id": "20", "author": {"id": "9"}}]);
        s.answer_call(id, Ok(page), &mut tx);
        assert!(!s.timeline.viewing_around);
        assert_eq!(s.current_messages().last().unwrap().id, "900");
    }

    #[test]
    fn the_divider_skips_my_messages_and_goes_when_read() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let me = s.session.me.clone().unwrap();
        let mut list = numbered(100..105);
        list[1].author = me;
        s.timeline.messages.replace("20".into(), list);
        s.timeline.unread_from = Some("100".into());
        assert_eq!(s.unread_divider(), Some(("102", 3)));
        s.mark_channel_read(&mut tx);
        assert_eq!(s.unread_divider(), None);
    }

    #[test]
    fn reading_follows_marker_changes_and_replaced_history() {
        let (mut s, _rx) = testing::state();
        let mut list = numbered(100..104);
        list[1].content = "<t:123:R>".into();
        s.timeline.messages.replace("20".into(), list);
        s.timeline.unread_from = Some("100".into());
        assert_eq!(s.unread_divider(), Some(("101", 3)));
        assert!(s.has_relative_times());
        s.timeline.unread_from = Some("102".into());
        assert_eq!(s.unread_divider(), Some(("103", 1)));
        s.timeline.messages.replace("20".into(), numbered(105..107));
        assert_eq!(s.unread_divider(), Some(("105", 2)));
        assert!(!s.has_relative_times());
    }

    #[test]
    fn resting_on_a_channel_fetches_it_once_and_opening_it_waits_for_that() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let fetched = |rx: &mut _| commands(rx).iter().filter(|c| matches!(c, Cmd::OpenChannel(id) if id == "22")).count();
        s.forget_history("22");
        s.hover_channel("22", true, &mut tx);
        s.hover_channel("22", false, &mut tx);
        s.now = 1.0;
        s.reading_tick(&mut tx);
        assert_eq!(fetched(&mut rx), 0, "the pointer only passed by");
        s.hover_channel("22", true, &mut tx);
        s.reading_tick(&mut tx);
        assert_eq!(fetched(&mut rx), 1);
        s.open_channel("22", &mut tx);
        assert_eq!(fetched(&mut rx), 0);
        s.unread.forget_latest("22");
        s.apply(Event::History { channel: "22".into(), messages: vec![] }, &mut tx);
        s.hover_channel("22", true, &mut tx);
        s.reading_tick(&mut tx);
        assert_eq!(fetched(&mut rx), 0, "it is there already");
    }

    #[test]
    fn an_empty_channel_says_whether_it_is_loading_failed_or_empty() {
        let (mut s, mut rx) = testing::state();
        s.forget_history("22");
        s.unread.forget_latest("22");
        s.open_channel("22", &mut Tx::default());
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        let says = |rt: &mut rune::Runtime<State>, words: &str| {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
            rt.elements().iter().any(|e| e.text.as_deref() == Some(words))
        };
        // Shapes in the place of the messages, named for screen readers.
        let waits = |rt: &mut rune::Runtime<State>| {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
            let all = rt.elements();
            let status = all.iter().find(|e| !e.exiting && e.label.as_deref() == Some("Loading messages…"));
            let shapes = |path: &str| all.iter().filter(|e| e.path.starts_with(path) && e.effective_fill.is_some() && e.opacity > 0.9 && e.visible[2] > 20.0 && e.visible[3] > 8.0).count();
            status.is_some_and(|e| e.busy && shapes(&e.path) > 10)
        };
        assert!(waits(&mut rt));
        rt.update(|s, tx| s.apply(Event::HistoryFailed { channel: "22".into(), error: "offline".into() }, tx));
        assert!(says(&mut rt, "Messages didn't load: offline") && !waits(&mut rt));
        commands(&mut rx);
        rt.update(|s, tx| s.open_channel("22", tx));
        assert!(commands(&mut rx).iter().any(|c| matches!(c, Cmd::OpenChannel(id) if id == "22")), "a retry asks again");
        assert!(waits(&mut rt));
        rt.update(|s, tx| s.apply(Event::History { channel: "22".into(), messages: vec![] }, tx));
        assert!(says(&mut rt, "No messages yet. Say hi!") && !waits(&mut rt));
    }

    #[test]
    fn a_long_history_builds_only_what_is_near_the_screen_and_opens_at_its_end() {
        let (mut s, _rx) = testing::state();
        s.timeline.messages.replace("20".into(), numbered(1000..3000));
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        rt.frame(1.0 / 60.0);
        assert!(rt.state.timeline.visible_messages.contains("2999"), "the first frame shows the newest");
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        let built = rt.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("msg-"))).count();
        assert!(built < 100, "{built} rows");
        rt.update(|s, tx| s.go_to_message("20", "1500", tx));
        for _ in 0..60 {
            rt.frame(1.0 / 30.0);
        }
        assert!(rt.state.timeline.visible_messages.contains("1500"), "a row that wasn't built is reached");
    }

    #[test]
    fn a_full_history_asks_for_no_more() {
        let (mut s, mut rx) = testing::state();
        s.timeline.messages.replace("20".into(), numbered(1..KEEP as u64 + 1));
        s.timeline.history_loaded.insert("20".into());
        s.reading.near_top = true;
        s.now = 10.0;
        s.reading_tick(&mut Tx::default());
        assert!(commands(&mut rx).is_empty());
    }
}
