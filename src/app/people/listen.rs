//! The song someone plays on Spotify, and listening to it along with them on our own Spotify.

use super::*;
use crate::app::dialog::{Tone, button};
use crate::spotify::{self, Action, Linked, Playing, Problem, Token};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Activity flags: others may listen along, and may play the song themselves.
const SYNC: u64 = 1 << 4;
const PLAY: u64 = 1 << 5;

// Milliseconds.

/// How far apart we may be before our player is moved.
const DRIFT: i64 = 2_500;
/// Between two requests, so that a friend who skips around doesn't make a burst of them.
const SPACING: i64 = 1_000;
/// The first look at our player after starting a song, and the later ones.
const FIRST_CHECK: i64 = 5_000;
const CHECK_EVERY: i64 = 20_000;
/// How late a song may start and still be taken for the one asked for.
const LATE: i64 = 10_000;
/// Our player isn't looked at so close to a song's end, where it may have moved on by itself.
const TAIL: i64 = 5_000;
/// A song may be over this long before what comes next is known.
const SLACK: i64 = 10_000;
/// The song goes away for a moment between two songs too.
const PAUSE_AFTER: i64 = 2_000;
const END_AFTER: i64 = 120_000;

/// Seconds worth waiting when Spotify asks for a break.
const MOST_WAIT: u64 = 60;
const MOST_TRIES: u8 = 3;

/// Unix milliseconds, as songs are timed.
pub(in crate::app) fn clock() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What a Spotify activity says of its song.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Song {
    pub title: String,
    /// Separated by semicolons.
    pub artists: String,
    album: String,
    /// As Discord names it, like `spotify:<id>`.
    art: String,
    /// Missing for files of their own.
    track: Option<String>,
    start_ms: i64,
    end_ms: i64,
    flags: u64,
    /// Who listens together: `spotify:<user id>`.
    party: Option<String>,
}

impl Song {
    pub fn parse(a: &Value) -> Option<Self> {
        if a["type"] != 2 || a["name"] != "Spotify" {
            return None;
        }
        let own = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let time = |key: &str| {
            let v = &a["timestamps"][key];
            v.as_i64().or_else(|| v.as_str()?.parse().ok())
        };
        let (start_ms, end_ms) = (time("start")?, time("end")?);
        (end_ms > start_ms).then(|| Self {
            title: own(&a["details"]),
            artists: own(&a["state"]),
            album: own(&a["assets"]["large_text"]),
            art: own(&a["assets"]["large_image"]),
            track: a["sync_id"].as_str().filter(|t| spotify::is_track(t)).map(str::to_owned),
            start_ms,
            end_ms,
            flags: a["flags"].as_u64().unwrap_or(0),
            party: a["party"]["id"].as_str().filter(|p| p.starts_with("spotify:")).map(str::to_owned),
        })
    }

    /// The track, where others may listen along.
    fn followed(&self) -> Option<&str> {
        self.track.as_deref().filter(|_| self.flags & SYNC != 0 && self.party.is_some())
    }

    fn is_over(&self, now: i64) -> bool {
        now >= self.end_ms + SLACK
    }

    /// Our own activity while we listen along: the same song in the same party.
    fn activity(&self) -> Option<Value> {
        let track = self.followed()?;
        let mut a = json!({
            "name": "Spotify",
            "type": 2,
            "details": self.title,
            "timestamps": {"start": self.start_ms, "end": self.end_ms},
            "sync_id": track,
            "flags": self.flags & (SYNC | PLAY),
            "party": {"id": self.party},
        });
        if !self.artists.is_empty() {
            a["state"] = self.artists.as_str().into();
        }
        if self.art.starts_with("spotify:") {
            a["assets"] = json!({"large_image": self.art});
            if !self.album.is_empty() {
                a["assets"]["large_text"] = self.album.as_str().into();
            }
        }
        Some(a)
    }
}

/// What our player was last told.
#[derive(Clone, Debug, Default, PartialEq)]
enum Heard {
    #[default]
    Nothing,
    Song {
        track: String,
        start_ms: i64,
        end_ms: i64,
    },
    Paused,
}

enum Sent {
    Token,
    /// With what our player was doing before, should nothing come of it.
    Do(Action, Heard),
}

enum Next {
    /// Nothing to do until then, or until an answer.
    Wait(Option<i64>),
    Token,
    /// With what our player does afterwards.
    Do(Action, Heard),
    Over(End),
}

