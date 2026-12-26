//! End-to-end tests against a local mock of Discord's REST API and gateway.

use crate::api::{Api, ApiError, UploadLimits, UploadPart};
use crate::folders::tests::{SETTINGS, STATUS_ONLY};
use crate::model::Emoji;
use crate::slash::{IndexSource, InteractionUpdate};
use crate::worker::{self, Cmd, Event, FileRequest, FileSource, SearchTarget, UploadFile};
use flate2::{Compress, Compression, FlushCompress};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as Ws;

type Log = Arc<Mutex<Vec<String>>>;

fn msg(id: &str, channel: &str, content: &str) -> Value {
    json!({"id": id, "channel_id": channel, "guild_id": "100", "content": content,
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
                let mut bytes = Vec::new();
                let (header_end, content_length) = loop {
                    let mut chunk = [0u8; 8192];
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&chunk[..n]);
                    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let header_text = String::from_utf8_lossy(&bytes[..end]);
                    let length = header_text
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break (end, length);
                    }
                };
                let headers = String::from_utf8_lossy(&bytes[..header_end]).to_string();
                let req_body = String::from_utf8_lossy(
                    &bytes[header_end + 4..header_end + 4 + content_length],
                )
                .to_string();
                let first = headers.lines().next().unwrap_or("").to_owned();
                let mut parts = first.split(' ');
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let auth = headers
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("authorization: ")
                            .or_else(|| l.strip_prefix("Authorization: "))
                    })
                    .unwrap_or("-");
                log.lock().unwrap().push(format!("{method} {path} {auth}"));
                let lower = headers.to_lowercase();
                let content_type = headers
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-type: ")
                            .or_else(|| l.strip_prefix("Content-Type: "))
                    })
                    .unwrap_or("-");
                log.lock()
                    .unwrap()
                    .push(format!("CONTENT_TYPE {content_type}"));
                let is_message_post = method == "POST" && path.ends_with("/messages");
                let is_upload = (is_message_post || path == "/interactions")
                    && lower.contains("content-type: multipart/form-data; boundary=");
                let valid_content_type = if is_message_post
                    || method == "POST"
                    || method == "PUT"
                    || method == "PATCH"
                {
                    lower.contains("content-type: application/json") || is_upload
                } else {
                    true
                };
                let retry_seen = log
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|l| l.starts_with("GET /guilds/100/messages/search?content=retry "))
                    .count();
                let ok = lower.contains("electron/")
                    && lower.contains("discord/")
                    && lower.contains("x-super-properties: ")
                    && lower.contains("priority: u=1")
                    && lower.contains("sec-fetch-mode: cors")
                    && valid_content_type;
                if !ok {
                    log.lock()
                        .unwrap()
                        .push(format!("BADHEADERS {method} {path}"));
                }
                if is_message_post || path == "/interactions" {
                    log.lock().unwrap().push(format!("BODY {req_body}"));
                }
                if (method == "POST" || method == "PUT") && path.starts_with("/users/@me/") {
                    log.lock().unwrap().push(format!("BODY {req_body}"));
                }
                if method == "POST" && path == "/channels/30/threads" {
                    log.lock().unwrap().push(format!("BODY {req_body}"));
                }
                if method == "PATCH" && path.starts_with("/channels/20/messages/") {
                    log.lock().unwrap().push(format!("BODY {req_body}"));
                }
                if req_body.contains("stall-upload") {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                let (status, body) = match (method, path.split('?').next().unwrap()) {
                    ("GET", "/gifs/search") => (
                        200,
                        json!([{
                            "id": "1", "url": "https://klipy.com/gifs/wave",
                            "src": "https://static.klipy.com/wave.gif", "width": 220, "height": 160
                        }]),
                    ),
                    ("GET", "/guilds/100/application-command-index") => (
                        200,
                        json!({
                            "applications": [{"id": "500", "name": "ModBot", "bot_id": "500"}],
                            "application_commands": [{
                                "id": "501", "application_id": "500", "version": "502", "name": "ping",
                                "description": "Pong",
                                "options": [{"type": 11, "name": "file", "description": "Anything"}]
                            }],
                            "version": "503"
                        }),
                    ),
                    ("POST", "/interactions") if req_body.contains("forbidden") => {
                        (403, json!({"message": "Missing Access", "code": 50001}))
                    }
                    ("POST", "/interactions") => (204, json!({})),
                    ("POST", "/auth/login") if req_body.contains("mfa@x") => (
                        200,
                        json!({"mfa": true, "ticket": "tk", "totp": true, "sms": true, "token": null}),
                    ),
                    ("POST", "/auth/login") if req_body.contains("captcha@x") => {
                        (400, json!({"captcha_key": ["captcha-required"]}))
                    }
                    ("POST", "/auth/login") if req_body.contains("bad@x") => (
                        400,
                        json!({"code": 50035, "errors": {"login": {"_errors": [{"message": "Login or password is invalid."}]}}}),
                    ),
                    ("POST", "/auth/login") => (200, json!({"token": "good-token"})),
                    ("POST", "/auth/mfa/totp")
                        if req_body.contains("123456") && req_body.contains("tk") =>
                    {
                        (200, json!({"token": "good-token"}))
                    }
                    ("POST", "/auth/mfa/totp") => (
                        400,
                        json!({"message": "Invalid two-factor code", "code": 60008}),
                    ),
                    ("POST", "/auth/mfa/sms/send") => (200, json!({"phone": "+*******12"})),
                    ("GET", "/users/@me") if auth == "good-token" => (
                        200,
                        json!({"id": "1", "username": "ann", "global_name": "Ann"}),
                    ),
                    ("GET", "/users/@me") => (401, json!({"message": "401: Unauthorized"})),
                    ("GET", "/users/@me/guilds") => {
                        (200, json!([{"id": "100", "name": "Rune Club"}]))
                    }
                    ("GET", "/users/@me/channels") => (
                        200,
                        json!([{"id": "7", "type": 1, "last_message_id": "15", "recipients": [{"id": "2", "username": "bob"}]}]),
                    ),
                    ("GET", "/users/@me/relationships") => (
                        200,
                        json!([
                        {"id": "2", "type": 1, "user": {"id": "2", "username": "bob", "global_name": "Bob"}},
                        {"id": "4", "type": 3, "user": {"id": "4", "username": "dee", "global_name": "Dee"}},
                        {"id": "3", "type": 2, "user": {"id": "3", "username": "cleo"}}
                        ]),
                    ),
                    ("GET", "/users/2/profile") => (
                        200,
                        json!({
                            "user": {"id": "2", "username": "bob", "global_name": "Bob", "avatar": "bhash"},
                            "user_profile": {"bio": "Uses Rune.", "banner": "a_banner", "accent_color": 5814783},
                            "guild_member": {"roles": ["role-1", "role-2"]},
                            "mutual_guilds": [{"id": "100"}, {"id": "200"}]
                        }),
                    ),
                    ("GET", "/guilds/100/roles") => (
                        200,
                        json!([
                            {"id": "role-1", "name": "Member"},
                            {"id": "role-2", "name": "Helper"}
                        ]),
                    ),
                    ("GET", "/users/403/profile") => {
                        (403, json!({"message": "profile unavailable"}))
                    }
                    ("POST", "/users/@me/channels") if req_body.contains("403") => {
                        (403, json!({"message": "cannot DM this user"}))
                    }
                    ("POST", "/users/@me/channels") if req_body.contains("recipients") => (
                        200,
                        json!({"id": "71", "type": 3, "recipients": [{"id": "2", "username": "bob"}, {"id": "4", "username": "dee"}]}),
                    ),
                    ("POST", "/users/@me/channels") => (
                        200,
                        json!({"id": "70", "type": 1, "recipients": [{"id": "2", "username": "bob", "global_name": "Bob"}]}),
                    ),
                    ("PUT", "/users/@me/relationships/4") => (204, json!({})),
                    ("DELETE", "/users/@me/relationships/4") => (204, json!({})),
                    ("GET", "/guilds/100/channels") => (
                        200,
                        json!([
                        {"id": "21", "type": 2, "name": "voice", "position": 0},
                        {"id": "22", "type": 0, "name": "random", "position": 2},
                        {"id": "20", "type": 0, "name": "general", "position": 1},
                        {"id": "30", "type": 15, "name": "help", "position": 3,
                         "available_tags": [{"id":"tag1","name":"Question"}]}]),
                    ),
                    ("GET", "/channels/30/threads/search") => (
                        200,
                        json!({"threads": [
                        {"id":"31","type":11,"name":"Why is my shader black?","parent_id":"30","owner_id":"9",
                         "last_message_id":"32","message_count":2,"member_count":3,"applied_tags":["tag1"],
                         "thread_metadata":{"archived":false,"locked":true}},
                        {"id":"99","type":0,"name":"not a thread"}
                    ],"members":[],"has_more":false}),
                    ),
                    ("GET", "/channels/30/threads/archived/public") => (
                        200,
                        json!({"threads": [
                            {"id":"33","type":11,"name":"Old shader question","parent_id":"30","owner_id":"8",
                             "thread_metadata":{"archived":true,"locked":false}},
                            {"id":"98","type":0,"name":"not a thread"}
                        ],"members":[],"has_more":false}),
                    ),
                    ("POST", "/channels/30/threads") => (
                        200,
                        json!({"id":"40","type":11,"name":"New shader question","parent_id":"30","owner_id":"1",
                               "thread_metadata":{"archived":false,"locked":false}}),
                    ),
                    ("GET", "/channels/31/messages") => (
                        200,
                        json!([msg("31", "31", "starter"), msg("32", "31", "reply")]),
                    ),
                    ("GET", "/guilds/100/emojis") => (
                        200,
                        json!([
                        {"id": "501", "name": "wave", "animated": false},
                        {"id": "502", "name": "party", "animated": true}]),
                    ),
                    ("GET", "/guilds/100/messages/search")
                        if path.ends_with("content=forbidden") =>
                    {
                        (403, json!({"message": "Search is not available"}))
                    }
                    ("GET", "/guilds/100/messages/search")
                        if path.ends_with("content=retry") && retry_seen == 1 =>
                    {
                        (429, json!({"message": "try again", "retry_after": 0.0}))
                    }
                    ("GET", "/guilds/100/messages/search") => (
                        200,
                        json!({"total_results": 2, "messages": [[msg("12", "20", "search hit")], [msg("13", "22", "another hit")]], "analytics_id": "ignored"}),
                    ),
                    ("GET", "/channels/7/messages/search") => (
                        200,
                        json!({"total_results": 1, "messages": [[msg("71", "7", "DM result")]]}),
                    ),
                    ("GET", "/channels/8/messages/search") => {
                        (403, json!({"message": "DM search unavailable"}))
                    }
                    ("GET", "/channels/20/messages/pins") if path.contains("before=") => (
                        200,
                        json!({"items": [{"pinned_at": "2026-12-20T05:00:00.000000+00:00", "message": msg("11", "20", "older pin")}], "has_more": false}),
                    ),
                    ("GET", "/channels/20/messages/pins") => (
                        200,
                        json!({"items": [{"pinned_at": "2026-12-20T06:00:00.000000+00:00", "message": msg("12", "20", "pinned hit")}], "has_more": true}),
                    ),
                    ("GET", "/channels/21/messages/pins") => {
                        (200, json!({"items": [], "has_more": false}))
                    }
                    ("GET", "/channels/22/messages/pins") => {
                        (403, json!({"message": "Missing permissions"}))
                    }
                    ("PUT", "/channels/20/messages/pins/12") => (204, json!({})),
                    ("DELETE", "/channels/20/messages/pins/12") => (204, json!({})),
                    ("PUT", "/channels/22/messages/pins/12") => {
                        (403, json!({"message": "Missing permissions"}))
                    }
                    ("DELETE", "/channels/22/messages/pins/12") => {
                        (403, json!({"message": "Missing permissions"}))
                    }
                    ("GET", "/channels/20/messages") if path.contains("around=12") => (
                        200,
                        json!([
                            msg("13", "20", "after target"),
                            msg("11", "20", "before target"),
                            msg("12", "20", "target")
                        ]),
                    ),
                    ("GET", "/channels/20/messages") if path.contains("before=11") => {
                        (200, json!([msg("10", "20", "older")]))
                    }
                    // Newest first, like Discord.
                    ("GET", "/channels/20/messages") => (
                        200,
                        json!([msg("12", "20", "second"), msg("11", "20", "first")]),
                    ),
                    ("POST", "/channels/20/messages") if req_body.contains("fail-upload") => {
                        (413, json!({"message": "mock upload too large"}))
                    }
                    ("POST", "/channels/20/messages") if req_body.contains("rate-limit-upload") => {
                        (429, json!({"retry_after": 0.0, "message": "try later"}))
                    }
                    ("POST", "/channels/20/messages")
                        if content_type
                            .to_lowercase()
                            .starts_with("multipart/form-data") =>
                    {
                        let mut uploaded = msg("13", "20", "sent");
                        uploaded["attachments"] = json!([{"id":"55","filename":"preview.png","url":"https://cdn.discordapp.com/attachments/20/55/preview.png","content_type":"image/png","width":8,"height":6}]);
                        (200, uploaded)
                    }
                    ("POST", "/channels/20/messages/12/ack") => {
                        (200, json!({"token": "mock-ack-token"}))
                    }
                    ("POST", "/channels/20/messages") => (200, msg("13", "20", "sent")),
                    ("POST", "/channels/31/messages") => (200, msg("34", "31", "thread reply")),
                    ("PATCH", "/channels/20/messages/11") => (200, {
                        let mut m = msg("11", "20", "first (edited)");
                        m["edited_timestamp"] = json!("2026-12-20T06:00:00.000000+00:00");
                        m
                    }),
                    ("DELETE", "/channels/20/messages/11") => (200, json!({})),
                    _ => (404, json!({"message": "Unknown"})),
                };
                let body = if status == 204 {
                    String::new()
                } else {
                    body.to_string()
                };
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

/// Sends `v` as one frame of a zlib-stream (shared compressor, sync flush).
async fn zsend<S>(ws: &mut tokio_tungstenite::WebSocketStream<S>, c: &mut Compress, v: Value)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let s = v.to_string();
    let mut out = Vec::with_capacity(s.len() * 2 + 256);
    c.compress_vec(s.as_bytes(), &mut out, FlushCompress::Sync)
        .unwrap();
    let _ = ws.send(Ws::binary(out)).await;
}

