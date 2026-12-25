//! Receive-only Discord screen-share voice session and mpv presentation.
use std::{
    net::SocketAddr,
    process::Stdio,
    sync::{Arc, atomic::{AtomicU64, Ordering}},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    net::UdpSocket,
    process::{Child, Command},
    sync::Mutex,
    task::JoinHandle,
    time::timeout,
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::{VoiceConnectionInfo, dave::{DaveOutbound, VoiceDave}, rtp::VoiceRtpCrypto};

const MODES: [&str; 2] = ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"];
const UDP_DISCOVERY_LEN: usize = 74;

#[derive(Default)]
pub(crate) struct StreamHeartbeat {
    interval: Option<Duration>,
    deadline: Option<tokio::time::Instant>,
    seq_ack: Option<i64>,
    awaiting_ack: bool,
}
impl StreamHeartbeat {
    pub(crate) fn start(&mut self, interval_ms: u64, now: tokio::time::Instant) -> Result<Value, String> {
        let interval = Duration::from_millis(interval_ms.max(1));
        self.interval = Some(interval);
        self.deadline = Some(now + interval);
        self.awaiting_ack = true;
        Ok(self.payload())
    }
    pub(crate) fn record_sequence(&mut self, sequence: Option<i64>) {
        if let Some(sequence) = sequence { self.seq_ack = Some(sequence); }
    }
    pub(crate) fn acknowledge(&mut self) { self.awaiting_ack = false; }
    pub(crate) fn requested(&mut self, now: tokio::time::Instant) -> Value {
        if let Some(interval) = self.interval { self.deadline = Some(now + interval); }
        self.awaiting_ack = true;
        self.payload()
    }
    pub(crate) fn tick(&mut self, now: tokio::time::Instant) -> Result<Option<Value>, String> {
        if !self.deadline.is_some_and(|deadline| now >= deadline) { return Ok(None); }
        if self.awaiting_ack { return Err("stream voice heartbeat was not acknowledged".into()); }
        self.awaiting_ack = true;
        self.deadline = self.interval.map(|interval| now + interval);
        Ok(Some(self.payload()))
    }
    pub(crate) fn deadline(&self) -> Option<tokio::time::Instant> { self.deadline }
    fn payload(&self) -> Value {
        json!({"op":3,"d":{"t":chrono::Utc::now().timestamp_millis(),"seq_ack":self.seq_ack.unwrap_or(-1)}})
    }
}

pub(crate) fn voice_gateway_sequence(value: &Value) -> Option<i64> {
    value.get("seq").or_else(|| value.get("s")).and_then(Value::as_i64)
}

pub(crate) fn voice_gateway_url(endpoint: &str) -> Result<String, String> {
    let host = endpoint.trim().trim_end_matches('/')
        .trim_start_matches("wss://").trim_start_matches("ws://")
        .trim_start_matches("https://").trim_start_matches("http://");
    if host.is_empty() { return Err("stream voice endpoint is empty".into()); }
    Ok(format!("wss://{host}/?v=9"))
}

pub(crate) fn stream_key_matches_parent(key: &str, parent: &VoiceConnectionInfo) -> bool {
    let parts: Vec<_> = key.split(':').collect();
    match parts.as_slice() {
        ["guild", guild, channel, _] => parent.guild_id.as_deref() == Some(*guild) && parent.channel_id == *channel,
        ["call", channel, _] => parent.guild_id.is_none() && parent.channel_id == *channel,
        _ => false,
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StreamWatchData {
    pub(crate) create: Option<Value>,
    pub(crate) server: Option<Value>,
}

impl StreamWatchData {
    pub(crate) fn key(value: &Value) -> Option<&str> {
        value["stream_key"].as_str().filter(|key| !key.is_empty())
    }
    pub(crate) fn apply_create(&mut self, value: Value) { self.create = Some(value); }
    pub(crate) fn apply_server(&mut self, value: Value) { self.server = Some(value); }
    pub(crate) fn ready(&self) -> bool {
        self.create.as_ref().is_some_and(|v| v["rtc_server_id"].as_str().is_some() && v["rtc_channel_id"].as_str().is_some())
            && self.server.as_ref().is_some_and(|v| v["endpoint"].as_str().is_some_and(|s| !s.is_empty()) && v["token"].as_str().is_some_and(|s| !s.is_empty()))
    }
}

pub(crate) async fn watch(parent: VoiceConnectionInfo, create: Value, server: Value, owner_id: u64) -> Result<(), String> {
    let server_id = create["rtc_server_id"].as_str().ok_or("stream create missing RTC server id")?;
    let channel_id = create["rtc_channel_id"].as_str().ok_or("stream create missing RTC channel id")?;
    let endpoint = server["endpoint"].as_str().ok_or("stream server update missing endpoint")?;
    let token = server["token"].as_str().ok_or("stream server update missing token")?;
    let url = voice_gateway_url(endpoint)?;
    let (ws, _) = timeout(Duration::from_secs(10), connect_async(url))
        .await.map_err(|_| "stream gateway connect timed out")?
        .map_err(|e| format!("stream gateway connect failed: {e}"))?;
    let (mut writer, mut reader) = ws.split();
    writer.send(Message::Text(stream_identify_payload(&parent, server_id, channel_id, token).to_string().into()))
        .await.map_err(|e| e.to_string())?;
    let mut socket: Option<UdpSocket> = None;
    let mut mode = String::new();
    let mut crypto = None;
    let dave = Arc::new(Mutex::new(VoiceDave::for_stream(
        parent.user_id.parse().map_err(|_| "invalid current user id")?,
        server_id.parse().map_err(|_| "invalid RTC server id")?,
    )?));
    let mut player = None;
    let mut source = (0u32, 0u32, None);
    let mut own_ssrc = 0u32;
    let mut media_task: Option<JoinHandle<Result<(), String>>> = None;
    let mut heartbeat = StreamHeartbeat::default();
    loop {
        let frame = tokio::select! {
            _ = async {
                match heartbeat.deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                let payload = heartbeat.tick(tokio::time::Instant::now())?.ok_or("stream heartbeat timer fired early")?;
                writer.send(Message::Text(payload.to_string().into())).await.map_err(|e| e.to_string())?;
                continue;
            }
            frame = reader.next() => frame,
            result = async { media_task.as_mut().expect("media task guarded").await }, if media_task.is_some() => {
                return result.map_err(|e| format!("stream media task failed: {e}"))?;
            }
        };
        let frame = frame.ok_or("stream gateway closed")?.map_err(|e| format!("stream gateway read failed: {e}"))?;
        match frame {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text).map_err(|e| format!("invalid stream gateway JSON: {e}"))?;
                heartbeat.record_sequence(voice_gateway_sequence(&value));
                let Some(op) = value["op"].as_u64() else { continue };
                match op {
                    8 => {
                        let interval = value["d"]["heartbeat_interval"].as_u64().ok_or("stream gateway HELLO missing heartbeat interval")?;
                        let payload = heartbeat.start(interval, tokio::time::Instant::now())?;
                        writer.send(Message::Text(payload.to_string().into())).await.map_err(|e| e.to_string())?;
                    }
                    6 => heartbeat.acknowledge(),
                    3 => {
                        let payload = heartbeat.requested(tokio::time::Instant::now());
                        writer.send(Message::Text(payload.to_string().into())).await.map_err(|e| e.to_string())?;
                    }
                    2 => {
                        let ssrc = value["d"]["ssrc"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("stream READY missing SSRC")?;
                        let ip = value["d"]["ip"].as_str().ok_or("stream READY missing UDP IP")?;
                        let port = value["d"]["port"].as_u64().and_then(|n| u16::try_from(n).ok()).ok_or("stream READY missing UDP port")?;
                        mode = MODES.iter().find(|mode| value["d"]["modes"].as_array().is_some_and(|m| m.iter().any(|v| v.as_str() == Some(**mode))))
                            .ok_or("stream server has no supported RTP encryption mode")?.to_string();
                        let remote: SocketAddr = if ip.contains(':') { format!("[{ip}]:{port}") } else { format!("{ip}:{port}") }.parse().map_err(|e| format!("invalid stream UDP address: {e}"))?;
                        let udp = UdpSocket::bind(if remote.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await.map_err(|e| e.to_string())?;
                        udp.connect(remote).await.map_err(|e| e.to_string())?;
                        let mut request = [0; UDP_DISCOVERY_LEN];
                        request[..2].copy_from_slice(&1u16.to_be_bytes());
                        request[2..4].copy_from_slice(&70u16.to_be_bytes());
                        request[4..8].copy_from_slice(&ssrc.to_be_bytes());
                        udp.send(&request).await.map_err(|e| e.to_string())?;
                        let mut response = [0; 512];
                        let len = timeout(Duration::from_secs(5), udp.recv(&mut response)).await.map_err(|_| "stream UDP discovery timed out")?.map_err(|e| e.to_string())?;
                        let (address, local_port) = parse_discovery(&response[..len], ssrc)?;
                        writer.send(Message::Text(stream_select(&address, local_port, &mode).to_string().into())).await.map_err(|e| e.to_string())?;
                        writer.send(Message::Text(stream_receive_payload(ssrc).to_string().into())).await.map_err(|e| e.to_string())?;
                        socket = Some(udp);
                        own_ssrc = ssrc;
                        if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("stream-watch: Ready ssrc={ssrc}"); }
                    }
                    4 => {
                        if value["d"]["mode"].as_str() != Some(mode.as_str()) { return Err("stream selected unoffered encryption mode".into()); }
                        if value["d"]["audio_codec"].as_str().is_some_and(|codec| !codec.eq_ignore_ascii_case("opus"))
                            || value["d"]["video_codec"].as_str().is_some_and(|codec| !codec.eq_ignore_ascii_case("H264")) {
                            return Err("stream selected unsupported media codec".into());
                        }
                        crypto = Some(VoiceRtpCrypto::new(&mode, &parse_key(&value["d"]["secret_key"])?)?);
                        dave.lock().await.reinit(value["d"]["dave_protocol_version"].as_u64().filter(|v| *v > 0))?;
                        if player.is_none() { player = Some(StreamPlayer::start().await?); }
                        if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("stream-watch: session description accepted; DAVE protocol={} RTP crypto ready", value["d"]["dave_protocol_version"]); }
                    }
                    12 => {
                        if let Some(next) = parse_stream_source(&value, owner_id) {
                            source = next;
                            writer.send(Message::Text(stream_media_sink_wants_payload(source.0, source.1).to_string().into())).await.map_err(|e| e.to_string())?;
                        }
                    }
                    14 | 15 | 16 => {}
                    _ => for out in dave.lock().await.handle_json(op, &value)? { send_dave(&mut writer, out).await?; },
                }
            }
            // Server frames: sequence (u16), opcode, payload.
            Message::Binary(bytes) => {
                if let [high, low, opcode, payload @ ..] = &bytes[..] {
                    heartbeat.record_sequence(Some(i64::from(u16::from_be_bytes([*high, *low]))));
                    for out in dave.lock().await.handle_binary(*opcode, payload)? { send_dave(&mut writer, out).await?; }
                }
            }
            Message::Close(_) => return Ok(()),
            _ => {}
        }
        if media_task.is_none() && crypto.is_some() && player.is_some() && source.1 != 0 {
            media_task = Some(tokio::spawn(receive_media(
                socket.take().ok_or("stream UDP socket disappeared")?,
                own_ssrc, source.1, source.0, owner_id,
                crypto.take().ok_or("stream crypto disappeared")?,
                Arc::clone(&dave), player.take().ok_or("stream player disappeared")?,
            )));
        }
    }
}

fn stream_identify_payload(parent: &VoiceConnectionInfo, server_id: &str, channel_id: &str, token: &str) -> Value {
    json!({"op":0,"d":{"server_id":server_id,"user_id":parent.user_id,"channel_id":channel_id,"session_id":parent.session_id,"token":token,"video":true,"max_dave_protocol_version":davey::DAVE_PROTOCOL_VERSION}})
}
fn stream_select(address: &str, port: u16, mode: &str) -> Value {
    json!({"op":1,"d":{"protocol":"udp","data":{"address":address,"port":port,"mode":mode},"codecs":[
        {"name":"opus","type":"audio","priority":1000,"payload_type":120,"encode":false,"decode":true},
        {"name":"H264","type":"video","priority":1000,"payload_type":103,"rtx_payload_type":104,"encode":false,"decode":true}
    ],"rtc_connection_id":uuid::Uuid::new_v4().to_string()}})
}
fn stream_receive_payload(audio_ssrc: u32) -> Value {
    json!({"op":12,"d":{"audio_ssrc":audio_ssrc,"video_ssrc":0,"rtx_ssrc":0,"streams":[]}})
}
fn stream_media_sink_wants_payload(audio_ssrc: u32, video_ssrc: u32) -> Value {
    let mut wants = serde_json::Map::new();
    if audio_ssrc != 0 { wants.insert(audio_ssrc.to_string(), json!(100)); }
    if video_ssrc != 0 { wants.insert(video_ssrc.to_string(), json!(100)); }
    wants.insert("any".into(), json!(0));
    json!({"op":15,"d":wants})
}
fn parse_stream_source(value: &Value, owner: u64) -> Option<(u32, u32, Option<u32>)> {
    let data = &value["d"];
    if data["user_id"].as_str().and_then(|id| id.parse().ok()) != Some(owner) { return None; }
    let audio = u32::try_from(data["audio_ssrc"].as_u64()?).ok()?;
    let fallback = data["video_ssrc"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n != 0)
        .map(|n| (n, data["rtx_ssrc"].as_u64().and_then(|x| u32::try_from(x).ok())));
    let video = data["streams"].as_array().into_iter().flatten().filter(|s| s["active"].as_bool().unwrap_or(true))
        .filter_map(|s| Some((s["quality"].as_u64().unwrap_or(0), u32::try_from(s["ssrc"].as_u64()?).ok()?, s["rtx_ssrc"].as_u64().and_then(|n| u32::try_from(n).ok()))))
        .max_by_key(|(quality, _, _)| *quality).map(|(_, ssrc, rtx)| (ssrc, rtx)).or(fallback)?;
    Some((audio, video.0, video.1))
}
fn parse_key(value: &Value) -> Result<Vec<u8>, String> {
    let key = value.as_array().ok_or("stream session description missing key")?
        .iter().map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or("invalid stream key byte"))
        .collect::<Result<Vec<_>, _>>()?;
    if key.len() != 32 { return Err("stream RTP key must be 32 bytes".into()); }
    Ok(key)
}
pub(crate) fn parse_discovery(packet: &[u8], ssrc: u32) -> Result<(String, u16), String> {
    if packet.len() < UDP_DISCOVERY_LEN || u16::from_be_bytes([packet[0], packet[1]]) != 2 || u32::from_be_bytes(packet[4..8].try_into().unwrap()) != ssrc {
        return Err("invalid stream UDP discovery response".into());
    }
    let end = packet[8..72].iter().position(|b| *b == 0).map_or(72, |n| n + 8);
    let ip = std::str::from_utf8(&packet[8..end]).map_err(|e| e.to_string())?.to_owned();
    Ok((ip, u16::from_be_bytes([packet[72], packet[73]])))
}
async fn send_dave<S>(writer: &mut S, out: DaveOutbound) -> Result<(), String>
where S: futures_util::Sink<Message> + Unpin, S::Error: std::fmt::Display {
    let frame = match out {
        DaveOutbound::Text(value) => Message::Text(value.to_string().into()),
        DaveOutbound::Binary { opcode, payload } => { let mut bytes = vec![opcode]; bytes.extend(payload); Message::Binary(bytes.into()) }
    };
    writer.send(frame).await.map_err(|e| format!("stream DAVE send failed: {e}"))
}

