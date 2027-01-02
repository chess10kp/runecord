//! The song someone plays on Spotify, and listening to it along with them on our own Spotify.

mod session;
mod view;

use super::*;
use crate::spotify::{Action, Linked, Playing, Problem};
pub(in crate::app) use session::Song;
use session::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
pub(in crate::app) use view::*;

/// Unix milliseconds, as songs are timed.
pub(in crate::app) fn clock() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn wake_at(at: i64, now: i64, tx: &mut Tx) {
    tx.wake_after(Duration::from_millis((at - now).max(1) as u64));
}

/// Why listening along with this person, or playing a song of theirs, didn't work.
struct Trouble {
    user: User,
    problem: Problem,
    /// The one song that was to be played.
    track: Option<String>,
}

#[derive(Default)]
pub struct Listening {
    session: Option<Session>,
    trouble: Option<Trouble>,
    pausing: Option<Pausing>,
    /// Spotify asked for no requests until then.
    quiet_until: i64,
    /// The second a song's progress was last drawn for.
    drawn: i64,
}

impl Listening {
    /// The session and what it asked, if this answers it.
    fn answered(&mut self, id: u64) -> Option<(&mut Session, Sent)> {
        let session = self.session.as_mut()?;
        let (_, sent) = session.waiting.take_if(|w| w.0 == id)?;
        Some((session, sent))
    }
}

impl State {
    pub(super) fn listen_tick(&mut self, tx: &mut Tx) -> bool {
        if self.location.screen == Screen::Login {
            self.stop_listening();
            return false;
        }
        self.listen_step(clock(), tx)
    }

    pub(super) fn listen_dispatch(&mut self, kind: &str) -> bool {
        let waited = kind == "USER_CONNECTIONS_UPDATE" && self.people.listening.trouble.as_ref().is_some_and(|t| t.problem == Problem::NotLinked);
        if waited {
            self.people.listening.trouble = None;
            self.toast(tr("Your connections changed. Try again."));
        }
        waited
    }

    /// Does what is due at `now`.
    fn listen_step(&mut self, now: i64, tx: &mut Tx) -> bool {
        // First, so that it can't stop what a new session starts.
        self.pause_when_due(now, tx);
        let changed = self.advance(now, tx);
        self.share_song();
        self.draw_progress(now, tx) || changed
    }

    fn advance(&mut self, now: i64, tx: &mut Tx) -> bool {
        let Listening { session: Some(session), quiet_until, .. } = &mut self.people.listening else { return false };
        let quiet = *quiet_until - now;
        if quiet > MOST_WAIT as i64 * 1000 {
            self.listening_over(End::Trouble(Problem::Busy(quiet as u64 / 1000)), now, tx);
            return true;
        }
        if quiet > 0 {
            wake_at(*quiet_until, now, tx);
            return false;
        }
        let presence = self.people.presences.get(&session.user.id);
        let status = presence.map_or("offline", |p| p.status.as_str());
        let cmd = match session.next(status, presence.and_then(|p| p.song.as_deref()), now) {
            Next::Wait(until) => {
                if let Some(until) = until {
                    wake_at(until, now, tx);
                }
                return false;
            }
            Next::Token => {
                let id = next_id();
                session.waiting = Some((id, Sent::Token));
                Cmd::SpotifyToken { id }
            }
            Next::Do(action, after) => {
                let Some(token) = session.token.clone() else { return false };
                let id = next_id();
                let before = std::mem::replace(&mut session.heard, after);
                session.drifted = false;
                session.waiting = Some((id, Sent::Do(action.clone(), before)));
                Cmd::Spotify { id, token, action }
            }
            Next::Over(end) => {
                self.listening_over(end, now, tx);
                return true;
            }
        };
        self.cmd(cmd);
        true
    }

    pub(in crate::app) fn spotify_linked(&mut self, id: u64, result: Result<Linked, Problem>, now: i64, tx: &mut Tx) {
        let Some((session, _)) = self.people.listening.answered(id) else { return };
        match result {
            Ok(linked) => {
                session.token = Some(linked.token);
                session.shown = linked.shown;
            }
            Err(problem) => {
                if let Some(end) = session.failed(problem, now) {
                    self.listening_over(end, now, tx);
                }
            }
        }
    }

