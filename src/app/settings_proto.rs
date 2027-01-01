//! The account's synced settings: Discord stores them as protobufs, one for general settings
//! (status, folders, privacy) and one for favourites and frequently used things.

use super::composing::gifs::Favorites;
use super::*;
use crate::proto::Msg;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use std::cell::OnceCell;

/// Which settings message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    General = 1,
    Frecency = 2,
}

#[derive(Default)]
pub struct Synced {
    general: Option<Msg>,
    frecency: Option<Msg>,
    frecency_asked: bool,
    /// Read from `frecency` when first shown, and again once it changes.
    pub(super) favorite_gifs: OnceCell<Favorites>,
}

fn decode(v: &Value) -> Option<Msg> {
    Msg::decode(&STANDARD.decode(v.as_str()?).ok()?)
}

impl State {
    fn synced_slot(&mut self, kind: Kind) -> &mut Option<Msg> {
        match kind {
            Kind::General => &mut self.synced.general,
            Kind::Frecency => {
                self.synced.favorite_gifs.take();
                &mut self.synced.frecency
            }
        }
    }

    pub(super) fn synced(&self, kind: Kind) -> Option<&Msg> {
        match kind {
            Kind::General => self.synced.general.as_ref(),
            Kind::Frecency => self.synced.frecency.as_ref(),
        }
    }

    pub(super) fn synced_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        match kind {
            "READY" => {
                self.synced.general = decode(&data["user_settings_proto"]);
                *self.synced_slot(Kind::Frecency) = None;
                self.synced.frecency_asked = false;
                false
            }
            "USER_SETTINGS_PROTO_UPDATE" => {
                let which = match data["settings"]["type"].as_u64() {
                    Some(1) => Kind::General,
                    Some(2) => Kind::Frecency,
                    _ => return false,
                };
                let Some(new) = decode(&data["settings"]["proto"]) else {
                    return false;
                };
                let slot = self.synced_slot(which);
                match slot {
                    Some(old) if data["partial"] == true => old.merge(new),
                    // A part of settings we never had can't stand for all of them.
                    None if data["partial"] == true => return false,
                    _ => *slot = Some(new),
                }
                true
            }
            _ => false,
        }
    }

    /// Fetches favourites once; they aren't part of READY.
    pub(super) fn load_frecency(&mut self) {
        if self.synced.frecency.is_some() || self.synced.frecency_asked {
            return;
        }
        self.synced.frecency_asked = true;
        self.call(Request::get("/users/@me/settings-proto/2"), |s, result, _| match result {
            Ok(v) => *s.synced_slot(Kind::Frecency) = decode(&v["settings"]),
            Err(e) => {
                s.synced.frecency_asked = false;
                s.overlays.notice = Some(tf!("Could not load your favourites: {e}", e = e));
            }
        });
    }

    pub(super) fn frecency_loading(&self) -> bool {
        self.synced.frecency.is_none() && self.synced.frecency_asked
    }

    /// Changes one top-level field of the synced settings, here at once and then on the account;
    /// a failure puts it back. False when the settings haven't arrived, so nothing can be saved
    /// without losing what's there.
    pub(super) fn change_synced(&mut self, kind: Kind, field: u32, change: impl FnOnce(&mut Msg)) -> bool {
        let slot = self.synced_slot(kind);
        let Some(all) = slot else {
            self.toast(tr("Your account settings haven't loaded yet. Try again in a moment."));
            return false;
        };
        let before = all.only(field);
        let mut value = all.msg(field);
        change(&mut value);
        all.set_msg(field, &value);
        let part = STANDARD.encode(all.only(field).encode());
        let request = Request::patch(
            format!("/users/@me/settings-proto/{}", kind as u8),
            json!({"settings": part}),
        );
        self.call(request, move |s, result, _| {
            if let Err(e) = result {
                if let Some(all) = s.synced_slot(kind) {
                    all.clear(field);
                    all.merge(before);
                }
                s.settings_reverted();
                s.overlays.notice = Some(tf!("Could not save your settings: {e}", e = e));
            }
        });
        true
    }

    /// Re-reads what features keep decoded from the settings.
    fn settings_reverted(&mut self) {
        if let Some(all) = &self.synced.general {
            let proto = STANDARD.encode(all.encode());
            if let Some(folders) = folders::from_settings_proto(&proto, false) {
                self.set_guild_folders(folders);
            }
        }
    }

    pub(super) fn set_guild_folders(&mut self, folders: Vec<GuildFolder>) {
        self.guilds.set_folders(folders);
    }
}

#[cfg(test)]
pub(super) fn set_for_test(s: &mut State, kind: Kind, msg: Msg) {
    *s.synced_slot(kind) = Some(msg);
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use crate::proto::Wire;

    #[test]
    fn a_change_sends_only_its_field_and_a_failure_restores_it() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        assert!(!s.change_synced(Kind::General, 11, |_| {}), "nothing to change yet");
        let mut status = Msg::default();
        status.set_string(1, "online");
        status.push(77, Wire::Varint(5));
        let mut all = Msg::default();
        all.set_msg(11, &status);
        all.push(14, Wire::Bytes(vec![]));
        let ready = json!({"user_settings_proto": STANDARD.encode(all.encode())});
        s.synced_dispatch("READY", &ready);

        assert!(s.change_synced(Kind::General, 11, |m| m.set_string(1, "dnd")));
        let (id, request) = testing::next_call(&mut rx).unwrap();
        assert_eq!(request.path, "/users/@me/settings-proto/1");
        let sent = decode(&request.body.unwrap()["settings"]).unwrap();
        assert_eq!(sent.msg(11).string(1).as_deref(), Some("dnd"));
        assert_eq!(sent.msg(11).varint(77), Some(5));
        assert!(sent.get(14).is_none());
        s.answer_call(id, Err("offline".into()), &mut tx);
        assert_eq!(s.synced(Kind::General).unwrap().msg(11).string(1).as_deref(), Some("online"));
    }
}
