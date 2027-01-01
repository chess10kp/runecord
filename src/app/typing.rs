mod indicator;

use super::*;

/// Who is typing where, each until a deadline on the tick clock.
#[derive(Default)]
pub struct Typing {
    /// channel -> (user id, display name, expires at); one entry per user, never empty.
    by_channel: HashMap<String, Vec<(String, String, f64)>>,
}

impl Typing {
    /// Notes `user` typing in `channel` until `until`, replacing any earlier note of theirs.
    /// Our own typing (`me`) is never listed.
    pub fn start(&mut self, me: Option<&str>, channel: String, user: String, name: String, until: f64) {
        if me == Some(user.as_str()) {
            return;
        }
        let list = self.by_channel.entry(channel).or_default();
        match list.iter_mut().find(|t| t.0 == user) {
            Some(t) => t.2 = until,
            None => list.push((user, name, until)),
        }
    }

    /// `user` posted in `channel`, so they're done typing there.
    pub fn stop(&mut self, channel: &str, user: &str) {
        if let Some(list) = self.by_channel.get_mut(channel) {
            list.retain(|t| t.0 != user);
            if list.is_empty() {
                self.by_channel.remove(channel);
            }
        }
    }

    /// Drops everything about a channel that went away.
    pub fn forget_channel(&mut self, channel: &str) {
        self.by_channel.remove(channel);
    }

    /// Prunes what expired by `now`. Returns whether `open`'s list changed, and when its
    /// next entry expires.
    pub fn expire(&mut self, now: f64, open: Option<&str>) -> (bool, Option<f64>) {
        let mut changed = false;
        let mut next = None;
        self.by_channel.retain(|channel, list| {
            let before = list.len();
            list.retain(|t| t.2 > now);
            if Some(channel.as_str()) == open {
                changed = list.len() != before;
                next = list.iter().map(|t| t.2).reduce(f64::min);
            }
            !list.is_empty()
        });
        (changed, next)
    }

    /// Names of those still typing in `channel` at `now`, in the order they started.
    pub fn names(&self, channel: &str, now: f64) -> Vec<&str> {
        self.by_channel
            .get(channel)
            .into_iter()
            .flatten()
            .filter(|t| t.2 > now)
            .map(|t| t.1.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(t: &mut Typing, user: &str, until: f64) {
        t.start(Some("me"), "c".into(), user.into(), user.to_uppercase(), until);
    }

    #[test]
    fn refresh_replaces_and_self_is_never_listed() {
        let mut t = Typing::default();
        start(&mut t, "me", 10.0);
        assert!(t.by_channel.is_empty());
        start(&mut t, "a", 10.0);
        start(&mut t, "a", 20.0);
        assert_eq!(t.by_channel["c"], vec![("a".into(), "A".into(), 20.0)]);
    }

    #[test]
    fn expiry_and_posting_prune_and_drop_empty_channels() {
        let mut t = Typing::default();
        start(&mut t, "a", 10.0);
        start(&mut t, "b", 20.0);
        assert_eq!(t.names("c", 15.0), ["B"]);
        assert_eq!(t.expire(15.0, Some("c")), (true, Some(20.0)));
        assert_eq!(t.expire(15.0, Some("c")), (false, Some(20.0)));
        t.stop("c", "b");
        assert!(t.by_channel.is_empty());
        start(&mut t, "a", 10.0);
        assert_eq!(t.expire(10.0, None), (false, None));
        assert!(t.by_channel.is_empty());
    }
}