enum End {
    /// They stopped.
    Gone,
    /// We use Spotify for something else.
    Ours,
    /// The one song plays.
    Played,
    Trouble(Problem),
}

/// Our Spotify following someone's, or about to play one song of theirs.
struct Session {
    user: User,
    /// Only this track, from its start.
    once: Option<String>,
    token: Option<Token>,
    /// The account shows what Spotify plays.
    shown: bool,
    /// The token was just replaced; if that one is refused too, another won't help.
    renewed: bool,
    waiting: Option<(u64, Sent)>,
    not_before: i64,
    /// Failures in a row.
    tries: u8,
    heard: Heard,
    /// What our player calls the track, when it plays another copy of it.
    copy: Option<String>,
    /// Our player hasn't been looked at since the song started.
    fresh: bool,
    drifted: bool,
    check_at: i64,
    gone: Option<i64>,
}

impl Session {
    fn new(user: User, once: Option<String>) -> Self {
        Self {
            user,
            once,
            token: None,
            shown: false,
            renewed: false,
            waiting: None,
            not_before: 0,
            tries: 0,
            heard: Heard::Nothing,
            copy: None,
            fresh: false,
            drifted: false,
            check_at: 0,
            gone: None,
        }
    }

    /// Whether their song plays here, as far as we know.
    fn plays(&self) -> bool {
        let starting = matches!(&self.waiting, Some((_, Sent::Do(Action::Play { .. }, Heard::Nothing))));
        matches!(self.heard, Heard::Song { .. }) && !starting
    }

    fn next(&mut self, status: &str, song: Option<&Song>, now: i64) -> Next {
        if self.waiting.is_some() {
            return Next::Wait(None);
        }
        if now < self.not_before {
            return Next::Wait(Some(self.not_before));
        }
        match self.wanted(status, song, now) {
            Next::Do(..) if self.token.is_none() => Next::Token,
            next => next,
        }
    }

    fn wanted(&mut self, status: &str, song: Option<&Song>, now: i64) -> Next {
        if let Some(track) = &self.once {
            return Next::Do(Action::Play { track: track.clone(), at_ms: 0 }, Heard::Nothing);
        }
        if status == "offline" {
            return Next::Over(End::Gone);
        }
        let Some(song) = song.filter(|s| !s.is_over(now)) else {
            // Paused or stopped: Discord shows no song either way.
            let since = *self.gone.get_or_insert(now);
            return if now >= since + END_AFTER {
                Next::Over(End::Gone)
            } else if now >= since + PAUSE_AFTER {
                self.pause(since + END_AFTER)
            } else {
                Next::Wait(Some(since + PAUSE_AFTER))
            };
        };
        self.gone = None;
        let over = song.end_ms + SLACK;
        // A song that can't be shared is waited out.
        let Some(track) = song.followed() else { return self.pause(over) };
        let at_ms = (now - song.start_ms).max(0);
        let heard = Heard::Song { track: track.to_owned(), start_ms: song.start_ms, end_ms: song.end_ms };
        let play = Action::Play { track: track.to_owned(), at_ms };
        if now + SPACING >= song.end_ms {
            return Next::Wait(Some(over));
        }
        match &self.heard {
            Heard::Song { track: t, start_ms, end_ms } if t == track => {
                if (start_ms - song.start_ms).abs() <= DRIFT && !self.drifted {
                    if now + TAIL >= song.end_ms {
                        Next::Wait(Some(over))
                    } else if now >= self.check_at {
                        Next::Do(Action::State, self.heard.clone())
                    } else {
                        Next::Wait(Some(self.check_at))
                    }
                } else if now + TAIL < *end_ms {
                    Next::Do(Action::Seek { at_ms }, heard)
                } else {
                    // Repeated: our player may be past the end already.
                    Next::Do(play, heard)
                }
            }
            _ => Next::Do(play, heard),
        }
    }

    /// Pauses our player if their song plays there, else waits.
    fn pause(&self, until: i64) -> Next {
        match &self.heard {
            Heard::Song { track, .. } => Next::Do(Action::Pause { track: self.copy.as_ref().unwrap_or(track).clone() }, Heard::Paused),
            _ => Next::Wait(Some(until)),
        }
    }