struct StreamPlayer { child: Child, sender: UdpSocket, video: SocketAddr, audio: SocketAddr, sdp: std::path::PathBuf }
impl StreamPlayer {
    async fn start() -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let video = std::net::UdpSocket::bind("127.0.0.1:0").map_err(|e| e.to_string())?.local_addr().map_err(|e| e.to_string())?;
        let audio = std::net::UdpSocket::bind("127.0.0.1:0").map_err(|e| e.to_string())?.local_addr().map_err(|e| e.to_string())?;
        let sdp = std::env::temp_dir().join(format!("runecord-stream-{}-{}.sdp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&sdp, format!("v=0\no=- 0 0 IN IP4 127.0.0.1\ns=RuneCord Discord stream\nc=IN IP4 127.0.0.1\nt=0 0\nm=video {} RTP/AVP 103\na=rtpmap:103 H264/90000\nm=audio {} RTP/AVP 120\na=rtpmap:120 opus/48000/2\n", video.port(), audio.port()))
            .map_err(|e| format!("write stream SDP: {e}"))?;
        let sender = UdpSocket::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
        // mpv's warnings land in the app's log when debugging.
        let debug = std::env::var_os("RUNECORD_DEBUG").is_some();
        let output = || if debug { Stdio::inherit() } else { Stdio::null() };
        let child = match Command::new("mpv").args(["--no-config", "--force-window=immediate", "--msg-level=all=warn"])
            .arg("--title=RuneCord screen share").arg("--demuxer=lavf").arg("--demuxer-lavf-format=sdp").arg("--").arg(&sdp)
            .stdin(Stdio::null()).stdout(output()).stderr(output()).kill_on_drop(true).spawn() {
            Ok(child) => child,
            Err(e) => { let _ = std::fs::remove_file(&sdp); return Err(format!("start mpv for stream: {e}")); }
        };
        Ok(Self { child, sender, video, audio, sdp })
    }
    async fn send(&self, packet: &[u8], is_video: bool) -> Result<(), String> {
        let target = if is_video { self.video } else { self.audio };
        self.sender.send_to(packet, target).await.map_err(|e| e.to_string())?;
        Ok(())
    }
}
impl Drop for StreamPlayer { fn drop(&mut self) { let _ = std::fs::remove_file(&self.sdp); } }

/// One 20 ms stereo frame of Opus silence.
const OPUS_SILENCE: [u8; 3] = [0xf8, 0xff, 0xfe];

/// Audio RTP to mpv on a local clock, so silence can fill gaps in the share's sound.
#[derive(Default)]
struct LocalAudio { sequence: u16, timestamp: u32 }

impl LocalAudio {
    async fn send(&mut self, player: &StreamPlayer, ssrc: u32, opus: &[u8]) -> Result<(), String> {
        let packet = local_rtp(120, self.sequence, self.timestamp, ssrc, opus, true)?;
        self.sequence = self.sequence.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(960);
        player.send(&packet, false).await
    }
}

/// RTCP compound asking the sharer for a keyframe: empty receiver report, CNAME, then PLI.
fn keyframe_request(own_ssrc: u32, video_ssrc: u32) -> Vec<u8> {
    let own = own_ssrc.to_be_bytes();
    [
        &[0x80, 201, 0, 1][..], &own,
        &[0x81, 202, 0, 4], &own, b"\x01\x08runecord\0\0",
        &[0x81, 206, 0, 2], &own, &video_ssrc.to_be_bytes(),
    ]
    .concat()
}

async fn receive_media(
    socket: UdpSocket, own_ssrc: u32, video_ssrc: u32, audio_ssrc: u32, owner: u64,
    mut crypto: VoiceRtpCrypto, dave: Arc<Mutex<VoiceDave>>, mut player: StreamPlayer,
) -> Result<(), String> {
    let mut packet = vec![0; 65_535];
    let mut frame = Vec::new();
    let mut frame_timestamp = None;
    let mut local_seq = 0u16;
    // mpv holds the picture until its audio track has data, and a share may carry no sound.
    // Audio starts with the first picture so the two local clocks line up.
    let mut audio = LocalAudio::default();
    let mut last_sound: Option<tokio::time::Instant> = None;
    let mut filler = tokio::time::interval(Duration::from_millis(20));
    filler.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut video_started = false;
    // Discord sharers send a keyframe only when asked: ask until one arrives, and after loss.
    let mut need_keyframe = true;
    let mut next_video_sequence = None;
    let mut second = tokio::time::interval(Duration::from_secs(1));
    loop {
        let len = tokio::select! {
            _ = second.tick() => {
                if let Some(status) = player.child.try_wait().map_err(|e| e.to_string())? {
                    // Closing the window ends the watch; anything else is a failure.
                    return if status.success() { Ok(()) } else { Err(format!("mpv exited with {status}")) };
                }
                if need_keyframe {
                    super::transport::log(format_args!("watching: requesting a keyframe"));
                    let request = crypto.encrypt_rtcp(&keyframe_request(own_ssrc, video_ssrc))?;
                    socket.send(&request).await.map_err(|e| format!("stream keyframe request: {e}"))?;
                }
                continue;
            }
            _ = filler.tick() => {
                if video_started && last_sound.is_none_or(|at| at.elapsed() >= Duration::from_millis(60)) {
                    audio.send(&player, audio_ssrc, &OPUS_SILENCE).await?;
                }
                continue;
            }
            received = socket.recv(&mut packet) => received.map_err(|e| format!("stream UDP receive: {e}"))?,
        };
        let rtp = &packet[..len];
        if len < 12 || rtp[0] >> 6 != 2 { continue; }
        let pt = rtp[1] & 0x7f;
        let source = u32::from_be_bytes(rtp[8..12].try_into().unwrap());
        let sequence = u16::from_be_bytes([rtp[2], rtp[3]]);
        let timestamp = u32::from_be_bytes(rtp[4..8].try_into().unwrap());
        let marker = rtp[1] & 0x80 != 0;
        let payload = match crypto.decrypt(rtp) { Ok(payload) => payload, Err(_) => continue };
        if source == audio_ssrc && pt == 120 {
            if video_started && let Ok(clear) = dave.lock().await.decrypt_opus_user(owner, &payload) {
                audio.send(&player, audio_ssrc, &clear).await?;
                last_sound = Some(tokio::time::Instant::now());
            }
        } else if source == video_ssrc && pt == 103 {
            // Retransmissions (payload type 104) are never requested, so only this stream counts.
            if next_video_sequence.replace(sequence.wrapping_add(1)).is_some_and(|expected| expected != sequence) {
                need_keyframe = true;
            }
            if frame_timestamp != Some(timestamp) {
                frame.clear();
                frame_timestamp = Some(timestamp);
            }
            append_h264_payload(&mut frame, &payload);
            if marker && !frame.is_empty() {
                let decrypted = dave.lock().await.decrypt_h264(owner, &frame);
                frame.clear();
                let Ok(clear) = decrypted else {
                    need_keyframe = true;
                    continue;
                };
                if super::video::annex_b_nals(&clear).iter().any(|nal| nal[0] & 0x1f == 5) {
                    need_keyframe = false;
                    if !video_started {
                        super::transport::log(format_args!("watching: first keyframe passed to mpv"));
                        video_started = true;
                    }
                } else if !video_started {
                    continue;
                }
                let parts = super::video::packetize_h264(&clear, 1200)?;
                for (i, part) in parts.iter().enumerate() {
                    let local = local_rtp(103, local_seq, timestamp, source, part, i + 1 == parts.len())?;
                    local_seq = local_seq.wrapping_add(1);
                    player.send(&local, true).await?;
                }
            }
        }
    }
}
/// Appends one RTP payload (single NAL, STAP-A or FU-A) to an Annex-B access unit.
fn append_h264_payload(frame: &mut Vec<u8>, payload: &[u8]) {
    const START: [u8; 4] = [0, 0, 0, 1];
    let Some((&indicator, rest)) = payload.split_first() else { return };
    match indicator & 0x1f {
        // STAP-A: WebRTC senders aggregate the parameter sets this way.
        24 => {
            let mut units = rest;
            while let [high, low, tail @ ..] = units {
                let size = usize::from(u16::from_be_bytes([*high, *low]));
                let Some(nal) = tail.get(..size) else { return };
                frame.extend_from_slice(&START);
                frame.extend_from_slice(nal);
                units = &tail[size..];
            }
        }
        // FU-A: the first fragment rebuilds the NAL header.
        28 => {
            let Some((&fragment, body)) = rest.split_first() else { return };
            if fragment & 0x80 != 0 {
                frame.extend_from_slice(&START);
                frame.push((indicator & 0xe0) | (fragment & 0x1f));
            }
            frame.extend_from_slice(body);
        }
        _ => {
            frame.extend_from_slice(&START);
            frame.extend_from_slice(payload);
        }
    }
}

fn local_rtp(pt: u8, sequence: u16, timestamp: u32, ssrc: u32, payload: &[u8], marker: bool) -> Result<Vec<u8>, String> {
    if payload.is_empty() { return Err("empty stream RTP payload".into()); }
    let mut packet = Vec::with_capacity(12 + payload.len());
    packet.extend_from_slice(&[0x80, pt | if marker { 0x80 } else { 0 }]);
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&timestamp.to_be_bytes());
    packet.extend_from_slice(&ssrc.to_be_bytes());
    packet.extend_from_slice(payload);
    Ok(packet)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_pairs_create_and_server_by_key_and_requires_complete_media_session() {
        let mut data = StreamWatchData::default();
        data.apply_server(json!({"stream_key":"guild:1:2:3","endpoint":"stream.example","token":"token"}));
        assert!(!data.ready());
        data.apply_create(json!({"stream_key":"guild:1:2:3","rtc_server_id":"400","rtc_channel_id":"401"}));
        assert!(data.ready());
        assert_eq!(StreamWatchData::key(data.create.as_ref().unwrap()), Some("guild:1:2:3"));
    }