/// Mock gateway (zlib-stream). Connection 1: identify, READY, a message, then drop. Connection 2: expects resume.
async fn mock_gateway(log: Log) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        for conn in 0..2 {
            let (sock, _) = listener.accept().await.unwrap();
            let ua = Arc::new(Mutex::new(String::new()));
            let ua2 = ua.clone();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                sock,
                move |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                    *ua2.lock().unwrap() = req
                        .headers()
                        .get("user-agent")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned()
                        + &format!(" | {}", req.uri());
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let mut comp = Compress::new(Compression::default(), true);
            zsend(
                &mut ws,
                &mut comp,
                json!({"op": 10, "d": {"heartbeat_interval": 50}}),
            )
            .await;
            let first: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            log.lock()
                .unwrap()
                .push(format!("conn{conn} op{} {}", first["op"], first["d"]));
            log.lock()
                .unwrap()
                .push(format!("conn{conn} ua={}", ua.lock().unwrap().clone()));
            if conn == 0 {
                let ready = json!({"op": 0, "t": "READY", "s": 1, "d": {
                    "session_id": "sess", "resume_gateway_url": format!("ws://127.0.0.1:{port}"),
                    "private_channels": [{"id": "7", "type": 1, "last_message_id": "15"}],
                    "read_state": {"version": 5, "entries": [
                        {"id": "7", "last_message_id": "14", "mention_count": 1},
                        {"id": "20", "last_read_id": "11", "mention_count": 0}
                    ]},
                    // Folder "Work" holding server 100.
                    "user_settings_proto": "chgKFgoIZAAAAAAAAAASAggJGgYKBFdvcms="
                }});
                zsend(&mut ws, &mut comp, ready).await;
                let mut live = msg("14", "20", "live");
                live["author"] = json!({"id": "2", "username": "bob", "global_name": "Bob"});
                live["mentions"] = json!([{"id": "1", "username": "ann", "global_name": "Ann"}]);
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "MESSAGE_CREATE", "s": 2, "d": live}),
                )
                .await;
                // Ack a few heartbeats, then drop the connection without a close frame.
                let mut beats = 0;
                while beats < 2 {
                    let f: Value =
                        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                            .unwrap();
                    if f["op"] == 1 {
                        beats += 1;
                        zsend(&mut ws, &mut comp, json!({"op": 11})).await;
                    }
                }
                drop(ws);
            } else {
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "RESUMED", "s": 3, "d": {}}),
                )
                .await;
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "CHANNEL_CREATE", "s": 4, "d": {
                        "id":"8","type":3,"last_message_id":"20",
                        "recipients":[{"id":"3","username":"cleo"},{"id":"4","username":"dan"}]
                    }}),
                )
                .await;
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "CHANNEL_DELETE", "s": 5, "d": {"id":"8","type":3}}),
                )
                .await;
                let mut dm = msg("21", "7", "live DM");
                dm["guild_id"] = Value::Null;
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "MESSAGE_CREATE", "s": 6, "d": dm}),
                )
                .await;
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "MESSAGE_CREATE", "s": 7, "d": msg("16", "20", "live")}),
                )
                .await;
                // The unfurl: Discord adds link previews a moment after the message.
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "MESSAGE_UPDATE", "s": 7, "d": {"id": "16", "channel_id": "20", "guild_id": "100", "embeds": [
                    {"type": "video", "url": "https://example.com/clip.mp4", "video": {"url": "https://example.com/clip.mp4", "proxy_url": "https://images-ext-1.discordapp.net/external/sig/https/example.com/clip.mp4", "width": 640, "height": 360}}
                ]}})).await;
                // Frecency settings and a status change leave folders alone; a folder change doesn't.
                for (kind, proto, partial) in [
                    (2, SETTINGS, false),
                    (1, STATUS_ONLY, true),
                    (1, SETTINGS, true),
                ] {
                    zsend(&mut ws, &mut comp, json!({"op": 0, "t": "USER_SETTINGS_PROTO_UPDATE", "s": 7, "d": {"settings": {"type": kind, "proto": proto}, "partial": partial}})).await;
                }
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "THREAD_CREATE", "s": 8, "d": {"id":"31","type":11,"name":"Why is my shader black?","parent_id":"30","owner_id":"9"}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "THREAD_UPDATE", "s": 9, "d": {"id":"31","type":11,"name":"Why is my shader black?","parent_id":"30","owner_id":"9","thread_metadata":{"archived":false,"locked":true}}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "THREAD_LIST_SYNC", "s": 10, "d": {"guild_id":"100","channel_ids":["30"],"threads":[{"id":"31","type":11,"name":"Why is my shader black?","parent_id":"30","owner_id":"9"}],"members":[]}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "THREAD_DELETE", "s": 11, "d": {"id":"31","parent_id":"30"}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "MESSAGE_CREATE", "s": 12, "d": msg("15", "20", "after resume")})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "MESSAGE_REACTION_ADD", "s": 13, "d": {"channel_id": "20", "message_id": "11", "user_id": "1", "emoji": {"id": null, "name": "👍"}}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "MESSAGE_REACTION_REMOVE", "s": 14, "d": {"channel_id": "20", "message_id": "11", "user_id": "1", "emoji": {"id": null, "name": "👍"}}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "MESSAGE_UPDATE", "s": 15, "d": {"id": "15", "channel_id": "20", "content": "after resume!", "edited_timestamp": "2026-12-20T06:01:00.000000+00:00", "pinned": true}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "CHANNEL_PINS_UPDATE", "s": 16, "d": {"channel_id": "20", "guild_id": "100", "last_pin_timestamp": "2026-12-20T06:01:00.000000+00:00"}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "TYPING_START", "s": 17, "d": {"channel_id": "20", "user_id": "2", "member": {"nick": "Bobby", "user": {"id": "2", "username": "bob"}}}})).await;
                zsend(&mut ws, &mut comp, json!({"op": 0, "t": "MESSAGE_DELETE", "s": 18, "d": {"id": "15", "channel_id": "20"}})).await;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    });
    format!("ws://127.0.0.1:{port}/?v=9&encoding=json&compress=zlib-stream")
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
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let out = rt.block_on(async {
            (
                mock_http(http_log.clone()).await,
                mock_gateway(gw_log.clone()).await,
            )
        });
        // Keep the mock servers alive for the whole test process.
        std::mem::forget(rt);
        out
    });
    (worker::start(Arc::new(|| {}), base, gw), http_log, gw_log)
}

