//! Drafts, mention autocomplete and send options.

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

/// What was being written in a channel that isn't open.
#[derive(Default)]
pub(super) struct Draft {
    text: TextEdit,
    pub(super) attachments: Vec<PendingAttachment>,
    replying: Option<String>,
    quiet_reply: bool,
    pub(super) uploading: Option<UploadInProgress>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.text.trim().is_empty()
            && self.attachments.is_empty()
            && self.replying.is_none()
            && self.uploading.is_none()
    }
}

#[derive(Default)]
pub struct Composing {
    drafts: HashMap<String, Draft>,
    /// The reply being written doesn't ping its author.
    pub(super) quiet_reply: bool,
    /// The draft that the suggestion state belongs to; an edit resets it.
    seen: String,
    selected: usize,
    dismissed: bool,
    pub(super) gifs: Option<gifs::Picker>,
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
        if self.channel == id {
            return;
        }
        if self.ack_due.is_some() {
            self.settle_ack();
        }
        // Around an older message the rest is missing; live messages would hide the gap.
        if self.viewing_around
            && let Some(left) = self.channel.clone()
        {
            self.forget_history(&left);
        } else if let Some(old) = &self.channel
            && let Some(list) = self.messages.get_mut(old)
            && list.capacity() > BACKGROUND_KEEP
        {
            if list.len() > BACKGROUND_KEEP {
                list.drain(..list.len() - BACKGROUND_KEEP);
                self.exhausted.remove(old);
            }
            list.shrink_to_fit();
        }
        let written = Draft {
            text: std::mem::take(&mut self.draft),
            attachments: std::mem::take(&mut self.attachments),
            replying: self.replying.take(),
            quiet_reply: std::mem::take(&mut self.composing.quiet_reply),
            uploading: self.uploading.take(),
        };
        if let Some(old) = self.channel.take()
            && !written.is_empty()
        {
            self.composing.drafts.insert(old, written);
        }
        if let Some(d) = id.as_ref().and_then(|id| self.composing.drafts.remove(id)) {
            self.draft = d.text;
            self.attachments = d.attachments;
            self.replying = d.replying;
            self.composing.quiet_reply = d.quiet_reply;
            self.uploading = d.uploading;
        }
        self.typing_sent_len = self.draft.text.len();
        self.channel = id;
    }

    pub(super) fn drop_draft(&mut self, channel: &str) {
        self.composing.drafts.remove(channel);
    }

    /// A channel that isn't open whose upload is `nonce`.
    pub(super) fn background_upload(&mut self, nonce: &str) -> Option<String> {
        self.composing
            .drafts
            .iter()
            .find(|(_, d)| d.uploading.as_ref().is_some_and(|u| u.nonce == nonce))
            .map(|(id, _)| id.clone())
    }

    /// Ends an upload of a channel that isn't open; what was sent leaves its draft.
    pub(super) fn end_background_upload(&mut self, channel: &str, sent: bool) {
        let Some(d) = self.composing.drafts.get_mut(channel) else {
            return;
        };
        let Some(upload) = d.uploading.take() else {
            return;
        };
        if sent {
            d.attachments.clear();
            if d.text.text.trim() == upload.draft {
                d.text.clear();
            }
            if d.replying == upload.reply_to {
                d.replying = None;
            }
        }
        if d.is_empty() {
            self.composing.drafts.remove(channel);
        }
    }

    /// Every draft's files, for answers that arrive after a switch.
    pub(super) fn draft_files(&mut self) -> impl Iterator<Item = &mut PendingAttachment> {
        self.attachments
            .iter_mut()
            .chain(self.composing.drafts.values_mut().flat_map(|d| d.attachments.iter_mut()))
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
        if self.replying.is_some() && self.composing.quiet_reply {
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
        let text = &self.draft.text;
        if !self.draft.focused || text.starts_with('/') {
            return None;
        }
        let caret = text.floor_char_boundary(self.draft.focus.min(text.len()));
        let start = text[..caret]
            .rfind(|c: char| c.is_whitespace() || matches!(c, '(' | '"' | '\''))
            .map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
        let sign = text[start..caret].chars().next().filter(|c| matches!(c, '@' | '#' | ':'))?;
        let typed = &text[start + 1..caret];
        let enough = sign != ':' || typed.chars().count() >= 2 && !typed.contains(':');
        (enough && !in_code(text, start)).then_some((sign, start..caret))
    }

    fn hints(&self) -> Vec<Hint> {
        if self.composing.dismissed && self.composing.seen == self.draft.text {
            return Vec::new();
        }
        let Some((sign, range)) = self.trigger() else {
            return Vec::new();
        };
        let typed = self.draft.text[range.start + 1..range.end].to_lowercase();
        let mut found = match sign {
            '@' => self.people_hints(&typed),
            '#' => self.channel_hints(&typed),
            _ => self.emoji_hints(&typed),
        };
        found.truncate(10);
        found
    }

    fn people_hints(&self, typed: &str) -> Vec<Hint> {
        let channel = self.channel.as_deref().unwrap_or("");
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
        if let Some(info) = guild.and_then(|g| self.guild_info.get(g)) {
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
        let members = self.guild.as_ref().filter(|g| *g != DMS).into_iter().flat_map(|g| {
            let listed = self.members.get(g).into_iter().flatten().filter_map(|m| match m {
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
        let Some(guild) = self.guild.as_deref().filter(|g| *g != DMS) else {
            return Vec::new();
        };
        let channels = self.channels.get(guild).into_iter().flatten().filter(|c| !c.is_category());
        let mut found: Vec<(bool, &Channel)> = channels
            .flat_map(|c| std::iter::once(c).chain(self.threads.get(&c.id).into_iter().flatten()))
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
        self.composing.seen.clone_from(&self.draft.text);
        self.composing.selected = next;
        self.composing.dismissed = false;
    }

    fn hint_selection(&self, count: usize) -> usize {
        if self.composing.seen == self.draft.text {
            self.composing.selected.min(count.saturating_sub(1))
        } else {
            0
        }
    }

    fn take_hint(&mut self, hint: &Hint, tx: &mut Tx) {
        let Some((sign, range)) = self.trigger() else {
            return;
        };
        self.draft.set_selection(range.start, range.end);
        self.draft.insert(&format!("{} ", hint.insert));
        if sign == ':' {
            self.note_emoji_used(&hint.insert);
        }
        tx.focus("composer", false);
    }

    /// Keys while suggestions show. Returns true when the key is theirs.
    pub(super) fn hint_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let wanted = matches!(ev.key, Key::Up | Key::Down | Key::Tab | Key::Enter | Key::Escape);
        if !wanted || ev.mods.cmd || ev.mods.alt || ev.mods.shift || self.profile_user.is_some() {
            return false;
        }
        let hints = self.hints();
        let count = hints.len();
        if count == 0 {
            return false;
        }
        let at = self.hint_selection(count);
        match ev.key {
            Key::Down => self.select_hint((at + 1) % count),
            Key::Up => self.select_hint((at + count - 1) % count),
            Key::Escape => {
                self.composing.seen.clone_from(&self.draft.text);
                self.composing.dismissed = true;
            }
            _ => self.take_hint(&hints[at], tx),
        }
        true
    }

    /// Follows typing: looks up members for a half-typed name.
    pub(super) fn composer_edited(&mut self) {
        let Some(('@', range)) = self.trigger() else {
            return;
        };
        let typed = self.draft.text[range.start + 1..range.end].to_lowercase();
        self.look_up_members(&typed);
    }

    pub(super) fn composing_dispatch(&mut self, kind: &str, data: &Value, _tx: &mut Tx) -> bool {
        let mut take = |guild: &Value, emojis: &Value| {
            if let (Some(id), true) = (guild.as_str(), emojis.is_array()) {
                let list = crate::model::lenient(emojis.clone()).unwrap_or_default();
                self.guild_emoji_errors.remove(id);
                self.guild_emojis.insert(id.to_owned(), list);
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
                self.emoji_picker.is_some()
            }
            "GUILD_EMOJIS_UPDATE" => {
                take(&data["guild_id"], &data["emojis"]);
                self.emoji_picker.is_some()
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

/// The suggestions above the message box.
pub(super) fn hints_view(s: &State, p: &Pal) -> Option<El> {
    let hints = s.hints();
    if hints.is_empty() {
        return None;
    }
    let at = s.hint_selection(hints.len());
    let mut list = col()
        .key("hints")
        .role("listbox")
        .label(tr("Suggestions"))
        .w_full()
        .padding(sc(6.0))
        .gap(sc(2.0))
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.hover);
    for (i, h) in hints.into_iter().enumerate() {
        let picture = h.image.as_ref().map(|url| {
            let frame = el().size(sc(20.0), sc(20.0)).radius(sc(4.0));
            match s.images.get(url) {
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
                .w_full()
                .h(sc(32.0))
                .px(sc(8.0))
                .gap(sc(8.0))
                .center_y()
                .radius(sc(4.0))
                .fill(if i == at { p.selected } else { Color::TRANSPARENT })
                .hover(p.hover)
                .children(picture)
                .child(text(label).font(style(14.0, 600.0)).color(p.text).grow(1.0))
                .child(text(h.detail.clone()).font(style(13.0, 400.0)).color(p.muted).shrink().min_w(0.0).max_lines(1))
                .on_press(move |s: &mut State, tx: &mut Tx| s.take_hint(&h, tx)),
        );
    }
    Some(list)
}

/// Turns the ping of the reply on or off.
pub(super) fn ping_toggle(s: &State, p: &Pal) -> El {
    let on = !s.composing.quiet_reply;
    el().key("reply-ping")
        .role("switch")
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
        .on_press(|s: &mut State| s.composing.quiet_reply = !s.composing.quiet_reply)
}

pub(super) fn scene_autocomplete(s: &mut State) {
    scene_main(s);
    s.draft = TextEdit::new("Ask @");
    s.draft.focused = true;
}

pub(super) fn scene_reply_ping(s: &mut State) {
    scene_main(s);
    s.composing.quiet_reply = true;
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    fn typed(s: &mut State, text: &str) {
        s.draft = TextEdit::new(text);
        s.draft.focused = true;
        s.draft.set_selection(text.len(), text.len());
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
        s.replying = None;
        typed(&mut s, "for general");
        s.attachments.push(file(1));
        s.open_channel("22", &mut tx);
        assert!(s.draft.text.is_empty() && s.attachments.is_empty());
        typed(&mut s, "for random");
        s.jump_to_message("20", "1", Some("100"));
        assert_eq!((s.draft.text.as_str(), s.attachments.len()), ("for general", 1));
        s.open_guild(DMS);
        assert!(s.draft.text.is_empty());
        s.open_guild("100");
        s.open_channel("22", &mut tx);
        sent(&mut rx);
        s.send_draft(&mut tx);
        let all = sent(&mut rx);
        assert_eq!((all[0].0.as_str(), all[0].1.as_str()), ("22", "for random"));
        s.open_channel("20", &mut tx);
        assert_eq!(s.draft.text, "for general");
    }

    #[test]
    fn an_upload_ends_in_the_channel_it_started_in() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.replying = None;
        typed(&mut s, "with file");
        s.attachments.push(file(1));
        s.send_draft(&mut tx);
        let nonce = sent(&mut rx)[0].3.clone();
        s.open_channel("22", &mut tx);
        typed(&mut s, "typing here");
        assert!(s.can_send(), "another channel's upload doesn't block this one");
        s.apply(Event::SendFailed { nonce: nonce.clone(), error: "offline".into() }, &mut tx);
        assert_eq!(s.draft.text, "typing here");
        s.open_channel("20", &mut tx);
        assert_eq!((s.draft.text.as_str(), s.attachments.len()), ("with file", 1));
        assert!(s.can_send());

        s.send_draft(&mut tx);
        let nonce = sent(&mut rx)[0].3.clone();
        s.open_channel("22", &mut tx);
        let message = Message { id: "999".into(), channel_id: "20".into(), ..Default::default() };
        s.apply(Event::Sent { nonce, message }, &mut tx);
        assert_eq!(s.draft.text, "typing here");
        s.open_channel("20", &mut tx);
        assert!(s.draft.text.is_empty() && s.attachments.is_empty());
    }

    #[test]
    fn a_cancelled_upload_leaves_its_text_and_files_in_the_box() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.replying = None;
        typed(&mut s, "with file");
        s.attachments.push(file(1));
        s.send_draft(&mut tx);
        let nonce = sent(&mut rx)[0].3.clone();
        assert!(!s.can_send());
        s.cancel_upload();
        assert!(matches!(rx.try_recv(), Ok(Cmd::CancelSend { nonce: n }) if n == nonce));
        assert_eq!((s.draft.text.as_str(), s.attachments.len()), ("with file", 1));
        assert!(s.can_send());
        // It had already arrived: the message shows and the box is left alone.
        let message = Message { id: "999".into(), channel_id: "20".into(), ..Default::default() };
        s.apply(Event::Sent { nonce, message }, &mut tx);
        assert!(s.current_messages().iter().any(|m| m.id == "999"));
        assert_eq!(s.attachments.len(), 1);
        s.remove_attachment(1);
        assert!(s.attachments.is_empty());
    }

    #[test]
    fn silent_and_quiet_replies_set_their_fields() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.replying = Some("1".into());
        s.composing.quiet_reply = true;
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
        assert!(!s.composing.quiet_reply, "the next reply pings again");
    }

    #[test]
    fn suggestions_insert_tokens_and_stay_out_of_code() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let labels = |s: &State| s.hints().iter().map(|h| h.insert.clone()).collect::<Vec<_>>();
        typed(&mut s, "hey @bo");
        assert_eq!(labels(&s)[0], "<@9>");
        assert!(s.hint_key(&KeyEvent { key: Key::Enter, mods: Default::default() }, &mut tx));
        assert_eq!(s.draft.text, "hey <@9> ");
        typed(&mut s, "see #ran");
        assert_eq!(labels(&s), ["<#22>"]);
        typed(&mut s, "x :smil");
        assert!(!labels(&s).is_empty());
        for plain in ["`@bo", "```\n@bo", "mail@bo", "/me @bo", ":s", "12:30"] {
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
        s.guild_info.insert("100".into(), GuildInfo { roles, ..Default::default() });
        let tokens = |s: &State| s.hints().iter().map(|h| h.insert.clone()).collect::<Vec<_>>();
        typed(&mut s, "@r");
        assert_eq!(tokens(&s), ["<@&6>"]);
        typed(&mut s, "@every");
        assert!(tokens(&s).is_empty());
        s.guild_info.get_mut("100").unwrap().roles[0].permissions |= perm::MENTION_EVERYONE;
        assert_eq!(tokens(&s), ["@everyone"]);
        typed(&mut s, "@r");
        assert_eq!(tokens(&s).len(), 2);
    }

    #[test]
    fn typed_emoji_names_become_emoji_except_in_code_and_tokens() {
        let (mut s, _rx) = testing::state();
        s.guild_emojis.insert(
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
}
