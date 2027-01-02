//! Voice channels in the sidebar, ringing, stages, the soundboard, and moderating people in voice.

use super::dialog::{Dialog, Field, Tone, button};
use super::icons::Round;
use super::menu::MenuItem;
use super::*;
use crate::worker::sounds::{self, Sound};
use serde_json::{Value, json};

const STAGE: u8 = 13;
const STATUS_LENGTH: usize = 500;
const TOPIC_LENGTH: usize = 120;

/// What a server decided about someone in its voice channels.
#[derive(Clone, Debug, Default, PartialEq)]
struct Standing {
    mute: bool,
    deaf: bool,
    /// In a stage's audience.
    suppress: bool,
    /// They raised their hand, or were invited to speak when not suppressed.
    hand: bool,
}

/// Why someone's voice is held back.
pub(super) struct Held {
    pub(super) glyph: &'static rune::Icon,
    pub(super) words: &'static str,
    /// A moderator did it, so they can't undo it themselves.
    pub(super) by_server: bool,
}

/// A change to whether we speak on a stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum StageStep {
    Accept,
    Refuse,
    StepDown,
    Speak,
    Lower,
    Raise,
}

impl StageStep {
    /// It answers an invitation.
    pub(super) fn answers(self) -> bool {
        matches!(self, Self::Accept | Self::Refuse)
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Accept => "stage-accept",
            Self::Refuse => "stage-refuse",
            Self::StepDown => "stage-step-down",
            Self::Speak => "stage-speak",
            Self::Lower => "stage-lower",
            Self::Raise => "stage-raise",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Accept | Self::Speak => tr("Speak"),
            Self::Refuse => tr("Stay in the audience"),
            Self::StepDown => tr("Move to audience"),
            Self::Lower => tr("Lower hand"),
            Self::Raise => tr("Raise hand"),
        }
    }

    pub(super) fn glyph(self) -> &'static rune::Icon {
        match self {
            Self::Accept | Self::Speak => &icons::MIC,
            Self::Refuse | Self::StepDown => &icons::PEOPLE,
            Self::Lower => &icons::HAND_DOWN,
            Self::Raise => &icons::HAND,
        }
    }
}

#[derive(Default)]
pub struct Calling {
    /// Who is rung in each private call.
    calls: HashMap<String, Vec<String>>,
    /// The private channel to ring once our call there exists.
    starting: Option<String>,
    ring: Option<Sound>,
    standing: HashMap<String, Standing>,
    /// Topics of running stages, by channel.
    stages: HashMap<String, String>,
    /// What voice channels say they are about.
    statuses: HashMap<String, String>,
    statuses_asked: HashSet<String>,
    /// Soundboard sounds by server; "" holds Discord's own.
    sounds: HashMap<String, Result<Vec<Value>, String>>,
}

impl State {
    pub(super) fn my_id(&self) -> &str {
        self.session.me.as_ref().map_or("", |me| me.id.as_str())
    }

    fn standing(&self, user: &str) -> Standing {
        self.calling.standing.get(user).cloned().unwrap_or_default()
    }

    /// Whether the server lets this person be heard.
    pub(super) fn may_be_heard(&self, user: &str) -> bool {
        self.calling.standing.get(user).is_none_or(|s| !s.mute && !s.suppress)
    }

    /// Who can talk in our call, by name: each one, and whether they are muted and deafened.
    pub(super) fn roster(&self) -> Vec<(User, bool, bool)> {
        let Some(channel) = self.voice_call.channel() else { return Vec::new() };
        let stage = self.channel(channel).is_some_and(|c| c.kind == STAGE);
        let mut people: Vec<_> = self
            .voice_call
            .participants_in(channel)
            .map(|(id, at)| (id, at, self.standing(id)))
            .filter(|(.., standing)| !(stage && standing.suppress))
            .map(|(id, at, standing)| (self.voice_user(id), at.muted || standing.mute, at.deafened || standing.deaf))
            .collect();
        people.sort_by_cached_key(|(user, ..)| (user.display().to_lowercase(), user.id.clone()));
        people
    }

    /// The call is over here: we left, reloaded or logged out.
    pub(super) fn end_call(&mut self) {
        self.quiet_everyone();
        self.voice_call.end();
        self.calling = Calling::default();
        sounds::stop_ring();
    }

    /// A new gateway session tells everything about calls again; the worker rejoins ours.
    pub(super) fn calls_restart(&mut self) {
        self.voice_call.forget_participants();
        self.quiet_everyone();
        self.calling = Calling { sounds: std::mem::take(&mut self.calling.sounds), ..Default::default() };
        self.sync_ring();
    }

    fn note_standing(&mut self, state: &Value) {
        let Some(user) = state["user_id"].as_str() else { return };
        if state["channel_id"].is_null() {
            self.calling.standing.remove(user);
            return;
        }
        let on = |key: &str| state[key] == true;
        let standing = Standing { mute: on("mute"), deaf: on("deaf"), suppress: on("suppress"), hand: state["request_to_speak_timestamp"].is_string() };
        self.calling.standing.insert(user.to_owned(), standing);
    }

    pub(super) fn calls_dispatch(&mut self, kind: &str, data: &Value, tx: &mut Tx) -> bool {
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let channel = data["channel_id"].as_str().unwrap_or_default().to_owned();
        match kind {
            "READY" | "READY_SUPPLEMENTAL" => {
                for guild in data["guilds"].as_array().into_iter().flatten() {
                    guild["voice_states"].as_array().into_iter().flatten().for_each(|v| self.note_standing(v));
                    self.note_stages(guild);
                }
            }
            "GUILD_CREATE" => {
                data["voice_states"].as_array().into_iter().flatten().for_each(|v| self.note_standing(v));
                self.note_stages(data);
            }
            "VOICE_STATE_UPDATE" => {
                self.note_standing(data);
                self.sync_ring();
            }
            "STAGE_INSTANCE_CREATE" | "STAGE_INSTANCE_UPDATE" => {
                self.calling.stages.insert(channel, data["topic"].as_str().unwrap_or_default().to_owned());
            }
            "STAGE_INSTANCE_DELETE" => _ = self.calling.stages.remove(&channel),
            "CHANNEL_INFO" | "CHANNEL_STATUSES" => {
                for c in data["channels"].as_array().into_iter().flatten() {
                    self.note_status(c);
                }
            }
            "VOICE_CHANNEL_STATUS_UPDATE" => self.note_status(data),
            "GUILD_SOUNDBOARD_SOUND_CREATE" | "GUILD_SOUNDBOARD_SOUND_UPDATE" | "GUILD_SOUNDBOARD_SOUND_DELETE" | "GUILD_SOUNDBOARD_SOUNDS_UPDATE" => {
                // Loaded again when the soundboard is opened next.
                let _ = data["guild_id"].as_str().map(|g| self.calling.sounds.remove(g));
            }
            "VOICE_CHANNEL_EFFECT_SEND" => return self.hear_effect(data),
            "CALL_CREATE" | "CALL_UPDATE" => {
                let ringing: Vec<String> = list(&data["ringing"]).iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                let known = self.calling.calls.get(&channel).is_some_and(|r| r.iter().any(|u| u == self.my_id()));
                let rung = ringing.iter().any(|u| u == self.my_id());
                self.calling.calls.insert(channel.clone(), ringing);
                // Who is already in a call from before we connected comes only here.
                for v in list(&data["voice_states"]) {
                    let (Some(user), Some(session)) = (v["user_id"].as_str(), v["session_id"].as_str()) else { continue };
                    if user != self.my_id() {
                        let on = |key: &str| v[key] == true;
                        self.voice_call.note_call_member(user.to_owned(), channel.clone(), session.to_owned(), on("self_mute"), on("self_deaf"));
                    }
                }
                if self.calling.starting.as_deref() == Some(channel.as_str()) && kind == "CALL_CREATE" {
                    self.calling.starting = None;
                    self.call_or_notice(tr("Calling"), Request::post(format!("/channels/{channel}/call/ring"), json!({"recipients": null})));
                }
                self.sync_ring();
                if rung && !known && self.incoming_call().is_some() {
                    self.announce_call(&channel, tx);
                }
            }
            "CALL_DELETE" => {
                self.calling.calls.remove(&channel);
                self.voice_call.call_ended(&channel);
                self.sync_ring();
            }
            _ => return false,
        }
        true
    }

