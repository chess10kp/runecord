//! Discord's native keyboard shortcuts, for everything runecord can do.

pub(super) mod matching;

use super::*;
use crate::worker::sounds::{self, Sound};

pub(super) mod palette;

/// The Ctrl+/ list: sections of (keys, action).
const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Navigation",
        &[
            ("Ctrl+K / Ctrl+T", "Command palette (> commands, ! mentions, @ DMs, # channels, * servers)"),
            ("Ctrl+Alt+↑ / ↓", "Previous / next server"),
            ("Ctrl+Alt+→", "Switch between your server and DMs"),
            ("Ctrl+1 … 9", "DMs, then servers 1–8"),
            ("Alt+↑ / ↓", "Previous / next channel"),
            ("Alt+Shift+↑ / ↓", "Previous / next unread channel"),
            ("Ctrl+Alt+Shift+↑ / ↓", "Previous / next mention"),
            ("Alt+← / →", "Back / forward"),
            ("Ctrl+B", "Previous channel (empty message box)"),
            ("Ctrl+Shift+T", "New group DM"),
            ("Ctrl+I", "Inbox"),
            ("F6 / Shift+F6", "Next / previous part of the window"),
            ("Tab / Shift+Tab", "Next / previous control"),
            ("↑ / ↓", "Move through a list"),
            ("Shift+F10 / Menu", "Menu of the selected item"),
        ],
    ),
    (
        "Chat",
        &[
            ("Esc", "Close, cancel, or mark channel read"),
            ("Shift+Esc", "Mark server read"),
            ("PgUp / PgDn", "Scroll messages"),
            ("Shift+PgUp / PgDn", "Oldest unread / newest messages"),
            ("Ctrl+F", "Search this channel"),
            ("Ctrl+Shift+F", "Search the server"),
            ("Ctrl+P", "Pinned messages"),
            ("Ctrl+U", "Member list"),
            ("Ctrl+E", "Emoji picker"),
            ("Ctrl+G", "GIF picker"),
            ("Ctrl+O / Ctrl+Shift+U", "Upload a file"),
            ("Ctrl+Shift+L", "Copy channel link"),
            ("Ctrl+Shift+A", "Collapse / expand categories"),
            ("Ctrl+Alt+Shift+N", "New forum post"),
        ],
    ),
    (
        "Voice and screen share",
        &[
            ("Ctrl+Shift+M", "Toggle mute"),
            ("Ctrl+Shift+D", "Toggle deafen"),
            ("Ctrl+'", "Join / leave the open DM call"),
            ("Ctrl+Shift+E", "Disconnect from voice"),
            ("Ctrl+Shift+G", "Start / stop screen sharing"),
            ("Ctrl+Shift+W", "Watch / stop watching a live stream"),
            ("Ctrl+Enter", "Answer an incoming call"),
            ("Esc", "Decline an incoming call"),
        ],
    ),
    (
        "Message box",
        &[
            ("Enter / Shift+Enter", "Send / new line"),
            ("↑", "Edit your last message (empty box)"),
            ("Backspace", "Remove the last file (cursor at the start)"),
            ("Ctrl+B / I / U", "Bold / italic / underline selection"),
            ("Ctrl+Shift+S", "Strikethrough selection"),
            ("Shift+Tab", "Select messages"),
            ("/", "Commands"),
            ("↑ / ↓, Tab, Enter", "Pick a command suggestion"),
            ("/gif …", "Search GIFs; arrows or Tab, then Enter sends"),
        ],
    ),
    (
        "Selected message",
        &[
            ("↑ / ↓", "Previous / next message"),
            ("Tab", "Its links and buttons"),
            ("E", "Edit"),
            ("Backspace", "Delete (press twice)"),
            ("R", "Reply"),
            ("P", "Pin / unpin"),
            ("+", "Add reaction"),
            ("Ctrl+C", "Copy text"),
            ("Alt+Enter", "Mark unread"),
            ("Esc", "Back to the message box"),
        ],
    ),
    (
        "App",
        &[
            ("Ctrl+,", "Settings"),
            ("Ctrl+= / - / 0", "Zoom in / out / reset"),
            ("Ctrl+R", "Reload"),
            ("Ctrl+Shift+H / F1", "Help"),
            ("Ctrl+/", "This list"),
        ],
    ),
];

fn is_help_key(ev: &KeyEvent) -> bool {
    ev.is_command('/') || ev.is_command('?')
}

/// The zoom factor a key asks for; 0 resets.
fn zoom_factor(ev: &KeyEvent) -> Option<f32> {
    if ev.is_command('=') || ev.is_command('+') {
        Some(1.1)
    } else if ev.is_command('-') {
        Some(1.0 / 1.1)
    } else if ev.is_command('0') {
        Some(0.0)
    } else {
        None
    }
}

/// Wraps the selection in a markdown marker, or unwraps it. False without a selection.
fn toggle_marker(edit: &mut TextEdit, marker: &str) -> bool {
    let (a, b) = edit.range();
    if a == b {
        return false;
    }
    let n = marker.len();
    let (before, after) = (&edit.text[..a], &edit.text[b..]);
    let wrapped = if marker == "*" {
        // One or three stars on each side include italic; two are only bold.
        (before.len() - before.trim_end_matches('*').len()) % 2 == 1
            && (after.len() - after.trim_start_matches('*').len()) % 2 == 1
    } else {
        before.ends_with(marker) && after.starts_with(marker)
    };
    // Only the markers change, so a mention in the selection stays one.
    edit.undo_group(|edit| {
        if wrapped {
            edit.set_selection(b, b + n);
            edit.insert("");
            edit.set_selection(a - n, a);
            edit.insert("");
            edit.set_selection(a - n, b - n);
        } else {
            edit.set_selection(b, b);
            edit.insert(marker);
            edit.set_selection(a, a);
            edit.insert(marker);
            edit.set_selection(a + n, b + n);
        }
    });
    true
}

