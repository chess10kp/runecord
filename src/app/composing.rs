//! Drafts, mention autocomplete and send options.

pub(super) mod attachments;
mod editing;
pub(super) mod picker;
pub(super) mod send;

pub(super) mod emoji;
pub(super) mod gifs;
pub(super) mod spelling;

use super::menu::MenuItem;
use super::*;
use crate::guild::perm;
use serde_json::{Value, json};
use std::ops::Range;

/// `flags` bit that sends a message without notifying anyone.
const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
const SILENT: &str = "@silent";

/// What is written in one channel: the open one's, or kept until it opens again.
#[derive(Default)]
struct Draft {
    text: TextEdit,
    /// Files for the next message.
    attachments: Vec<PendingAttachment>,
    /// Message id the next send replies to.
    replying: Option<String>,
    /// The reply doesn't ping its author.
    quiet_reply: bool,
    uploading: Option<UploadInProgress>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.text.trim().is_empty()
            && self.attachments.is_empty()
            && self.replying.is_none()
            && self.uploading.is_none()
    }

    fn uploads(&self, nonce: &str) -> bool {
        self.uploading.as_ref().is_some_and(|u| u.nonce == nonce)
    }

    /// Ends the upload; once sent, what was sent leaves the draft and what changed since stays.
    fn end_upload(&mut self, sent: bool) {
        let Some(upload) = self.uploading.take() else {
            return;
        };
        if sent {
            self.attachments.clear();
            if self.text.text.trim() == upload.draft {
                self.text.clear();
            }
            if self.replying == upload.reply_to {
                self.replying = None;
            }
        }
    }
}

/// The message box and what is written in it: every channel's draft with its reply, files and
/// upload, the message being edited and the delete waiting for its second click.
#[derive(Default)]
pub struct Composing {
    pub(super) emoji_picker: Option<EmojiPicker>,
    /// Where keyboard focus returns when the open emoji, GIF or sticker picker is dismissed.
    pub(super) picker_return: Option<composing::picker::PickerOrigin>,
    /// The open channel's draft.
    open: Draft,
    /// Other channels' drafts, never empty ones.
    drafts: HashMap<String, Draft>,
    /// The id given to the last file attached.
    next_attachment_id: u64,
    /// When typing was last announced, on the tick clock.
    typing_sent_at: f64,
    /// How long the box was at the last tick.
    typing_sent_len: usize,
    editing: Option<Editing>,
    /// A delete waiting for its second click.
    confirm_delete: Option<String>,
    /// When Backspace was last heard, to tell a held key from a press.
    last_backspace: Option<std::time::Instant>,
    /// The draft that the suggestion state belongs to; an edit resets it.
    seen: String,
    selected: usize,
    dismissed: bool,
    pub(super) gifs: Option<gifs::Picker>,
    /// A file drag over the window, for the feedback under the message box.
    pub(super) file_drag: Option<FileDrag>,
}

/// What dropping the files being dragged over the window would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum FileDrag {
    /// They attach to the draft; `files` is 0 when the platform doesn't say how many.
    Accepted { files: usize },
    /// Files can't be attached here.
    Rejected,
}

impl Composing {
    // The box

    pub(super) fn draft(&self) -> &TextEdit {
        &self.open.text
    }

    /// The message box's text, for its input and the edits made to it.
    pub(super) fn draft_mut(&mut self) -> &mut TextEdit {
        &mut self.open.text
    }

    /// The box with the focus: the edit's, or the message box.
    pub(super) fn focused_box(&mut self) -> Option<&mut TextEdit> {
        match &mut self.editing {
            Some(e) if e.edit.focused => Some(&mut e.edit),
            _ if self.open.text.focused => Some(&mut self.open.text),
            _ => None,
        }
    }

    /// Puts `to`'s draft in the box, keeping what was written in `from` unless it's empty.
    fn switch(&mut self, from: Option<String>, to: Option<&str>) {
        let written = std::mem::take(&mut self.open);
        if let Some(from) = from
            && !written.is_empty()
        {
            self.drafts.insert(from, written);
        }
        if let Some(d) = to.and_then(|id| self.drafts.remove(id)) {
            self.open = d;
        }
        self.typing_sent_len = self.open.text.text.len();
    }

    // Replies

    pub(super) fn replying(&self) -> Option<&str> {
        self.open.replying.as_deref()
    }

    pub(super) fn reply_to(&mut self, id: String) {
        self.open.replying = Some(id);
    }

    pub(super) fn take_reply(&mut self) -> Option<String> {
        self.open.replying.take()
    }

    #[cfg(test)]
    pub(super) fn quiet_reply(&self) -> bool {
        self.open.quiet_reply
    }

    /// Drops the reply, or else the armed delete; then the next reply pings again.
    pub(super) fn dismiss_reply_or_delete(&mut self) -> bool {
        let dismissed = self.open.replying.take().is_some() || self.confirm_delete.take().is_some();
        if dismissed {
            self.open.quiet_reply = false;
        }
        dismissed
    }

    // Files

    pub(super) fn attachments(&self) -> &[PendingAttachment] {
        &self.open.attachments
    }

    /// Adds the file `make` builds under a new id, and returns the id.
    pub(super) fn attach(&mut self, make: impl FnOnce(u64) -> PendingAttachment) -> u64 {
        self.next_attachment_id += 1;
        let id = self.next_attachment_id;
        self.open.attachments.push(make(id));
        id
    }

    /// Takes a file off, unless an upload is carrying the files.
    pub(super) fn remove_attachment(&mut self, id: u64) {
        if self.open.uploading.is_none() {
            self.open.attachments.retain(|file| file.id != id);
        }
    }