    fn note_stages(&mut self, guild: &Value) {
        for s in guild["stage_instances"].as_array().into_iter().flatten() {
            if let Some(channel) = s["channel_id"].as_str() {
                self.calling.stages.insert(channel.to_owned(), s["topic"].as_str().unwrap_or_default().to_owned());
            }
        }
    }

    fn note_status(&mut self, channel: &Value) {
        let Some(id) = channel["id"].as_str() else { return };
        match channel["status"].as_str().filter(|s| !s.is_empty()) {
            Some(status) => _ = self.calling.statuses.insert(id.to_owned(), status.to_owned()),
            None => _ = self.calling.statuses.remove(id),
        }
    }

    /// Asks once what a server's voice channels are about.
    pub(super) fn ask_statuses(&mut self) {
        let Some(guild) = self.location.guild.as_ref().filter(|g| *g != DMS && *g != FRIENDS) else { return };
        if !self.session.online || self.calling.statuses_asked.contains(guild) || !self.channels.get(guild).is_some_and(|l| l.iter().any(Channel::is_voice)) {
            return;
        }
        let guild = guild.clone();
        self.gateway_send(json!({"op": 43, "d": {"guild_id": guild, "fields": ["status"]}}));
        self.calling.statuses_asked.insert(guild);
    }

    // Ringing

    /// The call that rings for us.
    pub(super) fn incoming_call(&self) -> Option<&str> {
        let mut calls = self.calling.calls.iter();
        let (channel, _) = calls.find(|(c, ringing)| !self.voice_call.is_in(c) && ringing.iter().any(|u| u == self.my_id()))?;
        Some(channel)
    }

    /// We called and nobody has answered yet.
    fn calling_out(&self) -> bool {
        let Some(channel) = self.voice_call.channel() else { return false };
        let answered = self.voice_call.participants_in(channel).any(|(user, _)| user != self.my_id());
        !answered && self.calling.calls.get(channel).is_some_and(|ringing| ringing.iter().any(|u| u != self.my_id()))
    }

    pub(super) fn sync_ring(&mut self) {
        let wanted = if self.incoming_call().is_some_and(|c| !self.rings_silently(c)) {
            Some(Sound::Ring)
        } else {
            self.calling_out().then_some(Sound::RingOut)
        };
        if wanted != self.calling.ring {
            sounds::stop_ring();
            if let Some(sound) = wanted {
                sounds::play(sound);
            }
            self.calling.ring = wanted;
        }
    }

    /// A call in `channel` shows, but makes no sound.
    pub(super) fn rings_silently(&self, channel: &str) -> bool {
        self.do_not_disturb() || self.is_muted(channel)
    }

    fn announce_call(&self, channel: &str, _: &mut Tx) {
        if self.rings_silently(channel) {
            return;
        }
        let name = self.channel(channel).map(Channel::title).unwrap_or_default();
        self.post_system_notification(&IncomingNotification {
            channel_id: channel.to_owned(),
            guild_id: None,
            message_id: format!("call-{channel}"),
            channel_name: name.clone(),
            author: name,
            preview: tr("Incoming call").to_owned(),
            is_dm: true,
            is_mention: false,
            expires_at: self.now,
            account: None,
        });
    }

    /// Joins the private channel's call, or starts one and rings the others.
    pub(super) fn start_call(&mut self, channel: &str) {
        let id = channel.to_owned();
        if self.calling.calls.contains_key(channel) {
            return self.join_voice_channel(None, id);
        }
        let start = |s: &mut State, id: String| {
            s.calling.starting = Some(id.clone());
            s.join_voice_channel(None, id);
        };
        // Someone who isn't a friend may not be called.
        if self.channel(channel).is_some_and(|c| c.kind == 1) {
            self.call(Request::get(format!("/channels/{id}/call")), move |s, result, _| match result {
                Ok(v) if v["ringable"] == false => s.overlays.notice = Some(tr("You can't call this person.").to_owned()),
                Ok(_) => start(s, id),
                Err(e) => s.overlays.notice = Some(tf!("{what} failed: {e}", what = tr("Calling"), e = e)),
            });
        } else {
            start(self, id);
        }
    }

    fn answer_ring(&mut self, channel: &str, accept: bool) {
        if accept {
            self.join_voice_channel(None, channel.to_owned());
        } else {
            self.call_or_notice(tr("Declining"), Request::post(format!("/channels/{channel}/call/stop-ringing"), json!({})));
        }
        let me = self.my_id().to_owned();
        if let Some(ringing) = self.calling.calls.get_mut(channel) {
            ringing.retain(|u| *u != me);
        }
        self.sync_ring();
    }

    /// Ctrl+Enter answers a call and Escape declines it, while the keys are the call's.
    pub(super) fn ring_key(&mut self, ev: &KeyEvent) -> bool {
        match ev.key {
            Key::Enter if ev.mods.cmd => self.answer_incoming(true),
            Key::Escape => self.answer_incoming(false),
            _ => false,
        }
    }

    /// Answers the call that rings, if one does.
    pub(super) fn answer_incoming(&mut self, accept: bool) -> bool {
        let Some(channel) = self.incoming_call().map(str::to_owned) else { return false };
        self.answer_ring(&channel, accept);
        true
    }

    // Moderation

    fn change_member(&mut self, what: &'static str, guild: &str, user: &str, change: Value) {
        self.call_or_notice(what, Request::patch(format!("/guilds/{guild}/members/{user}"), change));
    }