    fn done(&mut self, action: Action, found: Option<Playing>, now: i64) -> Option<End> {
        self.tries = 0;
        self.renewed = false;
        self.not_before = now + SPACING;
        self.check_at = now + CHECK_EVERY;
        match action {
            Action::Play { .. } if self.once.is_some() => Some(End::Played),
            Action::Play { .. } => {
                self.copy = None;
                self.fresh = true;
                self.check_at = now + FIRST_CHECK;
                None
            }
            Action::Seek { .. } => None,
            Action::Pause { track } => found.is_some_and(|p| p.playing && !p.is(&track)).then_some(End::Ours),
            Action::State => self.compare(found, now),
        }
    }

    /// Goes by what our player really does: it may lag, or be used for something else.
    fn compare(&mut self, found: Option<Playing>, now: i64) -> Option<End> {
        let Heard::Song { track, start_ms, end_ms } = &self.heard else { return None };
        if now + SPACING >= *end_ms {
            return None;
        }
        let Some(p) = found else { return Some(End::Trouble(Problem::NoDevice)) };
        let off = (now - start_ms - p.at_ms).abs();
        let first = std::mem::take(&mut self.fresh);
        if !p.is(track) && !self.copy.as_ref().is_some_and(|c| p.is(c)) {
            // Right after starting, at the place asked for, it's this country's copy of the song.
            if !(first && p.playing && off <= LATE && p.track.is_some()) {
                return Some(End::Ours);
            }
            self.copy = p.track;
        }
        if !p.playing {
            return Some(End::Ours);
        }
        self.drifted = off > DRIFT;
        None
    }

    /// Tries again where that can help, else says how it ends.
    fn failed(&mut self, problem: Problem, now: i64) -> Option<End> {
        let wait = match &problem {
            Problem::Expired if !self.renewed => {
                self.renewed = true;
                self.token = None;
                return None;
            }
            Problem::Expired => return Some(End::Trouble(Problem::Relink)),
            Problem::Busy(seconds) if *seconds <= MOST_WAIT => (*seconds).max(1) as i64 * 1000,
            Problem::Down(_) => 2_000 << self.tries,
            _ => return Some(End::Trouble(problem)),
        };
        if self.tries >= MOST_TRIES {
            return Some(End::Trouble(problem));
        }
        self.tries += 1;
        self.not_before = now + wait;
        None
    }
}

#[derive(Default)]
pub struct Listening {
    session: Option<Session>,
    /// Why listening along with this person didn't work.
    trouble: Option<(User, Problem)>,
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
        let waited = kind == "USER_CONNECTIONS_UPDATE" && matches!(self.people.listening.trouble, Some((_, Problem::NotLinked)));
        if waited {
            self.people.listening.trouble = None;
            self.toast(tr("Your connections changed. Try listening along again."));
        }
        waited
    }

    /// Does what is due at `now`.
    fn listen_step(&mut self, now: i64, tx: &mut Tx) -> bool {
        let changed = self.advance(now, tx);
        self.share_song();
        self.draw_progress(now, tx) || changed
    }

    fn advance(&mut self, now: i64, tx: &mut Tx) -> bool {
        let Some(session) = &mut self.people.listening.session else { return false };
        let presence = self.people.presences.get(&session.user.id);
        let status = presence.map_or("offline", |p| p.status.as_str());
        let cmd = match session.next(status, presence.and_then(|p| p.song.as_deref()), now) {
            Next::Wait(until) => {
                if let Some(until) = until {
                    tx.wake_after(Duration::from_millis((until - now).max(1) as u64));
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
        let Some((session, Sent::Do(action, before))) = self.people.listening.answered(id) else { return };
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
                // Nothing more is sent once Spotify wants no more.
                self.leave(!matches!(problem, Problem::Busy(_) | Problem::Quota), now);
                match once {
                    // The song's page works for everyone.
                    Some(track) => self.open_site(&spotify::track_page(&track), tx),
                    None => self.people.listening.trouble = Some((user, problem)),
                }
            }
        }
    }

    /// Ends the session and our part in the party. `pause` stops the song if it still plays here.
    fn leave(&mut self, pause: bool, now: i64) {
        let Some(session) = self.people.listening.session.take() else { return };
        self.people.activities.set_song(None);
        let (Heard::Song { track, .. }, Some(token), true) = (session.heard, session.token, pause) else { return };
        if session.tries > 0 && now < session.not_before {
            self.overlays.notice = Some(tr("Spotify takes no requests right now. Pause the music there.").into());
            return;
        }
        self.cmd(Cmd::Spotify { id: next_id(), token, action: Action::Pause { track: session.copy.unwrap_or(track) } });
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
        self.people.listening.trouble = None;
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
        if self.is_behind() || open.is_none_or(|s| now > s.end_ms) {
            return false;
        }
        tx.wake_after(Duration::from_millis(1000 - now.rem_euclid(1000) as u64));
        let second = now / 1000;
        std::mem::replace(&mut self.people.listening.drawn, second) != second
    }
}

