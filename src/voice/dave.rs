use std::{collections::{HashMap, BTreeSet}, num::NonZeroU16};

use davey::{Codec, DaveSession, MediaType, ProposalsOperationType};
use serde_json::{Value, json};

const OP_PREPARE_TRANSITION: u64 = 21;
const OP_EXECUTE_TRANSITION: u64 = 22;
const OP_TRANSITION_READY: u64 = 23;
const OP_PREPARE_EPOCH: u64 = 24;
const OP_EXTERNAL_SENDER: u8 = 25;
const OP_KEY_PACKAGE: u8 = 26;
const OP_PROPOSALS: u8 = 27;
const OP_COMMIT_WELCOME: u8 = 28;
const OP_ANNOUNCE_COMMIT_TRANSITION: u8 = 29;
const OP_WELCOME: u8 = 30;
const DAVE_MAGIC: [u8; 2] = [0xfa, 0xfa];

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DaveOutbound {
    Text(Value),
    Binary { opcode: u8, payload: Vec<u8> },
}

struct PendingSession {
    transition_id: Option<u16>,
    protocol_version: NonZeroU16,
    execute_requested: bool,
    session: DaveSession,
}

/// DAVE MLS state for a guild voice call or private call.
pub(crate) struct VoiceDave {
    user_id: u64,
    channel_id: u64,
    protocol_version: Option<NonZeroU16>,
    session: Option<DaveSession>,
    pending: Option<PendingSession>,
    transitions: HashMap<u16, u16>,
    external_sender: Option<Vec<u8>>,
    ssrc_users: HashMap<u32, u64>,
    known_users: BTreeSet<u64>,
}

impl VoiceDave {
    pub(crate) fn new(user_id: u64, channel_id: u64) -> Self {
        Self {
            user_id,
            channel_id,
            protocol_version: None,
            session: None,
            pending: None,
            transitions: HashMap::new(),
            external_sender: None,
            ssrc_users: HashMap::new(),
            known_users: BTreeSet::from([user_id]),
        }
    }
    pub(crate) fn for_stream(user_id: u64, rtc_server_id: u64) -> Result<Self, String> {
        let group_id = rtc_server_id.checked_sub(1).ok_or("stream RTC server id must be nonzero")?;
        let mut dave = Self::new(user_id, group_id);
        dave.channel_id = group_id;
        Ok(dave)
    }

    pub(crate) fn reinit(&mut self, version: Option<u64>) -> Result<(), String> {
        self.pending = None;
        self.transitions.clear();
        let Some(version) = version else {
            self.protocol_version = None;
            self.session = None;
            return Ok(());
        };
        let version = u16::try_from(version).map_err(|_| "DAVE protocol version exceeds u16")?;
        let version = NonZeroU16::new(version).ok_or("DAVE protocol version must be nonzero")?;
        let mut session = DaveSession::new(version, self.user_id, self.channel_id, None)
            .map_err(|e| format!("DAVE session init failed: {e}"))?;
        if let Some(sender) = &self.external_sender {
            session.set_external_sender(sender).map_err(|e| format!("DAVE external sender failed: {e}"))?;
        }
        self.session = Some(session);
        self.protocol_version = Some(version);
        Ok(())
    }

