//! Linux screen-share capture, H.264 encoding and encrypted stream RTP sending.
use std::{net::SocketAddr, sync::Arc, time::Duration};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::UdpSocket, sync::{Mutex, mpsc}, task::JoinHandle, time::{timeout, sleep}};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::{VoiceConnectionInfo, capture::{CaptureSession, Quality}, dave::{DaveOutbound, VoiceDave}, rtp::VoiceRtpCrypto};

const MODES: [&str; 2] = ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"];
const UDP_DISCOVERY_LEN: usize = 74;
const VIDEO_PT: u8 = 103;
const VIDEO_RTX_PT: u8 = 104;
const VIDEO_RID: &str = "100";
const MAX_VIDEO_PAYLOAD: usize = 1100;

struct AbortTask<T>(Option<JoinHandle<T>>);
impl<T> Drop for AbortTask<T> { fn drop(&mut self) { if let Some(task) = self.0.take() { task.abort(); } } }

pub(crate) async fn broadcast(
    parent: VoiceConnectionInfo,
    create: Value,
    server: Value,
    api: crate::api::Api,
    stream_key: String,
    preview_ready: Arc<dyn Fn(String, Arc<[u8]>) + Send + Sync>,
    quality: Quality,
    sound: bool,
) -> Result<(), String> {
    let server_id = create["rtc_server_id"].as_str().ok_or("broadcast create missing RTC server id")?;
    let channel_id = create["rtc_channel_id"].as_str().ok_or("broadcast create missing RTC channel id")?;
    let endpoint = server["endpoint"].as_str().ok_or("broadcast server update missing endpoint")?;
    let token = server["token"].as_str().ok_or("broadcast server update missing token")?;
    let owner_id = parent.user_id.parse().map_err(|_| "invalid current user id")?;
    let rtc_server_id = server_id.parse().map_err(|_| "invalid RTC server id")?;
    let dave = std::sync::Arc::new(Mutex::new(VoiceDave::for_stream(owner_id, rtc_server_id)?));
    if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("screen-share: waiting for screen selection"); }
    let mut capture = CaptureSession::start(quality).await?;
    if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("screen-share: portal capture started"); }
    let preview_path = capture.preview_file();
    let preview_api = api.clone();
    let preview_key = stream_key.clone();
    let preview = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        loop {
            let path = preview_path.clone();
            let bytes = tokio::task::spawn_blocking(move || std::fs::read(path)).await;
            match bytes {
                Ok(Ok(bytes)) if bytes.ends_with(&[0xff, 0xd9]) => {
                    let bytes: Arc<[u8]> = bytes.into();
                    preview_ready(preview_key.clone(), bytes.clone());
                    let data_uri = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes.as_ref()));
                    if let Err(error) = preview_api.upload_stream_preview(&preview_key, &data_uri).await
                        && std::env::var_os("RUNECORD_DEBUG").is_some()
                    {
                        eprintln!("screen-share preview upload failed: {error}");
                    }
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                _ => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    });
    let _preview_task = AbortTask(Some(preview));
    let (frames_tx, mut frames_rx) = mpsc::channel::<Vec<u8>>(2);
    let capture_task: JoinHandle<Result<(), String>> = tokio::spawn(async move {
        loop {
            let frame = capture.next_access_unit().await?;
            if frames_tx.try_send(frame).is_err() {
                // Low-latency screen sharing drops stale frames rather than queueing delay.
                sleep(Duration::from_millis(1)).await;
            }
        }
    });
    let mut capture_task = AbortTask(Some(capture_task));
    let (sound_tx, mut sound_rx) = mpsc::channel::<Vec<u8>>(8);
    let mut sound_task = AbortTask(sound.then(|| tokio::spawn(super::share_sound::run(sound_tx))));
    let (mut sound_sequence, mut sound_timestamp) = (0u16, 0u32);
    // Our own picture, as the others see it.
    let screen = super::picture::Screen::new(format!("stream:{stream_key}"));
    let url = super::stream::voice_gateway_url(endpoint)?;
    let (ws, _) = timeout(Duration::from_secs(10), connect_async(url)).await
        .map_err(|_| "broadcast stream gateway connect timed out")?
        .map_err(|e| format!("broadcast stream gateway connect: {e}"))?;
    if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("screen-share: broadcast gateway connected"); }
    let (mut writer, mut reader) = ws.split();
    writer.send(Message::Text(broadcast_identify(&parent, server_id, channel_id, token).to_string().into())).await.map_err(|e| e.to_string())?;

    let mut socket: Option<UdpSocket> = None;
    let mut audio_ssrc = 0u32;
    let mut video_ssrc = 0u32;
    let mut rtx_ssrc = 0u32;
    let mut mode = String::new();
    let mut crypto: Option<VoiceRtpCrypto> = None;
    let mut video_packet_logged = false;
    let mut waiting_logged = false;
    let mut sequence = 0u16;
    let mut transport_sequence = 0u16;
    let started = tokio::time::Instant::now();
    let mut heartbeat = super::stream::StreamHeartbeat::default();
    let result: Result<(), String> = async {
        loop {
            tokio::select! {
                _ = async {
                    match heartbeat.deadline() {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    let payload = heartbeat.tick(tokio::time::Instant::now())?.ok_or("broadcast heartbeat timer fired early")?;
                    writer.send(Message::Text(payload.to_string().into())).await.map_err(|e| e.to_string())?;
                }
                incoming = reader.next() => {
                    let frame = incoming.ok_or("broadcast stream gateway closed")?.map_err(|e| format!("broadcast gateway read: {e}"))?;
                    match frame {
                        Message::Text(text) => {
                            let value: Value = serde_json::from_str(&text).map_err(|e| format!("broadcast gateway JSON: {e}"))?;
                            heartbeat.record_sequence(super::stream::voice_gateway_sequence(&value));
                            let op = value["op"].as_u64().unwrap_or(u64::MAX);
                            match op {
                                8 => {
                                    let interval = value["d"]["heartbeat_interval"].as_u64().ok_or("broadcast gateway HELLO missing heartbeat interval")?;
                                    let payload = heartbeat.start(interval, tokio::time::Instant::now())?;
                                    writer.send(Message::Text(payload.to_string().into())).await.map_err(|e| e.to_string())?;
                                }
                                6 => heartbeat.acknowledge(),
                                3 => {
                                    let payload = heartbeat.requested(tokio::time::Instant::now());
                                    writer.send(Message::Text(payload.to_string().into())).await.map_err(|e| e.to_string())?;
                                }
                                2 => {
                                    audio_ssrc = u32::try_from(value["d"]["ssrc"].as_u64().ok_or("broadcast READY missing audio SSRC")?).map_err(|_| "invalid audio SSRC")?;
                                    (video_ssrc, rtx_ssrc) = parse_video_ssrcs(&value)?;
                                    let ip = value["d"]["ip"].as_str().ok_or("broadcast READY missing UDP IP")?;
                                    let port = u16::try_from(value["d"]["port"].as_u64().ok_or("broadcast READY missing UDP port")?).map_err(|_| "invalid broadcast UDP port")?;
                                    mode = choose_mode(&value["d"]["modes"])?;
                                    let remote: SocketAddr = if ip.contains(':') { format!("[{ip}]:{port}") } else { format!("{ip}:{port}") }.parse().map_err(|e| format!("invalid broadcast UDP address: {e}"))?;
                                    let udp = UdpSocket::bind(if remote.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await.map_err(|e| e.to_string())?;
                                    udp.connect(remote).await.map_err(|e| e.to_string())?;
                                    let mut request = [0u8; UDP_DISCOVERY_LEN];
                                    request[..2].copy_from_slice(&1u16.to_be_bytes());
                                    request[2..4].copy_from_slice(&70u16.to_be_bytes());
                                    request[4..8].copy_from_slice(&audio_ssrc.to_be_bytes());
                                    udp.send(&request).await.map_err(|e| e.to_string())?;
                                    let mut response = [0u8; 512];
                                    let len = timeout(Duration::from_secs(5), udp.recv(&mut response)).await.map_err(|_| "broadcast UDP discovery timed out")?.map_err(|e| e.to_string())?;
                                    let (address, local_port) = super::stream::parse_discovery(&response[..len], audio_ssrc)?;
                                    writer.send(Message::Text(broadcast_select(&address, local_port, &mode).to_string().into())).await.map_err(|e| e.to_string())?;
                                    writer.send(Message::Text(broadcast_speaking(audio_ssrc).to_string().into())).await.map_err(|e| e.to_string())?;
                                    writer.send(Message::Text(broadcast_video_state(audio_ssrc, video_ssrc, rtx_ssrc, quality).to_string().into())).await.map_err(|e| e.to_string())?;
                                    socket = Some(udp);
                                    if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("screen-share: broadcast Ready ssrc={audio_ssrc} video_ssrc={video_ssrc}"); }
                                }
                                4 => {
                                    if value["d"]["mode"].as_str() != Some(mode.as_str()) { return Err("broadcast selected an unoffered RTP mode".into()); }
                                    if value["d"]["video_codec"].as_str().is_some_and(|c| !c.eq_ignore_ascii_case("H264")) { return Err("broadcast selected a non-H264 video codec".into()); }
                                    crypto = Some(VoiceRtpCrypto::new(&mode, &parse_key(&value["d"]["secret_key"])?)?);
                                    dave.lock().await.reinit(value["d"]["dave_protocol_version"].as_u64().filter(|v| *v > 0))?;
                                    if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("screen-share: session description accepted; DAVE protocol={} RTP crypto ready", value["d"]["dave_protocol_version"]); }
                                }
                                5 | 11 | 13 | 21..=31 => {
                                    for outbound in dave.lock().await.handle_json(op, &value)? { send_dave(&mut writer, outbound).await?; }
                                }
                                _ => {}
                            }
                        }
                        // Server frames: sequence (u16), opcode, payload.
                        Message::Binary(bytes) => if let [high, low, opcode, payload @ ..] = &bytes[..] {
                            heartbeat.record_sequence(Some(i64::from(u16::from_be_bytes([*high, *low]))));
                            for outbound in dave.lock().await.handle_binary(*opcode, payload)? { send_dave(&mut writer, outbound).await?; }
                        },
                        Message::Close(frame) => return Err(frame.map_or_else(
                            || "broadcast stream gateway closed".to_owned(),
                            |f| format!("broadcast stream gateway closed ({} {})", u16::from(f.code), f.reason),
                        )),
                        _ => {}
                    }
                }
                frame = frames_rx.recv(), if crypto.is_some() && socket.is_some() => {
                    let frame = frame.ok_or("screen capture stopped unexpectedly")?;
                    screen.push(frame.clone());
                    // Nothing can be sent until a viewer joins and forms the end-to-end group.
                    let Some(encoded) = dave.lock().await.encrypt_h264(&frame)? else {
                        if !waiting_logged && std::env::var_os("RUNECORD_DEBUG").is_some() {
                            eprintln!("screen-share: capturing; waiting for a viewer");
                            waiting_logged = true;
                        }
                        continue;
                    };
                    // Wall clock: wlroots produces frames on damage, not at a fixed rate.
                    let timestamp = (started.elapsed().as_micros() * 9 / 100) as u32;
                    let payloads = super::video::packetize_h264(&encoded, MAX_VIDEO_PAYLOAD)?;
                    let crypto = crypto.as_mut().ok_or("broadcast RTP crypto disappeared")?;
                    let udp = socket.as_ref().ok_or("broadcast UDP socket disappeared")?;
                    for (index, payload) in payloads.iter().enumerate() {
                        let packet = crypto.encrypt_video(sequence, timestamp, video_ssrc, index + 1 == payloads.len(), transport_sequence, payload)?;
                        udp.send(&packet).await.map_err(|e| format!("send broadcast RTP: {e}"))?;
                        sequence = sequence.wrapping_add(1);
                        transport_sequence = transport_sequence.wrapping_add(1);
                    }
                    if !video_packet_logged {
                        if std::env::var_os("RUNECORD_DEBUG").is_some() { eprintln!("screen-share: sent video frame packets={}", payloads.len()); }
                        video_packet_logged = true;
                    }
                }
                Some(opus) = sound_rx.recv(), if crypto.is_some() && socket.is_some() => {
                    // Sound may start late or stop for a while: its clock runs on.
                    let now = (started.elapsed().as_millis() * 48) as u32;
                    if now.wrapping_sub(sound_timestamp) > 48 * 100 { sound_timestamp = now; }
                    let sealed = dave.lock().await.encrypt_opus(&opus)?;
                    if let (Some(sealed), Some(crypto), Some(udp)) = (sealed, crypto.as_mut(), socket.as_ref()) {
                        let packet = crypto.encrypt(sound_sequence, sound_timestamp, audio_ssrc, &sealed)?;
                        udp.send(&packet).await.map_err(|e| format!("send broadcast sound: {e}"))?;
                        sound_sequence = sound_sequence.wrapping_add(1);
                    }
                    sound_timestamp = sound_timestamp.wrapping_add(960);
                }
                joined = async { sound_task.0.as_mut().expect("sound task guarded").await }, if sound_task.0.is_some() => {
                    // The picture goes on without it.
                    sound_task.0 = None;
                    if let Ok(Err(error)) = joined { super::transport::log(format_args!("sharing sound stopped: {error}")); }
                }
                joined = async { capture_task.0.as_mut().expect("capture task guarded").await }, if capture_task.0.is_some() => {
                    return Err(match joined { Ok(Err(error)) => error, other => format!("screen capture task ended: {other:?}") });
                }
            }
        }
    }.await;
    result
}

