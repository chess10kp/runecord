//! A tiny fake Discord for trying runecord without an account:
//!   cargo run --example mock_discord
//!   RUNECORD_API=http://127.0.0.1:8787 RUNECORD_GATEWAY='ws://127.0.0.1:8788/?v=9&encoding=json&compress=zlib-stream' cargo run
//! Any token or email/password is accepted. Sent messages are echoed back over the gateway and
//! a bot posts a line every few seconds. Requests are logged to stdout.

use flate2::{Compress, Compression, FlushCompress};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message as Ws;

type Store = Arc<Mutex<Vec<Value>>>;

fn msg(id: u64, channel: &str, who: (&str, &str), content: &str) -> Value {
    json!({"id": id.to_string(), "channel_id": channel, "content": content,
           "author": {"id": who.0, "username": who.1.to_lowercase(), "global_name": who.1},
           "timestamp": "2026-12-20T05:59:03.000000+00:00", "attachments": [], "mentions": []})
}

#[tokio::main]
async fn main() {
    let store: Store = Arc::new(Mutex::new(vec![
        msg(
            11,
            "20",
            ("9", "Bob"),
            "Has anyone tried the new GPU renderer?",
        ),
        msg(
            12,
            "20",
            ("9", "Bob"),
            "**Yes**, it is *smooth*. ```rust\nfn main() {}\n```",
        ),
        msg(13, "22", ("8", "Cleo"), "random channel message"),
    ]));
    let next_id = Arc::new(Mutex::new(1000u64));
    let (tx, _) = broadcast::channel::<Value>(64);

    // Bot chatter.
    {
        let (tx, next_id) = (tx.clone(), next_id.clone());
        tokio::spawn(async move {
            let mut n = 0;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(6)).await;
                n += 1;
                let id = {
                    let mut g = next_id.lock().unwrap();
                    *g += 1;
                    *g
                };
                let ch = if n % 2 == 0 { "20" } else { "22" };
                let _ = tx.send(msg(id, ch, ("8", "Cleo"), &format!("bot message #{n}")));
            }
        });
    }

    let ws = TcpListener::bind("127.0.0.1:8788").await.unwrap();
    {
        let tx = tx.clone();
        tokio::spawn(async move {
            loop {
                let (sock, _) = ws.accept().await.unwrap();
                let mut rx = tx.subscribe();
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else {
                        return;
                    };
                    let mut c = Compress::new(Compression::default(), true);
                    let mut send = |v: Value| {
                        let s = v.to_string();
                        let mut out = Vec::with_capacity(s.len() * 2 + 256);
                        c.compress_vec(s.as_bytes(), &mut out, FlushCompress::Sync)
                            .unwrap();
                        Ws::binary(out)
                    };
                    let _ = ws
                        .send(send(json!({"op": 10, "d": {"heartbeat_interval": 20000}})))
                        .await;
                    let mut seq = 0;
                    loop {
                        tokio::select! {
                            f = ws.next() => {
                                let Some(Ok(f)) = f else { return };
                                let Ok(text) = f.to_text() else { continue };
                                let v: Value = serde_json::from_str(text).unwrap_or_default();
                                match v["op"].as_u64() {
                                    Some(1) => { let _ = ws.send(send(json!({"op": 11}))).await; }
                                    Some(2) | Some(6) => {
                                        seq += 1;
                                        let d = json!({"session_id": "mock", "resume_gateway_url": "ws://127.0.0.1:8788",
                                            "users": [{"id": "9", "username": "bob", "global_name": "Bob", "avatar": "bobhash"}, {"id": "8", "username": "cleo", "global_name": "Cleo"}],
                                            "guilds": [{"id": "100", "properties": {"name": "Rune Club"}}, {"id": "101", "properties": {"name": "Rust Lang"}}],
                                            "private_channels": [{"id": "7", "type": 1, "recipient_ids": ["9"]}],
                                            "relationships": [{"id": "9", "type": 1}, {"id": "8", "type": 1}]});
                                        let _ = ws.send(send(json!({"op": 0, "t": "READY", "s": seq, "d": d}))).await;
                                    }
                                    Some(14) => {
                                        seq += 1;
                                        let ops = json!([{"op": "SYNC", "range": [0, 99], "items": [
                                            {"group": {"id": "online", "count": 3}},
                                            {"member": {"user": {"id": "1", "username": "ann", "global_name": "Ann"}, "presence": {"status": "online"}}},
                                            {"member": {"user": {"id": "9", "username": "bob", "global_name": "Bob"}, "presence": {"status": "idle"}}},
                                            {"member": {"user": {"id": "8", "username": "cleo", "global_name": "Cleo"}, "presence": {"status": "dnd"}}}]}]);
                                        let u = json!({"guild_id": v["d"]["guild_id"], "ops": ops});
                                        let _ = ws.send(send(json!({"op": 0, "t": "GUILD_MEMBER_LIST_UPDATE", "s": seq, "d": u}))).await;
                                    }
                                    _ => {}
                                }
                            }
                            Ok(m) = rx.recv() => {
                                seq += 1;
                                let _ = ws.send(send(json!({"op": 0, "t": "MESSAGE_CREATE", "s": seq, "d": m}))).await;
                            }
                        }
                    }
                });
            }
        });
    }

    let http = TcpListener::bind("127.0.0.1:8787").await.unwrap();
    println!("mock discord: api http://127.0.0.1:8787, gateway ws://127.0.0.1:8788");
    loop {
        let (mut sock, _) = http.accept().await.unwrap();
        let (store, tx, next_id) = (store.clone(), tx.clone(), next_id.clone());
        tokio::spawn(async move {
            let mut buf = vec![0u8; 16384];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let mut parts = req.lines().next().unwrap_or("").split(' ');
            let (method, path) = (
                parts.next().unwrap_or("").to_owned(),
                parts.next().unwrap_or("").to_owned(),
            );
            let body_in = req.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
            println!("{method} {path}");
            let route = path.split('?').next().unwrap_or("").to_owned();
            let (status, body) = match (method.as_str(), route.as_str()) {
                ("POST", "/auth/login") => (200, json!({"token": "mock-token"})),
                ("GET", "/users/@me") => (
                    200,
                    json!({"id": "1", "username": "ann", "global_name": "Ann"}),
                ),
                ("GET", "/users/@me/guilds") => (
                    200,
                    json!([{"id": "100", "name": "Rune Club"}, {"id": "101", "name": "Rust Lang"}]),
                ),
                ("GET", "/users/@me/channels") => (
                    200,
                    json!([{"id": "7", "type": 1, "recipients": [{"id": "9", "username": "bob", "global_name": "Bob"}]}]),
                ),
                ("GET", "/users/@me/relationships") => (
                    200,
                    json!([
                        {"id": "9", "type": 1, "user": {"id": "9", "username": "bob", "global_name": "Bob", "avatar": "bobhash"}},
                        {"id": "8", "type": 1, "user": {"id": "8", "username": "cleo", "global_name": "Cleo"}}
                    ]),
                ),
                ("GET", "/users/9/profile") => (
                    200,
                    json!({
                        "user": {"id": "9", "username": "bob", "global_name": "Bob", "avatar": "bobhash"},
                        "user_profile": {"bio": "Testing the mock Discord client.", "banner": "mock-banner", "accent_color": 5793266}
                    }),
                ),
                ("GET", "/users/8/profile") => (
                    200,
                    json!({
                        "user": {"id": "8", "username": "cleo", "global_name": "Cleo"},
                        "user_profile": {"bio": "I build things with Rust."}
                    }),
                ),
                ("POST", "/users/@me/channels") => {
                    let recipient = serde_json::from_str::<Value>(&body_in)
                        .ok()
                        .and_then(|v| v["recipient_id"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    let (id, username, name) = if recipient == "9" {
                        ("7", "bob", "Bob")
                    } else {
                        ("900", "cleo", "Cleo")
                    };
                    (
                        200,
                        json!({"id": id, "type": 1, "recipients": [{"id": recipient, "username": username, "global_name": name}]}),
                    )
                }
                ("GET", "/guilds/100/channels") => (
                    200,
                    json!([
                    {"id": "20", "type": 0, "name": "general", "position": 0},
                    {"id": "22", "type": 0, "name": "random", "position": 1}]),
                ),
                ("GET", "/guilds/101/channels") => (
                    200,
                    json!([{"id": "30", "type": 0, "name": "rustc", "position": 0}]),
                ),
                ("GET", p) if p.starts_with("/channels/") && p.ends_with("/messages") => {
                    let ch = p.split('/').nth(2).unwrap_or("");
                    let mut list: Vec<Value> = store
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|m| m["channel_id"] == ch)
                        .cloned()
                        .collect();
                    list.reverse(); // newest first, like Discord
                    (200, Value::Array(list))
                }
                ("POST", p) if p.starts_with("/channels/") && p.ends_with("/messages") => {
                    let ch = p.split('/').nth(2).unwrap_or("").to_owned();
                    let content = serde_json::from_str::<Value>(&body_in)
                        .ok()
                        .and_then(|v| v["content"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    println!("  sent to {ch}: {content}");
                    let id = {
                        let mut g = next_id.lock().unwrap();
                        *g += 1;
                        *g
                    };
                    let m = msg(id, &ch, ("1", "Ann"), &content);
                    store.lock().unwrap().push(m.clone());
                    let _ = tx.send(m.clone());
                    (200, m)
                }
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
}