    pub(crate) fn handle_json(&mut self, opcode: u64, value: &Value) -> Result<Vec<DaveOutbound>, String> {
        let mut out = Vec::new();
        match opcode {
            5 => {
                let data = &value["d"];
                if let (Some(user), Some(ssrc)) = (parse_u64(&data["user_id"]), data["ssrc"].as_u64().and_then(|n| u32::try_from(n).ok())) {
                    self.known_users.insert(user);
                    self.ssrc_users.insert(ssrc, user);
                }
            }
            OP_PREPARE_TRANSITION => {
                let data = &value["d"];
                let id = field_u16(data, "transition_id")?;
                let version = field_u16(data, "protocol_version").or_else(|_| field_u16(data, "dave_protocol_version"))?;
                self.transitions.insert(id, version);
                if version == 0 {
                    if let Some(session) = self.session.as_mut() { session.set_passthrough_mode(true, Some(120)); }
                }
                if id == 0 { self.execute_transition(id)?; }
                else if self.pending.as_ref().is_none_or(|pending| pending.transition_id != Some(id)) {
                    out.push(DaveOutbound::Text(json!({"op": OP_TRANSITION_READY, "d": {"transition_id": id}})));
                }
            }
            OP_EXECUTE_TRANSITION => {
                let id = field_u16(&value["d"], "transition_id")?;
                self.execute_transition(id)?;
            }
            OP_PREPARE_EPOCH => {
                let data = &value["d"];
                let epoch = data["epoch"].as_u64().ok_or("DAVE prepare epoch missing epoch")?;
                if epoch == 1 {
                    let version = field_u16(data, "protocol_version").or_else(|_| field_u16(data, "dave_protocol_version"))?;
                    let version = NonZeroU16::new(version).ok_or("DAVE epoch protocol version must be nonzero")?;
                    let mut session = self.new_session(version)?;
                    let key_package = session.create_key_package().map_err(|e| format!("DAVE key package creation failed: {e}"))?;
                    self.pending = Some(PendingSession { transition_id: None, protocol_version: version, session, execute_requested: false });
                    out.push(DaveOutbound::Binary { opcode: OP_KEY_PACKAGE, payload: key_package });
                }
            }
            11 => {
                for user in value["d"]["user_ids"].as_array().into_iter().flatten().filter_map(parse_u64) {
                    self.known_users.insert(user);
                }
            }
            13 => {
                if let Some(user) = parse_u64(&value["d"]["user_id"]) {
                    self.known_users.remove(&user);
                    self.ssrc_users.retain(|_, mapped| *mapped != user);
                }
            }
            _ => {}
        }
        Ok(out)
    }

    pub(crate) fn handle_binary(&mut self, opcode: u8, payload: &[u8]) -> Result<Vec<DaveOutbound>, String> {
        let mut out = Vec::new();
        match opcode {
            OP_EXTERNAL_SENDER => {
                self.external_sender = Some(payload.to_vec());
                let session = self.mls_session_mut()?;
                session.set_external_sender(payload).map_err(|e| format!("DAVE external sender failed: {e}"))?;
                let package = session.create_key_package().map_err(|e| format!("DAVE key package creation failed: {e}"))?;
                out.push(DaveOutbound::Binary { opcode: OP_KEY_PACKAGE, payload: package });
            }
            OP_PROPOSALS => {
                let (&operation, proposals) = payload.split_first().ok_or("DAVE proposals payload is empty")?;
                let operation = match operation { 0 => ProposalsOperationType::APPEND, 1 => ProposalsOperationType::REVOKE, n => return Err(format!("unsupported DAVE proposal operation {n}")) };
                let users: Vec<u64> = self.known_users.iter().copied().collect();
                if let Some(mut commit) = self.mls_session_mut()?.process_proposals(operation, proposals, Some(&users)).map_err(|e| format!("DAVE proposals failed: {e}"))? {
                    if let Some(welcome) = commit.welcome { commit.commit.extend(welcome); }
                    out.push(DaveOutbound::Binary { opcode: OP_COMMIT_WELCOME, payload: commit.commit });
                }
            }
            OP_ANNOUNCE_COMMIT_TRANSITION | OP_WELCOME => {
                if payload.len() < 2 { return Err("DAVE transition payload is too short".into()); }
                let id = u16::from_be_bytes([payload[0], payload[1]]);
                let body = &payload[2..];
                let session = self.transition_session_mut(id)?;
                if opcode == OP_WELCOME {
                    session.process_welcome(body, None).map_err(|e| format!("DAVE welcome failed: {e}"))?;
                } else if !session.process_commit(body).map_err(|e| format!("DAVE commit failed: {e}"))? {
                    // Another member's transition: leave a prepared epoch free to adopt ours.
                    if let Some(pending) = self.pending.as_mut().filter(|p| p.transition_id == Some(id)) {
                        pending.transition_id = None;
                    }
                    return Ok(out);
                }
                let version = self.pending.as_ref().filter(|p| p.transition_id == Some(id)).map_or_else(|| self.protocol_version.map_or(0, NonZeroU16::get), |p| p.protocol_version.get());
                if let Some(session) = self.pending.as_mut().filter(|p| p.transition_id == Some(id)).map(|p| &mut p.session).or(self.session.as_mut()) {
                    session.prepare_transition(id, version).map_err(|e| format!("DAVE prepare transition failed: {e}"))?;
                }
                let execute_now = id == 0 || self.pending.as_ref().is_some_and(|pending| pending.transition_id == Some(id) && pending.execute_requested);
                if execute_now { self.execute_transition(id)?; }
                if id != 0 {
                    // Execute Transition names only the id, so remember what it switches to.
                    if !execute_now { self.transitions.insert(id, version); }
                    out.push(DaveOutbound::Text(json!({"op": OP_TRANSITION_READY, "d": {"transition_id": id}})));
                }
            }
            _ => {}
        }
        Ok(out)
    }

