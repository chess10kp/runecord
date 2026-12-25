//! Threads, forums, scheduled events, search filters and reaction details.

use super::menu::MenuItem;
use super::*;
use serde_json::Value;

#[derive(Default)]
pub struct Threads {}

impl State {
    /// Handles a raw gateway dispatch; returns whether anything visible changed.
    pub(super) fn threads_dispatch(&mut self, _kind: &str, _data: &Value, _tx: &mut Tx) -> bool {
        false
    }

    /// Timed work, on every poll; returns whether anything visible changed.
    pub(super) fn threads_tick(&mut self, _tx: &mut Tx) -> bool {
        false
    }

    pub(super) fn threads_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn threads_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn threads_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn threads_guild_items(&self, _guild: &str, _items: &mut Vec<MenuItem>) {}
}