    /// Takes the last file off, unless an upload is carrying the files.
    pub(super) fn pop_attachment(&mut self) -> bool {
        self.open.uploading.is_none() && self.open.attachments.pop().is_some()
    }

    pub(super) fn clear_attachments(&mut self) {
        self.open.attachments.clear();
    }

    /// Takes the files at the `picked` positions out of the box, in that order.
    pub(super) fn take_attachments(&mut self, picked: &[usize]) -> Vec<PendingAttachment> {
        let mut pool: Vec<Option<PendingAttachment>> =
            std::mem::take(&mut self.open.attachments).into_iter().map(Some).collect();
        let files = picked.iter().filter_map(|&i| pool[i].take()).collect();
        self.open.attachments = pool.into_iter().flatten().collect();
        files
    }

    pub(super) fn restore_attachments(&mut self, files: Vec<PendingAttachment>) {
        self.open.attachments.extend(files);
    }

    // Sending

    pub(super) fn is_uploading(&self) -> bool {
        self.open.uploading.is_some()
    }

    /// The message `nonce` is on its way and the next reply pings again. Without files the box
    /// empties now; with them it waits for the upload to succeed.
    pub(super) fn sending(&mut self, nonce: String, with_files: bool) {
        let d = &mut self.open;
        d.quiet_reply = false;
        if with_files {
            d.uploading = Some(UploadInProgress {
                nonce,
                draft: d.text.text.trim().to_owned(),
                reply_to: d.replying.clone(),
            });
        } else {
            d.replying = None;
            d.text.clear();
        }
    }

    /// Stops the open channel's upload and returns its nonce; its text and files stay.
    pub(super) fn cancel_upload(&mut self) -> Option<String> {
        self.open.uploading.take().map(|u| u.nonce)
    }

    /// Ends upload `nonce` in the channel it started in; once sent, what was sent leaves it.
    pub(super) fn end_upload(&mut self, nonce: &str, sent: bool) {
        if self.open.uploads(nonce) {
            return self.open.end_upload(sent);
        }
        let Some(channel) = self.drafts.iter().find(|(_, d)| d.uploads(nonce)).map(|(id, _)| id.clone()) else {
            return;
        };
        if let Some(d) = self.drafts.get_mut(&channel) {
            d.end_upload(sent);
            if d.is_empty() {
                self.drafts.remove(&channel);
            }
        }
    }

    // Typing

    /// The box grew since the last tick, typing wasn't announced in the last 8 s, and it isn't a
    /// command.
    pub(super) fn typing_due(&self, now: f64) -> bool {
        let text = &self.open.text.text;
        text.len() > self.typing_sent_len && now - self.typing_sent_at >= 8.0 && !text.starts_with('/')
    }

    /// Notes the box at this tick, and when typing was `announced` if it was.
    pub(super) fn note_typing(&mut self, announced: Option<f64>) {
        if let Some(at) = announced {
            self.typing_sent_at = at;
        }
        self.typing_sent_len = self.open.text.text.len();
    }

    // Editing

    pub(super) fn editing(&self) -> Option<&Editing> {
        self.editing.as_ref()
    }

    /// The edit's box, for its input.
    pub(super) fn edit_box(&mut self) -> &mut TextEdit {
        &mut self.editing.get_or_insert_with(Editing::default).edit
    }

    /// Edits message `id`, its `text` in the box with the caret at the end. Disarms a delete.
    pub(super) fn start_edit(&mut self, id: String, text: &str) {
        let mut edit = TextEdit::default();
        edit.text = text.to_owned();
        edit.set_selection(text.len(), text.len());
        self.editing = Some(Editing {
            id,
            edit,
            removed: HashSet::new(),
        });
        self.confirm_delete = None;
    }

    pub(super) fn take_edit(&mut self) -> Option<Editing> {
        self.editing.take()
    }

    /// Puts back an edit taken to be saved.
    pub(super) fn resume_edit(&mut self, e: Editing) {
        self.editing = Some(e);
    }

    pub(super) fn cancel_edit(&mut self) -> bool {
        self.editing.take().is_some()
    }

    /// Stops the edit if it's of message `id`.
    pub(super) fn stop_editing(&mut self, id: &str) -> bool {
        let editing = self.editing.as_ref().is_some_and(|e| e.id == id);
        if editing {
            self.editing = None;
        }
        editing
    }

    /// Marks attachment `id` of the edited message to come off when the edit is saved.
    pub(super) fn drop_edit_file(&mut self, id: String) -> bool {
        self.editing.as_mut().is_some_and(|e| e.removed.insert(id))
    }

    // Deleting

    pub(super) fn armed_delete(&self) -> Option<&str> {
        self.confirm_delete.as_deref()
    }

    pub(super) fn arm_delete(&mut self, id: String) {
        self.confirm_delete = Some(id);
    }

    pub(super) fn disarm_delete(&mut self) -> bool {
        self.confirm_delete.take().is_some()
    }

    /// The first call for `id` arms its delete; the next confirms it, true, and disarms.
    pub(super) fn confirm_delete(&mut self, id: &str) -> bool {
        if self.confirm_delete.as_deref() != Some(id) {
            self.confirm_delete = Some(id.to_owned());
            return false;
        }
        self.confirm_delete = None;
        true
    }

    /// Backspace is heard now: whether it's a held key repeating rather than a press.
    pub(super) fn backspace_repeats(&mut self) -> bool {
        const REPEAT: std::time::Duration = std::time::Duration::from_millis(100);
        let now = std::time::Instant::now();
        self.last_backspace.replace(now).is_some_and(|last| now - last < REPEAT)
    }

