//! Read state: which channels are unread or mention us, read markers, newest known messages,
//! mention counts, acknowledgements on their way and the channel marked unread by hand.
//!
//! The unread and mention flags derive from the other fields (see [`Unread::reconcile`]), so every
//! change that moves a marker, a newest id or a count re-derives them for that channel. Any change
//! bumps [`Unread::revision`], so views can key caches on it.

mod markers;

use crate::model::snowflake_cmp;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Unread {
    /// When the open channel's newest live message gets acknowledged, on the tick clock.
    pub(super) ack_due: Option<f64>,
    /// Another window has the focus, or ours is closed: nothing counts as read.
    pub(super) window_unfocused: bool,
    /// The chat was hidden at the last tick.
    pub(super) covered: bool,
    /// Channels with messages past their read marker.
    unread: HashSet<String>,
    /// Unread channels where at least one pending message mentions this account.
    mentioned: HashSet<String>,
    /// Last acknowledged message ids, from READY and successful acks.
    read: HashMap<String, String>,
    /// Newest message ids known from READY, channel metadata and messages.
    latest: HashMap<String, String>,
    /// Mention counts, cleared only after acknowledging the newest message.
    counts: HashMap<String, u64>,
    /// Message ids being acknowledged, one request at a time per channel.
    pending: HashMap<String, String>,
    /// Channel marked unread by hand: not acked again until reopened.
    manual: Option<String>,
    revision: u64,
}

