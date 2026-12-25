//! Several accounts at once: one shown, the rest connected behind it for their notifications.

use super::*;
use std::rc::Rc;

/// Seconds between attempts to reach an account behind.
const RETRY: f64 = 30.0;

pub(in crate::app) type Spawn = Rc<dyn Fn() -> Handle>;

impl State {
    /// Logs in to every stored account; the first is shown.
    pub(in crate::app) fn start_accounts(&mut self, spawn: Spawn) {
        self.worker = Some(spawn());
        self.account.spawn = Some(spawn);
        if !self.persist_token {
            return;
        }
        for (i, (account, token)) in auth::accounts().into_iter().enumerate() {
            let stored = (!account.id.is_empty()).then(|| (account, token.clone()));
            if i == 0 {
                self.account.stored = stored;
                self.login(token);
            } else if let Some(mut other) = self.another() {
                other.account.stored = stored;
                other.account.behind = true;
                other.login(token);
                self.account.others.push(other);
            }
        }
    }

    /// A fresh state with its own connection, for another account.
    fn another(&self) -> Option<State> {
        Some(State {
            worker: Some((self.account.spawn.as_ref()?)()),
            persist_token: self.persist_token,
            system_notifications: self.system_notifications,
            notification_mode: self.notification_mode,
            media_waker: self.media_waker.clone(),
            history_path: self.history_path.clone(),
            ..State::default()
        })
    }

    /// Puts this state behind another, which becomes the shown one.
    fn show_instead(&mut self, mut other: State, tx: &mut Tx) {
        if let Some(channel) = self.voice_channel.clone() {
            let guild = self.voice_guild.clone();
            self.join_voice_channel(guild, channel);
        }
        self.stop_qr();
        let mut others = std::mem::take(&mut self.account.others);
        let spawn = self.account.spawn.clone();
        // With no channel open, new messages there count as unread and aren't marked read.
        self.account.was_open = self.channel.clone();
        self.set_channel(None);
        self.account.behind = true;
        self.notification = None;
        other.account.behind = false;
        // Pictures decode for the shown account only; the ones on their way here are asked for
        // again when it is.
        other.cache = self.cache.take();
        let loaded = &self.images;
        self.requested.retain(|url| loaded.contains_key(url));
        other.account.spawn = spawn;
        other.notification_mode = self.notification_mode;
        std::mem::swap(self, &mut other);
        // A login that was abandoned isn't an account.
        if other.is_account() {
            others.push(other);
        }
        self.account.others = others;
        self.save_accounts();
        if let Some(channel) = self.account.was_open.take()
            && self.channel(&channel).is_some()
        {
            self.open_channel(&channel, tx);
        }
    }

    pub fn switch_to(&mut self, id: &str, tx: &mut Tx) -> bool {
        let others = &self.account.others;
        let Some(at) = others.iter().position(|o| o.me.as_ref().is_some_and(|m| m.id == id)) else {
            return self.is_me(id);
        };
        let other = self.account.others.remove(at);
        self.show_instead(other, tx);
        true
    }

    /// Opens the login page for one more account.
    pub(in crate::app) fn add_account(&mut self, tx: &mut Tx) {
        if let Some(new) = self.another() {
            self.show_instead(new, tx);
        }
    }

    pub(in crate::app) fn has_other_accounts(&self) -> bool {
        !self.account.others.is_empty()
    }

    /// From the login page of an added account, back to one that is logged in.
    pub(in crate::app) fn back_to_account(&mut self, tx: &mut Tx) {
        if let Some(other) = self.account.others.pop() {
            self.show_instead(other, tx);
        }
    }

    /// Records the accounts, the shown one first.
    pub(in crate::app) fn save_accounts(&mut self) {
        if !self.persist_token || self.account.behind {
            return;
        }
        let of = |s: &State| match &s.me {
            Some(u) => Some(auth::Account { id: u.id.clone(), name: u.display().to_owned() }),
            // Not logged in yet, or offline: it's still an account.
            None => s.account.stored.as_ref().map(|a| a.0.clone()),
        };
        let list: Vec<auth::Account> = of(self).into_iter().chain(self.account.others.iter().filter_map(of)).collect();
        if !list.is_empty()
            && let Err(e) = auth::save_list(&list)
        {
            self.notice = Some(tf!("Could not save the account list: {e}", e = e));
        }
    }