    pub(in crate::app) fn spotify_answered(&mut self, id: u64, result: Result<Option<Playing>, Problem>, now: i64, tx: &mut Tx) {
        let listening = &mut self.people.listening;
        if let Err(Problem::Busy(seconds)) = &result {
            // A day at most, so that no answer can overflow it.
            listening.quiet_until = listening.quiet_until.max(now + (*seconds).clamp(1, 86_400) as i64 * 1000);
        }
        if let Some(mut pausing) = listening.pausing.take_if(|p| p.sent == Some(id)) {
            if matches!(result, Err(Problem::Busy(_))) {
                pausing.sent = None;
                self.pause_after(pausing, now);
            }
            return;
        }
        let Some((session, Sent::Do(action, before))) = listening.answered(id) else { return };
        // The player has nothing to pause or can't be moved just now; the next look tells more.
        let harmless = match &action {
            Action::Pause { .. } => matches!(result, Err(Problem::Refused(_) | Problem::NoDevice)),
            Action::Seek { .. } => matches!(result, Err(Problem::Refused(_))),
            _ => false,
        };
        let end = match result {
            Ok(found) => session.done(action, found, now),
            Err(_) if harmless => session.done(action, None, now),
            Err(problem) => {
                session.heard = before;
                session.failed(problem, now)
            }
        };
        if let Some(end) = end {
            self.listening_over(end, now, tx);
        }
    }

    fn listening_over(&mut self, end: End, now: i64, tx: &mut Tx) {
        let Some(session) = &self.people.listening.session else { return };
        let (user, once) = (session.user.clone(), session.once.clone());
        match end {
            End::Gone => {
                self.leave(true, now);
                self.toast(tf!("{name} stopped listening to Spotify", name = self.friend_name(&user)));
            }
            End::Ours => {
                self.leave(false, now);
                self.toast(tr("No longer listening along, as you paused or changed your Spotify"));
            }
            End::Played => {
                self.leave(false, now);
                self.toast(tr("Playing on your Spotify"));
            }
            End::Trouble(problem) => {
                // Once every request is used up, a pause is turned away too.
                self.leave(problem != Problem::Quota, now);
                self.people.listening.trouble = Some(Trouble { user, problem, track: once });
            }
        }
    }

    /// Ends the session and our part in the party. `pause` stops the song if it still plays here.
    fn leave(&mut self, pause: bool, now: i64) {
        let Some(session) = self.people.listening.session.take() else { return };
        self.people.activities.set_song(None);
        if let Some(pausing) = session.into_pausing().filter(|_| pause) {
            self.pause_after(pausing, now);
        }
    }

    /// Pauses our player as soon as Spotify takes requests.
    fn pause_after(&mut self, pausing: Pausing, now: i64) {
        let quiet = self.people.listening.quiet_until;
        if now >= quiet {
            self.people.listening.pausing = Some(pausing);
            self.send_pause();
        } else if quiet < pausing.end_ms {
            self.people.listening.pausing = Some(pausing);
            self.toast(tf!("Spotify takes no requests for now. The music pauses in {seconds} s.", seconds = (quiet - now + 999) / 1000));
        } else {
            self.toast(tr("Spotify takes no requests for now. The song plays to its end."));
        }
    }

    fn send_pause(&mut self) {
        let Some(pausing) = &mut self.people.listening.pausing else { return };
        let id = next_id();
        pausing.sent = Some(id);
        let cmd = Cmd::Spotify { id, token: pausing.token.clone(), action: Action::Pause { track: pausing.track.clone() } };
        self.cmd(cmd);
    }

    fn pause_when_due(&mut self, now: i64, tx: &mut Tx) {
        let listening = &self.people.listening;
        if listening.pausing.as_ref().is_some_and(|p| p.sent.is_none()) && now >= listening.quiet_until {
            self.send_pause();
        }
        self.wake_for_pause(now, tx);
    }

    /// Has the app woken when a pause that waits is due.
    pub(in crate::app) fn wake_for_pause(&self, now: i64, tx: &mut Tx) {
        let listening = &self.people.listening;
        if listening.pausing.as_ref().is_some_and(|p| p.sent.is_none()) {
            wake_at(listening.quiet_until, now, tx);
        }
    }