    pub(super) fn call_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        let Some(voice_call::Participant { channel, .. }) = self.voice_call.participant(&user.id) else { return };
        let Some(guild) = self.channel_guild(channel).filter(|g| *g != DMS).map(str::to_owned) else { return };
        let standing = self.standing(&user.id);
        let item = |label: &str, what: &'static str, change: Value| {
            let (g, u) = (guild.clone(), user.id.clone());
            MenuItem::new(label, move |s, _| s.change_member(what, &g, &u, change.clone()))
        };
        items.push(MenuItem::Separator);
        if self.channel(channel).is_some_and(|c| c.kind == STAGE) && self.can(channel, perm::MUTE_MEMBERS) {
            let (g, c, u) = (guild.clone(), channel.clone(), user.id.clone());
            let label = if standing.suppress { tr("Invite to speak") } else { tr("Move to audience") };
            let who = if user.id == self.my_id() { "@me".to_owned() } else { u };
            items.push(MenuItem::new(label, move |s, _| {
                let change = json!({"channel_id": c, "suppress": !standing.suppress});
                s.call_or_notice(tr("Changing the stage"), Request::patch(format!("/guilds/{g}/voice-states/{who}"), change));
            }));
        } else if self.can(channel, perm::MUTE_MEMBERS) {
            let label = if standing.mute { tr("Remove server mute") } else { tr("Server mute") };
            items.push(item(label, tr("Muting"), json!({"mute": !standing.mute})));
        }
        if self.can(channel, perm::DEAFEN_MEMBERS) {
            let label = if standing.deaf { tr("Remove server deafen") } else { tr("Server deafen") };
            items.push(item(label, tr("Deafening"), json!({"deaf": !standing.deaf})));
        }
        if self.can(channel, perm::MOVE_MEMBERS) {
            let open = |c: &&Channel| c.is_voice() && c.id != *channel && self.can(&c.id, perm::CONNECT | perm::VIEW_CHANNEL);
            let targets: Vec<MenuItem> = self.channels.get(&guild).into_iter().flatten().filter(open)
                .map(|c| item(&c.title(), tr("Moving"), json!({"channel_id": c.id}))).collect();
            if !targets.is_empty() {
                items.push(MenuItem::sub(tr("Move to"), targets));
            }
            if user.id != self.my_id() {
                items.push(item(tr("Disconnect"), tr("Disconnecting"), json!({"channel_id": null})));
            }
        }
    }

    // Stages and statuses

    fn stage_moderator(&self, channel: &str) -> bool {
        self.can(channel, perm::MUTE_MEMBERS | perm::MOVE_MEMBERS | perm::MANAGE_CHANNELS)
    }

    fn change_my_standing(&mut self, channel: &str, change: Value) {
        let Some(guild) = self.voice_call.guild().map(str::to_owned) else { return };
        let mut body = change;
        body["channel_id"] = channel.into();
        self.call_or_notice(tr("Changing the stage"), Request::patch(format!("/guilds/{guild}/voice-states/@me"), body));
    }

    /// What we may do about speaking on this stage now.
    pub(super) fn stage_steps(&self, channel: &str) -> &'static [StageStep] {
        if !self.voice_call.is_in(channel) || !self.in_stage() {
            return &[];
        }
        let me = self.standing(self.my_id());
        if me.hand && !me.suppress {
            &[StageStep::Accept, StageStep::Refuse]
        } else if !me.suppress {
            &[StageStep::StepDown]
        } else if self.can(channel, perm::MUTE_MEMBERS) {
            &[StageStep::Speak]
        } else if me.hand {
            &[StageStep::Lower]
        } else if self.can(channel, perm::REQUEST_TO_SPEAK) {
            &[StageStep::Raise]
        } else {
            &[]
        }
    }

    pub(super) fn take_stage_step(&mut self, channel: &str, step: StageStep) {
        let change = match step {
            StageStep::Accept => json!({"suppress": false, "request_to_speak_timestamp": null}),
            StageStep::Refuse => json!({"suppress": true, "request_to_speak_timestamp": null}),
            StageStep::StepDown => json!({"suppress": true}),
            StageStep::Speak => json!({"suppress": false}),
            StageStep::Lower => json!({"request_to_speak_timestamp": null}),
            StageStep::Raise => {
                let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                json!({"request_to_speak_timestamp": now})
            }
        };
        self.change_my_standing(channel, change);
    }

    // The call as shown

    pub(super) fn in_stage(&self) -> bool {
        self.voice_call.channel().and_then(|id| self.channel(id)).is_some_and(|c| c.kind == STAGE)
    }

    /// On a stage: they only listen, or haven't answered an invitation to speak.
    pub(super) fn listens(&self, user: &str) -> bool {
        self.calling.standing.get(user).is_some_and(|s| s.suppress || s.hand)
    }

    pub(super) fn raised_hand(&self, user: &str) -> bool {
        self.calling.standing.get(user).is_some_and(|s| s.suppress && s.hand)
    }

    /// We are in a stage's audience.
    pub(super) fn in_audience(&self) -> bool {
        self.in_stage() && self.listens(self.my_id())
    }

    /// Who only listens to our stage: raised hands first, then by id, as looking up the names of
    /// thousands takes too long.
    pub(super) fn audience(&self) -> Rc<[String]> {
        let Some(channel) = self.voice_call.channel().filter(|_| self.in_stage()) else { return Rc::default() };
        let mut list: Vec<&String> = self.voice_call.participants_in(channel).map(|(user, _)| user).filter(|user| self.listens(user)).collect();
        list.sort_by_cached_key(|user| (!self.raised_hand(user), user.len(), *user));
        list.into_iter().cloned().collect()
    }

    /// Why someone isn't heard or doesn't hear, if so.
    pub(super) fn voice_held(&self, user: &str) -> Option<Held> {
        let standing = self.standing(user);
        let (muted, deafened) = match self.voice_call.participant(user) {
            // Ours is known before Discord repeats it.
            Some(at) if user == self.my_id() && self.voice_call.is_in(&at.channel) => (self.voice_call.muted(), self.voice_call.deafened()),
            Some(at) => (at.muted, at.deafened),
            None => (false, false),
        };
        let held = |glyph: &'static rune::Icon, words: &'static str, by_server: bool| Some(Held { glyph, words, by_server });
        if standing.deaf {
            held(&icons::HEADPHONES_OFF, tr(" · server deafened"), true)
        } else if standing.mute {
            held(&icons::MIC_OFF, tr(" · server muted"), true)
        } else if deafened {
            held(&icons::HEADPHONES_OFF, tr(" · deafened"), false)
        } else if muted {
            held(&icons::MIC_OFF, tr(" · muted"), false)
        } else {
            None
        }
    }

    /// The voice connection in words, and their colour.
    pub(super) fn voice_status_line(&self, p: &Pal) -> (String, Color) {
        match self.voice_call.status() {
            None | Some(VoiceStatus::Connecting) => (tr("Voice connecting…").to_owned(), p.muted),
            Some(VoiceStatus::Connected | VoiceStatus::Speaking(..) | VoiceStatus::CameraFailed(_)) => (tr("Voice connected").to_owned(), p.green),
            Some(VoiceStatus::Retrying(why)) => (tf!("Voice reconnecting: {why}", why = why), p.danger),
            Some(VoiceStatus::Failed(why)) => (tf!("Voice failed: {why}", why = why), p.danger),
        }
    }

    /// What keeps the call from going on, for a line above its tiles.
    pub(super) fn call_trouble(&self, p: &Pal) -> Option<(String, Color)> {
        match self.voice_call.status() {
            Some(VoiceStatus::Connected | VoiceStatus::Speaking(..) | VoiceStatus::CameraFailed(_)) => {
                self.calling_out().then(|| (tr("Calling…").to_owned(), p.muted))
            }
            _ => Some(self.voice_status_line(p)),
        }
    }

    /// The stage's topic, or the server the call is in.
    pub(super) fn call_about(&self) -> Option<String> {
        let topic = self.voice_call.channel().and_then(|c| self.calling.stages.get(c)).filter(|topic| !topic.is_empty());
        topic.cloned().or_else(|| self.call_server())
    }

    pub(super) fn call_server(&self) -> Option<String> {
        self.voice_call.guild().and_then(|g| self.guilds.get(g)).map(|g| g.name.clone())
    }

    fn ask_stage(&mut self, channel: &str, tx: &mut Tx) {
        let now = self.calling.stages.get(channel).cloned();
        let running = now.is_some();
        let fields = vec![Field::text("topic", tr("Topic"), now.as_deref().unwrap_or_default())];
        let id = channel.to_owned();
        let (title, action) = if running { (tr("Edit stage"), tr("Save")) } else { (tr("Start stage"), tr("Start")) };
        self.open_dialog(Dialog::new(title, action, fields, move |s, v, _| {
            let topic = v.text("topic").trim();
            if topic.is_empty() || topic.chars().count() > TOPIC_LENGTH {
                return s.dialog_error(tr("Write a topic of up to 120 characters."));
            }
            let request = if running {
                Request::patch(format!("/stage-instances/{id}"), json!({"topic": topic}))
            } else {
                Request::post("/stage-instances", json!({"channel_id": id, "topic": topic}))
            };
            s.submit_call(request, |_, _, _| {});
        }), tx);
    }

    fn ask_status(&mut self, channel: &str, tx: &mut Tx) {
        let now = self.calling.statuses.get(channel).cloned().unwrap_or_default();
        let id = channel.to_owned();
        self.open_dialog(Dialog::new(tr("Channel status"), tr("Save"), vec![Field::text("status", tr("What are you up to here?"), &now)], move |s, v, _| {
            let status = v.text("status").trim();
            if status.chars().count() > STATUS_LENGTH {
                return s.dialog_error(tr("A status has at most 500 characters."));
            }
            let status = if status.is_empty() { Value::Null } else { status.into() };
            s.submit_call(Request::new("PUT", format!("/channels/{id}/voice-status")).body(json!({"status": status})), |_, _, _| {});
        }), tx);
    }

    pub(super) fn call_channel_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        if c.kind == 2 {
            let here = self.voice_call.is_in(&c.id);
            if self.can(&c.id, perm::SET_VOICE_CHANNEL_STATUS) && (here || self.can(&c.id, perm::MANAGE_CHANNELS)) {
                let id = c.id.clone();
                items.push(MenuItem::new(tr("Set channel status"), move |s, tx| s.ask_status(&id, tx)));
            }
        } else if c.kind == STAGE && self.stage_moderator(&c.id) {
            let id = c.id.clone();
            let running = self.calling.stages.contains_key(&c.id);
            items.push(MenuItem::new(if running { tr("Edit stage") } else { tr("Start stage") }, move |s, tx| s.ask_stage(&id, tx)));
            if running {
                let id = c.id.clone();
                items.push(MenuItem::danger(tr("End stage"), move |s, _| s.call_or_notice(tr("Ending the stage"), Request::delete(format!("/stage-instances/{id}")))));
            }
        } else if c.is_category() {
            let shut = self.guilds.collapsed().contains(&c.id);
            let id = c.id.clone();
            items.push(MenuItem::new(if shut { tr("Expand") } else { tr("Collapse") }, move |s, _| {
                s.guilds.toggle_collapsed(&id);
            }));
            let all: Vec<String> = self.channel_guild(&c.id).and_then(|g| self.channels.get(g)).into_iter().flatten().filter(|c| c.is_category()).map(|c| c.id.clone()).collect();
            items.push(MenuItem::new(tr("Collapse all categories"), move |s, _| s.guilds.collapse(all.iter().cloned())));
            items.push(MenuItem::Separator);
        }
    }

    // Soundboard

    fn may_play(&self, sound: &Value) -> bool {
        let Some(channel) = self.voice_call.channel() else { return false };
        let Some(guild) = self.voice_call.guild() else { return false };
        let own = sound["guild_id"].as_str().is_none_or(|g| g == guild);
        let standing = self.standing(self.my_id());
        sound["available"] != false && !self.voice_call.deafened() && !self.voice_call.muted() && !standing.mute && !standing.deaf && !standing.suppress
            && self.can(channel, perm::SPEAK | perm::USE_SOUNDBOARD) && (own || (self.can(channel, perm::USE_EXTERNAL_SOUNDS) && self.has_nitro()))
    }

    pub(super) fn has_nitro(&self) -> bool {
        self.session.me.as_ref().is_some_and(|me| me.premium_type == 2)
    }

    pub(super) fn open_soundboard(&mut self) {
        if self.voice_call.guild().is_some() {
            self.load_sounds();
            self.open_page(tr("Soundboard"), soundboard_page);
        }
    }

    /// Asks for the sounds that aren't here yet or didn't load.
    fn load_sounds(&mut self) {
        let Some(guild) = self.voice_call.guild().map(str::to_owned) else { return };
        for (key, path) in [(guild.clone(), format!("/guilds/{guild}/soundboard-sounds")), (String::new(), "/soundboard-default-sounds".to_owned())] {
            if matches!(self.calling.sounds.get(&key), Some(Ok(_))) {
                continue;
            }
            self.calling.sounds.remove(&key);
            self.call(Request::get(path), move |s, result, _| {
                let sounds = result.map(|v| v["items"].as_array().or(v.as_array()).cloned().unwrap_or_default());
                s.calling.sounds.insert(key, sounds);
            });
        }
    }

    fn send_sound(&mut self, sound: &Value) {
        let Some(channel) = self.voice_call.channel().map(str::to_owned) else { return };
        if !self.may_play(sound) {
            return self.toast(tr("You can't play this sound here."));
        }
        let mut body = json!({"sound_id": sound["sound_id"]});
        if sound["guild_id"].is_string() {
            body["source_guild_id"] = sound["guild_id"].clone();
        }
        self.call_or_notice(tr("Playing the sound"), Request::post(format!("/channels/{channel}/send-soundboard-sound"), body));
    }

    /// Someone (maybe us) played a sound in a call.
    fn hear_effect(&mut self, data: &Value) -> bool {
        let id = data["sound_id"].as_str().map(str::to_owned).or_else(|| data["sound_id"].as_u64().map(|n| n.to_string()));
        let ours = data["channel_id"].as_str().is_some_and(|c| self.voice_call.is_in(c));
        if let Some(id) = id.filter(|_| ours && !self.voice_call.deafened()) {
            let own = data["user_id"].as_str().map_or(1.0, |u| self.volume_of(u));
            let volume = data["sound_volume"].as_f64().unwrap_or(1.0) as f32 * own * crate::config::get().soundboard_volume;
            self.cmd(Cmd::PlaySound { id, volume });
        }
        false
    }

    pub(super) fn preview_sound(&self, sound: &Value) {
        let id = sound["sound_id"].as_str().map(str::to_owned).or_else(|| sound["sound_id"].as_u64().map(|n| n.to_string()));
        if let Some(id) = id {
            self.cmd(Cmd::PlaySound { id, volume: sound["volume"].as_f64().unwrap_or(1.0) as f32 });
        }
    }
}