impl Unread {
    /// Changes whenever anything here does.
    #[allow(dead_code)]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn is_unread(&self, channel: &str) -> bool {
        self.unread.contains(channel)
    }

    /// Has an unread mention.
    pub fn is_mentioned(&self, channel: &str) -> bool {
        self.mentioned.contains(channel)
    }

    /// Unread, or with an unread mention.
    pub fn is_pending(&self, channel: &str) -> bool {
        self.is_unread(channel) || self.is_mentioned(channel)
    }

    /// Channels with an unread mention.
    pub fn mentioned(&self) -> impl Iterator<Item = &str> {
        self.mentioned.iter().map(String::as_str)
    }

    pub fn read_marker(&self, channel: &str) -> Option<&str> {
        self.read.get(channel).map(String::as_str)
    }

    pub fn latest(&self, channel: &str) -> Option<&str> {
        self.latest.get(channel).map(String::as_str)
    }

    pub fn mention_count(&self, channel: &str) -> u64 {
        self.counts.get(channel).copied().unwrap_or(0)
    }

    /// A mention count is known, even zero.
    pub fn has_count(&self, channel: &str) -> bool {
        self.counts.contains_key(channel)
    }

    /// The read marker of a channel being opened, if it has anything unread: where unread begins.
    pub fn unread_from(&self, channel: &str) -> Option<String> {
        self.is_pending(channel).then(|| self.read.get(channel).cloned()).flatten()
    }

    pub fn is_manual(&self, channel: &str) -> bool {
        self.manual.as_deref() == Some(channel)
    }

    /// Reopening or reading a channel lifts "mark unread".
    pub fn clear_manual(&mut self) {
        if self.manual.take().is_some() {
            self.touch();
        }
    }

    /// Records a message id, kept if newer than the newest known. Doesn't re-derive the flags.
    pub fn note_latest(&mut self, channel: &str, message: &str) {
        let latest = self.latest.entry(channel.to_owned()).or_default();
        if latest.is_empty() || snowflake_cmp(message, latest).is_gt() {
            *latest = message.to_owned();
            self.touch();
        }
    }

    /// Records a newest message id from channel metadata and re-derives the flags.
    pub fn observe(&mut self, channel: &str, message: &str) {
        self.note_latest(channel, message);
        self.reconcile(channel);
    }

    /// A live message, not ours, in a channel that isn't open. `counted` adds to the mention count,
    /// `mentions` marks a mention. False when the message is already read.
    pub fn note_message(&mut self, channel: &str, message: &str, counted: bool, mentions: bool) -> bool {
        if self.read.get(channel).is_some_and(|read| !snowflake_cmp(message, read).is_gt()) {
            self.reconcile(channel);
            return false;
        }
        self.unread.insert(channel.to_owned());
        if counted {
            *self.counts.entry(channel.to_owned()).or_default() += 1;
        }
        if mentions {
            self.mentioned.insert(channel.to_owned());
        }
        self.touch();
        true
    }

    /// A READY read state: the marker only moves forward, the count is taken as is.
    /// [`Unread::reconcile`] follows once READY is applied.
    pub fn seed(&mut self, channel: &str, marker: Option<&str>, count: Option<u64>) {
        if let Some(marker) = marker {
            let current = self.read.entry(channel.to_owned()).or_default();
            if current.is_empty() || snowflake_cmp(marker, current).is_gt() {
                *current = marker.to_owned();
            }
        }
        if let Some(count) = count {
            self.counts.insert(channel.to_owned(), count);
        }
        self.touch();
    }

    /// Re-derives the unread and mention flags from the marker, newest id and count.
    pub fn reconcile(&mut self, channel: &str) {
        let newer = self
            .latest
            .get(channel)
            .zip(self.read.get(channel))
            .is_some_and(|(latest, read)| snowflake_cmp(latest, read).is_gt());
        let mentioned = self.counts.get(channel).is_some_and(|count| *count > 0);
        if mentioned {
            self.mentioned.insert(channel.to_owned());
        } else if !newer {
            self.mentioned.remove(channel);
        }
        if newer || mentioned {
            self.unread.insert(channel.to_owned());
        } else {
            self.unread.remove(channel);
        }
        self.touch();
    }

    /// A deleted channel: forgets everything about it.
    pub fn forget(&mut self, channel: &str) {
        self.unread.remove(channel);
        self.mentioned.remove(channel);
        self.read.remove(channel);
        self.latest.remove(channel);
        self.counts.remove(channel);
        self.touch();
    }

    /// A closed DM: no unread dot or badge, while its markers stay.
    pub fn drop_badge(&mut self, channel: &str) {
        self.unread.remove(channel);
        self.counts.remove(channel);
        self.touch();
    }

    /// A removed thread: no unread dot.
    pub fn drop_unread(&mut self, channel: &str) {
        self.unread.remove(channel);
        self.touch();
    }

    /// Mark unread from a message on: the marker goes to `before`, the count to `mentions`, and
    /// the channel isn't acked again until reopened.
    pub fn mark_unread_by_hand(&mut self, channel: &str, before: &str, mentions: u64) {
        self.read.insert(channel.to_owned(), before.to_owned());
        self.counts.insert(channel.to_owned(), mentions);
        self.manual = Some(channel.to_owned());
        self.reconcile(channel);
    }

    /// Another session read a channel up to `message`, or with `manual` (and its mention count)
    /// marked it unread from there. `open` is whether it is the open channel, which then stays
    /// unread by hand. False when it's older than what we know.
    pub fn sync(&mut self, channel: &str, message: &str, manual: Option<u64>, open: bool) -> bool {
        let newest = self.latest.get(channel).is_none_or(|latest| !snowflake_cmp(latest, message).is_gt());
        if let Some(count) = manual {
            self.read.insert(channel.to_owned(), message.to_owned());
            self.counts.insert(channel.to_owned(), count);
            if open {
                self.manual = Some(channel.to_owned());
            }
        } else {
            let ours = self.read.entry(channel.to_owned()).or_default();
            if !ours.is_empty() && snowflake_cmp(message, ours).is_lt() {
                return false;
            }
            *ours = message.to_owned();
            if newest {
                self.counts.insert(channel.to_owned(), 0);
                if self.is_manual(channel) {
                    self.manual = None;
                }
            }
        }
        self.reconcile(channel);
        true
    }

    /// Acknowledging `message` would change nothing: the marker is past it, or on it with no
    /// mention left to clear.
    pub fn read_up_to(&self, channel: &str, message: &str) -> bool {
        let mentioned = self.counts.get(channel).is_some_and(|count| *count > 0);
        self.read.get(channel).is_some_and(|read| match snowflake_cmp(message, read) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Equal => !mentioned,
            std::cmp::Ordering::Greater => false,
        })
    }

    pub fn ack_pending(&self, channel: &str) -> bool {
        self.pending.contains_key(channel)
    }

    /// Records an ack of `message` as on its way, unless one is already; with `overtake`, unless
    /// one for it or newer is. False when nothing should be sent.
    pub fn begin_ack(&mut self, channel: &str, message: &str, overtake: bool) -> bool {
        if self
            .pending
            .get(channel)
            .is_some_and(|pending| !overtake || !snowflake_cmp(message, pending).is_gt())
        {
            return false;
        }
        self.pending.insert(channel.to_owned(), message.to_owned());
        self.touch();
        true
    }

    /// Claims an ack of the newest message of an unread channel, for "mark read".
    pub fn begin_read(&mut self, channel: &str) -> Option<String> {
        if !self.is_pending(channel) {
            return None;
        }
        let message = self.latest.get(channel)?.clone();
        self.begin_ack(channel, &message, true).then_some(message)
    }

    /// An ack succeeded: the marker moves forward and, at the newest message, the count clears.
    /// An ack sent before "mark unread" doesn't undo it.
    pub fn finish_ack(&mut self, channel: &str, message: &str) {
        if self.pending.get(channel).is_some_and(|pending| !snowflake_cmp(pending, message).is_gt()) {
            self.pending.remove(channel);
        }
        if !self.is_manual(channel) {
            let marker = self.read.entry(channel.to_owned()).or_default();
            if marker.is_empty() || snowflake_cmp(message, marker).is_gt() {
                *marker = message.to_owned();
            }
            if self.latest.get(channel).is_none_or(|latest| !snowflake_cmp(latest, message).is_gt()) {
                self.counts.insert(channel.to_owned(), 0);
            }
        }
        self.reconcile(channel);
    }

    /// An ack failed: another may be sent.
    pub fn fail_ack(&mut self, channel: &str, message: &str) {
        if self.pending.get(channel).is_some_and(|pending| pending == message) {
            self.pending.remove(channel);
            self.touch();
        }
    }

    /// The connection was reset: no answer comes for acks on their way.
    pub fn abandon_acks(&mut self) {
        self.pending.clear();
        self.touch();
    }
}