    /// We stop, or this account goes away.
    pub(in crate::app) fn stop_listening(&mut self) {
        self.leave(true, clock());
    }

    /// Why this person's song can't be listened to along; `None` when it can.
    fn cant_listen(&self, user: &User, now: i64) -> Option<String> {
        let name = self.friend_name(user);
        let Some(song) = self.presence(&user.id).and_then(|p| p.song.as_deref()).filter(|s| !s.is_over(now)) else {
            return Some(tf!("{name} isn't listening to Spotify right now.", name = name));
        };
        let me = self.session.me.as_ref().map_or("", |m| m.id.as_str());
        if song.followed().is_none() {
            Some(tr("This song can't be listened to along.").into())
        } else if song.party.as_deref().and_then(|p| p.strip_prefix("spotify:")) == Some(me) {
            Some(tf!("{name} is listening along with you.", name = name))
        } else if !self.people.is_friend(&user.id) {
            // Discord tells us of everyone's next song only for friends.
            Some(tr("You can only listen along with friends.").into())
        } else {
            None
        }
    }

    fn listen_along(&mut self, user: &User, now: i64, tx: &mut Tx) {
        self.leave(true, now);
        self.people.listening.trouble = None;
        match self.cant_listen(user, now) {
            Some(why) => self.toast(why),
            None => {
                self.people.listening.session = Some(Session::new(user.clone(), None));
                self.listen_step(now, tx);
            }
        }
    }

    /// Plays one song on our Spotify, which ends listening along.
    fn play_song(&mut self, user: &User, track: String, now: i64, tx: &mut Tx) {
        self.leave(false, now);
        let listening = &mut self.people.listening;
        listening.trouble = None;
        // The song replaces the one that was to be paused, or is the same.
        listening.pausing = None;
        self.people.listening.session = Some(Session::new(user.clone(), Some(track)));
        self.listen_step(now, tx);
    }

    fn open_site(&mut self, url: &str, tx: &mut Tx) {
        if tx.open_url(url).is_err() {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }

    fn friend_name(&self, user: &User) -> String {
        let nickname = self.people.friend(&user.id).and_then(|r| r.nickname.clone());
        nickname.unwrap_or_else(|| user.display().to_owned())
    }

    /// Shows the shared song on our account, unless the account keeps Spotify or itself hidden.
    fn share_song(&mut self) {
        let visible = self.own_status() != "invisible";
        let session = self.people.listening.session.as_ref().filter(|s| visible && s.shown && s.plays());
        let song = session.and_then(|s| self.people.presences.get(&s.user.id)?.song.as_deref()?.activity());
        self.people.activities.set_song(song);
    }

    /// Moves the progress on an open profile once a second.
    fn draw_progress(&mut self, now: i64, tx: &mut Tx) -> bool {
        let open = self.people.profile_user.as_ref().and_then(|u| self.people.presences.get(&u.id)?.song.as_deref());
        // Showing the window again runs this once more.
        if self.is_behind() || !tx.window_visible() || open.is_none_or(|s| now > s.end_ms) {
            return false;
        }
        tx.wake_after(Duration::from_millis(1000 - now.rem_euclid(1000) as u64));
        let second = now / 1000;
        std::mem::replace(&mut self.people.listening.drawn, second) != second
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;
    use crate::spotify::Token;
    use tokio::sync::mpsc::UnboundedReceiver;

    const ONE: &str = "0000000000000000000001";
    const TWO: &str = "0000000000000000000002";
    const LENGTH: i64 = 200_000;
    const T: i64 = 1_800_000_000_000;

    /// What was asked of Spotify: a token when there is no action.
    fn asked(rx: &mut UnboundedReceiver<Cmd>) -> Option<(u64, Option<Action>)> {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Cmd::SpotifyToken { id } => return Some((id, None)),
                Cmd::Spotify { id, action, .. } => return Some((id, Some(action))),
                _ => {}
            }
        }
        None
    }

    struct Rig {
        s: State,
        rx: UnboundedReceiver<Cmd>,
        now: i64,
        tx: Tx,
    }

