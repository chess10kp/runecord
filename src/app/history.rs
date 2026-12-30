//! Loaded message history: one ordered window per channel, a bounded number of channels.
//!
//! Every change to a channel's window gives it a fresh revision from one counter shared by all
//! channels, so a revision names one state of one window: views key caches on it alone.

use crate::model::{Message, snowflake_cmp};
use std::collections::HashMap;
use std::ops::Index;

/// Channels whose history stays loaded at once.
pub(super) const HISTORY_CHANNELS: usize = 16;
/// Messages kept for a channel that isn't open.
pub(super) const BACKGROUND_KEEP: usize = 100;

#[derive(Default)]
struct Window {
    messages: Vec<Message>,
    revision: u64,
}

/// What [`History::insert`] did with a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Inserted {
    /// The message is new to the window.
    pub added: bool,
    /// The window was full, so its oldest message went (or the new one, older still, never came).
    pub trimmed: bool,
}

#[derive(Default)]
pub struct History {
    channels: HashMap<String, Window>,
    /// The last revision handed out; absent channels read as 0.
    last: u64,
}

impl History {
    fn bump(last: &mut u64) -> u64 {
        *last += 1;
        *last
    }

    /// Hands out a fresh revision to `channel`'s window, creating it empty when missing.
    fn touch(&mut self, channel: &str) -> &mut Window {
        let revision = Self::bump(&mut self.last);
        if !self.channels.contains_key(channel) {
            self.channels.insert(channel.to_owned(), Window::default());
        }
        let window = self.channels.get_mut(channel).expect("window just ensured");
        window.revision = revision;
        window
    }

    /// Changes whenever `channel`'s window may have changed, and never repeats, even across
    /// removal and reloading; 0 while nothing is loaded.
    pub fn revision(&self, channel: &str) -> u64 {
        self.channels.get(channel).map_or(0, |w| w.revision)
    }

    pub fn get(&self, channel: &str) -> Option<&[Message]> {
        self.channels.get(channel).map(|w| w.messages.as_slice())
    }

    pub fn contains(&self, channel: &str) -> bool {
        self.channels.contains_key(channel)
    }