fn broadcast_identify(parent: &VoiceConnectionInfo, server_id: &str, channel_id: &str, token: &str) -> Value {
    json!({"op":0,"d":{"server_id":server_id,"user_id":parent.user_id,"channel_id":channel_id,"session_id":parent.session_id,"token":token,"video":true,"streams":[{"type":"screen","rid":VIDEO_RID,"quality":100}],"max_dave_protocol_version":davey::DAVE_PROTOCOL_VERSION}})
}
fn broadcast_select(address: &str, port: u16, mode: &str) -> Value {
    json!({"op":1,"d":{"protocol":"udp","data":{"address":address,"port":port,"mode":mode},"codecs":[
        {"name":"opus","type":"audio","priority":1000,"payload_type":120,"encode":true,"decode":false},
        {"name":"H264","type":"video","priority":1000,"payload_type":VIDEO_PT,"rtx_payload_type":VIDEO_RTX_PT,"encode":true,"decode":false}
    ],"rtc_connection_id":uuid::Uuid::new_v4().to_string()}})
}
fn broadcast_speaking(audio_ssrc: u32) -> Value { json!({"op":5,"d":{"speaking":2,"delay":0,"ssrc":audio_ssrc}}) }
pub(crate) fn broadcast_video_state(audio_ssrc: u32, video_ssrc: u32, rtx_ssrc: u32, quality: Quality) -> Value {
    json!({"op":12,"d":{"audio_ssrc":audio_ssrc,"video_ssrc":video_ssrc,"rtx_ssrc":rtx_ssrc,"streams":[{"type":"video","rid":VIDEO_RID,"ssrc":video_ssrc,"rtx_ssrc":rtx_ssrc,"active":true,"quality":100,"max_bitrate":quality.kbps() * 1000,"max_framerate":quality.fps,"max_resolution":{"type":"fixed","width":quality.width(),"height":quality.height}}]}})
}
pub(crate) fn parse_video_ssrcs(value: &Value) -> Result<(u32,u32), String> {
    let streams = value["d"]["streams"].as_array().ok_or("broadcast READY missing video streams")?;
    let stream = streams.iter().find(|stream| stream["rid"].as_str() == Some(VIDEO_RID)).or_else(|| streams.first()).ok_or("broadcast READY has no video stream")?;
    let video = u32::try_from(stream["ssrc"].as_u64().ok_or("broadcast READY missing video SSRC")?).map_err(|_| "invalid video SSRC")?;
    let rtx = stream["rtx_ssrc"].as_u64().and_then(|n| u32::try_from(n).ok()).or_else(|| video.checked_add(1)).ok_or("broadcast READY missing RTX SSRC")?;
    Ok((video, rtx))
}
fn choose_mode(modes: &Value) -> Result<String,String> {
    MODES.iter().find(|mode| modes.as_array().is_some_and(|values| values.iter().any(|v| v.as_str() == Some(**mode))))
        .map(|mode| (*mode).to_owned()).ok_or_else(|| "broadcast server has no supported RTP encryption mode".into())
}
fn parse_key(value: &Value) -> Result<Vec<u8>,String> {
    let key = value.as_array().ok_or("broadcast session description missing key")?.iter()
        .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or("invalid broadcast key byte"))
        .collect::<Result<Vec<_>,_>>()?;
    if key.len() != 32 { return Err("broadcast RTP key must be 32 bytes".into()); }
    Ok(key)
}
async fn send_dave<S>(writer: &mut S, outbound: DaveOutbound) -> Result<(), String>
where S: futures_util::Sink<Message> + Unpin, S::Error: std::fmt::Display {
    let message = match outbound {
        DaveOutbound::Text(value) => Message::Text(value.to_string().into()),
        DaveOutbound::Binary { opcode, payload } => { let mut bytes = vec![opcode]; bytes.extend(payload); Message::Binary(bytes.into()) }
    };
    writer.send(message).await.map_err(|e| format!("broadcast DAVE send: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn broadcast_payloads_identify_screen_select_h264_and_advertise_ssrcs() {
        let parent = VoiceConnectionInfo { guild_id: Some("1".into()), channel_id: "2".into(), server_id: "1".into(), session_id: "session".into(), token: "token".into(), endpoint: "voice".into(), user_id: "3".into() };
        let identify = broadcast_identify(&parent, "4", "5", "stream-token");
        assert_eq!(identify["op"], 0);
        assert_eq!(identify["d"]["streams"][0]["type"], "screen");
        let select = broadcast_select("127.0.0.1", 5000, MODES[0]);
        assert_eq!(select["d"]["codecs"][1]["payload_type"], VIDEO_PT);
        assert_eq!(select["d"]["codecs"][1]["encode"], true);
        assert_eq!(broadcast_speaking(8)["d"]["speaking"], 2);
        let state = broadcast_video_state(8, 9, 10, Quality { height: 1080, fps: 60 });
        assert_eq!(state["d"]["streams"][0]["ssrc"], 9);
        assert_eq!(state["d"]["streams"][0]["max_resolution"]["width"], 1920);
        assert_eq!(state["d"]["streams"][0]["max_framerate"], 60);
    }
    #[test]
    fn ready_video_source_prefers_screen_rid_and_parses_rtx() {
        let value = json!({"d":{"streams":[{"rid":"80","ssrc":50},{"rid":"100","ssrc":60,"rtx_ssrc":61}]}});
        assert_eq!(parse_video_ssrcs(&value).unwrap(), (60, 61));
    }
}