    impl Rig {
        fn new() -> Self {
            let (mut s, rx) = testing::state();
            scene_friends(&mut s);
            let mut rig = Rig { s, rx, now: T, tx: Tx::default() };
            rig.plays(ONE, T - 30_000);
            rig
        }

        fn bob(&mut self, status: &str, activities: Value) {
            self.s.presence_dispatch("PRESENCE_UPDATE", &json!({"user": {"id": "9"}, "status": status, "activities": activities}));
        }

        fn plays(&mut self, track: &str, start: i64) {
            self.bob("online", json!([{"type": 2, "name": "Spotify", "details": "Song", "state": "A; B", "sync_id": track, "flags": 48,
                "timestamps": {"start": start, "end": start + LENGTH}, "party": {"id": "spotify:9"},
                "assets": {"large_image": "spotify:ab12", "large_text": "Album"}}]));
        }

        /// Time passes, and what is asked then.
        fn after(&mut self, ms: i64) -> Option<(u64, Option<Action>)> {
            self.now += ms;
            self.s.listen_step(self.now, &mut self.tx);
            asked(&mut self.rx)
        }

        fn listen(&mut self) -> u64 {
            self.s.listen_along(&demo_user("9", "Bob"), self.now, &mut self.tx);
            let (id, action) = asked(&mut self.rx).expect("a token is asked for");
            assert_eq!(action, None);
            id
        }

        fn token(&mut self, id: u64) {
            self.s.spotify_linked(id, Ok(Linked { token: Token::new("t"), shown: true }), self.now, &mut self.tx);
        }

        fn answer(&mut self, id: u64, result: Result<Option<Playing>, Problem>) {
            self.s.spotify_answered(id, result, self.now, &mut self.tx);
        }

        /// Listening along with Bob, whose first song plays.
        fn joined() -> Self {
            let mut rig = Self::new();
            let id = rig.listen();
            rig.token(id);
            let (id, action) = rig.after(0).unwrap();
            assert_eq!(action, Some(Action::Play { track: ONE.into(), at_ms: 30_000 }));
            assert_eq!(rig.song(), None, "nothing is shared before it plays");
            rig.answer(id, Ok(None));
            assert_eq!(rig.after(0), None);
            rig
        }

        fn song(&self) -> Option<&Value> {
            self.s.people.activities.song()
        }

        fn active(&self) -> bool {
            self.s.people.listening.session.is_some()
        }

        fn trouble(&self) -> Option<&Problem> {
            self.s.people.listening.trouble.as_ref().map(|t| &t.problem)
        }
    }

    fn playing(track: &str, at_ms: i64) -> Result<Option<Playing>, Problem> {
        Ok(Some(Playing { track: Some(track.into()), original: None, playing: true, at_ms, length_ms: Some(LENGTH) }))
    }

    #[test]
    fn our_player_follows_songs_seeks_pauses_and_resumes() {
        let mut r = Rig::joined();
        r.plays(TWO, r.now + 2_000);
        let (id, action) = r.after(2_500).unwrap();
        assert_eq!(action, Some(Action::Play { track: TWO.into(), at_ms: 500 }));
        r.answer(id, Ok(None));
        // He jumps a minute ahead.
        r.plays(TWO, r.now - 61_000);
        assert_eq!(r.after(500), None, "requests keep their distance");
        let (id, action) = r.after(500).unwrap();
        assert_eq!(action, Some(Action::Seek { at_ms: 62_000 }));
        r.answer(id, Ok(None));
        r.bob("online", json!([]));
        assert_eq!(r.after(1_000), None, "it may be the gap between two songs");
        let (id, action) = r.after(PAUSE_AFTER).unwrap();
        assert_eq!(action, Some(Action::Pause { track: TWO.into() }));
        r.answer(id, playing(TWO, 64_000));
        r.after(SPACING);
        assert!(r.active() && r.song().is_none());
        r.plays(TWO, r.now - 64_000);
        let (id, action) = r.after(0).unwrap();
        assert_eq!(action, Some(Action::State), "we may have used Spotify since");
        r.answer(id, Ok(None));
        let (id, action) = r.after(SPACING).unwrap();
        assert_eq!(action, Some(Action::Play { track: TWO.into(), at_ms: 65_000 }));
        r.answer(id, Ok(None));
        r.after(0);
        assert_eq!(r.song().unwrap()["sync_id"], TWO);
    }

