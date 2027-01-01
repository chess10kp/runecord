use crate::app::*;

impl State {
    pub(in crate::app) fn order_dms(&mut self) {
        self.location.dms.sort_by(|a, b| {
            match (a.last_message_id.as_deref(), b.last_message_id.as_deref()) {
                (Some(a_last), Some(b_last)) => snowflake_cmp(b_last, a_last),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => snowflake_cmp(&b.id, &a.id),
            }
        });
    }

    pub(in crate::app) fn upsert_dm_channel(&mut self, mut channel: Channel) {
        if channel.id.is_empty() || !channel.is_dm() {
            return;
        }
        let id = channel.id.clone();
        if let Some(existing) = self.location.dms.iter_mut().find(|c| c.id == channel.id) {
            if channel.recipients.is_empty() {
                channel.recipients = existing.recipients.clone();
            }
            if channel.name.is_none() {
                channel.name = existing.name.clone();
            }
            if existing.last_message_id.as_deref().is_some_and(|old| {
                channel
                    .last_message_id
                    .as_deref()
                    .is_none_or(|new| snowflake_cmp(new, old).is_lt())
            }) {
                channel.last_message_id = existing.last_message_id.clone();
            }
            *existing = channel;
        } else {
            self.location.dms.push(channel);
        }
        if let Some(latest) = self
            .location.dms
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.last_message_id.as_deref())
        {
            let latest = latest.to_owned();
            self.unread.observe(&id, &latest);
        }
        self.order_dms();
    }

    pub(in crate::app) fn remove_dm_channel(&mut self, id: &str) {
        self.location.dms.retain(|channel| channel.id != id);
        self.forget_channel(id);
    }

    /// Drops the state of a deleted channel, closing it if it is open.
    pub(in crate::app) fn forget_channel(&mut self, id: &str) {
        if let Err(e) = self.navigation.forget_channel(id) {
            self.overlays.notice = Some(tf!("Could not save history: {e}", e = e));
        }
        self.unread.forget(id);
        self.typing.forget_channel(id);
        if self.location.channel.as_deref() == Some(id) {
            self.set_channel(None);
            self.drop_draft(id);
            self.assets.players.clear();
            self.composing.cancel_edit();
            self.timeline.selected_message = None;
            self.pins.forget_list();
        }
    }

    pub(in crate::app) fn note_dm_message(&mut self, channel: &str, message: &str) {
        if let Some(dm) = self.location.dms.iter_mut().find(|dm| dm.id == channel)
            && dm
                .last_message_id
                .as_deref()
                .is_none_or(|old| snowflake_cmp(message, old).is_gt())
        {
            dm.last_message_id = Some(message.to_owned());
        }
        self.order_dms();
    }

    pub(in crate::app) fn dm_created(&mut self, user_id: String, channel: Channel, tx: &mut Tx) {
        self.people.dm_settled(&user_id);
        if channel.kind != 1 {
            self.overlays.notice = Some(tr("Discord returned a non-direct channel for this DM").into());
            return;
        }
        let existing_user = self
            .location.dms
            .iter()
            .find(|c| c.kind == 1 && c.recipients.iter().any(|u| u.id == user_id))
            .map(|c| c.id.clone());
        let selected = existing_user.clone().unwrap_or_else(|| channel.id.clone());
        if existing_user.is_none() || self.location.dms.iter().any(|c| c.id == channel.id) {
            self.upsert_dm_channel(channel);
        }
        self.location.guild = Some(DMS.into());
        self.open_channel(&selected, tx);
    }
}
