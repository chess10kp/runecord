//! Roles: their look, order and permissions.

use super::*;

/// Permission, its name, and whether a channel can change it.
pub(super) const PERMISSIONS: [(u64, &str, bool); 41] = [
    (perm::VIEW_CHANNEL, "View channels", true),
    (perm::MANAGE_CHANNELS, "Manage channels", true),
    (perm::MANAGE_ROLES, "Manage roles and permissions", true),
    (perm::MANAGE_GUILD_EXPRESSIONS, "Manage emoji and stickers", false),
    (1 << 43, "Create emoji and stickers", false),
    (perm::VIEW_AUDIT_LOG, "View the audit log", false),
    (perm::MANAGE_WEBHOOKS, "Manage webhooks", true),
    (perm::MANAGE_GUILD, "Manage the server", false),
    (perm::CREATE_INSTANT_INVITE, "Create invites", true),
    (perm::CHANGE_NICKNAME, "Change own nickname", false),
    (perm::MANAGE_NICKNAMES, "Manage nicknames", false),
    (perm::KICK_MEMBERS, "Kick members", false),
    (perm::BAN_MEMBERS, "Ban members", false),
    (perm::MODERATE_MEMBERS, "Time out members", false),
    (perm::SEND_MESSAGES, "Send messages", true),
    (perm::SEND_MESSAGES_IN_THREADS, "Send messages in threads", true),
    (perm::CREATE_PUBLIC_THREADS, "Create public threads", true),
    (perm::CREATE_PRIVATE_THREADS, "Create private threads", true),
    (perm::EMBED_LINKS, "Embed links", true),
    (perm::ATTACH_FILES, "Attach files", true),
    (perm::ADD_REACTIONS, "Add reactions", true),
    (perm::USE_EXTERNAL_EMOJIS, "Use emoji from other servers", true),
    (perm::USE_EXTERNAL_STICKERS, "Use stickers from other servers", true),
    (perm::MENTION_EVERYONE, "Mention everyone and all roles", true),
    (perm::MANAGE_MESSAGES, "Manage messages", true),
    (perm::PIN_MESSAGES, "Pin messages", true),
    (perm::MANAGE_THREADS, "Manage threads", true),
    (perm::READ_MESSAGE_HISTORY, "Read message history", true),
    (perm::SEND_TTS_MESSAGES, "Send spoken messages", true),
    (perm::SEND_VOICE_MESSAGES, "Send voice messages", true),
    (perm::SEND_POLLS, "Create polls", true),
    (perm::USE_APPLICATION_COMMANDS, "Use app commands", true),
    (perm::CONNECT, "Join voice", true),
    (perm::SPEAK, "Speak", true),
    (1 << 9, "Share video", true),
    (1 << 22, "Mute members", true),
    (1 << 23, "Deafen members", true),
    (1 << 24, "Move members", true),
    (perm::CREATE_EVENTS, "Create events", true),
    (perm::MANAGE_EVENTS, "Manage events", true),
    (perm::ADMINISTRATOR, "Administrator: everything, everywhere", false),
];

impl State {
    fn edit_role(&mut self, guild: &str, id: Option<&str>, tx: &mut Tx) {
        let role = id.and_then(|id| self.guild_info.get(guild)?.roles.iter().find(|r| r.id == id)).cloned().unwrap_or_default();
        let everyone = id == Some(guild);
        let mine = self.powers(guild);
        // We can only hand out what we have ourselves.
        let listed: Vec<_> = PERMISSIONS.iter().filter(|p| mine & p.0 != 0).collect();
        let shown: u64 = listed.iter().map(|p| p.0).sum();
        let checks = listed.iter().map(|p| (p.0.to_string(), tr(p.1).to_owned(), role.permissions & p.0 != 0)).collect();
        let mut fields = Vec::new();
        if !everyone {
            let color = if role.color == 0 { String::new() } else { format!("#{:06x}", role.color) };
            fields.push(Field::text("name", tr("Name"), &role.name));
            fields.push(Field::text("color", "Colour, like #5865f2", &color));
            fields.push(Field::toggle("hoist", tr("List its members separately"), role.hoist));
            fields.push(Field::toggle("mention", tr("Anyone can mention it"), role.mentionable));
        }
        fields.push(Field::checks("permissions", tr("Permissions"), checks));
        let title = if id.is_some() { tr("Edit role") } else { tr("Create role") };
        let path = match id {
            Some(id) => format!("/guilds/{guild}/roles/{id}"),
            None => format!("/guilds/{guild}/roles"),
        };
        let new = id.is_none();
        self.open_dialog(Dialog::new(title, tr("Save"), fields, move |s, v, _| {
            let chosen: u64 = v.many("permissions").iter().filter_map(|b| b.parse::<u64>().ok()).sum();
            let mut body = json!({"permissions": (chosen | role.permissions & !shown).to_string()});
            if !everyone {
                let typed = v.text("color").trim();
                let color = people::profile::parse_color(typed);
                if !typed.is_empty() && color.is_none() {
                    return s.dialog_error(tr("Write the colour as # and six hex digits."));
                }
                let name = v.text("name").trim();
                if name.is_empty() {
                    return s.dialog_error(tr("Name the role."));
                }
                body["name"] = name.into();
                body["color"] = color.unwrap_or(0).into();
                body["hoist"] = v.on("hoist").into();
                body["mentionable"] = v.on("mention").into();
            }
            // The gateway brings the role back.
            s.submit_call(if new { Request::post(path.clone(), body) } else { Request::patch(path.clone(), body) }, |s, _, _| s.toast(tr("Role saved")));
        }), tx);
    }