fn soundboard_page(s: &State, p: &Pal) -> El {
    let cfg = crate::config::get();
    let percent = format!("{:.0}%", cfg.soundboard_volume * 100.0);
    let shift = |by: f32| move |s: &mut State| tweak(s, |c| c.soundboard_volume = ((c.soundboard_volume + by) * 10.0).round() / 10.0);
    let mut out = col().w_full().gap(sc(12.0)).child(setting_row(tr("Soundboard volume"), tr("For sounds anyone plays, on this computer."), p,
        stepper("soundboard-volume", tr("Soundboard volume"), percent, p, shift(-0.1), shift(0.1))));
    let guild = s.voice_call.guild().unwrap_or_default();
    let name = s.guilds.list().iter().find(|g| g.id == guild).map(|g| g.name.clone()).unwrap_or_default();
    for (key, title) in [(guild, name.as_str()), ("", tr("Discord's sounds"))] {
        out = out.child(text(title.to_uppercase()).font(style(12.0, 700.0)).color(p.muted));
        let note = |words: String| text(words).font(style(14.0, 400.0)).color(p.muted).wrap();
        out = match s.calling.sounds.get(key) {
            None => out.child(note(tr("Loading sounds…").to_owned())),
            Some(Err(e)) => out.child(failed(format!("sounds-retry-{key}"), tf!("Could not load this: {e}", e = e), p, |s, _| s.load_sounds())),
            Some(Ok(list)) if list.is_empty() => out.child(note(tr("This server has no sounds of its own.").to_owned())),
            Some(Ok(list)) => out.child(row().w_full().flex_wrap().gap(sc(8.0)).children(list.iter().map(|sound| {
                let name = sound["name"].as_str().unwrap_or_default().to_owned();
                let (may, chosen) = (s.may_play(sound), sound.clone());
                row()
                    .key(format!("play-{}", sound["sound_id"].as_str().map(str::to_owned).unwrap_or_else(|| sound["sound_id"].to_string())))
                    .role("button")
                    .label(tf!("Play {name}", name = name))
                    .focusable(true)
                    .h(sc(40.0))
                    .px(sc(12.0))
                    .gap(sc(8.0))
                    .center_y()
                    .radius(sc(6.0))
                    .fill(p.input)
                    .reacts(p.selected)
                    .group_opacity(if may { 1.0 } else { 0.4 }, if may { 1.0 } else { 0.4 })
                    .child(text(sound["emoji_name"].as_str().unwrap_or("🔊").to_owned()).font(style(18.0, 400.0)))
                    .child(text(name).font(style(14.0, 500.0)).color(p.text))
                    .on_press(move |s: &mut State| s.send_sound(&chosen))
            }))),
        };
    }
    out
}

