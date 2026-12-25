//! Gateway connection: hello, heartbeat, identify/resume, dispatch, reconnect with backoff.

use crate::folders::{self, GuildFolder};
use crate::guild::{self, GuildUpdate};
use crate::model::{
    Attachment, Channel, Embed, MemberItem, Message, ReadState, Relationship, apply_member_ops,
};
use crate::slash::{Choice, InteractionUpdate};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// Inflates a `compress=zlib-stream` gateway: one zlib stream for the whole connection, with each
/// message ending in a `00 00 ff ff` sync-flush marker and possibly split over several frames.
pub struct Inflater {
    d: flate2::Decompress,
    buf: Vec<u8>,
}

impl Inflater {
    pub fn new() -> Self {
        Self {
            d: flate2::Decompress::new(true),
            buf: Vec::new(),
        }
    }

    /// Feeds one binary frame. Returns the full message once its marker arrives.
    pub fn push(&mut self, data: &[u8]) -> Result<Option<String>, String> {
        self.buf.extend_from_slice(data);
        if !self.buf.ends_with(&[0x00, 0x00, 0xff, 0xff]) {
            return Ok(None);
        }
        let input = std::mem::take(&mut self.buf);
        let mut rest = &input[..];
        let mut out = Vec::with_capacity(input.len() * 4);
        loop {
            if out.capacity() - out.len() < 4096 {
                out.reserve(64 * 1024);
            }
            let (in0, out0) = (self.d.total_in(), self.d.total_out());
            self.d
                .decompress_vec(rest, &mut out, flate2::FlushDecompress::Sync)
                .map_err(|e| format!("zlib: {e}"))?;
            rest = &rest[(self.d.total_in() - in0) as usize..];
            // Done once all input is used and zlib stopped with room to spare (nothing pending).
            if rest.is_empty() && out.capacity() > out.len() {
                break;
            }
            if self.d.total_in() == in0 && self.d.total_out() == out0 {
                break;
            }
        }
        String::from_utf8(out)
            .map(Some)
            .map_err(|e| format!("utf8: {e}"))
    }
}

pub const DEFAULT_URL: &str = "wss://gateway.discord.gg/?v=9&encoding=json&compress=zlib-stream";

#[derive(Debug, Clone, PartialEq)]
pub enum GatewayEvent {
    Connected,
    Disconnected(String),
    Ready {
        private_channels: Vec<Channel>,
        read_states: Vec<ReadState>,
        /// Every server's channel list, so all of them are searchable without opening each.
        guild_channels: Vec<(String, Vec<Channel>)>,
    },
    GuildChannelUpsert {
        guild: String,
        channel: Channel,
    },
    GuildChannelDelete {
        guild: String,
        id: String,
    },
    MessageCreate(Box<Message>),
    /// Partial update: only the fields Discord sent are Some. Link previews arrive this way,
    /// as `embeds` with nothing else, a moment after the message.
    MessageUpdate {
        channel: String,
        id: String,
        content: Option<String>,
        edited: Option<String>,
        pinned: Option<bool>,
        embeds: Option<Vec<Embed>>,
        /// Clears "thinking" when a deferred application reply arrives.
        flags: Option<u64>,
        attachments: Option<Vec<Attachment>>,
    },
    /// The session id interactions are sent from.
    Session(String),
    Interaction(InteractionUpdate),
    /// A server's application commands changed.
    CommandIndexStale {
        guild: String,
    },
    /// The server list layout, from READY or a settings change.
    GuildFolders(Vec<GuildFolder>),
    PinsChanged {
        channel: String,
    },
    MessageDelete {
        channel: String,
        id: String,
    },
    DmChannelCreate(Channel),
    DmChannelDelete {
        id: String,
    },
    Reaction {
        channel: String,
        message: String,
        emoji: crate::model::Emoji,
        user: String,
        add: bool,
    },
    Typing {
        channel: String,
        user: String,
        name: Option<String>,
    },
    Members {
        guild: String,
        items: Vec<MemberItem>,
    },
    RelationshipAdd(Relationship),
    RelationshipUpdate(Relationship),
    RelationshipRemove(String),
    ThreadCreate(Channel),
    ThreadUpdate(Channel),
    ThreadDelete {
        id: String,
        parent: Option<String>,
    },
    ThreadListSync {
        guild: String,
        channel_ids: Option<Vec<String>>,
        threads: Vec<Channel>,
    },
    /// The token was rejected (close 4004).
    AuthFailed,
    Guild(GuildUpdate),
}

