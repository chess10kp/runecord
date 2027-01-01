//! Bot message components and modals, app context-menu commands, and reports.

mod apps;
pub(super) mod modal;
pub(super) mod report;
pub(super) mod view;

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use serde_json::{Value, json};

/// Component types.
pub(super) mod kind {
    pub const ROW: u64 = 1;
    pub const BUTTON: u64 = 2;
    pub const STRING_SELECT: u64 = 3;
    pub const TEXT_INPUT: u64 = 4;
    pub const USER_SELECT: u64 = 5;
    pub const ROLE_SELECT: u64 = 6;
    pub const MENTIONABLE_SELECT: u64 = 7;
    pub const CHANNEL_SELECT: u64 = 8;
    pub const SECTION: u64 = 9;
    pub const TEXT: u64 = 10;
    pub const THUMBNAIL: u64 = 11;
    pub const GALLERY: u64 = 12;
    pub const FILE: u64 = 13;
    pub const SEPARATOR: u64 = 14;
    pub const CONTAINER: u64 = 17;
    pub const LABEL: u64 = 18;
    pub const FILE_UPLOAD: u64 = 19;
    pub const RADIO: u64 = 21;
    pub const CHECKBOXES: u64 = 22;
    pub const CHECKBOX: u64 = 23;
}

/// Interaction types.
const COMPONENT: u8 = 3;
const MODAL_SUBMIT: u8 = 5;
/// How long an app has to answer a press, in seconds.
const ANSWER_TIMEOUT: f64 = 15.0;

#[derive(Default)]
pub struct Components {
    /// Presses waiting for their app, by nonce: message, component and when to give up.
    waiting: HashMap<String, (String, String, f64)>,
    picker: Option<view::Picker>,
    report: Option<report::Report>,
}