    #[test]
    fn drift_is_corrected_and_small_differences_are_left() {
        let mut r = Rig::joined();
        let (id, action) = r.after(FIRST_CHECK).unwrap();
        assert_eq!(action, Some(Action::State));
        r.answer(id, playing(ONE, 34_000));
        assert_eq!(r.after(SPACING), None, "a second behind is close enough");
        let (id, _) = r.after(CHECK_EVERY - SPACING).unwrap();
        r.answer(id, playing(ONE, 50_000));
        let (id, action) = r.after(SPACING).unwrap();
        assert_eq!(action, Some(Action::Seek { at_ms: 56_000 }));
        r.answer(id, Ok(None));
        assert_eq!(r.after(SPACING), None, "once per look");
    }

    #[test]
    fn using_spotify_ourselves_ends_it_and_leaves_the_player_alone() {
        let paused = Ok(Some(Playing { track: Some(ONE.into()), playing: false, at_ms: 31_000, ..Default::default() }));
        for found in [playing(TWO, 90_000), paused] {
            let mut r = Rig::joined();
            let (id, _) = r.after(FIRST_CHECK).unwrap();
            r.answer(id, found);
            assert!(!r.active() && r.song().is_none() && r.trouble().is_none());
            assert_eq!(r.after(SPACING), None);
        }
        // Noticed only when he pauses.
        let mut r = Rig::joined();
        r.bob("online", json!([]));
        r.after(SPACING);
        let (id, _) = r.after(PAUSE_AFTER).unwrap();
        r.answer(id, playing(TWO, 10));
        assert!(!r.active());
    }

    #[test]
    fn another_countrys_copy_of_the_song_is_still_his_song() {
        let mut r = Rig::joined();
        let (id, _) = r.after(FIRST_CHECK).unwrap();
        r.answer(id, playing(TWO, 35_000));
        assert!(r.active());
        let (id, _) = r.after(CHECK_EVERY).unwrap();
        r.answer(id, playing(TWO, 55_000));
        assert!(r.active());
        r.s.stop_listening();
        assert_eq!(asked(&mut r.rx).unwrap().1, Some(Action::Pause { track: TWO.into() }));
        // One of another length is a song we chose ourselves.
        let mut r = Rig::joined();
        let (id, _) = r.after(FIRST_CHECK).unwrap();
        let chosen = Playing { track: Some(TWO.into()), playing: true, at_ms: 35_000, length_ms: Some(LENGTH + 30_000), ..Default::default() };
        r.answer(id, Ok(Some(chosen)));
        assert!(!r.active());
        assert_eq!(asked(&mut r.rx), None, "it isn't paused");
    }

    #[test]
    fn a_song_that_cant_be_shared_lets_ours_play_to_its_end() {
        for taken in [false, true] {
            let mut r = Rig::joined();
            let start = r.now;
            r.bob("online", json!([{"type": 2, "name": "Spotify", "details": "Own file", "timestamps": {"start": start, "end": start + 300_000}}]));
            assert_eq!(r.after(SPACING), None, "ours isn't paused");
            assert!(r.active() && r.song().is_none());
            let (id, action) = r.after(FIRST_CHECK).unwrap();
            assert_eq!(action, Some(Action::State));
            r.answer(id, playing(ONE, 36_000));
            // Ours ended long ago when he plays a shared one again.
            assert_eq!(r.after(250_000), None);
            r.plays(TWO, r.now);
            let (id, action) = r.after(0).unwrap();
            assert_eq!(action, Some(Action::State), "we may use Spotify by now");
            r.answer(id, if taken { playing("0000000000000000000003", 5) } else { Ok(None) });
            assert_eq!(r.active(), !taken);
            let play = Action::Play { track: TWO.into(), at_ms: SPACING };
            assert_eq!(r.after(SPACING).and_then(|a| a.1), (!taken).then_some(play));
        }
    }

