//! Microphone capture, speaker playback and the RTP traffic of one voice session.

use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use cpal::{
    BufferSize, FromSample, I24, Sample, SampleFormat, SizedSample, Stream, StreamConfig, U24,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, watch},
};

use super::{
    dave::VoiceDave,
    opus::{VoiceOpusDecoder, VoiceOpusEncoder},
    rtp::{self, VoiceRtpCrypto},
    transport::log,
};

pub(super) const RATE: u32 = 48_000;
pub(super) const CHANNELS: usize = 2;
const FRAME_SAMPLES: usize = 960 * CHANNELS;
const INPUT_QUEUE: usize = 8;
/// Discord echoes these on the media socket. Sending them keeps the NAT mapping open while muted.
const PING_INTERVAL: Duration = Duration::from_secs(5);
const PING: [u8; 4] = 0x1337_CAFE_u32.to_be_bytes();
const PONG: [u8; 4] = 0x1337_F00D_u32.to_be_bytes();

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct VoiceAudioControl {
    pub self_mute: bool,
    pub self_deaf: bool,
}

/// Packet counts, logged for diagnostics.
#[derive(Debug, Default)]
struct Traffic {
    sent: u64,
    /// Captured frames dropped because end-to-end encryption has no group yet.
    held_for_e2ee: u64,
    received: u64,
    undecodable: u64,
    pongs: u64,
}

/// Decoded audio per speaker (RTP SSRC), summed by the speaker callback.
#[derive(Default)]
struct Mixer(HashMap<u32, VecDeque<f32>>);

impl Mixer {
    /// Queues one chunk unless that speaker is already `limit` samples ahead of playback.
    fn push(&mut self, ssrc: u32, samples: &[f32], limit: usize) {
        let queue = self.0.entry(ssrc).or_default();
        if queue.len() + samples.len() <= limit {
            queue.extend(samples);
        }
    }

    fn next_frame(&mut self) -> (f32, f32) {
        let (mut left, mut right) = (0.0f32, 0.0f32);
        for queue in self.0.values_mut() {
            if let Some(sample) = queue.pop_front() {
                left += sample;
                right += queue.pop_front().unwrap_or(sample);
            }
        }
        (left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0))
    }
}