/// The card shown while someone calls us.
pub(super) fn ring_view(s: &State, p: &Pal) -> Option<El> {
    let id = s.incoming_call()?.to_owned();
    let channel = s.channel(&id);
    let title = channel.map_or_else(|| tr("Someone").to_owned(), Channel::title);
    let icon = channel.and_then(|c| match &c.recipients[..] {
        [u] if c.kind == 1 => u.avatar_url(),
        _ => c.icon_url(),
    });
    let members = channel.filter(|c| c.kind == 3).map(|c| c.recipients.len() + 1);
    let kind = if members.is_some() { tr("Incoming group call") } else { tr("Incoming call") };
    let line = |words: String, size: f32, weight: f32, color: Color| {
        text(words).font(style(size, weight)).color(color).w_full().align(rune::Align::Center).max_lines(1)
    };
    let answer = |key: &'static str, label: &str, glyph: &'static rune::Icon, look: Round, accept: bool| {
        let id = id.clone();
        col()
            .items_center()
            .gap(sc(6.0))
            .child(icons::round_button(key, label, glyph, look, p, move |s, _| s.answer_ring(&id, accept)))
            .child(text(label.to_owned()).font(style(12.0, 500.0)).color(p.muted))
    };
    let card = col()
        .key("incoming-call")
        .role("alertdialog")
        .label(tf!("{name} is calling", name = title))
        .w(sc(280.0))
        .padding(sc(20.0))
        .gap(sc(6.0))
        .items_center()
        .radius(sc(10.0))
        .fill(p.panel)
        .border(1.0, p.edge)
        .shadow(sc(8.0), sc(32.0), Color::BLACK.alpha(0.35))
        .child(avatar(s, &title, &id, 80.0, icon, p))
        .child(line(title, 18.0, 700.0, p.text))
        .child(line(kind.to_owned(), 14.0, 400.0, p.muted))
        .children(members.map(|count| line(tf!("{count} members", count = count), 13.0, 400.0, p.muted)))
        .child(
            row()
                .gap(sc(40.0))
                .pt(sc(10.0))
                .child(answer("call-decline", tr("Decline"), &icons::HANG_UP, Round::Leave, false))
                .child(answer("call-accept", tr("Accept"), &icons::PHONE, Round::Accept, true)),
        );
    Some(layer(col()).key("ring-area").pin(Some(0.0), Some(sc(56.0)), Some(0.0), None).items_center().modal_exempt(true).child(card))
}

/// Marks a shared screen.
pub(super) fn live_badge() -> El {
    el().h(sc(16.0)).px(sc(6.0)).center().radius(sc(8.0)).fill(c("#da373c")).child(text(tr("LIVE")).font(style(10.0, 700.0)).color(Color::WHITE))
}

/// An invitation to speak on the stage, with its answers.
pub(super) fn invitation_view(s: &State, p: &Pal) -> Option<El> {
    let channel = s.voice_call.channel()?;
    let steps = s.stage_steps(channel);
    steps.iter().any(|step| step.answers()).then(|| {
        row()
            .key("call-invitation")
            .role("status")
            .w_full()
            .flex_wrap()
            .justify_center()
            .center_y()
            .gap(sc(8.0))
            .padding(sc(8.0))
            .radius(sc(8.0))
            .fill(p.panel)
            .border(1.0, p.green)
            .child(text(tr("You're invited to speak.")).font(style(14.0, 600.0)).color(p.text))
            .children(steps.iter().copied().map(|step| {
                let id = channel.to_owned();
                let tone = if step == StageStep::Accept { Tone::Primary } else { Tone::Plain };
                button(format!("call-{}", step.key()), step.label(), tone, p, move |s, _| s.take_stage_step(&id, step))
            }))
    })
}

/// A compact action under a voice channel; a long name is cut short.
fn chip(key: String, label: &str, glyph: &'static rune::Icon, p: &Pal, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    row().w_full().pl(sc(28.0)).pr(sc(4.0)).child(
        row()
            .key(key)
            .role("button")
            .label(label.to_owned())
            .help(label.to_owned())
            .focusable(true)
            .shrink()
            .min_w(0.0)
            .h(sc(28.0))
            .px(sc(8.0))
            .gap(sc(6.0))
            .center_y()
            .radius(control_radius())
            .fill(p.hover)
            .reacts(p.selected)
            .child(rune::icon(glyph, sc(16.0)).color(p.muted))
            .child(text(label.to_owned()).font(style(12.0, 600.0)).color(p.text).max_lines(1).shrink().min_w(0.0))
            .on_press(press),
    )
}