/// Someone's song with its picture and progress, and what can be done with it.
pub(in crate::app) fn song_view(s: &State, user: &User, p: &Pal) -> Option<El> {
    let song = s.presence(&user.id)?.song.as_deref()?;
    let now = clock();
    let frame = el().size(sc(72.0), sc(72.0)).radius(sc(6.0)).role("img").label(tf!("Album: {album}", album = song.album));
    let url = spotify::art_url(&song.art);
    let picture = match url.as_ref().and_then(|u| s.assets.images.get(u)) {
        Some(image) => frame.fill(p.hover).pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => frame.fill(p.hover).center().child(text("♪").font(style(28.0, 500.0)).color(p.muted)),
    };
    let picture = match url {
        Some(url) => composing::emoji::wanting(picture.key(format!("song-art-{url}")), url),
        None => picture,
    };
    let length = song.end_ms - song.start_ms;
    let at = (now - song.start_ms).clamp(0, length);
    let (at_s, length_s) = (at as f64 / 1000.0, length as f64 / 1000.0);
    let small = |t: String| text(t).font(style(12.0, 400.0)).color(p.muted);
    let line = |t: String, color: Color, weight: f32| text(t).font(style(14.0, weight)).color(color).w_full().max_lines(1);
    let words = col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .gap(sc(2.0))
        .child(small(tr("Listening to Spotify").into()))
        .child(line(song.title.clone(), p.text, 700.0))
        .children((!song.artists.is_empty()).then(|| line(song.artists.replace(';', ","), p.body, 400.0)))
        .children((!song.album.is_empty()).then(|| line(song.album.clone(), p.muted, 400.0)));
    let progress = row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .child(small(media::clock_time(at_s)))
        .child(
            el().key("song-progress")
                .role("progressbar")
                .label(tr("Song progress"))
                .range_value(at_s, 0.0, length_s)
                .w(0.0)
                .grow(1.0)
                .h(sc(4.0))
                .radius(sc(2.0))
                .fill(p.hover)
                .child(el().h_full().w_frac(at as f32 / length as f32).radius(sc(2.0)).fill(p.green)),
        )
        .child(small(media::clock_time(length_s)));
    let mut card = col()
        .key("song")
        .w_full()
        .gap(sc(10.0))
        .padding(sc(12.0))
        .radius(sc(8.0))
        .fill(p.panel)
        .child(row().w_full().gap(sc(12.0)).center_y().child(picture).child(words))
        .child(progress);
    if s.is_me(&user.id) {
        return Some(card);
    }
    let listening = &s.people.listening;
    let following = listening.session.as_ref().is_some_and(|x| x.once.is_none() && x.user.id == user.id);
    let mut actions = Vec::new();
    let why_not = if following { None } else { s.cant_listen(user, now) };
    if following {
        actions.push(button("song-stop", tr("Stop listening along"), Tone::Plain, p, |s, _| s.stop_listening()));
    } else if why_not.is_none() {
        let with = user.clone();
        actions.push(button("song-listen", tr("Listen along"), Tone::Primary, p, move |s, tx| s.listen_along(&with, clock(), tx)));
    }
    if let Some(track) = song.track.clone().filter(|_| song.flags & PLAY != 0) {
        let of = user.clone();
        actions.push(button("song-play", tr("Play on Spotify"), Tone::Plain, p, move |s, tx| s.play_song(&of, track.clone(), clock(), tx)));
    }
    if !actions.is_empty() {
        card = card.child(row().w_full().flex_wrap().gap(sc(8.0)).children(actions));
    }
    card = card.children(why_not.map(|why| text(why).font(style(13.0, 400.0)).color(p.muted).w_full().wrap()));
    let trouble = listening.trouble.as_ref().filter(|t| t.0.id == user.id);
    Some(card.children(trouble.map(|(user, problem)| trouble_view("song", user, problem, p))))
}