    /// We just logged in: an older login of the same account ends.
    pub(in crate::app) fn drop_duplicates(&mut self) {
        let Some(me) = self.me.as_ref().map(|m| m.id.clone()) else { return };
        self.account.others.retain(|o| o.me.as_ref().is_none_or(|m| m.id != me));
    }

    /// Lets the accounts behind take in their events and shows their alerts.
    pub(super) fn tick_others(&mut self, tx: &mut Tx) -> bool {
        let now = self.now;
        let mut changed = false;
        let mut alert = None;
        for other in &mut self.account.others {
            // Its focus, scrolling and title changes aren't for this window.
            changed |= other.tick(now, &mut Tx::default());
            if other.me.is_none()
                && !other.logging_in
                && let Some((_, token)) = other.account.stored.clone()
            {
                // It couldn't be reached: try again from time to time.
                if now >= other.account.retry_at {
                    other.account.retry_at = now + RETRY;
                    other.login(token);
                }
                tx.wake_after(std::time::Duration::from_secs_f64(RETRY));
            }
            if let Some(mut n) = other.notification.take()
                && let Some(me) = &other.me
            {
                n.account = Some((me.id.clone(), me.display().to_owned()));
                alert = Some(n);
            }
        }
        // An account whose session ended is no longer logged in.
        let before = self.account.others.len();
        self.account.others.retain(State::is_account);
        if before != self.account.others.len() {
            self.save_accounts();
        }
        if alert.is_some() {
            self.notification = alert;
        }
        changed
    }

    /// Logged in, or stored and not refused.
    fn is_account(&self) -> bool {
        self.me.is_some() || self.logging_in || self.account.stored.is_some()
    }

    pub(in crate::app) fn is_behind(&self) -> bool {
        self.account.behind
    }

    /// Mentions waiting in the other accounts.
    pub(in crate::app) fn others_badge(&self) -> u64 {
        self.account.others.iter().map(State::total_badge).sum()
    }

    /// "(name)" after alert titles once there are several accounts.
    pub(in crate::app) fn account_tag(&self) -> Option<&str> {
        (self.account.behind || self.has_other_accounts()).then(|| self.me.as_ref().map(User::display)).flatten()
    }

    /// A refused login isn't tried again; one that couldn't be reached is.
    pub(in crate::app) fn login_refused(&mut self, why: &str) {
        self.account.renewing = false;
        if why.contains("rejected") {
            self.account.stored = None;
        }
    }