    /// Channels with a window, even an empty one.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.channels.len()
    }

    /// Every loaded window with its channel.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[Message])> {
        self.channels.iter().map(|(c, w)| (c.as_str(), w.messages.as_slice()))
    }

    fn position(list: &[Message], id: &str) -> Option<usize> {
        list.binary_search_by(|m| snowflake_cmp(&m.id, id))
            .ok()
            .filter(|&at| list[at].id == id)
            .or_else(|| list.iter().position(|m| m.id == id))
    }

    pub fn message(&self, channel: &str, id: &str) -> Option<&Message> {
        let list = self.get(channel)?;
        Self::position(list, id).map(|at| &list[at])
    }

    /// Whether `id` is in `channel`'s window, by its place in the order.
    pub fn holds(&self, channel: &str, id: &str) -> bool {
        self.get(channel)
            .is_some_and(|list| list.binary_search_by(|m| snowflake_cmp(&m.id, id)).is_ok())
    }

    /// Changes one message in place. Its id must stay the same.
    pub fn update<R>(&mut self, channel: &str, id: &str, f: impl FnOnce(&mut Message) -> R) -> Option<R> {
        let at = Self::position(self.get(channel)?, id)?;
        let window = self.touch(channel);
        let m = &mut window.messages[at];
        let r = f(m);
        debug_assert_eq!(m.id, id, "a message keeps its id");
        Some(r)
    }

    /// Changes every message of `channel` in place; ids must stay the same.
    pub fn update_each(&mut self, channel: &str, mut f: impl FnMut(&mut Message)) {
        if self.contains(channel) {
            self.touch(channel).messages.iter_mut().for_each(&mut f);
        }
    }

    /// Changes the messages `pick` chooses in any channel; only their windows change revision.
    pub fn update_where(&mut self, pick: impl Fn(&Message) -> bool, mut f: impl FnMut(&mut Message)) {
        let hit: Vec<String> = self.iter()
            .filter(|(_, l)| l.iter().any(&pick))
            .map(|(c, _)| c.to_owned())
            .collect();
        for channel in hit {
            self.touch(&channel).messages.iter_mut().filter(|m| pick(m)).for_each(&mut f);
        }
    }

    /// Drops the messages of `channel` that `keep` refuses.
    pub fn retain(&mut self, channel: &str, keep: impl FnMut(&Message) -> bool) {
        let Some(window) = self.channels.get_mut(channel) else { return };
        let before = window.messages.len();
        window.messages.retain(keep);
        if window.messages.len() != before {
            window.revision = Self::bump(&mut self.last);
        }
    }

    /// Places `m` in order in its channel's window, holding at most `keep` messages. A message
    /// already there only gains link previews it lacked.
    pub(super) fn insert(&mut self, m: Message, keep: usize) -> Inserted {
        let channel = m.channel_id.clone();
        let list = self.get(&channel).unwrap_or_default();
        let at = list.partition_point(|x| snowflake_cmp(&x.id, &m.id).is_lt());
        let known = list.get(at).is_some_and(|x| x.id == m.id);
        let full = list.len() >= keep;
        if known {
            // The send response can arrive before the gateway copy that carries link previews.
            if list[at].embeds.is_empty() && !m.embeds.is_empty() {
                self.touch(&channel).messages[at].embeds = m.embeds;
            }
            return Inserted { added: false, trimmed: false };
        }
        if full && at == 0 {
            return Inserted { added: false, trimmed: true };
        }
        let list = &mut self.touch(&channel).messages;
        if full {
            list.remove(0);
            list.insert(at - 1, m);
        } else {
            list.insert(at, m);
        }
        Inserted { added: true, trimmed: full }
    }

    /// Empties `channel`'s window, keeping its slot, and hands back what it held.
    pub fn take(&mut self, channel: &str) -> Vec<Message> {
        std::mem::take(&mut self.touch(channel).messages)
    }

    /// Replaces `channel`'s window outright; `messages` must be in order.
    pub fn replace(&mut self, channel: &str, messages: Vec<Message>) {
        self.touch(channel).messages = messages;
    }

    /// Makes free changes to `channel`'s window, which must stay in order without repeats.
    /// For building scenes; live updates use the narrower calls.
    pub fn edit<R>(&mut self, channel: &str, f: impl FnOnce(&mut Vec<Message>) -> R) -> Option<R> {
        if !self.contains(channel) {
            return None;
        }
        Some(f(&mut self.touch(channel).messages))
    }

    /// Keeps only the newest `keep` messages of `channel` and gives back spare memory.
    /// True when messages went.
    pub(super) fn shrink(&mut self, channel: &str, keep: usize) -> bool {
        let Some(window) = self.channels.get_mut(channel) else { return false };
        if window.messages.capacity() <= keep {
            return false;
        }
        let trimmed = window.messages.len() > keep;
        if trimmed {
            let cut = window.messages.len() - keep;
            window.messages.drain(..cut);
            window.revision = Self::bump(&mut self.last);
        }
        window.messages.shrink_to_fit();
        trimmed
    }

    pub fn remove(&mut self, channel: &str) -> bool {
        self.channels.remove(channel).is_some()
    }

    pub fn clear(&mut self) {
        self.channels.clear();
    }

    pub fn retain_channels(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.channels.retain(|c, _| keep(c));
    }

    /// Frees a slot for `channel` when every one is taken, dropping the channel `rank` puts
    /// last, never `open`. Returns the channel dropped.
    pub(super) fn reserve(&mut self, channel: &str, open: Option<&str>, rank: impl Fn(&str) -> usize) -> Option<String> {
        if self.channels.len() < HISTORY_CHANNELS || self.contains(channel) {
            return None;
        }
        let victim = self.channels.keys()
            .filter(|id| Some(id.as_str()) != open)
            .max_by_key(|id| rank(id.as_str()))
            .cloned()?;
        self.remove(&victim);
        Some(victim)
    }
}

impl Index<&str> for History {
    type Output = [Message];

    fn index(&self, channel: &str) -> &[Message] {
        self.get(channel).unwrap_or_else(|| panic!("no history for channel {channel}"))
    }
}

