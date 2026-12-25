//! Sign-in methods, multiple accounts, and account and privacy settings.

use super::menu::MenuItem;
use super::*;
use serde_json::Value;

#[derive(Default)]
pub struct Account {}

impl State {
    /// Handles a raw gateway dispatch; returns whether anything visible changed.
    pub(super) fn account_dispatch(&mut self, _kind: &str, _data: &Value, _tx: &mut Tx) -> bool {
        false
    }

    /// Timed work, on every poll; returns whether anything visible changed.
    pub(super) fn account_tick(&mut self, _tx: &mut Tx) -> bool {
        false
    }

    pub(super) fn account_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn account_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn account_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn account_guild_items(&self, _guild: &str, _items: &mut Vec<MenuItem>) {}
}