#[test]
fn multipart_upload_preserves_payload_and_rejects_oversize_without_sending() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let log: Log = Default::default();
    let base = rt.block_on(mock_http(log.clone()));
    let api = Api::new(base, "mock-upload-token");
    let file = || UploadPart {
        filename: "preview.png".into(),
        content_type: "image/png".into(),
        bytes: b"PNG-DATA".to_vec(),
    };

    let limits = UploadLimits {
        per_file_bytes: 1024,
        total_bytes: 2048,
    };
    let attachment_only = rt
        .block_on(api.upload_message("20", "", "nonce-a", None, &Value::Null, vec![file()], limits))
        .unwrap();
    assert_eq!(attachment_only.attachments[0].filename, "preview.png");
    rt.block_on(api.upload_message("20", "caption", "nonce-b", Some("12"), &Value::Null, vec![file()], limits))
        .unwrap();
    let err = rt
        .block_on(api.upload_message("20", "fail-upload", "nonce-c", None, &Value::Null, vec![file()], limits))
        .unwrap_err();
    assert!(matches!(err, ApiError::Http(413, ref body) if body.contains("mock upload too large")));
    let before_rate_limit = log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with("POST /channels/20/messages"))
        .count();
    let err = rt
        .block_on(api.upload_message(
            "20",
            "rate-limit-upload",
            "nonce-e",
            None,
            &Value::Null,
            vec![file()],
            limits,
        ))
        .unwrap_err();
    assert!(matches!(err, ApiError::Http(429, _)));
    assert_eq!(
        log.lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("POST /channels/20/messages"))
            .count(),
        before_rate_limit + 1,
        "upload is not retried"
    );

    let before = log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with("POST /channels/20/messages"))
        .count();
    let too_big = UploadPart {
        filename: "large.bin".into(),
        content_type: "application/octet-stream".into(),
        bytes: b"1234".to_vec(),
    };
    let err = rt
        .block_on(api.upload_message(
            "20",
            "",
            "nonce-d",
            None,
            &Value::Null,
            vec![too_big],
            UploadLimits {
                per_file_bytes: 3,
                total_bytes: 8,
            },
        ))
        .unwrap_err();
    assert!(matches!(err, ApiError::UploadLimit(_)));
    assert_eq!(
        log.lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("POST /channels/20/messages"))
            .count(),
        before
    );

    let requests = log.lock().unwrap().clone();
    assert!(
        !requests.iter().any(|l| l.starts_with("BADHEADERS")),
        "{requests:?}"
    );
    assert!(
        requests
            .iter()
            .filter(|l| l.starts_with("POST /channels/20/messages"))
            .all(|l| l.ends_with("mock-upload-token"))
    );
    let bodies: Vec<&str> = requests
        .iter()
        .filter_map(|l| l.strip_prefix("BODY "))
        .collect();
    assert_eq!(bodies.len(), 4, "{requests:?}");
    assert!(
        bodies[0].contains("name=\"payload_json\"")
            && bodies[0].contains("\"content\":\"\"")
            && bodies[0].contains("nonce-a")
    );
    assert!(
        bodies[0].contains("name=\"files[0]\"")
            && bodies[0].contains("filename=\"preview.png\"")
            && bodies[0].contains("Content-Type: image/png")
            && bodies[0].contains("PNG-DATA")
    );
    assert!(
        bodies[1].contains("\"content\":\"caption\"")
            && bodies[1].contains("nonce-b")
            && bodies[1].contains("message_reference")
            && bodies[1].contains("\"message_id\":\"12\"")
    );
    assert!(
        requests
            .iter()
            .any(|l| l.starts_with("CONTENT_TYPE multipart/form-data; boundary=")),
        "{requests:?}"
    );
}

#[test]
fn worker_reads_selected_files_off_thread_and_reports_upload_result() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::LoggedIn { .. }));
    let path = std::env::temp_dir().join(format!("runecord-upload-{}.png", uuid::Uuid::new_v4()));
    std::fs::write(&path, b"PNG-DATA").unwrap();
    let upload_file = || UploadFile {
        source: FileSource::Path(path.clone()),
        filename: "preview.png".into(),
        content_type: "image/png".into(),
    };
    h.cmds
        .send(Cmd::InspectFiles {
            files: vec![FileRequest {
                id: 7,
                path: path.clone(),
            }],
            max_file_bytes: 1024,
        })
        .unwrap();
    let inspected = recv_until(&h, |e| matches!(e, Event::FilesInspected(_)));
    assert!(inspected.iter().any(|e| matches!(e, Event::FilesInspected(files) if files[0].id == 7 && files[0].name.ends_with(".png") && files[0].size == Some(8) && files[0].preview.as_deref() == Some(&b"PNG-DATA"[..]))));
    h.cmds
        .send(Cmd::Send {
            channel: "20".into(),
            content: "".into(),
            nonce: "worker-upload".into(),
            reply_to: None,
            files: vec![upload_file()],
            max_file_bytes: 1024,
            max_total_bytes: 2048,
            extra: Value::Null,
        })
        .unwrap();
    let sent = recv_until(
        &h,
        |e| matches!(e, Event::Sent { nonce, .. } if nonce == "worker-upload"),
    );
    assert!(sent.iter().any(|e| matches!(e, Event::Sent { message, .. } if message.attachments[0].filename == "preview.png")));
    h.cmds
        .send(Cmd::Send {
            channel: "20".into(),
            content: "fail-upload".into(),
            nonce: "worker-fail".into(),
            reply_to: None,
            files: vec![upload_file()],
            max_file_bytes: 1024,
            max_total_bytes: 2048,
            extra: Value::Null,
        })
        .unwrap();
    let failed = recv_until(
        &h,
        |e| matches!(e, Event::SendFailed { nonce, .. } if nonce == "worker-fail"),
    );
    assert!(
        failed
            .iter()
            .any(|e| matches!(e, Event::SendFailed { error, .. } if error.contains("413")))
    );
    assert!(
        http_log
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("POST /channels/20/messages"))
            .count()
            >= 2
    );
    h.cmds
        .send(Cmd::Send {
            channel: "20".into(),
            content: "".into(),
            nonce: "worker-pasted".into(),
            reply_to: None,
            files: vec![UploadFile {
                source: FileSource::Memory(b"PASTED-BYTES".as_slice().into()),
                filename: "image.png".into(),
                content_type: "image/png".into(),
            }],
            max_file_bytes: 1024,
            max_total_bytes: 2048,
            extra: Value::Null,
        })
        .unwrap();
    recv_until(
        &h,
        |e| matches!(e, Event::Sent { nonce, .. } if nonce == "worker-pasted"),
    );
    assert!(http_log.lock().unwrap().iter().any(|l| {
        l.starts_with("BODY ") && l.contains("filename=\"image.png\"") && l.contains("PASTED-BYTES")
    }));
    h.cmds
        .send(Cmd::InspectFiles {
            files: vec![FileRequest {
                id: 8,
                path: std::env::temp_dir(),
            }],
            max_file_bytes: 1024,
        })
        .unwrap();
    let folder = recv_until(&h, |e| matches!(e, Event::FilesInspected(_)));
    assert!(folder.iter().any(|e| matches!(e, Event::FilesInspected(files) if files[0].error.as_deref().is_some_and(|e| e.contains("folders")))));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_login_without_a_network_gets_through_once_there_is_one() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let real = rt.block_on(mock_http(Default::default()));
    let gw = rt.block_on(mock_gateway(Default::default()));
    let to = real.split('/').nth(2).unwrap().to_owned();
    // Nothing listens here until the first attempt has failed.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let h = worker::start(Arc::new(|| {}), real.replacen(&to, &format!("127.0.0.1:{port}"), 1), gw);
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::Unreachable(_)));
    assert!(!seen.iter().any(|e| matches!(e, Event::LoginFailed(_))));
    rt.spawn(async move {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        while let Ok((mut from, _)) = listener.accept().await {
            let mut to = tokio::net::TcpStream::connect(&to).await.unwrap();
            tokio::spawn(async move { tokio::io::copy_bidirectional(&mut from, &mut to).await });
        }
    });
    recv_until(&h, |e| matches!(e, Event::LoggedIn { .. }));
}

#[test]
fn bad_token_fails_login() {
    let (h, _, _) = setup();
    h.cmds.send(Cmd::Login("nope".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::LoginFailed(_)));
    assert_eq!(
        seen.last(),
        Some(&Event::LoginFailed("Discord rejected that token.".into()))
    );
}

