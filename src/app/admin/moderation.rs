//! Kicking, banning, timing out and naming members, and deleting messages.

use super::*;

/// Discord deletes at most this many messages at once, none older than two weeks.
const BULK_MOST: usize = 100;

impl State {
    fn top_role(&self, guild: &str, roles: &[String]) -> i32 {
        let known = self.guilds.info(guild).into_iter().flat_map(|i| &i.roles);
        known.filter(|r| roles.contains(&r.id)).map(|r| r.position).max().unwrap_or(0)
    }

    fn owns(&self, guild: &str, user: &str) -> bool {
        self.guilds.info(guild).is_some_and(|i| i.owner_id.as_deref() == Some(user))
    }

    /// Whether our highest role is above theirs, which moderating them needs.
    fn outranks(&self, guild: &str, user: &str) -> bool {
        let Some(me) = self.session.me.as_ref() else { return false };
        if self.owns(guild, user) || me.id == user {
            return false;
        }
        if self.owns(guild, &me.id) {
            return true;
        }
        let theirs = self.member(guild, user).map_or(0, |m| self.top_role(guild, &m.roles));
        let mine = self.guilds.info(guild).map_or(0, |i| self.top_role(guild, &i.my_roles));
        mine > theirs
    }

    /// Our permissions in the open server, none until its roles are known.
    pub(super) fn powers(&self, guild: &str) -> u64 {
        match self.guilds.info(guild) {
            Some(i) if !i.roles.is_empty() => self.server_permissions(guild),
            _ => 0,
        }
    }

