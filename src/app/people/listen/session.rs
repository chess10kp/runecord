//! What a session does next, from what they play and what our player was told. Asks nothing itself.

use crate::model::User;
use crate::spotify::{self, Action, Playing, Problem, Token};
use serde_json::{Value, json};

/// Activity flags: others may listen along, and may play the song themselves.
pub(super) const SYNC: u64 = 1 << 4;
pub(super) const PLAY: u64 = 1 << 5;

// Milliseconds.

/// How far apart we may be before our player is moved.
pub(super) const DRIFT: i64 = 2_500;
/// Between two requests, so that a friend who skips around doesn't make a burst of them.
pub(super) const SPACING: i64 = 1_000;
/// The first look at our player after starting a song, and the later ones.
pub(super) const FIRST_CHECK: i64 = 5_000;
pub(super) const CHECK_EVERY: i64 = 20_000;
/// How late a song may start and still be taken for the one asked for.
pub(super) const LATE: i64 = 10_000;
/// How much longer or shorter another country's copy of a song may be.
const COPY_LENGTH: i64 = 2_000;
/// Our player isn't looked at so close to a song's end, where it may have moved on by itself.
pub(super) const TAIL: i64 = 5_000;
/// A song may be over this long before what comes next is known.
pub(super) const SLACK: i64 = 10_000;
/// The song goes away for a moment between two songs too.
pub(super) const PAUSE_AFTER: i64 = 2_000;
pub(super) const END_AFTER: i64 = 120_000;

/// Seconds worth waiting when Spotify asks for a break.
pub(super) const MOST_WAIT: u64 = 60;
pub(super) const MOST_TRIES: u8 = 3;