/// Owns the default Linux microphone and speaker streams for one negotiated voice session.
/// The callback queues are bounded; overloaded capture is dropped rather than blocking audio.
pub(crate) async fn run(
    socket: UdpSocket,
    ssrc: u32,
    mut crypto: VoiceRtpCrypto,
    dave: Arc<Mutex<VoiceDave>>,
    mut control: watch::Receiver<VoiceAudioControl>,
    mut cancel: watch::Receiver<bool>,
) -> Result<(), String> {
    if *cancel.borrow() {
        return Ok(());
    }
    let capture_enabled = Arc::new(AtomicBool::new(!control.borrow().self_mute));
    let playback_enabled = Arc::new(AtomicBool::new(!control.borrow().self_deaf));
    let output = Arc::new(Mutex::new(Mixer::default()));
    let (capture_tx, mut capture_rx) = mpsc::channel::<Vec<f32>>(INPUT_QUEUE);
    let (input_stream, output_stream, output_rate) = start_devices(
        capture_tx,
        Arc::clone(&capture_enabled),
        Arc::clone(&playback_enabled),
        Arc::clone(&output),
    )?;
    input_stream.play().map_err(|e| format!("microphone stream failed to start: {e}"))?;
    output_stream.play().map_err(|e| format!("speaker stream failed to start: {e}"))?;
    log(format_args!("audio devices started, speaker at {output_rate} Hz"));

    let mut encoder = VoiceOpusEncoder::new()?;
    let mut decoders = HashMap::<u32, VoiceOpusDecoder>::new();
    let mut sequence = 0u16;
    let mut timestamp = 0u32;
    let mut pcm = Vec::<f32>::with_capacity(FRAME_SAMPLES * 2);
    let mut packet = [0u8; 2048];
    let mut ping = tokio::time::interval(PING_INTERVAL);
    let mut pings = 0u32;
    let mut traffic = Traffic::default();
    loop {
        tokio::select! {
            changed = control.changed() => {
                if changed.is_err() { return Ok(()); }
                let state = *control.borrow_and_update();
                capture_enabled.store(!state.self_mute, Ordering::Release);
                playback_enabled.store(!state.self_deaf, Ordering::Release);
                if state.self_mute { pcm.clear(); }
                if state.self_deaf && let Ok(mut mixer) = output.lock() { mixer.0.clear(); }
            }
            _ = cancel.changed() => return Ok(()),
            _ = ping.tick() => {
                let mut request = [0u8; 8];
                request[..4].copy_from_slice(&PING);
                request[4..].copy_from_slice(&pings.to_be_bytes());
                pings = pings.wrapping_add(1);
                socket.send(&request).await.map_err(|e| format!("voice UDP ping failed: {e}"))?;
                log(format_args!("{traffic:?}"));
            }
            Some(samples) = capture_rx.recv() => {
                if !capture_enabled.load(Ordering::Acquire) { continue; }
                pcm.extend(samples);
                while pcm.len() >= FRAME_SAMPLES {
                    let opus = encoder.encode(&pcm[..FRAME_SAMPLES])?;
                    pcm.drain(..FRAME_SAMPLES);
                    let Some(opus) = dave.lock().map_err(|_| "DAVE state poisoned")?.encrypt_opus(&opus)? else {
                        traffic.held_for_e2ee += 1;
                        continue;
                    };
                    let encrypted = crypto.encrypt(sequence, timestamp, ssrc, &opus)?;
                    socket.send(&encrypted).await.map_err(|e| format!("voice RTP send failed: {e}"))?;
                    sequence = sequence.wrapping_add(1);
                    timestamp = timestamp.wrapping_add(960);
                    traffic.sent += 1;
                }
            }
            received = socket.recv(&mut packet) => {
                let len = received.map_err(|e| format!("voice RTP receive failed: {e}"))?;
                let datagram = &packet[..len];
                if len == 8 && datagram.starts_with(&PONG) {
                    traffic.pongs += 1;
                    continue;
                }
                let Ok(speaker) = rtp::packet_ssrc(datagram) else { continue; };
                let Ok(plain) = crypto.decrypt(datagram) else { continue; };
                let Ok(opus) = dave.lock().map_err(|_| "DAVE state poisoned")?.decrypt_opus(speaker, &plain) else {
                    traffic.undecodable += 1;
                    continue;
                };
                traffic.received += 1;
                if !playback_enabled.load(Ordering::Acquire) { continue; }
                // Opus decoders are stateful: every speaker needs their own.
                let decoder = match decoders.entry(speaker) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(VoiceOpusDecoder::new()?),
                };
                let Ok(decoded) = decoder.decode(&opus) else {
                    traffic.undecodable += 1;
                    continue;
                };
                let samples = resample_stereo(&decoded, RATE, output_rate);
                if let Ok(mut mixer) = output.lock() {
                    mixer.push(speaker, &samples, output_rate as usize * CHANNELS / 2);
                }
            }
        }
    }
}

/// Instantiates a stream builder for the device's native sample type.
macro_rules! with_sample_type {
    ($format:expr, $build:ident($($argument:expr),*)) => {
        match $format {
            SampleFormat::I8 => $build::<i8>($($argument),*),
            SampleFormat::I16 => $build::<i16>($($argument),*),
            SampleFormat::I24 => $build::<I24>($($argument),*),
            SampleFormat::I32 => $build::<i32>($($argument),*),
            SampleFormat::I64 => $build::<i64>($($argument),*),
            SampleFormat::U8 => $build::<u8>($($argument),*),
            SampleFormat::U16 => $build::<u16>($($argument),*),
            SampleFormat::U24 => $build::<U24>($($argument),*),
            SampleFormat::U32 => $build::<u32>($($argument),*),
            SampleFormat::U64 => $build::<u64>($($argument),*),
            SampleFormat::F32 => $build::<f32>($($argument),*),
            SampleFormat::F64 => $build::<f64>($($argument),*),
            format => return Err(format!("unsupported audio sample format: {format:?}")),
        }
    };
}

