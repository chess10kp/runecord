//! Login methods, switching accounts, and account and privacy settings.

pub(super) mod apps;
pub(super) mod billing;
pub(super) mod family;
mod scopes;
pub(super) mod session;

pub(super) mod login;
pub(super) mod settings;
pub(super) mod switch;

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct AccountState {
    /// The other accounts, connected behind this one.
    others: Vec<State>,
    /// This state belongs to an account that isn't shown.
    behind: bool,
    /// The channel shown before the account went behind.
    was_open: Option<String>,
    /// Whose stored login it is, until Discord refuses it.
    stored: Option<auth::Account>,
    /// A login Discord hasn't answered yet; the worker keeps trying.
    pub(super) connecting: Option<login::Connecting>,
    /// Logging in with a new token after changing the password or two-factor login.
    pub(super) renewing: bool,
    /// The old session ended while its token was being replaced.
    pub(super) ended: bool,
    /// Starts a connection for another account.
    spawn: Option<switch::Spawn>,
    pub(super) qr: Option<login::Qr>,
    data: settings::Data,
    /// The apps that may use the account.
    apps: Option<Result<Vec<apps::Grant>, String>>,
    billing: billing::Billing,
    family: family::Family,
}

impl State {
    pub(super) fn account_dispatch(&mut self, kind: &str, data: &Value, _tx: &mut Tx) -> bool {
        self.apps_dispatch(kind);
        self.billing_dispatch(kind);
        self.family_dispatch(kind, data)
    }

    pub(super) fn account_tick(&mut self, tx: &mut Tx) -> bool {
        let family = self.family_tick(tx);
        self.tick_others() || family
    }

    pub(super) fn account_message_items(&self, _m: &Message, _items: &mut Vec<MenuItem>) {}

    pub(super) fn account_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn account_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn account_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        self.privacy_items(guild, items);
    }
}