    pub(in crate::app) fn account_menu(&self) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = self
            .account
            .others
            .iter()
            .filter_map(|o| {
                let me = o.me.as_ref()?;
                let id = me.id.clone();
                let label = match o.total_badge() {
                    0 => me.display().to_owned(),
                    n => format!("{} ({n})", me.display()),
                };
                Some(MenuItem::new(label, move |s, tx| _ = s.switch_to(&id, tx)))
            })
            .collect();
        if self.account.spawn.is_some() {
            items.push(MenuItem::new(tr("Add an account"), |s, tx| s.add_account(tx)));
        }
        items
    }

    /// After logging out: another account takes the window, if there is one.
    pub(in crate::app) fn fall_back(&mut self, others: Vec<State>, spawn: Option<Spawn>) {
        self.account.spawn = spawn;
        self.account.others = others;
        if self.has_other_accounts() {
            self.back_to_account(&mut Tx::default());
        }
    }

    /// What logging out keeps.
    pub(in crate::app) fn take_accounts(&mut self) -> (Vec<State>, Option<Spawn>) {
        (std::mem::take(&mut self.account.others), self.account.spawn.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;
    use std::cell::RefCell;
    use tokio::sync::mpsc::UnboundedReceiver;

    type Sent = Rc<RefCell<Vec<UnboundedReceiver<Cmd>>>>;

    fn two_accounts() -> (State, UnboundedReceiver<Cmd>, Sent) {
        let (mut s, rx) = testing::state();
        let made: Sent = Rc::default();
        let keep = made.clone();
        s.account.spawn = Some(Rc::new(move || {
            let (cmds, rx) = tokio::sync::mpsc::unbounded_channel();
            let (_, events) = std::sync::mpsc::channel();
            keep.borrow_mut().push(rx);
            Handle { cmds, events }
        }));
        s.add_account(&mut Tx::default());
        (s, rx, made)
    }

    fn message(channel: &str) -> Event {
        let m = json!({"id": "9000", "channel_id": channel, "guild_id": "100", "content": "x", "mention_everyone": true,
            "author": {"id": "9", "username": "bob"}, "timestamp": "2026-12-20T05:59:03+00:00"});
        Event::Message(serde_json::from_value(m).unwrap())
    }

    #[test]
    fn accounts_keep_their_own_state_and_the_hidden_one_still_alerts() {
        let mut tx = Tx::default();
        let (mut s, mut first, _made) = two_accounts();
        assert!(s.me.is_none() && s.channels.is_empty() && s.screen == Screen::Login);
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t2".into() }, &mut tx);
        assert_eq!(s.account.others.len(), 1);
        while first.try_recv().is_ok() {}
        // It was reading channel 20 when it went behind: that isn't marked read now.
        s.account.others[0].unread.clear();
        s.account.others[0].apply(message("20"), &mut tx);
        assert!(first.try_recv().is_err(), "nothing is acknowledged unseen");
        s.tick(1.0, &mut tx);
        let n = s.notification.clone().unwrap();
        assert_eq!(n.account.as_ref().unwrap().1, "Ann");
        assert!(!s.unread.contains("20"), "the shown account has nothing to do with it");
        assert_eq!(s.others_badge(), 1);
        s.cmd(Cmd::Typing { channel: "x".into() });
        assert!(first.try_recv().is_err(), "requests go out as the shown account");
        let ann = n.account.unwrap().0;
        assert!(s.switch_to(&ann, &mut tx));
        assert_eq!((s.me.as_ref().unwrap().id.as_str(), s.channel.as_deref()), (ann.as_str(), Some("20")));
        assert_eq!(s.account.others[0].me.as_ref().unwrap().id, "500");
    }

    #[test]
    fn events_left_from_an_ended_session_stay_out_of_the_next_account() {
        let mut tx = Tx::default();
        let (mut s, _first, _made) = two_accounts();
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t".into() }, &mut tx);
        let (send, events) = std::sync::mpsc::channel();
        s.worker.as_mut().unwrap().events = events;
        let names = |s: &State| s.guilds.iter().map(|g| g.id.clone()).collect::<Vec<_>>();
        let before = names(&s.account.others[0]);
        send.send(Event::LoggedOut).unwrap();
        send.send(Event::Guilds(vec![Guild { id: "stale".into(), ..Default::default() }])).unwrap();
        s.drain(&mut tx);
        assert_ne!(s.me.as_ref().unwrap().id, "500");
        assert_eq!(names(&s), before);
    }

    #[test]
    fn logging_in_twice_or_out_leaves_one_of_each() {
        let mut tx = Tx::default();
        let (mut s, _first, made) = two_accounts();
        let ann = s.account.others[0].me.clone().unwrap();
        s.apply(Event::LoggedIn { user: ann.clone(), token: "again".into() }, &mut tx);
        assert!(s.account.others.is_empty(), "the same account isn't listed twice");
        s.add_account(&mut tx);
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t".into() }, &mut tx);
        s.logout();
        assert!(made.borrow()[1].is_closed(), "its connection ended with it");
        assert_eq!(s.me.as_ref().unwrap().id, ann.id);
        assert!(!s.has_other_accounts() && !s.is_behind());
        s.add_account(&mut tx);
        s.back_to_account(&mut tx);
        assert!(s.me.is_some() && !s.has_other_accounts(), "an abandoned login isn't kept");
    }
}
