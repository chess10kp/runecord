use super::*;
use std::time::{Duration, Instant};

/// How long a playing video may show no new picture before nothing more is asked for.
const STALLED: Duration = Duration::from_millis(500);

/// Players for embedded video, audio and GIFs. Every playing GIF has a player, and a GIF's player
/// goes when its message leaves the screen.
#[derive(Default)]
pub struct Players {
    /// By media-proxy URL. Dropping one stops it.
    players: HashMap<String, Player>,
    /// The message each playing GIF is in, by the GIF's URL. Each has an entry in `players`.
    gifs: HashMap<String, String>,
    /// How many `players` were playing at the last tick, to redraw when one ends.
    playing: usize,
    /// Set by the running app, never headless: players wake the UI.
    waker: Option<Waker>,
    /// When the next picture of a playing video is due; `waker` is called then.
    due: Option<Instant>,
    /// The positions of the pictures shown, added up, and when that last changed.
    shown: (f64, Option<Instant>),
}

impl Players {
    pub fn get(&self, url: &str) -> Option<&Player> {
        self.players.get(url)
    }

    /// Whether the running app wakes on playback, as headless snapshots never do.
    pub fn has_waker(&self) -> bool {
        self.waker.is_some()
    }

    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// What outlives logging out: the waker, without any player.
    pub fn for_next_login(&mut self) -> Players {
        Players { waker: self.waker.take(), ..Players::default() }
    }

    /// What another account's state shares: the waker, without any player.
    pub fn for_another(&self) -> Players {
        Players { waker: self.waker.clone(), ..Players::default() }
    }

    /// Stops everything, as when leaving the channel.
    pub fn clear(&mut self) {
        self.players.clear();
        self.gifs.clear();
    }

    pub fn audio_playing(&self) -> bool {
        self.players.values().any(|p| p.is_audio() && p.is_playing())
    }

    /// Counts what plays; returns whether that changed, so an ended one is redrawn. Called after
    /// every drawn frame, which is what keeps `pace` going.
    pub fn tick(&mut self) -> bool {
        self.pace();
        let playing = self.players.values().filter(|p| p.is_playing()).count();
        std::mem::replace(&mut self.playing, playing) != playing
    }

    /// Asks for the next picture of the playing videos at their own rate: the player's wakes wait
    /// for the window's frame caps, and `waker` doesn't. Ends once no new picture is drawn, as
    /// when the video is out of view.
    fn pace(&mut self) {
        let (mut frame, mut shown) = (None, 0.0);
        for player in self.players.values().filter(|p| !p.is_audio() && p.is_playing()) {
            shown += player.presented_time().unwrap_or(0.0);
            if let Some(length) = player.frame_duration() {
                frame = Some(frame.map_or(length, |f: f64| f.min(length)));
            }
        }
        let (Some(frame), Some(waker)) = (frame, &self.waker) else { return };
        let now = Instant::now();
        if shown != self.shown.0 {
            self.shown = (shown, Some(now));
        }
        if self.due.is_some_and(|due| now < due) || self.shown.1.is_none_or(|at| now - at > STALLED) {
            return;
        }
        let frame = Duration::from_secs_f64(frame.clamp(1.0 / 240.0, 1.0));
        let due = self.due.map(|due| due + frame).filter(|due| *due > now).unwrap_or(now + frame);
        self.due = Some(due);
        let waker = waker.clone();
        // Without a timer thread the player's own wakes still draw it, at the capped rate.
        let _ = rune::task::spawn_after("video frame", due - now, move || waker());
    }

    /// Plays or pauses a video, or a sound when `audio`, with sound on.
    pub fn toggle_playback(&mut self, url: &str, audio: bool) {
        let player = self.player(url, || if audio { Player::audio(url) } else { Player::url(url) });
        if player.is_playing() {
            player.pause();
        } else {
            player.set_muted(false);
            player.play();
        }
    }

    /// Moves a sound to `part` of its length, or of `length` while that's unknown, and plays it.
    pub fn seek(&mut self, url: &str, length: Option<f64>, part: f64) {
        let player = self.player(url, || Player::audio(url));
        if let Some(length) = player.duration().or(length) {
            player.seek(length * part);
        }
        if !player.is_playing() {
            self.toggle_playback(url, true);
        }
    }

    /// Moves a sound by so many seconds, playing or not.
    pub fn skip(&mut self, url: &str, length: Option<f64>, seconds: f64) {
        let player = self.player(url, || Player::audio(url));
        let end = player.duration().or(length).unwrap_or(f64::MAX);
        player.seek((player.time() + seconds).clamp(0.0, end));
    }

    /// Plays a GIF in `message` silently in a loop, or stops it.
    pub fn toggle_gif(&mut self, message: &str, url: &str) {
        if self.players.remove(url).is_some() {
            self.gifs.remove(url);
            return;
        }
        self.gifs.insert(url.to_owned(), message.to_owned());
        self.player(url, || {
            let player = Player::video_only(url);
            player.set_looping(true);
            player
        })
        .play();
    }

    /// Stops the GIFs in messages no longer on screen; returns whether any stopped.
    pub fn keep_visible(&mut self, visible: &HashSet<String>) -> bool {
        let mut changed = false;
        let players = &mut self.players;
        self.gifs.retain(|url, message| {
            let on = visible.contains(message);
            if !on {
                changed |= players.remove(url).is_some();
            }
            on
        });
        changed
    }

    fn player(&mut self, url: &str, create: impl FnOnce() -> Player) -> &Player {
        let waker = &self.waker;
        self.players.entry(url.to_owned()).or_insert_with(|| {
            let player = create();
            if let Some(waker) = waker {
                player.set_waker(waker.clone());
            }
            player
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gifs_always_have_players() {
        let mut p = Players::default();
        p.toggle_gif("1", "g.mp4");
        assert!(p.get("g.mp4").is_some() && p.gifs.contains_key("g.mp4"));
        p.toggle_gif("1", "g.mp4");
        assert!(p.get("g.mp4").is_none() && p.gifs.is_empty(), "stopping drops the mapping");
        p.toggle_gif("1", "g.mp4");
        p.clear();
        assert!(p.gifs.is_empty(), "clearing drops the mappings too");
    }

    #[test]
    fn gifs_stop_off_screen_and_sound_goes_on() {
        let mut p = Players::default();
        p.toggle_gif("1", "g.mp4");
        p.toggle_playback("a.mp3", true);
        assert!(!p.keep_visible(&HashSet::from(["1".into()])));
        assert!(p.keep_visible(&HashSet::from(["2".into()])));
        assert!(p.get("g.mp4").is_none() && p.gifs.is_empty());
        assert!(p.get("a.mp3").is_some());
    }

    #[test]
    fn tick_reports_a_change_in_what_plays_once() {
        let mut p = Players::default();
        p.toggle_playback("a.mp3", true);
        let playing = p.get("a.mp3").unwrap().is_playing();
        assert_eq!(p.tick(), playing);
        assert!(!p.tick());
        p.clear();
        assert_eq!(p.tick(), playing);
    }
}