    #[cfg(test)]
    pub(super) fn release_backspace(&mut self) {
        self.last_backspace = None;
    }
}

/// One suggestion for a half-typed `@`, `#` or `:`.
#[derive(Clone)]
struct Hint {
    label: String,
    detail: String,
    insert: String,
    /// An emoji or avatar beside it.
    image: Option<String>,
}

impl Hint {
    /// What a mention reads as in the box, which keeps `insert` behind it; None for other text.
    fn chip(&self) -> Option<String> {
        let sign = if self.insert.starts_with("<@") {
            '@'
        } else if self.insert.starts_with("<#") {
            '#'
        } else {
            return None;
        };
        Some(format!("{sign}{}", self.label.strip_prefix(sign).unwrap_or(&self.label)))
    }
}

/// What a box says to Discord: its text, with each mention as the token behind it.
pub(super) fn written(edit: &TextEdit) -> String {
    let mut out = String::with_capacity(edit.text.len());
    let mut at = 0;
    for (range, token) in edit.pills() {
        out.push_str(&edit.text[at..range.start]);
        out.push_str(token);
        at = range.end;
    }
    out.push_str(&edit.text[at..]);
    out
}

/// Whether `at` is inside inline code or a code block.
fn in_code(text: &str, at: usize) -> bool {
    let before = &text[..at];
    if before.matches("```").count() % 2 == 1 {
        return true;
    }
    let line = before.rsplit('\n').next().unwrap_or("");
    line.replace("```", "").matches('`').count() % 2 == 1
}

impl State {
    // Drafts

    /// Opens a channel's composer in place of the open one's. Every change of channel goes
    /// through here, so nothing written in one can be sent to another.
    pub(super) fn set_channel(&mut self, id: Option<String>) {
        self.location.behind = None;
        if self.location.channel == id {
            return;
        }
        if self.unread.ack_due.is_some() {
            self.settle_ack();
        }
        // Around an older message the rest is missing; live messages would hide the gap.
        if self.timeline.viewing_around
            && let Some(left) = self.location.channel.clone()
        {
            self.forget_history(&left);
        } else if let Some(old) = &self.location.channel
            && self.timeline.messages.shrink(old, BACKGROUND_KEEP)
        {
            self.timeline.exhausted.remove(old);
        }
        self.composing.switch(self.location.channel.take(), id.as_deref());
        self.location.channel = id;
    }

    pub(super) fn drop_draft(&mut self, channel: &str) {
        self.composing.drafts.remove(channel);
    }

    /// Every draft's files, for answers that arrive after a switch.
    pub(super) fn draft_files(&mut self) -> impl Iterator<Item = &mut PendingAttachment> {
        let c = &mut self.composing;
        c.open.attachments.iter_mut().chain(c.drafts.values_mut().flat_map(|d| d.attachments.iter_mut()))
    }

    // Sending

