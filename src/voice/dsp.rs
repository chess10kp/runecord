//! Cleaning up the microphone: echo, noise and level. 48 kHz mono in blocks of 10 ms.

use std::{collections::VecDeque, sync::Arc};

use nnnoiseless::DenoiseState;
use rustfft::{Fft, FftPlanner, num_complex::Complex};

pub(crate) const BLOCK: usize = DenoiseState::FRAME_SIZE;
const SPAN: usize = 2 * BLOCK;
/// How much later than its playback an echo can still be recognized: 200 ms.
const PARTS: usize = 20;
/// Share of the echo assumed to remain after cancelling it, which is turned down instead.
const LEAK: f32 = 0.15;
/// Quietest speech worth turning up; what lies below is room noise.
const SPEECH_FLOOR: f32 = 0.003;
const TARGET_LEVEL: f32 = 0.1;
const MAX_GAIN: f32 = 10.0;

type Spectrum = Vec<Complex<f32>>;

pub(crate) fn level(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

pub(crate) fn from_db(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub(crate) fn to_db(level: f32) -> f32 {
    20.0 * level.max(1e-5).log10()
}

/// Removes what the speaker plays from the microphone, with an adaptive filter in the frequency
/// domain. One filter keeps learning and the other is applied; it takes over what was learned
/// only once that does better, so that talking over someone doesn't spoil it.
pub(crate) struct Echo {
    forward: Arc<dyn Fft<f32>>,
    backward: Arc<dyn Fft<f32>>,
    played: Vec<f32>,
    /// Spectra of the last blocks played, newest first.
    history: VecDeque<Spectrum>,
    learning: Vec<Spectrum>,
    applied: Vec<Spectrum>,
    /// Smoothed energy left by the two filters.
    errors: (f32, f32),
    gain: f32,
}

impl Echo {
    pub(crate) fn new() -> Self {
        let mut planner = FftPlanner::new();
        let empty = || vec![Complex::default(); SPAN];
        Self {
            forward: planner.plan_fft_forward(SPAN),
            backward: planner.plan_fft_inverse(SPAN),
            played: vec![0.0; SPAN],
            history: (0..PARTS).map(|_| empty()).collect(),
            learning: vec![empty(); PARTS],
            applied: vec![empty(); PARTS],
            errors: (0.0, 0.0),
            gain: 1.0,
        }
    }

    fn estimate(&self, filter: &[Spectrum]) -> Vec<f32> {
        let mut sum = vec![Complex::default(); SPAN];
        for (part, spectrum) in filter.iter().zip(&self.history) {
            for ((s, w), x) in sum.iter_mut().zip(part).zip(spectrum) {
                *s += w * x;
            }
        }
        self.backward.process(&mut sum);
        sum[BLOCK..].iter().map(|c| c.re / SPAN as f32).collect()
    }

    fn learn(&mut self, error: &[f32]) {
        let mut spectrum = vec![Complex::default(); SPAN];
        for (s, e) in spectrum[BLOCK..].iter_mut().zip(error) {
            s.re = *e;
        }
        self.forward.process(&mut spectrum);
        let mut power = vec![1e-3f32; SPAN];
        for part in &self.history {
            for (p, x) in power.iter_mut().zip(part) {
                *p += x.norm_sqr();
            }
        }
        for (e, p) in spectrum.iter_mut().zip(&power) {
            *e *= 0.5 / p;
        }
        for (part, x) in self.learning.iter_mut().zip(&self.history) {
            let mut step: Spectrum = x.iter().zip(&spectrum).map(|(x, e)| x.conj() * e).collect();
            // Only the first half is a filter; the rest would wrap around.
            self.backward.process(&mut step);
            step[BLOCK..].fill(Complex::default());
            self.forward.process(&mut step);
            for (w, s) in part.iter_mut().zip(&step) {
                *w += s / SPAN as f32;
            }
        }
    }

    /// `played` is what the speaker was given while `mic` was recorded.
    pub(crate) fn process(&mut self, mic: &mut [f32], played: &[f32]) {
        self.played.copy_within(BLOCK.., 0);
        self.played[BLOCK..].copy_from_slice(played);
        let mut newest = self.history.pop_back().expect("PARTS spectra");
        for (c, s) in newest.iter_mut().zip(&self.played) {
            *c = Complex::new(*s, 0.0);
        }
        self.forward.process(&mut newest);
        self.history.push_front(newest);
        // A quiet speaker leaves nothing to learn from.
        let audible = self.history.iter().any(|h| h[1..BLOCK].iter().any(|c| c.norm_sqr() > 1e-2));
        if !audible {
            self.gain = 1.0;
            return;
        }
        let guess = self.estimate(&self.learning);
        let error: Vec<f32> = mic.iter().zip(&guess).map(|(m, g)| m - g).collect();
        let echo = self.estimate(&self.applied);
        let heard = level(mic).powi(2);
        for (m, e) in mic.iter_mut().zip(&echo) {
            *m -= e;
        }
        let (learned, left) = (level(&error).powi(2), level(mic).powi(2));
        self.errors.0 += 0.2 * (learned - self.errors.0);
        self.errors.1 += 0.2 * (left - self.errors.1);
        self.learn(&error);
        if self.errors.0 < 0.8 * self.errors.1 {
            self.applied.clone_from(&self.learning);
            self.errors.1 = self.errors.0;
        } else if self.errors.0 > 4.0 * self.errors.1.max(1e-8) || learned > 4.0 * heard.max(1e-8) {
            self.learning.clone_from(&self.applied);
            self.errors.0 = self.errors.1;
        }
        // What the filter can't model, like a rattling speaker, is turned down.
        let wanted = (1.0 - LEAK * level(&echo).powi(2) / left.max(1e-10)).clamp(0.05, 1.0);
        let step = (wanted - self.gain) / BLOCK as f32;
        for m in mic {
            self.gain += step;
            *m *= self.gain;
        }
    }
}

/// Turns quiet speech up and loud speech down, slowly enough not to be heard doing it.
pub(crate) struct Gain(f32);

impl Gain {
    pub(crate) fn new() -> Self {
        Self(1.0)
    }

    pub(crate) fn process(&mut self, block: &mut [f32]) {
        let loud = level(block);
        let before = self.0;
        if loud > SPEECH_FLOOR {
            let wanted = (TARGET_LEVEL / loud).clamp(0.1, MAX_GAIN);
            // About 1 s to turn up, a tenth of that to turn down.
            self.0 += (wanted - self.0) * if wanted < self.0 { 0.1 } else { 0.01 };
        }
        let peak = block.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        self.0 = self.0.min(0.95 / peak.max(1e-6));
        // The peak may lie anywhere in the block: only a rise can be gradual.
        let start = before.min(self.0);
        let step = (self.0 - start) / block.len() as f32;
        let mut gain = start;
        for s in block {
            gain += step;
            *s *= gain;
        }
    }
}

/// Decides which 20 ms frames are speech.
#[derive(Default)]
pub(crate) struct Gate {
    left: u32,
}

impl Gate {
    /// Stays open for `hold` frames after the last one that was loud enough.
    pub(crate) fn open(&mut self, talking: bool, hold: u32) -> bool {
        self.left = if talking { hold + 1 } else { self.left.saturating_sub(1) };
        self.left > 0
    }
}

pub(crate) struct Cleaner {
    echo: Option<Echo>,
    noise: Option<Box<DenoiseState<'static>>>,
    gain: Option<Gain>,
}

impl Cleaner {
    pub(crate) fn new() -> Self {
        Self { echo: None, noise: None, gain: None }
    }

    /// `mic` and `played` are whole blocks of the same length.
    pub(crate) fn process(&mut self, mic: &mut [f32], played: &[f32], echo: bool, noise: bool, gain: bool) {
        // What is turned on again later starts afresh.
        keep(&mut self.echo, echo, Echo::new);
        keep(&mut self.noise, noise, DenoiseState::new);
        keep(&mut self.gain, gain, Gain::new);
        let mut clean = [0.0f32; BLOCK];
        for (mic, played) in mic.chunks_exact_mut(BLOCK).zip(played.chunks_exact(BLOCK)) {
            if let Some(echo) = &mut self.echo {
                echo.process(mic, played);
            }
            if let Some(noise) = &mut self.noise {
                // It works on the scale of 16-bit samples.
                mic.iter_mut().for_each(|s| *s *= 32_768.0);
                noise.process_frame(&mut clean, mic);
                for (m, c) in mic.iter_mut().zip(&clean) {
                    *m = c / 32_768.0;
                }
            }
            if let Some(gain) = &mut self.gain {
                gain.process(mic);
            }
        }
    }
}

fn keep<T>(slot: &mut Option<T>, on: bool, new: impl FnOnce() -> T) {
    if !on {
        *slot = None;
    } else if slot.is_none() {
        *slot = Some(new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repeatable noise in -1..1.
    struct Noise(u32);

    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 8) as f32 / (1 << 23) as f32 - 1.0
        }
    }

    fn tone(at: usize, hz: f32) -> f32 {
        (at as f32 * hz * std::f32::consts::TAU / 48_000.0).sin()
    }

    /// `seconds` of far speech through a room, with `near(i)` said over it. Returns what goes in
    /// and what comes out during the last second.
    fn call(seconds: usize, near: impl Fn(usize) -> f32) -> (Vec<f32>, Vec<f32>) {
        let mut noise = Noise(1);
        let total = seconds * 48_000;
        let far: Vec<f32> = (0..total).map(|i| 0.3 * noise.next() * (0.6 + 0.4 * tone(i, 3.0))).collect();
        let room = |i: usize| [(2_400, 0.5), (3_100, 0.2), (5_000, -0.1)].iter().map(|(d, g)| if i >= *d { far[i - d] * g } else { 0.0 }).sum::<f32>();
        let mic: Vec<f32> = (0..total).map(|i| room(i) + near(i)).collect();
        let mut out = mic.clone();
        let mut echo = Echo::new();
        for (m, f) in out.chunks_exact_mut(BLOCK).zip(far.chunks_exact(BLOCK)) {
            echo.process(m, f);
        }
        (mic[total - 48_000..].to_vec(), out[total - 48_000..].to_vec())
    }

    #[test]
    fn the_speaker_is_removed_from_the_microphone() {
        let (mic, out) = call(4, |_| 0.0);
        let reduction = to_db(level(&mic)) - to_db(level(&out));
        assert!(reduction > 25.0, "only {reduction} dB");
    }

    #[test]
    fn talking_over_the_other_side_still_comes_through() {
        // We start talking after the first two seconds.
        let near = |i: usize| if i > 96_000 { 0.2 * tone(i, 440.0) } else { 0.0 };
        let (_, out) = call(4, near);
        let own: Vec<f32> = (0..out.len()).map(|i| near(144_000 + i)).collect();
        let kept = own.iter().zip(&out).map(|(a, b)| a * b).sum::<f32>() / own.iter().map(|a| a * a).sum::<f32>();
        assert!(kept > 0.7, "{kept} of our voice is left");
        let rest: Vec<f32> = own.iter().zip(&out).map(|(a, b)| b - a * kept).collect();
        assert!(to_db(level(&own)) - to_db(level(&rest)) > 10.0);
    }

    #[test]
    fn steady_noise_is_removed() {
        let mut noise = Noise(7);
        // Duller than pure static, like a fan.
        let mut last = 0.0;
        let mut mic: Vec<f32> = (0..96_000).map(|_| {
            last = last * 0.95 + 0.006 * noise.next();
            last
        }).collect();
        let before = level(&mic[48_000..]);
        let silence = vec![0.0; mic.len()];
        Cleaner::new().process(&mut mic, &silence, false, true, false);
        let reduction = to_db(before) - to_db(level(&mic[48_000..]));
        assert!(reduction > 15.0, "only {reduction} dB");
    }

    #[test]
    fn quiet_and_loud_voices_end_up_equally_loud_without_clipping() {
        for loud in [0.02, 0.9] {
            let mut mic: Vec<f32> = (0..48_000 * 5).map(|i| loud * tone(i, 300.0)).collect();
            let mut gain = Gain::new();
            mic.chunks_exact_mut(BLOCK).for_each(|b| gain.process(b));
            let end = to_db(level(&mic[48_000 * 4..]));
            assert!((end - to_db(TARGET_LEVEL)).abs() < 2.0, "{loud} became {end} dB");
            assert!(mic.iter().all(|s| s.abs() <= 1.0));
        }
        let mut hum: Vec<f32> = (0..48_000).map(|i| 0.001 * tone(i, 50.0)).collect();
        let before = level(&hum);
        let mut gain = Gain::new();
        hum.chunks_exact_mut(BLOCK).for_each(|b| gain.process(b));
        assert!((level(&hum) - before).abs() < 1e-5, "silence isn't turned up");
    }

    #[test]
    fn the_gate_stays_open_through_the_end_of_a_word() {
        let mut gate = Gate::default();
        assert!(!gate.open(false, 2));
        let heard: Vec<bool> = [true, false, false, false, true].iter().map(|t| gate.open(*t, 2)).collect();
        assert_eq!(heard, [true, true, true, false, true]);
    }
}