    fn move_role(&mut self, guild: &str, id: &str, down: bool) {
        let mut roles: Vec<(String, i32)> = self.grantable_roles(guild).iter().map(|r| (r.id.clone(), r.position)).collect();
        let Some(at) = roles.iter().position(|r| r.0 == id) else { return };
        let to = if down { at + 1 } else { at.wrapping_sub(1) };
        if to >= roles.len() {
            return;
        }
        roles.swap(at, to);
        let floor = roles.len() as i32;
        let order: Vec<Value> = roles.iter().enumerate().map(|(i, r)| json!({"id": r.0, "position": floor - i as i32})).collect();
        self.call_or_notice(tr("Moving the role"), Request::patch(format!("/guilds/{guild}/roles"), json!(order)));
    }
}

pub(super) fn roles_view(s: &State, guild: &str, p: &Pal) -> El {
    let g = guild.to_owned();
    let mut out = col().w_full().gap(sc(6.0)).child(row().child(button("role-new", tr("Create role"), Tone::Primary, p, move |s, tx| s.edit_role(&g, None, tx))));
    let mine: Vec<&str> = s.grantable_roles(guild).iter().map(|r| r.id.as_str()).collect();
    let mut roles: Vec<_> = s.guild_info.get(guild).into_iter().flat_map(|i| &i.roles).collect();
    roles.sort_by_key(|r| -r.position);
    for r in roles {
        let mut actions = Vec::new();
        let ours = mine.contains(&r.id.as_str());
        if ours {
            for (key, glyph, label, down) in [("up", "↑", tr("Move up"), false), ("down", "↓", tr("Move down"), true)] {
                let (g, id) = (guild.to_owned(), r.id.clone());
                actions.push(button(format!("role-{key}-{}", r.id), glyph, Tone::Plain, p, move |s, _| s.move_role(&g, &id, down)).label(format!("{label} {}", r.name)));
            }
        }
        if ours || r.id == guild {
            let (g, id) = (guild.to_owned(), r.id.clone());
            actions.push(button(format!("role-edit-{}", r.id), tr("Edit"), Tone::Plain, p, move |s, tx| s.edit_role(&g, Some(&id), tx)));
        }
        if ours {
            let (path, name) = (format!("/guilds/{guild}/roles/{}", r.id), r.name.clone());
            actions.push(button(format!("role-delete-{}", r.id), tr("Delete"), Tone::Plain, p, move |s, tx| {
                let path = path.clone();
                s.open_dialog(Dialog::confirm(tr("Delete role"), tf!("Delete {name}? Everyone loses it.", name = name), tr("Delete"), move |s, _, _| {
                    s.submit_call(Request::delete(path.clone()), |_, _, _| {});
                }), tx)
            }));
        }
        let hint = if r.permissions & perm::ADMINISTRATOR != 0 { tr("Administrator") } else { "" };
        let dot = el().size(sc(12.0), sc(12.0)).radius(sc(6.0)).fill(if r.color == 0 { p.muted } else { rgb(r.color) });
        out = out.child(row().w_full().gap(sc(8.0)).center_y().child(dot).child(line(format!("setting-role-{}", r.id), &r.name, hint, p, actions).grow(1.0).shrink()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::super::testing::with_role;
    use super::*;

    #[test]
    fn a_role_keeps_permissions_we_cannot_grant() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        with_role(&mut s, perm::MANAGE_ROLES | perm::KICK_MEMBERS);
        for r in s.guild_info.get_mut("100").unwrap().roles.iter_mut().filter(|r| r.id == "2") {
            r.permissions = perm::BAN_MEMBERS | perm::KICK_MEMBERS;
        }
        s.edit_role("100", Some("2"), &mut tx);
        s.submit_dialog(&mut tx);
        let (_, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap()["permissions"], json!((perm::BAN_MEMBERS | perm::KICK_MEMBERS).to_string()));
        s.move_role("100", "2", true);
        assert!(calls::next_call(&mut rx).is_none(), "nothing is below it");
    }
}