    #[test]
    fn what_is_missing_ends_it_with_the_reason() {
        for problem in [Problem::NotLinked, Problem::Relink] {
            let mut r = Rig::new();
            let id = r.listen();
            r.s.spotify_linked(id, Err(problem.clone()), r.now, &mut r.tx);
            assert_eq!((r.active(), r.trouble()), (false, Some(&problem)));
            assert_eq!(r.after(60_000), None);
        }
        for problem in [Problem::Premium, Problem::NoDevice, Problem::Quota, Problem::Refused("no".into())] {
            let mut r = Rig::new();
            let id = r.listen();
            r.token(id);
            let (id, _) = r.after(0).unwrap();
            r.answer(id, Err(problem.clone()));
            assert_eq!((r.active(), r.trouble()), (false, Some(&problem)));
            assert_eq!(r.after(60_000), None, "nothing to pause, nothing tried again");
            assert!(r.song().is_none());
        }
        // Linking the account takes the explanation away.
        let mut r = Rig::new();
        r.s.people.listening.trouble = Some(Trouble { user: demo_user("9", "Bob"), problem: Problem::NotLinked, track: None });
        assert!(r.s.listen_dispatch("USER_CONNECTIONS_UPDATE") && r.trouble().is_none());
    }

    #[test]
    fn an_expired_token_is_replaced_once() {
        let mut r = Rig::joined();
        let (id, _) = r.after(FIRST_CHECK).unwrap();
        r.answer(id, Err(Problem::Expired));
        let (id, action) = r.after(0).unwrap();
        assert_eq!(action, None, "a new token");
        r.token(id);
        let (id, action) = r.after(0).unwrap();
        assert_eq!(action, Some(Action::State));
        r.answer(id, Err(Problem::Expired));
        assert_eq!((r.active(), r.trouble()), (false, Some(&Problem::Relink)));
    }

    #[test]
    fn a_rate_limit_is_waited_out_then_joins_where_he_is_now() {
        let mut r = Rig::new();
        let id = r.listen();
        r.token(id);
        let (id, _) = r.after(0).unwrap();
        r.answer(id, Err(Problem::Busy(7)));
        assert_eq!(r.after(6_999), None);
        let (id, action) = r.after(1).unwrap();
        assert_eq!(action, Some(Action::Play { track: ONE.into(), at_ms: 37_000 }));
        r.answer(id, Err(Problem::Busy(MOST_WAIT + 1)));
        assert_eq!((r.active(), r.trouble()), (false, Some(&Problem::Busy(MOST_WAIT + 1))));

        // It doesn't try forever.
        let mut r = Rig::joined();
        for _ in 0..MOST_TRIES {
            r.plays(TWO, r.now);
            let (id, _) = r.after(5_000).unwrap();
            r.answer(id, Err(Problem::Busy(5)));
            assert!(r.active());
        }
        r.plays(TWO, r.now);
        let (id, _) = r.after(5_000).unwrap();
        r.answer(id, Err(Problem::Busy(5)));
        assert_eq!((r.active(), r.trouble()), (false, Some(&Problem::Busy(5))));
    }

    /// Listening along, until Spotify takes no requests for this many seconds.
    fn limited(seconds: u64) -> Rig {
        let mut r = Rig::joined();
        let (id, _) = r.after(FIRST_CHECK).unwrap();
        r.answer(id, Err(Problem::Busy(seconds)));
        r
    }

    #[test]
    fn stopping_during_a_rate_limit_pauses_once_it_ends() {
        let pause = Some(Action::Pause { track: ONE.into() });
        let mut r = limited(30);
        r.s.leave(true, r.now);
        assert!(!r.active() && asked(&mut r.rx).is_none() && r.s.overlays.toast.is_some());
        assert_eq!(r.after(29_999), None);
        let (id, action) = r.after(1).unwrap();
        assert_eq!(action, pause);
        // Still too early: it waits once more.
        r.answer(id, Err(Problem::Busy(10)));
        assert_eq!(r.after(9_999), None);
        let (id, action) = r.after(1).unwrap();
        assert_eq!(action, pause);
        r.answer(id, playing(ONE, 75_000));
        assert_eq!(r.after(60_000), None, "once");

        // The song ends before Spotify listens again.
        let mut r = limited(3_600);
        assert!(!r.active());
        assert_eq!(r.after(3_600_000), None);

        // Joining again keeps to the limit too, after the pause.
        let mut r = limited(30);
        r.s.listen_along(&demo_user("9", "Bob"), r.now, &mut r.tx);
        assert!(r.active() && asked(&mut r.rx).is_none());
        assert_eq!(r.after(30_000).unwrap().1, pause);

        // Playing his song ourselves takes the pause back.
        let mut r = limited(30);
        r.s.leave(true, r.now);
        r.s.play_song(&demo_user("9", "Bob"), ONE.into(), r.now, &mut r.tx);
        assert_eq!(asked(&mut r.rx), None);
        assert_eq!(r.after(30_000).unwrap().1, None, "a token, no pause");
    }