    /// The text to send and the message's other fields: `@silent`, whether the reply pings, and
    /// emoji written by name.
    pub(super) fn message_options(&self, text: &str) -> (String, Value) {
        let mut extra = json!({});
        let mut text = text;
        if let Some(rest) = text.strip_prefix(SILENT)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            text = rest.trim_start();
            extra["flags"] = json!(SUPPRESS_NOTIFICATIONS);
        }
        if self.composing.open.replying.is_some() && self.composing.open.quiet_reply {
            extra["allowed_mentions"] = json!({"parse": ["users", "roles", "everyone"], "replied_user": false});
        }
        (self.expand_emoji(text), extra)
    }

    /// Turns `:name:` into its emoji outside code, leaving unknown names and `<:name:id>` alone.
    fn expand_emoji(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        while let Some(found) = text[from..].find(':') {
            let open = from + found;
            let name = text[open + 1..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+')))
                .map(|n| &text[open + 1..open + 1 + n])
                .filter(|n| n.len() >= 2 && text[open + 1 + n.len()..].starts_with(':'));
            let glyph = name
                .filter(|_| !text[..open].ends_with(['<', 'a', '/']) && !in_code(text, open))
                .and_then(|n| self.emoji_named(n));
            match (name, glyph) {
                (Some(name), Some(glyph)) => {
                    out.push_str(&text[from..open]);
                    out.push_str(&glyph);
                    from = open + name.len() + 2;
                }
                _ => {
                    out.push_str(&text[from..=open]);
                    from = open + 1;
                }
            }
        }
        out.push_str(&text[from..]);
        out
    }

    // Autocomplete

    /// The `@`, `#` or `:` word before the caret, if suggestions could complete it.
    fn trigger(&self) -> Option<(char, Range<usize>)> {
        let text = &self.composing.open.text.text;
        if !self.composing.open.text.focused || text.starts_with('/') {
            return None;
        }
        let caret = text.floor_char_boundary(self.composing.open.text.focus.min(text.len()));
        let start = text[..caret]
            .rfind(|c: char| c.is_whitespace() || matches!(c, '(' | '"' | '\''))
            .map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
        let sign = text[start..caret].chars().next().filter(|c| matches!(c, '@' | '#' | ':'))?;
        let typed = &text[start + 1..caret];
        let enough = sign != ':' || !typed.contains(':');
        let picked = self.composing.open.text.pills().any(|(r, _)| r.contains(&start));
        (enough && !picked && !in_code(text, start)).then_some((sign, start..caret))
    }

    fn hints(&self) -> Vec<Hint> {
        if self.composing.dismissed && self.composing.seen == self.composing.open.text.text {
            return Vec::new();
        }
        let Some((sign, range)) = self.trigger() else {
            return Vec::new();
        };
        let typed = self.composing.open.text.text[range.start + 1..range.end].to_lowercase();
        let mut found = match sign {
            '@' => self.people_hints(&typed),
            '#' => self.channel_hints(&typed),
            _ => self.emoji_hints(&typed),
        };
        found.truncate(10);
        found
    }

    fn people_hints(&self, typed: &str) -> Vec<Hint> {
        let channel = self.location.channel.as_deref().unwrap_or("");
        let guild = self.channel_guild(channel);
        let rank = |names: &[&str]| {
            names
                .iter()
                .filter_map(|n| {
                    let n = n.to_lowercase();
                    if n.starts_with(typed) {
                        Some(0)
                    } else {
                        n.contains(typed).then_some(1)
                    }
                })
                .min()
        };
        let mut found: Vec<(u8, Hint)> = Vec::new();
        for u in self.mentionable_people() {
            if let Some(r) = rank(&[u.display(), &u.username]) {
                let hint = Hint {
                    label: u.display().to_owned(),
                    detail: u.username.clone(),
                    insert: format!("<@{}>", u.id),
                    image: u.avatar_url(),
                };
                found.push((r, hint));
            }
        }
        let everyone = guild.is_none() || self.can(channel, perm::MENTION_EVERYONE);
        if let Some(info) = guild.and_then(|g| self.guilds.info(g)) {
            for role in &info.roles {
                // The role with the server's own id is @everyone.
                if (role.mentionable || everyone)
                    && Some(role.id.as_str()) != guild
                    && let Some(r) = rank(&[&role.name])
                {
                    let hint = Hint {
                        label: format!("@{}", role.name),
                        detail: tr("Role").into(),
                        insert: format!("<@&{}>", role.id),
                        image: None,
                    };
                    found.push((r, hint));
                }
            }
        }
        if everyone {
            for (name, detail) in [("everyone", tr("Notify everyone who can see this channel")), ("here", tr("Notify everyone online here"))] {
                if name.starts_with(typed) {
                    let hint = Hint {
                        label: format!("@{name}"),
                        detail: detail.into(),
                        insert: format!("@{name}"),
                        image: None,
                    };
                    found.push((1, hint));
                }
            }
        }
        if SILENT[1..].starts_with(typed) && self.trigger().is_some_and(|(_, r)| r.start == 0) {
            let hint = Hint {
                label: SILENT.into(),
                detail: tr("Send without a notification").into(),
                insert: SILENT.into(),
                image: None,
            };
            found.push((1, hint));
        }
        found.sort_by_key(|f| f.0);
        found.into_iter().map(|f| f.1).collect()
    }

    /// People who can be mentioned here: the conversation's, or members met or looked up.
    fn mentionable_people(&self) -> Vec<&User> {
        let mut seen = HashSet::new();
        let open = self.current_channel();
        let recent = self.current_messages().iter().rev().map(|m| &m.author);
        let members = self.location.guild.as_ref().filter(|g| *g != DMS).into_iter().flat_map(|g| {
            let listed = self.guilds.members(g).into_iter().flatten().filter_map(|m| match m {
                MemberItem::Member { user, .. } => Some(user),
                MemberItem::Group { .. } => None,
            });
            listed.chain(self.search.members.get(g).into_iter().flat_map(HashMap::values))
        });
        open.into_iter()
            .flat_map(|c| c.recipients.iter())
            .chain(recent)
            .chain(members)
            .filter(|u| !u.id.is_empty() && seen.insert(u.id.as_str()))
            .collect()
    }

    fn channel_hints(&self, typed: &str) -> Vec<Hint> {
        let Some(guild) = self.location.guild.as_deref().filter(|g| *g != DMS) else {
            return Vec::new();
        };
        let channels = self.channels.get(guild).into_iter().flatten().filter(|c| !c.is_category());
        let mut found: Vec<(bool, &Channel)> = channels
            .flat_map(|c| std::iter::once(c).chain(self.thread_tools.active(&c.id).iter()))
            .filter(|c| self.can(&c.id, perm::VIEW_CHANNEL))
            .filter_map(|c| {
                let title = c.title().to_lowercase();
                title.contains(typed).then(|| (!title.starts_with(typed), c))
            })
            .collect();
        found.sort_by_key(|f| f.0);
        found
            .into_iter()
            .take(10)
            .map(|(_, c)| Hint {
                label: format!("#{}", c.title()),
                detail: if c.is_thread() { tr("Thread") } else { "" }.into(),
                insert: format!("<#{}>", c.id),
                image: None,
            })
            .collect()
    }

    fn select_hint(&mut self, next: usize) {
        self.composing.seen.clone_from(&self.composing.open.text.text);
        self.composing.selected = next;
        self.composing.dismissed = false;
    }

    fn hint_selection(&self, count: usize) -> usize {
        if self.composing.seen == self.composing.open.text.text {
            self.composing.selected.min(count.saturating_sub(1))
        } else {
            0
        }
    }

    fn take_hint(&mut self, hint: &Hint, tx: &mut Tx) {
        let Some((sign, range)) = self.trigger() else {
            return;
        };
        let edit = &mut self.composing.open.text;
        edit.undo_group(|edit| {
            match hint.chip() {
                Some(name) => edit.replace_with_pill(range, hint.insert.clone(), &name),
                None => {
                    edit.set_selection(range.start, range.end);
                    edit.insert(&hint.insert);
                }
            }
            edit.insert(" ");
        });
        self.composing.seen.clear();
        if sign == ':' {
            self.note_emoji_used(&hint.insert);
        }
        tx.focus("composer", false);
    }

    /// Keys while suggestions show. Returns true when the key is theirs.
    pub(super) fn hint_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let wanted = matches!(ev.key, Key::Up | Key::Down | Key::Tab | Key::Enter | Key::Escape);
        if !wanted || ev.mods.cmd || ev.mods.alt || ev.mods.shift || self.people.profile().is_some() {
            return false;
        }
        let hints = self.hints();
        let count = hints.len();
        if count == 0 {
            return false;
        }
        // `:D` or a closing `:` is more likely text than a search: Enter sends it unless the
        // user moved to a suggestion.
        if ev.key == Key::Enter
            && self.composing.seen != self.composing.open.text.text
            && self.trigger().is_some_and(|(sign, range)| {
                sign == ':' && self.composing.open.text.text[range].chars().count() <= 2
            })
        {
            return false;
        }
        let at = self.hint_selection(count);
        let next = match ev.key {
            Key::Down => (at + 1) % count,
            Key::Up => (at + count - 1) % count,
            Key::Escape => {
                self.composing.seen.clone_from(&self.composing.open.text.text);
                self.composing.dismissed = true;
                return true;
            }
            _ => {
                self.take_hint(&hints[at], tx);
                return true;
            }
        };
        self.select_hint(next);
        // The list scrolls when the window leaves it little room.
        tx.scroll_into_view(format!("hint-{next}"));
        true
    }

    /// Follows typing: looks up members for a half-typed name.
    pub(super) fn composer_edited(&mut self) {
        let Some(('@', range)) = self.trigger() else {
            return;
        };
        let typed = self.composing.open.text.text[range.start + 1..range.end].to_lowercase();
        self.look_up_members(&typed);
    }

    pub(super) fn composing_dispatch(&mut self, kind: &str, data: &Value, _tx: &mut Tx) -> bool {
        let mut take = |guild: &Value, emojis: &Value| {
            if let (Some(id), true) = (guild.as_str(), emojis.is_array()) {
                let list = crate::model::lenient(emojis.clone()).unwrap_or_default();
                self.guilds.set_emojis(id.to_owned(), list);
            }
        };
        match kind {
            "READY" => {
                for g in data["guilds"].as_array().into_iter().flatten() {
                    take(&g["id"], &g["emojis"]);
                }
                false
            }
            "GUILD_CREATE" => {
                take(&data["id"], &data["emojis"]);
                self.composing.emoji_picker.is_some()
            }
            "GUILD_EMOJIS_UPDATE" => {
                take(&data["guild_id"], &data["emojis"]);
                self.composing.emoji_picker.is_some()
            }
            _ => false,
        }
    }

    pub(super) fn composing_tick(&mut self, tx: &mut Tx) -> bool {
        self.save_local();
        self.gif_picker_tick(tx)
    }

    pub(super) fn composing_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn composing_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn composing_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn composing_guild_items(&self, _guild: &str, _items: &mut Vec<MenuItem>) {}
}