impl State {
    pub(super) fn components_dispatch(&mut self, kind: &str, data: &Value, tx: &mut Tx) -> bool {
        let nonce = data["nonce"].as_str();
        match kind {
            "INTERACTION_SUCCESS" => nonce.is_some_and(|n| self.components.waiting.remove(n).is_some()),
            "INTERACTION_FAILURE" => {
                let ours = nonce.is_some_and(|n| self.components.waiting.remove(n).is_some());
                if ours {
                    self.overlays.notice = Some(tr("The app didn't answer. Try again.").into());
                }
                ours
            }
            "INTERACTION_MODAL_CREATE" => {
                if let Some(n) = nonce {
                    self.components.waiting.remove(n);
                }
                self.show_modal(data, tx);
                true
            }
            // Apps change their buttons by editing the message.
            "MESSAGE_UPDATE" => {
                let (channel, id) = (data["channel_id"].as_str().unwrap_or_default(), data["id"].as_str());
                let Some(new) = data["components"].as_array() else { return false };
                if let Some(id) = id {
                    self.timeline.messages.update(channel, id, |m| m.components.clone_from(new));
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn components_tick(&mut self, tx: &mut Tx) -> bool {
        let (now, before) = (self.now, self.components.waiting.len());
        self.components.waiting.retain(|_, w| w.2 > now);
        if let Some(next) = self.components.waiting.values().map(|w| w.2).reduce(f64::min) {
            tx.wake_after(std::time::Duration::from_secs_f64(next - now));
        }
        let expired = before != self.components.waiting.len();
        if expired {
            self.overlays.notice = Some(tr("The app didn't answer. Try again.").into());
        }
        expired
    }

    pub(super) fn components_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        self.app_items(crate::slash::ON_MESSAGE, &m.id, items);
        if !self.is_mine(m) && !m.is_notice() {
            let (channel, id) = (m.channel_id.clone(), m.id.clone());
            items.push(MenuItem::danger(tr("Report message"), move |s, _| {
                s.start_report("message", json!({"channel_id": channel, "message_id": id}))
            }));
        }
    }

    pub(super) fn components_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        self.app_items(crate::slash::ON_USER, &user.id, items);
        if !self.is_me(&user.id) {
            let id = user.id.clone();
            items.push(MenuItem::danger(tr("Report profile"), move |s, _| {
                s.start_report("user", json!({"reported_user_id": id}))
            }));
        }
    }

    pub(super) fn components_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn components_guild_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        let id = guild.to_owned();
        items.push(MenuItem::danger(tr("Report server"), move |s, _| {
            s.start_report("guild", json!({"guild_id": id}))
        }));
    }

    /// Sends an interaction from `channel` and returns its nonce; a refusal shows a notice.
    fn interact(&mut self, kind: u8, application: &str, channel: &str, extra: Value, files: Vec<UploadFile>) -> Option<String> {
        let Some(session) = self.slash.session.clone() else {
            self.toast(tr("Still connecting to Discord"));
            return None;
        };
        let nonce = self.next_interaction_nonce();
        let mut body = json!({
            "type": kind,
            "application_id": application,
            "channel_id": channel,
            "session_id": session,
            "nonce": nonce,
        });
        if let Some(guild) = self.channel_guild(channel) {
            body["guild_id"] = guild.into();
        }
        for (k, v) in extra.as_object().into_iter().flatten() {
            body[k] = v.clone();
        }
        let ours = nonce.clone();
        let mut request = Request::post("/interactions", body);
        request.files = files;
        self.call(request, move |s, result, _| {
            if let Err(e) = result {
                s.components.waiting.remove(&ours);
                s.overlays.notice = Some(tf!("The app couldn't be reached: {e}", e = e));
            }
        });
        Some(nonce)
    }

    /// Presses a button (`values` is `None`) or picks in a menu of a message.
    fn use_component(&mut self, message: &str, component: &Value, values: Option<Vec<String>>, tx: &mut Tx) {
        let Some(m) = self.current_messages().iter().find(|m| m.id == message) else { return };
        let (channel, flags) = (m.channel_id.clone(), m.flags);
        let application = m.application_id.clone().unwrap_or_else(|| m.author.id.clone());
        let custom = component["custom_id"].as_str().unwrap_or_default().to_owned();
        if self.is_waiting(message, &custom) {
            return;
        }
        let mut data = json!({"component_type": component["type"], "custom_id": custom});
        if let Some(values) = values {
            data["type"] = component["type"].clone();
            data["values"] = json!(values);
        }
        let extra = json!({"message_id": message, "message_flags": flags, "data": data});
        if let Some(nonce) = self.interact(COMPONENT, &application, &channel, extra, Vec::new()) {
            let until = self.now + ANSWER_TIMEOUT;
            self.components.waiting.insert(nonce, (message.to_owned(), custom, until));
            tx.wake_after(std::time::Duration::from_secs_f64(ANSWER_TIMEOUT));
        }
    }

    fn is_waiting(&self, message: &str, custom: &str) -> bool {
        self.components.waiting.values().any(|w| w.0 == message && w.1 == custom)
    }

    /// What an entity menu or modal field offers, as id and name.
    fn component_entities(&self, component: &Value) -> Vec<(String, String)> {
        let kind = component["type"].as_u64().unwrap_or(0);
        let mut out = Vec::new();
        let guild = self.location.guild.as_deref();
        if matches!(kind, kind::USER_SELECT | kind::MENTIONABLE_SELECT) {
            let listed = guild.and_then(|g| self.guilds.members(g)).into_iter().flatten().filter_map(|i| match i {
                MemberItem::Member { user, .. } => Some(user),
                MemberItem::Group { .. } => None,
            });
            let found = guild.and_then(|g| self.search.members.get(g)).into_iter().flat_map(|m| m.values());
            let here = self.current_channel().into_iter().flat_map(|c| &c.recipients);
            let spoke = self.current_messages().iter().map(|m| &m.author);
            let mut seen = HashSet::new();
            for u in listed.chain(found).chain(here).chain(spoke).chain(&self.session.me) {
                if seen.insert(&u.id) {
                    out.push((u.id.clone(), format!("{} (@{})", self.name_here(u), u.username)));
                }
            }
        }
        if matches!(kind, kind::ROLE_SELECT | kind::MENTIONABLE_SELECT) {
            let roles = guild.and_then(|g| self.guilds.info(g)).into_iter().flat_map(|i| &i.roles);
            out.extend(roles.filter(|r| Some(r.id.as_str()) != guild).map(|r| (r.id.clone(), format!("@{}", r.name))));
        }
        if kind == kind::CHANNEL_SELECT {
            let types = component["channel_types"].as_array();
            let channels = guild.and_then(|g| self.channels.get(g)).into_iter().flatten();
            out.extend(
                channels
                    .filter(|c| self.visible(c) && types.is_none_or(|t| t.is_empty() || t.contains(&json!(c.kind))))
                    .map(|c| (c.id.clone(), format!("#{}", c.title()))),
            );
        }
        out
    }
}

/// A string menu's options, as value and label.
fn string_options(component: &Value) -> Vec<(String, String)> {
    component["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let label = o["label"].as_str()?;
            let label = match o["description"].as_str().filter(|d| !d.is_empty()) {
                Some(d) => format!("{label} — {d}"),
                None => label.to_owned(),
            };
            let emoji = o["emoji"]["name"].as_str().filter(|_| o["emoji"]["id"].is_null());
            Some((o["value"].as_str()?.to_owned(), emoji.map_or(label.clone(), |e| format!("{e} {label}"))))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    fn bot_message(s: &mut State, components: Value) -> String {
        s.slash.session = Some("sess".into());
        s.timeline.messages.edit("20", |list| {
            let m = &mut list[0];
            m.application_id = Some("77".into());
            m.components = components.as_array().unwrap().clone();
            m.id.clone()
        }).unwrap()
    }

    #[test]
    fn a_button_is_sent_once_until_answered_and_its_edit_shows() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let button = json!({"type": 2, "style": 1, "label": "Go", "custom_id": "go"});
        let id = bot_message(&mut s, json!([{"type": 1, "components": [button]}]));
        s.use_component(&id, &button, None, &mut tx);
        s.use_component(&id, &button, None, &mut tx);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        let body = r.body.unwrap();
        assert_eq!(r.path, "/interactions");
        assert_eq!((body["type"].as_u64(), &body["message_id"], &body["session_id"], &body["guild_id"]), (Some(3), &json!(id), &json!("sess"), &json!("100")));
        assert_eq!(body["data"], json!({"component_type": 2, "custom_id": "go"}));
        assert!(testing::next_call(&mut rx).is_none(), "one press at a time");
        s.components_dispatch("INTERACTION_SUCCESS", &json!({"id": "1", "nonce": body["nonce"]}), &mut tx);
        assert!(!s.is_waiting(&id, "go"));
        s.components_dispatch("MESSAGE_UPDATE", &json!({"id": id, "channel_id": "20", "components": []}), &mut tx);
        assert!(s.timeline.messages["20"][0].components.is_empty());
        s.use_component(&id, &button, None, &mut tx);
        s.now += ANSWER_TIMEOUT + 1.0;
        assert!(s.components_tick(&mut tx) && s.overlays.notice.is_some());
    }

    #[test]
    fn a_menu_sends_what_was_picked_within_its_limits() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let menu = json!({"type": 3, "custom_id": "m", "min_values": 1, "max_values": 2, "options": [
            {"label": "A", "value": "a"}, {"label": "B", "value": "b"}, {"label": "C", "value": "c", "default": true}]});
        let id = bot_message(&mut s, json!([{"type": 1, "components": [menu]}]));
        s.open_picker(&id, &menu);
        s.toggle_pick("c");
        s.submit_picker(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "at least one is needed");
        for v in ["a", "b", "c"] {
            s.toggle_pick(v);
        }
        s.submit_picker(&mut tx);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap()["data"]["values"], json!(["a", "b"]));
    }
}