    #[test]
    fn an_unreachable_spotify_is_tried_again_and_given_up() {
        let mut r = Rig::new();
        let id = r.listen();
        r.token(id);
        for _ in 0..MOST_TRIES {
            let (id, _) = r.after(20_000).unwrap();
            r.answer(id, Err(Problem::Down("HTTP 502".into())));
            assert!(r.active());
        }
        let (id, _) = r.after(20_000).unwrap();
        r.answer(id, Err(Problem::Down("HTTP 502".into())));
        assert!(!r.active() && r.trouble().is_some());
    }

    #[test]
    fn stopping_pauses_his_song_and_late_answers_change_nothing() {
        let mut r = Rig::joined();
        assert!(r.song().is_some());
        let (check, _) = r.after(FIRST_CHECK).unwrap();
        r.s.stop_listening();
        assert_eq!(asked(&mut r.rx).unwrap().1, Some(Action::Pause { track: ONE.into() }));
        assert!(!r.active() && r.song().is_none());
        r.answer(check, Err(Problem::NoDevice));
        assert!(r.trouble().is_none());
        // Stopped before anything played: there is nothing to pause.
        let mut r = Rig::new();
        let id = r.listen();
        r.s.stop_listening();
        r.token(id);
        assert_eq!(r.after(0), None);
    }

    #[test]
    fn it_ends_when_he_stops_or_goes_offline() {
        let mut r = Rig::joined();
        r.bob("idle", json!([]));
        r.after(SPACING);
        let (id, _) = r.after(PAUSE_AFTER).unwrap();
        r.answer(id, playing(ONE, 33_000));
        assert_eq!(r.after(END_AFTER - 10_000), None);
        assert!(r.active());
        assert_eq!(r.after(10_000), None, "it's paused already");
        assert!(!r.active() && r.s.overlays.toast.is_some());

        let mut r = Rig::joined();
        r.bob("offline", json!([]));
        assert_eq!(r.after(SPACING).unwrap().1, Some(Action::Pause { track: ONE.into() }));
        assert!(!r.active());

        // Without news of the next song the last one counts as over.
        let mut r = Rig::joined();
        r.s.people.listening.session.as_mut().unwrap().check_at = i64::MAX;
        assert_eq!(r.after(LENGTH), None);
        assert!(r.active());
        assert_eq!(r.after(PAUSE_AFTER).unwrap().1, Some(Action::Pause { track: ONE.into() }));
    }

    #[test]
    fn switching_or_leaving_the_account_stops_its_music() {
        for switch in [true, false] {
            let mut r = Rig::joined();
            r.s.start_accounts(Rc::new(|| {
                let (cmds, _) = tokio::sync::mpsc::unbounded_channel();
                let (_, events) = std::sync::mpsc::channel();
                Handle { cmds, events }
            }));
            // `start_accounts` gave it a worker of its own; listen to it again.
            let (cmds, rx) = tokio::sync::mpsc::unbounded_channel();
            r.s.session.worker.as_mut().unwrap().cmds = cmds;
            r.rx = rx;
            if switch {
                r.s.add_account(&mut r.tx);
            } else {
                r.s.logout();
            }
            assert_eq!(asked(&mut r.rx).unwrap().1, Some(Action::Pause { track: ONE.into() }));
            assert!(!r.active());
        }
    }

