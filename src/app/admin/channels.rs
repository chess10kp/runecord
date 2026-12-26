//! Making, changing and ordering channels, and their permissions.

use super::*;

const TEXT: &str = "0";
const CATEGORY: u8 = 4;

/// A channel being dragged to another place in the list.
pub(in crate::app) struct ChannelDrag(pub String);

/// Lets a row of the channel list be dragged, and take others.
pub(in crate::app) fn draggable(line: El, c: &Channel) -> El {
    let (dragged, here) = (c.id.clone(), c.id.clone());
    line.on_drag_payload(move |_: &State| Some(rune::DragPayload::new(ChannelDrag(dragged.clone()))))
        .drag_preview_label(c.title())
        .on_payload_drop(move |s: &mut State, payload, _, _| {
            if let Some(ChannelDrag(id)) = payload.downcast_ref::<ChannelDrag>() {
                s.drop_channel(id, &here);
            }
        })
}

impl State {
    pub(super) fn channel_admin_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        if c.is_dm() || c.is_thread() {
            return;
        }
        let Some(guild) = self.channel_guild(&c.id).map(str::to_owned) else { return };
        if self.powers(&guild) == 0 {
            return;
        }
        if self.can(&c.id, perm::CREATE_INSTANT_INVITE) && !c.is_category() {
            let id = c.id.clone();
            items.push(MenuItem::new(tr("Create invite"), move |s, tx| s.ask_invite(&id, tx)));
        }
        if self.can(&c.id, perm::MANAGE_CHANNELS) {
            let (g, id) = (guild.clone(), c.id.clone());
            items.push(MenuItem::new(tr("Edit channel"), move |s, tx| s.edit_channel(&g, &id, tx)));
        }
        if self.can(&c.id, perm::MANAGE_ROLES) {
            let id = c.id.clone();
            items.push(MenuItem::new(tr("Permissions"), move |s, tx| s.ask_overwrite(&id, tx)));
        }
        if self.can(&c.id, perm::MANAGE_CHANNELS) {
            let parent = if c.is_category() { Some(c.id.clone()) } else { c.parent_id.clone() };
            let g = guild.clone();
            items.push(MenuItem::new(tr("Create channel"), move |s, tx| s.ask_new_channel(&g, parent.clone(), tx)));
            for (name, down) in [(tr("Move up"), false), (tr("Move down"), true)] {
                let (g, id) = (guild.clone(), c.id.clone());
                items.push(MenuItem::new(name, move |s, _| s.move_channel(&g, &id, down)));
            }
            let (id, name) = (c.id.clone(), c.title());
            items.push(MenuItem::danger(tr("Delete channel"), move |s, tx| {
                let id = id.clone();
                let ask = tf!("Delete {name}? Its messages can't be brought back.", name = name);
                s.open_dialog(Dialog::confirm(tr("Delete channel"), ask, tr("Delete"), move |s, _, _| {
                    s.submit_call(Request::delete(format!("/channels/{id}")), |_, _, _| {});
                }), tx);
            }));
        }
    }

    pub(super) fn ask_invite(&mut self, channel: &str, tx: &mut Tx) {
        let fields = vec![
            Field::choice("age", tr("Works for"), [("1800", tr("30 minutes")), ("3600", tr("1 hour")), ("86400", tr("1 day")), ("604800", tr("7 days")), ("0", tr("Ever"))], "604800"),
            Field::choice("uses", tr("How many can use it"), [("0", tr("No limit")), ("1", tr("1 person")), ("10", tr("10 people")), ("100", tr("100 people"))], "0"),
            Field::toggle("temporary", tr("Remove people again unless they get a role"), false),
        ];
        let id = channel.to_owned();
        self.open_dialog(Dialog::new(tr("Create an invite"), tr("Create and copy"), fields, move |s, v, _| {
            let number = |k: &str| v.text(k).parse::<u64>().unwrap_or(0);
            let body = json!({"max_age": number("age"), "max_uses": number("uses"), "temporary": v.on("temporary")});
            s.submit_call(Request::post(format!("/channels/{id}/invites"), body), |s, v, tx| {
                tx.copy(format!("https://discord.gg/{}", str_of(&v, "code")));
                s.toast(tr("Invite copied"));
            });
        }), tx);
    }

    fn categories(&self, guild: &str) -> Vec<(String, String)> {
        let list = self.channels.get(guild).into_iter().flatten();
        let named = list.filter(|c| c.is_category()).map(|c| (c.id.clone(), c.title()));
        std::iter::once((String::new(), tr("None").to_owned())).chain(named).collect()
    }

    pub(super) fn ask_new_channel(&mut self, guild: &str, parent: Option<String>, tx: &mut Tx) {
        let kinds = [(TEXT, tr("Text")), ("2", tr("Voice")), ("5", tr("Announcements")), ("15", tr("Forum")), ("13", tr("Stage")), ("4", tr("Category"))];
        let fields = vec![
            Field::text("name", tr("Name"), ""),
            Field::choice("kind", tr("Type"), kinds, TEXT),
            Field::choice("parent", tr("Category"), self.categories(guild), parent.as_deref().unwrap_or_default()),
            Field::toggle("private", tr("Private: hidden from everyone but roles you allow"), false),
        ];
        let g = guild.to_owned();
        self.open_dialog(Dialog::new(tr("Create channel"), tr("Create"), fields, move |s, v, _| {
            let name = v.text("name").trim();
            if name.is_empty() {
                return s.dialog_error(tr("Name the channel."));
            }
            let kind: u8 = v.text("kind").parse().unwrap_or(0);
            let mut body = json!({"name": name, "type": kind});
            if kind != CATEGORY && !v.text("parent").is_empty() {
                body["parent_id"] = v.text("parent").into();
            }
            if v.on("private") {
                // Hidden from @everyone, but not from ourselves.
                let me = s.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
                let view = perm::VIEW_CHANNEL.to_string();
                body["permission_overwrites"] = json!([
                    {"id": g, "type": 0, "deny": view, "allow": "0"}, {"id": me, "type": 1, "allow": view, "deny": "0"}]);
            }
            s.submit_call(Request::post(format!("/guilds/{g}/channels"), body), |s, _, _| s.toast(tr("Channel created")));
        }), tx);
    }

    fn edit_channel(&mut self, guild: &str, id: &str, tx: &mut Tx) {
        let Some(c) = self.channel(id).cloned() else { return };
        let mut fields = vec![Field::text("name", tr("Name"), c.name.as_deref().unwrap_or_default())];
        let texty = matches!(c.kind, 0 | 5 | 15 | 16);
        if texty {
            fields.push(Field::area("topic", tr("Topic"), c.topic.as_deref().unwrap_or_default()));
            let waits = [("0", tr("Off")), ("5", tr("5 seconds")), ("30", tr("30 seconds")), ("60", tr("1 minute")), ("300", tr("5 minutes")), ("3600", tr("1 hour")), ("21600", tr("6 hours"))];
            let now = c.rate_limit_per_user.to_string();
            let odd = (!waits.iter().any(|w| w.0 == now)).then(|| (now.clone(), tf!("{now} seconds", now = now)));
            let waits = waits.iter().map(|w| (w.0.to_owned(), w.1.to_owned())).chain(odd);
            fields.push(Field::choice("slow", tr("Slowmode"), waits, &now));
        }
        if !c.is_category() {
            fields.push(Field::choice("parent", tr("Category"), self.categories(guild), c.parent_id.as_deref().unwrap_or_default()));
            fields.push(Field::toggle("nsfw", "Age-restricted", c.nsfw));
        }
        if c.is_voice() {
            fields.push(Field::text("limit", tr("Most people (0 for no limit)"), &c.user_limit.to_string()));
        }
        let (id, category, voice) = (c.id.clone(), c.is_category(), c.is_voice());
        self.open_dialog(Dialog::new(tf!("Edit {title}", title = c.title()), tr("Save"), fields, move |s, v, _| {
            let name = v.text("name").trim();
            if name.is_empty() {
                return s.dialog_error(tr("Name the channel."));
            }
            let mut body = json!({"name": name});
            if texty {
                body["topic"] = v.text("topic").trim().into();
                body["rate_limit_per_user"] = v.text("slow").parse::<u64>().unwrap_or(0).into();
            }
            if !category {
                body["parent_id"] = json!(Some(v.text("parent")).filter(|p| !p.is_empty()));
                body["nsfw"] = v.on("nsfw").into();
            }
            if voice {
                match v.text("limit").trim().parse::<u64>() {
                    Ok(n) if n <= 99 => body["user_limit"] = n.into(),
                    _ => return s.dialog_error(tr("The limit is a number from 0 to 99.")),
                }
            }
            s.submit_call(Request::patch(format!("/channels/{id}"), body), |s, _, _| s.toast(tr("Channel saved")));
        }), tx);
    }

    /// Moves a channel up or down among those beside it.
    fn move_channel(&mut self, guild: &str, id: &str, down: bool) {
        let all = self.channels.get(guild).map_or(&[][..], Vec::as_slice);
        let Some(c) = all.iter().find(|c| c.id == id) else { return };
        let mut beside: Vec<&Channel> = all
            .iter()
            .filter(|o| o.parent_id == c.parent_id && o.is_category() == c.is_category() && o.is_voice() == c.is_voice())
            .collect();
        beside.sort_by_key(|c| (c.position, c.id.parse::<u64>().unwrap_or(0)));
        let at = beside.iter().position(|o| o.id == id).unwrap_or(0);
        let to = if down { at + 1 } else { at.wrapping_sub(1) };
        if to >= beside.len() {
            return;
        }
        beside.swap(at, to);
        let order: Vec<Value> = beside.iter().enumerate().map(|(i, c)| json!({"id": c.id, "position": i})).collect();
        self.call_or_notice(tr("Moving the channel"), Request::patch(format!("/guilds/{guild}/channels"), json!(order)));
    }

    pub(in crate::app) fn may_move_channels(&self, guild: &str) -> bool {
        self.powers(guild) & perm::MANAGE_CHANNELS != 0
    }

    /// Puts a dragged channel where `target` is, or into it when that's a category.
    pub(in crate::app) fn drop_channel(&mut self, dragged: &str, target: &str) {
        let Some(guild) = self.guild.clone() else { return };
        let all = self.channels.get(&guild).map_or(&[][..], Vec::as_slice);
        let find = |id: &str| all.iter().find(|c| c.id == id);
        let (Some(c), Some(t)) = (find(dragged), find(target)) else { return };
        if c.id == t.id || (c.is_category() && !t.is_category()) {
            return;
        }
        let into = t.is_category() && !c.is_category();
        let parent = if into { Some(t.id.clone()) } else { t.parent_id.clone() };
        // Voice channels are always listed after the others.
        let mut beside: Vec<&Channel> = all.iter().filter(|o| o.parent_id == parent && o.is_category() == c.is_category() && o.is_voice() == c.is_voice()).collect();
        beside.sort_by_key(|c| (c.position, c.id.parse::<u64>().unwrap_or(0)));
        let from = beside.iter().position(|o| o.id == c.id);
        let to = beside.iter().position(|o| o.id == t.id).filter(|_| !into).unwrap_or(beside.len());
        if let Some(from) = from {
            beside.remove(from);
        }
        beside.insert(to.min(beside.len()), c);
        let moved = c.parent_id != parent;
        let order: Vec<Value> = beside.iter().enumerate().map(|(i, o)| {
            let mut line = json!({"id": o.id, "position": i});
            if moved && o.id == c.id {
                line["parent_id"] = json!(parent);
            }
            line
        }).collect();
        self.call_or_notice(tr("Moving the channel"), Request::patch(format!("/guilds/{guild}/channels"), json!(order)));
    }

    /// Picks whose permissions to change in a channel.
    fn ask_overwrite(&mut self, channel: &str, tx: &mut Tx) {
        let Some(c) = self.channel(channel) else { return };
        let Some(guild) = self.channel_guild(channel).map(str::to_owned) else { return };
        let set = |id: &str| c.permission_overwrites.iter().any(|o| o.id == id);
        let mark = |name: String, id: &str| if set(id) { tf!("{name} (changed here)", name = name) } else { name };
        let mut roles: Vec<_> = self.guild_info.get(&guild).into_iter().flat_map(|i| &i.roles).collect();
        roles.sort_by_key(|r| -r.position);
        let mut who: Vec<(String, String)> = roles.iter().map(|r| (format!("0{}", r.id), mark(r.name.clone(), &r.id))).collect();
        for o in c.permission_overwrites.iter().filter(|o| o.kind == 1) {
            let name = self.known_user(&o.id).map_or_else(|| o.id.clone(), |u| u.display().to_owned());
            who.push((format!("1{}", o.id), mark(name, &o.id)));
        }
        let fields = vec![
            Field::choice("who", tr("Role or member"), who, &format!("0{guild}")),
            Field::text("member", tr("Or another member's username"), ""),
        ];
        let channel = channel.to_owned();
        self.open_dialog(Dialog::new(tr("Channel permissions"), tr("Next"), fields, move |s, v, tx| {
            let typed = v.text("member").trim().trim_start_matches('@').to_lowercase();
            let who = if typed.is_empty() {
                v.text("who").to_owned()
            } else {
                let listed = s.members.get(&guild).into_iter().flatten().filter_map(|i| match i {
                    MemberItem::Member { user, .. } => Some(user),
                    MemberItem::Group { .. } => None,
                });
                let found = s.search.members.get(&guild).into_iter().flat_map(|m| m.values());
                match listed.chain(found).find(|u| u.username.to_lowercase() == typed) {
                    Some(u) => format!("1{}", u.id),
                    None => {
                        s.look_up_members(&typed);
                        return s.dialog_error(tr("Looking for that member: try again in a moment."));
                    }
                }
            };
            s.edit_overwrite(&channel, who.starts_with('1'), &who[1..], tx);
        }), tx);
    }

    fn edit_overwrite(&mut self, channel: &str, member: bool, id: &str, tx: &mut Tx) {
        let old = self.channel(channel).and_then(|c| c.permission_overwrites.iter().find(|o| o.id == id)).cloned().unwrap_or_default();
        let options = |on: bool| {
            let pick = move |bits: u64| {
                roles::PERMISSIONS.iter().filter(|p| p.2).map(|p| (p.0.to_string(), tr(p.1).to_owned(), bits & p.0 != 0)).collect()
            };
            pick(if on { old.allow } else { old.deny })
        };
        let fields = vec![Field::checks("allow", tr("Always allow"), options(true)), Field::checks("deny", tr("Always refuse"), options(false))];
        let shown: u64 = roles::PERMISSIONS.iter().filter(|p| p.2).map(|p| p.0).sum();
        let path = format!("/channels/{channel}/permissions/{id}");
        // Discord's own list of overwrites changes with the channel update that follows.
        self.open_dialog(Dialog::new(tr("Channel permissions"), tr("Save"), fields, move |s, v, _| {
            let bits = |k: &str| v.many(k).iter().filter_map(|b| b.parse::<u64>().ok()).sum::<u64>();
            let (allow, deny) = (bits("allow"), bits("deny"));
            if allow & deny != 0 {
                return s.dialog_error(tr("A permission can't be both allowed and refused."));
            }
            // Permissions runecord doesn't list stay as they were.
            let (allow, deny) = (allow | old.allow & !shown, deny | old.deny & !shown);
            let request = if allow | deny == 0 {
                Request::delete(path.clone())
            } else {
                Request::put(path.clone(), json!({"type": u8::from(member), "allow": allow.to_string(), "deny": deny.to_string()}))
            };
            s.submit_call(request, |s, _, _| s.toast(tr("Permissions saved")));
        }), tx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::super::testing::with_role;
    use super::*;
    use crate::model::Overwrite;

    #[test]
    fn moving_and_permissions_send_only_what_changed() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        with_role(&mut s, perm::ADMINISTRATOR);
        s.move_channel("100", "20", false);
        assert!(calls::next_call(&mut rx).is_none(), "the first channel can't go up");
        s.move_channel("100", "20", true);
        let (_, r) = calls::next_call(&mut rx).unwrap();
        let order = r.body.unwrap();
        assert_eq!((r.path.as_str(), &order[1]["id"], &order[1]["position"]), ("/guilds/100/channels", &json!("20"), &json!(1)));
        // An unlisted bit survives an edit.
        let odd = 1 << 60;
        for c in s.channels.get_mut("100").unwrap().iter_mut().filter(|c| c.id == "20") {
            c.permission_overwrites = vec![Overwrite { id: "2".into(), allow: perm::VIEW_CHANNEL | odd, ..Default::default() }];
        }
        s.edit_overwrite("20", false, "2", &mut tx);
        s.submit_dialog(&mut tx);
        let (_, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.body.unwrap()), ("PUT", json!({"type": 0, "allow": (perm::VIEW_CHANNEL | odd).to_string(), "deny": "0"})));
        s.close_dialog();
        s.edit_overwrite("20", false, "9", &mut tx);
        s.submit_dialog(&mut tx);
        assert_eq!(calls::next_call(&mut rx).unwrap().1.method, "DELETE", "no rules left");
    }

    #[test]
    fn a_dragged_channel_lands_before_the_one_it_is_dropped_on_or_in_the_category() {
        let (mut s, mut rx) = calls::state();
        with_role(&mut s, perm::ADMINISTRATOR);
        s.guild = Some("100".into());
        let channel = |id: &str, kind: u8, position: i32, parent: Option<&str>| Channel { id: id.into(), kind, position, parent_id: parent.map(Into::into), ..Default::default() };
        s.channels.insert("100".into(), vec![channel("1", 0, 0, None), channel("2", 0, 1, None), channel("3", 0, 2, None), channel("8", 4, 0, None), channel("9", 0, 0, Some("8"))]);
        let mut sent = |s: &mut State, dragged: &str, target: &str| {
            s.drop_channel(dragged, target);
            calls::next_call(&mut rx).map(|(_, r)| r.body.unwrap())
        };
        assert_eq!(sent(&mut s, "3", "1").unwrap(), json!([{"id": "3", "position": 0}, {"id": "1", "position": 1}, {"id": "2", "position": 2}]));
        assert_eq!(sent(&mut s, "1", "3").unwrap(), json!([{"id": "2", "position": 0}, {"id": "3", "position": 1}, {"id": "1", "position": 2}]));
        assert_eq!(sent(&mut s, "2", "8").unwrap(), json!([{"id": "9", "position": 0}, {"id": "2", "position": 1, "parent_id": "8"}]));
        assert_eq!(sent(&mut s, "9", "1").unwrap()[0], json!({"id": "9", "position": 0, "parent_id": null}));
        assert!(sent(&mut s, "8", "1").is_none() && sent(&mut s, "1", "1").is_none());
    }
}