    pub(super) fn moderation_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        let Some(guild) = self.location.guild.clone().filter(|g| self.guilds.list().iter().any(|x| x.id == *g)) else { return };
        let powers = self.powers(&guild);
        let has = |bit: u64| powers & bit != 0;
        let above = self.outranks(&guild, &user.id);
        let path = format!("/guilds/{guild}/members/{}", user.id);
        let name = self.name_here(user).to_owned();
        if above && has(perm::MANAGE_NICKNAMES) {
            let (path, name, id, g) = (path.clone(), name.clone(), user.id.clone(), guild.clone());
            let nick = self.member(&guild, &user.id).and_then(|m| m.nick.clone()).unwrap_or_default();
            items.push(MenuItem::new(tr("Change nickname"), move |s, tx| {
                let (path, id, g) = (path.clone(), id.clone(), g.clone());
                let fields = vec![Field::text("nick", tr("Nickname"), &nick)];
                s.open_dialog(Dialog::new(tf!("Nickname for {name}", name = name), tr("Save"), fields, move |s, v, _| {
                    let nick = Some(v.text("nick").trim().to_owned()).filter(|n| !n.is_empty());
                    let (id, g) = (id.clone(), g.clone());
                    s.submit_call(Request::patch(path.clone(), json!({"nick": nick})), move |s, _, _| s.member_mut(&g, &id).nick = nick);
                }), tx);
            }));
        }
        if has(perm::MANAGE_ROLES) && (above || self.is_me(&user.id)) {
            let (u, g) = (user.clone(), guild.clone());
            items.push(MenuItem::new(tr("Change roles"), move |s, tx| s.ask_roles(&g, &u, tx)));
        }
        if !above {
            return;
        }
        if has(perm::MODERATE_MEMBERS) {
            let until = self.member(&guild, &user.id).and_then(|m| m.timeout.as_deref());
            let timed_out = until.and_then(crate::model::epoch_seconds).is_some_and(|t| t > crate::clock::seconds());
            let (id, g) = (user.id.clone(), guild.clone());
            if timed_out {
                items.push(MenuItem::new(tr("End timeout"), move |s, _| s.set_timeout(&g, &id, None, "")));
            } else {
                let name = name.clone();
                items.push(MenuItem::danger(tr("Time out"), move |s, tx| {
                    let (id, g) = (id.clone(), g.clone());
                    let spans = [("60", tr("1 minute")), ("300", tr("5 minutes")), ("600", tr("10 minutes")), ("3600", tr("1 hour")), ("86400", tr("1 day")), ("604800", tr("1 week"))];
                    let fields = vec![Field::choice("for", tr("They can't talk or react for"), spans, "600"), Field::text("reason", tr("Reason (in the audit log)"), "")];
                    s.open_dialog(Dialog::new(tf!("Time out {name}", name = name), tr("Time out"), fields, move |s, v, _| {
                        let seconds = v.text("for").parse().unwrap_or(600);
                        s.set_timeout(&g, &id, Some(seconds), v.text("reason"));
                        s.close_dialog();
                    }), tx);
                }));
            }
        }
        let gone = |s: &mut State, guild: &str, user: &str| {
            if let Some(list) = s.guilds.members_mut(guild) {
                list.retain(|i| !matches!(i, MemberItem::Member { user: u, .. } if u.id == user));
            }
        };
        if has(perm::KICK_MEMBERS) {
            let (path, name, id, g) = (path.clone(), name.clone(), user.id.clone(), guild.clone());
            items.push(MenuItem::danger(tr("Kick"), move |s, tx| {
                let (path, id, g) = (path.clone(), id.clone(), g.clone());
                let fields = vec![Field::note(tr("They can come back with a new invite.")), Field::text("reason", tr("Reason (in the audit log)"), "")];
                s.open_dialog(Dialog::new(tf!("Kick {name}?", name = name), tr("Kick"), fields, move |s, v, _| {
                    let (id, g) = (id.clone(), g.clone());
                    s.submit_call(Request::delete(path.clone()).reason(v.text("reason")), move |s, _, _| {
                        gone(s, &g, &id);
                        s.toast(tr("Kicked"));
                    });
                }).danger(), tx);
            }));
        }
        if has(perm::BAN_MEMBERS) {
            let (id, g) = (user.id.clone(), guild.clone());
            items.push(MenuItem::danger(tr("Ban"), move |s, tx| {
                let (id, g) = (id.clone(), g.clone());
                let spans = [("0", tr("None")), ("3600", tr("The last hour")), ("86400", tr("The last day")), ("604800", tr("The last week"))];
                let fields = vec![Field::choice("wipe", tr("Delete their messages from"), spans, "0"), Field::text("reason", tr("Reason (in the audit log)"), "")];
                s.open_dialog(Dialog::new(tf!("Ban {name}?", name = name), tr("Ban"), fields, move |s, v, _| {
                    let wipe: u64 = v.text("wipe").parse().unwrap_or(0);
                    let request = Request::put(format!("/guilds/{g}/bans/{id}"), json!({"delete_message_seconds": wipe}));
                    let (id, g) = (id.clone(), g.clone());
                    s.submit_call(request.reason(v.text("reason")), move |s, _, _| {
                        gone(s, &g, &id);
                        s.toast(tr("Banned"));
                    });
                }).danger(), tx);
            }));
        }
    }

    fn set_timeout(&mut self, guild: &str, user: &str, seconds: Option<i64>, reason: &str) {
        let until = seconds.map(|s| (chrono::Utc::now() + chrono::Duration::seconds(s)).to_rfc3339());
        let request = Request::patch(format!("/guilds/{guild}/members/{user}"), json!({"communication_disabled_until": until}));
        let (g, u) = (guild.to_owned(), user.to_owned());
        self.call(request.reason(reason), move |s, result, _| match result {
            Ok(_) => {
                s.member_mut(&g, &u).timeout = until.clone();
                s.toast(if until.is_some() { tr("Timed out") } else { tr("Timeout ended") });
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not change the timeout: {e}", e = e)),
        });
    }

    /// Roles below ours, which are the ones we may give.
    pub(super) fn grantable_roles(&self, guild: &str) -> Vec<&crate::model::GuildRole> {
        let Some(info) = self.guilds.info(guild) else { return Vec::new() };
        let owner = self.session.me.as_ref().is_some_and(|m| self.owns(guild, &m.id));
        let top = self.top_role(guild, &info.my_roles);
        let mut list: Vec<_> = info.roles.iter().filter(|r| r.id != guild && (owner || r.position < top)).collect();
        list.sort_by_key(|r| -r.position);
        list
    }

    fn ask_roles(&mut self, guild: &str, user: &User, tx: &mut Tx) {
        let mut has: Vec<String> = self.member(guild, &user.id).map(|m| m.roles.clone()).unwrap_or_default();
        if self.is_me(&user.id)
            && let Some(info) = self.guilds.info(guild)
        {
            has.clone_from(&info.my_roles);
        }
        let roles = self.grantable_roles(guild);
        if roles.is_empty() {
            return self.toast(tr("There are no roles below yours"));
        }
        let choices = roles.iter().map(|r| (r.id.clone(), r.name.clone(), has.contains(&r.id))).collect();
        // Roles we can't touch have to be sent back unchanged.
        let kept: Vec<String> = has.into_iter().filter(|h| !roles.iter().any(|r| r.id == *h)).collect();
        let (g, u) = (guild.to_owned(), user.id.clone());
        let fields = vec![Field::checks("roles", tr("Roles"), choices)];
        self.open_dialog(Dialog::new(tf!("Roles of {display}", display = user.display()), tr("Save"), fields, move |s, v, _| {
            let roles: Vec<String> = kept.iter().chain(v.many("roles")).cloned().collect();
            let (g, u) = (g.clone(), u.clone());
            s.submit_call(Request::patch(format!("/guilds/{g}/members/{u}"), json!({"roles": roles})), move |s, _, _| s.member_mut(&g, &u).roles = roles);
        }), tx);
    }

    pub(super) fn select_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        if !self.can_moderate() || m.is_ephemeral() {
            return;
        }
        let on = self.is_selected(&m.id);
        let id = m.id.clone();
        items.push(MenuItem::new(if on { tr("Deselect") } else { tr("Select") }, move |s, _| s.toggle_selected(&id)));
        let id = m.id.clone();
        items.push(MenuItem::new(tr("Select from here down"), move |s, _| {
            let from: Vec<String> = s
                .current_messages()
                .iter()
                .skip_while(|m| m.id != id)
                .filter(|m| !m.is_ephemeral())
                .map(|m| m.id.clone())
                .take(BULK_MOST)
                .collect();
            s.admin.selected_in = s.location.channel.clone().unwrap_or_default();
            s.admin.selected = from;
        }));
    }

    pub(in crate::app) fn is_selected(&self, message: &str) -> bool {
        self.location.channel.as_ref() == Some(&self.admin.selected_in) && self.admin.selected.iter().any(|s| s == message)
    }

    fn toggle_selected(&mut self, message: &str) {
        let channel = self.location.channel.clone().unwrap_or_default();
        if self.admin.selected_in != channel {
            self.admin.selected_in = channel;
            self.admin.selected.clear();
        }
        match self.admin.selected.iter().position(|s| s == message) {
            Some(at) => _ = self.admin.selected.remove(at),
            None if self.admin.selected.len() < BULK_MOST => self.admin.selected.push(message.to_owned()),
            None => self.toast(tr("At most 100 messages at once")),
        }
    }

    fn delete_selected(&mut self) {
        let channel = self.admin.selected_in.clone();
        let ids = std::mem::take(&mut self.admin.selected);
        self.delete_each(channel, ids);
    }

    /// One after the other: deleting many at once is for bots, and Discord locks user accounts
    /// that try. Stops at the first refusal.
    fn delete_each(&mut self, channel: String, mut ids: Vec<String>) {
        let Some(id) = ids.pop() else { return };
        self.call_typed(Request::delete(format!("/channels/{channel}/messages/{id}")), move |s, result, _| match result {
            // Someone else may have deleted it already.
            Err(e) if e.status != Some(404) => s.overlays.notice = Some(tf!("{what} failed: {e}", what = tr("Deleting"), e = e.why)),
            _ => s.delete_each(channel, ids),
        });
    }
}