fn start_devices(
    capture_tx: mpsc::Sender<Vec<f32>>,
    capture_enabled: Arc<AtomicBool>,
    playback_enabled: Arc<AtomicBool>,
    output: Arc<Mutex<Mixer>>,
) -> Result<(Stream, Stream, u32), String> {
    let host = cpal::default_host();
    let input = host.default_input_device().ok_or("no default microphone is available")?;
    let output_device = host.default_output_device().ok_or("no default speaker is available")?;
    let input_stream = {
        let supported = input.default_input_config().map_err(|e| format!("microphone config unavailable: {e}"))?;
        let channels = usize::from(supported.channels());
        let config = low_latency(supported.config());
        with_sample_type!(supported.sample_format(), capture_stream(&input, config, channels, capture_tx, capture_enabled))
            .map_err(|e| format!("could not build microphone stream: {e}"))?
    };
    let supported = output_device.default_output_config().map_err(|e| format!("speaker config unavailable: {e}"))?;
    let channels = usize::from(supported.channels());
    let config = low_latency(supported.config());
    let output_stream = with_sample_type!(supported.sample_format(), playback_stream(&output_device, config, channels, output, playback_enabled))
        .map_err(|e| format!("could not build speaker stream: {e}"))?;
    Ok((input_stream, output_stream, config.sample_rate))
}

/// The default microphone as 48 kHz stereo, until the stream is dropped.
pub(super) fn open_microphone(tx: mpsc::Sender<Vec<f32>>) -> Result<Stream, String> {
    let input = cpal::default_host()
        .default_input_device()
        .ok_or("no default microphone is available")?;
    let supported = input.default_input_config().map_err(|e| format!("microphone config unavailable: {e}"))?;
    let channels = usize::from(supported.channels());
    let config = low_latency(supported.config());
    let enabled = Arc::new(AtomicBool::new(true));
    let stream = with_sample_type!(supported.sample_format(), capture_stream(&input, config, channels, tx, enabled))
        .map_err(|e| format!("could not build microphone stream: {e}"))?;
    stream.play().map_err(|e| format!("could not start the microphone: {e}"))?;
    Ok(stream)
}

/// 20 ms device periods: the PulseAudio server default is seconds long, too slow for a call.
fn low_latency(mut config: StreamConfig) -> StreamConfig {
    config.buffer_size = BufferSize::Fixed(config.sample_rate / 50);
    config
}

fn capture_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    tx: mpsc::Sender<Vec<f32>>,
    enabled: Arc<AtomicBool>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let rate = config.sample_rate;
    device.build_input_stream(
        config,
        move |data: &[T], _| capture_convert(data, channels, rate, &tx, &enabled, f32::from_sample),
        |_| {},
        None,
    )
}

fn playback_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    mixer: Arc<Mutex<Mixer>>,
    enabled: Arc<AtomicBool>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            play_samples(data, channels, &mixer, &enabled, |s| T::from_sample(s.clamp(-1.0, 1.0)))
        },
        |_| {},
        None,
    )
}

fn resample_stereo(input: &[f32], input_rate: u32, output_rate: u32) -> Vec<f32> {
    if input_rate == output_rate || input.len() < CHANNELS {
        return input.to_vec();
    }
    let frames = input.len() / CHANNELS;
    let output_frames = frames.saturating_mul(output_rate as usize) / input_rate.max(1) as usize;
    let mut output = Vec::with_capacity(output_frames * CHANNELS);
    for frame in 0..output_frames {
        let source = frame as f64 * f64::from(input_rate) / f64::from(output_rate);
        let left = (source as usize).min(frames - 1);
        let right = (left + 1).min(frames - 1);
        let fraction = (source - left as f64) as f32;
        for channel in 0..CHANNELS {
            let a = input[left * CHANNELS + channel];
            let b = input[right * CHANNELS + channel];
            output.push(a + (b - a) * fraction);
        }
    }
    output
}