    /// Who sends audio with this RTP SSRC.
    pub(crate) fn user_of(&self, ssrc: u32) -> Option<u64> {
        self.ssrc_users.get(&ssrc).copied()
    }

    /// `Ok(None)` while the call has no end-to-end group to encrypt for.
    pub(crate) fn encrypt_opus(&mut self, opus: &[u8]) -> Result<Option<Vec<u8>>, String> {
        if self.protocol_version.is_none() { return Ok(Some(opus.to_vec())); }
        let session = self.session.as_mut().ok_or("DAVE session is not initialized")?;
        if !session.can_encrypt() { return Ok(None); }
        session.encrypt_opus(opus).map(|bytes| Some(bytes.into_owned())).map_err(|e| format!("DAVE Opus encrypt failed: {e}"))
    }

    pub(crate) fn decrypt_opus(&mut self, ssrc: u32, packet: &[u8]) -> Result<Vec<u8>, String> {
        // Silence frames are sent unencrypted even in an end-to-end encrypted call.
        if self.protocol_version.is_none() || packet == davey::OPUS_SILENCE_PACKET { return Ok(packet.to_vec()); }
        if !packet.ends_with(&DAVE_MAGIC) { return Err("DAVE media frame marker is missing".into()); }
        let user = *self.ssrc_users.get(&ssrc).ok_or("DAVE has no user mapping for RTP SSRC")?;
        self.session.as_mut().ok_or("DAVE session is not initialized")?
            .decrypt(user, MediaType::AUDIO, packet).map_err(|e| format!("DAVE Opus decrypt failed: {e}"))
    }
    pub(crate) fn decrypt_opus_user(&mut self, user: u64, packet: &[u8]) -> Result<Vec<u8>, String> {
        if self.protocol_version.is_none() { return Ok(packet.to_vec()); }
        self.session.as_mut().ok_or("DAVE session is not initialized")?
            .decrypt(user, MediaType::AUDIO, packet).map_err(|e| format!("DAVE Opus decrypt failed: {e}"))
    }
    /// `Ok(None)` while the stream has no end-to-end group, as when nobody is watching.
    pub(crate) fn encrypt_h264(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>, String> {
        if self.protocol_version.is_none() { return Ok(Some(frame.to_vec())); }
        let session = self.session.as_mut().ok_or("DAVE session is not initialized")?;
        if !session.can_encrypt() { return Ok(None); }
        session.encrypt(MediaType::VIDEO, Codec::H264, frame)
            .map(|bytes| Some(bytes.into_owned()))
            .map_err(|e| format!("DAVE H.264 encrypt failed: {e}"))
    }

    pub(crate) fn decrypt_h264(&mut self, user_id: u64, frame: &[u8]) -> Result<Vec<u8>, String> {
        if self.protocol_version.is_none() { return Ok(frame.to_vec()); }
        let session = self.session.as_mut().ok_or("DAVE session is not initialized")?;
        session.decrypt(user_id, MediaType::VIDEO, frame)
            .map_err(|e| format!("DAVE H.264 decrypt failed: {e}"))
    }

    fn new_session(&self, version: NonZeroU16) -> Result<DaveSession, String> {
        let mut session = DaveSession::new(version, self.user_id, self.channel_id, None)
            .map_err(|e| format!("DAVE session init failed: {e}"))?;
        if let Some(sender) = &self.external_sender { session.set_external_sender(sender).map_err(|e| format!("DAVE external sender failed: {e}"))?; }
        Ok(session)
    }

    fn mls_session_mut(&mut self) -> Result<&mut DaveSession, String> {
        if let Some(pending) = self.pending.as_mut() { return Ok(&mut pending.session); }
        self.session.as_mut().ok_or_else(|| "DAVE session is not initialized".into())
    }

    fn transition_session_mut(&mut self, id: u16) -> Result<&mut DaveSession, String> {
        if let Some(pending) = self.pending.as_mut().filter(|p| p.transition_id == Some(id) || p.transition_id.is_none()) {
            pending.transition_id = Some(id);
            return Ok(&mut pending.session);
        }
        self.session.as_mut().ok_or_else(|| "DAVE session is not initialized".into())
    }

    fn execute_transition(&mut self, id: u16) -> Result<(), String> {
        if let Some(pending) = self.pending.as_mut().filter(|p| p.transition_id == Some(id)) {
            if !pending.session.is_ready() {
                pending.execute_requested = true;
                return Ok(());
            }
            pending.session.execute_transition(id).map_err(|e| format!("DAVE execute transition failed: {e}"))?;
            let pending = self.pending.take().ok_or("DAVE pending session disappeared")?;
            self.protocol_version = Some(pending.protocol_version);
            self.session = Some(pending.session);
            self.transitions.remove(&id);
            return Ok(());
        }
        let Some(version) = self.transitions.remove(&id) else { return Ok(()); };
        if let Some(session) = self.session.as_mut() {
            if version == 0 { session.set_passthrough_mode(true, Some(10)); }
            else { session.execute_transition(id).map_err(|e| format!("DAVE execute transition failed: {e}"))?; session.set_passthrough_mode(true, Some(10)); }
        }
        self.protocol_version = NonZeroU16::new(version);
        Ok(())
    }
}

fn parse_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn field_u16(value: &Value, field: &str) -> Result<u16, String> {
    value[field].as_u64().and_then(|n| u16::try_from(n).ok()).ok_or_else(|| format!("missing or invalid DAVE field {field}"))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_dave_session_preserves_opus_payload() {
        let mut state = VoiceDave::new(1, 2);
        let opus = [0xf8, 0xff, 0xfe];
        assert_eq!(state.encrypt_opus(&opus).unwrap().as_deref(), Some(&opus[..]));
        assert_eq!(state.decrypt_opus(123, &opus).unwrap(), opus);
    }

    #[test]
    fn silence_frames_pass_through_an_encrypted_call() {
        let mut state = VoiceDave::new(1, 2);
        state.reinit(Some(1)).unwrap();
        assert_eq!(state.decrypt_opus(5, &davey::OPUS_SILENCE_PACKET).unwrap(), davey::OPUS_SILENCE_PACKET);
    }

    #[test]
    fn speaking_state_records_ssrc_user_mapping() {
        let mut state = VoiceDave::new(1, 2);
        let value = json!({"d": {"user_id": "42", "ssrc": 1234}});
        assert!(state.handle_json(5, &value).unwrap().is_empty());
        assert_eq!(state.ssrc_users.get(&1234), Some(&42));
    }
    #[test]
    fn client_connect_and_disconnect_update_dave_membership() {
        let mut state = VoiceDave::new(1, 2);
        state.handle_json(11, &json!({"d": {"user_ids": ["42", "43"]}})).unwrap();
        assert!(state.known_users.contains(&42));
        assert!(state.known_users.contains(&43));
        state.handle_json(5, &json!({"d": {"user_id": "42", "ssrc": 1234}})).unwrap();
        state.handle_json(13, &json!({"d": {"user_id": "42"}})).unwrap();
        assert!(!state.known_users.contains(&42));
        assert!(!state.ssrc_users.contains_key(&1234));
    }

}