/// Requests from the UI to the live connection.
#[derive(Debug, Clone, PartialEq)]
pub enum GwCmd {
    /// Ask for the member list of a guild, as seen from one of its channels.
    SubscribeMembers { guild: String, channel: String },
}

fn subscribe_payload(guild: &str, channel: &str) -> Value {
    json!({
        "op": 14,
        "d": {
            "guild_id": guild,
            "typing": true,
            "threads": true,
            "activities": true,
            "members": [],
            "channels": { channel: [[0, 99]] },
        }
    })
}

/// READY fields vary between client/API versions; keep valid entries and ignore partial ones.
#[allow(clippy::type_complexity)]
fn parse_ready(data: &Value) -> (Vec<Channel>, Vec<ReadState>, Vec<(String, Vec<Channel>)>) {
    let private_channels = data["private_channels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value::<Channel>(v.clone()).ok())
        .filter(|c| !c.id.is_empty())
        .collect();
    let read_states = data["read_state"]["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value::<ReadState>(v.clone()).ok())
        .filter(|r| !r.channel_id.is_empty())
        .collect();
    // Borrowing deserialization: a user's READY carries every channel of every server.
    let guild_channels = data["guilds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            let id = g["id"].as_str().filter(|id| !id.is_empty())?;
            let mut channels: Vec<Channel> = g["channels"]
                .as_array()?
                .iter()
                .filter_map(|v| Channel::deserialize(v).ok())
                .filter(|c| !c.id.is_empty() && c.is_listed())
                .collect();
            channels.sort_by_key(|c| c.position);
            Some((id.to_owned(), channels))
        })
        .collect();
    (private_channels, read_states, guild_channels)
}

fn relationship_event(kind: &str, data: &Value) -> Option<GatewayEvent> {
    match kind {
        "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
            data["id"].as_str().filter(|id| !id.is_empty())?;
            data["type"]
                .as_u64()
                .filter(|kind| *kind <= u8::MAX as u64)?;
            let relationship: Relationship = serde_json::from_value(data.clone()).ok()?;
            if kind == "RELATIONSHIP_ADD" {
                Some(GatewayEvent::RelationshipAdd(relationship))
            } else {
                Some(GatewayEvent::RelationshipUpdate(relationship))
            }
        }
        "RELATIONSHIP_REMOVE" => data["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(|id| GatewayEvent::RelationshipRemove(id.to_owned())),
        _ => None,
    }
}

fn parse_message_update(data: &Value) -> Option<GatewayEvent> {
    Some(GatewayEvent::MessageUpdate {
        channel: data["channel_id"].as_str()?.to_owned(),
        id: data["id"].as_str()?.to_owned(),
        content: data["content"].as_str().map(str::to_owned),
        edited: data["edited_timestamp"].as_str().map(str::to_owned),
        pinned: data["pinned"].as_bool(),
        embeds: data
            .get("embeds")
            .and_then(|embeds| Vec::<Embed>::deserialize(embeds).ok()),
        flags: data["flags"].as_u64(),
        attachments: data
            .get("attachments")
            .and_then(|attachments| Vec::<Attachment>::deserialize(attachments).ok()),
    })
}

/// Why Discord says an interaction failed.
fn failure_reason(code: Option<u64>) -> &'static str {
    match code {
        Some(2) => "the application didn't respond",
        Some(11) => "age-restricted commands aren't allowed here",
        Some(12) => "your account doesn't meet the server's verification level",
        Some(13) => "you don't have permission to use it",
        _ => "Discord reported a failure",
    }
}

