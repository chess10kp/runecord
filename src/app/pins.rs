pub(super) mod panel;

use super::*;

/// The open channel's pinned messages, and which messages are known to be pinned.
#[derive(Default)]
pub struct Pins {
    /// The pin list of the open channel, as shown in the panel.
    list: Vec<Message>,
    /// `(channel, message)` pairs known to be pinned, for messages without their own flag.
    pinned: HashSet<(String, String)>,
    loaded: bool,
    loading: bool,
    error: Option<String>,
    /// Only the answer to this request is taken; any other is stale.
    request: u64,
}

impl Pins {
    pub fn list(&self) -> &[Message] {
        &self.list
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_pinned(&self, channel: &str, message: &str) -> bool {
        self.pinned.contains(&(channel.to_owned(), message.to_owned()))
    }

    /// Makes any pending answer stale.
    pub fn cancel(&mut self) {
        self.request = self.request.wrapping_add(1);
    }

    /// Starts loading the list shown in the panel afresh; returns the request id.
    pub fn start_load(&mut self) -> u64 {
        self.cancel();
        self.list.clear();
        self.loaded = false;
        self.loading = true;
        self.error = None;
        self.request
    }

    /// Starts a refresh that keeps the shown list until answered; returns the request id.
    pub fn start_refresh(&mut self) -> u64 {
        self.cancel();
        self.request
    }

    /// Forgets the list of a channel that went away.
    pub fn forget_list(&mut self) {
        self.list.clear();
        self.loaded = false;
        self.error = None;
    }

    /// Takes the pins of `channel` if they answer the current request; they replace
    /// what was known pinned there. Returns whether they were taken.
    pub fn accept(&mut self, channel: &str, request: u64, mut messages: Vec<Message>) -> bool {
        if request != self.request {
            return false;
        }
        self.pinned.retain(|(pinned_channel, _)| pinned_channel != channel);
        for message in &mut messages {
            message.pinned = Some(true);
            self.pinned.insert((channel.to_owned(), message.id.clone()));
        }
        self.loading = false;
        self.loaded = true;
        self.error = None;
        self.list = messages;
        true
    }

    /// Takes a failure if it answers the current request.
    pub fn fail(&mut self, request: u64, error: String) {
        if request == self.request {
            self.loading = false;
            self.loaded = false;
            self.error = Some(error);
        }
    }

    /// Records a pin change. When the list of `channel` is `shown`, it follows:
    /// an unpinned message leaves it, a pinned one joins it once, found by `cached`.
    pub fn set_pinned(
        &mut self,
        channel: &str,
        id: &str,
        pinned: bool,
        shown: bool,
        cached: impl FnOnce() -> Option<Message>,
    ) {
        let key = (channel.to_owned(), id.to_owned());
        if pinned {
            self.pinned.insert(key);
        } else {
            self.pinned.remove(&key);
        }
        if !shown {
            return;
        }
        if !pinned {
            self.list.retain(|item| item.id != id);
        } else if !self.list.iter().any(|item| item.id == id)
            && let Some(message) = cached()
        {
            self.list.push(message);
        }
    }

    /// Shows a list as if loaded (scenes).
    pub(super) fn show(&mut self, messages: Vec<Message>) {
        self.loading = false;
        self.loaded = true;
        self.error = None;
        self.list = messages;
    }

    #[cfg(test)]
    pub(super) fn request(&self) -> u64 {
        self.request
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str) -> Message {
        Message {
            id: id.into(),
            channel_id: "20".into(),
            ..Default::default()
        }
    }

    #[test]
    fn stale_answers_are_ignored() {
        let mut pins = Pins::default();
        let old = pins.start_load();
        let current = pins.start_refresh();
        assert!(!pins.accept("20", old, vec![message("1")]));
        pins.fail(old, "old".into());
        assert!(pins.loading() && !pins.loaded() && pins.error().is_none());
        assert!(!pins.is_pinned("20", "1"));
        assert!(pins.accept("20", current, vec![message("2")]));
        assert!(!pins.loading() && pins.loaded());
        assert_eq!(pins.list()[0].pinned, Some(true));
        assert!(pins.is_pinned("20", "2"));
    }

    #[test]
    fn answer_replaces_what_was_pinned_in_that_channel_only() {
        let mut pins = Pins::default();
        pins.set_pinned("21", "5", true, false, || None);
        pins.set_pinned("20", "1", true, false, || None);
        let request = pins.start_load();
        pins.accept("20", request, vec![message("2")]);
        assert!(!pins.is_pinned("20", "1") && pins.is_pinned("20", "2"));
        assert!(pins.is_pinned("21", "5"));
    }

    #[test]
    fn pin_changes_keep_the_shown_list_consistent() {
        let mut pins = Pins::default();
        let request = pins.start_load();
        pins.accept("20", request, vec![message("1")]);
        pins.set_pinned("20", "2", true, true, || Some(message("2")));
        pins.set_pinned("20", "2", true, true, || Some(message("2")));
        assert_eq!(pins.list().len(), 2, "a pinned message is listed once");
        pins.set_pinned("20", "1", false, true, || None);
        assert!(!pins.is_pinned("20", "1"));
        assert_eq!(pins.list().iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["2"]);
        pins.set_pinned("20", "2", false, false, || None);
        assert!(!pins.is_pinned("20", "2"));
        assert_eq!(pins.list().len(), 1, "a hidden list is left for the next load");
    }
}