    #[test]
    fn our_activity_joins_his_party_unless_the_account_hides_spotify() {
        let mut r = Rig::joined();
        assert_eq!(r.song(), Some(&json!({"name": "Spotify", "type": 2, "details": "Song",
            "timestamps": {"start": T - 30_000, "end": T - 30_000 + LENGTH}, "sync_id": ONE, "flags": 48, "party": {"id": "spotify:9"},
            "state": "A; B", "assets": {"large_image": "spotify:ab12", "large_text": "Album"}})));
        r.s.people.listening.session.as_mut().unwrap().shown = false;
        r.after(0);
        assert!(r.song().is_none());
    }

    #[test]
    fn only_a_friends_shared_song_can_be_joined() {
        let mut r = Rig::new();
        let bob = demo_user("9", "Bob");
        assert_eq!(r.s.cant_listen(&bob, r.now), None);
        assert!(r.s.cant_listen(&bob, r.now + LENGTH).is_some(), "the song is over");
        let song = |sync: Value, flags: u64, party: &str| {
            json!([{"type": 2, "name": "Spotify", "details": "Song", "sync_id": sync, "flags": flags,
                "timestamps": {"start": T.to_string(), "end": (T + LENGTH).to_string()}, "party": {"id": party}}])
        };
        for (activity, allowed) in [(song(json!(ONE), 48, "spotify:9"), true), (song(Value::Null, 48, "spotify:9"), false), (song(json!(ONE), 32, "spotify:9"), false), (song(json!(ONE), 48, "spotify:1"), false)] {
            r.bob("online", activity);
            assert_eq!(r.s.cant_listen(&bob, r.now).is_none(), allowed);
        }
        r.plays(ONE, T);
        r.s.people.remove_relationship("9");
        r.s.listen_along(&bob, r.now, &mut r.tx);
        assert_eq!(asked(&mut r.rx), None);
        assert!(!r.active());
    }

    #[test]
    fn playing_one_song_ends_listening_along_and_says_why_it_cant() {
        let mut r = Rig::joined();
        r.s.play_song(&demo_user("9", "Bob"), TWO.into(), r.now, &mut r.tx);
        let (id, action) = asked(&mut r.rx).unwrap();
        assert_eq!(action, None, "the song here isn't paused: the next one replaces it");
        assert!(r.song().is_none());
        r.token(id);
        let (id, action) = r.after(0).unwrap();
        assert_eq!(action, Some(Action::Play { track: TWO.into(), at_ms: 0 }));
        r.answer(id, Ok(None));
        assert!(!r.active() && r.s.overlays.toast.is_some());

        // When it can't play, it says why and offers the song's page.
        r.s.play_song(&demo_user("9", "Bob"), TWO.into(), r.now, &mut r.tx);
        let (id, _) = asked(&mut r.rx).unwrap();
        r.s.spotify_linked(id, Err(Problem::NotLinked), r.now, &mut r.tx);
        assert_eq!((r.active(), r.trouble()), (false, Some(&Problem::NotLinked)));
        assert_eq!(r.s.people.listening.trouble.as_ref().unwrap().track.as_deref(), Some(TWO));
    }

    #[test]
    fn the_songs_line_is_left_out_beside_its_card() {
        let r = Rig::new();
        let bob = r.s.presence("9").unwrap();
        assert_eq!(bob.lines, ["Listening to Song by A, B"]);
        assert_eq!(bob.lines_beside_song().count(), 0);
    }

    #[test]
    fn a_song_without_a_title_is_named_once() {
        let mut r = Rig::new();
        r.bob("online", json!([{"type": 2, "name": "Spotify", "state": "A", "timestamps": {"start": T, "end": T + LENGTH}}]));
        let bob = r.s.presence("9").unwrap();
        assert_eq!(bob.lines, ["Listening to Spotify"]);
        assert_eq!(bob.lines_beside_song().count(), 0);
    }

    #[test]
    fn progress_moves_only_while_the_window_shows() {
        let mut r = Rig::new();
        let request = r.s.people.open_profile(demo_user("9", "Bob"));
        r.s.people.profile_loaded("9", request, demo_user("9", "Bob"));
        assert!(r.s.draw_progress(T, &mut r.tx));
        r.tx.window_hidden = true;
        assert!(!r.s.draw_progress(T + 5_000, &mut r.tx));
        r.tx.window_hidden = false;
        assert!(r.s.draw_progress(T + 9_000, &mut r.tx), "it catches up when shown again");
    }
}
