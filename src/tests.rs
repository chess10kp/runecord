//! End-to-end tests against a local mock of Discord's REST API and gateway.

use crate::worker::{self, Cmd, Event};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as Ws;

type Log = Arc<Mutex<Vec<String>>>;

fn msg(id: &str, channel: &str, content: &str) -> Value {
    json!({"id": id, "channel_id": channel, "content": content,
           "author": {"id": "1", "username": "ann", "global_name": "Ann"},
           "timestamp": "2026-12-20T05:59:03.000000+00:00"})
}

/// Minimal HTTP/1.1 mock. Records "METHOD path auth" per request.
async fn mock_http(log: Log) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("").to_owned();
                let mut parts = first.split(' ');
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let auth = req
                    .lines()
                    .find_map(|l| l.strip_prefix("authorization: ").or_else(|| l.strip_prefix("Authorization: ")))
                    .unwrap_or("-");
                log.lock().unwrap().push(format!("{method} {path} {auth}"));
                let (status, body) = match (method, path.split('?').next().unwrap()) {
                    ("GET", "/users/@me") if auth == "good-token" => (200, json!({"id": "1", "username": "ann", "global_name": "Ann"})),
                    ("GET", "/users/@me") => (401, json!({"message": "401: Unauthorized"})),
                    ("GET", "/users/@me/guilds") => (200, json!([{"id": "100", "name": "Rune Club"}])),
                    ("GET", "/users/@me/channels") => (200, json!([{"id": "7", "type": 1, "recipients": [{"id": "2", "username": "bob"}]}])),
                    ("GET", "/guilds/100/channels") => (200, json!([
                        {"id": "21", "type": 2, "name": "voice", "position": 0},
                        {"id": "22", "type": 0, "name": "random", "position": 2},
                        {"id": "20", "type": 0, "name": "general", "position": 1}])),
                    // Newest first, like Discord.
                    ("GET", "/channels/20/messages") => (200, json!([msg("12", "20", "second"), msg("11", "20", "first")])),
                    ("POST", "/channels/20/messages") => (200, msg("13", "20", "sent")),
                    _ => (404, json!({"message": "Unknown"})),
                };
                let body = body.to_string();
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

/// Mock gateway. Connection 1: identify, READY, a message, then drop. Connection 2: expects resume.
async fn mock_gateway(log: Log) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        for conn in 0..2 {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            ws.send(Ws::text(json!({"op": 10, "d": {"heartbeat_interval": 50}}).to_string())).await.unwrap();
            let first: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            log.lock().unwrap().push(format!("conn{conn} op{} {}", first["op"], first["d"]));
            if conn == 0 {
                let ready = json!({"op": 0, "t": "READY", "s": 1, "d": {"session_id": "sess", "resume_gateway_url": format!("ws://127.0.0.1:{port}")}});
                ws.send(Ws::text(ready.to_string())).await.unwrap();
                let m = json!({"op": 0, "t": "MESSAGE_CREATE", "s": 2, "d": msg("14", "20", "live")});
                ws.send(Ws::text(m.to_string())).await.unwrap();
                // Ack a few heartbeats, then drop the connection without a close frame.
                let mut beats = 0;
                while beats < 2 {
                    let f: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
                    if f["op"] == 1 {
                        beats += 1;
                        ws.send(Ws::text(json!({"op": 11}).to_string())).await.unwrap();
                    }
                }
                drop(ws);
            } else {
                ws.send(Ws::text(json!({"op": 0, "t": "RESUMED", "s": 3, "d": {}}).to_string())).await.unwrap();
                let m = json!({"op": 0, "t": "MESSAGE_CREATE", "s": 4, "d": msg("15", "20", "after resume")});
                ws.send(Ws::text(m.to_string())).await.unwrap();
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    });
    format!("ws://127.0.0.1:{port}/?v=9&encoding=json")
}

fn recv_until(h: &worker::Handle, mut want: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Ok(ev) = h.events.recv_timeout(Duration::from_millis(200)) {
            let done = want(&ev);
            seen.push(ev);
            if done {
                return seen;
            }
        }
    }
    panic!("timed out; saw {seen:#?}");
}

fn setup() -> (worker::Handle, Log, Log) {
    let http_log: Log = Default::default();
    let gw_log: Log = Default::default();
    let (base, gw) = std::thread::scope(|_| {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let out = rt.block_on(async { (mock_http(http_log.clone()).await, mock_gateway(gw_log.clone()).await) });
        // Keep the mock servers alive for the whole test process.
        std::mem::forget(rt);
        out
    });
    (worker::start(Arc::new(|| {}), base, gw), http_log, gw_log)
}

#[test]
fn bad_token_fails_login() {
    let (h, _, _) = setup();
    h.cmds.send(Cmd::Login("nope".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::LoginFailed(_)));
    assert_eq!(seen.last(), Some(&Event::LoginFailed("Discord rejected that token.".into())));
}