    #[test]
    fn watch_payloads_identify_select_h264_opus_and_subscribe_receive_only() {
        let parent = VoiceConnectionInfo {
            guild_id: Some("1".into()), channel_id: "2".into(), server_id: "1".into(),
            session_id: "parent-session".into(), token: "parent-token".into(),
            endpoint: "voice.example".into(), user_id: "3".into(),
        };
        let identify = stream_identify_payload(&parent, "400", "401", "stream-token");
        assert_eq!(identify["op"], 0);
        assert_eq!(identify["d"]["session_id"], "parent-session");
        assert_eq!(identify["d"]["server_id"], "400");
        let select = stream_select("127.0.0.1", 5000, MODES[0]);
        assert_eq!(select["d"]["codecs"][0]["payload_type"], 120);
        assert_eq!(select["d"]["codecs"][1]["payload_type"], 103);
        assert_eq!(select["d"]["codecs"][1]["rtx_payload_type"], 104);
        assert_eq!(stream_receive_payload(10)["d"]["video_ssrc"], 0);
        assert_eq!(stream_media_sink_wants_payload(11, 12)["d"]["12"], 100);
    }

    #[test]
    fn selects_stream_rtp_source_for_owner_and_quality() {
        let source = json!({"d":{"user_id":"3","audio_ssrc":10,"streams":[
            {"active":true,"ssrc":20,"rtx_ssrc":21,"quality":50},
            {"active":true,"ssrc":30,"rtx_ssrc":31,"quality":100}
        ]}});
        assert_eq!(parse_stream_source(&source, 3), Some((10, 30, Some(31))));
        assert_eq!(parse_stream_source(&source, 4), None);
    }


