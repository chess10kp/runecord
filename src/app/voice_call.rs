//! Where we are in voice and who else is: our channel, mute and deafen, the media connection, our
//! own share and camera, the stream we watch, everyone's voice sessions, who shares a screen, and
//! the thumbnails of those shares.
//!
//! Invariants kept here:
//! - Moving to another channel (or leaving) forgets the media connection, our camera and the
//!   thumbnails of the old call; [`VoiceCall::end`] forgets everything at once.
//! - `live` only holds people with a voice session: whoever leaves voice stops sharing.
//! - Thumbnails exist only for people sharing in our channel, and each is fetched at most once
//!   a minute ([`VoiceCall::previews_due`]).

use crate::worker::VoiceStatus;
use rune::Image;
use std::collections::{HashMap, HashSet};

/// Seconds between two fetches of one share's thumbnail.
const PREVIEW_EVERY: f64 = 60.0;

/// Someone's last observed voice session.
#[derive(Clone, Debug, PartialEq)]
pub struct Participant {
    pub channel: String,
    /// Discord's voice session ID: a leave from any other session is stale.
    pub session: String,
    pub muted: bool,
    pub deafened: bool,
}

#[derive(Default)]
pub struct VoiceCall {
    /// Our voice channel, as our own session reports it.
    channel: Option<String>,
    guild: Option<String>,
    muted: bool,
    deafened: bool,
    /// Media connection of `channel`; `None` until the voice server is reached.
    status: Option<VoiceStatus>,
    /// We share our screen.
    sharing: bool,
    /// Our camera is on.
    camera: bool,
    watching: Option<String>,
    /// Users sharing their screen, according to their voice states.
    live: HashSet<String>,
    /// Last observed voice sessions, keyed by user ID.
    sessions: HashMap<String, Participant>,
    /// Share thumbnails and when each was last asked for, keyed by the sharer's user ID.
    previews: HashMap<String, Image>,
    preview_asked: HashMap<String, f64>,
}

