//! Presence, status, relationships, group DMs, profiles and server identity.

pub(super) mod contacts;
pub(super) mod members;

pub(super) mod activity;
pub(super) mod card;
pub(super) mod flair;
pub(super) mod friends;
pub(super) mod friends_page;
pub(super) mod groups;
pub(super) mod identity;
pub(super) mod listen;
pub(super) mod party;
pub(super) mod profile;
pub mod status;

use super::dialog::{Dialog, Field};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct People {
    /// By user id.
    presences: HashMap<String, status::Presence>,
    own: status::Own,
    activities: activity::Activities,
    party: party::Party,
    listening: listen::Listening,
    /// By server, then user.
    members: HashMap<String, HashMap<String, identity::Member>>,
    /// Relationships that are neither friends nor requests to us, by user.
    others: HashMap<String, Relationship>,
    ignored: HashSet<String>,
    /// Kept sorted by name.
    friends: Vec<Relationship>,
    /// Requests to us.
    friend_requests: Vec<Relationship>,
    /// People whose request we are answering.
    pending_friend_updates: HashSet<String>,
    friends_loaded: bool,
    friends_loading: bool,
    friends_error: Option<String>,
    /// Only the answer to the latest friends list load is taken.
    friends_request: u64,
    /// People we are opening a DM with.
    pending_dms: HashSet<String>,
    group_dm_selection: Vec<User>,
    group_dm_creating: bool,
    profile_user: Option<User>,
    /// Only the answer to the latest profile request is taken.
    profile_request: u64,
    profile_loading: bool,
    profile_error: Option<String>,
    /// Where the popout was asked for; the full card shows without it.
    profile_at: Option<rune::PointerPress>,
    /// Runs of blocked messages opened by their first message.
    shown_blocked: HashSet<String>,
    tab: friends::Tab,
    friend_query: TextEdit,
    notes: HashMap<String, String>,
}

impl People {
    /// A blank slate for the next account; profile and friends list requests keep counting so a late answer
    /// for the last account can't land.
    pub(super) fn for_next_login(&self) -> People {
        People { profile_request: self.profile_request, friends_request: self.friends_request, ..People::default() }
    }
}

impl State {
    pub(super) fn people_dispatch(&mut self, kind: &str, data: &Value, _tx: &mut Tx) -> bool {
        let identity = self.identity_dispatch(kind, data);
        let presence = self.presence_dispatch(kind, data);
        let relations = self.relations_dispatch(kind, data);
        let groups = self.groups_dispatch(kind, data);
        self.party_dispatch(kind, data);
        let listening = self.listen_dispatch(kind);
        identity || presence || relations || groups || listening
    }

    pub(super) fn people_tick(&mut self, tx: &mut Tx) -> bool {
        // First, as it says which song our activities show.
        let mut changed = self.listen_tick(tx);
        if self.assets.players.has_waker() {
            changed |= self.party_tick(tx);
            if self.activities_tick(self.now, tx) {
                self.announce();
                // Cards of people asking to join depend on what we share.
                changed = true;
            }
        }
        changed | self.status_tick(tx)
    }

    pub(super) fn people_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn people_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        if self.is_me(&user.id) {
            items.extend(self.own_profile_items());
            return;
        }
        self.party_user_items(user, items);
        self.relation_items(user, items);
        self.group_user_items(user, items);
    }

    pub(super) fn people_channel_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        if c.is_dm() {
            self.dm_items(c, items);
        }
    }

    pub(super) fn people_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        self.server_profile_items(guild, items);
    }

    pub(super) fn is_me(&self, id: &str) -> bool {
        self.session.me.as_ref().is_some_and(|me| me.id == id)
    }

    /// Asks for an image file and hands it over as the data URI Discord takes.
    pub(super) fn pick_image(&mut self, title: &str, tx: &mut Tx, then: impl FnOnce(&mut State, String, &mut Tx) + 'static) {
        use base64::Engine;
        let options = FileDialogOptions {
            title: title.into(),
            filters: vec![(tr("Images").into(), ["png", "jpg", "jpeg", "gif", "webp"].map(String::from).to_vec())],
            ..Default::default()
        };
        tx.open_files(options, move |s: &mut State, result, tx| {
            let path = match result {
                Ok(Some(paths)) => paths.into_iter().next(),
                Ok(None) => None,
                Err(e) => {
                    s.overlays.notice = Some(tf!("File picker failed: {e}", e = e));
                    None
                }
            };
            let Some(path) = path else { return };
            let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 10 << 20);
            let bytes = if big { Err(tr("it's larger than 10 MB").into()) } else { std::fs::read(&path).map_err(|e| e.to_string()) };
            match bytes.and_then(|b| Ok((image_type(&b).ok_or(tr("it isn't a PNG, JPEG, GIF or WebP image"))?, b))) {
                Ok((mime, b)) => {
                    let data = base64::engine::general_purpose::STANDARD.encode(b);
                    then(s, format!("data:{mime};base64,{data}"), tx);
                }
                Err(e) => s.overlays.notice = Some(tf!("Can't use {display}: {e}", display = path.display(), e = e)),
            }
        });
    }
}

fn image_type(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}