impl State {
    /// Window-wide keys, heard before the focused element. Returns true when the key is consumed.
    pub fn on_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        people::status::note_input();
        // Zoom: Ctrl+= / Ctrl++ in, Ctrl+- out, Ctrl+0 resets. Saved to the config file.
        if let Some(factor) = zoom_factor(ev) {
            let res = crate::config::update(|c| {
                c.scale = if factor == 0.0 {
                    1.0
                } else {
                    (c.scale * factor * 100.0).round() / 100.0
                }
            });
            self.overlays.notice = res.err();
            return true;
        }
        // From the topmost thing down, in the order they are drawn.
        if self.overlays.menu.is_some() {
            self.menu_key(ev, tx);
            return true;
        }
        // On the card of a call they are its keys, whatever is under it.
        if tx.focused_path().is_some_and(|path| path.split('/').any(|key| key == "ring-area")) && self.ring_key(ev) {
            return true;
        }
        if self.palette.shortcuts_open {
            match ev.key {
                Key::PageUp => tx.scroll_page("shortcuts-list", -1),
                Key::PageDown => tx.scroll_page("shortcuts-list", 1),
                _ if ev.key == Key::Escape || is_help_key(ev) => self.palette.shortcuts_open = false,
                _ => return false,
            }
            return true;
        }
        if self.palette.switcher.is_some() {
            return self.switcher_key(ev, tx);
        }
        if self.overlays.dialog.is_none()
            && let Some(taken) = self.viewer_key(ev, tx)
        {
            return taken;
        }
        if ev.key == Key::Escape && self.call_on_top() && self.leave_picture(tx) {
            return true;
        }
        if self.overlays.dialog.is_some() || !self.overlays.pages.is_empty() {
            // The chord that opens the settings closes them too.
            let again = ev.is_command(',') && self.overlays.dialog.is_none() && self.settings_page().is_some();
            if ev.key != Key::Escape && !again {
                return false;
            }
            if self.overlays.dialog.is_some() {
                self.dismiss_dialog(tx);
            } else {
                self.leave_page();
            }
            return true;
        }
        if self.palette.inbox.is_some() {
            let palette = ev.is_command('k');
            let close = ev.key == Key::Escape || ev.is_command('i');
            if close || palette {
                self.palette.inbox = None;
            }
            if !palette {
                return close;
            }
        }
        if ev.key == Key::Enter && self.is_idle(tx) && self.ring_key(ev) {
            return true;
        }
        // Typing in a field ends message selection.
        if tx.text_focused() {
            self.timeline.selected_message = None;
        }
        if ev.key == Key::Tab && !ev.mods.shift && self.search_tab(tx) {
            return true;
        }
        if self.composing.emoji_picker.is_none() && self.composing.gifs.is_none() && !self.sticker_picker_open()
            && (self.hint_key(ev, tx) || self.slash_key(ev, tx))
        {
            return true;
        }
        if ev.key == Key::Escape {
            return self.escape_key(ev.mods.shift, tx);
        }
        // A profile card is modal, but the quick switcher still opens over it.
        if self.location.screen != Screen::Main || (self.people.profile().is_some() && !ev.is_command('k')) {
            return false;
        }
        if let Key::Command(c) = ev.key {
            return self.command_key(c, ev, tx);
        }
        self.selection_key(ev, tx) || self.navigation_key(ev, tx) || self.composer_key(ev, tx)
    }

    /// Nothing is open over the chat and nothing is being written. The message box has the
    /// keyboard most of the time, so an empty one doesn't count.
    fn is_idle(&self, tx: &Tx) -> bool {
        self.people.profile().is_none()
            && self.composing.emoji_picker.is_none()
            && self.composing.gifs.is_none()
            && !self.sticker_picker_open()
            && self.composing.editing().is_none()
            && self.composing.draft().text.is_empty()
            && self.composing.attachments().is_empty()
            && (!tx.text_focused() || tx.focused() == Some("composer"))
    }

    /// Closes the topmost thing; with nothing open, declines a call that rings, else marks the
    /// channel read (Shift: the server).
    fn escape_key(&mut self, shift: bool, tx: &mut Tx) -> bool {
        if self.people.profile().is_some() {
            self.close_profile();
            return true;
        }
        if self.dismiss_picker(tx) {
            return true;
        }
        if self.composing.cancel_edit() {
            tx.focus("composer", false);
            return true;
        }
        if self.composing.dismiss_reply_or_delete() {
            return true;
        }
        if self.timeline.selected_message.take().is_some() {
            tx.focus("composer", false);
            return true;
        }
        if self.location.panel.is_some() {
            self.leave_panel(tx);
            return true;
        }
        if self.chat_behind() {
            self.return_to_chat(tx);
            return true;
        }
        if self.back_to_grid() {
            return true;
        }
        if self.thread_tools.writing_post() && !self.thread_tools.post_sending() {
            self.cancel_forum_post();
            return true;
        }
        if shift {
            self.mark_server_read()
        } else if self.is_idle(tx) && self.answer_incoming(false) {
            true
        } else {
            self.mark_channel_read(tx)
        }
    }

    /// Ctrl chords.
    fn command_key(&mut self, c: char, ev: &KeyEvent, tx: &mut Tx) -> bool {
        match (c, ev.mods.shift, ev.mods.alt) {
            ('m', true, false) => self.toggle_voice_mute(),
            ('d', true, false) => self.toggle_voice_deafen(),
            ('e', true, false) => self.disconnect_voice(),
            ('g', true, false) => self.ask_screen_share(tx),
            ('w', true, false) => self.toggle_stream_watch(),
            ('\'', false, false) => self.join_open_dm_call(),
            ('k', _, false) | ('t', false, false) => self.open_switcher(tx),
            ('t', true, false) => self.new_group_dm(tx),
            ('/' | '?', _, false) => self.palette.shortcuts_open = true,
            (',', false, false) => self.open_user_settings(),
            ('h', true, false) => self.open_help(tx),
            ('r', false, false) => self.reload(tx),
            ('p', false, false) => self.toggle_pins(tx),
            ('f', false, false) => self.search_channel(tx),
            ('f', true, false) => self.open_search(tx),
            ('e', false, false) => self.toggle_composer_emoji_picker(tx),
            ('g', false, false) if self.composer_available() => self.toggle_gif_picker(tx),
            // Input methods often take Ctrl+Shift+U for typing Unicode.
            ('o', false, false) | ('u', true, false) => self.pick_attachments(tx),
            ('u', false, false) => {
                if !self.format_selection("__") {
                    self.toggle_members();
                }
            }
            ('b', false, false) => {
                // Never leave a channel with text in the box: Enter would send it elsewhere.
                if !self.format_selection("**") && self.composing.draft().text.is_empty() {
                    self.return_to_previous_channel(tx);
                }
            }
            ('i', false, false) => {
                if !self.format_selection("*") {
                    self.open_inbox(tx);
                }
            }
            ('s', true, false) => return self.format_selection("~~"),
            ('l', true, false) => self.copy_channel_link(tx),
            ('a', true, false) => self.toggle_all_categories(),
            ('n', true, true) => self.new_forum_post(tx),
            ('c', false, false) => return self.copy_selected_message(tx),
            ('1'..='9', false, false) => self.jump_to_server(c as usize - '1' as usize, tx),
            _ => return false,
        }
        true
    }

    /// Keys acting on the keyboard-selected message.
    fn selection_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(id) = self.timeline.selected_message.clone() else {
            return false;
        };
        let plain = !ev.mods.cmd && !ev.mods.alt;
        match &ev.key {
            Key::Up if plain => self.step_selection(-1, tx),
            Key::Down if plain => self.step_selection(1, tx),
            Key::Enter if ev.mods.alt => self.mark_unread_from(&id),
            Key::Backspace | Key::Delete if plain => self.delete_message(&id),
            Key::Text(t) if plain => return self.message_action(&id, t, tx),
            _ => return false,
        }
        true
    }

    fn message_action(&mut self, id: &str, key: &str, tx: &mut Tx) -> bool {
        match key {
            "e" | "E" => {
                self.start_edit(id, tx);
                if self.composing.editing().is_some() {
                    self.timeline.selected_message = None;
                }
            }
            "r" | "R" => {
                if !self.is_read_only_channel() {
                    self.timeline.selected_message = None;
                    self.start_reply(id, tx);
                }
            }
            "p" | "P" => self.toggle_pin(id),
            "+" | "=" => {
                if !self.is_read_only_channel() {
                    self.toggle_emoji_picker(id, tx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Arrow and page chords.
    fn navigation_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let (cmd, alt, shift) = (ev.mods.cmd, ev.mods.alt, ev.mods.shift);
        let step: i32 = if matches!(ev.key, Key::Up | Key::PageUp) { -1 } else { 1 };
        match (&ev.key, cmd, alt, shift) {
            (Key::Up | Key::Down, false, true, false) => self.step_channel(step, tx),
            (Key::Up | Key::Down, false, true, true) => self.step_unread(step, false, tx),
            (Key::Up | Key::Down, true, true, true) => self.step_unread(step, true, tx),
            (Key::Up | Key::Down, true, true, false) => self.step_server(step, tx),
            (Key::Left, false, true, false) => self.travel(false, tx),
            (Key::Right, false, true, false) => self.travel(true, tx),
            (Key::Right, true, true, false) => self.toggle_server_and_dms(tx),
            (Key::PageUp, false, false, true) => self.jump_to_oldest_unread(tx),
            (Key::PageDown, false, false, true) => self.jump_to_present(tx),
            (Key::PageUp | Key::PageDown, false, false, false)
                if !self.chat_covered()
                    && self.location.channel.is_some()
                    && !self.current_channel().is_some_and(Channel::is_forum) =>
            {
                tx.scroll_page(self.list_key(), step)
            }
            (Key::Function(1), false, false, false) => self.open_help(tx),
            _ => return false,
        }
        true
    }

    /// Message-box keys: Up edits your last message, Shift+Tab selects messages, and typing with
    /// nothing focused goes to the box.
    fn composer_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let plain = !ev.mods.cmd && !ev.mods.alt;
        match &ev.key {
            Key::Up
                if plain
                    && self.composing.draft().focused
                    && self.composing.draft().text.is_empty()
                    && self.composing.attachments().is_empty() =>
            {
                self.edit_last_message(tx)
            }
            Key::Backspace if plain => self.backspace_file(),
            Key::Tab if plain && ev.mods.shift && self.composing.draft().focused => {
                let Some(id) = self.current_messages().last().map(|m| m.id.clone()) else {
                    return false;
                };
                self.select_message(id, tx);
                true
            }
            Key::Tab
                if plain
                    && !ev.mods.shift
                    && tx.focused().is_none()
                    && self.composer_available() =>
            {
                self.timeline.selected_message = None;
                tx.focus("composer", false);
                true
            }
            Key::Text(t)
                if plain
                    && self.takes_typing(tx, t)
                    && self.composer_available()
                    && !t.chars().any(char::is_control) =>
            {
                self.timeline.selected_message = None;
                self.composing.draft_mut().insert(t);
                tx.focus("composer", false);
                true
            }
            _ => false,
        }
    }

    /// Backspace with the caret before all text takes off the last file of the message being
    /// written or edited. Holding it to clear the text stops at the files.
    fn backspace_file(&mut self) -> bool {
        let held = self.composing.backspace_repeats();
        let at_start = |e: &TextEdit| !held && e.focused && e.range() == (0, 0) && !e.is_composing();
        if let Some(e) = self.composing.editing().filter(|e| at_start(&e.edit)) {
            let last = self
                .current_messages()
                .iter()
                .find(|m| m.id == e.id)
                .and_then(|m| m.attachments.iter().rev().find(|a| !e.removed.contains(&a.id)))
                .map(|a| a.id.clone());
            return last.is_some_and(|last| self.composing.drop_edit_file(last));
        }
        if at_start(self.composing.draft()) {
            return self.composing.pop_attachment();
        }
        false
    }

    pub(super) fn composer_available(&self) -> bool {
        self.location.screen == Screen::Main
            && !self.chat_covered()
            && self.current_channel().is_some_and(|c| !c.is_forum())
            && !self.is_read_only_channel()
    }

    pub(super) fn current_messages(&self) -> &[Message] {
        self.location.channel
            .as_ref()
            .and_then(|c| self.timeline.messages.get(c))
            .unwrap_or_default()
    }

    fn select_message(&mut self, id: String, tx: &mut Tx) {
        let key = format!("msg-{id}");
        tx.scroll_into_view(key.clone());
        tx.focus_when_shown(key, true);
        self.timeline.selected_message = Some(id);
    }

    /// Whether typed text goes to the message box: with nothing focused, or on a selected message,
    /// where Space still presses.
    fn takes_typing(&self, tx: &Tx, typed: &str) -> bool {
        match (tx.focused(), &self.timeline.selected_message) {
            (None, _) => true,
            (Some(key), Some(id)) => typed != " " && key.strip_prefix("msg-") == Some(id.as_str()),
            _ => false,
        }
    }

    /// Up/Down over messages; Down past the newest returns to the message box.
    fn step_selection(&mut self, step: i32, tx: &mut Tx) {
        let list = self.current_messages();
        let at = self
            .timeline.selected_message
            .as_ref()
            .and_then(|id| list.iter().position(|m| &m.id == id));
        let next = match at {
            Some(i) if step < 0 => Some(i.saturating_sub(1)),
            Some(i) => (i + 1 < list.len()).then_some(i + 1),
            None => list.len().checked_sub(1),
        };
        let next = next.map(|i| list[i].id.clone());
        self.composing.disarm_delete();
        match next {
            Some(id) => self.select_message(id, tx),
            None => {
                self.timeline.selected_message = None;
                tx.focus("composer", false);
            }
        }
    }

    fn edit_last_message(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self
            .current_messages()
            .iter()
            .rev()
            .find(|m| self.is_mine(m))
            .map(|m| m.id.clone())
        else {
            return false;
        };
        self.start_edit(&id, tx);
        tx.scroll_into_view(format!("msg-{id}"));
        true
    }

    pub(super) fn toggle_pin(&mut self, id: &str) {
        let Some((channel, pinned)) = self
            .current_messages()
            .iter()
            .find(|m| m.id == id)
            .map(|m| (m.channel_id.clone(), self.is_pinned(m)))
        else {
            return;
        };
        self.set_message_pin(&channel, id, !pinned);
    }

    fn copy_selected_message(&mut self, tx: &mut Tx) -> bool {
        match &self.timeline.selected_message {
            Some(id) => self.copy_message_text(id, tx),
            None => false,
        }
    }

    /// Copies a loaded message's text; false when it isn't loaded.
    pub(super) fn copy_message_text(&self, id: &str, tx: &mut Tx) -> bool {
        let Some(m) = self.current_messages().iter().find(|m| m.id == id) else {
            return false;
        };
        tx.copy(m.content.clone());
        true
    }

    /// Alt+Enter: the channel is unread from this message on.
    pub(super) fn mark_unread_from(&mut self, id: &str) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        let list = self.current_messages();
        let Some(at) = list.iter().position(|m| m.id == id) else {
            return;
        };
        // The read marker goes just before the message: the previous one, or its snowflake - 1.
        let before = match list[..at].iter().rev().find(|m| !m.is_ephemeral()) {
            Some(previous) => previous.id.clone(),
            None => id
                .parse::<u64>()
                .map_or_else(|_| "0".into(), |n| n.saturating_sub(1).to_string()),
        };
        let dm = self.location.guild.as_deref() == Some(DMS);
        let mentions = list[at..]
            .iter()
            .filter(|m| !self.is_mine(m) && (dm || self.mentions_me(m)))
            .count() as u64;
        self.unread.mark_unread_by_hand(&channel, &before, mentions);
        self.timeline.unread_from = Some(before.clone());
        self.cmd(Cmd::MarkUnread {
            channel,
            message: before,
            mentions,
        });
    }

    /// Opens a visited channel, switching server if needed.
    fn open_visit(&mut self, visit: Visit, tx: &mut Tx) {
        if self.location.guild.as_deref() != Some(&visit.guild) {
            self.open_guild(&visit.guild);
        }
        self.open_channel(&visit.channel, tx);
        tx.focus("composer", false);
    }

    /// Alt+Left/Right through this session's visits, skipping channels no longer known.
    pub(super) fn travel(&mut self, forward: bool, tx: &mut Tx) {
        while let Some(visit) = if forward {
            self.navigation.forward()
        } else {
            self.navigation.back()
        } {
            if self.channel(&visit.channel).is_some() {
                self.open_visit(visit, tx);
                return;
            }
        }
    }

    fn return_to_previous_channel(&mut self, tx: &mut Tx) {
        let previous = self
            .navigation
            .recents()
            .iter()
            .find(|v| {
                Some(v.channel.as_str()) != self.location.channel.as_deref()
                    && self.channel(&v.channel).is_some()
            })
            .cloned();
        if let Some(visit) = previous {
            self.open_visit(visit, tx);
        }
    }

    /// `guild`'s openable channels in sidebar order, hiding those in `collapsed` categories.
    pub(super) fn navigable<'a>(&'a self, guild: &str, collapsed: &HashSet<String>) -> Vec<&'a Channel> {
        if guild == DMS {
            self.location.dms.iter().collect()
        } else {
            let chans = self.channels.get(guild).unwrap_or_default();
            sidebar_order(chans, collapsed)
                .into_iter()
                .filter(|c| c.is_textual() && self.visible(c))
                .collect()
        }
    }

    /// Alt+Up/Down: the previous or next channel in the sidebar, wrapping.
    fn step_channel(&mut self, step: i32, tx: &mut Tx) {
        let Some(guild) = self.location.guild.clone().filter(|g| g != FRIENDS) else {
            return;
        };
        let list = self.navigable(&guild, self.guilds.collapsed());
        if list.is_empty() {
            return;
        }
        // A thread counts as its parent channel.
        let at = self.location.channel.as_deref().and_then(|id| {
            let id = self
                .channel(id)
                .filter(|c| c.is_thread())
                .and_then(|c| c.parent_id.as_deref())
                .unwrap_or(id);
            list.iter().position(|c| c.id == id)
        });
        let next = match at {
            Some(i) => (i as i32 + step).rem_euclid(list.len() as i32) as usize,
            None if step > 0 => 0,
            None => list.len() - 1,
        };
        let channel = list[next].id.clone();
        self.open_visit(Visit { guild, channel }, tx);
    }

    /// Alt+Shift+Up/Down (with Ctrl, mentions only): the previous or next unread channel across
    /// DMs and every server, skipping muted ones.
    fn step_unread(&mut self, step: i32, mentions_only: bool, tx: &mut Tx) {
        // Unread channels in collapsed categories still count.
        let everything = HashSet::new();
        let all: Vec<(&str, &Channel)> = std::iter::once(DMS)
            .chain(self.guilds.list().iter().map(|g| g.id.as_str()))
            .flat_map(|g| {
                self.navigable(g, &everything)
                    .into_iter()
                    .map(move |c| (g, c))
            })
            .collect();
        if all.is_empty() {
            return;
        }
        let len = all.len() as i32;
        let start = match all
            .iter()
            .position(|(_, c)| Some(c.id.as_str()) == self.location.channel.as_deref())
        {
            Some(i) => i as i32,
            // Nothing open: begin at the current server.
            None => {
                let here = all
                    .iter()
                    .position(|(g, _)| Some(*g) == self.location.guild.as_deref())
                    .unwrap_or(0);
                here as i32 - step.max(0)
            }
        };
        let visit = (1..=len)
            .map(|n| all[(start + n * step).rem_euclid(len) as usize])
            .find(|(_, c)| {
                Some(c.id.as_str()) != self.location.channel.as_deref()
                    && !self.is_muted_channel(c)
                    && if mentions_only {
                        self.has_mention(c) || c.is_dm() && self.has_unread(c)
                    } else {
                        self.has_unread(c)
                    }
            })
            .map(|(guild, c)| Visit {
                guild: guild.to_owned(),
                channel: c.id.clone(),
            });
        if let Some(visit) = visit {
            self.open_visit(visit, tx);
        }
    }

    /// Ctrl+Alt+Up/Down: the server above or below in the rail, with DMs on top.
    fn step_server(&mut self, step: i32, tx: &mut Tx) {
        let order: Vec<&str> = std::iter::once(DMS)
            .chain(self.guilds.list().iter().map(|g| g.id.as_str()))
            .collect();
        let at = self
            .location.guild
            .as_deref()
            .and_then(|g| order.iter().position(|x| *x == g))
            .unwrap_or(0);
        let next = order[(at as i32 + step).rem_euclid(order.len() as i32) as usize].to_owned();
        self.visit_guild(&next, tx);
        tx.focus("composer", false);
    }

    /// Ctrl+1 is DMs (Home), Ctrl+2..9 the first eight servers.
    fn jump_to_server(&mut self, n: usize, tx: &mut Tx) {
        let id = match n.checked_sub(1) {
            None => DMS.to_owned(),
            Some(i) => match self.guilds.list().get(i) {
                Some(g) => g.id.clone(),
                None => return,
            },
        };
        self.visit_guild(&id, tx);
        tx.focus("composer", false);
    }

    fn toggle_server_and_dms(&mut self, tx: &mut Tx) {
        let target = if self.location.guild.as_deref().is_some_and(|g| g != DMS && g != FRIENDS) {
            DMS.to_owned()
        } else {
            let last = self
                .navigation
                .recents()
                .iter()
                .map(|v| v.guild.as_str())
                .find(|g| *g != DMS);
            match last.or_else(|| self.guilds.list().first().map(|g| g.id.as_str())) {
                Some(g) => g.to_owned(),
                None => return,
            }
        };
        self.visit_guild(&target, tx);
        tx.focus("composer", false);
    }

    /// Records `ids` that are unread as being acknowledged, pairing each with its newest message.
    fn unread_reads(&mut self, ids: impl IntoIterator<Item = String>) -> Vec<(String, String)> {
        let mut reads = Vec::new();
        for id in ids {
            if let Some(message) = self.unread.begin_read(&id) {
                reads.push((id, message));
            }
        }
        reads
    }

    /// Esc: show the newest messages and mark the channel read.
    pub(super) fn mark_channel_read(&mut self, tx: &mut Tx) -> bool {
        let Some(channel) = self.location.channel.clone() else {
            return false;
        };
        self.unread.clear_manual();
        self.timeline.unread_from = None;
        self.jump_to_present(tx);
        for (channel, message) in self.unread_reads([channel]) {
            self.cmd(Cmd::Ack { channel, message });
        }
        true
    }

    /// Shift+Esc: mark every channel and post of the server (or every DM) read.
    fn mark_server_read(&mut self) -> bool {
        let Some(guild) = self.location.guild.clone().filter(|g| g != FRIENDS) else {
            return false;
        };
        let ids = self.guild_channel_ids(&guild);
        self.unread.clear_manual();
        self.mark_read(ids);
        true
    }

    /// Every channel and loaded thread of a server, or every DM.
    pub(super) fn guild_channel_ids(&self, guild: &str) -> Vec<String> {
        if guild == DMS {
            return self.location.dms.iter().map(|c| c.id.clone()).collect();
        }
        self.channels
            .get(guild)
            .into_iter()
            .flatten()
            .flat_map(|c| {
                std::iter::once(&c.id)
                    .chain(self.thread_tools.active(&c.id).iter().map(|t| &t.id))
            })
            .cloned()
            .collect()
    }

    pub(super) fn mark_read(&mut self, ids: impl IntoIterator<Item = String>) {
        let reads = self.unread_reads(ids);
        if !reads.is_empty() {
            self.cmd(Cmd::AckBulk(reads));
        }
    }

    /// Shift+PageUp: the first message that was unread when the channel was opened.
    pub(super) fn jump_to_oldest_unread(&mut self, tx: &mut Tx) {
        let (Some(channel), Some(marker)) = (self.location.channel.clone(), self.timeline.unread_from.clone()) else {
            return;
        };
        let list = self.current_messages();
        let boundary_loaded = self.timeline.exhausted.contains(&channel)
            || list
                .first()
                .is_some_and(|m| !snowflake_cmp(&m.id, &marker).is_gt());
        if boundary_loaded {
            if let Some(m) = list.iter().find(|m| snowflake_cmp(&m.id, &marker).is_gt()) {
                tx.scroll_into_view(format!("msg-{}", m.id));
            }
        } else {
            let guild = self.location.guild.clone();
            self.jump_to_message(&channel, &marker, guild.as_deref());
        }
    }

    /// Shift+PageDown: the newest messages, reloading if the view was around an older one.
    pub(super) fn jump_to_present(&mut self, tx: &mut Tx) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        if self.timeline.viewing_around {
            self.timeline.messages.remove(&channel);
            self.timeline.history_loaded.remove(&channel);
            self.timeline.exhausted.remove(&channel);
            self.open_channel(&channel, tx);
        } else {
            self.scroll_to_newest(tx);
        }
    }

    fn toggle_pins(&mut self, tx: &mut Tx) {
        self.toggle_panel(ChannelPanel::Pins, State::open_pins, tx);
    }

    /// Ctrl+F: search only the open channel. (Ctrl+Shift+F searches the whole server.)
    fn search_channel(&mut self, tx: &mut Tx) {
        if self.location.channel.is_some() {
            self.open_search(tx);
            self.search.limit_to_channel();
        }
    }

    pub(super) fn toggle_composer_emoji_picker(&mut self, tx: &mut Tx) {
        if self.composing.emoji_picker.as_ref().is_some_and(|p| p.message.is_none()) {
            self.close_emoji_picker(tx);
        } else if self.composer_available() {
            self.show_emoji_picker(None, tx);
        }
    }

    /// Wraps (or unwraps) the selection of the focused message or edit box in a markdown marker.
    fn format_selection(&mut self, marker: &str) -> bool {
        let Some(edit) = self.composing.focused_box() else {
            return false;
        };
        toggle_marker(edit, marker)
    }

    /// Ctrl+Shift+T: pick friends for a group DM on the Friends page.
    fn new_group_dm(&mut self, tx: &mut Tx) {
        self.visit_guild(FRIENDS, tx);
        if !self.people.friends_loaded() {
            self.load_friends();
        }
    }

    fn new_forum_post(&mut self, tx: &mut Tx) {
        self.start_forum_post();
        if self.thread_tools.writing_post() {
            tx.focus_when_shown("forum-post-title", false);
        }
    }
    pub(super) fn voice_state(&self, guild: Option<String>, channel: Option<String>, mute: bool, deaf: bool) -> bool {
        let self_video = self.voice_call.camera_for(channel.as_deref());
        self.session.worker.as_ref().is_some_and(|worker| worker.cmds.send(Cmd::VoiceStateUpdate {
            guild,
            channel,
            self_mute: mute,
            self_deaf: deaf,
            self_video,
        }).is_ok())
    }

    /// Our call's server and channel, to send our voice state for.
    pub(super) fn voice_place(&self) -> (Option<String>, Option<String>) {
        (self.voice_call.guild().map(str::to_owned), self.voice_call.channel().map(str::to_owned))
    }

    pub(super) fn toggle_voice_mute(&mut self) {
        if !self.voice_call.is_connected() { return; }
        let mute = !self.voice_call.muted();
        let (guild, channel) = self.voice_place();
        if self.voice_state(guild, channel, mute, self.voice_call.deafened()) {
            self.voice_call.set_muted(mute);
            sounds::play(if mute { Sound::Mute } else { Sound::Unmute });
        }
    }

    pub(super) fn toggle_voice_deafen(&mut self) {
        if !self.voice_call.is_connected() { return; }
        let deaf = !self.voice_call.deafened();
        let (guild, channel) = self.voice_place();
        if self.voice_state(guild, channel, self.voice_call.muted(), deaf) {
            self.voice_call.set_deafened(deaf);
            sounds::play(if deaf { Sound::Deafen } else { Sound::Undeafen });
        }
    }

    pub(super) fn disconnect_voice(&mut self) {
        if self.voice_call.is_connected() {
            let (guild, _) = self.voice_place();
            self.voice_state(guild, None, self.voice_call.muted(), self.voice_call.deafened());
        }
    }

    pub(super) fn join_voice_channel(&mut self, guild: Option<String>, channel: String) {
        if self.voice_call.is_in(&channel) {
            self.disconnect_voice();
        } else {
            self.voice_call.set_camera(false);
            self.voice_state(guild, Some(channel), self.voice_call.muted(), self.voice_call.deafened());
        }
    }

    pub(super) fn join_open_dm_call(&mut self) {
        if self.location.guild.as_deref() != Some(DMS) {
            return;
        }
        let Some(channel) = self.location.channel.clone() else { return; };
        let available = self.voice_call.is_in(&channel) || self.voice_call.anyone_in(&channel);
        if available {
            self.join_voice_channel(None, channel);
        }
    }

    pub(super) fn toggle_screen_share(&self) {
        let ((Some(guild), Some(channel)), Some(worker)) = (self.voice_place(), self.session.worker.as_ref()) else { return; };
        let command = if self.voice_call.sharing() {
            let user = self.session.me.as_ref().map_or("", |me| me.id.as_str());
            Cmd::StopBroadcast { stream_key: format!("guild:{guild}:{channel}:{user}") }
        } else {
            Cmd::StartBroadcast { guild, channel }
        };
        let _ = worker.cmds.send(command);
    }

    pub(super) fn toggle_watch_key(&mut self, key: &str) {
        let Some(worker) = self.session.worker.as_ref() else { return; };
        if self.voice_call.watching() == Some(key) {
            self.voice_call.watch(None);
            let _ = worker.cmds.send(Cmd::StopWatching { stream_key: key.to_owned() });
        } else {
            self.voice_call.watch(Some(key.to_owned()));
            let _ = worker.cmds.send(Cmd::WatchStream { stream_key: key.to_owned() });
        }
    }

    pub(super) fn toggle_stream_watch(&mut self) {
        let (Some(channel), Some(guild)) = (self.voice_call.channel(), self.voice_call.guild()) else {
            return;
        };
        let me = self.session.me.as_ref().map(|me| me.id.as_str());
        let Some(user) = self.voice_call.sharers_in(channel).find(|user| Some(user.as_str()) != me) else { return; };
        let key = format!("guild:{guild}:{channel}:{user}");
        self.toggle_watch_key(&key);
    }

    fn channel_link(&self) -> Option<String> {
        let (guild, channel) = (self.location.guild.as_deref()?, self.location.channel.as_deref()?);
        let guild = if guild == DMS { "@me" } else { guild };
        Some(format!("https://discord.com/channels/{guild}/{channel}"))
    }

    fn copy_channel_link(&mut self, tx: &mut Tx) {
        if let Some(link) = self.channel_link() {
            tx.copy(link);
        }
    }

    pub(super) fn copy_message_link(&self, id: &str, tx: &mut Tx) {
        if let Some(link) = self.channel_link() {
            tx.copy(format!("{link}/{id}"));
        }
    }

    /// Ctrl+Shift+A: collapse every category of the server, or expand them all.
    fn toggle_all_categories(&mut self) {
        let Some(chans) = self.location.guild.as_ref().and_then(|g| self.channels.get(g)) else {
            return;
        };
        let categories = chans.iter().filter(|c| c.is_category()).map(|c| &c.id);
        if categories.clone().all(|id| self.guilds.collapsed().contains(id)) {
            self.guilds.expand(categories);
        } else {
            self.guilds.collapse(categories.cloned());
        }
    }

    fn open_help(&mut self, tx: &mut Tx) {
        if let Err(e) = tx.open_url(env!("CARGO_PKG_REPOSITORY")) {
            self.overlays.notice = Some(tf!("Could not open help: {e}", e = e));
        }
    }

    /// Ctrl+R: fetch everything again and reconnect, as reloading Discord does.
    fn reload(&mut self, tx: &mut Tx) {
        if self.session.me.is_none() {
            return;
        }
        self.cmd(Cmd::Reload);
        // The old gateway session goes away, and any call here with it.
        self.end_call();
        self.apply(Event::Online(false), tx);
        self.overlays.notice = None;
        self.timeline.messages.clear();
        self.timeline.history_loaded.clear();
        self.reading.fetching.clear();
        self.timeline.exhausted.clear();
        self.timeline.loading_older = false;
        self.thread_tools.forget_lists();
        self.unread.abandon_acks();
        self.session.subscribed = None;
        self.session.ready_seen = false;
        self.timeline.stale_history = None;
        self.guilds.clear_members();
        self.guilds.clear_emojis();
        self.forget_commands();
        // Failed image downloads get another try.
        self.assets.images.forget_undelivered();
        if let Some(guild) = self.location.guild.clone().filter(|g| g != DMS && g != FRIENDS) {
            self.cmd(Cmd::OpenGuild(guild.clone()));
            self.request_guild_emojis(&guild);
        }
        if let Some(channel) = self.location.channel.clone() {
            self.open_channel(&channel, tx);
        }
    }
}

