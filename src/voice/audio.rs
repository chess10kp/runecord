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
    camera::Outgoing,
    dave::VoiceDave,
    dsp::{self, Cleaner, Gate},
    effects::Look,
    opus::{VoiceOpusDecoder, VoiceOpusEncoder},
    picture::{Part, Receiver, Screen, keyframe_request},
    rtp::{self, VoiceRtpCrypto},
    settings,
    transport::log,
};
use crate::config::{Config, Talk};
use crate::i18n::tr;

pub(super) const RATE: u32 = 48_000;
pub(super) const CHANNELS: usize = 2;
/// Samples of one channel in 20 ms, as much as each packet carries.
const FRAME: usize = 960;
const INPUT_QUEUE: usize = 8;
/// RTP payload type of audio; the others carry video.
const OPUS_KIND: u8 = 120;
/// Discord echoes these on the media socket. Sending them keeps the NAT mapping open while muted.
const PING_INTERVAL: Duration = Duration::from_secs(5);
const PING: [u8; 4] = 0x1337_CAFE_u32.to_be_bytes();
const PONG: [u8; 4] = 0x1337_F00D_u32.to_be_bytes();

/// Marks the end of what someone says, so decoders don't invent more.
pub(super) const SILENCE: [u8; 3] = [0xf8, 0xff, 0xfe];
pub(super) const SILENT_FRAMES: u32 = 5;
/// Frames sent after the last loud one, so that words aren't cut off.
const VOICE_HOLD: u32 = 15;
const KEY_HOLD: u32 = 10;
/// Frames from before speech was noticed that are sent with it.
const LEAD_IN: usize = 3;
/// Someone whose audio stops arriving for this long has stopped talking.
const QUIET_AFTER: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct VoiceAudioControl {
    pub self_mute: bool,
    pub self_deaf: bool,
    pub camera: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) enum AudioEvent {
    Failed(String),
    /// We started or stopped sending audio.
    Sending(bool),
    /// Someone else can be heard, or no longer.
    Heard(u64, bool),
    /// Our camera is about to be sent, or no longer.
    Camera(bool),
    CameraFailed(String),
}

/// The speaker of the call, and its rate, for sound that comes from elsewhere.
static CALL_OUTPUT: Mutex<Option<(Arc<Mutex<Mixer>>, u32)>> = Mutex::new(None);

/// Plays 48 kHz stereo from `owner` along with the call.
pub(super) fn play_along(ssrc: u32, owner: u64, pcm: &[f32]) {
    let output = CALL_OUTPUT.lock().ok().and_then(|output| output.clone());
    if let Some((mixer, rate)) = output
        && let Ok(mut mixer) = mixer.lock()
    {
        let volume = crate::config::get().output_volume * settings::volume_of(owner);
        mixer.push(ssrc, &resample_stereo(pcm, RATE, rate), rate as usize * CHANNELS / 2, volume);
    }
}

fn set_call_output(output: Option<(Arc<Mutex<Mixer>>, u32)>) {
    if let Ok(mut current) = CALL_OUTPUT.lock() {
        *current = output;
    }
}

/// The call's speaker, given up when the call ends.
struct CallOutput;

impl Drop for CallOutput {
    fn drop(&mut self) {
        set_call_output(None);
    }
}

/// Video sent and received beside the audio.
pub(crate) struct CallVideo {
    /// Our video's SSRC, where the server takes video.
    pub ssrc: Option<u32>,
    /// Whose camera each SSRC is.
    pub cameras: Arc<Mutex<HashMap<u32, u64>>>,
    pub me: String,
}

/// Our camera while it is on.
struct Camera {
    frames: mpsc::Receiver<Result<Vec<u8>, String>>,
    task: tokio::task::JoinHandle<()>,
    screen: Screen,
    started: tokio::time::Instant,
}