fn capture_convert<T: Copy>(
    data: &[T],
    channels: usize,
    rate: u32,
    tx: &mpsc::Sender<Vec<f32>>,
    enabled: &AtomicBool,
    convert: impl Fn(T) -> f32,
) {
    if !enabled.load(Ordering::Relaxed) || channels == 0 || data.is_empty() {
        return;
    }
    let input_frames = data.len() / channels;
    if input_frames == 0 {
        return;
    }
    let output_frames = input_frames.saturating_mul(RATE as usize) / rate.max(1) as usize;
    if output_frames == 0 {
        return;
    }
    let mut stereo = Vec::with_capacity(output_frames * CHANNELS);
    for frame in 0..output_frames {
        let source = frame as f64 * f64::from(rate) / f64::from(RATE);
        let left_frame = (source as usize).min(input_frames - 1);
        let right_frame = (left_frame + 1).min(input_frames - 1);
        let fraction = (source - left_frame as f64) as f32;
        let sample = |channel: usize| {
            let index = channel.min(channels - 1);
            let left = convert(data[left_frame * channels + index]);
            let right = convert(data[right_frame * channels + index]);
            left + (right - left) * fraction
        };
        stereo.push(sample(0));
        stereo.push(if channels == 1 { sample(0) } else { sample(1) });
    }
    let _ = tx.try_send(stereo);
}

fn play_samples<T: Copy>(
    output_samples: &mut [T],
    channels: usize,
    mixer: &Mutex<Mixer>,
    enabled: &AtomicBool,
    convert: impl Fn(f32) -> T,
) {
    output_samples.fill(convert(0.0));
    if !enabled.load(Ordering::Relaxed) || channels == 0 {
        return;
    }
    let Ok(mut mixer) = mixer.try_lock() else { return };
    for frame in output_samples.chunks_exact_mut(channels) {
        let (left, right) = mixer.next_frame();
        frame[0] = convert(left);
        if channels > 1 {
            frame[1] = convert(right);
        }
        if channels > 2 {
            frame[2..].fill(convert((left + right) * 0.5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_and_speaker_gates_suppress_audio() {
        let (tx, mut rx) = mpsc::channel(2);
        let disabled = AtomicBool::new(false);
        capture_convert(&[0.25, -0.25], 2, RATE, &tx, &disabled, |s| s);
        assert!(rx.try_recv().is_err());

        let enabled = AtomicBool::new(true);
        capture_convert(&[0.25, -0.25], 2, RATE, &tx, &enabled, |s| s);
        assert_eq!(rx.try_recv().unwrap(), [0.25, -0.25]);

        let mixer = Mutex::new(Mixer::default());
        mixer.lock().unwrap().push(1, &[0.5, -0.5], 16);
        let mut output = [1.0; 2];
        play_samples(&mut output, 2, &mixer, &disabled, |s| s);
        assert_eq!(output, [0.0, 0.0]);
        play_samples(&mut output, 2, &mixer, &enabled, |s| s);
        assert_eq!(output, [0.5, -0.5]);
    }

    #[test]
    fn simultaneous_speakers_are_mixed_rather_than_queued() {
        let mixer = Mutex::new(Mixer::default());
        mixer.lock().unwrap().push(1, &[0.25, 0.125], 16);
        mixer.lock().unwrap().push(2, &[0.5, 0.25], 16);
        let mut output = [1.0; 4];
        play_samples(&mut output, 2, &mixer, &AtomicBool::new(true), |s| s);
        assert_eq!(output, [0.75, 0.375, 0.0, 0.0]);
    }

    #[test]
    fn resampling_preserves_stereo_channels() {
        let resampled = resample_stereo(&[1.0, -1.0, 0.0, 0.0], 48_000, 24_000);
        assert_eq!(resampled, [1.0, -1.0]);
    }
}