#[test]
fn full_session_login_history_send_live_and_resume() {
    let (h, http_log, gw_log) = setup();
    h.cmds.send(Cmd::Login("  good-token ".into())).unwrap();

    // Login succeeds (token is trimmed), then guilds and DMs load.
    let seen = recv_until(&h, |e| matches!(e, Event::Dms(_)));
    assert!(seen.iter().any(|e| matches!(e, Event::LoggedIn { user, token } if user.display() == "Ann" && token == "good-token")));
    assert!(seen.iter().any(|e| matches!(e, Event::Guilds(g) if g[0].name == "Rune Club")));
    assert!(seen.iter().any(|e| matches!(e, Event::Dms(d) if d[0].title() == "bob")));

    // Channels: text only, ordered by position.
    h.cmds.send(Cmd::OpenGuild("100".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::GuildChannels { .. }));
    let Some(Event::GuildChannels { channels, .. }) = seen.last() else { unreachable!() };
    assert_eq!(channels.iter().map(|c| c.title()).collect::<Vec<_>>(), ["general", "random"]);

    // History arrives oldest first.
    h.cmds.send(Cmd::OpenChannel("20".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::History { .. }));
    let Some(Event::History { messages, .. }) = seen.last() else { unreachable!() };
    assert_eq!(messages.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(), ["first", "second"]);

    // Send.
    h.cmds.send(Cmd::Send { channel: "20".into(), content: "hello".into(), nonce: "n1".into() }).unwrap();
    recv_until(&h, |e| matches!(e, Event::Sent { nonce, .. } if nonce == "n1"));

    // Gateway: online, a live message, drop, resume, and a message after the resume.
    let seen = recv_until(&h, |e| matches!(e, Event::Message(m) if m.content == "after resume"));
    assert!(seen.iter().any(|e| matches!(e, Event::Message(m) if m.content == "live")));
    assert!(seen.iter().any(|e| *e == Event::Online(false)), "drop is reported: {seen:#?}");

    let gw = gw_log.lock().unwrap().clone();
    assert!(gw[0].starts_with("conn0 op2") && gw[0].contains("good-token"), "{gw:?}");
    assert!(gw[1].starts_with("conn1 op6") && gw[1].contains("\"session_id\":\"sess\"") && gw[1].contains("\"seq\":2"), "{gw:?}");

    let http = http_log.lock().unwrap().clone();
    assert!(http.iter().all(|l| l.ends_with("good-token")), "token sent raw as Authorization: {http:?}");
    assert!(http.iter().any(|l| l.starts_with("POST /channels/20/messages")));
}

/// Read-only smoke test against real Discord. Run with:
/// `DISCORD_TOKEN=... cargo test live_smoke -- --ignored --nocapture`
/// Prints counts only, never message content or the token. Sends nothing.
#[test]
#[ignore]
fn live_smoke() {
    let token = std::env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN");
    let h = worker::start(Arc::new(|| {}), crate::api::DEFAULT_BASE.into(), crate::gateway::DEFAULT_URL.into());
    h.cmds.send(Cmd::Login(token)).unwrap();
    let mut guild = None;
    let mut dm = None;
    let mut online = false;
    let mut channel_loaded = false;
    let mut history = None;
    let mut asked_channels = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline && !(online && history.is_some()) {
        let Ok(ev) = h.events.recv_timeout(Duration::from_millis(200)) else { continue };
        match ev {
            Event::LoggedIn { .. } => println!("login: ok"),
            Event::LoginFailed(e) => panic!("login failed: {e}"),
            Event::Guilds(g) => {
                println!("guilds: {}", g.len());
                guild = g.first().map(|g| g.id.clone());
            }
            Event::Dms(d) => {
                println!("dms: {}", d.len());
                dm = d.first().map(|c| c.id.clone());
            }
            Event::GuildChannels { channels, .. } => {
                println!("first guild text channels: {}", channels.len());
                channel_loaded = true;
                if history.is_none() {
                    if let Some(c) = channels.first() {
                        h.cmds.send(Cmd::OpenChannel(c.id.clone())).unwrap();
                    }
                }
            }
            Event::History { messages, .. } => {
                println!("history messages: {}", messages.len());
                history = Some(messages.len());
            }
            Event::Online(on) => {
                println!("gateway online: {on}");
                online |= on;
            }
            Event::Error(e) => println!("error: {e}"),
            Event::LoggedOut => panic!("gateway rejected the token"),
            _ => {}
        }
        if !asked_channels {
            if let Some(g) = &guild {
                h.cmds.send(Cmd::OpenGuild(g.clone())).unwrap();
                asked_channels = true;
            }
        }
    }
    let _ = (dm, channel_loaded);
    assert!(online, "gateway never reported online");
    assert!(history.is_some(), "no history loaded");
}