impl State {
    /// The suggestion the arrow keys are on while the message box keeps the keyboard.
    pub(super) fn active_hint(&self) -> Option<String> {
        let count = self.hints().len();
        (count > 0).then(|| format!("hint-{}", self.hint_selection(count)))
    }
}

/// The suggestions above the message box, at most `max_h` tall.
pub(super) fn hints_view(s: &State, p: &Pal, max_h: f32) -> Option<El> {
    let hints = s.hints();
    if hints.is_empty() {
        return None;
    }
    let at = s.hint_selection(hints.len());
    let frame = col()
        .key("hints")
        .role("listbox")
        .label(tr("Suggestions"))
        .w_full()
        .max_h(max_h)
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .scroll(ScrollSpec::default());
    let mut list = col().w_full().padding(sc(6.0)).gap(sc(2.0));
    for (i, h) in hints.into_iter().enumerate() {
        let picture = h.image.as_ref().map(|url| {
            let frame = el().size(sc(20.0), sc(20.0)).radius(sc(4.0));
            match s.assets.images.get(url) {
                Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => emoji::wanting(frame, url.clone()),
            }
        });
        let label = if picture.is_none() && h.label.starts_with(':') {
            format!("{} {}", h.insert, h.label)
        } else {
            h.label.clone()
        };
        list = list.child(
            row()
                .key(format!("hint-{i}"))
                .role("option")
                .label(h.label.clone())
                .a11y_selected(i == at)
                .w_full()
                .h(sc(32.0))
                .px(sc(8.0))
                .gap(sc(8.0))
                .center_y()
                .radius(sc(4.0))
                .fill(if i == at { p.selected } else { Color::TRANSPARENT })
                .hover(p.hover)
                // The suggestions close with the box's focus, which a press would otherwise take.
                .preserve_focus_on_press(true)
                .children(picture)
                .child(text(label).font(style(14.0, 600.0)).color(p.text).grow(1.0))
                .child(text(h.detail.clone()).font(style(13.0, 400.0)).color(p.muted).shrink().min_w(0.0).max_lines(1))
                .on_press(move |s: &mut State, tx: &mut Tx| s.take_hint(&h, tx)),
        );
    }
    Some(frame.child(list))
}

