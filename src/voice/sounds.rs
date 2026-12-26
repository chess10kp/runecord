//! Short sounds for things that happen, made up here rather than stored.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use super::{audio, transport::log};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Message,
    /// Someone is calling; repeats until `stop_ring`.
    Ring,
    /// We are calling; repeats until `stop_ring`.
    RingOut,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    Join,
    Leave,
}

/// Off in tests and snapshots.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// Which ring is the current one: a ring ends once this moves on.
static RING: AtomicU32 = AtomicU32::new(0);

pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

impl Sound {
    fn wanted(self) -> bool {
        let on = &crate::config::get().sounds;
        match self {
            Self::Message => on.message,
            Self::Ring | Self::RingOut => on.call,
            Self::Mute | Self::Unmute => on.mute,
            Self::Deafen | Self::Undeafen => on.deafen,
            Self::Join | Self::Leave => on.people,
        }
    }

    /// Pitch, start and length of each note in seconds, and how long all of it lasts.
    fn notes(self) -> (&'static [(f32, f32, f32)], f32) {
        match self {
            Self::Message => (&[(880.0, 0.0, 0.12), (1_174.7, 0.07, 0.2)], 0.3),
            Self::Ring => (&[(659.3, 0.0, 0.35), (784.0, 0.2, 0.35), (987.8, 0.4, 0.5), (784.0, 0.7, 0.5)], 2.4),
            Self::RingOut => (&[(440.0, 0.0, 0.9), (554.4, 0.0, 0.9)], 3.0),
            Self::Mute => (&[(523.3, 0.0, 0.1), (392.0, 0.07, 0.12)], 0.2),
            Self::Unmute => (&[(392.0, 0.0, 0.1), (523.3, 0.07, 0.12)], 0.2),
            Self::Deafen => (&[(523.3, 0.0, 0.1), (392.0, 0.07, 0.1), (293.7, 0.14, 0.14)], 0.3),
            Self::Undeafen => (&[(293.7, 0.0, 0.1), (392.0, 0.07, 0.1), (523.3, 0.14, 0.14)], 0.3),
            Self::Join => (&[(440.0, 0.0, 0.14), (659.3, 0.09, 0.2)], 0.32),
            Self::Leave => (&[(659.3, 0.0, 0.14), (440.0, 0.09, 0.2)], 0.32),
        }
    }

    /// Interleaved stereo.
    fn render(self, rate: u32, volume: f32) -> Vec<f32> {
        let (notes, length) = self.notes();
        let rate = rate as f32;
        (0..(length * rate) as usize)
            .flat_map(|i| {
                let t = i as f32 / rate;
                let sum: f32 = notes.iter().filter(|(_, start, len)| (*start..start + len).contains(&t)).map(|(hz, start, len)| {
                    let at = t - start;
                    // A soft start and end, without a click.
                    let shape = (at / 0.008).min(1.0) * (1.0 - at / len).powi(2);
                    let wave = (at * hz * std::f32::consts::TAU).sin() + 0.25 * (at * hz * 2.0 * std::f32::consts::TAU).sin();
                    wave * shape
                }).sum();
                let s = (sum * 0.16 * volume).clamp(-1.0, 1.0);
                [s, s]
            })
            .collect()
    }
}

fn in_background(play: impl FnOnce() -> Result<(), String> + Send + 'static) {
    std::thread::spawn(move || {
        if let Err(error) = play() {
            log(format_args!("could not play a sound: {error}"));
        }
    });
}

pub fn play(sound: Sound) {
    if !ENABLED.load(Ordering::Relaxed) || !sound.wanted() {
        return;
    }
    let volume = crate::config::get().output_volume;
    if !matches!(sound, Sound::Ring | Sound::RingOut) {
        let mut once = true;
        return in_background(move || audio::play_blocking(|rate| std::mem::take(&mut once).then(|| sound.render(rate, volume))));
    }
    let turn = RING.fetch_add(1, Ordering::Relaxed) + 1;
    let (mut whole, mut at) = (Vec::new(), 0);
    in_background(move || {
        audio::play_blocking(|rate| {
            if RING.load(Ordering::Relaxed) != turn {
                return None;
            }
            if whole.is_empty() {
                whole = sound.render(rate, volume);
            }
            // In small pieces, to stop at once when answered.
            let end = (at + rate as usize / 10).min(whole.len());
            let piece = whole[at..end].to_vec();
            at = if end == whole.len() { 0 } else { end };
            Some(piece)
        })
    });
}

pub fn stop_ring() {
    RING.fetch_add(1, Ordering::Relaxed);
}

/// Plays an MP3, Ogg or WAV file, like a soundboard sound.
pub fn play_file(bytes: Vec<u8>, volume: f32) {
    if !ENABLED.load(Ordering::Relaxed) || volume <= 0.0 {
        return;
    }
    in_background(move || {
        let clip = rune::AudioClip::decode(bytes).map_err(|e| e.to_string())?;
        let volume = volume * crate::config::get().output_volume;
        let mut once = true;
        audio::play_blocking(|rate| {
            std::mem::take(&mut once).then(|| {
                let channels = usize::from(clip.channels()).max(1);
                let stereo: Vec<f32> = clip.samples().chunks_exact(channels).flat_map(|f| [f[0] * volume, f[1.min(channels - 1)] * volume]).collect();
                audio::resample_stereo(&stereo, clip.sample_rate(), rate)
            })
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_audible_ends_quietly_and_never_clips() {
        use Sound::*;
        for sound in [Message, Ring, RingOut, Mute, Unmute, Deafen, Undeafen, Join, Leave] {
            let samples = sound.render(48_000, 1.0);
            let peak = samples.iter().fold(0.0f32, |a, s| a.max(s.abs()));
            assert!((0.05..0.6).contains(&peak), "{sound:?} peaks at {peak}");
            assert!(samples.last().unwrap().abs() < 0.01 && samples[0].abs() < 0.01, "{sound:?} clicks");
            assert!(sound.render(48_000, 0.0).iter().all(|s| *s == 0.0));
        }
    }
}