/// What to do with the picked messages, above the message box.
pub(in crate::app) fn selection_bar(s: &State, p: &Pal) -> Option<El> {
    let n = s.admin.selected.len();
    if n == 0 || s.location.channel.as_ref() != Some(&s.admin.selected_in) {
        return None;
    }
    let label = if n == 1 { tr("1 message selected").to_owned() } else { tf!("{n} messages selected", n = n) };
    Some(
        row()
            .w_full()
            .padding(sc(8.0))
            .gap(sc(8.0))
            .center_y()
            .radius(sc(6.0))
            .fill(p.side)
            .child(text(label).font(style(14.0, 600.0)).color(p.text).grow(1.0))
            .child(button("select-cancel", tr("Cancel"), Tone::Plain, p, |s, _| s.admin.selected.clear()))
            .child(button("select-delete", tr("Delete"), Tone::Danger, p, move |s, tx| {
                let ask = tf!("Delete {len} selected messages? This can't be undone.", len = s.admin.selected.len());
                s.open_dialog(Dialog::confirm(tr("Delete messages"), ask, tr("Delete"), |s, _, _| {
                    s.close_dialog();
                    s.delete_selected();
                }), tx)
            })),
    )
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::super::testing::with_role;
    use super::*;

    fn labels(s: &State, user: &User) -> Vec<String> {
        let mut items = Vec::new();
        s.moderation_items(user, &mut items);
        items.iter().map(|i| i.label().to_owned()).collect()
    }

    #[test]
    fn only_people_below_us_can_be_moderated() {
        let (mut s, _rx) = calls::state();
        let bob = demo_user("77", "Bob");
        assert!(labels(&s, &bob).is_empty(), "nothing is offered before roles are known");
        with_role(&mut s, perm::KICK_MEMBERS | perm::BAN_MEMBERS | perm::MODERATE_MEMBERS | perm::MANAGE_ROLES | perm::MANAGE_NICKNAMES);
        assert_eq!(labels(&s, &bob), ["Change nickname", "Change roles", "Time out", "Kick", "Ban"]);
        s.member_mut("100", "77").roles = vec!["9".into()];
        assert!(labels(&s, &bob).is_empty(), "they outrank us");
        s.member_mut("100", "77").roles = vec!["2".into()];
        s.member_mut("100", "77").timeout = Some("2099-01-01T00:00:00+00:00".into());
        assert!(labels(&s, &bob).contains(&"End timeout".to_owned()));
        assert!(labels(&s, &demo_user("1000", "Owner")).is_empty());
        let me = s.session.me.clone().unwrap();
        assert_eq!(labels(&s, &me), ["Change roles"]);
        with_role(&mut s, 0);
        assert!(labels(&s, &bob).is_empty());
    }

    #[test]
    fn changing_roles_keeps_the_ones_above_ours() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        with_role(&mut s, perm::MANAGE_ROLES);
        s.member_mut("100", "77").roles = vec!["9".into(), "2".into()];
        assert_eq!(s.grantable_roles("100").iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["2"]);
        s.ask_roles("100", &demo_user("77", "Bob"), &mut tx);
        s.submit_dialog(&mut tx);
        let (_, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body.unwrap()), ("/guilds/100/members/77", json!({"roles": ["9", "2"]})));
    }

    #[test]
    fn selected_messages_go_one_by_one_until_discord_refuses() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        s.admin.selected_in = "20".into();
        s.admin.selected = vec!["1".into(), "2".into(), "3".into(), "4".into()];
        s.delete_selected();
        let no = |status| Err(Failure { why: "Nein".into(), status: Some(status), ..Default::default() });
        for (id, answer) in [("4", Ok(Value::Null)), ("3", no(404)), ("2", no(403))] {
            let (call, r) = calls::next_call(&mut rx).unwrap();
            assert_eq!(r.path, format!("/channels/20/messages/{id}"));
            assert!(calls::next_call(&mut rx).is_none(), "the next waits for this one");
            s.finish_call(call, answer, &mut tx);
        }
        assert!(calls::next_call(&mut rx).is_none() && s.overlays.notice.is_some());
    }
}
