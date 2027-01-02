//! Gateway connection: hello, heartbeat, identify/resume, dispatch, reconnect with backoff.

use crate::folders::{self, GuildFolder};
use crate::guild::{self, GuildUpdate};
use crate::i18n::tr;
use crate::model::{
    Attachment, Channel, Embed, Guild, MemberItem, Message, ReadState, Relationship, Sealed, User, apply_member_ops, set_group_counts,
};
use crate::slash::{Choice, InteractionUpdate};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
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

/// What a new session starts with.
#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    pub private_channels: Vec<Channel>,
    /// Whether every one-to-one DM came with its person.
    pub dms_complete: bool,
    pub read_states: Vec<ReadState>,
    /// Every server's channel list, so all of them are searchable without opening each.
    pub guild_channels: Vec<(String, Vec<Channel>)>,
    /// `None` when READY doesn't describe all of them.
    pub guilds: Option<Vec<Guild>>,
    pub friends: Option<Vec<Relationship>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GatewayEvent {
    Connected,
    Disconnected(String),
    /// Our gateway session id: it tags the voice state that belongs to this client, and
    /// interactions are sent from it.
    Session(String),
    Ready(Ready),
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
        /// A super reaction's colors.
        burst: Option<Vec<String>>,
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
    VoiceState {
        guild: Option<String>,
        channel: Option<String>,
        user: String,
        session: String,
        self_mute: bool,
        self_deaf: bool,
        self_stream: bool,
    },
    StreamCreateRequested { guild: String, channel: String },
    StreamCreate(Value),
    StreamUpdate(Value),
    StreamServerUpdate(Value),
    StreamDelete(Value),
    StreamWatchRequested(String),
    StreamWatchCancelled(String),
    StreamDeleteRequested(String),
    VoiceServer {
        guild: Option<String>,
        token: String,
        endpoint: Option<String>,
    },
    VoiceRequest {
        guild: Option<String>,
        channel: Option<String>,
        self_mute: bool,
        self_deaf: bool,
        self_video: bool,
    },

    /// The token was rejected (close 4004).
    AuthFailed(String),
    Guild(GuildUpdate),
    /// Every dispatch as Discord sent it, after its typed event if it has one.
    Dispatch {
        kind: String,
        data: Value,
    },
}