/// Events about the interactions this session created.
fn parse_interaction_dispatch(kind: &str, data: &Value) -> Option<InteractionUpdate> {
    let id = data["id"].as_str().map(str::to_owned);
    let nonce = match &data["nonce"] {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    Some(match kind {
        "INTERACTION_CREATE" => InteractionUpdate::Created {
            id: id?,
            nonce: nonce?,
        },
        "INTERACTION_SUCCESS" => InteractionUpdate::Succeeded { id, nonce },
        "INTERACTION_FAILURE" => InteractionUpdate::Failed {
            id,
            nonce,
            reason: failure_reason(data["reason_code"].as_u64()).into(),
        },
        "INTERACTION_MODAL_CREATE" => InteractionUpdate::Form { id, nonce },
        "APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE" => InteractionUpdate::Choices {
            nonce: nonce?,
            choices: Vec::<Choice>::deserialize(&data["choices"]).ok()?,
        },
        _ => return None,
    })
}

/// Folders from a base64 settings proto, unless it doesn't carry them.
fn folders_event(proto: &Value, partial: bool) -> Option<GatewayEvent> {
    folders::from_settings_proto(proto.as_str()?, partial).map(GatewayEvent::GuildFolders)
}

/// Decode thread lifecycle dispatches independently so their defensive parsing is unit-testable.
fn parse_thread_dispatch(kind: &str, data: &Value) -> Option<GatewayEvent> {
    match kind {
        "THREAD_CREATE" | "THREAD_UPDATE" => {
            let thread = serde_json::from_value::<Channel>(data.clone()).ok()?;
            if !thread.is_thread() {
                return None;
            }
            if kind == "THREAD_CREATE" {
                Some(GatewayEvent::ThreadCreate(thread))
            } else {
                Some(GatewayEvent::ThreadUpdate(thread))
            }
        }
        "THREAD_DELETE" => Some(GatewayEvent::ThreadDelete {
            id: data["id"].as_str()?.to_owned(),
            parent: data["parent_id"].as_str().map(str::to_owned),
        }),
        "THREAD_LIST_SYNC" => {
            let guild = data["guild_id"].as_str()?.to_owned();
            let channel_ids = data
                .get("channel_ids")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                });
            let threads = data["threads"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|value| serde_json::from_value::<Channel>(value.clone()).ok())
                .filter(Channel::is_thread)
                .collect();
            Some(GatewayEvent::ThreadListSync {
                guild,
                channel_ids,
                threads,
            })
        }
        _ => None,
    }
}

/// Private channel lifecycle dispatches include complete channel objects. Reject guild channels
/// even if an unusual payload uses a DM-like type, and ignore partial/malformed channel records.
fn parse_dm_channel_dispatch(kind: &str, data: &Value) -> Option<GatewayEvent> {
    if data.get("guild_id").and_then(Value::as_str).is_some() {
        return None;
    }
    match kind {
        "CHANNEL_CREATE" => {
            let channel = serde_json::from_value::<Channel>(data.clone()).ok()?;
            (!channel.id.is_empty() && channel.is_dm())
                .then_some(GatewayEvent::DmChannelCreate(channel))
        }
        "CHANNEL_DELETE" => {
            let id = data["id"].as_str().filter(|id| !id.is_empty())?;
            let kind = data["type"].as_u64()?;
            matches!(kind, 1 | 3).then(|| GatewayEvent::DmChannelDelete { id: id.to_owned() })
        }
        _ => None,
    }
}

/// Live server channel changes, so the lists seeded from READY stay current.
fn parse_guild_channel_dispatch(kind: &str, data: &Value) -> Option<GatewayEvent> {
    let guild = data["guild_id"].as_str().filter(|g| !g.is_empty())?;
    match kind {
        "CHANNEL_CREATE" | "CHANNEL_UPDATE" => {
            let channel = Channel::deserialize(data).ok()?;
            (!channel.id.is_empty() && channel.is_listed()).then(|| {
                GatewayEvent::GuildChannelUpsert {
                    guild: guild.to_owned(),
                    channel,
                }
            })
        }
        "CHANNEL_DELETE" => Some(GatewayEvent::GuildChannelDelete {
            guild: guild.to_owned(),
            id: data["id"].as_str().filter(|id| !id.is_empty())?.to_owned(),
        }),
        _ => None,
    }
}

