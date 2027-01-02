//! Several accounts at once: one shown, the rest connected behind it for their notifications.

use super::*;
use std::rc::Rc;

pub(in crate::app) type Spawn = Rc<dyn Fn() -> Handle>;

impl State {
    /// Logs in to every stored account; the first is shown.
    pub(in crate::app) fn start_accounts(&mut self, spawn: Spawn) {
        self.session.worker = Some(spawn());
        self.account.spawn = Some(spawn);
        if !self.session.persist_token {
            return;
        }
        for (i, (account, token)) in auth::accounts().into_iter().enumerate() {
            let stored = (!account.id.is_empty()).then_some(account);
            if i == 0 {
                self.account.stored = stored;
                self.account.connecting = Some(login::Connecting::default());
                self.login(token);
            } else if let Some(mut other) = self.another() {
                other.account.stored = stored;
                other.account.connecting = Some(login::Connecting::default());
                other.account.behind = true;
                other.login(token);
                self.account.others.push(other);
            }
        }
    }

    /// A fresh state with its own connection, for another account.
    fn another(&self) -> Option<State> {
        Some(State {
            session: SessionState {
                worker: Some((self.account.spawn.as_ref()?)()),
                persist_token: self.session.persist_token,
                ..Default::default()
            },
            notify: notify::Notify::new(self.notify.mode, self.notify.system_enabled),
            assets: AssetsState { players: self.assets.players.for_another(), ..Default::default() },
            navigation: self.navigation.fresh(),
            ..State::default()
        })
    }

    /// Puts this state behind another, which becomes the shown one.
    fn show_instead(&mut self, mut other: State, tx: &mut Tx) {
        self.stop_listening();
        // Behind another, its own ticks can't wake the window.
        self.wake_for_pause(people::listen::clock(), tx);
        if let (guild, Some(channel)) = self.voice_place() {
            self.join_voice_channel(guild, channel);
        }
        self.stop_qr();
        // Nothing looks after a preview behind another account, and the camera would stay on.
        self.leave_camera_page();
        self.drop_family();
        let mut others = std::mem::take(&mut self.account.others);
        let spawn = self.account.spawn.clone();
        // With no channel open, new messages there count as unread and aren't marked read.
        self.account.was_open = self.location.channel.clone();
        self.set_channel(None);
        self.account.behind = true;
        self.notify.current = None;
        other.account.behind = false;
        // Pictures decode for the shown account only; the ones on their way here are asked for
        // again when it is.
        other.assets.cache = self.assets.cache.take();
        other.take_talk_key(self);
        other.video.take_window(&mut self.video);
        other.take_overlay(self);
        self.assets.images.forget_undelivered();
        other.account.spawn = spawn;
        other.notify.mode = self.notify.mode;
        other.unread.window_unfocused = self.unread.window_unfocused;
        std::mem::swap(self, &mut other);
        // A login that was abandoned isn't an account.
        if other.is_account() {
            others.push(other);
        }
        self.account.others = others;
        self.share_volumes();
        self.save_accounts();
        if let Some(channel) = self.account.was_open.take()
            && self.channel(&channel).is_some()
        {
            self.open_channel(&channel, tx);
        }
    }