    #[test]
    fn stream_gateway_uses_voice_v9_and_periodic_heartbeats_require_ack() {
        assert_eq!(voice_gateway_url("wss://voice.example/").unwrap(), "wss://voice.example/?v=9");
        let now = tokio::time::Instant::now();
        let mut heartbeat = StreamHeartbeat::default();
        let hello_heartbeat = heartbeat.start(10, now).unwrap();
        assert_eq!(hello_heartbeat["op"], 3);
        assert_eq!(hello_heartbeat["d"]["seq_ack"], -1);
        assert!(heartbeat.tick(now + Duration::from_millis(10)).is_err());
        heartbeat.acknowledge();
        heartbeat.record_sequence(Some(12));
        let next = heartbeat.tick(now + Duration::from_millis(10)).unwrap().unwrap();
        assert_eq!(next["d"]["seq_ack"], 12);
    }
    #[test]
    fn heartbeat_uses_voice_gateway_sequence_field() {
        assert_eq!(voice_gateway_sequence(&json!({"seq": 12})), Some(12));
        assert_eq!(voice_gateway_sequence(&json!({"s": 13})), Some(13));
    }


    #[test]
    fn keyframe_request_is_a_well_formed_rtcp_compound() {
        let packet = keyframe_request(7, 9);
        let mut types = Vec::new();
        let mut rest = &packet[..];
        while !rest.is_empty() {
            types.push(rest[1]);
            rest = &rest[(usize::from(u16::from_be_bytes([rest[2], rest[3]])) + 1) * 4..];
        }
        assert_eq!(types, [201, 202, 206]);
        assert!(packet.ends_with(&[0, 0, 0, 7, 0, 0, 0, 9]));
    }