#[test]
fn full_session_login_history_send_live_and_resume() {
    let (h, http_log, gw_log) = setup();
    let mut events_seen = Vec::new();
    h.cmds.send(Cmd::Login("  good-token ".into())).unwrap();

    // Login succeeds (token is trimmed), then guilds and DMs load.
    let seen = recv_until(&h, |e| matches!(e, Event::Dms(_)));
    events_seen.extend(seen.iter().cloned());
    assert!(seen.iter().any(|e| matches!(e, Event::LoggedIn { user, token } if user.display() == "Ann" && token == "good-token")));
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Guilds(g) if g[0].name == "Rune Club"))
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Dms(d) if d[0].title() == "bob"))
    );
    let ready = seen
        .iter()
        .find(|e| matches!(e, Event::Ready { .. }))
        .cloned()
        .unwrap_or_else(|| {
            recv_until(&h, |e| matches!(e, Event::Ready { .. }))
                .pop()
                .unwrap()
        });
    assert!(
        matches!(ready, Event::Ready { private_channels, read_states, .. }
        if private_channels[0].last_message_id.as_deref() == Some("15") && read_states.iter().any(|r| r.channel_id == "7" && r.mention_count == Some(1)))
    );
    if !events_seen
        .iter()
        .any(|event| matches!(event, Event::Message(message) if message.id == "14"))
    {
        let live = recv_until(&h, |event| {
            matches!(event, Event::Message(message) if message.id == "14")
        });
        events_seen.extend(live);
    }

    // Forum channels survive filtering; voice is listed but not openable.
    h.cmds.send(Cmd::OpenGuild("100".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::GuildChannels { .. }));
    events_seen.extend(seen.iter().cloned());
    let Some(Event::GuildChannels { channels, .. }) = seen.last() else {
        unreachable!()
    };
    assert_eq!(
        channels.iter().map(|c| c.title()).collect::<Vec<_>>(),
        ["voice", "general", "random", "help"]
    );
    let Some(Event::GuildChannels { channels, .. }) = seen.last() else {
        unreachable!()
    };
    assert!(channels[0].is_voice() && !channels[1].is_voice());
    assert!(channels[3].is_forum() && channels[3].available_tags[0].name == "Question");

    h.cmds.send(Cmd::OpenForum("30".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::ForumThreads { .. }));
    assert!(
        matches!(seen.last(), Some(Event::ForumThreads { forum, threads }) if forum == "30" && threads.len() == 1
        && threads[0].id == "31" && threads[0].thread_metadata.as_ref().is_some_and(|m| m.locked))
    );

    h.cmds
        .send(Cmd::ArchivedThreads {
            channel: "30".into(),
        })
        .unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::ArchivedThreads { .. }));
    assert!(matches!(
        seen.last(),
        Some(Event::ArchivedThreads { channel, threads })
            if channel == "30" && threads.len() == 1 && threads[0].id == "33"
                && threads[0].thread_metadata.as_ref().is_some_and(|m| m.archived)
    ));

    h.cmds
        .send(Cmd::CreateForumPost {
            forum: "30".into(),
            title: "New shader question".into(),
            content: "Why does this shader fail?".into(),
            tags: vec!["7".into()],
            files: Vec::new(),
        })
        .unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::ForumPostCreated { .. }));
    assert!(matches!(
        seen.last(),
        Some(Event::ForumPostCreated { forum, thread })
            if forum == "30" && thread.id == "40" && thread.parent_id.as_deref() == Some("30")
    ));

    // Thread IDs use the ordinary message-history endpoint.
    h.cmds.send(Cmd::OpenChannel("31".into())).unwrap();
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::History { channel, .. } if channel == "31"),
    );
    assert!(
        matches!(seen.last(), Some(Event::History { messages, .. }) if messages.iter().map(|m| m.channel_id.as_str()).all(|c| c == "31") && messages.len() == 2)
    );
    h.cmds
        .send(Cmd::Send {
            channel: "31".into(),
            content: "thread reply".into(),
            nonce: "thread-reply".into(),
            reply_to: Some("32".into()),
            files: vec![],
            max_file_bytes: 8 * 1024 * 1024,
            max_total_bytes: 25 * 1024 * 1024,
            extra: Value::Null,
        })
        .unwrap();
    assert!(matches!(
        recv_until(&h, |event| matches!(event, Event::Sent { nonce, .. } if nonce == "thread-reply")).last(),
        Some(Event::Sent { message, .. }) if message.channel_id == "31"
    ));

    // History arrives oldest first.
    h.cmds.send(Cmd::OpenChannel("20".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::History { .. }));
    events_seen.extend(seen.iter().cloned());
    let Some(Event::History { messages, .. }) = seen.last() else {
        unreachable!()
    };
    assert_eq!(
        messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );

    h.cmds
        .send(Cmd::Ack {
            channel: "20".into(),
            message: "12".into(),
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::Acked { .. })).last(), Some(Event::Acked { channel, message }) if channel == "20" && message == "12")
    );

    // Send.
    h.cmds
        .send(Cmd::Send {
            channel: "20".into(),
            content: "hello".into(),
            nonce: "n1".into(),
            reply_to: Some("12".into()),
            files: vec![],
            max_file_bytes: 8 * 1024 * 1024,
            max_total_bytes: 25 * 1024 * 1024,
            extra: Value::Null,
        })
        .unwrap();
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::Sent { nonce, .. } if nonce == "n1"),
    );
    events_seen.extend(seen.iter().cloned());

    // Gateway: online, a live message, drop, resume, and a message after the resume.
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::Message(m) if m.content == "after resume"),
    );
    events_seen.extend(seen.iter().cloned());
    assert!(
        events_seen
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.content == "live"))
    );
    assert!(events_seen.iter().any(|e| matches!(e, Event::Message(m) if m.id == "14" && m.guild_id.as_deref() == Some("100") && m.mentions.iter().any(|u| u.id == "1"))), "MESSAGE_CREATE keeps guild and mention fields: {events_seen:#?}");
    assert!(
        events_seen.contains(&Event::Online(false)),
        "drop is reported: {events_seen:#?}"
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::ThreadCreate(t) if t.id == "31")),
        "thread create forwarded: {seen:#?}"
    );
    assert!(seen.iter().any(|e| matches!(e, Event::ThreadUpdate(t) if t.id == "31" && t.thread_metadata.as_ref().is_some_and(|m| m.locked))), "thread update forwarded: {seen:#?}");
    assert!(seen.iter().any(|e| matches!(e, Event::ThreadListSync { guild, channel_ids: Some(ids), threads } if guild == "100" && ids.len() == 1 && ids[0] == "30" && threads.len() == 1)), "thread list sync forwarded: {seen:#?}");
    assert!(seen.iter().any(|e| matches!(e, Event::ThreadDelete { id, parent: Some(parent) } if id == "31" && parent == "30")), "thread delete forwarded: {seen:#?}");
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::DmChannelUpsert(c) if c.id == "8" && c.kind == 3)),
        "group DM create forwarded: {seen:#?}"
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::DmChannelDelete { id } if id == "8")),
        "group DM delete forwarded: {seen:#?}"
    );
    assert!(seen.iter().any(|e| matches!(e, Event::Message(m) if m.id == "21" && m.channel_id == "7" && m.guild_id.is_none())), "DM message forwarded: {seen:#?}");

    let gw = gw_log.lock().unwrap().clone();
    let find = |p: &str| {
        gw.iter()
            .find(|l| l.starts_with(p))
            .cloned()
            .unwrap_or_else(|| panic!("no {p} in {gw:?}"))
    };
    let identify = find("conn0 op2");
    assert!(identify.contains("good-token"), "{gw:?}");
    let resume = find("conn1 op6");
    assert!(
        resume.contains("\"session_id\":\"sess\"") && resume.contains("\"seq\":2"),
        "{gw:?}"
    );

    for conn in 0..2 {
        let line = gw
            .iter()
            .find(|l| l.starts_with(&format!("conn{conn} ua=")))
            .expect("ua logged");
        assert!(
            line.contains("Electron/") && line.contains("compress=zlib-stream"),
            "{line}"
        );
    }
    assert!(
        identify.contains("\"capabilities\":30717") && identify.contains("Discord Client"),
        "{gw:?}"
    );

    let http = http_log.lock().unwrap().clone();
    assert!(
        !http.iter().any(|l| l.starts_with("BADHEADERS")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .filter(|l| !l.starts_with("BADHEADERS")
                && !l.starts_with("BODY")
                && !l.starts_with("CONTENT_TYPE"))
            .all(|l| l.ends_with("good-token")),
        "token sent raw as Authorization: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("POST /channels/20/messages"))
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("POST /channels/20/messages/12/ack"))
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("POST /channels/31/messages")),
        "thread reply uses its thread channel: {http:?}"
    );
    assert!(
        http.iter().any(|l| l.starts_with("BODY")
            && l.contains("message_reference")
            && l.contains("\"message_id\":\"32\"")),
        "thread reply references the prior message: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /channels/30/threads/search?archived=false")),
        "active forum threads fetched: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /channels/30/threads/archived/public?limit=100")),
        "public archived threads fetched: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("POST /channels/30/threads")),
        "forum post created: {http:?}"
    );
    assert!(
        http.iter().any(|l| l.starts_with("BODY")
            && l.contains("New shader question")
            && l.contains("Why does this shader fail?")),
        "forum create carries the title and starter message: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /channels/31/messages?limit=50")),
        "thread history fetched: {http:?}"
    );
    assert!(
        http.iter().any(|l| l.starts_with("BODY")
            && l.contains("message_reference")
            && l.contains("\"message_id\":\"12\"")),
        "reply reference sent: {http:?}"
    );
}

/// Read-only smoke test against real Discord. Run with:
/// `DISCORD_TOKEN=... cargo test live_smoke -- --ignored --nocapture`
/// Prints counts only, never message content or the token. Sends nothing.
#[test]
#[ignore]
fn live_smoke() {
    let token = std::env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN");
    let h = worker::start(
        Arc::new(|| {}),
        crate::api::DEFAULT_BASE.into(),
        crate::gateway::DEFAULT_URL.into(),
    );
    h.cmds.send(Cmd::Login(token)).unwrap();
    let mut guild = None;
    let mut dm = None;
    let mut online = false;
    let mut channel_loaded = false;
    let mut history = None;
    let mut asked_channels = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline && !(online && history.is_some()) {
        let Ok(ev) = h.events.recv_timeout(Duration::from_millis(200)) else {
            continue;
        };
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
                if history.is_none()
                    && let Some(c) = channels.first()
                {
                    h.cmds.send(Cmd::OpenChannel(c.id.clone())).unwrap();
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
        if !asked_channels && let Some(g) = &guild {
            h.cmds.send(Cmd::OpenGuild(g.clone())).unwrap();
            asked_channels = true;
        }
    }
    let _ = (dm, channel_loaded);
    assert!(online, "gateway never reported online");
    assert!(history.is_some(), "no history loaded");
}

/// Read-only soak against real Discord: stays connected and counts, sends no messages. Run with:
/// `RUNECORD_DEBUG=1 DISCORD_TOKEN=... cargo test live_soak -- --ignored --nocapture`
/// `RUNECORD_DEBUG` prints why the gateway closed. Length: SOAK_SECS (default 1800).
/// RUNECORD_API and RUNECORD_GATEWAY point it at a test server.
#[test]
#[ignore]
fn live_soak() {
    const MAX_OUTAGE: Duration = Duration::from_secs(120);
    let var = |name: &str| std::env::var(name).ok();
    let token = var("DISCORD_TOKEN").expect("DISCORD_TOKEN");
    let secs: u64 = var("SOAK_SECS").map_or(1800, |s| s.parse().expect("SOAK_SECS"));
    let h = worker::start(
        Arc::new(|| {}),
        var("RUNECORD_API").unwrap_or_else(|| crate::api::DEFAULT_BASE.into()),
        var("RUNECORD_GATEWAY").unwrap_or_else(|| crate::gateway::DEFAULT_URL.into()),
    );
    h.cmds.send(Cmd::Login(token)).unwrap();

    let start = std::time::Instant::now();
    let mut offline_since = Some(start);
    let mut longest = Duration::ZERO;
    let (mut connects, mut drops, mut messages, mut errors) = (0u64, 0u64, 0u64, 0u64);
    while start.elapsed() < Duration::from_secs(secs) {
        match h.events.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Online(true)) => {
                connects += 1;
                if let Some(since) = offline_since.take() {
                    longest = longest.max(since.elapsed());
                }
            }
            Ok(Event::Online(false)) => {
                // Failed reconnects report offline again; only the first one is a drop.
                if offline_since.is_none() {
                    drops += 1;
                    offline_since = Some(std::time::Instant::now());
                }
            }
            Ok(Event::Message(_)) => messages += 1,
            Ok(Event::Error(e)) => {
                errors += 1;
                println!("error: {e}");
            }
            Ok(Event::LoginFailed(e)) => panic!("login failed: {e}"),
            Ok(Event::LoggedOut) => panic!("gateway rejected the token"),
            Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(e) => panic!("worker died: {e}"),
        }
        assert!(
            offline_since.is_none_or(|since| since.elapsed() < MAX_OUTAGE),
            "offline for {MAX_OUTAGE:?}"
        );
    }
    println!(
        "live soak {secs}s: {connects} connects, {drops} drops, longest outage {longest:.1?}, {messages} messages, {errors} errors"
    );
    assert!(connects > 0, "gateway never reported online");
}