/// Requests from the UI to the live connection.
#[derive(Debug, Clone, PartialEq)]
pub enum GwCmd {
    /// Ask for the member list of a guild, as seen from one of its channels.
    SubscribeMembers { guild: String, channel: String },
    /// Join, move, or leave a guild voice channel or private call.
    VoiceStateUpdate {
        guild: Option<String>,
        channel: Option<String>,
        self_mute: bool,
        self_deaf: bool,
        self_video: bool,
    },
    StreamCreate { guild: String, channel: String, preferred_region: Option<String> },
    StreamDelete { stream_key: String },
    StreamWatch { stream_key: String },
    StreamStopWatch { stream_key: String },
    /// Sent as is; dropped until the session is ready.
    Raw(Sealed),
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
fn parse_ready(data: &Value) -> Ready {
    let users: HashMap<&str, &Value> = data["users"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| Some((u["id"].as_str()?, u)))
        .collect();
    // READY may name people by id only, with their details once in `users`.
    let person = |id: &str| User::deserialize(*users.get(id)?).ok();
    let mut dms_complete = data["private_channels"].is_array();
    let private_channels = data["private_channels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let mut channel = Channel::deserialize(v).ok().filter(|c| !c.id.is_empty())?;
            if channel.recipients.is_empty() {
                let ids = v["recipient_ids"].as_array().into_iter().flatten();
                channel.recipients = ids.filter_map(|id| person(id.as_str()?)).collect();
            }
            dms_complete &= channel.kind != 1 || !channel.recipients.is_empty();
            Some(channel)
        })
        .collect();
    let read_states = data["read_state"]["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value::<ReadState>(v.clone()).ok())
        .filter(|r| !r.channel_id.is_empty())
        .collect();
    // A server in an outage comes without its name.
    let guilds = data["guilds"].as_array().and_then(|list| {
        list.iter()
            .map(|g| {
                let p = if g["properties"].is_object() { &g["properties"] } else { g };
                Some(Guild {
                    id: g["id"].as_str()?.to_owned(),
                    name: p["name"].as_str()?.to_owned(),
                    icon: p["icon"].as_str().map(str::to_owned),
                })
            })
            .collect()
    });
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
    let friends = data["relationships"].as_array().and_then(|list| {
        list.iter()
            .filter_map(|v| Relationship::deserialize(v).ok().map(|r| (v, r)))
            .map(|(v, mut r)| {
                if r.id.is_empty() {
                    r.id = v["user_id"].as_str()?.to_owned();
                }
                if r.user.is_none() {
                    r.user = Some(person(&r.id)?);
                }
                Some(r)
            })
            .collect()
    });
    Ready { private_channels, dms_complete, read_states, guild_channels, guilds, friends }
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
fn parse_stream_dispatch(kind: &str, data: &Value) -> Option<GatewayEvent> {
    match kind {
        "STREAM_CREATE" => Some(GatewayEvent::StreamCreate(data.clone())),
        "STREAM_UPDATE" => Some(GatewayEvent::StreamUpdate(data.clone())),
        "STREAM_SERVER_UPDATE" => Some(GatewayEvent::StreamServerUpdate(data.clone())),
        "STREAM_DELETE" => Some(GatewayEvent::StreamDelete(data.clone())),
        _ => None,
    }
}
fn stream_create_payload(guild: &str, channel: &str, preferred_region: Option<&str>) -> Value {
    json!({"op":18,"d":{"type":"guild","guild_id":guild,"channel_id":channel,"preferred_region":preferred_region}})
}

fn stream_key_payload(op: u8, stream_key: &str) -> Value {
    json!({"op":op,"d":{"stream_key":stream_key}})
}

fn parse_voice_dispatch(kind: &str, data: &Value) -> Option<GatewayEvent> {
    match kind {
        "VOICE_STATE_UPDATE" => Some(GatewayEvent::VoiceState {
            guild: data["guild_id"].as_str().map(str::to_owned),
            channel: data["channel_id"].as_str().map(str::to_owned),
            user: data["user_id"].as_str()?.to_owned(),
            session: data["session_id"].as_str().unwrap_or_default().to_owned(),
            self_mute: data["self_mute"].as_bool().unwrap_or(false),
            self_deaf: data["self_deaf"].as_bool().unwrap_or(false),
            self_stream: data["self_stream"].as_bool().unwrap_or(false),
        }),
        "VOICE_SERVER_UPDATE" => Some(GatewayEvent::VoiceServer {
            guild: data["guild_id"].as_str().map(str::to_owned),
            token: data["token"].as_str()?.to_owned(),
            endpoint: data["endpoint"].as_str().map(str::to_owned),
        }),
        _ => None,
    }
}

/// Voice states already present in a guild payload, which names the guild only once.
fn guild_voice_states(guild: &Value) -> impl Iterator<Item = GatewayEvent> + '_ {
    guild["voice_states"].as_array().into_iter().flatten().filter_map(|state| {
        let mut event = parse_voice_dispatch("VOICE_STATE_UPDATE", state)?;
        if let GatewayEvent::VoiceState { guild: id, .. } = &mut event {
            *id = guild["id"].as_str().map(str::to_owned);
        }
        Some(event)
    })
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
        Some(2) => tr("the application didn't respond"),
        Some(11) => tr("age-restricted commands aren't allowed here"),
        Some(12) => tr("your account doesn't meet the server's verification level"),
        Some(13) => tr("you don't have permission to use it"),
        _ => tr("Discord reported a failure"),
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

#[derive(Clone)]
enum PendingStreamCommand {
    Create { guild: String, channel: String, preferred_region: Option<String> },
    Delete(String),
    Watch(String),
}
#[derive(Clone)]
struct PendingVoiceState {
    guild: Option<String>,
    channel: Option<String>,
    self_mute: bool,
    self_deaf: bool,
    self_video: bool,
}

impl PendingVoiceState {
    fn payload(&self) -> Value {
        json!({
            "op": 4,
            "d": {
                "guild_id": self.guild,
                "channel_id": self.channel,
                "self_mute": self.self_mute,
                "self_deaf": self.self_deaf,
                "self_video": self.self_video
            }
        })
    }

    fn event(&self) -> GatewayEvent {
        GatewayEvent::VoiceRequest {
            guild: self.guild.clone(),
            channel: self.channel.clone(),
            self_mute: self.self_mute,
            self_deaf: self.self_deaf,
            self_video: self.self_video,
        }
    }
}

async fn flush_stream_commands<S>(
    ws: &mut S,
    events: &UnboundedSender<GatewayEvent>,
    pending: &mut VecDeque<PendingStreamCommand>,
) -> Result<(), String>
where
    S: futures_util::Sink<Ws> + Unpin,
    S::Error: std::fmt::Display,
{
    while let Some(command) = pending.front().cloned() {
        let (payload, event) = match command {
            PendingStreamCommand::Create { guild, channel, preferred_region } => (
                stream_create_payload(&guild, &channel, preferred_region.as_deref()),
                Some(GatewayEvent::StreamCreateRequested { guild, channel }),
            ),
            PendingStreamCommand::Delete(key) => (stream_key_payload(19, &key), None),
            PendingStreamCommand::Watch(key) => (stream_key_payload(20, &key), Some(GatewayEvent::StreamWatchRequested(key))),
        };
        ws.send(Ws::text(payload.to_string())).await.map_err(|e| format!("stream command send failed: {e}"))?;
        pending.pop_front();
        if let Some(event) = event { let _ = events.send(event); }
    }
    Ok(())
}
async fn flush_pending_voice<S>(
    ws: &mut S,
    events: &UnboundedSender<GatewayEvent>,
    pending: &mut Option<PendingVoiceState>,
) -> Result<(), String>
where
    S: futures_util::Sink<Ws> + Unpin,
    S::Error: std::fmt::Display,
{
    let Some(request) = pending.take() else { return Ok(()); };
    if let Err(error) = ws.send(Ws::text(request.payload().to_string())).await {
        *pending = Some(request);
        return Err(format!("voice state send failed: {error}"));
    }
    let _ = events.send(request.event());
    Ok(())
}

fn clear_pending_stream_watches(pending: &mut VecDeque<PendingStreamCommand>) {
    pending.retain(|command| !matches!(command, PendingStreamCommand::Watch(_)));
}

fn queue_pending_stream_watch(pending: &mut VecDeque<PendingStreamCommand>, key: String) {
    clear_pending_stream_watches(pending);
    pending.push_back(PendingStreamCommand::Watch(key));
}

fn cancel_pending_stream_watch(pending: &mut VecDeque<PendingStreamCommand>, key: &str) {
    pending.retain(|command| !matches!(command, PendingStreamCommand::Watch(wanted) if wanted == key));
}

enum Exit {
    /// Reconnect and try to resume.
    Resume(String),
    /// Reconnect with a fresh identify.
    Fresh(String),
    AuthFailed(String),
    /// The UI dropped its command channel (re-login): this connection is obsolete.
    Stop,
}

/// What to do after the server's close frame (code and reason), if it sent one.
fn close_exit(frame: Option<(u16, &str)>) -> Exit {
    let Some((code, reason)) = frame else {
        return Exit::Resume("closed without a code".into());
    };
    let why = if reason.is_empty() {
        format!("closed {code}")
    } else {
        format!("closed {code}: {reason}")
    };
    match code {
        4004 => Exit::AuthFailed(why),
        4007 | 4009 => Exit::Fresh(why),
        _ => Exit::Resume(why),
    }
}

pub async fn run(
    token: String,
    url: String,
    events: UnboundedSender<GatewayEvent>,
    mut cmds: UnboundedReceiver<GwCmd>,
) {
    let mut session = Session::default();
    let mut wanted: Option<(String, String)> = None;
    let mut pending_voice = None;
    let mut pending_stream = VecDeque::new();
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
            &mut pending_stream,
            &mut pending_voice,
        )
        .await
        {
            Exit::AuthFailed(why) => {
                let _ = events.send(GatewayEvent::AuthFailed(why));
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
            // Our real status follows READY; naming one here would show an invisible account.
            "presence": { "activities": [], "status": "unknown", "since": 0, "afk": false },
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
    pending_stream: &mut VecDeque<PendingStreamCommand>,
    pending_voice: &mut Option<PendingVoiceState>,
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
                let Some(cmd) = cmd else { return Exit::Stop };
                match cmd {
                    GwCmd::Raw(payload) => {
                        if ready && ws.send(Ws::text(payload.0.to_string())).await.is_err() {
                            return Exit::Resume("send failed".into());
                        }
                    }
                    GwCmd::SubscribeMembers { guild, channel } => {
                        *wanted = Some((guild.clone(), channel.clone()));
                        if ready {
                            lists.remove(&guild);
                            if ws.send(Ws::text(subscribe_payload(&guild, &channel).to_string())).await.is_err() {
                                return Exit::Resume("send failed".into());
                            }
                        }
                    }
                    GwCmd::StreamCreate { guild, channel, preferred_region } => {
                        if ready {
                            if ws.send(Ws::text(stream_create_payload(&guild, &channel, preferred_region.as_deref()).to_string())).await.is_err() {
                                pending_stream.push_back(PendingStreamCommand::Create { guild, channel, preferred_region });
                                return Exit::Resume("stream create send failed".into());
                            }
                            let _ = events.send(GatewayEvent::StreamCreateRequested { guild, channel });
                        } else {
                            pending_stream.push_back(PendingStreamCommand::Create { guild, channel, preferred_region });
                        }
                    }
                    GwCmd::StreamDelete { stream_key } => {
                        let _ = events.send(GatewayEvent::StreamDeleteRequested(stream_key.clone()));
                        if ready {
                            if ws.send(Ws::text(stream_key_payload(19, &stream_key).to_string())).await.is_err() {
                                pending_stream.push_back(PendingStreamCommand::Delete(stream_key));
                                return Exit::Resume("stream delete send failed".into());
                            }
                        } else {
                            pending_stream.push_back(PendingStreamCommand::Delete(stream_key));
                        }
                    }
                    GwCmd::StreamWatch { stream_key } => {
                        clear_pending_stream_watches(pending_stream);
                        if ready {
                            if ws.send(Ws::text(stream_key_payload(20, &stream_key).to_string())).await.is_err() {
                                queue_pending_stream_watch(pending_stream, stream_key);
                                return Exit::Resume("stream watch send failed".into());
                            }
                            let _ = events.send(GatewayEvent::StreamWatchRequested(stream_key));
                        } else {
                            queue_pending_stream_watch(pending_stream, stream_key);
                        }
                    }
                    GwCmd::StreamStopWatch { stream_key } => {
                        cancel_pending_stream_watch(pending_stream, &stream_key);
                        let _ = events.send(GatewayEvent::StreamWatchCancelled(stream_key));
                    }
                    GwCmd::VoiceStateUpdate { guild, channel, self_mute, self_deaf, self_video } => {
                        let request = PendingVoiceState { guild, channel, self_mute, self_deaf, self_video };
                        let _ = events.send(request.event());
                        if ready {
                            if ws.send(Ws::text(request.payload().to_string())).await.is_err() {
                                *pending_voice = Some(request);
                                return Exit::Resume("voice state send failed".into());
                            }
                            *pending_voice = None;
                        } else {
                            *pending_voice = Some(request);
                        }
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
                        return close_exit(c.as_ref().map(|c| (u16::from(c.code), c.reason.as_str())));
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Exit::Resume(format!("read error: {e}")),
                    None => return Exit::Resume("stream ended".into()),
                };
                let Ok(mut v) = serde_json::from_str::<Value>(&text) else { continue };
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
                    Some(0) => {
                        match v["t"].as_str() {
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
                            let _ = events.send(GatewayEvent::Ready(parse_ready(&v["d"])));
                            if let Some(event) = folders_event(&v["d"]["user_settings_proto"], false) {
                                let _ = events.send(event);
                            }
                            for state in v["d"]["guilds"].as_array().into_iter().flatten().flat_map(|guild| guild_voice_states(guild)) {
                                let _ = events.send(state);
                            }
                            let _ = events.send(GatewayEvent::Connected);
                            ready = true;
                            if let Err(error) = flush_pending_voice(&mut ws, events, pending_voice).await {
                                return Exit::Resume(error);
                            }
                            if let Err(error) = flush_stream_commands(&mut ws, events, pending_stream).await {
                                return Exit::Resume(error);
                            }
                            if let Some((guild, channel)) = wanted.clone()
                                && ws.send(Ws::text(subscribe_payload(&guild, &channel).to_string())).await.is_err()
                            {
                                return Exit::Resume("send failed".into());
                            }
                        }
                        Some("RESUMED") => {
                            *backoff = Duration::from_secs(1);
                            ready = true;
                            if let Err(error) = flush_pending_voice(&mut ws, events, pending_voice).await {
                                return Exit::Resume(error);
                            }
                            if let Err(error) = flush_stream_commands(&mut ws, events, pending_stream).await {
                                return Exit::Resume(error);
                            }
                            let _ = events.send(GatewayEvent::Connected);
                        }
                        Some("READY_SUPPLEMENTAL") => {
                            for state in v["d"]["guilds"].as_array().into_iter().flatten().flat_map(|guild| guild_voice_states(guild)) {
                                let _ = events.send(state);
                            }
                        }
                        Some("GUILD_MEMBER_LIST_UPDATE") => {
                            if let Some(guild) = v["d"]["guild_id"].as_str() {
                                let list = lists.entry(guild.to_owned()).or_default();
                                if let Some(ops) = v["d"]["ops"].as_array() {
                                    apply_member_ops(list, ops);
                                }
                                set_group_counts(list, &v["d"]["groups"]);
                                let _ = events.send(GatewayEvent::Members { guild: guild.to_owned(), items: list.clone() });
                            }
                        }
                        Some(kind @ ("STREAM_CREATE" | "STREAM_UPDATE" | "STREAM_SERVER_UPDATE" | "STREAM_DELETE")) => {
                            if let Some(event) = parse_stream_dispatch(kind, &v["d"]) {
                                let _ = events.send(event);
                            }
                        }
                        Some(kind @ ("VOICE_STATE_UPDATE" | "VOICE_SERVER_UPDATE")) => {
                            if let Some(event) = parse_voice_dispatch(kind, &v["d"]) {
                                let _ = events.send(event);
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
                            if kind == "GUILD_CREATE" {
                                for state in guild_voice_states(&v["d"]) {
                                    let _ = events.send(state);
                                }
                            }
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
                                    burst: (d["burst"] == true || d["type"] == 1)
                                        .then(|| d["burst_colors"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_owned)).collect()),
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
                        }
                        if let Some(kind) = v["t"].as_str().map(str::to_owned) {
                            let _ = events.send(GatewayEvent::Dispatch { kind, data: v["d"].take() });
                        }
                    }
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
    fn close_frames_keep_their_reason_and_pick_the_reconnect() {
        assert!(matches!(close_exit(Some((4004, "Authentication failed."))),
            Exit::AuthFailed(why) if why == "closed 4004: Authentication failed."));
        assert!(matches!(close_exit(Some((4009, "Session timed out."))),
            Exit::Fresh(why) if why == "closed 4009: Session timed out."));
        assert!(matches!(close_exit(Some((4000, ""))),
            Exit::Resume(why) if why == "closed 4000"));
        assert!(matches!(close_exit(None),
            Exit::Resume(why) if why == "closed without a code"));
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
    fn voice_gateway_dispatches_decode_join_leave_and_server_payloads() {
        assert_eq!(
            parse_voice_dispatch(
                "VOICE_STATE_UPDATE",
                &json!({
                    "guild_id":"1","channel_id":"2","user_id":"3",
                    "session_id":"session","self_mute":true,"self_deaf":false,"self_stream":true
                })
            ),
            Some(GatewayEvent::VoiceState {
                guild: Some("1".into()),
                channel: Some("2".into()),
                user: "3".into(),
                session: "session".into(),
                self_mute: true,
                self_deaf: false,
                self_stream: true,
            })
        );
        assert!(matches!(
            parse_voice_dispatch(
                "VOICE_STATE_UPDATE",
                &json!({"guild_id":"1","channel_id":null,"user_id":"3"})
            ),
            Some(GatewayEvent::VoiceState { channel: None, session, .. }) if session.is_empty()
        ));
        assert!(matches!(
            parse_voice_dispatch(
                "VOICE_SERVER_UPDATE",
                &json!({"guild_id":"1","token":"opaque","endpoint":"voice.example"})
            ),
            Some(GatewayEvent::VoiceServer {
                guild: Some(guild),
                token,
                endpoint: Some(endpoint),
            }) if guild == "1" && token == "opaque" && endpoint == "voice.example"
        ));
        assert!(parse_voice_dispatch("VOICE_STATE_UPDATE", &json!({})).is_none());
        assert!(parse_voice_dispatch("VOICE_SERVER_UPDATE", &json!({})).is_none());
    }

    #[test]
    fn guild_payload_voice_states_take_the_guild_id() {
        let payload = json!({"id":"1","voice_states":[{"channel_id":"2","user_id":"3","session_id":"s"}]});
        let states: Vec<_> = guild_voice_states(&payload).collect();
        assert!(matches!(
            states.as_slice(),
            [GatewayEvent::VoiceState { guild: Some(guild), channel: Some(channel), user, .. }]
                if guild == "1" && channel == "2" && user == "3"
        ));
    }

    #[test]
    fn stream_events_and_gateway_operation_payloads_match_protocol() {
        assert_eq!(
            parse_stream_dispatch("STREAM_CREATE", &json!({"stream_key":"guild:1:2:3"})),
            Some(GatewayEvent::StreamCreate(json!({"stream_key":"guild:1:2:3"})))
        );
        assert_eq!(
            parse_stream_dispatch("STREAM_SERVER_UPDATE", &json!({"stream_key":"k","endpoint":"e"})),
            Some(GatewayEvent::StreamServerUpdate(json!({"stream_key":"k","endpoint":"e"})))
        );
        assert_eq!(stream_create_payload("1", "2", None)["op"], 18);
        assert_eq!(stream_create_payload("1", "2", None)["d"]["type"], "guild");
        assert_eq!(stream_key_payload(19, "guild:1:2:3")["d"]["stream_key"], "guild:1:2:3");
        assert_eq!(stream_key_payload(20, "guild:1:2:3")["op"], 20);
        assert!(parse_stream_dispatch("STREAM_DELETE", &json!({"stream_key":"k"})).is_some());
    }

    #[tokio::test]
    async fn deferred_stream_create_watch_and_delete_commands_flush_after_ready() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::{accept_async, connect_async};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let mut ops = Vec::new();
            for _ in 0..3 {
                let message = ws.next().await.unwrap().unwrap();
                let text = message.into_text().unwrap();
                ops.push(serde_json::from_str::<Value>(&text).unwrap());
            }
            ops
        });
        let (ws, _) = connect_async(format!("ws://{addr}")).await.unwrap();
        let (mut sink, _) = ws.split();
        let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut pending = VecDeque::from([
            PendingStreamCommand::Create { guild: "1".into(), channel: "voice".into(), preferred_region: None },
            PendingStreamCommand::Watch("guild:1:voice:2".into()),
            PendingStreamCommand::Delete("guild:1:voice:2".into()),
        ]);
        flush_stream_commands(&mut sink, &events, &mut pending).await.unwrap();
        assert!(pending.is_empty());
        assert!(matches!(rx.recv().await, Some(GatewayEvent::StreamCreateRequested { guild, channel }) if guild == "1" && channel == "voice"));
        assert_eq!(rx.recv().await, Some(GatewayEvent::StreamWatchRequested("guild:1:voice:2".into())));
        let ops = server.await.unwrap();
        assert_eq!(ops.iter().map(|op| op["op"].as_u64().unwrap()).collect::<Vec<_>>(), [18, 20, 19]);
    }

    #[test]
    fn pending_stream_watch_replaces_stale_watch_and_stop_cancels_queued_watch() {
        let mut pending = VecDeque::from([
            PendingStreamCommand::Delete("guild:1:voice:2".into()),
            PendingStreamCommand::Watch("guild:1:old:2".into()),
        ]);
        queue_pending_stream_watch(&mut pending, "guild:1:new:2".into());
        assert!(pending.iter().any(|command| matches!(command, PendingStreamCommand::Watch(key) if key == "guild:1:new:2")));
        assert!(!pending.iter().any(|command| matches!(command, PendingStreamCommand::Watch(key) if key == "guild:1:old:2")));
        cancel_pending_stream_watch(&mut pending, "guild:1:new:2");
        assert!(!pending.iter().any(|command| matches!(command, PendingStreamCommand::Watch(_))));
        assert_eq!(pending.len(), 1);
    }

    #[tokio::test]
    async fn pending_voice_state_flushes_after_gateway_ready_and_replays_worker_request() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::{accept_async, connect_async};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let message = ws.next().await.unwrap().unwrap();
            serde_json::from_str::<Value>(&message.into_text().unwrap()).unwrap()
        });
        let (ws, _) = connect_async(format!("ws://{addr}")).await.unwrap();
        let (mut sink, _) = ws.split();
        let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut pending = Some(PendingVoiceState {
            guild: None,
            channel: Some("call-channel".into()),
            self_mute: true,
            self_deaf: false,
            self_video: false,
        });
        flush_pending_voice(&mut sink, &events, &mut pending).await.unwrap();
        assert!(pending.is_none());
        assert_eq!(
            rx.recv().await,
            Some(GatewayEvent::VoiceRequest {
                guild: None,
                channel: Some("call-channel".into()),
                self_mute: true,
                self_deaf: false,
                self_video: false,
            })
        );
        let payload = server.await.unwrap();
        assert_eq!(payload["op"], 4);
        assert_eq!(payload["d"]["guild_id"], Value::Null);
        assert_eq!(payload["d"]["channel_id"], "call-channel");
        assert_eq!(payload["d"]["self_mute"], true);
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
        let ready = json!({"users":[{"id":"u1","username":"friend"}],
            "private_channels": [
                {"id":"20","type":1,"last_message_id":"105","recipient_ids":["u1"],"recipients":[]},
                {"id":"partial"}, {"type":1}
            ], "relationships":[{"user_id":"u1","type":1},{"id":"bad","type":"invalid"}],
            "read_state": {"version":5,"entries": [
                {"id":"20","last_message_id":"100","mention_count":0},
                {"channel_id":"21","last_read_id":"99","mention_count":1},
                {"id":""}, {"id":"22","ignored_partial_field":true}
            ]}, "guilds": [
                {"id":"100","properties":{"name":"Server","icon":"ic"},"channels":[
                    {"id":"31","type":0,"name":"later","position":2},
                    {"id":"30","type":0,"name":"first","position":1},
                    {"id":"32","type":11,"name":"thread"}, {"type":0}
                ]},
                {"id":"101","unavailable":true}
            ]});
        let Ready { private_channels: channels, dms_complete, read_states: reads, guild_channels: guilds, guilds: servers, friends } = parse_ready(&ready);
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].recipients[0].username, "friend");
        assert!(dms_complete);
        assert_eq!(servers, None, "a server without a name has to be asked for");
        assert_eq!(friends.unwrap()[0].friend_id(), "u1");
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
        let named = json!({"guilds": [{"id": "100", "properties": {"name": "Server", "icon": "ic"}}, {"id": "101", "name": "Flat"}],
            "private_channels": [{"id": "20", "type": 1, "recipient_ids": ["gone"]}],
            "relationships": [{"id": "gone", "type": 1}]});
        let ready = parse_ready(&named);
        let servers = ready.guilds.unwrap();
        assert_eq!((servers[0].name.as_str(), servers[0].icon.as_deref()), ("Server", Some("ic")));
        assert_eq!((servers[1].name.as_str(), servers[1].icon.as_deref()), ("Flat", None));
        assert!(!ready.dms_complete && ready.friends.is_none(), "people READY doesn't describe have to be asked for");
        let empty = parse_ready(&json!({}));
        assert!(empty.private_channels.is_empty() && empty.read_states.is_empty() && empty.guild_channels.is_empty());
        assert!(!empty.dms_complete && empty.guilds.is_none() && empty.friends.is_none());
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