/// Loaded windows from `(channel, messages in order)`, each with its own fresh revision.
impl<'a> FromIterator<(&'a str, Vec<Message>)> for History {
    fn from_iter<I: IntoIterator<Item = (&'a str, Vec<Message>)>>(windows: I) -> Self {
        let mut history = Self::default();
        for (channel, messages) in windows {
            history.replace(channel, messages);
        }
        history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(channel: &str, id: u64) -> Message {
        Message { id: id.to_string(), channel_id: channel.into(), ..Default::default() }
    }

    fn ids(h: &History, channel: &str) -> Vec<String> {
        h[channel].iter().map(|m| m.id.clone()).collect()
    }

    #[test]
    fn revisions_never_repeat_across_channels_or_reloads() {
        let mut h = History::default();
        assert_eq!(h.revision("a"), 0);
        h.insert(msg("a", 1), 10);
        let a = h.revision("a");
        h.insert(msg("b", 1), 10);
        let b = h.revision("b");
        assert!(a != 0 && b != 0 && a != b);
        assert_eq!(h.revision("a"), a, "another channel's write leaves it alone");
        h.remove("a");
        assert_eq!(h.revision("a"), 0);
        h.insert(msg("a", 1), 10);
        assert!(![0, a, b].contains(&h.revision("a")), "a reload is a new state");
    }

    #[test]
    fn revision_moves_only_on_real_changes() {
        let mut h = History::default();
        h.insert(msg("a", 1), 10);
        let r = h.revision("a");
        h.retain("a", |_| true);
        h.insert(msg("a", 1), 10);
        assert!(h.update("a", "9", |_| ()).is_none());
        assert_eq!(h.revision("a"), r);
        h.update("a", "1", |m| m.content = "x".into());
        assert_ne!(h.revision("a"), r);
        let r = h.revision("a");
        h.retain("a", |m| m.id != "1");
        assert_ne!(h.revision("a"), r);
    }

    #[test]
    fn insert_orders_and_trims_the_oldest() {
        let mut h = History::default();
        for id in [3, 1, 2] {
            assert!(h.insert(msg("a", id), 3).added);
        }
        assert_eq!(ids(&h, "a"), ["1", "2", "3"]);
        assert_eq!(h.insert(msg("a", 0), 3), Inserted { added: false, trimmed: true }, "older than a full window");
        assert_eq!(h.insert(msg("a", 4), 3), Inserted { added: true, trimmed: true });
        assert_eq!(ids(&h, "a"), ["2", "3", "4"]);
        assert_eq!(h.insert(msg("a", 3), 3), Inserted { added: false, trimmed: false });
    }

    #[test]
    fn a_repeat_gains_only_missing_previews() {
        let mut h = History::default();
        h.insert(msg("a", 1), 10);
        let mut again = msg("a", 1);
        again.content = "changed".into();
        again.embeds = vec![Default::default()];
        h.insert(again.clone(), 10);
        let m = h.message("a", "1").unwrap();
        assert_eq!((m.content.as_str(), m.embeds.len()), ("", 1));
        let r = h.revision("a");
        h.insert(again, 10);
        assert_eq!(h.revision("a"), r, "previews already there are kept");
    }

    #[test]
    fn reserve_spares_the_open_channel() {
        let mut h = History::default();
        for i in 0..HISTORY_CHANNELS {
            h.take(&i.to_string());
        }
        assert_eq!(h.reserve("0", None, |_| 0), None, "a loaded channel needs no slot");
        let dropped = h.reserve("new", Some("0"), |c| if c == "0" { 99 } else { c.parse().unwrap() });
        assert_eq!(dropped.as_deref(), Some(&*(HISTORY_CHANNELS - 1).to_string()));
        assert!(h.contains("0") && h.len() == HISTORY_CHANNELS - 1);
    }

    #[test]
    fn shrink_keeps_the_newest() {
        let mut h = History::default();
        h.replace("a", (1..=5).map(|i| msg("a", i)).collect());
        assert!(h.shrink("a", 2));
        assert_eq!(ids(&h, "a"), ["4", "5"]);
        assert!(!h.shrink("a", 2));
    }
}