fn participant(s: &State, channel: &str, user: &str, p: &Pal) -> El {
    let person = s.voice_user(user);
    let (speaking, held, live) = (s.is_speaking(user), s.voice_held(user), s.voice_call.is_live(user));
    let name = voice_display_name(s, user);
    let words = if speaking { tr(" · speaking") } else { held.as_ref().map_or("", |h| h.words) };
    let flags = format!("{words}{}", if live { tr(" · live") } else { "" });
    row()
        .key(format!("voice-participant-{channel}-{user}"))
        .role("button")
        .label(tf!("Voice participant {name}{flags}", name = name, flags = flags))
        .focusable(true)
        .w_full()
        .h(sc(30.0))
        .pl(sc(32.0))
        .pr(sc(8.0))
        .gap(sc(6.0))
        .center_y()
        .radius(control_radius())
        .reacts(p.hover)
        .child(
            avatar(s, person.display(), user, 20.0, person.avatar_url(), p)
                .radius(sc(10.0))
                .border(2.0, if speaking { p.green } else { Color::TRANSPARENT }),
        )
        .child(
            text(name)
                .font(style(13.0, if speaking { 600.0 } else { 400.0 }))
                .color(if speaking { p.text } else { p.muted })
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .max_lines(1),
        )
        .children(held.map(|h| rune::icon(h.glyph, sc(14.0)).color(if h.by_server { p.danger } else { p.muted })))
        .children(live.then(live_badge))
        .on_press({
            let person = person.clone();
            move |s: &mut State, tx: &mut Tx| s.show_profile_at(person.clone(), tx)
        })
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&person)))
}