    pub fn switch_to(&mut self, id: &str, tx: &mut Tx) -> bool {
        let others = &self.account.others;
        let Some(at) = others.iter().position(|o| o.session.me.as_ref().is_some_and(|m| m.id == id)) else {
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
        if !self.session.persist_token || self.account.behind {
            return;
        }
        let of = |s: &State| match &s.session.me {
            Some(u) => Some(auth::Account { id: u.id.clone(), name: u.display().to_owned() }),
            // Not logged in yet, or offline: it's still an account.
            None => s.account.stored.clone(),
        };
        let list: Vec<auth::Account> = of(self).into_iter().chain(self.account.others.iter().filter_map(of)).collect();
        if !list.is_empty()
            && let Err(e) = auth::save_list(&list)
        {
            self.overlays.notice = Some(tf!("Could not save the account list: {e}", e = e));
        }
    }

    /// We just logged in: an older login of the same account ends.
    pub(in crate::app) fn drop_duplicates(&mut self) {
        let Some(me) = self.session.me.as_ref().map(|m| m.id.clone()) else { return };
        self.account.others.retain(|o| {
            let id = o.session.me.as_ref().map(|m| &m.id).or(o.account.stored.as_ref().map(|a| &a.id));
            id != Some(&me)
        });
    }

    /// Lets the accounts behind take in their events and shows their alerts.
    pub(super) fn tick_others(&mut self) -> bool {
        let now = self.now;
        let mut changed = false;
        let mut alert = None;
        for other in &mut self.account.others {
            // Its focus, scrolling and title changes aren't for this window.
            changed |= other.tick(now, &mut Tx::default());
            if let Some(mut n) = other.notify.current.take()
                && let Some(me) = &other.session.me
            {
                n.account = Some((me.id.clone(), me.display().to_owned()));
                alert = Some(n);
            }
        }
        for other in &mut self.account.others {
            let Some(me) = &other.session.me else { continue };
            for mut n in other.game_overlay.take_notes() {
                n.account = Some((me.id.clone(), me.display().to_owned()));
                self.game_overlay.note(n);
            }
        }
        // An account whose session ended is no longer logged in.
        let before = self.account.others.len();
        self.account.others.retain(State::is_account);
        if before != self.account.others.len() {
            self.save_accounts();
        }
        if alert.is_some() {
            self.notify.current = alert;
        }
        changed
    }

    /// Logged in, or stored and not refused.
    fn is_account(&self) -> bool {
        self.session.me.is_some() || self.login.busy() || self.account.stored.is_some()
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
        (self.account.behind || self.has_other_accounts()).then(|| self.session.me.as_ref().map(User::display)).flatten()
    }

    /// A login came to nothing. One with a rejected token isn't tried again.
    pub(in crate::app) fn login_refused(&mut self, rejected: bool) {
        self.account.renewing = false;
        self.account.connecting = None;
        if rejected {
            self.account.stored = None;
        }
    }

    pub(in crate::app) fn account_menu(&self) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = self
            .account
            .others
            .iter()
            .filter_map(|o| {
                let me = o.session.me.as_ref()?;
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
        assert!(s.session.me.is_none() && s.channels.all().next().is_none() && s.location.screen == Screen::Login);
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t2".into() }, &mut tx);
        assert_eq!(s.account.others.len(), 1);
        while first.try_recv().is_ok() {}
        // It was reading channel 20 when it went behind: that isn't marked read now.
        s.account.others[0].unread.clear_unread();
        s.account.others[0].apply(message("20"), &mut tx);
        assert!(first.try_recv().is_err(), "nothing is acknowledged unseen");
        s.tick(1.0, &mut tx);
        let n = s.notify.current.clone().unwrap();
        assert_eq!(n.account.as_ref().unwrap().1, "Ann");
        assert!(!s.unread.is_unread("20"), "the shown account has nothing to do with it");
        assert_eq!(s.others_badge(), 1);
        s.cmd(Cmd::Typing { channel: "x".into() });
        assert!(first.try_recv().is_err(), "requests go out as the shown account");
        let ann = n.account.unwrap().0;
        assert!(s.switch_to(&ann, &mut tx));
        assert_eq!((s.session.me.as_ref().unwrap().id.as_str(), s.location.channel.as_deref()), (ann.as_str(), Some("20")));
        assert_eq!(s.account.others[0].session.me.as_ref().unwrap().id, "500");
    }

    #[test]
    fn a_games_answer_stays_with_the_account_that_was_asked() {
        use crate::presence::{self, testing::Client};
        const GAME: &str = "400000000000000077";
        fn tick(s: &mut State) {
            s.party_tick(&mut Tx::default());
            for other in &mut s.account.others {
                other.party_tick(&mut Tx::default());
            }
        }
        fn ask(s: &mut State, game: &mut Client, id: &str) {
            let m = json!({"id": id, "channel_id": "70", "author": {"id": "8", "username": "cleo"},
                "activity": {"type": 5, "party_id": "ours"}, "application": {"id": GAME, "name": "Deep Rift"}});
            s.people_dispatch("MESSAGE_CREATE", &m, &mut Tx::default());
            assert_eq!(game.hear()["evt"], presence::JOIN_REQUEST);
        }
        fn accept(game: &mut Client) -> Value {
            game.command("SEND_ACTIVITY_JOIN_INVITE", json!({"user_id": "8"}))["data"]["code"].clone()
        }
        let socket = presence::testing::open();
        let mut game = socket.connect(GAME);
        game.command("SET_ACTIVITY", json!({"activity": {"party": {"id": "ours"}, "secrets": {"join": "s"}}}));
        game.subscribe("SUBSCRIBE", presence::JOIN_REQUEST);

        let mut tx = Tx::default();
        let (mut s, mut first, made) = two_accounts();
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t".into() }, &mut tx);
        let ann = s.account.others[0].session.me.as_ref().unwrap().id.clone();
        people::party::scene_our_game(&mut s, [1, 4]);
        people::party::scene_our_game(&mut s.account.others[0], [1, 4]);
        tick(&mut s);
        ask(&mut s, &mut game, "900");
        assert!(s.switch_to(&ann, &mut tx));
        tick(&mut s);
        assert_eq!(accept(&mut game), 4012, "the other account was asked");

        // Answered just before the switch: the account that comes back was once asked by the
        // same person, and still doesn't act on it.
        ask(&mut s, &mut game, "901");
        assert_eq!(accept(&mut game), Value::Null);
        assert!(s.switch_to("500", &mut tx));
        tick(&mut s);
        let posts = |rx: &mut UnboundedReceiver<Cmd>| std::iter::from_fn(|| testing::next_call(rx)).filter(|(_, r)| r.path == "/channels/70/messages").count();
        assert_eq!((posts(&mut first), posts(&mut made.borrow_mut()[0])), (0, 0));

        ask(&mut s, &mut game, "902");
        s.logout();
        tick(&mut s);
        assert_eq!(accept(&mut game), 4012, "whoever was asked logged out");
    }

    #[test]
    fn an_error_of_a_hidden_account_is_read_out_once_it_is_shown() {
        let (mut s, _first, _made) = two_accounts();
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t2".into() }, &mut Tx::default());
        let ann = s.account.others[0].session.me.as_ref().unwrap().id.clone();
        s.account.others[0].overlays.notice = Some("Send failed".into());
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        let said = |rt: &mut rune::Runtime<State>| rt.take_announcements().iter().any(|a| a.0 == "Send failed");
        rt.update(|s, tx| _ = s.tick(1.0, tx));
        assert!(!said(&mut rt));
        rt.update(move |s, tx| {
            s.switch_to(&ann, tx);
            s.tick(2.0, tx);
        });
        assert!(said(&mut rt));
    }

    #[test]
    fn events_left_from_an_ended_session_stay_out_of_the_next_account() {
        let mut tx = Tx::default();
        let (mut s, _first, _made) = two_accounts();
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t".into() }, &mut tx);
        let (send, events) = std::sync::mpsc::channel();
        s.session.worker.as_mut().unwrap().events = events;
        let names = |s: &State| s.guilds.list().iter().map(|g| g.id.clone()).collect::<Vec<_>>();
        let before = names(&s.account.others[0]);
        send.send(Event::LoggedOut).unwrap();
        send.send(Event::Guilds(vec![Guild { id: "stale".into(), ..Default::default() }])).unwrap();
        s.drain(&mut tx);
        assert_ne!(s.session.me.as_ref().unwrap().id, "500");
        assert_eq!(names(&s), before);
    }

    #[test]
    fn an_unreachable_discord_keeps_the_login() {
        let mut tx = Tx::default();
        let (mut s, _first, made) = two_accounts();
        let ann = s.account.others[0].session.me.clone().unwrap();
        s.account.others.clear();
        s.account.stored = Some(auth::Account { id: ann.id.clone(), name: "Ann".into() });
        s.login("t".into());
        s.apply(Event::Unreachable("network error".into()), &mut tx);
        assert!(s.account.connecting.is_some() && s.login.error().is_none() && s.is_account());
        // Logging in by hand meanwhile replaces the waiting login of the same account.
        s.add_account(&mut tx);
        assert!(s.account.connecting.is_none() && s.has_other_accounts());
        s.apply(Event::LoggedIn { user: ann.clone(), token: "t".into() }, &mut tx);
        assert!(!s.has_other_accounts());
        assert!(made.borrow()[0].is_closed(), "the waiting login ended");
        // A reload that can't get through stays where the user is.
        s.apply(Event::Unreachable("network error".into()), &mut tx);
        assert!(s.location.screen == Screen::Main && s.account.connecting.is_none());
        s.session.me = None;
        s.apply(Event::Unreachable("network error".into()), &mut tx);
        s.apply(Event::LoginFailed { why: "Discord rejected that token.".into(), rejected: true }, &mut tx);
        assert!(s.account.connecting.is_none() && s.login.error().is_some() && s.location.screen == Screen::Login);
    }

    #[test]
    fn only_a_rejected_token_forgets_the_account_whatever_the_words() {
        for (why, rejected) in [("Discord hat dieses Token abgelehnt.", true), ("The proxy rejected the connection", false)] {
            let (mut s, _rx) = testing::state();
            s.account.stored = Some(auth::Account { id: "1".into(), name: "Ann".into() });
            s.apply(Event::LoginFailed { why: why.into(), rejected }, &mut Tx::default());
            assert_eq!(s.account.stored.is_none(), rejected, "{why}");
            assert_eq!(s.login.error(), Some(why));
        }
    }

    #[test]
    fn logging_in_twice_or_out_leaves_one_of_each() {
        let mut tx = Tx::default();
        let (mut s, _first, made) = two_accounts();
        let ann = s.account.others[0].session.me.clone().unwrap();
        s.apply(Event::LoggedIn { user: ann.clone(), token: "again".into() }, &mut tx);
        assert!(s.account.others.is_empty(), "the same account isn't listed twice");
        s.add_account(&mut tx);
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t".into() }, &mut tx);
        s.logout();
        assert!(made.borrow()[1].is_closed(), "its connection ended with it");
        assert_eq!(s.session.me.as_ref().unwrap().id, ann.id);
        assert!(!s.has_other_accounts() && !s.is_behind());
        s.add_account(&mut tx);
        s.back_to_account(&mut tx);
        assert!(s.session.me.is_some() && !s.has_other_accounts(), "an abandoned login isn't kept");
    }

    #[test]
    fn the_camera_preview_ends_when_its_account_or_window_goes_away() {
        let mut tx = Tx::default();
        let (mut s, _first, _made) = two_accounts();
        s.apply(Event::LoggedIn { user: demo_user("500", "Second"), token: "t".into() }, &mut tx);
        let ann = s.account.others[0].session.me.clone().unwrap().id;
        let preview = |s: &mut State| {
            video::scene_effects_blur(s);
            assert!(s.previewing());
        };
        let off = |s: &State| !s.previewing() && s.account.others.iter().all(|o| !o.previewing());

        assert!(s.switch_to(&ann, &mut tx));
        preview(&mut s);
        assert!(s.switch_to("500", &mut tx));
        assert!(off(&s), "switched");
        assert!(s.switch_to(&ann, &mut tx));
        assert!(off(&s), "and it doesn't start again by itself");

        preview(&mut s);
        s.add_account(&mut tx);
        assert!(off(&s), "added one");
        assert!(s.switch_to(&ann, &mut tx));

        preview(&mut s);
        s.window_closed();
        assert!(off(&s), "closed to the tray");

        preview(&mut s);
        s.logout();
        assert!(off(&s) && s.session.me.as_ref().unwrap().id == "500", "logged out");
    }
}
