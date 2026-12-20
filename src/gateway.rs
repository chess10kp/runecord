//! Gateway connection: hello, heartbeat, identify/resume, dispatch, reconnect with backoff.

use crate::model::Message;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio_tungstenite::tungstenite::Message as Ws;

pub const DEFAULT_URL: &str = "wss://gateway.discord.gg/?v=9&encoding=json";

#[derive(Debug, Clone, PartialEq)]
pub enum GatewayEvent {
    Connected,
    Disconnected(String),
    MessageCreate(Message),
    /// The token was rejected (close 4004).
    AuthFailed,
}

/// Resume state kept across reconnects.
#[derive(Default, Debug)]
struct Session {
    id: Option<String>,
    resume_url: Option<String>,
    seq: Option<u64>,
}

enum Exit {
    /// Reconnect and try to resume.
    Resume(String),
    /// Reconnect with a fresh identify.
    Fresh(String),
    AuthFailed,
}

pub async fn run(token: String, url: String, events: UnboundedSender<GatewayEvent>) {
    let mut session = Session::default();
    let mut backoff = Duration::from_secs(1);
    loop {
        let target = session.resume_url.clone().unwrap_or_else(|| url.clone());
        match connect_once(&token, &target, &mut session, &events, &mut backoff).await {
            Exit::AuthFailed => {
                let _ = events.send(GatewayEvent::AuthFailed);
                return;
            }
            Exit::Fresh(why) => {
                session = Session::default();
                let _ = events.send(GatewayEvent::Disconnected(why));
            }
            Exit::Resume(why) => {
                let _ = events.send(GatewayEvent::Disconnected(why));
            }
        }
        if events.is_closed() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

fn identify(token: &str) -> Value {
    json!({
        "op": 2,
        "d": {
            "token": token,
            "capabilities": 0,
            "properties": { "os": "Linux", "browser": "Chrome", "device": "" },
            "presence": { "status": "online", "since": 0, "activities": [], "afk": false },
            "compress": false,
        }
    })
}

async fn connect_once(
    token: &str,
    url: &str,
    session: &mut Session,
    events: &UnboundedSender<GatewayEvent>,
    backoff: &mut Duration,
) -> Exit {
    let (mut ws, _) = match tokio_tungstenite::connect_async(url).await {
        Ok(ok) => ok,
        Err(e) => return Exit::Resume(format!("connect failed: {e}")),
    };
    let mut interval: Option<tokio::time::Interval> = None;
    let mut acked = true;

    loop {
        let tick = async {
            match interval.as_mut() {
                Some(i) => {
                    i.tick().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            _ = tick => {
                if !acked {
                    // Zombie connection: no ack since the last heartbeat.
                    return Exit::Resume("heartbeat not acknowledged".into());
                }
                acked = false;
                let hb = json!({ "op": 1, "d": session.seq });
                if ws.send(Ws::text(hb.to_string())).await.is_err() {
                    return Exit::Resume("send failed".into());
                }
            }
            frame = ws.next() => {
                let text = match frame {
                    Some(Ok(Ws::Text(t))) => t,
                    Some(Ok(Ws::Close(c))) => {
                        let code = c.as_ref().map(|c| u16::from(c.code)).unwrap_or(0);
                        return match code {
                            4004 => Exit::AuthFailed,
                            4007 | 4009 => Exit::Fresh(format!("closed {code}")),
                            _ => Exit::Resume(format!("closed {code}")),
                        };
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Exit::Resume(format!("read error: {e}")),
                    None => return Exit::Resume("stream ended".into()),
                };
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                if let Some(s) = v["s"].as_u64() {
                    session.seq = Some(s);
                }
                match v["op"].as_u64() {
                    Some(10) => {
                        let ms = v["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250).max(1);
                        let mut i = tokio::time::interval_at(
                            tokio::time::Instant::now() + Duration::from_millis(ms),
                            Duration::from_millis(ms),
                        );
                        i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        interval = Some(i);
                        let first = match (&session.id, session.seq) {
                            (Some(id), Some(seq)) => json!({
                                "op": 6,
                                "d": { "token": token, "session_id": id, "seq": seq }
                            }),
                            _ => identify(token),
                        };
                        if ws.send(Ws::text(first.to_string())).await.is_err() {
                            return Exit::Resume("send failed".into());
                        }
                    }
                    Some(11) => acked = true,
                    Some(1) => {
                        let hb = json!({ "op": 1, "d": session.seq });
                        let _ = ws.send(Ws::text(hb.to_string())).await;
                    }
                    Some(7) => return Exit::Resume("server asked to reconnect".into()),
                    Some(9) => {
                        let resumable = v["d"].as_bool().unwrap_or(false);
                        return if resumable {
                            Exit::Resume("invalid session (resumable)".into())
                        } else {
                            Exit::Fresh("invalid session".into())
                        };
                    }
                    Some(0) => match v["t"].as_str() {
                        Some("READY") => {
                            session.id = v["d"]["session_id"].as_str().map(str::to_owned);
                            session.resume_url = v["d"]["resume_gateway_url"]
                                .as_str()
                                .map(|u| format!("{u}/?v=9&encoding=json"));
                            *backoff = Duration::from_secs(1);
                            let _ = events.send(GatewayEvent::Connected);
                        }
                        Some("RESUMED") => {
                            *backoff = Duration::from_secs(1);
                            let _ = events.send(GatewayEvent::Connected);
                        }
                        Some("MESSAGE_CREATE") => {
                            if let Ok(m) = serde_json::from_value::<Message>(v["d"].clone()) {
                                let _ = events.send(GatewayEvent::MessageCreate(m));
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }
}
