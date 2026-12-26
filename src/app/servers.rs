//! Server membership, live server updates, channel access and folders.

pub(super) mod access;
pub(super) mod invites;
pub(super) mod discovery;
mod layout;
mod live;

pub(super) use layout::RailDrag;

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Servers {
    /// By code; `None` while it loads.
    invites: HashMap<String, Option<Result<invites::Invite, String>>>,
    discovery: discovery::Discovery,
    /// Servers waiting for us to accept their rules.
    pending: HashSet<String>,
    /// A server we just joined or made, opened once it arrives.
    awaited: Option<String>,
    /// When we may post again in slow channels, in Unix seconds.
    slow: HashMap<String, i64>,
}

impl State {
    pub(super) fn servers_dispatch(&mut self, kind: &str, data: &Value, tx: &mut Tx) -> bool {
        let live = self.live_dispatch(kind, data, tx);
        let pending = self.pending_dispatch(kind, data);
        live || pending
    }

    pub(super) fn servers_tick(&mut self, tx: &mut Tx) -> bool {
        self.slow_tick(tx)
    }

    pub(super) fn servers_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        self.publish_items(m, items);
    }

    pub(super) fn servers_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn servers_channel_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        self.follow_items(c, items);
    }

    pub(super) fn servers_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        self.layout_items(guild, items);
        self.membership_items(guild, items);
    }
}