impl Camera {
    fn start(me: &str) -> Self {
        let (tx, frames) = mpsc::channel(2);
        let device = crate::config::get().camera_device.clone();
        let task = tokio::spawn(async move {
            // Read for every picture, so a change is in the next one.
            let mut outgoing = match Outgoing::start(&device, Look::chosen) {
                Ok(outgoing) => outgoing,
                Err(error) => {
                    let _ = tx.send(Err(error)).await;
                    return;
                }
            };
            loop {
                match outgoing.next_access_unit().await {
                    // One that can't be sent in time is left out.
                    Ok(frame) => _ = tx.try_send(Ok(frame)),
                    Err(error) => {
                        let _ = tx.send(Err(error)).await;
                        return;
                    }
                }
                if tx.is_closed() {
                    return;
                }
            }
        });
        Self { frames, task, screen: Screen::new(format!("camera:{me}")), started: tokio::time::Instant::now() }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn camera_frame(camera: &mut Option<Camera>) -> Result<Vec<u8>, String> {
    match camera {
        Some(camera) => camera.frames.recv().await.unwrap_or_else(|| Err(tr("the camera stopped").into())),
        None => std::future::pending().await,
    }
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
struct Mixer {
    queues: HashMap<u32, VecDeque<f32>>,
    /// What was played, in mono, until the echo canceller takes it.
    played: VecDeque<f32>,
}

impl Mixer {
    /// Queues one chunk unless that speaker is already `limit` samples ahead of playback.
    fn push(&mut self, ssrc: u32, samples: &[f32], limit: usize, volume: f32) {
        let queue = self.queues.entry(ssrc).or_default();
        if queue.len() + samples.len() <= limit {
            queue.extend(samples.iter().map(|s| s * volume));
        }
    }

    fn next_frame(&mut self) -> (f32, f32) {
        let (mut left, mut right) = (0.0f32, 0.0f32);
        for queue in self.queues.values_mut() {
            if let Some(sample) = queue.pop_front() {
                left += sample;
                right += queue.pop_front().unwrap_or(sample);
            }
        }
        (left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0))
    }

    /// What was played during the oldest 20 ms not taken yet, at 48 kHz.
    fn take_played(&mut self, rate: u32) -> Vec<f32> {
        let frames = rate as usize / 50;
        // A stalled microphone must not leave us comparing against the distant past.
        if self.played.len() > frames * 5 {
            self.played.drain(..self.played.len() - frames * 2);
        }
        if self.played.len() < frames {
            return vec![0.0; FRAME];
        }
        let source: Vec<f32> = self.played.drain(..frames).collect();
        (0..FRAME).map(|i| source[i * frames / FRAME]).collect()
    }
}

/// Turns the microphone's audio into the frames to send.
struct Microphone {
    cleaner: Cleaner,
    gate: Gate,
    pcm: Vec<f32>,
    /// The last frames that weren't sent.
    before: VecDeque<Vec<f32>>,
}

impl Microphone {
    fn new() -> Self {
        Self { cleaner: Cleaner::new(), gate: Gate::default(), pcm: Vec::with_capacity(FRAME * 2), before: VecDeque::new() }
    }

    fn mute(&mut self) {
        self.pcm.clear();
        self.before.clear();
        self.gate = Gate::default();
        settings::set_input_level(0.0);
    }

    /// Takes interleaved stereo. For each whole frame there is, calls `send` with the mono frames
    /// to send now: none in silence, several when speech begins.
    fn feed(
        &mut self,
        stereo: &[f32],
        cfg: &Config,
        key_held: bool,
        mut played: impl FnMut() -> Vec<f32>,
        mut send: impl FnMut(Vec<Vec<f32>>) -> Result<(), String>,
    ) -> Result<(), String> {
        self.pcm.extend(stereo.chunks_exact(CHANNELS).map(|f| (f[0] + f[1]) * 0.5));
        while self.pcm.len() >= FRAME {
            let mut frame: Vec<f32> = self.pcm.drain(..FRAME).collect();
            self.cleaner.process(&mut frame, &played(), cfg.echo_cancellation, cfg.noise_suppression, cfg.automatic_gain);
            for s in &mut frame {
                *s = (*s * cfg.input_volume).clamp(-1.0, 1.0);
            }
            let level = dsp::level(&frame);
            settings::set_input_level(level);
            let open = match cfg.talk {
                Talk::Always => true,
                Talk::Voice => self.gate.open(level >= dsp::from_db(cfg.voice_threshold_db), VOICE_HOLD),
                Talk::Key => self.gate.open(key_held, KEY_HOLD),
            };
            self.before.push_back(frame);
            if open {
                send(self.before.drain(..).collect())?;
            } else {
                // A key is pressed before talking; a voice is noticed after.
                let keep = if cfg.talk == Talk::Voice { LEAD_IN } else { 0 };
                while self.before.len() > keep {
                    self.before.pop_front();
                }
                send(Vec::new())?;
            }
        }
        Ok(())
    }
}

/// The open microphone and speaker. Either is `None` where the computer has none.
struct Devices {
    _input: Option<Stream>,
    _output: Option<Stream>,
    output_rate: u32,
}

/// Owns the microphone and speaker streams for one negotiated voice session.
/// The callback queues are bounded; overloaded capture is dropped rather than blocking audio.
pub(crate) async fn run(
    socket: UdpSocket,
    ssrc: u32,
    mut crypto: VoiceRtpCrypto,
    dave: Arc<Mutex<VoiceDave>>,
    mut control: watch::Receiver<VoiceAudioControl>,
    mut cancel: watch::Receiver<bool>,
    events: mpsc::UnboundedSender<AudioEvent>,
    video: CallVideo,
) -> Result<(), String> {
    if *cancel.borrow() {
        return Ok(());
    }
    let capture_enabled = Arc::new(AtomicBool::new(!control.borrow().self_mute));
    let playback_enabled = Arc::new(AtomicBool::new(!control.borrow().self_deaf));
    let output = Arc::new(Mutex::new(Mixer::default()));
    let (capture_tx, mut capture_rx) = mpsc::channel::<Vec<f32>>(INPUT_QUEUE);
    let (broken_tx, mut broken_rx) = mpsc::channel::<()>(1);
    let open = || open_devices(&capture_tx, &capture_enabled, &playback_enabled, &output, &broken_tx);
    let mut devices = open()?;
    let mut chosen = chosen_devices();
    log(format_args!("audio devices started, speaker at {} Hz", devices.output_rate));
    set_call_output(Some((Arc::clone(&output), devices.output_rate)));
    let _output = CallOutput;
    let mut camera: Option<Camera> = None;
    let (mut video_sequence, mut transport_sequence) = (0u16, 0u16);
    let mut watched = HashMap::<u32, (u64, Receiver)>::new();
    let mut keyframes = tokio::time::interval(Duration::from_secs(1));
    keyframes.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut microphone = Microphone::new();
    let mut encoder = VoiceOpusEncoder::new()?;
    let mut decoders = HashMap::<u32, VoiceOpusDecoder>::new();
    let mut heard = HashMap::<u64, tokio::time::Instant>::new();
    let mut sequence = 0u16;
    let mut timestamp = 0u32;
    // Silent frames still to send after speech.
    let mut trailing = 0u32;
    let mut packet = [0u8; 2048];
    let mut ping = tokio::time::interval(PING_INTERVAL);
    let mut check = tokio::time::interval(Duration::from_millis(100));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut reopen: Option<tokio::time::Instant> = None;
    let mut pings = 0u32;
    let mut traffic = Traffic::default();
    loop {
        tokio::select! {
            changed = control.changed() => {
                if changed.is_err() { return Ok(()); }
                let state = *control.borrow_and_update();
                capture_enabled.store(!state.self_mute, Ordering::Release);
                playback_enabled.store(!state.self_deaf, Ordering::Release);
                if state.self_mute {
                    microphone.mute();
                    if trailing > 0 {
                        trailing = 0;
                        let _ = events.send(AudioEvent::Sending(false));
                    }
                }
                if state.self_deaf && let Ok(mut mixer) = output.lock() { mixer.queues.clear(); }
                if state.camera != camera.is_some() {
                    match (state.camera, video.ssrc) {
                        (true, Some(_)) => {
                            let _ = events.send(AudioEvent::Camera(true));
                            camera = Some(Camera::start(&video.me));
                        }
                        (true, None) => _ = events.send(AudioEvent::CameraFailed(tr("this call takes no video").into())),
                        (false, _) => {
                            camera = None;
                            let _ = events.send(AudioEvent::Camera(false));
                        }
                    }
                }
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
            frame = camera_frame(&mut camera) => {
                let (Ok(frame), Some(ssrc), Some(on)) = (&frame, video.ssrc, &camera) else {
                    camera = None;
                    let _ = events.send(AudioEvent::Camera(false));
                    let _ = events.send(AudioEvent::CameraFailed(frame.err().unwrap_or_default()));
                    continue;
                };
                on.screen.push(frame.clone());
                let at = (on.started.elapsed().as_micros() * 9 / 100) as u32;
                let Some(sealed) = dave.lock().map_err(|_| "DAVE state poisoned")?.encrypt_h264(frame)? else { continue };
                let parts = super::video::packetize_h264(&sealed, 1100)?;
                for (i, part) in parts.iter().enumerate() {
                    let packet = crypto.encrypt_video(video_sequence, at, ssrc, i + 1 == parts.len(), transport_sequence, part)?;
                    socket.send(&packet).await.map_err(|e| format!("camera send failed: {e}"))?;
                    video_sequence = video_sequence.wrapping_add(1);
                    transport_sequence = transport_sequence.wrapping_add(1);
                }
            }
            _ = keyframes.tick() => {
                let sending = video.cameras.lock().map(|c| c.clone()).unwrap_or_default();
                watched.retain(|source, _| sending.contains_key(source));
                for (source, _) in watched.iter().filter(|(_, (_, screen))| screen.need_keyframe) {
                    let request = crypto.encrypt_rtcp(&keyframe_request(ssrc, *source))?;
                    socket.send(&request).await.map_err(|e| format!("keyframe request failed: {e}"))?;
                }
            }
            _ = check.tick() => {
                let now = tokio::time::Instant::now();
                heard.retain(|user, last| {
                    let talking = now - *last < QUIET_AFTER;
                    if !talking { let _ = events.send(AudioEvent::Heard(*user, false)); }
                    talking
                });
                if chosen != chosen_devices() { reopen = Some(now); }
                if reopen.is_some_and(|at| at <= now) {
                    chosen = chosen_devices();
                    match open() {
                        Ok(opened) => {
                            devices = opened;
                            set_call_output(Some((Arc::clone(&output), devices.output_rate)));
                            reopen = None;
                        }
                        Err(error) => {
                            log(format_args!("could not reopen audio devices: {error}"));
                            reopen = Some(now + Duration::from_secs(2));
                        }
                    }
                }
            }
            // Unplugged: whatever is the default now takes over.
            Some(()) = broken_rx.recv() => {
                reopen.get_or_insert(tokio::time::Instant::now() + Duration::from_millis(500));
            }
            Some(samples) = capture_rx.recv() => {
                if !capture_enabled.load(Ordering::Acquire) { continue; }
                let mut packets = Vec::new();
                let rate = devices.output_rate;
                microphone.feed(
                    &samples,
                    &crate::config::get(),
                    settings::talk_key_held(),
                    || output.lock().map_or_else(|_| vec![0.0; FRAME], |mut mixer| mixer.take_played(rate)),
                    |frames| {
                        if frames.is_empty() {
                            if trailing > 0 {
                                trailing -= 1;
                                packets.push((timestamp, SILENCE.to_vec()));
                                if trailing == 0 { let _ = events.send(AudioEvent::Sending(false)); }
                            }
                            timestamp = timestamp.wrapping_add(FRAME as u32);
                            return Ok(());
                        }
                        if trailing == 0 { let _ = events.send(AudioEvent::Sending(true)); }
                        trailing = SILENT_FRAMES;
                        for frame in frames {
                            let stereo: Vec<f32> = frame.iter().flat_map(|s| [*s, *s]).collect();
                            packets.push((timestamp, encoder.encode(&stereo)?));
                            timestamp = timestamp.wrapping_add(FRAME as u32);
                        }
                        Ok(())
                    },
                )?;
                for (at, opus) in packets {
                    let Some(opus) = dave.lock().map_err(|_| "DAVE state poisoned")?.encrypt_opus(&opus)? else {
                        traffic.held_for_e2ee += 1;
                        continue;
                    };
                    let encrypted = crypto.encrypt(sequence, at, ssrc, &opus)?;
                    socket.send(&encrypted).await.map_err(|e| format!("voice RTP send failed: {e}"))?;
                    sequence = sequence.wrapping_add(1);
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
                if datagram[1] & 0x7f != OPUS_KIND {
                    let owner = video.cameras.lock().ok().and_then(|c| c.get(&speaker).copied());
                    let (Some(owner), Some(part)) = (owner, Part::of(datagram)) else { continue };
                    // Someone else may have got this SSRC since.
                    if watched.get(&speaker).is_none_or(|(user, _)| *user != owner) {
                        watched.insert(speaker, (owner, Receiver::new(format!("camera:{owner}"))));
                    }
                    let (_, screen) = watched.get_mut(&speaker).expect("just inserted");
                    let mut dave = dave.lock().map_err(|_| "DAVE state poisoned")?;
                    screen.packet(part, &plain, |frame| dave.decrypt_h264(owner, frame));
                    continue;
                }
                let (opus, user) = {
                    let mut dave = dave.lock().map_err(|_| "DAVE state poisoned")?;
                    (dave.decrypt_opus(speaker, &plain), dave.user_of(speaker))
                };
                let Ok(opus) = opus else {
                    traffic.undecodable += 1;
                    continue;
                };
                traffic.received += 1;
                if let Some(user) = user && opus != SILENCE && heard.insert(user, tokio::time::Instant::now()).is_none() {
                    let _ = events.send(AudioEvent::Heard(user, true));
                }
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
                let volume = crate::config::get().output_volume * user.map_or(1.0, settings::volume_of);
                let samples = resample_stereo(&decoded, RATE, devices.output_rate);
                if let Ok(mut mixer) = output.lock() {
                    mixer.push(speaker, &samples, devices.output_rate as usize * CHANNELS / 2, volume);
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

/// The devices the config asks for; empty is the default.
fn chosen_devices() -> (String, String) {
    let cfg = crate::config::get();
    (cfg.input_device.clone(), cfg.output_device.clone())
}

/// The device with this id, or the default when there is none (any more).
fn find_device(id: &str, input: bool) -> Option<cpal::Device> {
    let host = cpal::default_host();
    let chosen = id.parse().ok().and_then(|id| host.device_by_id(&id));
    chosen.or_else(|| if input { host.default_input_device() } else { host.default_output_device() })
}

/// Ids and names of the microphones and speakers there are. Slow: not for the UI thread.
pub fn list_devices() -> (Vec<(String, String)>, Vec<(String, String)>) {
    fn named(devices: Result<impl Iterator<Item = cpal::Device>, cpal::Error>) -> Vec<(String, String)> {
        let named = |d: cpal::Device| Some((d.id().ok()?.to_string(), d.description().ok()?.name().to_owned()));
        devices.into_iter().flatten().filter_map(named).collect()
    }
    let host = cpal::default_host();
    (named(host.input_devices()), named(host.output_devices()))
}

fn open_devices(
    capture_tx: &mpsc::Sender<Vec<f32>>,
    capture_enabled: &Arc<AtomicBool>,
    playback_enabled: &Arc<AtomicBool>,
    output: &Arc<Mutex<Mixer>>,
    broken: &mpsc::Sender<()>,
) -> Result<Devices, String> {
    let (input, speaker) = chosen_devices();
    let speaker = find_device(&speaker, false).map(|d| open_speaker(&d, output, playback_enabled, broken)).transpose()?;
    // Without a microphone we can still listen.
    let input = find_device(&input, true).map(|d| open_input(&d, capture_tx.clone(), Arc::clone(capture_enabled), broken.clone())).transpose();
    let input = input.unwrap_or_else(|error| {
        log(format_args!("{error}"));
        None
    });
    if speaker.is_none() && input.is_none() {
        return Err(tr("no microphone or speaker is available").into());
    }
    let (output, output_rate) = speaker.map_or((None, RATE), |(stream, rate)| (Some(stream), rate));
    Ok(Devices { _input: input, _output: output, output_rate })
}

fn open_input(device: &cpal::Device, tx: mpsc::Sender<Vec<f32>>, enabled: Arc<AtomicBool>, broken: mpsc::Sender<()>) -> Result<Stream, String> {
    let supported = device.default_input_config().map_err(|e| format!("microphone config unavailable: {e}"))?;
    let channels = usize::from(supported.channels());
    let config = low_latency(supported.config());
    let stream = with_sample_type!(supported.sample_format(), capture_stream(device, config, channels, tx, enabled, broken))
        .map_err(|e| format!("could not build microphone stream: {e}"))?;
    stream.play().map_err(|e| format!("could not start the microphone: {e}"))?;
    Ok(stream)
}

fn open_speaker(device: &cpal::Device, mixer: &Arc<Mutex<Mixer>>, enabled: &Arc<AtomicBool>, broken: &mpsc::Sender<()>) -> Result<(Stream, u32), String> {
    let supported = device.default_output_config().map_err(|e| format!("speaker config unavailable: {e}"))?;
    let channels = usize::from(supported.channels());
    let config = low_latency(supported.config());
    let (mixer, enabled, broken) = (Arc::clone(mixer), Arc::clone(enabled), broken.clone());
    let stream = with_sample_type!(supported.sample_format(), playback_stream(device, config, channels, mixer, enabled, broken))
        .map_err(|e| format!("could not build speaker stream: {e}"))?;
    stream.play().map_err(|e| format!("could not start the speaker: {e}"))?;
    Ok((stream, config.sample_rate))
}

/// The chosen microphone as 48 kHz stereo, until the stream is dropped.
pub(super) fn open_microphone(tx: mpsc::Sender<Vec<f32>>) -> Result<Stream, String> {
    let device = find_device(&chosen_devices().0, true).ok_or(tr("no microphone is available"))?;
    open_input(&device, tx, Arc::new(AtomicBool::new(true)), mpsc::channel(1).0)
}

/// Plays interleaved stereo on the chosen speaker until `more` returns `None`. Blocks.
pub(super) fn play_blocking(mut more: impl FnMut(u32) -> Option<Vec<f32>>) -> Result<(), String> {
    let device = find_device(&chosen_devices().1, false).ok_or(tr("no speaker is available"))?;
    let mixer = Arc::new(Mutex::new(Mixer::default()));
    let (broken_tx, mut broken) = mpsc::channel(1);
    let (_stream, rate) = open_speaker(&device, &mixer, &Arc::new(AtomicBool::new(true)), &broken_tx)?;
    while broken.try_recv().is_err() {
        let queued = mixer.lock().map_or(0, |mut m| {
            m.played.clear();
            m.queues.get(&0).map_or(0, VecDeque::len)
        });
        if queued < rate as usize * CHANNELS / 10 {
            match more(rate) {
                Some(samples) => {
                    if let Ok(mut m) = mixer.lock() {
                        m.push(0, &samples, usize::MAX, 1.0);
                    }
                    continue;
                }
                None if queued == 0 => {
                    // The device still holds the last of it.
                    std::thread::sleep(Duration::from_millis(100));
                    return Ok(());
                }
                None => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(tr("the speaker went away").into())
}

/// Runs the microphone through the same cleaning as a call, for its level only, until dropped.
pub struct MicrophoneTest(#[expect(dead_code)] tokio::sync::oneshot::Sender<()>);

impl MicrophoneTest {
    /// `failed` is called from another thread.
    pub fn start(failed: impl FnOnce(String) + Send + 'static) -> Self {
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let (tx, mut rx) = mpsc::channel(INPUT_QUEUE);
            let _stream = match open_microphone(tx) {
                Ok(stream) => stream,
                Err(error) => return failed(error),
            };
            let mut microphone = Microphone::new();
            while matches!(stopped.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)) {
                match rx.try_recv() {
                    Ok(samples) => {
                        let _ = microphone.feed(&samples, &crate::config::get(), false, || vec![0.0; FRAME], |_| Ok(()));
                    }
                    Err(mpsc::error::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                    Err(mpsc::error::TryRecvError::Disconnected) => break,
                }
            }
            microphone.mute();
        });
        Self(stop)
    }
}

/// 20 ms device periods: the PulseAudio server default is seconds long, too slow for a call.
fn low_latency(mut config: StreamConfig) -> StreamConfig {
    config.buffer_size = BufferSize::Fixed(config.sample_rate / 50);
    config
}

fn stream_error(error: &cpal::Error, broken: &mpsc::Sender<()>) {
    log(format_args!("audio device: {error}"));
    // Glitches pass by themselves.
    if matches!(error.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) {
        let _ = broken.try_send(());
    }
}

fn capture_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    tx: mpsc::Sender<Vec<f32>>,
    enabled: Arc<AtomicBool>,
    broken: mpsc::Sender<()>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let rate = config.sample_rate;
    device.build_input_stream(
        config,
        move |data: &[T], _| capture_convert(data, channels, rate, &tx, &enabled, f32::from_sample),
        move |e| stream_error(&e, &broken),
        None,
    )
}

fn playback_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    mixer: Arc<Mutex<Mixer>>,
    enabled: Arc<AtomicBool>,
    broken: mpsc::Sender<()>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            play_samples(data, channels, &mixer, &enabled, |s| T::from_sample(s.clamp(-1.0, 1.0)))
        },
        move |e| stream_error(&e, &broken),
        None,
    )
}

pub(super) fn resample_stereo(input: &[f32], input_rate: u32, output_rate: u32) -> Vec<f32> {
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
        mixer.played.push_back((left + right) * 0.5);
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
        mixer.lock().unwrap().push(1, &[0.5, -0.5], 16, 1.0);
        let mut output = [1.0; 2];
        play_samples(&mut output, 2, &mixer, &disabled, |s| s);
        assert_eq!(output, [0.0, 0.0]);
        play_samples(&mut output, 2, &mixer, &enabled, |s| s);
        assert_eq!(output, [0.5, -0.5]);
    }

    #[test]
    fn simultaneous_speakers_are_mixed_rather_than_queued() {
        let mixer = Mutex::new(Mixer::default());
        mixer.lock().unwrap().push(1, &[0.25, 0.125], 16, 1.0);
        mixer.lock().unwrap().push(2, &[1.0, 0.5], 16, 0.5);
        let mut output = [1.0; 4];
        play_samples(&mut output, 2, &mixer, &AtomicBool::new(true), |s| s);
        assert_eq!(output, [0.75, 0.375, 0.0, 0.0]);
    }

    #[test]
    fn speech_is_sent_with_what_came_just_before_and_after_it() {
        let quiet = Config { echo_cancellation: false, noise_suppression: false, automatic_gain: false, ..Config::default() };
        let run = |cfg: &Config, loud: &[bool], key: bool| -> Vec<usize> {
            let mut mic = Microphone::new();
            let mut sent = Vec::new();
            for loud in loud {
                let frame = vec![if *loud { 0.3 } else { 0.0 }; FRAME * CHANNELS];
                mic.feed(&frame, cfg, key, || vec![0.0; FRAME], |frames| { sent.push(frames.len()); Ok(()) }).unwrap();
            }
            sent
        };
        let mut said = vec![false; 5];
        said.push(true);
        said.extend([false; 20]);
        let sent = run(&quiet, &said, false);
        assert_eq!(sent[..6], [0, 0, 0, 0, 0, 1 + LEAD_IN]);
        assert_eq!(sent[6..].iter().sum::<usize>(), VOICE_HOLD as usize);
        let key = Config { talk: Talk::Key, ..quiet.clone() };
        assert_eq!(run(&key, &[true; 3], false), [0, 0, 0], "the key isn't held");
        assert_eq!(run(&key, &[true; 3], true), [1, 1, 1]);
        assert_eq!(run(&Config { talk: Talk::Always, ..quiet }, &[false; 2], false), [1, 1]);
    }

    #[test]
    fn the_echo_canceller_gets_what_was_played() {
        let mixer = Mutex::new(Mixer::default());
        mixer.lock().unwrap().push(1, &vec![0.5; 480 * CHANNELS], usize::MAX, 1.0);
        let mut output = vec![0.0; 480 * CHANNELS];
        play_samples(&mut output, 2, &mixer, &AtomicBool::new(true), |s| s);
        let mut mixer = mixer.into_inner().unwrap();
        assert_eq!(mixer.take_played(24_000), vec![0.5; FRAME]);
        assert_eq!(mixer.take_played(24_000), vec![0.0; FRAME]);
        mixer.played.extend(vec![0.1; 24_000]);
        mixer.take_played(24_000);
        assert!(mixer.played.len() <= 480, "old playback is dropped");
    }

    #[test]
    fn resampling_preserves_stereo_channels() {
        let resampled = resample_stereo(&[1.0, -1.0, 0.0, 0.0], 48_000, 24_000);
        assert_eq!(resampled, [1.0, -1.0]);
    }
}