    #[test]
    fn access_unit_keeps_parameter_sets_ahead_of_a_fragmented_idr() {
        let mut frame = Vec::new();
        // STAP-A carrying SPS and PPS, then an IDR split into two FU-A fragments.
        append_h264_payload(&mut frame, &[24, 0, 2, 0x67, 1, 0, 2, 0x68, 2]);
        append_h264_payload(&mut frame, &[0x7c, 0x85, 3]);
        append_h264_payload(&mut frame, &[0x7c, 0x45, 4]);
        assert_eq!(frame, [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 3, 4]);
    }

    #[test]
    fn stream_key_uses_parent_voice_channel_not_rtc_channel_id() {
        let parent = VoiceConnectionInfo {
            guild_id: Some("guild".into()), channel_id: "voice".into(), server_id: "guild".into(),
            session_id: "session".into(), token: "token".into(), endpoint: "voice.example".into(), user_id: "owner".into(),
        };
        assert!(stream_key_matches_parent("guild:guild:voice:owner", &parent));
        assert!(!stream_key_matches_parent("guild:guild:other:owner", &parent));
        assert!(!stream_key_matches_parent("guild:other-guild:voice:owner", &parent));
    }
    #[test]
    fn local_rtp_payload_preserves_media_metadata() {
        let packet = local_rtp(103, 7, 90_000, 123, &[0x65, 1], true).unwrap();
        assert_eq!(packet[1], 0xe7);
        assert_eq!(&packet[2..4], &7u16.to_be_bytes());
        assert_eq!(&packet[4..8], &90_000u32.to_be_bytes());
        assert_eq!(&packet[8..12], &123u32.to_be_bytes());
        assert_eq!(&packet[12..], &[0x65, 1]);
    }
}