/// What is missing, in words, and what helps. `at` keeps the buttons of two places apart.
fn trouble_view(at: &str, user: &User, problem: &Problem, p: &Pal) -> El {
    let words = match problem {
        Problem::NotLinked => tr("Listening along plays the song on your own Spotify. Link your Spotify account first.").to_owned(),
        Problem::Relink | Problem::Expired => tr("Discord can no longer use your Spotify account. Link it again.").to_owned(),
        Problem::Premium => tr("Spotify lets only Premium accounts listen along.").to_owned(),
        Problem::NoDevice => tr("Spotify isn't open anywhere. Open it, play something for a moment, then try again.").to_owned(),
        Problem::Busy(_) | Problem::Quota => tr("Spotify takes no more requests for now. Try again in a few minutes.").to_owned(),
        Problem::Refused(e) => tf!("Spotify didn't allow it: {e}", e = e),
        Problem::Down(e) => tf!("Spotify can't be reached: {e}", e = e),
    };
    let fix: Option<(&str, fn(&mut State, &mut Tx))> = match problem {
        Problem::NotLinked | Problem::Relink | Problem::Expired => {
            Some((tr("Link Spotify"), |s, _| s.connect_service("spotify", tr("Finish in your browser, then try again"))))
        }
        Problem::Premium => Some((tr("See Spotify Premium"), |s, tx| s.open_site("https://www.spotify.com/premium/", tx))),
        Problem::NoDevice => Some((tr("Open Spotify"), |s, tx| s.open_site("https://open.spotify.com/", tx))),
        _ => None,
    };
    let with = user.clone();
    col()
        .w_full()
        .gap(sc(8.0))
        .child(text(words).font(style(13.0, 500.0)).color(p.body).w_full().wrap())
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(sc(6.0))
                .children(fix.map(|(label, act)| button(format!("{at}-fix"), label, Tone::Primary, p, act)))
                .child(button(format!("{at}-again"), tr("Try again"), Tone::Plain, p, move |s, tx| s.listen_along(&with, clock(), tx)))
                .child(button(format!("{at}-dismiss"), tr("Dismiss"), Tone::Plain, p, |s, _| s.people.listening.trouble = None)),
        )
}

/// Who we listen along with, or why it didn't work, above our own name.
pub(in crate::app) fn bar(s: &State, p: &Pal) -> Option<El> {
    let listening = &s.people.listening;
    let body = match listening.session.as_ref().filter(|x| x.once.is_none()) {
        Some(session) => {
            let name = s.friend_name(&session.user);
            let words = if session.plays() {
                tf!("Listening along with {name}", name = name)
            } else if session.heard == Heard::Paused {
                tf!("Waiting for {name} to play on", name = name)
            } else {
                tf!("Joining {name}…", name = name)
            };
            let song = s.presence(&session.user.id).and_then(|p| p.song.as_deref());
            row()
                .w_full()
                .gap(sc(8.0))
                .center_y()
                .child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(words).font(style(13.0, 600.0)).color(p.green).w_full().wrap())
                        .children(song.map(|x| text(x.title.clone()).font(style(12.0, 400.0)).color(p.muted).w_full().max_lines(1))),
                )
                .child(button("listening-stop", tr("Stop"), Tone::Plain, p, |s, _| s.stop_listening()).label(tr("Stop listening along")))
        }
        None => {
            let (user, problem) = listening.trouble.as_ref()?;
            trouble_view("listening", user, problem, p)
        }
    };
    Some(el().key("listening-bar").role("status").label(tr("Listening along")).w_full().px(sc(8.0)).pt(sc(8.0)).child(body))
}

/// Bob's card with his song on it; `flags` say what he lets others do.
fn song_scene(s: &mut State, flags: u64) {
    scene_friends(s);
    let start = clock() - 83_000;
    let song = Song {
        title: "Paper Lanterns".into(),
        artists: "The Night Ferry; Ada Moss".into(),
        album: "Harbour Songs".into(),
        art: "spotify:ab67616d0000b273".into(),
        track: Some("0000000000000000000001".into()),
        start_ms: start,
        end_ms: start + 214_000,
        flags,
        party: Some("spotify:9".into()),
    };
    if let (Some(cache), Some(url)) = (&s.assets.cache, spotify::art_url(&song.art)) {
        let image = cache.load(demo_png(96, 96, [30, 110, 90]));
        s.assets.images.insert(url, image);
    }
    let playing = status::Presence { status: "online".into(), lines: Vec::new(), song: Some(Box::new(song)) };
    s.people.presences.insert("9".into(), playing);
    let bob = demo_user("9", "Bob");
    let request = s.people.open_profile(bob.clone());
    s.people.profile_loaded("9", request, bob);
}