/// Raw flags for demo scenes and tests, bypassing what would derive them.
impl Unread {
    pub fn set_unread(&mut self, channel: &str) {
        self.unread.insert(channel.to_owned());
        self.touch();
    }

    pub fn set_mentioned(&mut self, channel: &str) {
        self.mentioned.insert(channel.to_owned());
        self.touch();
    }

    pub fn set_count(&mut self, channel: &str, count: u64) {
        self.counts.insert(channel.to_owned(), count);
        self.touch();
    }

    pub fn clear_unread(&mut self) {
        self.unread.clear();
        self.touch();
    }
}

#[cfg(test)]
impl Unread {
    pub fn set_read(&mut self, channel: &str, message: &str) {
        self.read.insert(channel.to_owned(), message.to_owned());
    }

    pub fn set_latest(&mut self, channel: &str, message: &str) {
        self.latest.insert(channel.to_owned(), message.to_owned());
    }

    pub fn forget_latest(&mut self, channel: &str) {
        self.latest.remove(channel);
    }

    pub fn clear_mentioned(&mut self) {
        self.mentioned.clear();
    }

    pub fn set_manual(&mut self, channel: &str) {
        self.manual = Some(channel.to_owned());
    }

    pub fn none_unread(&self) -> bool {
        self.unread.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acking_the_newest_message_clears_unread_mention_and_count() {
        let mut u = Unread::default();
        u.seed("1", Some("10"), Some(2));
        u.observe("1", "20");
        assert!(u.is_unread("1") && u.is_mentioned("1"));
        assert!(u.begin_ack("1", "20", false));
        assert!(!u.begin_ack("1", "20", true), "one ack per message");
        u.finish_ack("1", "20");
        assert!(!u.is_unread("1") && !u.is_mentioned("1") && !u.ack_pending("1"));
        assert_eq!((u.read_marker("1"), u.mention_count("1")), (Some("20"), 0));
    }

    #[test]
    fn an_older_ack_keeps_the_count_and_unread() {
        let mut u = Unread::default();
        u.seed("1", Some("10"), Some(1));
        u.observe("1", "30");
        u.finish_ack("1", "20");
        assert_eq!(u.mention_count("1"), 1);
        assert!(u.is_unread("1") && u.is_mentioned("1"));
    }

    #[test]
    fn marked_unread_by_hand_survives_a_late_ack() {
        let mut u = Unread::default();
        u.observe("1", "30");
        u.begin_ack("1", "30", false);
        u.mark_unread_by_hand("1", "20", 1);
        u.finish_ack("1", "30");
        assert_eq!(u.read_marker("1"), Some("20"));
        assert!(u.is_unread("1") && u.is_mentioned("1") && u.is_manual("1"));
        assert!(!u.ack_pending("1"));
    }

    #[test]
    fn a_stale_sync_is_ignored_and_a_newest_one_lifts_manual() {
        let mut u = Unread::default();
        u.observe("1", "30");
        u.mark_unread_by_hand("1", "20", 0);
        assert!(!u.sync("1", "10", None, true));
        assert!(u.sync("1", "30", None, true));
        assert!(!u.is_manual("1") && !u.is_unread("1"));
    }

    #[test]
    fn every_change_moves_the_revision() {
        let mut u = Unread::default();
        let r = u.revision();
        u.observe("1", "5");
        assert_ne!(u.revision(), r);
    }
}