#[test]
fn email_login_covers_plain_mfa_captcha_and_errors() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let log: Log = Arc::default();
    let base = rt.block_on(mock_http(log.clone()));
    let h = worker::start(Arc::new(|| {}), base, "ws://127.0.0.1:1".into());
    let next = |pred: &dyn Fn(&Event) -> bool| -> Event {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < end {
            if let Ok(ev) = h.events.recv_timeout(Duration::from_millis(100))
                && pred(&ev)
            {
                return ev;
            }
        }
        panic!("event not seen");
    };
    let failed = |e: &Event| matches!(e, Event::LoginFailed(_));
    let login = |email: &str| {
        h.cmds
            .send(Cmd::PasswordLogin {
                email: email.into(),
                password: "pw".into(),
            })
            .unwrap()
    };

    login("bad@x");
    let Event::LoginFailed(m) = next(&failed) else {
        unreachable!()
    };
    assert_eq!(m, "Login or password is invalid.");

    login("captcha@x");
    let Event::LoginFailed(m) = next(&failed) else {
        unreachable!()
    };
    assert!(m.contains("captcha"), "{m}");

    login("mfa@x");
    let Event::MfaRequired { ticket, totp, sms, .. } =
        next(&|e| matches!(e, Event::MfaRequired { .. }))
    else {
        unreachable!()
    };
    assert!(totp && sms && ticket == "tk");
    h.cmds
        .send(Cmd::SendSms {
            ticket: ticket.clone(),
        })
        .unwrap();
    next(&|e| *e == Event::SmsSent);
    h.cmds
        .send(Cmd::Mfa {
            kind: "totp".into(),
            ticket: ticket.clone(),
            code: "000000".into(),
        })
        .unwrap();
    let Event::LoginFailed(m) = next(&failed) else {
        unreachable!()
    };
    assert_eq!(m, "Invalid two-factor code");
    h.cmds
        .send(Cmd::Mfa {
            kind: "totp".into(),
            ticket,
            code: "123456".into(),
        })
        .unwrap();
    assert!(
        matches!(next(&|e| matches!(e, Event::LoggedIn { .. })), Event::LoggedIn { token, .. } if token == "good-token")
    );

    login("ann@x");
    next(&|e| matches!(e, Event::LoggedIn { .. }));
    let http = log.lock().unwrap().clone();
    assert!(
        http.iter()
            .filter(|l| l.contains("/auth/"))
            .all(|l| l.ends_with(" -")),
        "login must be unauthenticated: {http:?}"
    );
    assert!(
        !http.iter().any(|l| l.starts_with("BADHEADERS")),
        "{http:?}"
    );
}

#[test]
fn friends_profile_and_dm_endpoints_are_mocked_and_report_errors() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::Friends(_)));
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Friends(r) if r.len() == 3 && r[0].friend_id() == "2" && r.iter().any(|x| x.kind == 3 && x.friend_id() == "4")))
    );

    h.cmds
        .send(Cmd::Profile {
            user_id: "2".into(),
            guild_id: Some("100".into()),
            request: 1,
        })
        .unwrap();
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::Profile { user_id, .. } if user_id == "2"),
    );
    assert!(
        matches!(seen.last(), Some(Event::Profile { user_id, request: 1, user }) if user_id == "2" && user.bio.as_deref() == Some("Uses Rune.") && user.banner.as_deref() == Some("a_banner") && user.accent_color == Some(5814783) && user.profile.as_deref().is_some_and(|p| p.roles == ["Member", "Helper"] && p.mutual_guilds == ["100", "200"]))
    );

    h.cmds
        .send(Cmd::CreateDm {
            user_id: "2".into(),
        })
        .unwrap();
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::DmCreated { user_id, .. } if user_id == "2"),
    );
    assert!(
        matches!(seen.last(), Some(Event::DmCreated { channel, .. }) if channel.id == "70" && channel.recipients[0].id == "2")
    );

    h.cmds
        .send(Cmd::CreateGroupDm {
            user_ids: vec!["2".into(), "4".into()],
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::GroupDmCreated(_))).last(),
        Some(Event::GroupDmCreated(channel)) if channel.id == "71" && channel.kind == 3 && channel.recipients.len() == 2)
    );
    h.cmds
        .send(Cmd::AcceptFriendRequest {
            user_id: "4".into(),
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::FriendRequestAccepted(_))).last(),
        Some(Event::FriendRequestAccepted(id)) if id == "4")
    );
    h.cmds
        .send(Cmd::DeclineFriendRequest {
            user_id: "4".into(),
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::FriendRequestDeclined(_))).last(),
        Some(Event::FriendRequestDeclined(id)) if id == "4")
    );

    h.cmds
        .send(Cmd::Profile {
            user_id: "403".into(),
            guild_id: None,
            request: 2,
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::ProfileFailed { .. })).last(), Some(Event::ProfileFailed { error, .. }) if error.contains("403"))
    );
    h.cmds
        .send(Cmd::CreateDm {
            user_id: "403".into(),
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::DmFailed { .. })).last(), Some(Event::DmFailed { error, .. }) if error.contains("403"))
    );

    let http = http_log.lock().unwrap().clone();
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /users/@me/relationships") && l.ends_with("good-token")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /users/2/profile?with_mutual_guilds=true&with_mutual_friends=true&guild_id=100 good-token")),
        "profile request should include the selected guild context: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /guilds/100/roles good-token")),
        "profile role IDs should be resolved to names: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /users/2/profile") && l.ends_with("good-token")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("POST /users/@me/channels") && l.ends_with("good-token")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("BODY") && l.contains("recipient_id") && l.contains("\"2\"")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("BODY") && l.contains("\"recipients\":[\"2\",\"4\"]")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("BODY") && l.contains("\"type\":1")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("PUT /users/@me/relationships/4 ")),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("DELETE /users/@me/relationships/4 ")),
        "{http:?}"
    );
    assert!(
        !http.iter().any(|l| l.starts_with("BADHEADERS")),
        "{http:?}"
    );
}

#[test]
fn invalid_group_dm_recipient_lists_are_rejected_without_http() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Dms(_)));

    h.cmds
        .send(Cmd::CreateGroupDm {
            user_ids: vec!["2".into(), "2".into()],
        })
        .unwrap();
    assert!(matches!(
        recv_until(&h, |e| matches!(e, Event::GroupDmFailed(_))).last(),
        Some(Event::GroupDmFailed(error)) if error.contains("distinct recipients")
    ));

    let log = http_log.lock().unwrap().clone();
    assert!(
        !log.iter()
            .any(|line| line.starts_with("POST /users/@me/channels")),
        "invalid recipients must be rejected before sending: {log:?}"
    );
}

#[test]
fn load_older_fetches_the_page_before_a_message() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let base = rt.block_on(mock_http(Arc::default()));
    let h = worker::start(Arc::new(|| {}), base, "ws://127.0.0.1:1".into());
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    h.cmds
        .send(Cmd::LoadOlder {
            channel: "20".into(),
            before: "11".into(),
        })
        .unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < end {
        if let Ok(Event::Older {
            channel,
            messages,
            done,
        }) = h.events.recv_timeout(Duration::from_millis(100))
        {
            assert_eq!(channel, "20");
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].id, "10");
            assert!(done, "a short page means the start of history");
            return;
        }
    }
    panic!("no Older event");
}

/// The session's READY lists servers, DMs and friends, so logging in doesn't ask for them.
#[test]
fn login_takes_its_lists_from_ready() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let log: Log = Arc::default();
    let base = rt.block_on(mock_http(log.clone()));
    let gw_url = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            let mut comp = Compress::new(Compression::default(), true);
            zsend(&mut ws, &mut comp, json!({"op": 10, "d": {"heartbeat_interval": 60000}})).await;
            let _identify = ws.next().await;
            zsend(&mut ws, &mut comp, json!({"op": 0, "t": "READY", "s": 1, "d": {
                "session_id": "s", "resume_gateway_url": format!("ws://127.0.0.1:{port}"),
                "users": [{"id": "2", "username": "bob"}],
                "guilds": [{"id": "500", "properties": {"name": "From READY"}}],
                "private_channels": [{"id": "7", "type": 1, "recipient_ids": ["2"]}],
                "relationships": [{"id": "2", "type": 1}]
            }})).await;
            while ws.next().await.is_some() {}
        });
        format!("ws://127.0.0.1:{port}/?v=9&encoding=json&compress=zlib-stream")
    });
    let h = worker::start(Arc::new(|| {}), base, gw_url);
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::Online(true)));
    assert!(seen.iter().any(|e| matches!(e, Event::Guilds(g) if g.len() == 1 && g[0].name == "From READY")));
    assert!(seen.iter().any(|e| matches!(e, Event::Dms(c) if c.len() == 1 && c[0].recipients[0].username == "bob")));
    assert!(seen.iter().any(|e| matches!(e, Event::Friends(f) if f.len() == 1 && f[0].friend_id() == "2")));
    std::thread::sleep(Duration::from_millis(200));
    let asked: Vec<String> = log.lock().unwrap().iter().filter(|l| l.starts_with("GET ")).cloned().collect();
    assert!(asked.len() == 1 && asked[0].starts_with("GET /users/@me "), "{asked:?}");
}