/// Every shortcut, under its section's name.
pub(super) fn help_rows(p: &Pal) -> impl Iterator<Item = El> {
    HELP.iter().flat_map(move |&(section, keys)| {
        let name = row().w_full().pt(sc(10.0)).child(text(tr(section)).font(style(12.0, 700.0)).color(p.muted));
        std::iter::once(name).chain(keys.iter().map(move |&(combo, action)| {
            row()
                .w_full()
                .min_h(sc(22.0))
                .gap(sc(12.0))
                .center_y()
                .child(text(tr(action)).font(style(14.0, 400.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).wrap())
                .child(text(combo).font(style(12.0, 600.0)).color(p.muted))
        }))
    })
}

pub(super) fn help_view(dark: bool, viewport_height: f32) -> El {
    let p = pal(crate::config::get().theme, dark);
    let close = icons::icon_button("shortcuts-close", tr("Close"), &icons::CLOSE, false, &p, |s, _| s.palette.shortcuts_open = false);
    let head = row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .child(text(tr("Keyboard shortcuts")).font(style(18.0, 700.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).wrap())
        .child(close);
    let list = col()
        .w_full()
        .gap(sc(4.0))
        .padding(sc(16.0))
        .child(head)
        .children(help_rows(&p));
    let panel = col()
        .key("shortcuts-list")
        .w_full()
        .max_w(sc(520.0))
        .max_h((viewport_height - sc(80.0)).max(0.0))
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .scroll(ScrollSpec::default())
        .child(list)
        .slim_bar(&p);
    layer(col())
        .key("shortcuts")
        .role("dialog")
        .label(tr("Keyboard shortcuts"))
        .modal_trap()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.55))
        .items_center()
        .pt(sc(40.0))
        .px(sc(16.0))
        .child(panel.on_background_press(|_: &mut State| {}))
        .on_press(|s: &mut State| s.palette.shortcuts_open = false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// `mods`: any of c (Ctrl), a (Alt), s (Shift).
    pub(super) fn key(k: Key, mods: &str) -> KeyEvent {
        let mut ev = KeyEvent {
            key: k,
            mods: Default::default(),
        };
        ev.mods.cmd = mods.contains('c');
        ev.mods.ctrl = ev.mods.cmd;
        ev.mods.alt = mods.contains('a');
        ev.mods.shift = mods.contains('s');
        ev
    }

    fn typed(c: &str) -> KeyEvent {
        key(Key::Text(c.into()), "")
    }

    pub(super) fn ctrl(c: char) -> KeyEvent {
        key(Key::Command(c), "c")
    }

    fn channel(id: &str, name: &str, position: i32) -> Channel {
        Channel {
            id: id.into(),
            name: Some(name.into()),
            position,
            ..Default::default()
        }
    }

    /// The main scene (Rune Club, #general open) plus a Rust Lang server, a DM and a command sink.
    pub(super) fn state() -> (State, UnboundedReceiver<Cmd>) {
        let (cmds, rx) = tokio::sync::mpsc::unbounded_channel();
        let (_, events) = std::sync::mpsc::channel();
        let mut s = State::default();
        scene_main(&mut s);
        s.session.worker = Some(Handle { cmds, events });
        s.composing.take_reply();
        s.location.dms = vec![Channel {
            id: "7".into(),
            kind: 1,
            recipients: vec![demo_user("9", "Bob")],
            ..Default::default()
        }];
        s.channels.replace(
            "101",
            vec![channel("40", "help", 0), channel("41", "general", 1)],
        );
        (s, rx)
    }

    pub(super) fn sent(rx: &mut UnboundedReceiver<Cmd>) -> Vec<Cmd> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    pub(super) fn at(s: &State) -> (&str, &str) {
        (
            s.location.guild.as_deref().unwrap_or(""),
            s.location.channel.as_deref().unwrap_or(""),
        )
    }

    #[test]
    fn switcher_searches_unopened_servers_and_ranks_visits_first() {
        let (mut s, _rx) = state();
        let mut tx = Tx::default();
        let rust = s.channels.remove("101").unwrap();
        s.apply(
            Event::Ready {
                private_channels: vec![],
                read_states: vec![],
                guild_channels: vec![("101".into(), rust)],
            },
            &mut tx,
        );
        s.open_channel("20", &mut tx);
        let find = |s: &mut State, q: &str| {
            s.palette.switcher.as_mut().expect("switcher open").query.text = q.into();
            s.switcher_entries()
                .iter()
                .map(|e| (e.label.clone(), e.hint.clone()))
                .collect::<Vec<_>>()
        };
        let pair = |label: &str, hint: &str| (label.to_owned(), hint.to_owned());
        let enter = key(Key::Enter, "");

        assert!(s.on_key(&ctrl('k'), &mut tx));
        assert_eq!(find(&mut s, "rust gen"), [pair("general", "Rust Lang")]);
        assert!(s.on_key(&enter, &mut tx));
        assert_eq!(at(&s), ("101", "41"));

        // The channel just left comes first; the open one is not offered.
        s.on_key(&ctrl('k'), &mut tx);
        let recent = find(&mut s, "");
        assert_eq!(recent[0], pair("general", "Rune Club"));
        assert!(!recent.contains(&pair("general", "Rust Lang")));
        s.on_key(&enter, &mut tx);
        assert_eq!(at(&s), ("100", "20"));

        s.on_key(&ctrl('k'), &mut tx);
        assert_eq!(find(&mut s, "#help"), [pair("help", "Rust Lang")]);
        assert_eq!(find(&mut s, "@bob"), [pair("Bob", "Direct Message")]);
        assert_eq!(find(&mut s, "*rust"), [pair("Rust Lang", "Server")]);
        // Picking a server returns to the channel last visited there.
        s.on_key(&enter, &mut tx);
        assert_eq!(at(&s), ("101", "41"));
    }

    #[test]
    fn arrow_and_number_chords_walk_channels_history_servers_and_unread() {
        let (mut s, _rx) = state();
        let mut tx = Tx::default();
        s.open_channel("20", &mut tx);
        let mut press = |s: &mut State, ev: KeyEvent| {
            assert!(s.on_key(&ev, &mut tx), "{ev:?} not handled");
        };
        // Alt+Up/Down follow the sidebar, skipping categories and voice, and wrap.
        for expected in ["22", "23", "20"] {
            press(&mut s, key(Key::Down, "a"));
            assert_eq!(at(&s), ("100", expected));
        }
        press(&mut s, key(Key::Up, "a"));
        assert_eq!(at(&s), ("100", "23"));

        // Alt+Left/Right go back and forward; Ctrl+B flips between the last two channels.
        for (arrow, expected) in [(Key::Left, "20"), (Key::Left, "23"), (Key::Right, "20")] {
            press(&mut s, key(arrow, "a"));
            assert_eq!(at(&s), ("100", expected));
        }
        press(&mut s, ctrl('b'));
        assert_eq!(at(&s), ("100", "23"));
        press(&mut s, ctrl('b'));
        s.composing.draft_mut().insert("unsent");
        press(&mut s, ctrl('b'));
        assert_eq!(at(&s), ("100", "20"), "a draft keeps Ctrl+B from leaving");
        *s.composing.draft_mut() = TextEdit::default();

        // Ctrl+1..9 and Ctrl+Alt+Up/Down move through the rail, with DMs on top.
        press(&mut s, ctrl('3'));
        assert_eq!(s.location.guild.as_deref(), Some("101"));
        for (arrow, expected) in [(Key::Down, "102"), (Key::Down, DMS), (Key::Up, "102")] {
            press(&mut s, key(arrow, "ca"));
            assert_eq!(s.location.guild.as_deref(), Some(expected));
        }
        // Ctrl+Alt+Right flips between DMs and the last server, restoring its channel.
        press(&mut s, key(Key::Right, "ca"));
        assert_eq!(s.location.guild.as_deref(), Some(DMS));
        press(&mut s, key(Key::Right, "ca"));
        assert_eq!(at(&s), ("101", "40"));

        // Alt+Shift finds unread channels across servers; adding Ctrl, only mentions.
        s.unread.clear_unread();
        s.unread.clear_mentioned();
        s.unread.set_unread("41");
        s.unread.set_unread("7");
        s.unread.set_mentioned("7");
        press(&mut s, key(Key::Down, "as"));
        assert_eq!(at(&s), ("101", "41"));
        press(&mut s, key(Key::Down, "as"));
        assert_eq!(at(&s), (DMS, "7"));
        s.unread.clear_mentioned();
        s.unread.set_mentioned("22");
        press(&mut s, key(Key::Up, "cas"));
        assert_eq!(at(&s), ("100", "22"));
    }

    #[test]
    fn escape_closes_things_then_marks_read_and_shift_escape_reads_the_server() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        for (channel, latest) in [("20", "15"), ("22", "25"), ("23", "27")] {
            s.unread.set_latest(channel, latest);
            s.unread.set_unread(channel);
        }
        s.composing.reply_to("12".into());
        let esc = key(Key::Escape, "");
        assert!(s.on_key(&esc, &mut tx));
        assert!(s.composing.replying().is_none() && sent(&mut rx).is_empty(), "Esc only cancels the reply");
        s.on_key(&esc, &mut tx);
        assert!(matches!(sent(&mut rx).as_slice(),
            [Cmd::Ack { channel, message }] if channel == "20" && message == "15"));
        s.on_key(&key(Key::Escape, "s"), &mut tx);
        assert!(matches!(sent(&mut rx).as_slice(), [Cmd::AckBulk(reads)]
            if reads.iter().map(|(c, m)| (c.as_str(), m.as_str())).eq([("22", "25"), ("23", "27")])));
    }

    #[test]
    fn shift_tab_selects_messages_for_single_key_actions() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        let shift_tab = key(Key::Tab, "s");
        let select_newest = |s: &mut State, tx: &mut Tx| {
            s.composing.draft_mut().focused = true;
            assert!(s.on_key(&shift_tab, tx));
            s.composing.draft_mut().focused = false;
        };
        let backspace = key(Key::Backspace, "");
        let up = key(Key::Up, "");

        select_newest(&mut s, &mut tx);
        assert_eq!(s.timeline.selected_message.as_deref(), Some("15"));
        s.on_key(&typed("p"), &mut tx);
        assert!(matches!(sent(&mut rx).as_slice(),
            [Cmd::SetPin { message, pinned: true, .. }] if message == "15"));
        s.on_key(&backspace, &mut tx);
        assert!(sent(&mut rx).is_empty(), "the first press only arms delete");
        s.on_key(&backspace, &mut tx);
        assert!(matches!(sent(&mut rx).as_slice(),
            [Cmd::DeleteMessage { id, .. }] if id == "15"));
        s.on_key(&typed("e"), &mut tx);
        assert_eq!(s.composing.editing().map(|e| e.id.as_str()), Some("15"));
        assert!(s.timeline.selected_message.is_none());

        s.composing.cancel_edit();
        select_newest(&mut s, &mut tx);
        s.on_key(&up, &mut tx);
        s.on_key(&up, &mut tx);
        s.on_key(&typed("e"), &mut tx);
        assert!(s.composing.editing().is_none(), "someone else's message can't be edited");
        assert_eq!(s.timeline.selected_message.as_deref(), Some("13"));

        // Alt+Enter: unread from here, and a late ack of the newest message doesn't re-read it.
        sent(&mut rx);
        s.unread.set_latest("20", "15");
        s.on_key(&key(Key::Enter, "a"), &mut tx);
        assert!(matches!(sent(&mut rx).as_slice(),
            [Cmd::MarkUnread { channel, message, mentions: 1 }] if channel == "20" && message == "12"));
        s.apply(
            Event::Acked {
                channel: "20".into(),
                message: "15".into(),
            },
            &mut tx,
        );
        assert_eq!(s.unread.read_marker("20"), Some("12"));
        assert!(s.unread.is_unread("20") && s.unread.is_mentioned("20"));

        s.on_key(&typed("r"), &mut tx);
        assert_eq!(s.composing.replying(), Some("13"));
        assert!(s.timeline.selected_message.is_none());
    }

    #[test]
    fn backspace_before_the_text_takes_off_the_last_file() {
        let (mut s, _rx) = state();
        let mut tx = Tx::default();
        let backspace = key(Key::Backspace, "");
        let file = |id: &str| crate::model::Attachment { id: id.into(), ..Default::default() };
        s.timeline.messages.update("20", "15", |mine| mine.attachments = vec![file("1"), file("2")]).unwrap();
        s.composing.draft_mut().focused = true;
        s.on_key(&key(Key::Up, ""), &mut tx);
        s.composing.draft_mut().focused = false;
        let press = |s: &mut State, tx: &mut Tx| {
            s.composing.release_backspace();
            s.on_key(&backspace, tx)
        };
        let removed = |s: &State| {
            let mut ids: Vec<_> = s.composing.editing().unwrap().removed.iter().cloned().collect();
            ids.sort();
            ids
        };
        s.composing.edit_box().focused = true;
        assert!(!press(&mut s, &mut tx), "editing starts after the text, which goes first");
        assert!(removed(&s).is_empty());
        s.composing.edit_box().clear();
        assert!(!s.on_key(&backspace, &mut tx), "a held key stops at the files");
        assert!(removed(&s).is_empty());
        assert!(press(&mut s, &mut tx));
        assert_eq!(removed(&s), ["2"]);
        assert!(press(&mut s, &mut tx));
        assert_eq!(removed(&s), ["1", "2"]);
        assert!(!press(&mut s, &mut tx));

        // The same before sending.
        s.composing.cancel_edit();
        s.composing.draft_mut().clear();
        s.composing.draft_mut().focused = true;
        s.add_pasted_image(Arc::from(&b"x"[..]));
        s.composing.draft_mut().insert("hi");
        assert!(!press(&mut s, &mut tx));
        s.composing.draft_mut().set_selection(0, 2);
        assert!(!press(&mut s, &mut tx), "a selection is deleted, not the file");
        s.composing.draft_mut().set_selection(0, 0);
        assert!(press(&mut s, &mut tx));
        assert!(s.composing.attachments().is_empty() && s.composing.draft().text == "hi");
    }

    #[test]
    fn message_box_keys_edit_format_type_and_insert_emoji() {
        let (mut s, _rx) = state();
        let mut tx = Tx::default();
        let up = key(Key::Up, "");
        s.composing.draft_mut().focused = true;
        assert!(s.on_key(&up, &mut tx));
        assert_eq!(s.composing.editing().map(|e| e.id.as_str()), Some("15"));
        s.composing.cancel_edit();
        s.composing.draft_mut().insert("hi");
        assert!(!s.on_key(&up, &mut tx), "with a draft, Up moves the caret");

        s.composing.draft_mut().set_selection(0, 2);
        for (combo, expected) in [
            (ctrl('b'), "**hi**"),
            (ctrl('i'), "***hi***"),
            (ctrl('i'), "**hi**"),
            (ctrl('b'), "hi"),
            (ctrl('u'), "__hi__"),
            (ctrl('u'), "hi"),
            (key(Key::Command('s'), "cs"), "~~hi~~"),
        ] {
            assert!(s.on_key(&combo, &mut tx));
            assert_eq!(s.composing.draft().text, expected);
        }

        *s.composing.draft_mut() = TextEdit::default();
        assert!(s.on_key(&typed("y"), &mut tx), "typing with nothing focused reaches the box");
        assert!(s.on_key(&ctrl('e'), &mut tx));
        let wave = Emoji {
            id: Some("5".into()),
            name: Some("wave".into()),
            animated: true,
        };
        s.select_picker_emoji(&wave, &mut tx);
        assert_eq!(s.composing.draft().text, "y<a:wave:5>");
        assert!(s.composing.emoji_picker.is_none());
    }

    #[test]
    fn app_chords_open_search_pins_help_settings_categories_and_reload() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        let esc = key(Key::Escape, "");
        s.on_key(&ctrl('f'), &mut tx);
        assert_eq!(
            s.current_search_target(),
            Some(worker::SearchTarget::GuildChannel {
                guild: "100".into(),
                channel: "20".into()
            })
        );
        s.on_key(&key(Key::Command('f'), "cs"), &mut tx);
        assert_eq!(
            s.current_search_target(),
            Some(worker::SearchTarget::Guild("100".into()))
        );
        s.on_key(&esc, &mut tx);
        assert!(s.location.panel.is_none());
        s.on_key(&ctrl('p'), &mut tx);
        assert_eq!(s.location.panel, Some(ChannelPanel::Pins));
        s.on_key(&ctrl('p'), &mut tx);
        assert!(s.location.panel.is_none());

        s.on_key(&ctrl('/'), &mut tx);
        assert!(s.palette.shortcuts_open);
        s.on_key(&esc, &mut tx);
        assert!(!s.palette.shortcuts_open);
        s.on_key(&ctrl(','), &mut tx);
        assert!(s.settings_page().is_some());
        s.on_key(&ctrl(','), &mut tx);
        assert!(s.settings_page().is_none(), "the same keys close them");

        s.people.open_profile(demo_user("9", "Bob"));
        s.on_key(&ctrl('k'), &mut tx);
        assert!(s.palette.switcher.is_some(), "the switcher opens over a profile card");
        s.on_key(&esc, &mut tx);
        assert!(s.palette.switcher.is_none() && s.people.profile().is_some());
        s.people.close_profile();

        let collapse = key(Key::Command('a'), "cs");
        s.on_key(&collapse, &mut tx);
        assert!(s.guilds.collapsed().contains("10") && s.guilds.collapsed().contains("11"));
        s.on_key(&collapse, &mut tx);
        assert!(s.guilds.collapsed().is_empty());

        sent(&mut rx);
        s.on_key(&ctrl('r'), &mut tx);
        let cmds = sent(&mut rx);
        assert!(matches!(cmds.first(), Some(Cmd::Reload)));
        assert!(cmds.iter().any(|c| matches!(c, Cmd::OpenChannel(id) if id == "20")));
        assert!(!s.timeline.messages.contains("20"));

        s.on_key(&key(Key::Command('t'), "cs"), &mut tx);
        assert_eq!(s.location.guild.as_deref(), Some(FRIENDS));
    }

    #[test]
    fn shift_page_keys_jump_to_the_oldest_unread_and_back_to_the_present() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        s.location.channel = None;
        s.unread.set_unread("20");
        s.unread.set_read("20", "5");
        s.open_channel("20", &mut tx);
        s.apply(Event::History { channel: "20".into(), messages: vec![] }, &mut tx);
        sent(&mut rx);
        assert!(s.on_key(&key(Key::PageUp, "s"), &mut tx));
        assert!(sent(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::OpenAround { message, .. } if message == "5")));
        assert!(s.on_key(&key(Key::PageDown, "s"), &mut tx));
        assert!(sent(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::OpenChannel(id) if id == "20")));
        assert!(!s.timeline.messages.contains("20"), "the old window is dropped");
    }

    #[test]
    fn server_icons_from_the_api_are_fetched_for_the_rail() {
        let guilds: Vec<Guild> = serde_json::from_str(
            r#"[{"id":"100","name":"Rune Club","icon":"a_1f"},{"id":"101","name":"Plain","icon":null}]"#,
        )
        .unwrap();
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_, events) = std::sync::mpsc::channel();
        let mut s = State {
            session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
            ..State::default()
        };
        s.apply(Event::Guilds(guilds), &mut Tx::default());
        s.request_images();
        assert!(sent(&mut rx).is_empty(), "nothing is on screen");
        s.guilds.set_visible("100", true);
        s.guilds.set_visible("101", true);
        s.request_images();
        assert!(matches!(sent(&mut rx).as_slice(), [Cmd::FetchImage { url }]
            if url == "https://cdn.discordapp.com/icons/100/a_1f.png?size=128"));
    }

    #[test]
    fn live_channel_changes_reach_the_switcher_and_close_deleted_channels() {
        let (mut s, _rx) = state();
        let mut tx = Tx::default();
        s.on_key(&ctrl('k'), &mut tx);
        s.palette.switcher.as_mut().unwrap().query.text = "#announce".into();
        assert!(s.switcher_entries().is_empty());
        s.apply(
            Event::GuildChannelUpsert {
                guild: "101".into(),
                channel: channel("42", "announcements", 2),
            },
            &mut tx,
        );
        s.on_key(&key(Key::Enter, ""), &mut tx);
        assert_eq!(at(&s), ("101", "42"));
        s.apply(
            Event::GuildChannelDelete {
                guild: "101".into(),
                id: "42".into(),
            },
            &mut tx,
        );
        assert_eq!(s.location.channel, None);
    }

    #[test]
    fn voice_shortcuts_act_on_the_current_call() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        let chord = |c| key(Key::Command(c), "cs");
        s.on_key(&chord('m'), &mut tx);
        assert!(sent(&mut rx).is_empty(), "nothing to mute outside a call");

        s.voice_call.note_own_state(Some("100".into()), Some("12".into()), false, false, false, true);
        for user in ["1", "9"] {
            s.voice_call.note_participant(user.into(), Some("12".into()), "s".into(), false, false, user == "9");
        }
        for c in ['m', 'd', 'g', 'w', 'w', 'e'] {
            s.on_key(&chord(c), &mut tx);
            if c == 'g' {
                assert!(s.overlays.dialog.is_some(), "asks what to share");
                s.submit_dialog(&mut tx);
            }
        }
        let cmds = sent(&mut rx);
        assert!(matches!(
            &cmds[..],
            [
                Cmd::VoiceStateUpdate { self_mute: true, self_deaf: false, .. },
                Cmd::VoiceStateUpdate { self_mute: true, self_deaf: true, .. },
                Cmd::StartBroadcast { .. },
                Cmd::WatchStream { stream_key },
                Cmd::StopWatching { .. },
                Cmd::VoiceStateUpdate { channel: None, .. },
            ] if stream_key == "guild:100:12:9"
        ));
    }
}
