//! Drafts, mention autocomplete, the emoji and GIF pickers, and send options.

use super::menu::MenuItem;
use super::*;
use serde_json::Value;

#[derive(Default)]
pub struct Composing {}

impl State {
    /// Handles a raw gateway dispatch; returns whether anything visible changed.
    pub(super) fn composing_dispatch(&mut self, _kind: &str, _data: &Value, _tx: &mut Tx) -> bool {
        false
    }

    /// Timed work, on every poll; returns whether anything visible changed.
    pub(super) fn composing_tick(&mut self, _tx: &mut Tx) -> bool {
        false
    }

    pub(super) fn composing_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn composing_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn composing_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn composing_guild_items(&self, _guild: &str, _items: &mut Vec<MenuItem>) {}
}
