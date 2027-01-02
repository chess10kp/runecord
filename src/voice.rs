//!
//! Discord sends the local voice state and voice server credentials as separate gateway
//! dispatches. A voice transport must not be started until both refer to the current request.


#[path = "voice/transport.rs"]
pub(crate) mod transport;
#[path = "voice/rtp.rs"]
pub(crate) mod rtp;
#[path = "voice/opus.rs"]
pub(crate) mod opus;
#[path = "voice/audio.rs"]
pub(crate) mod audio;
#[path = "voice/dsp.rs"]
pub mod dsp;
#[path = "voice/settings.rs"]
pub mod settings;
#[path = "voice/sounds.rs"]
pub mod sounds;
#[path = "voice/recorder.rs"]
pub mod recorder;
#[path = "voice/dave.rs"]
pub(crate) mod dave;
#[path = "voice/video.rs"]
pub(crate) mod video;
#[path = "voice/stream.rs"]
pub(crate) mod stream;
#[path = "voice/capture.rs"]
pub(crate) mod capture;
#[path = "voice/camera.rs"]
mod camera;
#[path = "voice/effects.rs"]
pub mod effects;
#[path = "voice/picture.rs"]
pub mod picture;
#[path = "voice/share_sound.rs"]
mod share_sound;
#[path = "voice/broadcast.rs"]
pub(crate) mod broadcast;

pub use camera::CameraTest;
pub use capture::{Quality, may_share};
pub use audio::{MicrophoneTest, list_devices};
pub use transport::VoiceStatus;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VoiceConnectionInfo {
    pub guild_id: Option<String>,
    pub channel_id: String,
    /// Discord uses the channel ID as `server_id` for private and group calls.
    pub server_id: String,
    pub session_id: String,
    pub token: String,
    pub endpoint: String,
    pub user_id: String,
}


#[derive(Clone, Debug, Eq, PartialEq)]
struct LocalVoiceState {
    guild_id: Option<String>,
    channel_id: String,
    session_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct VoiceServer {
    server_id: String,
    token: String,
    endpoint: String,
}

/// Pairs the two gateway dispatches for one explicitly requested voice connection.
/// Replacing the request or observing our disconnect invalidates all previously received data.
#[derive(Debug, Default)]
pub(crate) struct VoicePairer {
    user_id: Option<String>,
    requested: Option<(Option<String>, String)>,
    state: Option<LocalVoiceState>,
    server: Option<VoiceServer>,
    last_connection: Option<VoiceConnectionInfo>,
}

impl VoicePairer {
    pub(crate) fn new(user_id: impl Into<String>) -> Self {
        Self { user_id: Some(user_id.into()), ..Self::default() }
    }
    pub(crate) fn is_self(&self, user_id: &str) -> bool {
        self.user_id.as_deref() == Some(user_id)
    }


    /// Begin a join/move request. `None` disconnects; repeat requests for the same channel
    /// (for example mute/deafen changes) preserve the active pairing and transport.
    pub(crate) fn request(
        &mut self,
        guild_id: Option<String>,
        channel_id: Option<String>,
    ) -> bool {
        let next = channel_id.map(|channel| (guild_id, channel));
        if self.requested == next {
            return false;
        }
        self.state = None;
        self.server = None;
        self.last_connection = None;
        self.requested = next;
        true
    }

    pub(crate) fn clear_server(&mut self, guild_id: Option<&str>) -> bool {
        if !self.requested.as_ref().is_some_and(|(guild, _)| guild.as_deref() == guild_id) {
            return false;
        }
        self.server = None;
        self.last_connection = None;
        true
    }

    pub(crate) fn reset(&mut self) {
        self.requested = None;
        self.state = None;
        self.server = None;
        self.last_connection = None;
    }

    /// Server and channel of the call we want to be in.
    pub(crate) fn wanted(&self) -> Option<(Option<String>, String)> {
        self.requested.clone()
    }

    /// No voice channel is currently wanted.
    pub(crate) fn is_idle(&self) -> bool {
        self.requested.is_none()
    }

    /// A private-call VOICE_SERVER_UPDATE has no channel ID. Its association with a
    /// channel is therefore based only on dispatch order after the current request;
    /// Discord provides no payload field with which to reject a delayed old update.
    /// Replacing a request always clears any server update already observed.

    pub(crate) fn state(
        &mut self,
        guild_id: Option<String>,
        channel_id: Option<String>,
        user_id: &str,
        session_id: String,
    ) -> Option<VoiceConnectionInfo> {
        if self.user_id.as_deref() != Some(user_id) {
            return None;
        }
        let Some(channel_id) = channel_id else {
            // Switching servers reports leaving the old one after the new join was requested.
            if self.requested.as_ref().is_none_or(|(wanted, _)| *wanted == guild_id) {
                self.reset();
            }
            return None;
        };
        let Some((wanted_guild, wanted_channel)) = &self.requested else {
            return None;
        };
        if wanted_guild != &guild_id || wanted_channel != &channel_id || session_id.is_empty() {
            return None;
        }
        self.state = Some(LocalVoiceState { guild_id, channel_id, session_id });
        self.take_complete()
    }

    pub(crate) fn server(
        &mut self,
        guild_id: Option<String>,
        token: String,
        endpoint: Option<String>,
    ) -> Option<VoiceConnectionInfo> {
        // Both dispatch orders are valid; request() invalidates all credentials from prior channels.
        if self.requested.as_ref().is_none_or(|(wanted_guild, _)| wanted_guild != &guild_id)
            || token.is_empty()
        {
            return None;
        }
        let Some(endpoint) = endpoint.filter(|endpoint| !endpoint.trim().is_empty()) else {
            self.server = None;
            self.last_connection = None;
            return None;
        };
        let wanted_channel = &self.requested.as_ref()?.1;
        self.server = Some(VoiceServer {
            server_id: guild_id.unwrap_or_else(|| wanted_channel.clone()),
            token,
            endpoint: normalize_endpoint(&endpoint),
        });
        self.take_complete()
    }