/// What a Spotify activity says of its song.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Song {
    pub title: String,
    /// Separated by semicolons.
    pub artists: String,
    pub(super) album: String,
    /// As Discord names it, like `spotify:<id>`.
    pub(super) art: String,
    /// Missing for files of their own.
    pub(super) track: Option<String>,
    pub(super) start_ms: i64,
    pub(super) end_ms: i64,
    pub(super) flags: u64,
    /// Who listens together: `spotify:<user id>`.
    pub(super) party: Option<String>,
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
    pub(super) fn followed(&self) -> Option<&str> {
        self.track.as_deref().filter(|_| self.flags & SYNC != 0 && self.party.is_some())
    }

    pub(super) fn is_over(&self, now: i64) -> bool {
        now >= self.end_ms + SLACK
    }

    /// Our own activity while we listen along: the same song in the same party.
    pub(super) fn activity(&self) -> Option<Value> {
        let track = self.followed()?;
        let mut a = json!({
            "name": "Spotify",
            "type": 2,
            "timestamps": {"start": self.start_ms, "end": self.end_ms},
            "sync_id": track,
            "flags": self.flags & (SYNC | PLAY),
            "party": {"id": self.party},
        });
        if !self.title.is_empty() {
            a["details"] = self.title.as_str().into();
        }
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
pub(super) enum Heard {
    #[default]
    Nothing,
    Song {
        track: String,
        start_ms: i64,
        end_ms: i64,
    },
    Paused {
        track: String,
    },
}

pub(super) enum Sent {
    Token,
    /// With what our player was doing before, should nothing come of it.
    Do(Action, Heard),
}

pub(super) enum Next {
    /// Nothing to do until then, or until an answer.
    Wait(Option<i64>),
    Token,
    /// With what our player does afterwards.
    Do(Action, Heard),
    Over(End),
}

pub(super) enum End {
    /// They stopped.
    Gone,
    /// We use Spotify for something else.
    Ours,
    /// The one song plays.
    Played,
    Trouble(Problem),
}

/// A pause still owed to our player after a session, which Spotify may make us wait for.
pub(super) struct Pausing {
    pub(super) token: Token,
    pub(super) track: String,
    /// When the song ends by itself.
    pub(super) end_ms: i64,
    pub(super) sent: Option<u64>,
}

/// Our Spotify following someone's, or about to play one song of theirs.
pub(super) struct Session {
    pub(super) user: User,
    /// Only this track, from its start.
    pub(super) once: Option<String>,
    pub(super) token: Option<Token>,
    /// The account shows what Spotify plays.
    pub(super) shown: bool,
    /// The token was just replaced; if that one is refused too, another won't help.
    renewed: bool,
    pub(super) waiting: Option<(u64, Sent)>,
    not_before: i64,
    /// Failures in a row.
    tries: u8,
    pub(super) heard: Heard,
    /// What our player calls the track, when it plays another copy of it.
    copy: Option<String>,
    /// Our player hasn't been looked at since the song started.
    fresh: bool,
    pub(super) drifted: bool,
    pub(super) check_at: i64,
    gone: Option<i64>,
    /// Our player was looked at before it is used again.
    looked: bool,
}

impl Session {
    pub(super) fn new(user: User, once: Option<String>) -> Self {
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
            looked: false,
        }
    }

    /// Whether their song plays here, as far as we know.
    pub(super) fn plays(&self) -> bool {
        let starting = matches!(&self.waiting, Some((_, Sent::Do(Action::Play { .. }, Heard::Nothing))));
        matches!(self.heard, Heard::Song { .. }) && !starting
    }

    pub(super) fn next(&mut self, status: &str, song: Option<&Song>, now: i64) -> Next {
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
            self.looked = false;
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
        // A song that can't be shared is waited out, while ours plays to its end.
        let Some(track) = song.followed() else {
            self.looked = false;
            return self.play_out(over, now);
        };
        let at_ms = (now - song.start_ms).max(0);
        let heard = Heard::Song { track: track.to_owned(), start_ms: song.start_ms, end_ms: song.end_ms };
        let play = Action::Play { track: track.to_owned(), at_ms };
        if now + SPACING >= song.end_ms {
            return Next::Wait(Some(over));
        }
        if self.idle(now) && !self.looked {
            return Next::Do(Action::State, self.heard.clone());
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
        match self.ours() {
            Some(track) => Next::Do(Action::Pause { track: track.to_owned() }, Heard::Paused { track: track.to_owned() }),
            None => Next::Wait(Some(until)),
        }
    }

    /// Lets our player finish the song it has, still noticing when we use it ourselves.
    fn play_out(&self, until: i64, now: i64) -> Next {
        match &self.heard {
            Heard::Song { end_ms, .. } if now + TAIL < *end_ms => {
                if now >= self.check_at {
                    Next::Do(Action::State, self.heard.clone())
                } else {
                    Next::Wait(Some(self.check_at.min(until)))
                }
            }
            _ => Next::Wait(Some(until)),
        }
    }

    /// What our player calls the song it was told to play.
    fn ours(&self) -> Option<&str> {
        match &self.heard {
            Heard::Song { track, .. } => Some(self.copy.as_ref().unwrap_or(track)),
            _ => None,
        }
    }

    fn is_ours(&self, p: &Playing) -> bool {
        let (Heard::Song { track, .. } | Heard::Paused { track }) = &self.heard else { return false };
        p.is(track) || self.copy.as_ref().is_some_and(|c| p.is(c))
    }

    /// Our player has had nothing to play for a while, so we may be using it for something else.
    fn idle(&self, now: i64) -> bool {
        match &self.heard {
            Heard::Nothing => false,
            Heard::Song { end_ms, .. } => now >= end_ms + SLACK,
            Heard::Paused { .. } => true,
        }
    }

    /// What is left to do once the session is over, when their song still plays here.
    pub(super) fn into_pausing(self) -> Option<Pausing> {
        let track = self.ours()?.to_owned();
        let Heard::Song { end_ms, .. } = self.heard else { return None };
        Some(Pausing { token: self.token?, track, end_ms, sent: None })
    }

    pub(super) fn done(&mut self, action: Action, found: Option<Playing>, now: i64) -> Option<End> {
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
            Action::State if self.idle(now) => {
                self.looked = true;
                found.is_some_and(|p| p.playing && !self.is_ours(&p)).then_some(End::Ours)
            }
            Action::State => self.compare(found, now),
        }
    }

    /// Goes by what our player really does: it may lag, or be used for something else.
    fn compare(&mut self, found: Option<Playing>, now: i64) -> Option<End> {
        let Heard::Song { start_ms, end_ms, .. } = self.heard else { return None };
        if now + SPACING >= end_ms {
            return None;
        }
        let Some(p) = found else { return Some(End::Trouble(Problem::NoDevice)) };
        let off = (now - start_ms - p.at_ms).abs();
        let first = std::mem::take(&mut self.fresh);
        if !self.is_ours(&p) {
            // Right after starting, as long and at the place asked for, it's this country's copy of
            // the song. Anything else we chose ourselves.
            let as_long = p.length_ms.is_some_and(|l| (l - (end_ms - start_ms)).abs() <= COPY_LENGTH);
            if !(first && p.playing && as_long && off <= LATE && p.track.is_some()) {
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
    pub(super) fn failed(&mut self, problem: Problem, now: i64) -> Option<End> {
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
