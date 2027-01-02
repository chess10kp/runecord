//! Group DMs, and closing and pinning DMs.

use super::*;

const LIMIT: usize = 10;

impl People {
    /// Marks a DM with someone as being opened; false if it already is.
    pub(in crate::app) fn begin_dm(&mut self, user: &str) -> bool {
        self.pending_dms.insert(user.to_owned())
    }

    /// The DM with someone opened, or failed to.
    pub(in crate::app) fn dm_settled(&mut self, user: &str) {
        self.pending_dms.remove(user);
    }

    #[cfg(test)]
    pub(in crate::app) fn dm_pending(&self) -> bool {
        !self.pending_dms.is_empty()
    }

    /// Picks or unpicks someone for a new group DM, up to the most a group takes; the pick is
    /// fixed while the group is being made.
    pub(in crate::app) fn toggle_group_dm_member(&mut self, user: &User) {
        if self.group_dm_creating || user.id.is_empty() {
            return;
        }
        if let Some(i) = self.group_dm_selection.iter().position(|u| u.id == user.id) {
            self.group_dm_selection.remove(i);
        } else if self.group_dm_selection.len() < MAX_GROUP_DM_RECIPIENTS {
            self.group_dm_selection.push(user.clone());
        }
    }

    /// Starts making a group DM of the picked people, whose ids it returns; `None` when one is
    /// already being made or the pick is too small.
    pub(in crate::app) fn begin_group_dm(&mut self) -> Option<Vec<String>> {
        if self.group_dm_creating || !(2..=MAX_GROUP_DM_RECIPIENTS).contains(&self.group_dm_selection.len()) {
            return None;
        }
        self.group_dm_creating = true;
        Some(self.group_dm_selection.iter().map(|u| u.id.clone()).collect())
    }

    pub(in crate::app) fn group_dm_created(&mut self) {
        self.group_dm_creating = false;
        self.group_dm_selection.clear();
    }

    pub(in crate::app) fn group_dm_failed(&mut self) {
        self.group_dm_creating = false;
    }

    pub(in crate::app) fn group_dm_creating(&self) -> bool {
        self.group_dm_creating
    }

    pub(in crate::app) fn group_dm_count(&self) -> usize {
        self.group_dm_selection.len()
    }

    pub(in crate::app) fn in_group_dm(&self, user: &str) -> bool {
        self.group_dm_selection.iter().any(|u| u.id == user)
    }
}

impl State {
    fn dm_mut(&mut self, id: &str) -> Option<&mut Channel> {
        self.location.dms.iter_mut().find(|c| c.id == id)
    }

    fn forget_dm(&mut self, id: &str) {
        self.location.dms.retain(|c| c.id != id);
        self.unread.drop_badge(id);
        if self.location.channel.as_deref() == Some(id) {
            self.location.channel = None;
        }
    }

    pub(super) fn note_dm(&mut self, data: &Value) -> bool {
        let Ok(channel) = serde_json::from_value::<Channel>(data.clone()) else { return false };
        if !channel.is_dm() {
            return false;
        }
        match self.dm_mut(&channel.id) {
            Some(old) => {
                let recipients = std::mem::take(&mut old.recipients);
                *old = channel;
                // An update may leave out who is in it.
                if old.recipients.is_empty() {
                    old.recipients = recipients;
                }
            }
            None => self.location.dms.insert(0, channel),
        }
        true
    }