/// A gateway that answers an op-14 member subscription with a SYNC list.
#[test]
fn member_list_subscription_round_trip() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let log: Log = Arc::default();
    let base = rt.block_on(mock_http(log.clone()));
    let seen: Log = Arc::default();
    let seen2 = seen.clone();
    let gw_url = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            let mut comp = Compress::new(Compression::default(), true);
            zsend(&mut ws, &mut comp, json!({"op": 10, "d": {"heartbeat_interval": 60000}})).await;
            let _identify = ws.next().await;
            zsend(&mut ws, &mut comp, json!({"op": 0, "t": "READY", "s": 1, "d": {"session_id": "s", "resume_gateway_url": format!("ws://127.0.0.1:{port}")}})).await;
            while let Some(Ok(frame)) = ws.next().await {
                let Ws::Text(txt) = frame else { continue };
                let v: Value = serde_json::from_str(txt.as_str()).unwrap();
                if v["op"] == 14 {
                    seen2.lock().unwrap().push(v["d"].to_string());
                    let sync = json!({"op": 0, "t": "GUILD_MEMBER_LIST_UPDATE", "s": 2, "d": {"guild_id": "100", "ops": [
                        {"op": "SYNC", "range": [0, 99], "items": [
                            {"group": {"id": "online", "count": 1}},
                            {"member": {"user": {"id": "2", "username": "bob"}, "presence": {"status": "online"}}}]}]}});
                    zsend(&mut ws, &mut comp, sync).await;
                }
            }
        });
        format!("ws://127.0.0.1:{port}/?v=9&encoding=json&compress=zlib-stream")
    });
    let h = worker::start(Arc::new(|| {}), base, gw_url);
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    // Wait for the gateway to be ready, then subscribe.
    let end = std::time::Instant::now() + Duration::from_secs(5);
    let mut subscribed = false;
    while std::time::Instant::now() < end {
        match h.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Online(true)) if !subscribed => {
                h.cmds
                    .send(Cmd::Members {
                        guild: "100".into(),
                        channel: "20".into(),
                    })
                    .unwrap();
                subscribed = true;
            }
            Ok(Event::Members { guild, items }) => {
                assert_eq!(guild, "100");
                assert_eq!(items.len(), 2);
                let sent = seen.lock().unwrap().clone();
                assert!(
                    sent[0].contains("\"guild_id\":\"100\"") && sent[0].contains("\"20\":[[0,99]]"),
                    "{sent:?}"
                );
                return;
            }
            _ => {}
        }
    }
    panic!("no member list");
}

/// Joins a call muted, then the connection drops. What voice states the client sends after that.
fn voice_after_a_drop(resumes: bool, moved: bool) -> Vec<Value> {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let base = rt.block_on(mock_http(Arc::default()));
    let sent: Arc<Mutex<Vec<(usize, Value)>>> = Arc::default();
    let record = sent.clone();
    let gw_url = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            for conn in 0usize.. {
                let (sock, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
                let mut comp = Compress::new(Compression::default(), true);
                zsend(&mut ws, &mut comp, json!({"op": 10, "d": {"heartbeat_interval": 60000}})).await;
                let first: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
                if first["op"] == 6 && !resumes {
                    zsend(&mut ws, &mut comp, json!({"op": 9, "d": false})).await;
                    continue;
                } else if first["op"] == 6 {
                    zsend(&mut ws, &mut comp, json!({"op": 0, "t": "RESUMED", "s": 9, "d": {}})).await;
                } else {
                    let session = format!("s{conn}");
                    zsend(&mut ws, &mut comp, json!({"op": 0, "t": "READY", "s": 1, "d": {"session_id": session, "resume_gateway_url": format!("ws://127.0.0.1:{port}"), "user": {"id": "1"}}})).await;
                    // The lost session is still listed, and perhaps a phone took the call over.
                    let mut states = Vec::new();
                    if conn > 0 {
                        states.push(json!({"channel_id": "12", "user_id": "1", "session_id": "s0"}));
                    }
                    if conn > 0 && moved {
                        states.push(json!({"channel_id": "12", "user_id": "1", "session_id": "phone"}));
                    }
                    zsend(&mut ws, &mut comp, json!({"op": 0, "t": "READY_SUPPLEMENTAL", "s": 2, "d": {"guilds": [{"id": "100", "voice_states": states}]}})).await;
                }
                while let Some(Ok(frame)) = ws.next().await {
                    let Ws::Text(txt) = frame else { continue };
                    let v: Value = serde_json::from_str(txt.as_str()).unwrap();
                    if v["op"] == 4 {
                        record.lock().unwrap().push((conn, v["d"].clone()));
                        if conn == 0 {
                            break;
                        }
                    }
                }
            }
        });
        format!("ws://127.0.0.1:{port}/?v=9&encoding=json&compress=zlib-stream")
    });
    let h = worker::start(Arc::new(|| {}), base, gw_url);
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Online(true)));
    h.cmds.send(Cmd::VoiceStateUpdate { guild: Some("100".into()), channel: Some("12".into()), self_mute: true, self_deaf: false, self_video: false }).unwrap();
    recv_until(&h, |e| matches!(e, Event::Online(false)));
    recv_until(&h, |e| matches!(e, Event::Online(true)));
    std::thread::sleep(Duration::from_millis(400));
    sent.lock().unwrap().iter().filter(|(conn, _)| *conn > 0).map(|(_, v)| v.clone()).collect()
}

#[test]
fn a_call_outlives_a_reconnect() {
    assert!(voice_after_a_drop(true, false).is_empty(), "a resumed session is still in the call");
    let again = json!({"guild_id": "100", "channel_id": "12", "self_mute": true, "self_deaf": false, "self_video": false});
    assert_eq!(voice_after_a_drop(false, false), [again]);
    assert!(voice_after_a_drop(false, true).is_empty(), "a phone has taken the call over");
}

async fn zsend_sink<K>(ws: &mut K, c: &mut Compress, v: Value)
where
    K: futures_util::Sink<Ws> + Unpin,
{
    let s = v.to_string();
    let mut out = Vec::with_capacity(s.len() * 2 + 256);
    c.compress_vec(s.as_bytes(), &mut out, FlushCompress::Sync)
        .unwrap();
    let _ = ws.send(Ws::binary(out)).await;
}

/// Gateway that misbehaves in a rotating way: drop, op 7, op 9 (both kinds), close 4009 and a zombie
/// that never acks. Streams messages while alive. Logs the first client op for every connection.
async fn chaos_gateway(log: Log) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut seq = 0u64;
        for conn in 0u64.. {
            let (sock, _) = listener.accept().await.unwrap();
            let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else {
                continue;
            };
            let mut comp = Compress::new(Compression::default(), true);
            zsend(
                &mut ws,
                &mut comp,
                json!({"op": 10, "d": {"heartbeat_interval": 150}}),
            )
            .await;
            let Some(Ok(first)) = ws.next().await else {
                continue;
            };
            let first: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
            log.lock()
                .unwrap()
                .push(format!("conn{conn} op{}", first["op"]));
            if first["op"] == 2 {
                seq += 1;
                let d = json!({"session_id": format!("s{conn}"), "resume_gateway_url": format!("ws://127.0.0.1:{port}")});
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "READY", "s": seq, "d": d}),
                )
                .await;
            } else {
                seq += 1;
                zsend(
                    &mut ws,
                    &mut comp,
                    json!({"op": 0, "t": "RESUMED", "s": seq, "d": {}}),
                )
                .await;
            }
            let kind = conn % 6;
            let zombie = kind == 5;
            let (mut sink, mut stream) = ws.split();
            let (btx, mut brx) = tokio::sync::mpsc::unbounded_channel::<()>();
            let reader = tokio::spawn(async move {
                while let Some(Ok(m)) = stream.next().await {
                    if let Ok(t) = m.to_text()
                        && serde_json::from_str::<Value>(t).is_ok_and(|v| v["op"] == 1)
                    {
                        let _ = btx.send(());
                    }
                }
            });
            let end = tokio::time::Instant::now() + Duration::from_millis(400);
            let mut tick = tokio::time::interval(Duration::from_millis(25));
            while tokio::time::Instant::now() < end {
                tokio::select! {
                    Some(()) = brx.recv() => {
                        if !zombie { zsend_sink(&mut sink, &mut comp, json!({"op": 11})).await; }
                    }
                    _ = tick.tick() => {
                        seq += 1;
                        zsend_sink(&mut sink, &mut comp, json!({"op": 0, "t": "MESSAGE_CREATE", "s": seq, "d": msg(&format!("{}", 1000 + seq), "20", "soak")})).await;
                    }
                }
            }
            reader.abort();
            let mut ws = sink;
            match kind {
                0 => drop(ws),
                1 => zsend_sink(&mut ws, &mut comp, json!({"op": 7, "d": null})).await,
                2 => zsend_sink(&mut ws, &mut comp, json!({"op": 9, "d": true})).await,
                3 => zsend_sink(&mut ws, &mut comp, json!({"op": 9, "d": false})).await,
                4 => {
                    let _ = ws
                        .send(Ws::Close(Some(
                            tokio_tungstenite::tungstenite::protocol::CloseFrame {
                                code: 4009.into(),
                                reason: "".into(),
                            },
                        )))
                        .await;
                }
                _ => {}
            }
            // Give the client a moment to notice before the socket goes away.
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    format!("ws://127.0.0.1:{port}/?v=9&encoding=json&compress=zlib-stream")
}