/// Turns the ping of the reply on or off.
pub(super) fn ping_toggle(s: &State, p: &Pal) -> El {
    let on = !s.composing.open.quiet_reply;
    keyed(el())
        .key("reply-ping")
        .role("switch")
        .checked(on)
        .label(tr("Notify the author of the message"))
        .h(sc(24.0))
        .px(sc(8.0))
        .center()
        .radius(sc(4.0))
        .hover(p.selected)
        .child(
            text(if on { "@ On" } else { "@ Off" })
                .font(style(12.0, 700.0))
                .color(if on { p.link } else { p.muted }),
        )
        .on_press(|s: &mut State| s.composing.open.quiet_reply = !s.composing.open.quiet_reply)
}

pub(super) fn scene_autocomplete(s: &mut State) {
    scene_main(s);
    s.composing.open.text = TextEdit::new("Ask @");
    s.composing.open.text.focused = true;
}

pub(super) fn scene_reply_ping(s: &mut State) {
    scene_main(s);
    s.composing.open.quiet_reply = true;
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    fn typed(s: &mut State, text: &str) {
        s.composing.open.text = TextEdit::new(text);
        s.composing.open.text.focused = true;
        s.composing.open.text.set_selection(text.len(), text.len());
    }

    fn sent(rx: &mut UnboundedReceiver<Cmd>) -> Vec<(String, String, Value, String)> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|c| match c {
                Cmd::Send { channel, content, extra, nonce, .. } => Some((channel, content, extra, nonce)),
                _ => None,
            })
            .collect()
    }

    fn file(id: u64) -> PendingAttachment {
        PendingAttachment {
            id,
            source: FileSource::Memory(Arc::from(&b"x"[..])),
            name: format!("{id}.txt"),
            size: Some(1),
            content_type: "text/plain".into(),
            loading: false,
            error: None,
            preview: None,
        }
    }

    #[test]
    fn every_way_of_changing_channel_keeps_drafts_apart() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.composing.open.replying = None;
        typed(&mut s, "for general");
        s.composing.open.attachments.push(file(1));
        s.open_channel("22", &mut tx);
        assert!(s.composing.open.text.text.is_empty() && s.composing.open.attachments.is_empty());
        typed(&mut s, "for random");
        s.jump_to_message("20", "1", Some("100"));
        assert_eq!((s.composing.open.text.text.as_str(), s.composing.open.attachments.len()), ("for general", 1));
        s.open_guild(DMS);
        assert!(s.composing.open.text.text.is_empty());
        s.open_guild("100");
        s.open_channel("22", &mut tx);
        sent(&mut rx);
        s.send_draft(&mut tx);
        let all = sent(&mut rx);
        assert_eq!((all[0].0.as_str(), all[0].1.as_str()), ("22", "for random"));
        s.open_channel("20", &mut tx);
        assert_eq!(s.composing.open.text.text, "for general");
    }

    #[test]
    fn an_upload_ends_in_the_channel_it_started_in() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.composing.open.replying = None;
        typed(&mut s, "with file");
        s.composing.open.attachments.push(file(1));
        s.send_draft(&mut tx);
        let nonce = sent(&mut rx)[0].3.clone();
        s.open_channel("22", &mut tx);
        typed(&mut s, "typing here");
        assert!(s.can_send(), "another channel's upload doesn't block this one");
        s.apply(Event::SendFailed { nonce: nonce.clone(), error: "offline".into() }, &mut tx);
        assert_eq!(s.composing.open.text.text, "typing here");
        s.open_channel("20", &mut tx);
        assert_eq!((s.composing.open.text.text.as_str(), s.composing.open.attachments.len()), ("with file", 1));
        assert!(s.can_send());

        s.send_draft(&mut tx);
        let nonce = sent(&mut rx)[0].3.clone();
        s.open_channel("22", &mut tx);
        let message = Message { id: "999".into(), channel_id: "20".into(), ..Default::default() };
        s.apply(Event::Sent { nonce, message }, &mut tx);
        assert_eq!(s.composing.open.text.text, "typing here");
        s.open_channel("20", &mut tx);
        assert!(s.composing.open.text.text.is_empty() && s.composing.open.attachments.is_empty());
    }

    #[test]
    fn a_cancelled_upload_leaves_its_text_and_files_in_the_box() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.composing.open.replying = None;
        typed(&mut s, "with file");
        s.composing.open.attachments.push(file(1));
        s.send_draft(&mut tx);
        let nonce = sent(&mut rx)[0].3.clone();
        assert!(!s.can_send());
        s.cancel_upload();
        assert!(matches!(rx.try_recv(), Ok(Cmd::CancelSend { nonce: n }) if n == nonce));
        assert_eq!((s.composing.open.text.text.as_str(), s.composing.open.attachments.len()), ("with file", 1));
        assert!(s.can_send());
        // It had already arrived: the message shows and the box is left alone.
        let message = Message { id: "999".into(), channel_id: "20".into(), ..Default::default() };
        s.apply(Event::Sent { nonce, message }, &mut tx);
        assert!(s.current_messages().iter().any(|m| m.id == "999"));
        assert_eq!(s.composing.open.attachments.len(), 1);
        s.remove_attachment(1);
        assert!(s.composing.open.attachments.is_empty());
    }

    #[test]
    fn silent_and_quiet_replies_set_their_fields() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.composing.open.replying = Some("1".into());
        s.composing.open.quiet_reply = true;
        typed(&mut s, "@silent  hi");
        s.send_draft(&mut tx);
        let all = sent(&mut rx);
        assert_eq!(all[0].1, "hi");
        assert_eq!(all[0].2["flags"], 4096);
        assert_eq!(all[0].2["allowed_mentions"]["replied_user"], false);
        typed(&mut s, "@silently said");
        s.send_draft(&mut tx);
        let all = sent(&mut rx);
        assert_eq!((all[0].1.as_str(), &all[0].2), ("@silently said", &json!({})));
        assert!(!s.composing.open.quiet_reply, "the next reply pings again");
    }

    #[test]
    fn mentions_show_names_and_send_ids() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let enter = KeyEvent { key: Key::Enter, mods: Default::default() };
        let mut two_words = demo_user("77", "Zoe Ng");
        two_words.username = "zoe".into();
        s.timeline.messages.edit("20", |l| l[0].author = two_words).expect("scene channel");
        typed(&mut s, "hey @zo");
        assert!(s.hint_key(&enter, &mut tx));
        assert_eq!(s.composing.open.text.text, "hey @Zoe Ng ");
        s.composing.open.text.insert("see #ran");
        assert!(s.hint_key(&enter, &mut tx));
        assert_eq!(s.composing.open.text.text, "hey @Zoe Ng see #random ");

        s.set_channel(Some("22".into()));
        s.set_channel(Some("20".into()));
        s.send_draft(&mut tx);
        assert_eq!(sent(&mut rx)[0].1, "hey <@77> see <#22>", "a kept draft still knows who it names");
    }

    #[test]
    fn a_mention_is_one_piece_to_the_editor() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let enter = KeyEvent { key: Key::Enter, mods: Default::default() };
        typed(&mut s, "@bo");
        assert!(s.hint_key(&enter, &mut tx));
        s.composing.open.text.undo();
        assert_eq!(s.composing.open.text.text, "@bo");
        s.composing.open.text.redo();
        let end = "@Bob".len();
        s.composing.open.text.set_selection(end, end);
        assert!(s.hints().is_empty() && !s.hint_key(&enter, &mut tx), "Enter beside a mention sends");
        s.composing.open.text.set_selection(0, end);
        for content in ["**<@9>**", "<@9>"] {
            let bold = KeyEvent { key: Key::Command('b'), mods: rune::Mods { cmd: true, ..Default::default() } };
            assert!(s.on_key(&bold, &mut tx));
            assert_eq!(written(&s.composing.open.text).trim(), content);
        }
        s.send_draft(&mut tx);
        assert_eq!(sent(&mut rx)[0].1, "<@9>");
        typed(&mut s, "@Bob");
        s.composing.dismissed = true;
        s.send_draft(&mut tx);
        assert_eq!(sent(&mut rx)[0].1, "@Bob", "a name that was only typed stays text");
    }

    #[test]
    fn a_clicked_suggestion_becomes_a_mention() {
        let mut s = State::default();
        scene_autocomplete(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        let settle = |rt: &mut rune::Runtime<State>| {
            for _ in 0..3 {
                rt.settle_all();
                rt.frame(1.0 / 60.0);
            }
        };
        rt.update(|s, tx| {
            s.composing.open.text.set_selection(5, 5);
            tx.focus("composer", false);
        });
        settle(&mut rt);
        let token = rt.state.hints()[0].insert.clone();
        rt.click("hint-0");
        settle(&mut rt);
        assert_eq!(written(&rt.state.composing.open.text), format!("Ask {token} "));
        assert!(rt.state.composing.open.text.text.starts_with("Ask @"));

        rt.update(|s, _| s.composing.open.text.insert("@bo"));
        settle(&mut rt);
        assert!(!rt.state.hints().is_empty());
        rt.update(|_, tx| tx.blur());
        settle(&mut rt);
        assert!(rt.state.hints().is_empty(), "suggestions close with the box, leaving Escape to others");
    }

    #[test]
    fn suggestions_offer_tokens_and_stay_out_of_code() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let labels = |s: &State| s.hints().iter().map(|h| h.insert.clone()).collect::<Vec<_>>();
        typed(&mut s, "hey @bo");
        assert_eq!(labels(&s)[0], "<@9>");
        typed(&mut s, "see #ran");
        assert_eq!(labels(&s), ["<#22>"]);
        typed(&mut s, "x :smil");
        assert!(!labels(&s).is_empty());
        for plain in ["`@bo", "```\n@bo", "mail@bo", "/me @bo", "::", "note:", "12:30"] {
            typed(&mut s, plain);
            assert!(labels(&s).is_empty(), "{plain}");
        }
        typed(&mut s, "@bo");
        assert!(s.hint_key(&KeyEvent { key: Key::Escape, mods: Default::default() }, &mut tx));
        assert!(labels(&s).is_empty());
        typed(&mut s, "@bob");
        assert!(!labels(&s).is_empty(), "typing on brings them back");
    }

    #[test]
    fn a_colon_opens_emoji_suggestions_but_enter_still_sends_emoticons() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let key = |key| KeyEvent { key, mods: Default::default() };
        let custom = |id: &str, name: &str| Emoji { id: Some(id.into()), name: Some(name.into()), animated: false };
        s.guilds.set_emojis("100".into(), vec![custom("1", "blob")]);
        s.guilds.set_emojis("101".into(), vec![custom("9", "crab")]);
        for used in ["👍🏽", "👍🏽", "👍🏽", "<:crab:9>", "<:crab:9>", "🎉"] {
            s.note_emoji_used(used);
        }
        typed(&mut s, "hey :");
        let hints = s.hints();
        assert_eq!(hints.len(), 10);
        let first: Vec<_> = hints.iter().take(3).map(|h| (h.label.as_str(), h.insert.as_str())).collect();
        assert_eq!(first[0].1, "👍🏽");
        assert!(first[0].0.starts_with(':'), "a toned emoji shows its name");
        assert_eq!((first[1].1, first[2]), ("🎉", (":blob:", "<:blob:1>")), "another server's emoji is left out");
        let unique: HashSet<_> = hints.iter().map(|h| &h.insert).collect();
        assert_eq!(unique.len(), hints.len());

        for text in ["hey :", ":D", ":p"] {
            typed(&mut s, text);
            assert!(!s.hints().is_empty(), "{text}");
            assert!(!s.hint_key(&key(Key::Enter), &mut tx), "{text} is sent");
            assert_eq!(s.composing.open.text.text, text);
        }
        typed(&mut s, "hey :");
        assert!(s.hint_key(&key(Key::Tab), &mut tx));
        assert_eq!(s.composing.open.text.text, "hey 👍🏽 ");
        typed(&mut s, "hey :");
        assert!(s.hint_key(&key(Key::Down), &mut tx) && s.hint_key(&key(Key::Enter), &mut tx));
        assert_eq!(s.composing.open.text.text, "hey 🎉 ");
        typed(&mut s, "hey :");
        assert!(!s.hint_key(&key(Key::Enter), &mut tx), "an earlier choice doesn't linger");
        typed(&mut s, ":smil");
        assert!(s.hint_key(&key(Key::Enter), &mut tx), "a longer name is a search");
    }

    #[test]
    fn roles_and_everyone_need_permission() {
        let (mut s, _rx) = testing::state();
        let role = |id: &str, name: &str, permissions, mentionable| crate::model::GuildRole {
            id: id.into(),
            name: name.into(),
            permissions,
            mentionable,
            ..Default::default()
        };
        let base = perm::VIEW_CHANNEL | perm::SEND_MESSAGES;
        let roles = vec![role("100", "@everyone", base, false), role("5", "Rangers", 0, false), role("6", "Runners", 0, true)];
        s.guilds.set_info("100".into(), GuildInfo { roles, ..Default::default() });
        let tokens = |s: &State| s.hints().iter().map(|h| h.insert.clone()).collect::<Vec<_>>();
        typed(&mut s, "@r");
        assert_eq!(tokens(&s), ["<@&6>"]);
        typed(&mut s, "@every");
        assert!(tokens(&s).is_empty());
        s.guilds.info_mut("100").unwrap().roles[0].permissions |= perm::MENTION_EVERYONE;
        assert_eq!(tokens(&s), ["@everyone"]);
        typed(&mut s, "@r");
        assert_eq!(tokens(&s).len(), 2);
    }

    #[test]
    fn typed_emoji_names_become_emoji_except_in_code_and_tokens() {
        let (mut s, _rx) = testing::state();
        s.guilds.set_emojis(
            "100".into(),
            vec![Emoji { id: Some("55".into()), name: Some("blob".into()), animated: false }],
        );
        for (from, to) in [
            (":thumbsup: ok", "👍 ok"),
            ("a:fire:b", "a:fire:b"),
            ("`:fire:` :fire:", "`:fire:` 🔥"),
            ("<:blob:55> :blob:", "<:blob:55> <:blob:55>"),
            (":nosuchthing: 12:30:45", ":nosuchthing: 12:30:45"),
        ] {
            assert_eq!(s.expand_emoji(from), to);
        }
    }

    #[test]
    fn a_switch_carries_the_reply_files_and_ping_with_the_text() {
        let mut c = Composing::default();
        c.draft_mut().insert("hello");
        c.reply_to("7".into());
        c.open.quiet_reply = true;
        c.attach(file);
        c.switch(Some("a".into()), Some("b"));
        assert!(c.draft().text.is_empty() && c.replying().is_none() && !c.quiet_reply() && c.attachments().is_empty());
        c.switch(Some("b".into()), Some("a"));
        assert_eq!((c.draft().text.as_str(), c.replying(), c.quiet_reply(), c.attachments().len()), ("hello", Some("7"), true, 1));
        assert!(!c.typing_due(100.0), "a restored draft isn't typing");
        c.switch(Some("a".into()), None);
        c.switch(None, Some("b"));
        assert!(!c.drafts.contains_key("b"), "empty drafts aren't kept");
    }

    #[test]
    fn sending_empties_the_box_at_once_or_when_the_upload_succeeds() {
        let mut c = Composing::default();
        c.draft_mut().insert("hi");
        c.reply_to("7".into());
        c.open.quiet_reply = true;
        c.sending("1".into(), false);
        assert!(c.draft().text.is_empty() && c.replying().is_none() && !c.quiet_reply());

        c.draft_mut().insert("caption");
        c.reply_to("8".into());
        c.attach(file);
        c.sending("2".into(), true);
        assert!(c.is_uploading() && !c.pop_attachment(), "files stay while uploading");
        c.draft_mut().insert(" more");
        c.end_upload("2", true);
        assert!(!c.is_uploading() && c.attachments().is_empty() && c.replying().is_none());
        assert_eq!(c.draft().text, "caption more", "text typed since stays");
    }

    #[test]
    fn a_delete_takes_two_calls_and_an_edit_disarms_it() {
        let mut c = Composing::default();
        assert!(!c.confirm_delete("5"));
        assert_eq!(c.armed_delete(), Some("5"));
        c.start_edit("6".into(), "text");
        assert_eq!((c.armed_delete(), c.editing().map(|e| e.edit.text.as_str())), (None, Some("text")));
        assert!(!c.confirm_delete("5") && c.confirm_delete("5"));
        assert_eq!(c.armed_delete(), None);
        assert!(!c.stop_editing("5") && c.stop_editing("6") && c.editing().is_none());
    }
}