    pub(super) fn groups_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let channel = data["channel_id"].as_str().unwrap_or_default().to_owned();
        match kind {
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.note_dm(data),
            "CHANNEL_DELETE" => {
                let id = data["id"].as_str().unwrap_or_default().to_owned();
                let known = self.location.dms.iter().any(|c| c.id == id);
                if known {
                    self.forget_dm(&id);
                }
                known
            }
            "CHANNEL_RECIPIENT_ADD" => {
                let (Some(c), Ok(user)) = (self.dm_mut(&channel), serde_json::from_value::<User>(data["user"].clone())) else {
                    return false;
                };
                if !c.recipients.iter().any(|u| u.id == user.id) {
                    c.recipients.push(user);
                }
                true
            }
            "CHANNEL_RECIPIENT_REMOVE" => {
                let id = data["user"]["id"].as_str().unwrap_or_default().to_owned();
                if let Some(c) = self.dm_mut(&channel) {
                    c.recipients.retain(|u| u.id != id);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub(super) fn dm_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        let id = c.id.clone();
        let pinned = self.local.pinned_dms.contains(&id);
        items.push(MenuItem::new(if pinned { tr("Unpin from the top") } else { tr("Pin to the top") }, move |s, _| {
            if !s.local.pinned_dms.remove(&id) {
                s.local.pinned_dms.insert(id.clone());
            }
        }));
        let id = c.id.clone();
        if c.kind == 1 {
            items.push(MenuItem::new(tr("New group with them"), {
                let c = c.clone();
                move |s, tx| s.ask_people(&c, tx)
            }));
            items.push(MenuItem::new(tr("Close DM"), move |s, _| s.leave_dm(&id)));
            if let Some(u) = c.recipients.first() {
                items.push(MenuItem::Separator);
                self.relation_items(u, items);
            }
            return;
        }
        items.push(MenuItem::new(tr("Add people"), {
            let c = c.clone();
            move |s, tx| s.ask_people(&c, tx)
        }));
        items.push(MenuItem::new(tr("Rename group"), {
            let (id, name) = (id.clone(), c.name.clone().unwrap_or_default());
            move |s, tx| {
                let id = id.clone();
                let fields = vec![Field::text("name", tr("Group name"), &name)];
                s.open_dialog(Dialog::new(tr("Rename group"), tr("Save"), fields, move |s, v, _| {
                    let body = json!({"name": v.text("name").trim()});
                    s.submit_call(Request::patch(format!("/channels/{id}"), body), |s, v, _| _ = s.note_dm(&v));
                }), tx);
            }
        }));
        items.push(MenuItem::new(tr("Change group icon"), {
            let id = id.clone();
            move |s, tx| {
                let id = id.clone();
                s.pick_image(tr("Choose a group icon"), tx, move |s, data, _| s.set_group_icon(&id, Some(data)));
            }
        }));
        if c.icon.is_some() {
            let id = id.clone();
            items.push(MenuItem::new(tr("Remove group icon"), move |s, _| s.set_group_icon(&id, None)));
        }
        if c.owner_id.as_deref().is_some_and(|o| self.is_me(o)) && !c.recipients.is_empty() {
            let people = |act: fn(&mut State, &str, &User)| {
                c.recipients
                    .iter()
                    .map(|u| {
                        let (id, u) = (id.clone(), u.clone());
                        MenuItem::new(u.display().to_owned(), move |s, _| act(s, &id, &u))
                    })
                    .collect()
            };
            items.push(MenuItem::sub(tr("Remove from group"), people(|s, id, u| {
                s.call_or_notice(tr("Could not remove them"), Request::delete(format!("/channels/{id}/recipients/{}", u.id)))
            })));
            items.push(MenuItem::sub(tr("Make group owner"), people(|s, id, u| {
                s.call_or_notice(tr("Could not change the owner"), Request::patch(format!("/channels/{id}"), json!({"owner": u.id})))
            })));
        }
        items.push(MenuItem::danger(tr("Leave group"), move |s, tx| {
            let id = id.clone();
            let ask = tr("You need to be added again to come back.");
            s.open_dialog(Dialog::confirm(tr("Leave group"), ask, tr("Leave"), move |s, _, _| {
                s.close_dialog();
                s.leave_dm(&id)
            }), tx);
        }));
    }

    fn set_group_icon(&mut self, id: &str, icon: Option<String>) {
        let request = Request::patch(format!("/channels/{id}"), json!({"icon": icon}));
        self.call(request, |s, result, _| match result {
            Ok(v) => _ = s.note_dm(&v),
            Err(e) => s.overlays.notice = Some(tf!("Could not change the icon: {e}", e = e)),
        });
    }

    fn leave_dm(&mut self, id: &str) {
        let gone = id.to_owned();
        self.call(Request::delete(format!("/channels/{id}")), move |s, result, _| match result {
            Ok(_) => s.forget_dm(&gone),
            Err(e) => s.overlays.notice = Some(tf!("Could not close it: {e}", e = e)),
        });
    }

    /// Friends to add to a group, or to start one with from a DM.
    fn ask_people(&mut self, c: &Channel, tx: &mut Tx) {
        let room = LIMIT.saturating_sub(c.recipients.len() + 1);
        let choices: Vec<(String, String, bool)> = self
            .people
            .friend_users()
            .filter(|u| !c.recipients.iter().any(|r| r.id == u.id))
            .map(|u| (u.id.clone(), u.display().to_owned(), false))
            .collect();
        if choices.is_empty() || room == 0 {
            return self.toast(if room == 0 { tr("The group is full") } else { tr("No other friends to add") });
        }
        let (id, group) = (c.id.clone(), c.kind == 3);
        let there: Vec<String> = c.recipients.iter().map(|u| u.id.clone()).collect();
        let fields = vec![Field::checks("people", tf!("Up to {room} more", room = room), choices)];
        let title = if group { tr("Add people") } else { tr("New group") };
        self.open_dialog(Dialog::new(title, if group { tr("Add") } else { tr("Create") }, fields, move |s, v, _| {
            let picked = v.many("people");
            if picked.is_empty() || picked.len() > room {
                return s.dialog_error(tf!("Choose 1 to {room} people.", room = room));
            }
            if group {
                for u in picked {
                    s.call_or_notice(tr("Could not add someone"), Request::put(format!("/channels/{id}/recipients/{u}"), json!({})));
                }
                s.close_dialog();
            } else {
                let all: Vec<&String> = there.iter().chain(picked).collect();
                s.submit_call(Request::post("/users/@me/channels", json!({"recipients": all})), |s, v, tx| {
                    s.note_dm(&v);
                    if let Some(id) = v["id"].as_str() {
                        s.location.guild = Some(DMS.into());
                        s.open_channel(id, tx);
                    }
                });
            }
        }), tx);
    }

    /// "Add to group" in a person's menu.
    pub(super) fn group_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        let friend = self.people.is_friend(&user.id);
        let groups: Vec<MenuItem> = self
            .location.dms
            .iter()
            .filter(|c| friend && c.kind == 3 && !c.recipients.iter().any(|u| u.id == user.id))
            .map(|c| {
                let path = format!("/channels/{}/recipients/{}", c.id, user.id);
                MenuItem::new(c.title(), move |s, _| s.call_or_notice(tr("Could not add them"), Request::put(path.clone(), json!({}))))
            })
            .collect();
        if !groups.is_empty() {
            items.push(MenuItem::sub(tr("Add to group"), groups));
        }
    }

    /// DMs in the order they're listed: pinned ones first.
    pub(in crate::app) fn listed_dms(&self) -> Vec<&Channel> {
        let mut list: Vec<&Channel> = self.location.dms.iter().collect();
        list.sort_by_key(|c| !self.local.pinned_dms.contains(&c.id));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn groups_follow_live_changes_and_leaving_closes_them() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.location.dms.clear();
        s.groups_dispatch("CHANNEL_CREATE", &json!({"id": "7", "type": 1, "recipients": [{"id": "8", "username": "b"}]}));
        s.groups_dispatch("CHANNEL_CREATE", &json!({"id": "70", "type": 3, "name": "g", "owner_id": s.session.me.as_ref().unwrap().id, "recipients": [{"id": "8", "username": "b"}]}));
        s.groups_dispatch("CHANNEL_RECIPIENT_ADD", &json!({"channel_id": "70", "user": {"id": "9", "username": "c"}}));
        s.groups_dispatch("CHANNEL_UPDATE", &json!({"id": "70", "type": 3, "name": "new", "icon": "abc"}));
        let g = s.channel("70").unwrap();
        assert_eq!((g.title().as_str(), g.recipients.len()), ("new", 2));
        s.groups_dispatch("CHANNEL_RECIPIENT_REMOVE", &json!({"channel_id": "70", "user": {"id": "9"}}));
        assert_eq!(s.channel("70").unwrap().recipients.len(), 1);
        s.local.pinned_dms.insert("7".into());
        assert_eq!(s.listed_dms()[0].id, "7");
        s.location.guild = Some(DMS.into());
        s.location.channel = Some("70".into());
        s.leave_dm("70");
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("DELETE", "/channels/70"));
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert!(s.location.channel.is_none() && s.channel("70").is_none());
    }

    #[test]
    fn a_group_dm_pick_is_bounded_and_fixed_while_being_made() {
        let mut people = People::default();
        for i in 0..=MAX_GROUP_DM_RECIPIENTS {
            people.toggle_group_dm_member(&demo_user(&i.to_string(), "x"));
        }
        assert_eq!(people.group_dm_count(), MAX_GROUP_DM_RECIPIENTS);
        assert_eq!(people.begin_group_dm().map(|ids| ids.len()), Some(MAX_GROUP_DM_RECIPIENTS));
        assert!(people.begin_group_dm().is_none(), "one at a time");
        people.toggle_group_dm_member(&demo_user("0", "x"));
        assert!(people.in_group_dm("0"));
        people.group_dm_failed();
        people.toggle_group_dm_member(&demo_user("0", "x"));
        assert!(!people.in_group_dm("0"));
        people.group_dm_created();
        assert!(people.group_dm_count() == 0 && !people.group_dm_creating());
    }
}