/// Chaos soak against the mock. Length: SOAK_SECS (default 15). For the real 30 minutes:
/// `SOAK_SECS=1800 cargo test soak -- --ignored --nocapture`
#[test]
#[ignore]
fn soak_survives_reconnect_chaos() {
    let secs: u64 = std::env::var("SOAK_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(15);
    let http_log: Log = Default::default();
    let gw_log: Log = Default::default();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (base, gw) = rt.block_on(async {
        (
            mock_http(http_log.clone()).await,
            chaos_gateway(gw_log.clone()).await,
        )
    });
    let h = worker::start(Arc::new(|| {}), base, gw);
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();

    let (mut msgs, mut online, mut offline) = (0u64, 0u64, 0u64);
    let mut last_msg = std::time::Instant::now();
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        match h.events.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Message(_)) => {
                msgs += 1;
                last_msg = std::time::Instant::now();
            }
            Ok(Event::Online(true)) => online += 1,
            Ok(Event::Online(false)) => offline += 1,
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(e) => panic!("worker died: {e}"),
        }
        assert!(
            last_msg.elapsed() < Duration::from_secs(20)
                || start.elapsed() < Duration::from_secs(20),
            "no messages for 20s"
        );
    }
    let log = gw_log.lock().unwrap().clone();
    let resumes = log.iter().filter(|l| l.ends_with("op6")).count();
    let identifies = log.iter().filter(|l| l.ends_with("op2")).count();
    println!(
        "soak {secs}s: {msgs} messages, {online} online, {offline} offline, {identifies} identifies, {resumes} resumes, {} conns",
        log.len()
    );
    assert!(
        msgs > 0 && online >= 2 && resumes >= 1 && identifies >= 2,
        "{log:?}"
    );
    assert!(
        last_msg.elapsed() < Duration::from_secs(20),
        "stalled at the end"
    );
}

#[test]
fn image_fetch_is_restricted_to_the_cdn_and_capped() {
    assert!(worker::is_cdn(
        "https://cdn.discordapp.com/avatars/1/a.png?size=64"
    ));
    assert!(worker::is_cdn(
        "https://media.discordapp.net/attachments/1/2/a.png?width=8"
    ));
    for bad in [
        "http://cdn.discordapp.com/a.png",
        "https://evil.example/a.png",
        "https://cdn.discordapp.com.evil.example/a.png",
        "https://cdn.discordapp.com@evil.example/a.png",
        "file:///etc/passwd",
    ] {
        assert!(!worker::is_cdn(bad), "{bad}");
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let n = s.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let resp: Vec<u8> = if req.starts_with("GET /ok") {
                    b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\nPNG!"
                        .to_vec()
                } else if req.starts_with("GET /big") {
                    b"HTTP/1.1 200 OK\r\ncontent-length: 99999999\r\nconnection: close\r\n\r\n"
                        .to_vec()
                } else {
                    b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_vec()
                };
                s.write_all(&resp).await.unwrap();
            }
        });
        let base = format!("http://127.0.0.1:{port}");
        assert_eq!(
            worker::fetch_bytes(&format!("{base}/ok")).await.as_deref(),
            Some(&b"PNG!"[..])
        );
        assert!(worker::fetch_bytes(&format!("{base}/big")).await.is_none());
        assert!(
            worker::fetch_bytes(&format!("{base}/missing"))
                .await
                .is_none()
        );
    });
}

#[test]
fn edit_and_delete_over_rest_and_gateway() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    // The mock gateway's second connection edits then deletes message 15.
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::MessageDelete { id, .. } if id == "15"),
    );
    assert!(seen.iter().any(|e| matches!(e, Event::Typing { channel, user, name: Some(n) } if channel == "20" && user == "2" && n == "Bobby")), "{seen:#?}");
    h.cmds
        .send(Cmd::Typing {
            channel: "20".into(),
        })
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !http_log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.starts_with("POST /channels/20/typing"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "typing POST never arrived"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(seen.iter().any(|e| matches!(e, Event::MessageUpdate { id, content: Some(c), edited: Some(_), pinned: Some(true), embeds: None, .. } if id == "15" && c == "after resume!")), "{seen:#?}");
    assert!(seen.iter().any(|e| matches!(e, Event::PinsChanged(channel) if channel == "20")), "{seen:#?}");
    let unicode = Emoji {
        id: None,
        name: Some("👍".into()),
        animated: false,
    };
    assert!(seen.iter().any(|e| matches!(e, Event::Reaction { message, emoji, user, add: true, .. } if message == "11" && emoji == &unicode && user == "1")), "missing unicode reaction add");
    assert!(seen.iter().any(|e| matches!(e, Event::Reaction { message, emoji, user, add: false, .. } if message == "11" && emoji == &unicode && user == "1")), "missing unicode reaction remove");

    h.cmds
        .send(Cmd::EditMessage {
            channel: "20".into(),
            id: "11".into(),
            content: "first (edited)".into(),
            keep: Some(vec!["7".into()]),
        })
        .unwrap();
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::MessageUpdate { id, .. } if id == "11"),
    );
    assert!(
        matches!(seen.last(), Some(Event::MessageUpdate { content: Some(c), edited: Some(_), .. }) if c == "first (edited)")
    );

    let edit = http_log.lock().unwrap().iter().filter_map(|l| l.strip_prefix("BODY ")).next_back()
        .map(|b| serde_json::from_str::<Value>(b).unwrap());
    assert_eq!(edit, Some(json!({"content": "first (edited)", "attachments": [{"id": "7"}]})));

    // A cancelled upload reports nothing; the one after it is unaffected.
    for (nonce, content) in [("cancelled", "stall-upload"), ("kept", "caption")] {
        h.cmds
            .send(Cmd::Send {
                channel: "20".into(),
                content: content.into(),
                nonce: nonce.into(),
                reply_to: None,
                files: vec![crate::worker::UploadFile {
                    source: crate::worker::FileSource::Memory(b"PNG-DATA".to_vec().into()),
                    filename: "preview.png".into(),
                    content_type: "image/png".into(),
                }],
                max_file_bytes: 1024,
                max_total_bytes: 1024,
                extra: Value::Null,
            })
            .unwrap();
        if nonce == "cancelled" {
            std::thread::sleep(Duration::from_millis(100));
            h.cmds.send(Cmd::CancelSend { nonce: nonce.into() }).unwrap();
            std::thread::sleep(Duration::from_millis(700));
        }
    }
    let seen = recv_until(&h, |e| matches!(e, Event::Sent { nonce, .. } if nonce == "kept"));
    assert!(!seen.iter().any(|e| matches!(e,
        Event::Sent { nonce, .. } | Event::SendFailed { nonce, .. } if nonce == "cancelled")));

    h.cmds
        .send(Cmd::DeleteMessage {
            channel: "20".into(),
            id: "11".into(),
        })
        .unwrap();
    recv_until(
        &h,
        |e| matches!(e, Event::MessageDelete { id, .. } if id == "11"),
    );
    let http = http_log.lock().unwrap().clone();
    assert!(
        http.iter()
            .any(|l| l.starts_with("PATCH /channels/20/messages/11"))
            && http
                .iter()
                .any(|l| l.starts_with("DELETE /channels/20/messages/11")),
        "{http:?}"
    );
}

#[test]
fn link_previews_and_server_folders_arrive_over_the_gateway() {
    let (h, _, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::MessageDelete { id, .. } if id == "15"),
    );
    assert!(
        seen.iter().any(|e| matches!(e, Event::MessageUpdate { id, content: None, embeds: Some(embeds), .. }
            if id == "16" && embeds[0].kind.as_deref() == Some("video") && embeds[0].video.is_some())),
        "{seen:#?}"
    );
    let layouts: Vec<Vec<&str>> = seen
        .iter()
        .filter_map(|e| match e {
            Event::GuildFolders(folders) => {
                Some(folders.iter().filter_map(|f| f.name.as_deref()).collect())
            }
            _ => None,
        })
        .collect();
    assert_eq!(layouts, [vec!["Work"], vec!["Games"]]);
}

#[test]
fn reactions_use_the_encoded_emoji_path() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Dms(_)));
    let unicode = Emoji {
        id: None,
        name: Some("👍".into()),
        animated: false,
    };
    let custom = Emoji {
        id: Some("5".into()),
        name: Some("wave".into()),
        animated: false,
    };
    h.cmds
        .send(Cmd::React {
            channel: "20".into(),
            message: "11".into(),
            emoji_key: unicode.api_key(),
            add: true,
        })
        .unwrap();
    h.cmds
        .send(Cmd::React {
            channel: "20".into(),
            message: "11".into(),
            emoji_key: custom.api_key(),
            add: false,
        })
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let http = http_log.lock().unwrap().clone();
        let put = http
            .iter()
            .any(|l| l.starts_with("PUT /channels/20/messages/11/reactions/%F0%9F%91%8D/@me"));
        let del = http
            .iter()
            .any(|l| l.starts_with("DELETE /channels/20/messages/11/reactions/wave:5/@me"));
        if put && del {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{http:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn guild_custom_emoji_inventory_is_mock_loaded() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Dms(_)));
    h.cmds
        .send(Cmd::FetchGuildEmojis {
            guild: "100".into(),
        })
        .unwrap();
    let seen = recv_until(
        &h,
        |e| matches!(e, Event::GuildEmojis { guild, .. } if guild == "100"),
    );
    assert!(
        matches!(seen.last(), Some(Event::GuildEmojis { result: Ok(emojis), .. }) if emojis == &[
            Emoji { id: Some("501".into()), name: Some("wave".into()), animated: false },
            Emoji { id: Some("502".into()), name: Some("party".into()), animated: true },
        ])
    );
    assert!(
        http_log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("GET /guilds/100/emojis "))
    );
    h.cmds
        .send(Cmd::FetchGuildEmojis {
            guild: "404".into(),
        })
        .unwrap();
    let failed = recv_until(
        &h,
        |e| matches!(e, Event::GuildEmojis { guild, .. } if guild == "404"),
    );
    assert!(matches!(
        failed.last(),
        Some(Event::GuildEmojis { result: Err(_), .. })
    ));
}