/// Resume state kept across reconnects.
#[derive(Default, Debug)]
struct Session {
    id: Option<String>,
    resume_url: Option<String>,
    seq: Option<u64>,
    /// Our user id, from READY.
    me: Option<String>,
}

enum Exit {
    /// Reconnect and try to resume.
    Resume(String),
    /// Reconnect with a fresh identify.
    Fresh(String),
    AuthFailed,
    /// The UI dropped its command channel (re-login): this connection is obsolete.
    Stop,
}

pub async fn run(
    token: String,
    url: String,
    events: UnboundedSender<GatewayEvent>,
    mut cmds: UnboundedReceiver<GwCmd>,
) {
    let mut session = Session::default();
    let mut wanted: Option<(String, String)> = None;
    let mut first_connect = true;
    let mut backoff = Duration::from_secs(1);
    loop {
        let target = session.resume_url.clone().unwrap_or_else(|| url.clone());
        let first = std::mem::replace(&mut first_connect, false);
        match connect_once(
            &token,
            &target,
            first,
            &mut session,
            &events,
            &mut backoff,
            &mut cmds,
            &mut wanted,
        )
        .await
        {
            Exit::AuthFailed => {
                let _ = events.send(GatewayEvent::AuthFailed);
                return;
            }
            Exit::Stop => return,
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

fn identify(token: &str, first_connect: bool) -> Value {
    json!({
        "op": 2,
        "d": {
            "token": token,
            "capabilities": crate::client::CAPABILITIES,
            "properties": crate::client::gateway_properties(first_connect),
            "presence": { "activities": [], "status": "online", "since": 0, "afk": false },
            "compress": false,
            "client_state": { "guild_versions": {} },
        }
    })
}

#[allow(clippy::too_many_arguments)]
async fn connect_once(
    token: &str,
    url: &str,
    first_connect: bool,
    session: &mut Session,
    events: &UnboundedSender<GatewayEvent>,
    backoff: &mut Duration,
    cmds: &mut UnboundedReceiver<GwCmd>,
    wanted: &mut Option<(String, String)>,
) -> Exit {
    let mut request = match url.into_client_request() {
        Ok(r) => r,
        Err(e) => return Exit::Resume(format!("bad gateway url: {e}")),
    };
    if let Ok(ua) = crate::client::user_agent().parse() {
        request.headers_mut().insert("user-agent", ua);
    }
    let (mut ws, _) = match tokio_tungstenite::connect_async(request).await {
        Ok(ok) => ok,
        Err(e) => return Exit::Resume(format!("connect failed: {e}")),
    };
    let mut inflater = Inflater::new();
    let mut interval: Option<tokio::time::Interval> = None;
    let mut acked = true;
    let mut ready = false;
    let mut lists: HashMap<String, Vec<MemberItem>> = HashMap::new();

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
            cmd = cmds.recv() => {
                let Some(GwCmd::SubscribeMembers { guild, channel }) = cmd else { return Exit::Stop };
                *wanted = Some((guild.clone(), channel.clone()));
                if ready {
                    lists.remove(&guild);
                    if ws.send(Ws::text(subscribe_payload(&guild, &channel).to_string())).await.is_err() {
                        return Exit::Resume("send failed".into());
                    }
                }
            }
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
                let text: String = match frame {
                    Some(Ok(Ws::Text(t))) => t.as_str().to_owned(),
                    Some(Ok(Ws::Binary(b))) => match inflater.push(&b) {
                        Ok(Some(t)) => t,
                        Ok(None) => continue,
                        Err(e) => return Exit::Resume(e),
                    },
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
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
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
                            _ => identify(token, first_connect),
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
                                .map(|u| format!("{u}/?v=9&encoding=json&compress=zlib-stream"));
                            *backoff = Duration::from_secs(1);
                            if let Some(id) = &session.id {
                                let _ = events.send(GatewayEvent::Session(id.clone()));
                            }
                            session.me = v["d"]["user"]["id"].as_str().map(str::to_owned);
                            let _ = events.send(GatewayEvent::Guild(GuildUpdate::Ready(guild::parse_ready(&v["d"]))));
                            let (private_channels, read_states, guild_channels) = parse_ready(&v["d"]);
                            let _ = events.send(GatewayEvent::Ready { private_channels, read_states, guild_channels });
                            if let Some(event) = folders_event(&v["d"]["user_settings_proto"], false) {
                                let _ = events.send(event);
                            }
                            let _ = events.send(GatewayEvent::Connected);
                            ready = true;
                            if let Some((guild, channel)) = wanted.clone()
                                && ws.send(Ws::text(subscribe_payload(&guild, &channel).to_string())).await.is_err()
                            {
                                return Exit::Resume("send failed".into());
                            }
                        }
                        Some("RESUMED") => {
                            *backoff = Duration::from_secs(1);
                            ready = true;
                            let _ = events.send(GatewayEvent::Connected);
                        }
                        Some("GUILD_MEMBER_LIST_UPDATE") => {
                            if let Some(guild) = v["d"]["guild_id"].as_str() {
                                let list = lists.entry(guild.to_owned()).or_default();
                                if let Some(ops) = v["d"]["ops"].as_array() {
                                    apply_member_ops(list, ops);
                                }
                                let _ = events.send(GatewayEvent::Members { guild: guild.to_owned(), items: list.clone() });
                            }
                        }
                        Some(kind @ ("RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" | "RELATIONSHIP_REMOVE")) => {
                            if let Some(ev) = relationship_event(kind, &v["d"]) {
                                let _ = events.send(ev);
                            }
                        }
                        Some(kind @ ("THREAD_CREATE" | "THREAD_UPDATE" | "THREAD_DELETE" | "THREAD_LIST_SYNC")) => {
                            if let Some(event) = parse_thread_dispatch(kind, &v["d"]) {
                                let _ = events.send(event);
                            }
                        }
                        Some(kind @ ("CHANNEL_CREATE" | "CHANNEL_UPDATE" | "CHANNEL_DELETE")) => {
                            if let Some(event) = parse_dm_channel_dispatch(kind, &v["d"])
                                .or_else(|| parse_guild_channel_dispatch(kind, &v["d"]))
                            {
                                let _ = events.send(event);
                            }
                        }
                        Some("MESSAGE_UPDATE") => {
                            if let Some(event) = parse_message_update(&v["d"]) {
                                let _ = events.send(event);
                            }
                        }
                        Some(kind @ ("GUILD_CREATE" | "GUILD_UPDATE" | "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE"
                            | "GUILD_ROLE_DELETE" | "GUILD_MEMBER_UPDATE")) => {
                            if let Some(me) = session.me.as_deref()
                                && let Some(update) = guild::parse_dispatch(kind, &v["d"], me)
                            {
                                let _ = events.send(GatewayEvent::Guild(update));
                            }
                        }
                        Some(kind @ ("INTERACTION_CREATE" | "INTERACTION_SUCCESS" | "INTERACTION_FAILURE"
                            | "INTERACTION_MODAL_CREATE" | "APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE")) => {
                            if let Some(update) = parse_interaction_dispatch(kind, &v["d"]) {
                                let _ = events.send(GatewayEvent::Interaction(update));
                            }
                        }
                        Some("GUILD_APPLICATION_COMMAND_INDEX_UPDATE") => {
                            if let Some(guild) = v["d"]["guild_id"].as_str() {
                                let _ = events.send(GatewayEvent::CommandIndexStale { guild: guild.to_owned() });
                            }
                        }
                        Some("USER_SETTINGS_PROTO_UPDATE") => {
                            let d = &v["d"];
                            // Type 1 is PreloadedUserSettings; the others hold no folders.
                            if d["settings"]["type"] == 1
                                && let Some(event) = folders_event(&d["settings"]["proto"], d["partial"] == true)
                            {
                                let _ = events.send(event);
                            }
                        }
                        Some("CHANNEL_PINS_UPDATE") => {
                            if let Some(channel) = v["d"]["channel_id"].as_str() {
                                let _ = events.send(GatewayEvent::PinsChanged {
                                    channel: channel.to_owned(),
                                });
                            }
                        }
                        Some(kind @ ("MESSAGE_REACTION_ADD" | "MESSAGE_REACTION_REMOVE")) => {
                            let d = &v["d"];
                            if let (Some(channel), Some(message), Some(user)) = (d["channel_id"].as_str(), d["message_id"].as_str(), d["user_id"].as_str())
                                && let Ok(emoji) = serde_json::from_value(d["emoji"].clone())
                            {
                                let _ = events.send(GatewayEvent::Reaction {
                                    channel: channel.to_owned(),
                                    message: message.to_owned(),
                                    emoji,
                                    user: user.to_owned(),
                                    add: kind.ends_with("ADD"),
                                });
                            }
                        }
                        Some("TYPING_START") => {
                            let d = &v["d"];
                            if let (Some(channel), Some(user)) = (d["channel_id"].as_str(), d["user_id"].as_str()) {
                                let m = &d["member"];
                                let name = m["nick"].as_str().filter(|n| !n.is_empty())
                                    .or_else(|| m["user"]["global_name"].as_str().filter(|n| !n.is_empty()))
                                    .or_else(|| m["user"]["username"].as_str())
                                    .map(str::to_owned);
                                let _ = events.send(GatewayEvent::Typing { channel: channel.to_owned(), user: user.to_owned(), name });
                            }
                        }
                        Some("MESSAGE_DELETE") => {
                            let d = &v["d"];
                            if let (Some(channel), Some(id)) = (d["channel_id"].as_str(), d["id"].as_str()) {
                                let _ = events.send(GatewayEvent::MessageDelete { channel: channel.to_owned(), id: id.to_owned() });
                            }
                        }
                        Some("MESSAGE_CREATE") => {
                            if let Ok(m) = serde_json::from_value::<Message>(v["d"].clone()) {
                                let _ = events.send(GatewayEvent::MessageCreate(Box::new(m)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    fn frame(c: &mut Compress, s: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() * 2 + 256);
        c.compress_vec(s.as_bytes(), &mut out, FlushCompress::Sync)
            .unwrap();
        out
    }

    #[test]
    fn inflates_a_shared_stream_across_split_frames() {
        let mut c = Compress::new(Compression::default(), true);
        let (a, b) = (
            r#"{"op":10,"d":{"heartbeat_interval":41250}}"#,
            r#"{"op":0,"t":"READY","s":1,"d":{"x":"héllo"}}"#,
        );
        let (fa, fb) = (frame(&mut c, a), frame(&mut c, b));
        let mut inf = Inflater::new();
        assert_eq!(inf.push(&fa).unwrap().as_deref(), Some(a));
        // The second message arrives in two frames; only the last carries the marker.
        let cut = fb.len() / 2;
        assert_eq!(inf.push(&fb[..cut]).unwrap(), None);
        assert_eq!(inf.push(&fb[cut..]).unwrap().as_deref(), Some(b));
    }

    #[test]
    fn inflates_a_large_multibyte_message() {
        let mut c = Compress::new(Compression::default(), true);
        let big = format!(r#"{{"op":0,"d":"{}"}}"#, "héllo wörld ✓ ".repeat(40_000));
        let mut out = Vec::with_capacity(big.len());
        c.compress_vec(big.as_bytes(), &mut out, FlushCompress::Sync)
            .unwrap();
        let mut inf = Inflater::new();
        assert_eq!(inf.push(&out).unwrap().as_deref(), Some(big.as_str()));
    }

    #[test]
    fn identify_matches_the_desktop_client_shape() {
        let v = identify("tok", true);
        assert_eq!(v["d"]["capabilities"], 30717);
        assert_eq!(v["d"]["properties"]["browser"], "Discord Client");
        assert_eq!(v["d"]["properties"]["is_fast_connect"], true);
        assert_eq!(v["d"]["client_state"]["guild_versions"], json!({}));
        assert_eq!(v["d"]["compress"], false);
    }

    #[test]
    fn ready_fixture_parses_private_channels_and_read_state_tolerantly() {
        let ready = json!({"private_channels": [
            {"id":"20","type":1,"last_message_id":"105","recipients":[]},
            {"id":"partial"}, {"type":1}
        ], "read_state": {"version":5,"entries": [
            {"id":"20","last_message_id":"100","mention_count":0},
            {"channel_id":"21","last_read_id":"99","mention_count":1},
            {"id":""}, {"id":"22","ignored_partial_field":true}
        ]}, "guilds": [
            {"id":"100","channels":[
                {"id":"31","type":0,"name":"later","position":2},
                {"id":"30","type":0,"name":"first","position":1},
                {"id":"32","type":11,"name":"thread"}, {"type":0}
            ]},
            {"id":"101","unavailable":true}
        ]});
        let (channels, reads, guilds) = parse_ready(&ready);
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].last_message_id.as_deref(), Some("105"));
        assert_eq!(reads.len(), 3);
        assert_eq!(
            (reads[0].channel_id.as_str(), reads[0].marker()),
            ("20", Some("100"))
        );
        assert_eq!(
            (
                reads[1].channel_id.as_str(),
                reads[1].marker(),
                reads[1].mention_count
            ),
            ("21", Some("99"), Some(1))
        );
        let listed: Vec<(&str, Vec<&str>)> = guilds
            .iter()
            .map(|(g, c)| (g.as_str(), c.iter().map(|c| c.id.as_str()).collect()))
            .collect();
        assert_eq!(listed, [("100", vec!["30", "31"])]);
        let (channels, reads, guilds) = parse_ready(&json!({}));
        assert!(channels.is_empty() && reads.is_empty() && guilds.is_empty());
    }

    #[test]
    fn guild_channel_dispatches_decode_listed_server_channels_only() {
        let text = json!({"id":"5","guild_id":"100","type":0,"name":"new"});
        assert!(matches!(
            parse_guild_channel_dispatch("CHANNEL_UPDATE", &text),
            Some(GatewayEvent::GuildChannelUpsert { guild, channel }) if guild == "100" && channel.id == "5"
        ));
        assert_eq!(
            parse_guild_channel_dispatch("CHANNEL_DELETE", &text),
            Some(GatewayEvent::GuildChannelDelete { guild: "100".into(), id: "5".into() })
        );
        let thread = json!({"id":"6","guild_id":"100","type":11});
        assert!(parse_guild_channel_dispatch("CHANNEL_CREATE", &thread).is_none());
        assert!(parse_guild_channel_dispatch("CHANNEL_CREATE", &json!({"id":"7","type":1})).is_none());
    }

    #[test]
    fn relationship_dispatches_decode_and_ignore_malformed_data() {
        let add = relationship_event(
            "RELATIONSHIP_ADD",
            &json!({"id":"2","type":1,"user":{"id":"2","username":"bob"}}),
        );
        assert!(
            matches!(add, Some(GatewayEvent::RelationshipAdd(r)) if r.friend_id() == "2" && r.kind == 1)
        );
        let update = relationship_event(
            "RELATIONSHIP_UPDATE",
            &json!({"id":"2","type":2,"user":{"id":"2","username":"bob"}}),
        );
        assert!(matches!(update, Some(GatewayEvent::RelationshipUpdate(r)) if r.kind == 2));
        assert_eq!(
            relationship_event("RELATIONSHIP_REMOVE", &json!({"id":"2"})),
            Some(GatewayEvent::RelationshipRemove("2".into()))
        );
        assert!(relationship_event("RELATIONSHIP_REMOVE", &json!({"id":null})).is_none());
        assert!(relationship_event("RELATIONSHIP_ADD", &json!({"id":2,"type":"friend"})).is_none());
        assert!(relationship_event("RELATIONSHIP_UPDATE", &json!({"id":"2"})).is_none());
        assert!(relationship_event("MESSAGE_CREATE", &json!({})).is_none());
    }

    #[test]
    fn parses_thread_lifecycle_dispatches_and_optional_fields() {
        let thread = json!({
            "id": "31", "type": 11, "name": "Post title", "parent_id": "30",
            "owner_id": "9", "thread_metadata": {"archived": false, "locked": true}
        });
        assert!(
            matches!(parse_thread_dispatch("THREAD_CREATE", &thread), Some(GatewayEvent::ThreadCreate(c)) if c.id == "31" && c.parent_id.as_deref() == Some("30") && c.thread_metadata.as_ref().is_some_and(|m| m.locked))
        );
        assert!(
            matches!(parse_thread_dispatch("THREAD_UPDATE", &thread), Some(GatewayEvent::ThreadUpdate(c)) if c.title() == "Post title")
        );
        assert_eq!(
            parse_thread_dispatch("THREAD_DELETE", &json!({"id": "31", "parent_id": "30"})),
            Some(GatewayEvent::ThreadDelete {
                id: "31".into(),
                parent: Some("30".into())
            })
        );
        assert_eq!(
            parse_thread_dispatch("THREAD_DELETE", &json!({"id": "31"})),
            Some(GatewayEvent::ThreadDelete {
                id: "31".into(),
                parent: None
            })
        );
        assert!(matches!(parse_thread_dispatch("THREAD_LIST_SYNC", &json!({
            "guild_id": "100", "channel_ids": ["30"], "threads": [thread], "members": []
        })), Some(GatewayEvent::ThreadListSync { guild, channel_ids: Some(ids), threads }) if guild == "100" && ids == ["30"] && threads.len() == 1));
        assert!(
            matches!(parse_thread_dispatch("THREAD_LIST_SYNC", &json!({"guild_id":"100","threads":[]})),
            Some(GatewayEvent::ThreadListSync { channel_ids: None, threads, .. }) if threads.is_empty())
        );
        assert!(parse_thread_dispatch("THREAD_CREATE", &json!({"id":"31","type":0})).is_none());
        assert!(parse_thread_dispatch("THREAD_DELETE", &json!({})).is_none());
    }

    #[test]
    fn parses_only_private_channel_lifecycle_dispatches() {
        let dm = json!({
            "id": "7", "type": 1, "last_message_id": "15",
            "recipients": [{"id": "2", "username": "bob"}]
        });
        assert!(matches!(
            parse_dm_channel_dispatch("CHANNEL_CREATE", &dm),
            Some(GatewayEvent::DmChannelCreate(channel))
                if channel.id == "7" && channel.last_message_id.as_deref() == Some("15")
        ));
        assert_eq!(
            parse_dm_channel_dispatch("CHANNEL_DELETE", &json!({"id":"8","type":3})),
            Some(GatewayEvent::DmChannelDelete { id: "8".into() })
        );
        assert!(parse_dm_channel_dispatch("CHANNEL_CREATE", &json!({"id":"9","type":0})).is_none());
        assert!(
            parse_dm_channel_dispatch(
                "CHANNEL_CREATE",
                &json!({"id":"9","type":1,"guild_id":"100"})
            )
            .is_none()
        );
        assert!(parse_dm_channel_dispatch("CHANNEL_DELETE", &json!({"id":"9","type":0})).is_none());
        assert!(parse_dm_channel_dispatch("CHANNEL_DELETE", &json!({"id":"","type":1})).is_none());
        assert!(
            parse_dm_channel_dispatch(
                "CHANNEL_DELETE",
                &json!({"id":"9","type":1,"guild_id":"100"})
            )
            .is_none()
        );
        assert!(parse_dm_channel_dispatch("CHANNEL_CREATE", &json!({"id":"","type":1})).is_none());
    }

    #[test]
    fn interaction_dispatches_and_deferred_updates_parse() {
        assert_eq!(
            parse_interaction_dispatch(
                "INTERACTION_FAILURE",
                &json!({"id":"9","nonce":12,"reason_code":2})
            ),
            Some(InteractionUpdate::Failed {
                id: Some("9".into()),
                nonce: Some("12".into()),
                reason: "the application didn't respond".into()
            })
        );
        assert!(matches!(
            parse_interaction_dispatch(
                "APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE",
                &json!({"nonce":"13","choices":[{"name":"One","value":1}]})
            ),
            Some(InteractionUpdate::Choices { nonce, choices }) if nonce == "13" && choices[0].value == 1
        ));
        assert!(parse_interaction_dispatch("INTERACTION_CREATE", &json!({"id":"9"})).is_none());
        // The update that ends "thinking" brings the new flags and files.
        assert!(matches!(
            parse_message_update(&json!({"id":"1","channel_id":"2","flags":64,"attachments":[{"filename":"a.png"}]})),
            Some(GatewayEvent::MessageUpdate { flags: Some(64), attachments: Some(files), content: None, .. })
                if files.len() == 1
        ));
    }
}