/// How many listen to a stage, and how many of them want to speak.
fn audience_line(channel: &str, count: usize, hands: usize, p: &Pal) -> El {
    let words = if count == 1 { tr("1 in the audience").to_owned() } else { tf!("{count} in the audience", count = count) };
    row()
        .key(format!("voice-audience-{channel}"))
        .w_full()
        .h(sc(28.0))
        .pl(sc(32.0))
        .pr(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .child(rune::icon(&icons::HEADPHONES, sc(16.0)).color(p.muted))
        .child(text(words).font(style(13.0, 400.0)).color(p.muted).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
        .children((hands > 0).then(|| {
            row()
                .role("img")
                .label(tf!("Raised hands: {count}", count = hands))
                .gap(sc(2.0))
                .center_y()
                .child(rune::icon(&icons::HAND, sc(14.0)).color(p.link))
                .child(text(hands.to_string()).font(style(12.0, 600.0)).color(p.link))
        }))
}

/// A voice or stage channel in the sidebar, with the people in it and what we can do there.
pub(super) fn voice_channel_view(s: &State, ch: &Channel, p: &Pal) -> Vec<El> {
    let id = ch.id.clone();
    let guild = s.location.guild.clone();
    let active = s.voice_call.is_in(&id);
    let stage = ch.kind == STAGE;
    let about = if stage { s.calling.stages.get(&id) } else { s.calling.statuses.get(&id) };
    let join = id.clone();
    let mut out = vec![
        row()
            .key(format!("voice-{id}"))
            .role("button")
            .label(if active { tf!("Show {name}", name = ch.title()) } else { tf!("Join {name}", name = ch.title()) })
            .focusable(true)
            .keyboard_focus_only()
            .w_full()
            .min_h(sc(34.0))
            .px(sc(8.0))
            .py(sc(4.0))
            .gap(sc(8.0))
            .center_y()
            .radius(control_radius())
            .chosen(active && s.call_shown(), p)
            .child(rune::icon(if stage { &icons::STAGE } else { &icons::SPEAKER }, sc(20.0)).color(if active { p.green } else { p.muted }))
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(text(ch.title()).font(style(16.0, 500.0)).color(if active { p.text } else { p.muted }).w_full().max_lines(1))
                    .children(about.map(|about| text(about.clone()).font(style(12.0, 400.0)).color(p.muted).w_full().max_lines(1))),
            )
            .on_press(move |s: &mut State| if active { s.show_call(!s.call_shown()) } else { s.join_voice_channel(guild.clone(), join.clone()) })
            .on_secondary_press({
                let id = id.clone();
                move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
            }),
    ];
    let mut people: Vec<_> = s
        .voice_call
        .participants_in(&id)
        .filter(|(user, _)| !(stage && s.listens(user)))
        .map(|(user, _)| (voice_display_name(s, user).to_lowercase(), user))
        .collect();
    people.sort();
    for (_, user) in people {
        out.push(participant(s, &id, user, p));
        if let Some(image) = s.voice_call.preview(user) {
            // Smaller where the sidebar is narrow.
            let still = el().key(format!("stream-preview-{user}")).aspect_fit(16.0 / 9.0).max_w(sc(160.0)).max_h(sc(90.0)).radius(sc(4.0));
            out.push(col().w_full().pl(sc(34.0)).pr(sc(8.0)).child(still.pixels_fit(image.pixels(), SurfaceFit::Fit)));
        }
    }
    if stage {
        // An audience can be thousands; the call itself lists them.
        let (mut count, mut hands) = (0, 0);
        for (user, _) in s.voice_call.participants_in(&id).filter(|(user, _)| s.listens(user)) {
            count += 1;
            hands += usize::from(s.raised_hand(user));
        }
        if count > 0 {
            out.push(audience_line(&id, count, hands, p));
        }
    }
    if !active || s.session.worker.is_none() {
        return out;
    }
    let steps = s.stage_steps(&id);
    if steps.iter().any(|step| step.answers()) {
        out.push(text(tr("You're invited to speak.")).font(style(12.0, 600.0)).color(p.text).w_full().pl(sc(34.0)).pr(sc(8.0)).wrap());
    }
    for step in steps.iter().copied() {
        let channel = id.clone();
        out.push(chip(format!("{}-{id}", step.key()), step.label(), step.glyph(), p, move |s, _| s.take_stage_step(&channel, step)));
    }
    if s.voice_call.guild().is_some() && s.can(&id, perm::USE_SOUNDBOARD) {
        out.push(chip(format!("soundboard-{id}"), tr("Soundboard"), &icons::SOUNDBOARD, p, |s, _| s.open_soundboard()));
    }
    // Discord sends stream details only once asked, so offer what voice states announce.
    let guild = s.voice_call.guild().unwrap_or_default();
    let mut sharers: Vec<&String> = s.voice_call.sharers_in(&id).filter(|user| user.as_str() != s.my_id()).collect();
    sharers.sort();
    for user in sharers {
        let key = format!("guild:{guild}:{id}:{user}");
        let watching = s.voice_call.watching() == Some(key.as_str());
        let name = voice_display_name(s, user);
        let label = if watching { tf!("Stop watching {name}", name = name) } else { tf!("Watch {name}", name = name) };
        let glyph = if watching { &icons::CLOSE } else { &icons::SCREEN };
        out.push(chip(format!("stream-watch-{user}"), &label, glyph, p, move |s, _| s.toggle_watch_key(&key)));
    }
    out
}

pub(super) fn scene_people(s: &mut State, kind: u8) {
    scene_main(s);
    s.session.me = Some(demo_user("1", "Ann"));
    s.guilds.clear_infos();
    s.voice_call.note_own_state(Some("100".into()), Some("12".into()), false, false, false, true);
    let mut c = s.channel("12").expect("scene voice channel").clone();
    c.kind = kind;
    s.channels.upsert("100", c);
    for (id, muted) in [("1", false), ("9", false), ("8", true)] {
        s.voice_call.note_participant(id.into(), Some("12".into()), format!("session-{id}"), muted, false, false);
    }
    s.voice_call.set_status(VoiceStatus::Connected);
    s.note_speaking("9".into(), true);
}

fn bobs_dm() -> Channel {
    Channel { id: "70".into(), kind: 1, recipients: vec![demo_user("9", "Bob")], ..Default::default() }
}

pub(super) fn scene_incoming(s: &mut State) {
    scene_main(s);
    s.session.me = Some(demo_user("1", "Ann"));
    s.location.dms = vec![bobs_dm()];
    s.calling.calls.insert("70".into(), vec!["1".into()]);
}

pub(super) fn scene_incoming_group(s: &mut State) {
    scene_incoming(s);
    let long = "The Northern Reaches Weekend Board Game and Hiking Society";
    s.location.dms = vec![Channel { kind: 3, name: Some(long.into()), recipients: vec![demo_user("9", "Bob"), demo_user("8", "Cleo")], ..bobs_dm() }];
}

/// Our call gets `count` more people, some with long names.
pub(super) fn scene_join(s: &mut State, count: usize) {
    const NAMES: [&str; 5] = ["Dana", "Maximiliana Featherstonehaugh-Cholmondeley of the Northern Reaches", "Eve", "Frank Ocean-Liner", "Grace"];
    let recipients: Vec<User> = (0..count).map(|i| demo_user(&(300 + i).to_string(), NAMES[i % NAMES.len()])).collect();
    let channel = s.voice_call.channel().map(str::to_owned);
    for (i, user) in recipients.iter().enumerate() {
        s.voice_call.note_participant(user.id.clone(), channel.clone(), format!("session-{}", user.id), i % 3 == 0, i % 7 == 2, false);
    }
    // Names are known from conversations too.
    s.location.dms.push(Channel { id: "79".into(), kind: 3, recipients, ..Default::default() });
}

/// Everyone who joins only listens, and one of them raised a hand.
pub(super) fn scene_audience(s: &mut State, count: usize) {
    scene_join(s, count);
    for i in 0..count {
        s.calling.standing.insert((300 + i).to_string(), Standing { suppress: true, hand: i == 4, ..Default::default() });
    }
}

pub(super) fn scene_stage(s: &mut State) {
    scene_people(s, STAGE);
    s.calling.stages.insert("12".into(), "How we made the launcher fast".into());
    s.calling.standing.insert("8".into(), Standing { suppress: true, hand: true, ..Default::default() });
    s.calling.standing.insert("1".into(), Standing { suppress: true, ..Default::default() });
}

pub(super) fn scene_invited(s: &mut State) {
    scene_stage(s);
    s.calling.standing.insert("1".into(), Standing { hand: true, ..Default::default() });
    s.calling.standing.insert("9".into(), Standing { suppress: true, ..Default::default() });
}

/// We are in a group's call, with its conversation open.
pub(super) fn scene_private(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.location.dms = vec![Channel { kind: 3, name: Some("Game Night".into()), recipients: vec![demo_user("9", "Bob"), demo_user("8", "Cleo")], ..bobs_dm() }];
    let mut list = s.timeline.messages.take("20");
    for m in &mut list {
        m.channel_id = "70".into();
    }
    s.timeline.messages.replace("70", list);
    s.location.guild = Some(DMS.into());
    s.location.channel = Some("70".into());
    s.voice_call.note_own_state(None, Some("70".into()), false, false, false, true);
    for (id, muted) in [("1", false), ("9", false), ("8", true)] {
        s.voice_call.note_participant(id.into(), Some("70".into()), format!("session-{id}"), muted, false, false);
    }
    s.voice_call.set_status(VoiceStatus::Connected);
    s.note_speaking("9".into(), true);
}

pub(super) fn scene_soundboard(s: &mut State) {
    scene_people(s, 2);
    s.calling.statuses.insert("12".into(), "Working on the soundboard".into());
    s.calling.standing.insert("8".into(), Standing { mute: true, ..Default::default() });
    let sounds = |names: &[(&str, &str)]| Ok(names.iter().enumerate().map(|(i, (n, e))| json!({"sound_id": i.to_string(), "name": n, "emoji_name": e, "available": i != 1})).collect());
    s.calling.sounds.insert("100".into(), sounds(&[("applause", "👏"), ("sad trombone", "🎺"), ("ship it", "🚢")]));
    s.calling.sounds.insert(String::new(), sounds(&[("quack", "🦆"), ("cricket", "🦗")]));
    s.open_page(tr("Soundboard"), soundboard_page);
}

pub(super) fn scene_soundboard_error(s: &mut State) {
    scene_soundboard(s);
    s.calling.sounds.insert("100".into(), Err("HTTP 503".into()));
}

#[cfg(test)]
mod tests {
    use super::super::admin::testing::with_role;
    use super::super::rest::testing;
    use super::*;

    fn dm() -> (State, tokio::sync::mpsc::UnboundedReceiver<Cmd>, String) {
        let (mut s, rx) = testing::state();
        s.session.me = Some(demo_user("1", "Ann"));
        s.location.dms = vec![bobs_dm()];
        (s, rx, "70".to_owned())
    }

    fn joins(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<Option<String>> {
        std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| match c {
            Cmd::VoiceStateUpdate { channel, .. } => Some(channel),
            _ => None,
        }).collect()
    }

    #[test]
    fn a_call_rings_until_it_is_answered_elsewhere_or_ends() {
        let (mut s, _rx, id) = dm();
        let mut tx = Tx::default();
        let call = |ringing: Value| json!({"channel_id": id, "ringing": ringing, "voice_states": [{"user_id": "9", "session_id": "x"}]});
        s.calls_dispatch("CALL_CREATE", &call(json!(["1"])), &mut tx);
        assert_eq!((s.incoming_call(), s.calling.ring), (Some(id.as_str()), Some(Sound::Ring)));
        assert!(s.voice_call.in_voice("9"), "whoever calls is in the call");
        s.calls_dispatch("CALL_UPDATE", &call(json!([])), &mut tx);
        assert_eq!((s.incoming_call(), s.calling.ring), (None, None), "answered on another device");
        s.calls_dispatch("CALL_UPDATE", &call(json!(["1"])), &mut tx);
        s.calls_dispatch("CALL_DELETE", &json!({"channel_id": id}), &mut tx);
        assert_eq!((s.incoming_call(), s.calling.ring), (None, None));
        assert!(!s.voice_call.in_voice("9"));
        // That one is set to do not disturb.
        people::status::scene_status(&mut s);
        s.session.me = Some(demo_user("1", "Ann"));
        s.location.dms = vec![bobs_dm()];
        s.calls_dispatch("CALL_CREATE", &call(json!(["1"])), &mut tx);
        assert_eq!((s.incoming_call().is_some(), s.calling.ring), (true, None), "shown, but silent");
    }

    #[test]
    fn a_call_is_accepted_or_declined() {
        for accept in [true, false] {
            let (mut s, mut rx, id) = dm();
            let mut tx = Tx::default();
            s.calls_dispatch("CALL_CREATE", &json!({"channel_id": id, "ringing": ["1"]}), &mut tx);
            s.answer_ring(&id, accept);
            assert_eq!((s.incoming_call(), s.calling.ring), (None, None));
            if accept {
                assert_eq!(joins(&mut rx), [Some(id)]);
            } else {
                assert_eq!(testing::next_call(&mut rx).unwrap().1.path, format!("/channels/{id}/call/stop-ringing"));
            }
        }
    }

    #[test]
    fn starting_a_call_rings_the_others_once_it_exists() {
        let (mut s, mut rx, id) = dm();
        let mut tx = Tx::default();
        s.start_call(&id);
        let (call, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path), ("GET", format!("/channels/{id}/call")));
        s.answer_call(call, Ok(json!({"ringable": true})), &mut tx);
        assert_eq!(joins(&mut rx), [Some(id.clone())]);
        s.voice_call.note_own_state(None, Some(id.clone()), false, false, false, true);
        s.calls_dispatch("CALL_CREATE", &json!({"channel_id": id, "ringing": []}), &mut tx);
        assert_eq!(testing::next_call(&mut rx).unwrap().1.path, format!("/channels/{id}/call/ring"));
        s.calls_dispatch("CALL_UPDATE", &json!({"channel_id": id, "ringing": ["9"]}), &mut tx);
        assert_eq!(s.calling.ring, Some(Sound::RingOut));
        s.voice_call.note_participant("9".into(), Some(id.clone()), "x".into(), false, false, false);
        s.sync_ring();
        assert_eq!(s.calling.ring, None, "they answered");
        let (mut s, mut rx, id) = dm();
        s.start_call(&id);
        let (call, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(call, Ok(json!({"ringable": false})), &mut tx);
        assert!(joins(&mut rx).is_empty() && s.overlays.notice.is_some());
    }

    fn labels(s: &State, user: &str) -> Vec<String> {
        let mut items = Vec::new();
        s.call_user_items(&demo_user(user, "Bob"), &mut items);
        items.iter().map(|i| i.label().to_owned()).filter(|l| !l.is_empty()).collect()
    }

    #[test]
    fn people_in_voice_are_moderated_only_as_permitted() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        with_role(&mut s, perm::VIEW_CHANNEL | perm::CONNECT);
        s.voice_call.note_participant("9".into(), Some("12".into()), "x".into(), false, false, false);
        assert!(labels(&s, "9").is_empty());
        with_role(&mut s, perm::VIEW_CHANNEL | perm::CONNECT | perm::DEAFEN_MEMBERS);
        assert_eq!(labels(&s, "9"), ["Server deafen"]);
        with_role(&mut s, perm::VIEW_CHANNEL | perm::CONNECT | perm::MUTE_MEMBERS | perm::MOVE_MEMBERS);
        assert_eq!(labels(&s, "9"), ["Server mute", "Disconnect"]);
        s.calls_dispatch("VOICE_STATE_UPDATE", &json!({"user_id": "9", "channel_id": "12", "mute": true}), &mut tx);
        assert_eq!(labels(&s, "9"), ["Remove server mute", "Disconnect"]);
        s.note_speaking("9".into(), true);
        assert!(!s.is_speaking("9"), "the server muted them");
        let mut items = Vec::new();
        s.call_user_items(&demo_user("9", "Bob"), &mut items);
        items.iter().find(|i| i.label() == "Disconnect").unwrap().run(&mut s, &mut tx);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body), ("/guilds/100/members/9", Some(json!({"channel_id": null}))));
    }

    #[test]
    fn a_stage_hand_is_raised_and_an_invitation_accepted() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        with_role(&mut s, perm::VIEW_CHANNEL | perm::CONNECT | perm::REQUEST_TO_SPEAK);
        scene_people(&mut s, STAGE);
        let me = |suppress: bool, hand: Value| json!({"user_id": "1", "channel_id": "12", "suppress": suppress, "request_to_speak_timestamp": hand});
        s.calls_dispatch("VOICE_STATE_UPDATE", &me(true, Value::Null), &mut tx);
        s.change_my_standing("12", json!({"request_to_speak_timestamp": "2026-01-01T00:00:00Z"}));
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PATCH", "/guilds/100/voice-states/@me"));
        assert_eq!(r.body.unwrap()["channel_id"], "12");
        s.calls_dispatch("VOICE_STATE_UPDATE", &me(false, json!("2026-01-01T00:00:00Z")), &mut tx);
        let p = pal(Mode::Dark, true);
        let ch = s.channel("12").cloned().unwrap();
        assert!(voice_channel_view(&s, &ch, &p).len() > 4);
        assert_eq!(s.standing("1"), Standing { hand: true, ..Default::default() });
        s.calls_dispatch("STAGE_INSTANCE_CREATE", &json!({"channel_id": "12", "topic": "Hi"}), &mut tx);
        assert_eq!(s.calling.stages["12"], "Hi");
        s.calls_dispatch("STAGE_INSTANCE_DELETE", &json!({"channel_id": "12"}), &mut tx);
        assert!(s.calling.stages.is_empty());
    }

    #[test]
    fn soundboard_sounds_are_heard_in_our_call_only() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.voice_call.note_own_state(None, Some("12".into()), false, false, false, true);
        let heard = |s: &mut State, rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>, tx: &mut Tx, channel: &str| {
            s.calls_dispatch("VOICE_CHANNEL_EFFECT_SEND", &json!({"channel_id": channel, "user_id": "9", "sound_id": 4, "sound_volume": 0.5}), tx);
            std::iter::from_fn(|| rx.try_recv().ok()).find_map(|c| if let Cmd::PlaySound { id, volume } = c { Some((id, volume)) } else { None })
        };
        assert_eq!(heard(&mut s, &mut rx, &mut tx, "12"), Some(("4".into(), 0.25)), "at half volume by default");
        assert_eq!(heard(&mut s, &mut rx, &mut tx, "13"), None);
        s.voice_call.set_deafened(true);
        assert_eq!(heard(&mut s, &mut rx, &mut tx, "12"), None);
    }

    #[test]
    fn a_new_session_keeps_the_call_and_forgets_who_was_in_it() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        scene_people(&mut s, 2);
        s.apply(Event::Online(false), &mut tx);
        assert_eq!(s.voice_call.channel(), Some("12"), "a resumed session leaves the call running");
        assert_eq!(s.voice_call.participants_in("12").count(), 3);
        s.apply(Event::CallsRestart, &mut tx);
        assert!(s.voice_call.participants_in("12").next().is_none() && s.voice_call.is_connected());
        s.end_call();
        assert_eq!((s.voice_call.channel(), s.voice_call.guild()), (None, None));
    }
}