fn trouble_scene(s: &mut State, problem: Problem) {
    song_scene(s, SYNC | PLAY);
    s.people.listening.trouble = Some((demo_user("9", "Bob"), problem));
}

pub(in crate::app) fn scene_song(s: &mut State) {
    song_scene(s, SYNC | PLAY);
}

pub(in crate::app) fn scene_bar(s: &mut State) {
    song_scene(s, SYNC | PLAY);
    s.people.close_profile();
    let mut session = Session::new(demo_user("9", "Bob"), None);
    session.heard = Heard::Song { track: String::new(), start_ms: 0, end_ms: 0 };
    // Keeps the scene as it is: an answer that never comes.
    session.waiting = Some((0, Sent::Do(Action::State, Heard::Paused)));
    s.people.listening.session = Some(session);
}

pub(in crate::app) fn scene_not_shared(s: &mut State) {
    song_scene(s, 0);
}

pub(in crate::app) fn scene_not_a_friend(s: &mut State) {
    song_scene(s, SYNC | PLAY);
    s.people.replace_friends(None, Vec::new());
}

pub(in crate::app) fn scene_not_linked(s: &mut State) {
    trouble_scene(s, Problem::NotLinked);
}

pub(in crate::app) fn scene_relink(s: &mut State) {
    trouble_scene(s, Problem::Relink);
}

pub(in crate::app) fn scene_premium(s: &mut State) {
    trouble_scene(s, Problem::Premium);
}

pub(in crate::app) fn scene_no_device(s: &mut State) {
    trouble_scene(s, Problem::NoDevice);
}

pub(in crate::app) fn scene_busy(s: &mut State) {
    trouble_scene(s, Problem::Quota);
}

pub(in crate::app) fn scene_refused(s: &mut State) {
    trouble_scene(s, Problem::Refused("Player command failed: Restriction violated".into()));
}

pub(in crate::app) fn scene_unreachable(s: &mut State) {
    trouble_scene(s, Problem::Down("HTTP 502".into()));
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;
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
            self.s.people.listening.trouble.as_ref().map(|t| &t.1)
        }
    }

    fn playing(track: &str, at_ms: i64) -> Result<Option<Playing>, Problem> {
        Ok(Some(Playing { track: Some(track.into()), original: None, playing: true, at_ms }))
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
        assert_eq!(action, Some(Action::Play { track: TWO.into(), at_ms: 64_000 }));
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
        r.s.people.listening.trouble = Some((demo_user("9", "Bob"), Problem::NotLinked));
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

        // It doesn't try forever, and doesn't ask for a pause while it mustn't ask at all.
        let mut r = Rig::joined();
        for _ in 0..MOST_TRIES {
            r.plays(TWO, r.now);
            let (id, _) = r.after(5_000).unwrap();
            r.answer(id, Err(Problem::Busy(5)));
            assert!(r.active());
        }
        r.s.leave(true, r.now);
        assert_eq!(asked(&mut r.rx), None);
        assert!(r.s.overlays.notice.is_some());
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
    fn playing_one_song_ends_listening_along_and_falls_back_to_its_page() {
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

        r.s.play_song(&demo_user("9", "Bob"), TWO.into(), r.now, &mut r.tx);
        let (id, _) = asked(&mut r.rx).unwrap();
        r.s.spotify_linked(id, Err(Problem::NotLinked), r.now, &mut r.tx);
        assert!(!r.active() && r.trouble().is_none() && r.s.overlays.notice.is_none());
    }

    #[test]
    fn the_songs_line_is_left_out_beside_its_card() {
        let r = Rig::new();
        let bob = r.s.presence("9").unwrap();
        assert_eq!(bob.lines, ["Listening to Song by A, B"]);
        assert_eq!(bob.lines_beside_song().count(), 0);
    }
}
