//! Group DMs, and closing and pinning DMs.

use super::*;

const LIMIT: usize = 10;

impl State {
    fn dm_mut(&mut self, id: &str) -> Option<&mut Channel> {
        self.dms.iter_mut().find(|c| c.id == id)
    }

    fn forget_dm(&mut self, id: &str) {
        self.dms.retain(|c| c.id != id);
        self.unread.remove(id);
        self.mention_counts.remove(id);
        if self.channel.as_deref() == Some(id) {
            self.channel = None;
        }
    }

    fn note_dm(&mut self, data: &Value) -> bool {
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
            None => self.dms.insert(0, channel),
        }
        true
    }

    pub(super) fn groups_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let channel = data["channel_id"].as_str().unwrap_or_default().to_owned();
        match kind {
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.note_dm(data),
            "CHANNEL_DELETE" => {
                let id = data["id"].as_str().unwrap_or_default().to_owned();
                let known = self.dms.iter().any(|c| c.id == id);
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
            Err(e) => s.notice = Some(tf!("Could not change the icon: {e}", e = e)),
        });
    }

    fn leave_dm(&mut self, id: &str) {
        let gone = id.to_owned();
        self.call(Request::delete(format!("/channels/{id}")), move |s, result, _| match result {
            Ok(_) => s.forget_dm(&gone),
            Err(e) => s.notice = Some(tf!("Could not close it: {e}", e = e)),
        });
    }

    /// Friends to add to a group, or to start one with from a DM.
    fn ask_people(&mut self, c: &Channel, tx: &mut Tx) {
        let room = LIMIT.saturating_sub(c.recipients.len() + 1);
        let choices: Vec<(String, String, bool)> = self
            .friends
            .iter()
            .filter_map(|r| r.user.as_ref())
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
                        s.guild = Some(DMS.into());
                        s.open_channel(id, tx);
                    }
                });
            }
        }), tx);
    }

    /// "Add to group" in a person's menu.
    pub(super) fn group_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        let friend = self.friends.iter().any(|r| r.friend_id() == user.id);
        let groups: Vec<MenuItem> = self
            .dms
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
        let mut list: Vec<&Channel> = self.dms.iter().collect();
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
        s.dms.clear();
        s.groups_dispatch("CHANNEL_CREATE", &json!({"id": "7", "type": 1, "recipients": [{"id": "8", "username": "b"}]}));
        s.groups_dispatch("CHANNEL_CREATE", &json!({"id": "70", "type": 3, "name": "g", "owner_id": s.me.as_ref().unwrap().id, "recipients": [{"id": "8", "username": "b"}]}));
        s.groups_dispatch("CHANNEL_RECIPIENT_ADD", &json!({"channel_id": "70", "user": {"id": "9", "username": "c"}}));
        s.groups_dispatch("CHANNEL_UPDATE", &json!({"id": "70", "type": 3, "name": "new", "icon": "abc"}));
        let g = s.channel("70").unwrap();
        assert_eq!((g.title().as_str(), g.recipients.len()), ("new", 2));
        s.groups_dispatch("CHANNEL_RECIPIENT_REMOVE", &json!({"channel_id": "70", "user": {"id": "9"}}));
        assert_eq!(s.channel("70").unwrap().recipients.len(), 1);
        s.local.pinned_dms.insert("7".into());
        assert_eq!(s.listed_dms()[0].id, "7");
        s.guild = Some(DMS.into());
        s.channel = Some("70".into());
        s.leave_dm("70");
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("DELETE", "/channels/70"));
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert!(s.channel.is_none() && s.channel("70").is_none());
    }
}