    fn take_complete(&mut self) -> Option<VoiceConnectionInfo> {
        let (Some(state), Some(server)) = (&self.state, &self.server) else {
            return None;
        };
        if state.guild_id.as_deref() != self.requested.as_ref().and_then(|request| request.0.as_deref())
            || self.requested.as_ref().is_none_or(|request| request.1 != state.channel_id)
        {
            return None;
        }
        let result = VoiceConnectionInfo {
            guild_id: state.guild_id.clone(),
            channel_id: state.channel_id.clone(),
            server_id: server.server_id.clone(),
            session_id: state.session_id.clone(),
            token: server.token.clone(),
            endpoint: server.endpoint.clone(),
            user_id: self.user_id.clone()?,
        };
        self.server = None;
        if self.last_connection.as_ref() == Some(&result) {
            return None;
        }
        self.last_connection = Some(result.clone());
        Some(result)
    }
}

fn normalize_endpoint(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    let without_scheme = trimmed
        .strip_prefix("wss://")
        .or_else(|| trimmed.strip_prefix("ws://"))
        .unwrap_or(trimmed);
    without_scheme.trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_requires_matching_local_state_and_server() {
        let mut pairer = VoicePairer::new("me");
        pairer.request(Some("guild".into()), Some("channel".into()));
        assert!(pairer.server(Some("guild".into()), "secret".into(), Some("wss://voice.example/".into())).is_none());
        assert!(pairer.state(Some("guild".into()), Some("other".into()), "me", "old-session".into()).is_none());
        assert!(pairer.state(Some("guild".into()), Some("channel".into()), "someone-else", "session".into()).is_none());
        let ready = pairer.state(Some("guild".into()), Some("channel".into()), "me", "session".into()).unwrap();
        assert_eq!(ready.server_id, "guild");
        assert_eq!(ready.endpoint, "voice.example");
        assert_eq!(ready.session_id, "session");
        assert!(pairer.server(Some("guild".into()), "secret".into(), Some("wss://voice.example/".into())).is_none());
    }

    #[test]
    fn private_call_server_update_cannot_be_channel_correlated() {
        let mut pairer = VoicePairer::new("me");
        pairer.request(None, Some("dm-one".into()));
        assert!(pairer.state(None, Some("dm-one".into()), "me", "session-one".into()).is_none());
        assert!(pairer.request(None, Some("dm-two".into())));
        // The private server payload does not contain a channel ID. Any server update
        // received after this request is necessarily attributed to the currently requested
        // channel, even if Discord delayed an update generated for the previous call.
        assert!(pairer.server(None, "post-request-token".into(), Some("voice.example".into())).is_none());
        let ready = pairer.state(None, Some("dm-two".into()), "me", "session-two".into()).unwrap();
        assert_eq!(ready.server_id, "dm-two");
        assert_eq!(ready.token, "post-request-token");
    }

    #[test]
    fn same_channel_request_keeps_pairing_data() {
        let mut pairer = VoicePairer::new("me");
        pairer.request(Some("guild".into()), Some("channel".into()));
        assert!(pairer.server(Some("guild".into()), "token".into(), Some("voice.example".into())).is_none());
        assert!(!pairer.request(Some("guild".into()), Some("channel".into())));
        let ready = pairer.state(Some("guild".into()), Some("channel".into()), "me", "session".into()).unwrap();
        assert_eq!(ready.token, "token");
    }

    #[test]
    fn disconnect_and_incomplete_server_data_cannot_start_a_connection() {
        let mut pairer = VoicePairer::new("me");
        pairer.request(Some("guild".into()), Some("channel".into()));
        assert!(pairer.state(Some("guild".into()), Some("channel".into()), "me", "session".into()).is_none());
        assert!(pairer.server(Some("guild".into()), "token".into(), None).is_none());
        assert!(pairer.server(Some("guild".into()), "".into(), Some("voice.example".into())).is_none());
        assert!(pairer.state(Some("guild".into()), None, "me", String::new()).is_none());
        assert!(pairer.server(Some("guild".into()), "token".into(), Some("voice.example".into())).is_none());

    }
    #[test]
    fn endpoint_removal_clears_transport_but_preserves_voice_request_for_recovery() {
        let mut pairer = VoicePairer::new("me");
        pairer.request(Some("guild".into()), Some("voice".into()));
        assert!(pairer.state(Some("guild".into()), Some("voice".into()), "me", "session".into()).is_none());
        let first = pairer.server(Some("guild".into()), "token".into(), Some("voice.example".into())).unwrap();
        assert_eq!(first.channel_id, "voice");
        assert!(pairer.server(Some("guild".into()), "removed-token".into(), None).is_none());
        assert!(pairer.clear_server(Some("guild")));
        let recovered = pairer.server(Some("guild".into()), "new-token".into(), Some("voice2.example".into())).unwrap();
        assert_eq!(recovered.endpoint, "voice2.example");
    }

    #[test]
    fn leaving_the_previous_server_keeps_the_new_join() {
        let mut pairer = VoicePairer::new("me");
        pairer.request(Some("new".into()), Some("voice".into()));
        assert!(pairer.state(Some("old".into()), None, "me", "session".into()).is_none());
        assert!(pairer.server(Some("new".into()), "token".into(), Some("voice.example".into())).is_none());
        assert!(pairer.state(Some("new".into()), Some("voice".into()), "me", "session".into()).is_some());
    }

}
