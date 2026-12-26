//! The per-channel voice gateway websocket: identify, UDP discovery, session keys, DAVE
//! negotiation, heartbeats and reconnects. Audio itself runs in [`super::audio`].

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{Sink, SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::{
    VoiceConnectionInfo,
    audio::{self, AudioEvent, CallVideo, VoiceAudioControl},
    dave::{DaveOutbound, VoiceDave},
    rtp::VoiceRtpCrypto,
};

const HEARTBEAT_FALLBACK_MS: u64 = 15_000;
const DISCOVERY_PACKET_LEN: usize = 74;
const SUPPORTED_MODES: [&str; 2] = ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"];
const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Progress of the media connection for the requested voice channel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VoiceStatus {
    Connecting,
    /// Session keys received: media can flow.
    Connected,
    /// The voice server or an audio device failed; another attempt follows.
    Retrying(String),
    /// Discord refused the connection; only rejoining can help.
    Failed(String),
    /// Our camera can't be used; the call goes on.
    CameraFailed(String),
    /// This person (which may be us) started or stopped talking.
    Speaking(String, bool),
}

pub(crate) type StatusSink = Arc<dyn Fn(VoiceStatus) + Send + Sync>;

/// Media diagnostics, printed when `RUNECORD_DEBUG` is set.
pub(crate) fn log(message: std::fmt::Arguments<'_>) {
    if std::env::var_os("RUNECORD_DEBUG").is_some() {
        eprintln!("voice: {message}");
    }
}

/// How one voice websocket ended.
#[derive(Debug, Eq, PartialEq)]
enum Exit {
    Cancelled,
    /// The socket dropped after identifying; resume that session.
    Resume(String, u64),
    /// Identify again after a pause.
    Retry(String),
    /// Reconnecting with these credentials cannot help.
    Fatal(String),
}

pub(crate) async fn run(
    info: VoiceConnectionInfo,
    mut cancel: watch::Receiver<bool>,
    control: watch::Receiver<VoiceAudioControl>,
    status: StatusSink,
) {
    let (Ok(user_id), Ok(channel_id)) = (info.user_id.parse(), info.channel_id.parse()) else {
        status(VoiceStatus::Failed("invalid user or channel id".into()));
        return;
    };
    status(VoiceStatus::Connecting);
    let mut connection = Connection::new(info, VoiceDave::new(user_id, channel_id), control, status);
    let mut resume = None;
    let mut backoff = MIN_BACKOFF;
    while !*cancel.borrow() {
        let exit = connection.serve(resume.take(), &mut cancel).await;
        if std::mem::take(&mut connection.established) {
            backoff = MIN_BACKOFF;
        }
        match exit {
            Exit::Cancelled => break,
            Exit::Resume(session, seq) => {
                (connection.status)(VoiceStatus::Retrying("lost the voice server, resuming".into()));
                resume = Some((session, seq));
            }
            Exit::Retry(why) => (connection.status)(VoiceStatus::Retrying(why)),
            Exit::Fatal(why) => {
                (connection.status)(VoiceStatus::Failed(why));
                break;
            }
        }
        tokio::select! {
            _ = cancel.changed() => break,
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
    connection.stop_audio().await;
}

/// The UDP side of a session, between Ready and Session Description.
struct Transport {
    socket: UdpSocket,
    ssrc: u32,
    mode: &'static str,
    /// SSRCs for our camera and its retransmissions.
    video: Option<(u32, u32)>,
}

/// State that outlives individual websockets so a resume keeps audio running.
struct Connection {
    info: VoiceConnectionInfo,
    dave: Arc<Mutex<VoiceDave>>,
    control: watch::Receiver<VoiceAudioControl>,
    status: StatusSink,
    /// Tests stop after the handshake instead of opening audio devices.
    open_audio: bool,
    /// Set once session keys arrive; resets the reconnect backoff.
    established: bool,
    audio: Option<(watch::Sender<bool>, JoinHandle<()>)>,
    ssrc: u32,
    video: Option<(u32, u32)>,
    /// Whose camera each video SSRC is.
    cameras: Arc<Mutex<HashMap<u32, u64>>>,
    audio_events: (mpsc::UnboundedSender<AudioEvent>, mpsc::UnboundedReceiver<AudioEvent>),
}

impl Connection {
    fn new(
        info: VoiceConnectionInfo,
        dave: VoiceDave,
        control: watch::Receiver<VoiceAudioControl>,
        status: StatusSink,
    ) -> Self {
        Self {
            info,
            dave: Arc::new(Mutex::new(dave)),
            control,
            status,
            open_audio: true,
            established: false,
            audio: None,
            ssrc: 0,
            video: None,
            cameras: Arc::default(),
            audio_events: mpsc::unbounded_channel(),
        }
    }

    async fn serve(
        &mut self,
        resume: Option<(String, u64)>,
        cancel: &mut watch::Receiver<bool>,
    ) -> Exit {
        self.websocket(resume, cancel).await.unwrap_or_else(Exit::Retry)
    }

    async fn websocket(
        &mut self,
        resume: Option<(String, u64)>,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<Exit, String> {
        let endpoint = self.info.endpoint.trim().trim_end_matches('/');
        if endpoint.is_empty() {
            return Err("voice endpoint is empty".into());
        }
        let url = voice_gateway_url(endpoint);
        let (ws, _) = tokio::select! {
            _ = cancel.changed() => return Ok(Exit::Cancelled),
            result = connect_async(url) => result.map_err(|e| format!("voice websocket failed: {e}"))?,
        };
        let (mut writer, mut reader) = ws.split();
        let info = &self.info;
        let (mut session_id, mut seq, hello) = match resume {
            Some((id, seq)) => {
                let hello = json!({"op":7,"d":{"server_id":info.server_id,"channel_id":info.channel_id,"session_id":id,"token":info.token,"seq_ack":seq}});
                (Some(id), seq, hello)
            }
            None => {
                let hello = json!({"op":0,"d":{"server_id":info.server_id,"channel_id":info.channel_id,"user_id":info.user_id,"session_id":info.session_id,"token":info.token,"video":true,"streams":[{"type":"video","rid":"100","quality":100}],"max_dave_protocol_version":davey::DAVE_PROTOCOL_VERSION}});
                (None, 0, hello)
            }
        };
        send_json(&mut writer, hello).await?;
        let mut heartbeat_every = Duration::from_millis(HEARTBEAT_FALLBACK_MS);
        let mut next_heartbeat = tokio::time::Instant::now() + heartbeat_every;
        let mut heartbeat_acked = true;
        let mut transport: Option<Transport> = None;
        loop {
            tokio::select! {
                _ = cancel.changed() => return Ok(Exit::Cancelled),
                Some(event) = self.audio_events.1.recv() => match event {
                    AudioEvent::Failed(error) => return Err(error),
                    AudioEvent::Heard(user, on) => (self.status)(VoiceStatus::Speaking(user.to_string(), on)),
                    AudioEvent::Sending(on) => {
                        (self.status)(VoiceStatus::Speaking(self.info.user_id.clone(), on));
                        send_json(&mut writer, speaking(self.ssrc, on)).await?;
                    }
                    AudioEvent::Camera(on) => send_json(&mut writer, own_video(self.ssrc, self.video.filter(|_| on))).await?,
                    AudioEvent::CameraFailed(why) => (self.status)(VoiceStatus::CameraFailed(why)),
                },
                _ = tokio::time::sleep_until(next_heartbeat) => {
                    if !heartbeat_acked {
                        return Err("voice heartbeat was not acknowledged".into());
                    }
                    heartbeat_acked = false;
                    next_heartbeat = tokio::time::Instant::now() + heartbeat_every;
                    send_json(&mut writer, json!({"op":3,"d":{"t":chrono::Utc::now().timestamp_millis(),"seq_ack":seq}})).await?;
                }
                frame = reader.next() => {
                    let text = match frame {
                        Some(Ok(Message::Text(text))) => text,
                        Some(Ok(Message::Binary(bytes))) => {
                            if bytes.len() < 3 {
                                continue;
                            }
                            seq = u64::from(u16::from_be_bytes([bytes[0], bytes[1]]));
                            log(format_args!("dave opcode {} ({} bytes)", bytes[2], bytes.len() - 3));
                            let outbound = self.dave.lock().map_err(|_| "DAVE state poisoned")?.handle_binary(bytes[2], &bytes[3..])?;
                            send_dave(&mut writer, outbound).await?;
                            continue;
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let (code, reason) = frame.map_or((1005, String::new()), |f| (u16::from(f.code), f.reason.to_string()));
                            let why = format!("voice server closed the connection ({code} {reason})");
                            log(format_args!("{why}"));
                            if close_is_fatal(code) {
                                return Ok(Exit::Fatal(why));
                            }
                            // Session gone or timed out: resuming it cannot work.
                            if matches!(code, 4006 | 4009) {
                                return Ok(Exit::Retry(why));
                            }
                            break;
                        }
                        Some(Ok(_)) => continue,
                        Some(Err(error)) => {
                            log(format_args!("websocket error: {error}"));
                            break;
                        }
                        None => break,
                    };
                    let Ok(value) = serde_json::from_str::<Value>(&text) else { continue; };
                    if let Some(s) = voice_gateway_sequence(&value) {
                        seq = s;
                    }
                    // Voice payloads carry only `op` and `d`: there is no event name to match.
                    let Some(opcode) = value["op"].as_u64() else { continue; };
                    // Who is in the call and how its E2EE group changes. Never op 4: it holds the key.
                    if matches!(opcode, 5 | 11 | 13 | 21..=24) {
                        log(format_args!("gateway op {opcode}: {}", value["d"]));
                    }
                    let outbound = self.dave.lock().map_err(|_| "DAVE state poisoned")?.handle_json(opcode, &value)?;
                    send_dave(&mut writer, outbound).await?;
                    let data = &value["d"];
                    match opcode {
                        2 => {
                            let (opened, select_protocol) = tokio::select! {
                                _ = cancel.changed() => return Ok(Exit::Cancelled),
                                result = open_transport(data) => result?,
                            };
                            log(format_args!("ready: ssrc={} mode={}", opened.ssrc, opened.mode));
                            send_json(&mut writer, select_protocol).await?;
                            // Needed once before any video can come.
                            send_json(&mut writer, own_video(opened.ssrc, None)).await?;
                            send_json(&mut writer, json!({"op":15,"d":{"any":100}})).await?;
                            session_id = Some(self.info.session_id.clone());
                            transport = Some(opened);
                        }
                        4 => {
                            let Some(Transport { socket, ssrc, mode, video }) = transport.take() else {
                                // Discord may repeat the description of the transport in use.
                                if self.audio.is_some() {
                                    continue;
                                }
                                return Err("voice session description arrived before ready".into());
                            };
                            let crypto = session_crypto(data, mode)?;
                            let dave_version = data["dave_protocol_version"].as_u64().filter(|version| *version > 0);
                            self.dave.lock().map_err(|_| "DAVE state poisoned")?.reinit(dave_version)?;
                            log(format_args!("session description accepted, dave={}", dave_version.unwrap_or(0)));
                            if self.open_audio {
                                // Tells the others whose audio this will be.
                                send_json(&mut writer, speaking(ssrc, false)).await?;
                                self.video = video;
                                self.start_audio(socket, ssrc, crypto);
                            }
                            self.established = true;
                            (self.status)(VoiceStatus::Connected);
                        }
                        6 => heartbeat_acked = true,
                        12 => note_camera(&self.cameras, data),
                        13 => note_camera(&self.cameras, &json!({"user_id": data["user_id"]})),
                        8 => {
                            heartbeat_every = Duration::from_millis(data["heartbeat_interval"].as_u64().unwrap_or(HEARTBEAT_FALLBACK_MS).max(1));
                            next_heartbeat = tokio::time::Instant::now() + heartbeat_every;
                        }
                        9 => (self.status)(VoiceStatus::Connected),
                        _ => {}
                    }
                }
            }
        }
        Ok(match session_id {
            Some(id) => Exit::Resume(id, seq),
            None => Exit::Retry("voice server closed the connection before it was ready".into()),
        })
    }

    fn start_audio(&mut self, socket: UdpSocket, ssrc: u32, crypto: VoiceRtpCrypto) {
        let (cancel, cancel_rx) = watch::channel(false);
        let control = self.control.clone();
        let dave = Arc::clone(&self.dave);
        let video = CallVideo { ssrc: self.video.map(|v| v.0), cameras: Arc::clone(&self.cameras), me: self.info.user_id.clone() };
        self.ssrc = ssrc;
        let events = self.audio_events.0.clone();
        let task = tokio::spawn(async move {
            if let Err(error) = audio::run(socket, ssrc, crypto, dave, control, cancel_rx, events.clone(), video).await {
                log(format_args!("audio stopped: {error}"));
                let _ = events.send(AudioEvent::Failed(error));
            }
        });
        if let Some((previous_cancel, previous)) = self.audio.replace((cancel, task)) {
            let _ = previous_cancel.send(true);
            previous.abort();
        }
    }

    async fn stop_audio(&mut self) {
        if let Some((cancel, task)) = self.audio.take() {
            let _ = cancel.send(true);
            task.abort();
            let _ = task.await;
        }
    }
}

/// Tells the others about our camera, or that there is none.
fn own_video(audio_ssrc: u32, video: Option<(u32, u32)>) -> Value {
    match video {
        Some((video, rtx)) => super::broadcast::broadcast_video_state(audio_ssrc, video, rtx, super::capture::CAMERA),
        None => json!({"op":12,"d":{"audio_ssrc":audio_ssrc,"video_ssrc":0,"rtx_ssrc":0,"streams":[]}}),
    }
}

/// Remembers the best picture someone sends, if any.
fn note_camera(cameras: &Mutex<HashMap<u32, u64>>, data: &Value) {
    let Some(user) = data["user_id"].as_str().and_then(|id| id.parse::<u64>().ok()) else { return };
    let ssrc = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n != 0);
    let active = data["streams"].as_array().into_iter().flatten().filter(|s| s["active"] != false);
    let best = active.max_by_key(|s| s["quality"].as_u64().unwrap_or(0)).and_then(|s| ssrc(&s["ssrc"])).or_else(|| ssrc(&data["video_ssrc"]));
    if let Ok(mut cameras) = cameras.lock() {
        cameras.retain(|_, owner| *owner != user);
        cameras.extend(best.map(|ssrc| (ssrc, user)));
    }
}

fn speaking(ssrc: u32, on: bool) -> Value {
    json!({"op":5,"d":{"speaking":u8::from(on),"delay":0,"ssrc":ssrc}})
}

/// Opens the media socket named by Ready, learns our public address and builds Select Protocol.
async fn open_transport(ready: &Value) -> Result<(Transport, Value), String> {
    let ssrc = ready["ssrc"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("READY missing SSRC")?;
    let ip = ready["ip"].as_str().ok_or("READY missing UDP IP")?;
    let port = ready["port"].as_u64().and_then(|n| u16::try_from(n).ok()).ok_or("READY missing UDP port")?;
    let modes = ready["modes"].as_array().ok_or("READY missing encryption modes")?;
    let mode = SUPPORTED_MODES
        .into_iter()
        .find(|mode| modes.iter().any(|offered| offered.as_str() == Some(mode)))
        .ok_or("voice server offered no supported RTP encryption mode")?;
    let ip = ip.parse().map_err(|e| format!("invalid voice UDP address: {e}"))?;
    let address = SocketAddr::new(ip, port);
    let local = if address.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(local).await.map_err(|e| e.to_string())?;
    socket.connect(address).await.map_err(|e| e.to_string())?;
    let mut request = [0u8; DISCOVERY_PACKET_LEN];
    request[..2].copy_from_slice(&1u16.to_be_bytes());
    request[2..4].copy_from_slice(&70u16.to_be_bytes());
    request[4..8].copy_from_slice(&ssrc.to_be_bytes());
    socket.send(&request).await.map_err(|e| e.to_string())?;
    let mut response = [0u8; 512];
    let len = tokio::time::timeout(Duration::from_secs(5), socket.recv(&mut response))
        .await
        .map_err(|_| "UDP discovery timed out")?
        .map_err(|e| e.to_string())?;
    let (address, port) = parse_discovery(&response[..len], ssrc)?;
    let select = json!({"op":1,"d":{"protocol":"udp","data":{"address":address,"port":port,"mode":mode},"codecs":[
        {"name":"opus","type":"audio","priority":1000,"payload_type":120},
        {"name":"H264","type":"video","priority":1000,"payload_type":103,"rtx_payload_type":104,"encode":true,"decode":true}
    ]}});
    let video = super::broadcast::parse_video_ssrcs(&json!({"d": ready})).ok();
    Ok((Transport { socket, ssrc, mode, video }, select))
}

fn session_crypto(data: &Value, offered: &str) -> Result<VoiceRtpCrypto, String> {
    if data["mode"].as_str() != Some(offered) {
        return Err("voice session selected an unoffered RTP mode".into());
    }
    if let Some(codec) = data["audio_codec"].as_str()
        && codec != "opus"
    {
        return Err(format!("unsupported voice audio codec: {codec}"));
    }
    let key = data["secret_key"]
        .as_array()
        .ok_or("session description missing key")?
        .iter()
        .map(|byte| byte.as_u64().and_then(|n| u8::try_from(n).ok()))
        .collect::<Option<Vec<u8>>>()
        .ok_or("invalid voice key byte")?;
    VoiceRtpCrypto::new(offered, &key)
}

/// Voice close codes that a new attempt with the same credentials would only repeat: protocol
/// errors, bad authentication, kicked or moved, unsupported encryption, rate limited, call over.
fn close_is_fatal(code: u16) -> bool {
    matches!(code, 4001..=4005 | 4011 | 4012 | 4014 | 4016 | 4017 | 4020..=4022)
}

async fn send_json<S>(writer: &mut S, value: Value) -> Result<(), String>
where
    S: Sink<Message> + Unpin,
    S::Error: std::fmt::Display,
{
    writer
        .send(Message::Text(value.to_string().into()))
        .await
        .map_err(|error| format!("voice websocket send failed: {error}"))
}

async fn send_dave<S>(writer: &mut S, messages: Vec<DaveOutbound>) -> Result<(), String>
where
    S: Sink<Message> + Unpin,
    S::Error: std::fmt::Display,
{
    for message in messages {
        match message {
            DaveOutbound::Text(value) => send_json(writer, value).await?,
            DaveOutbound::Binary { opcode, payload } => {
                log(format_args!("sending dave opcode {opcode} ({} bytes)", payload.len()));
                let mut frame = Vec::with_capacity(payload.len() + 1);
                frame.push(opcode);
                frame.extend_from_slice(&payload);
                writer
                    .send(Message::Binary(frame.into()))
                    .await
                    .map_err(|error| format!("voice DAVE send failed: {error}"))?;
            }
        }
    }
    Ok(())
}

fn voice_gateway_sequence(value: &Value) -> Option<u64> {
    value.get("seq").or_else(|| value.get("s")).and_then(Value::as_u64)
}

fn voice_gateway_url(endpoint: &str) -> String {
    if endpoint.starts_with("wss://") || endpoint.starts_with("ws://") {
        format!("{endpoint}/?v=9")
    } else {
        format!("wss://{endpoint}/?v=9")
    }
}

fn parse_discovery(packet: &[u8], ssrc: u32) -> Result<(String, u16), String> {
    if packet.len() < DISCOVERY_PACKET_LEN
        || u16::from_be_bytes([packet[0], packet[1]]) != 2
        || u16::from_be_bytes([packet[2], packet[3]]) != 70
        || u32::from_be_bytes(packet[4..8].try_into().unwrap()) != ssrc
    {
        return Err("invalid UDP discovery response".into());
    }
    let end = packet[8..72].iter().position(|b| *b == 0).map_or(72, |n| 8 + n);
    let ip = std::str::from_utf8(&packet[8..end]).map_err(|e| e.to_string())?.to_owned();
    if ip.is_empty() {
        return Err("UDP discovery returned an empty IP".into());
    }
    Ok((ip, u16::from_be_bytes([packet[72], packet[73]])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{
        WebSocketStream, accept_async,
        tungstenite::protocol::{CloseFrame, frame::coding::CloseCode},
    };

    type Server = WebSocketStream<tokio::net::TcpStream>;

    async fn accept(listener: TcpListener) -> (Server, Value) {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(tcp).await.unwrap();
        let first = ws.next().await.unwrap().unwrap().into_text().unwrap();
        (ws, serde_json::from_str(&first).unwrap())
    }

    /// Server messages in the documented shape: `op` and `d`, no event name.
    async fn say(ws: &mut Server, value: Value) {
        ws.send(Message::Text(value.to_string().into())).await.unwrap();
    }

    fn connection(
        endpoint: String,
    ) -> (Connection, Arc<Mutex<Vec<VoiceStatus>>>, watch::Sender<VoiceAudioControl>) {
        let info = VoiceConnectionInfo {
            guild_id: Some("guild".into()),
            channel_id: "2".into(),
            server_id: "guild".into(),
            session_id: "main-session".into(),
            token: "voice-token".into(),
            endpoint,
            user_id: "1".into(),
        };
        let (control_tx, control_rx) = watch::channel(VoiceAudioControl::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        let status: StatusSink = Arc::new(move |status| record.lock().unwrap().push(status));
        let mut connection = Connection::new(info, VoiceDave::new(1, 2), control_rx, status);
        connection.open_audio = false;
        (connection, seen, control_tx)
    }

    #[test]
    fn cameras_are_known_by_the_best_picture_sent() {
        let cameras = Mutex::default();
        note_camera(&cameras, &json!({"user_id": "7", "video_ssrc": 10, "streams": [
            {"ssrc": 10, "quality": 50, "active": true}, {"ssrc": 12, "quality": 100, "active": true}, {"ssrc": 14, "quality": 200, "active": false}]}));
        note_camera(&cameras, &json!({"user_id": "8", "video_ssrc": 20}));
        assert_eq!(*cameras.lock().unwrap(), HashMap::from([(12, 7), (20, 8)]));
        note_camera(&cameras, &json!({"user_id": "7", "video_ssrc": 0, "streams": []}));
        assert_eq!(*cameras.lock().unwrap(), HashMap::from([(20, 8)]));
        assert_eq!(own_video(1, Some((2, 3)))["d"]["video_ssrc"], 2);
        assert_eq!(own_video(1, None)["d"]["streams"], json!([]));
    }

    #[tokio::test]
    async fn documented_payloads_complete_the_voice_handshake() {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let udp_addr = udp.local_addr().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut ws, identify) = accept(listener).await;
            assert_eq!(identify["op"], 0);
            assert_eq!(identify["d"]["user_id"], "1");
            say(&mut ws, json!({"op":8,"d":{"heartbeat_interval":60_000}})).await;
            say(&mut ws, json!({"op":2,"d":{"ssrc":1234,"ip":"127.0.0.1","port":udp_addr.port(),"modes":["aead_aes256_gcm_rtpsize"]}})).await;
            let mut discovery = [0u8; DISCOVERY_PACKET_LEN];
            let (len, peer) = udp.recv_from(&mut discovery).await.unwrap();
            assert_eq!(len, DISCOVERY_PACKET_LEN);
            assert_eq!(&discovery[..2], &1u16.to_be_bytes());
            let mut response = [0u8; DISCOVERY_PACKET_LEN];
            response[..2].copy_from_slice(&2u16.to_be_bytes());
            response[2..4].copy_from_slice(&70u16.to_be_bytes());
            response[4..8].copy_from_slice(&1234u32.to_be_bytes());
            response[8..17].copy_from_slice(b"127.0.0.1");
            response[72..74].copy_from_slice(&udp_addr.port().to_be_bytes());
            udp.send_to(&response, peer).await.unwrap();
            let select = ws.next().await.unwrap().unwrap().into_text().unwrap();
            let select: Value = serde_json::from_str(&select).unwrap();
            assert_eq!(select["op"], 1);
            assert_eq!(select["d"]["data"]["mode"], "aead_aes256_gcm_rtpsize");
            assert_eq!(select["d"]["data"]["address"], "127.0.0.1");
            say(&mut ws, json!({"op":4,"seq":7,"d":{"mode":"aead_aes256_gcm_rtpsize","secret_key":[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1],"dave_protocol_version":1}})).await;
            ws.close(None).await.unwrap();
        });
        let (mut connection, seen, _control) = connection(gateway);
        let (_cancel_tx, mut cancel) = watch::channel(false);
        let exit = connection.serve(None, &mut cancel).await;
        assert_eq!(exit, Exit::Resume("main-session".into(), 7));
        assert_eq!(*seen.lock().unwrap(), [VoiceStatus::Connected]);
        server.await.unwrap();
    }

    #[test]
    fn voice_gateway_sequence_reads_voice_gateway_seq_and_falls_back_to_s() {
        assert_eq!(voice_gateway_sequence(&json!({"seq": 19})), Some(19));
        assert_eq!(voice_gateway_sequence(&json!({"s": 20})), Some(20));
    }

    #[tokio::test]
    async fn reconnect_resumes_with_last_voice_sequence() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut ws, resume) = accept(listener).await;
            assert_eq!(resume["op"], 7);
            assert_eq!(resume["d"]["session_id"], "voice-session");
            assert_eq!(resume["d"]["seq_ack"], 19);
            ws.close(None).await.unwrap();
        });
        let (mut connection, _, _control) = connection(gateway);
        let (_cancel_tx, mut cancel) = watch::channel(false);
        let exit = connection.serve(Some(("voice-session".into(), 19)), &mut cancel).await;
        assert_eq!(exit, Exit::Resume("voice-session".into(), 19));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn refused_connections_stop_instead_of_retrying() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut ws, _) = accept(listener).await;
            let frame = CloseFrame { code: CloseCode::from(4017), reason: "E2EE required".into() };
            ws.close(Some(frame)).await.unwrap();
        });
        let (mut connection, _, _control) = connection(gateway);
        let (_cancel_tx, mut cancel) = watch::channel(false);
        let exit = connection.serve(None, &mut cancel).await;
        assert!(matches!(&exit, Exit::Fatal(why) if why.contains("4017 E2EE required")), "{exit:?}");
        server.await.unwrap();
    }
}