impl VoiceCall {
    pub fn channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }

    pub fn guild(&self) -> Option<&str> {
        self.guild.as_deref()
    }

    pub fn is_connected(&self) -> bool {
        self.channel.is_some()
    }

    /// Our call is in this channel.
    pub fn is_in(&self, channel: &str) -> bool {
        self.channel.as_deref() == Some(channel)
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn deafened(&self) -> bool {
        self.deafened
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn set_deafened(&mut self, deafened: bool) {
        self.deafened = deafened;
    }

    pub fn status(&self) -> Option<&VoiceStatus> {
        self.status.as_ref()
    }

    pub fn set_status(&mut self, status: VoiceStatus) {
        self.status = Some(status);
    }

    pub fn sharing(&self) -> bool {
        self.sharing
    }

    pub fn camera(&self) -> bool {
        self.camera
    }

    pub fn set_camera(&mut self, on: bool) {
        self.camera = on;
    }

    /// Whether our camera goes along to `channel`: it stays on in this call only.
    pub fn camera_for(&self, channel: Option<&str>) -> bool {
        self.camera && channel == self.channel.as_deref()
    }

    pub fn watching(&self) -> Option<&str> {
        self.watching.as_deref()
    }

    pub fn watch(&mut self, stream_key: Option<String>) {
        self.watching = stream_key;
    }

    /// The stream with this key went away; stops watching it if we were.
    pub fn stream_ended(&mut self, stream_key: Option<&str>) {
        if self.watching.as_deref() == stream_key {
            self.watching = None;
        }
    }

    /// Takes over a voice state of our own. A join on another client takes the call over; a leave
    /// counts only for the server we are connected in, since switching servers reports the old
    /// one late.
    pub fn note_own_state(&mut self, guild: Option<String>, channel: Option<String>, mute: bool, deaf: bool, stream: bool, local: bool) {
        if channel.is_none() && !(local && self.guild == guild) {
            return;
        }
        let connected = channel.filter(|_| local);
        if self.channel != connected {
            self.status = None;
            self.camera = false;
            self.previews.clear();
            self.preview_asked.clear();
        }
        self.channel = connected;
        self.sharing = local && stream;
        if local {
            self.guild = guild;
            self.muted = mute;
            self.deafened = deaf;
        }
    }

    /// Takes over someone's voice state; `channel` is `None` once they left voice. Voice is
    /// one session per user, so when they moved to another client, the old session's leave
    /// arriving late doesn't take them out of voice.
    pub fn note_participant(&mut self, user: String, channel: Option<String>, session: String, muted: bool, deafened: bool, stream: bool) {
        match channel {
            Some(channel) => {
                if stream {
                    self.live.insert(user.clone());
                } else {
                    self.live.remove(&user);
                }
                self.sessions.insert(user, Participant { channel, session, muted, deafened });
            }
            None => {
                if self.sessions.get(&user).is_some_and(|p| !session.is_empty() && !p.session.is_empty() && p.session != session) {
                    return;
                }
                self.live.remove(&user);
                self.sessions.remove(&user);
            }
        }
    }

    /// Someone in a private call, as the call itself reports them; says nothing about sharing.
    pub fn note_call_member(&mut self, user: String, channel: String, session: String, muted: bool, deafened: bool) {
        self.sessions.insert(user, Participant { channel, session, muted, deafened });
    }

    /// A private call ended: nobody is in it anymore.
    pub fn call_ended(&mut self, channel: &str) {
        let live = &mut self.live;
        self.sessions.retain(|user, p| {
            let stays = p.channel != channel;
            if !stays {
                live.remove(user);
            }
            stays
        });
    }

    /// A new gateway session tells everyone's voice state again; our own call goes on.
    pub fn forget_participants(&mut self) {
        self.sessions.clear();
        self.live.clear();
    }

    /// The call is over here: nothing of it is left.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    pub fn participant(&self, user: &str) -> Option<&Participant> {
        self.sessions.get(user)
    }

    pub fn in_voice(&self, user: &str) -> bool {
        self.sessions.contains_key(user)
    }

    /// Whether anyone is in voice in this channel.
    pub fn anyone_in(&self, channel: &str) -> bool {
        self.sessions.values().any(|p| p.channel == channel)
    }

    /// Everyone in voice in this channel, in no particular order.
    pub fn participants_in<'a>(&'a self, channel: &'a str) -> impl Iterator<Item = (&'a String, &'a Participant)> {
        self.sessions.iter().filter(move |(_, p)| p.channel == channel)
    }

    /// People sharing their screen in this channel, in no particular order.
    pub fn sharers_in<'a>(&'a self, channel: &'a str) -> impl Iterator<Item = &'a String> {
        self.participants_in(channel).map(|(user, _)| user).filter(move |user| self.live.contains(*user))
    }

    pub fn is_live(&self, user: &str) -> bool {
        self.live.contains(user)
    }

    pub fn preview(&self, user: &str) -> Option<&Image> {
        self.previews.get(user)
    }

    pub fn previews(&self) -> impl Iterator<Item = &Image> {
        self.previews.values()
    }

    /// A thumbnail came for this sharer, or could not be had.
    pub fn set_preview(&mut self, sharer: &str, image: Option<Image>) {
        match image {
            Some(image) => _ = self.previews.insert(sharer.to_owned(), image),
            None => _ = self.previews.remove(sharer),
        }
    }

    /// Forgets thumbnails of shares no longer in our call, and returns the stream keys whose
    /// thumbnail is due, noting them as asked for at `now`. Our own share (`me`) is skipped.
    pub fn previews_due(&mut self, me: Option<&str>, now: f64) -> Vec<String> {
        let (live, sessions, channel) = (&self.live, &self.sessions, self.channel.as_deref());
        let shown = |user: &str| live.contains(user) && sessions.get(user).is_some_and(|p| Some(p.channel.as_str()) == channel);
        self.previews.retain(|user, _| shown(user));
        self.preview_asked.retain(|user, _| shown(user));
        let (Some(guild), Some(channel)) = (self.guild.as_deref(), channel) else { return Vec::new() };
        let asked = &self.preview_asked;
        let due: Vec<String> = live
            .iter()
            .filter(|user| Some(user.as_str()) != me && shown(user))
            .filter(|user| asked.get(*user).is_none_or(|last| now - last >= PREVIEW_EVERY))
            .cloned()
            .collect();
        let keys = due.iter().map(|user| format!("guild:{guild}:{channel}:{user}")).collect();
        for user in due {
            self.preview_asked.insert(user, now);
        }
        keys
    }

    /// Some thumbnail will be due again.
    pub fn previews_pending(&self) -> bool {
        !self.preview_asked.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_call() -> VoiceCall {
        let mut v = VoiceCall::default();
        v.note_own_state(Some("100".into()), Some("12".into()), true, false, false, true);
        v.note_participant("9".into(), Some("12".into()), "s".into(), false, false, true);
        v
    }

    #[test]
    fn switching_channels_forgets_the_old_connection_and_camera() {
        let mut v = in_call();
        v.set_status(VoiceStatus::Connected);
        v.set_camera(true);
        assert!(v.camera_for(Some("12")) && !v.camera_for(Some("13")));
        v.note_own_state(Some("100".into()), Some("12".into()), false, false, false, true);
        assert_eq!(v.status(), Some(&VoiceStatus::Connected), "the same call goes on");
        v.note_own_state(Some("100".into()), Some("13".into()), false, false, false, true);
        assert_eq!((v.status(), v.camera(), v.channel()), (None, false, Some("13")));
    }

    #[test]
    fn a_late_leave_from_another_server_is_ignored() {
        let mut v = in_call();
        v.note_own_state(Some("200".into()), None, false, false, false, true);
        assert_eq!(v.channel(), Some("12"));
        v.note_own_state(Some("100".into()), None, false, false, false, true);
        assert_eq!(v.channel(), None);
    }

    #[test]
    fn leaving_voice_stops_sharing() {
        let mut v = in_call();
        assert!(v.is_live("9"));
        v.note_participant("9".into(), None, "s".into(), false, false, true);
        assert!(!v.is_live("9") && !v.in_voice("9"));
        v.note_participant("8".into(), Some("70".into()), "s".into(), false, false, true);
        v.call_ended("70");
        assert!(!v.is_live("8") && !v.in_voice("8"));
    }

    #[test]
    fn a_late_leave_from_a_replaced_session_is_ignored() {
        let mut v = in_call();
        v.note_participant("9".into(), Some("12".into()), "phone".into(), false, false, true);
        v.note_participant("9".into(), None, "s".into(), false, false, false);
        assert!(v.in_voice("9") && v.is_live("9"), "the desktop's leave came after the phone took over");
        v.note_participant("9".into(), None, "phone".into(), false, false, false);
        assert!(!v.in_voice("9") && !v.is_live("9"));
        v.note_participant("9".into(), Some("12".into()), "s".into(), false, false, false);
        v.note_participant("9".into(), None, String::new(), false, false, false);
        assert!(!v.in_voice("9"), "a leave without a session still counts");
    }

    #[test]
    fn previews_are_asked_once_a_minute_for_sharers_in_our_call_only() {
        let mut v = in_call();
        v.note_participant("8".into(), Some("13".into()), "s".into(), false, false, true);
        assert_eq!(v.previews_due(Some("1"), 0.0), ["guild:100:12:9"]);
        assert!(v.previews_due(Some("1"), 30.0).is_empty());
        assert_eq!(v.previews_due(Some("1"), 60.0), ["guild:100:12:9"]);
        assert!(v.previews_due(Some("9"), 200.0).is_empty(), "our own share comes from the capture");
        v.note_participant("9".into(), None, "s".into(), false, false, false);
        assert!(v.previews_due(Some("1"), 300.0).is_empty() && !v.previews_pending());
    }
}