#[test]
fn search_pins_and_jump_use_mock_rest_endpoints() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Dms(_)));

    h.cmds
        .send(Cmd::Search {
            target: SearchTarget::Guild("100".into()),
            params: format!("content={}", crate::model::percent_encode("release notes & café")),
            request: 7,
        })
        .unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::SearchResults { request: 7, .. }));
    assert!(
        matches!(seen.last(), Some(Event::SearchResults { target: SearchTarget::Guild(guild), messages, .. })
        if guild == "100" && messages.len() == 2 && messages[1].channel_id == "22")
    );

    h.cmds
        .send(Cmd::Search {
            target: SearchTarget::Guild("100".into()),
            params: format!("content={}", crate::model::percent_encode("forbidden")),
            request: 8,
        })
        .unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::SearchFailed { request: 8, .. }));
    assert!(
        matches!(seen.last(), Some(Event::SearchFailed { error, .. }) if error.contains("HTTP 403"))
    );

    h.cmds
        .send(Cmd::Search {
            target: SearchTarget::Guild("100".into()),
            params: format!("content={}", crate::model::percent_encode("retry")),
            request: 12,
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::SearchResults { request: 12, .. })).last(),
        Some(Event::SearchResults { messages, .. }) if messages.len() == 2)
    );

    h.cmds
        .send(Cmd::Search {
            target: SearchTarget::Channel("7".into()),
            params: format!("content={}", crate::model::percent_encode("private topic & café")),
            request: 14,
        })
        .unwrap();
    assert!(matches!(
        recv_until(&h, |e| matches!(e, Event::SearchResults { request: 14, .. })).last(),
        Some(Event::SearchResults { target: SearchTarget::Channel(channel), messages, .. })
            if channel == "7" && messages.len() == 1 && messages[0].content == "DM result"
    ));
    h.cmds
        .send(Cmd::Search {
            target: SearchTarget::Channel("8".into()),
            params: format!("content={}", crate::model::percent_encode("private topic")),
            request: 15,
        })
        .unwrap();
    assert!(matches!(
        recv_until(&h, |e| matches!(e, Event::SearchFailed { request: 15, .. })).last(),
        Some(Event::SearchFailed { target: SearchTarget::Channel(channel), error, .. })
            if channel == "8" && error.contains("HTTP 403")
    ));

    h.cmds
        .send(Cmd::Pins {
            channel: "20".into(),
            request: 9,
        })
        .unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::Pins { request: 9, .. }));
    assert!(
        matches!(seen.last(), Some(Event::Pins { channel, messages, .. })
        if channel == "20" && messages.len() == 2 && messages[0].content == "pinned hit" && messages[1].content == "older pin")
    );
    h.cmds
        .send(Cmd::Pins {
            channel: "21".into(),
            request: 10,
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::Pins { request: 10, .. })).last(),
        Some(Event::Pins { messages, .. }) if messages.is_empty())
    );
    h.cmds
        .send(Cmd::Pins {
            channel: "22".into(),
            request: 13,
        })
        .unwrap();
    assert!(
        matches!(recv_until(&h, |e| matches!(e, Event::PinsFailed { request: 13, .. })).last(),
        Some(Event::PinsFailed { error, .. }) if error.contains("HTTP 403"))
    );

    h.cmds
        .send(Cmd::OpenAround {
            channel: "20".into(),
            message: "12".into(),
            request: 11,
        })
        .unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::Around { request: 11, .. }));
    assert!(
        matches!(seen.last(), Some(Event::Around { messages, message, .. })
        if message == "12" && messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>() == ["11", "12", "13"])
    );

    let http = http_log.lock().unwrap().clone();
    assert!(
        http.iter().any(|l| l.starts_with(
            "GET /guilds/100/messages/search?content=release%20notes%20%26%20caf%C3%A9 good-token"
        )),
        "{http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /guilds/100/messages/search?content=forbidden good-token")),
        "{http:?}"
    );
    assert!(
        http.iter().any(|l| l.starts_with(
            "GET /channels/7/messages/search?content=private%20topic%20%26%20caf%C3%A9 good-token"
        )),
        "DM query is encoded and scoped to the channel: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l
                .starts_with("GET /channels/8/messages/search?content=private%20topic good-token")),
        "DM search errors come from the channel endpoint: {http:?}"
    );
    assert_eq!(
        http.iter()
            .filter(|l| l.starts_with("GET /guilds/100/messages/search?content=retry good-token"))
            .count(),
        2,
        "a 429 is retried once: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /channels/20/messages/pins?limit=50 good-token")),
        "{http:?}"
    );
    assert!(
        http.iter().any(|l| l.starts_with(
            "GET /channels/20/messages/pins?limit=50&before=2026-12-20T06%3A00%3A00.000000%2B00%3A00 good-token"
        )),
        "pin pagination must use the last pinned_at cursor: {http:?}"
    );
    assert!(
        http.iter()
            .any(|l| l.starts_with("GET /channels/20/messages?around=12&limit=50 good-token")),
        "{http:?}"
    );
}

#[test]
fn pin_and_unpin_use_mock_rest_and_surface_permission_failures() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Dms(_)));

    h.cmds
        .send(Cmd::SetPin {
            channel: "20".into(),
            message: "12".into(),
            pinned: true,
        })
        .unwrap();
    h.cmds
        .send(Cmd::SetPin {
            channel: "20".into(),
            message: "12".into(),
            pinned: false,
        })
        .unwrap();
    h.cmds
        .send(Cmd::SetPin {
            channel: "22".into(),
            message: "12".into(),
            pinned: true,
        })
        .unwrap();
    h.cmds
        .send(Cmd::SetPin {
            channel: "22".into(),
            message: "12".into(),
            pinned: false,
        })
        .unwrap();

    let mut outcomes = Vec::new();
    for _ in 0..4 {
        outcomes.extend(recv_until(&h, |e| {
            matches!(e, Event::PinUpdated { .. })
                || matches!(e, Event::Error(message) if message.contains("Pin failed") || message.contains("Unpin failed"))
        }));
    }
    let outcomes: Vec<_> = outcomes
        .into_iter()
        .filter(|e| {
            matches!(e, Event::PinUpdated { .. })
                || matches!(e, Event::Error(message) if message.contains("Pin failed") || message.contains("Unpin failed"))
        })
        .collect();
    assert_eq!(outcomes.len(), 4);
    assert!(outcomes.iter().any(|e| matches!(e, Event::Error(message) if message.contains("Pin failed"))));
    assert!(outcomes.iter().any(|e| matches!(e, Event::Error(message) if message.contains("Unpin failed"))));
    assert_eq!(outcomes.iter().filter(|e| matches!(e, Event::PinUpdated { .. })).count(), 2);

    let log = http_log.lock().unwrap().clone();
    assert!(
        log.iter()
            .any(|line| line.starts_with("PUT /channels/20/messages/pins/12 good-token")),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|line| line.starts_with("DELETE /channels/20/messages/pins/12 good-token")),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|line| line.starts_with("PUT /channels/22/messages/pins/12 good-token")),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|line| line.starts_with("DELETE /channels/22/messages/pins/12 good-token")),
        "{log:?}"
    );
}

#[test]
fn slash_commands_are_listed_and_run_over_rest() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Dms(_)));
    h.cmds
        .send(Cmd::CommandIndex(IndexSource::Guild("100".into())))
        .unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::CommandIndex { .. }));
    let Some(Event::CommandIndex {
        result: Ok(commands),
        ..
    }) = seen.last()
    else {
        panic!("{seen:#?}");
    };
    assert_eq!(
        (commands[0].path.as_str(), commands[0].app_name.as_str()),
        ("ping", "ModBot")
    );

    let interaction = |nonce: &str, marker: &str, files: Vec<UploadFile>| Cmd::Interaction {
        payload: json!({"type": 2, "nonce": nonce, "marker": marker}),
        files,
        nonce: nonce.into(),
        max_file_bytes: 1024,
        max_total_bytes: 1024,
    };
    let file = UploadFile {
        source: FileSource::Memory(Arc::from(&b"data"[..])),
        filename: "a.txt".into(),
        content_type: "text/plain".into(),
    };
    for cmd in [
        interaction("1", "plain", vec![]),
        interaction("2", "upload", vec![file]),
        interaction("3", "forbidden", vec![]),
    ] {
        h.cmds.send(cmd).unwrap();
    }
    let seen = recv_until(&h, |e| matches!(e, Event::Interaction(_)));
    assert!(
        matches!(seen.last(), Some(Event::Interaction(InteractionUpdate::Failed { nonce: Some(n), reason, .. }))
            if n == "3" && reason.contains("403")),
        "{seen:#?}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let log = loop {
        let log = http_log.lock().unwrap().join("\n");
        if log.matches("POST /interactions good-token").count() == 3 {
            break log;
        }
        assert!(std::time::Instant::now() < deadline, "{log}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(log.contains(r#""marker":"plain""#), "{log}");
    assert!(log.contains(r#"name="files[0]"; filename="a.txt""#), "{log}");
    assert!(log.contains(r#"name="payload_json""#), "{log}");
    assert!(!log.contains("BADHEADERS"), "{log}");
}

#[test]
fn gif_search_asks_discord_for_small_gifs() {
    let (h, http_log, _) = setup();
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    recv_until(&h, |e| matches!(e, Event::Dms(_)));
    h.cmds.send(Cmd::GifSearch("happy cat".into())).unwrap();
    let seen = recv_until(&h, |e| matches!(e, Event::Gifs { .. }));
    assert!(
        matches!(seen.last(), Some(Event::Gifs { query, result: Ok(gifs) })
            if query == "happy cat" && gifs.len() == 1 && gifs[0].url == "https://klipy.com/gifs/wave"),
        "{seen:#?}"
    );
    let log = http_log.lock().unwrap().join("\n");
    assert!(
        log.contains(
            "GET /gifs/search?q=happy+cat&media_format=tinygif&locale=en-US&limit=20 good-token"
        ),
        "{log}"
    );
    assert!(!log.contains("BADHEADERS"), "{log}");
}

/// Logging out drops the worker's handle: the account's gateway connection must close with it.
#[test]
fn dropping_the_handle_closes_the_gateway() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let log: Log = Arc::default();
    let base = rt.block_on(mock_http(log.clone()));
    let (up, connected) = std::sync::mpsc::channel();
    let gateway = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            let mut comp = Compress::new(Compression::default(), true);
            zsend(&mut ws, &mut comp, json!({"op": 10, "d": {"heartbeat_interval": 60000}})).await;
            let _identify = ws.next().await;
            up.send("connected").unwrap();
            while let Some(Ok(_)) = ws.next().await {}
            up.send("closed").unwrap();
        });
        format!("ws://127.0.0.1:{port}/?v=9&encoding=json&compress=zlib-stream")
    });
    let h = worker::start(Arc::new(|| {}), base, gateway);
    h.cmds.send(Cmd::Login("good-token".into())).unwrap();
    let wait = Duration::from_secs(5);
    assert_eq!(connected.recv_timeout(wait), Ok("connected"));
    drop(h);
    assert_eq!(connected.recv_timeout(wait), Ok("closed"));
}
