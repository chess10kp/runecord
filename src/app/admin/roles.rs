//! Roles: the list, and one role's look, permissions and members.

use super::settings::*;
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

/// A role's permissions as its page groups them: the bit, its name and what it lets people do.
const GROUPS: [(&str, &[(u64, &str, &str)]); 8] = [
    ("General Server Permissions", &[
        (perm::VIEW_CHANNEL, "View Channels", "Allows members to view channels by default (excluding private channels)."),
        (perm::MANAGE_CHANNELS, "Manage Channels", "Allows members to create, edit, or delete channels."),
        (perm::MANAGE_ROLES, "Manage Roles", "Allows members to create new roles and edit or delete roles lower than their highest role. Also allows members to change permissions of individual channels that they have access to."),
        (1 << 43, "Create Expressions", "Allows members to add custom emoji, stickers, and sounds in this server."),
        (perm::MANAGE_GUILD_EXPRESSIONS, "Manage Expressions", "Allows members to edit or remove custom emoji, stickers, and sounds in this server."),
        (perm::VIEW_AUDIT_LOG, "View Audit Log", "Allows members to view a record of who made which changes in this server."),
        (1 << 19, "View Server Insights", "Allows members to view Server Insights, which shows data on community growth, engagement, and more."),
        (perm::MANAGE_WEBHOOKS, "Manage Webhooks", "Allows members to create, edit, or delete webhooks, which can post messages from other apps or sites into this server."),
        (perm::MANAGE_GUILD, "Manage Server", "Allow members to change this server's name, switch regions, view all invites, add apps to this server and create and update AutoMod rules."),
    ]),
    ("Membership Permissions", &[
        (perm::CREATE_INSTANT_INVITE, "Create Invite", "Allows members to invite new people to this server."),
        (perm::CHANGE_NICKNAME, "Change Nickname", "Allows members to change their own nickname, a custom name for just this server."),
        (perm::MANAGE_NICKNAMES, "Manage Nicknames", "Allows members to change the nicknames of other members."),
        (perm::KICK_MEMBERS, "Kick, Approve, and Reject Members", "Kick will remove other members from this server. Kicked members will be able to rejoin if they have another invite."),
        (perm::BAN_MEMBERS, "Ban Members", "Allows members to permanently ban and delete the message history of other members from this server."),
        (perm::MODERATE_MEMBERS, "Timeout Members", "When you put a user in timeout they will not be able to send messages in chat, reply within threads, react to messages, or speak in voice or Stage channels."),
    ]),
    ("Text Channel Permissions", &[
        (perm::SEND_MESSAGES, "Send Messages and Create Posts", "Allow members to send messages in text channels and create posts in forum channels."),
        (perm::SEND_MESSAGES_IN_THREADS, "Send Messages in Threads and Posts", "Allow members to send messages in threads and in posts on forum channels."),
        (perm::CREATE_PUBLIC_THREADS, "Create Public Threads", "Allow members to create threads that everyone in a channel can view."),
        (perm::CREATE_PRIVATE_THREADS, "Create Private Threads", "Allow members to create invite-only threads."),
        (perm::EMBED_LINKS, "Embed Links", "Allows links that members share to show embedded content in text channels."),
        (perm::ATTACH_FILES, "Attach Files", "Allows members to upload files or media in text channels."),
        (perm::ADD_REACTIONS, "Add Reactions", "Allows members to add new emoji reactions to a message. If this permission is disabled, members can still react using any existing reactions on a message."),
        (perm::USE_EXTERNAL_EMOJIS, "Use External Emoji", "Allows members to use emoji from other servers, if they're a Discord Nitro member."),
        (perm::USE_EXTERNAL_STICKERS, "Use External Stickers", "Allows members to use stickers from other servers, if they're a Discord Nitro member."),
        (perm::MENTION_EVERYONE, "Mention @everyone, @here, and All Roles", "Allows members to use @everyone or @here. They can also @mention all roles, even if the role's \"Allow anyone to mention this role\" permission is disabled."),
        (perm::MANAGE_MESSAGES, "Manage Messages", "Allows members to delete messages by other members."),
        (perm::PIN_MESSAGES, "Pin Messages", "Allows members to pin or unpin any message."),
        (1 << 52, "Bypass Slowmode", "Allows members to send messages without being affected by slowmode."),
        (perm::MANAGE_THREADS, "Manage Threads and Posts", "Allows members to rename, delete, close, and turn on slow mode for threads and posts. They can also view private threads."),
        (perm::READ_MESSAGE_HISTORY, "Read Message History", "Allows members to read previous messages sent in channels. If this permission is disabled, members only see messages sent when they are online."),
        (perm::SEND_TTS_MESSAGES, "Send Text-to-Speech Messages", "Allows members to send text-to-speech messages by starting a message with /tts. These messages can be heard by anyone focused on the channel."),
        (perm::SEND_VOICE_MESSAGES, "Send Voice Messages", "Allows members to send voice messages."),
        (perm::SEND_POLLS, "Create Polls", "Allows members to create polls."),
    ]),
    ("Voice Channel Permissions", &[
        (perm::CONNECT, "Connect", "Allows members to join voice channels and hear others."),
        (perm::SPEAK, "Speak", "Allows members to talk in voice channels. If this permission is disabled, members are default muted until somebody with the \"Mute Members\" permission un-mutes them."),
        (1 << 9, "Video", "Allows members to share their video, screen share, or stream a game in this server."),
        (1 << 42, "Use Soundboard", "Allows members to send sounds from server soundboard."),
        (1 << 45, "Use External Sounds", "Allows members to use sounds from other servers, if they're a Discord Nitro member."),
        (1 << 25, "Use Voice Activity", "Allows members to speak in voice channels by simply talking. If this permission is disabled, members are required to use Push-to-talk."),
        (1 << 8, "Priority Speaker", "Allows members to be more easily heard in voice channels. When activated, the volume of others without this permission will be automatically lowered."),
        (1 << 22, "Mute Members", "Allows members to mute other members in voice channels for everyone."),
        (1 << 23, "Deafen Members", "Allows members to deafen other members in voice channels, which means they won't be able to speak or hear others."),
        (1 << 24, "Move Members", "Allows members to disconnect or move other members between voice channels that the member with this permission has access to."),
        (1 << 48, "Set Voice Channel Status", "Allows members to create and edit voice channel status."),
    ]),
    ("Apps Permissions", &[
        (perm::USE_APPLICATION_COMMANDS, "Use Application Commands", "Allows members to use commands from applications, including slash commands and context menu commands."),
        (1 << 39, "Use Activities", "Allows members to use Activities."),
        (1 << 50, "Use External Apps", "Allows apps that members have added to their account to post messages. When disabled, the messages will be private."),
    ]),
    ("Stage Channel Permissions", &[(1 << 32, "Request to Speak", "Allow requests to speak in Stage channels. Stage moderators manually approve or deny each request.")]),
    ("Events Permissions", &[
        (perm::CREATE_EVENTS, "Create Events", "Allows members to create events."),
        (perm::MANAGE_EVENTS, "Manage Events", "Allows members to edit and cancel events."),
    ]),
    ("Advanced Permissions", &[(perm::ADMINISTRATOR, "Administrator", "Members with this permission will have every permission and will also bypass all channel specific permissions or restrictions (for example, these members would get access to all private channels). This is a dangerous permission to grant.")]),
];

/// The permissions among `bits` that the page lists, in its order.
pub(super) fn named_permissions(bits: u64) -> Vec<(u64, &'static str)> {
    GROUPS.iter().flat_map(|g| g.1).filter(|e| bits & e.0 != 0).map(|e| (e.0, e.1)).collect()
}

/// The colours offered beside the default one.
const SWATCHES: [&str; 20] = [
    "#1abc9c", "#2ecc71", "#3498db", "#9b59b6", "#e91e63", "#f1c40f", "#e67e22", "#e74c3c", "#95a5a6", "#607d8b",
    "#11806a", "#1f8b4c", "#206694", "#71368a", "#ad1457", "#c27c0e", "#a84300", "#992d22", "#979c9f", "#546e7a",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RoleTab {
    #[default]
    Display,
    Permissions,
    Members,
}

fn base(r: &crate::model::GuildRole) -> Value {
    let hex = if r.color == 0 { String::new() } else { format!("#{:06x}", r.color) };
    json!({"name": r.name, "hex": hex, "hoist": r.hoist, "mentionable": r.mentionable, "permissions": r.permissions.to_string(), "icon": r.icon, "unicode_emoji": r.unicode_emoji})
}

/// The draft's changes as Discord takes them, or the field that is wrong and why.
pub(super) fn role_body(mut changes: serde_json::Map<String, Value>) -> Result<serde_json::Map<String, Value>, (&'static str, &'static str)> {
    if changes.get("name").and_then(Value::as_str).is_some_and(|n| n.is_empty() || n.chars().count() > 100) {
        return Err(("name", tr("A role's name has 1 to 100 characters.")));
    }
    if let Some(hex) = changes.remove("hex") {
        let color = match hex.as_str() {
            None => 0,
            Some(h) => people::profile::parse_color(h).ok_or(("hex", tr("Write the colour as # and six hex digits.")))?,
        };
        changes.insert("color".into(), color.into());
    }
    Ok(changes)
}

impl State {
    fn role_of(&self, guild: &str, id: &str) -> Option<&crate::model::GuildRole> {
        self.guilds.info(guild)?.roles.iter().find(|r| r.id == id)
    }

    /// Whether we may change this role: those below ours, and what everyone may do.
    fn may_edit(&self, guild: &str, id: &str) -> bool {
        id == guild || self.grantable_roles(guild).iter().any(|r| r.id == id)
    }

    pub(super) fn open_role(&mut self, id: &str) {
        if self.keeps_draft() {
            return;
        }
        let everyone = id == self.admin.guild;
        self.admin.role = Some(id.to_owned());
        self.admin.draft = Draft::default();
        self.admin.find = TextEdit::default();
        if everyone {
            self.admin.role_tab = RoleTab::Permissions;
        }
        if self.admin.role_tab == RoleTab::Members {
            self.load_role_members();
        }
        self.settle_draft();
    }

    pub(super) fn settle_role(&mut self) {
        let Some(role) = self.admin.role.as_deref().and_then(|id| self.role_of(&self.admin.guild, id)) else { return };
        self.admin.draft = Draft::new(base(role), &["name", "hex"]);
    }

    /// Takes in a role Discord just sent back, ahead of the gateway.
    pub(super) fn take_role(&mut self, v: &Value) {
        let Ok(role) = serde_json::from_value::<crate::model::GuildRole>(v.clone()) else { return };
        let guild = self.admin.guild.clone();
        self.apply_guild_update(GuildUpdate::RoleUpsert { guild, role });
    }

    fn new_role(&mut self) {
        if self.keeps_draft() {
            return;
        }
        let path = format!("/guilds/{}/roles", self.admin.guild);
        let body = json!({"name": "new role", "color": 0, "permissions": "0"});
        self.call(Request::post(path, body), |s, result, _| match result {
            Ok(v) => {
                s.take_role(&v);
                s.admin.role_tab = RoleTab::Display;
                s.open_role(str_of(&v, "id"));
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not create the role: {e}", e = e)),
        });
    }

    pub(super) fn members_key(&self) -> String {
        format!("role members {}", self.admin.role.as_deref().unwrap_or_default())
    }

    pub(super) fn load_role_members(&mut self) {
        let Some(role) = self.admin.role.clone() else { return };
        let key = self.members_key();
        let body = json!({"or_query": {}, "and_query": {"role_ids": {"and_query": [role]}}, "limit": 250});
        self.call(Request::post(format!("/guilds/{}/members-search", self.admin.guild), body), move |s, result, _| _ = s.admin.lists.insert(key, result));
    }

    /// Gives a role to some members, or takes it from one.
    fn change_role_member(&mut self, users: &[String], give: bool) {
        let Some(role) = self.admin.role.clone() else { return };
        let Some(user) = users.first().cloned() else { return };
        let (guild, key) = (self.admin.guild.clone(), self.members_key());
        let request = if give {
            Request::patch(format!("/guilds/{guild}/roles/{role}/members"), json!({"member_ids": users}))
        } else {
            Request::delete(format!("/guilds/{guild}/members/{user}/roles/{role}"))
        };
        self.call(request, move |s, result, _| match result {
            // Discord answers with the members by id. The search takes a while to notice them.
            Ok(v) if give => {
                if let Some(list) = s.admin.lists.get_mut(&key).and_then(|r| r.as_mut().ok()).and_then(|v| v["members"].as_array_mut()) {
                    let new = v.as_object().into_iter().flat_map(|m| m.values()).filter(|m| m["user"].is_object());
                    let new: Vec<Value> = new.filter(|m| list.iter().all(|l| l["member"]["user"]["id"] != m["user"]["id"])).map(|m| json!({"member": m})).collect();
                    list.splice(0..0, new);
                }
                s.load_list(format!("/guilds/{guild}/roles/member-counts"));
            }
            Ok(_) => {
                if let Some(list) = s.admin.lists.get_mut(&key).and_then(|r| r.as_mut().ok()).and_then(|v| v["members"].as_array_mut()) {
                    list.retain(|m| m["member"]["user"]["id"] != user.as_str());
                }
                s.load_list(format!("/guilds/{guild}/roles/member-counts"));
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not change the role's members: {e}", e = e)),
        });
    }

    fn ask_role_member(&mut self, tx: &mut Tx) {
        let fields = vec![Field::text("user", tr("Name or ID"), "")];
        self.open_dialog(Dialog::new(tr("Add Members"), tr("Add"), fields, |s, v, _| {
            let typed = v.text("user").trim_start_matches('@').to_lowercase();
            if typed.is_empty() {
                return s.dialog_error(tr("Write a name."));
            }
            let guild = s.admin.guild.clone();
            if members::is_id(&typed) {
                s.overlays.dialog = None;
                return s.change_role_member(&[typed], true);
            }
            // `members/search` is for bots: Discord locks user accounts that call it.
            let body = json!({"or_query": {}, "and_query": {"usernames": {"or_query": [&typed]}}, "limit": 25});
            s.submit_call(Request::post(format!("/guilds/{guild}/members-search"), body), move |s, found, tx| {
                if found["code"] == members::INDEXING {
                    return s.toast(tr("Discord is still indexing this server. Try again in a minute."));
                }
                let users: Vec<(String, String, bool)> = found["members"].as_array().into_iter().flatten().filter_map(|m| {
                    let user: User = serde_json::from_value(m["member"]["user"].clone()).ok()?;
                    let name = m["member"]["nick"].as_str().unwrap_or(user.display());
                    let label = format!("{name} (@{})", user.username);
                    let exact = user.username.eq_ignore_ascii_case(&typed);
                    Some((user.id, label, exact))
                }).collect();
                if let Some(exact) = users.iter().find(|u| u.2) {
                    return s.change_role_member(&[exact.0.clone()], true);
                }
                if users.is_empty() {
                    return s.toast(tr("No member has that name"));
                }
                // Display names and nicknames can be anyone's, so the choice is ours.
                s.open_dialog(Dialog::new(tr("Add Members"), tr("Add"), vec![Field::checks("users", tr("Members found"), users)], |s, v, _| {
                    if v.many("users").is_empty() {
                        return s.dialog_error(tr("Choose somebody."));
                    }
                    let users = v.many("users").to_vec();
                    s.close_dialog();
                    s.change_role_member(&users, true);
                }), tx);
            });
        }), tx);
    }

    /// `to` says where in the list of ours the role goes, from where it is.
    fn move_role(&mut self, guild: &str, id: &str, to: impl FnOnce(&[&str], usize) -> usize) {
        let mut roles: Vec<(String, i32)> = self.grantable_roles(guild).iter().map(|r| (r.id.clone(), r.position)).collect();
        let Some(at) = roles.iter().position(|r| r.0 == id) else { return };
        let to = to(&roles.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), at);
        if to >= roles.len() || to == at {
            return;
        }
        let role = roles.remove(at);
        roles.insert(to, role);
        let floor = roles.len() as i32;
        let order: Vec<Value> = roles.iter().enumerate().map(|(i, r)| json!({"id": r.0, "position": floor - i as i32})).collect();
        self.call_or_notice(tr("Moving the role"), Request::patch(format!("/guilds/{guild}/roles"), json!(order)));
    }

    pub(super) fn role_items(&self, guild: &str, id: &str) -> Vec<MenuItem> {
        let copy = id.to_owned();
        let mut items = vec![MenuItem::new(tr("Copy role ID"), move |_, tx| tx.copy(copy.clone()))];
        if id != guild && !self.may_edit(guild, id) {
            items.push(MenuItem::locked(tr("Move up"), ""));
            items.push(MenuItem::locked(tr("Move down"), ""));
            items.push(MenuItem::locked(tr("Delete role"), tr("Role is locked because it is your highest ranked role or has a higher rank than it.")));
        } else if id != guild {
            for (name, down) in [(tr("Move up"), false), (tr("Move down"), true)] {
                let (g, id) = (guild.to_owned(), id.to_owned());
                items.push(MenuItem::new(name, move |s, _| s.move_role(&g, &id, |_, at| if down { at + 1 } else { at.wrapping_sub(1) })));
            }
            if self.role_of(guild, id).is_some_and(|r| r.managed) {
                items.push(MenuItem::locked(tr("Delete role"), tr("An app or Discord manages this role.")));
                return items;
            }
            let (path, name, id) = (format!("/guilds/{guild}/roles/{id}"), self.role_of(guild, id).map_or(String::new(), |r| r.name.clone()), id.to_owned());
            items.push(MenuItem::danger(tr("Delete role"), move |s, tx| {
                let (path, id) = (path.clone(), id.clone());
                s.open_dialog(Dialog::confirm(tr("Delete role"), tf!("Delete {name}? Everyone loses it.", name = name), tr("Delete"), move |s, _, _| {
                    let id = id.clone();
                    s.submit_call(Request::delete(path.clone()), move |s, _, _| {
                        if s.admin.role.as_deref() == Some(&id) {
                            s.admin.role = None;
                            s.admin.draft = Draft::default();
                        }
                    });
                }), tx)
            }));
        }
        items
    }

    fn put_permission(&mut self, bit: u64) {
        let now = self.admin.draft.permissions();
        self.admin.draft.put("permissions", (now ^ bit).to_string().into());
    }
}

impl Draft {
    fn permissions(&self) -> u64 {
        self.value("permissions").as_str().and_then(|p| p.parse().ok()).unwrap_or(0)
    }
}

/// A role being dragged to another place in the list.
struct RoleDrag(String);

fn dot(color: u32, size: f32, p: &Pal) -> El {
    el().size(sc(size), sc(size)).radius(sc(size / 2.0)).fill(if color == 0 { p.muted } else { rgb(color) })
}

fn menu_button(guild: &str, id: &str, p: &Pal) -> El {
    let (g, id) = (guild.to_owned(), id.to_owned());
    round(format!("role-more-{id}"), tr("More"), &icons::MORE, p.muted, p, move |s, tx| {
        let at = tx.press_point().map_or(rune::PointerPress { x: 600.0, y: 300.0 }, |p| p.window());
        s.open_menu(at, s.role_items(&g, &id))
    })
}

pub(super) fn roles_view(s: &State, guild: &str, p: &Pal) -> El {
    let mut roles: Vec<_> = s.guilds.info(guild).into_iter().flat_map(|i| &i.roles).collect();
    roles.sort_by_key(|r| -r.position);
    if let Some(open) = s.admin.role.as_deref().and_then(|id| s.role_of(guild, id)) {
        return role_page(s, guild, open, &roles, p);
    }
    let counts = s.admin.lists.get(&format!("/guilds/{guild}/roles/member-counts")).and_then(|r| r.as_ref().ok());
    let typed = s.admin.find.text.to_lowercase();
    let everyone = guild.to_owned();
    let defaults = card(p)
        .key("role-everyone")
        .role("button")
        .label(tr("Default Permissions"))
        .focusable(true)
        .reacts(p.hover)
        .child(
            row()
                .w_full()
                .padding(sc(16.0))
                .gap(sc(16.0))
                .center_y()
                .child(rune::icon(&icons::PEOPLE, sc(24.0)).color(p.muted))
                .child(col().grow(1.0).shrink().gap(sc(2.0)).child(strong(tr("Default Permissions"), p)).child(para(tr("@everyone • applies to all server members"), p)))
                .child(text("›").font(style(20.0, 600.0)).color(p.muted)),
        )
        .on_press(move |s: &mut State| s.open_role(&everyone));
    let listed: Vec<_> = roles.iter().filter(|r| r.id != guild).collect();
    let shown: Vec<_> = listed.iter().filter(|r| r.name.to_lowercase().contains(&typed)).collect();
    let rows = shown.iter().map(|r| {
        let (a, b) = (r.id.clone(), r.id.clone());
        let count = counts.and_then(|c| c[&r.id].as_u64()).map_or(String::new(), |n| n.to_string());
        let ours = s.may_edit(guild, &r.id);
        table_row(format!("role-{}", r.id), p)
            .role("button")
            .label(r.name.clone())
            .focusable(true)
            .child(cell(0.0, row().w_full().gap(sc(10.0)).center_y().child(dot(r.color, 14.0, p)).child(text(r.name.clone()).font(style(16.0, 500.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))))
            .child(cell(70.0, row().gap(sc(4.0)).center_y().child(text(count).font(style(14.0, 500.0)).color(p.muted)).child(rune::icon(&icons::PEOPLE, sc(16.0)).color(p.muted))))
            .child(if ours {
                round(format!("role-edit-{}", r.id), tr("Edit"), &icons::EDIT, p.muted, p, move |s, _| s.open_role(&a))
            } else {
                round(format!("role-edit-{}", r.id), tr("Role is locked because it is your highest ranked role or has a higher rank than it."), &icons::LOCK, p.muted, p, move |s, _| s.open_role(&a))
            })
            .child(menu_button(guild, &r.id, p))
            .on_press(move |s: &mut State| s.open_role(&b))
    });
    let rows = rows.zip(&shown).map(|(line, r)| {
        if !s.may_edit(guild, &r.id) {
            return line;
        }
        let (dragged, here, g) = (r.id.clone(), r.id.clone(), guild.to_owned());
        line.on_drag_payload(move |_: &State| Some(rune::DragPayload::new(RoleDrag(dragged.clone()))))
            .drag_preview_label(r.name.clone())
            .on_payload_drop(move |s: &mut State, payload, _, _| {
                if let Some(RoleDrag(id)) = payload.downcast_ref::<RoleDrag>() {
                    s.move_role(&g, id, |list, at| list.iter().position(|r| *r == here).unwrap_or(at));
                }
            })
    });
    sheet()
        .child(title(tr("Roles"), p))
        .child(para(tr("Use roles to group your server members and assign permissions."), p))
        .child(defaults)
        .child(
            row()
                .w_full()
                .gap(sc(12.0))
                .center_y()
                .child(el().w(0.0).grow(1.0).min_w(0.0).child(find_box(s, tr("Search Roles"), p)))
                .child(primary("role-new", tr("Create Role"), p, |s, _| s.new_role())),
        )
        .child(para(tr("Members use the color of the highest role they have on this list."), p))
        .child(heads(&[(&tf!("Roles — {count}", count = listed.len()), 0.0), (tr("Members"), 158.0)], p))
        .child(divider(p.selected))
        .children(rows)
}

fn role_page(s: &State, guild: &str, open: &crate::model::GuildRole, roles: &[&crate::model::GuildRole], p: &Pal) -> El {
    let everyone = open.id == guild;
    let back = row()
        .w_full()
        .h(sc(32.0))
        .center_y()
        .child(
            el().key("roles-back")
                .role("button")
                .label(tr("Back"))
                .focusable(true)
                .grow(1.0)
                .radius(sc(4.0))
                .reacts(p.hover)
                .child(text(format!("←  {}", tr("Back").to_uppercase())).font(style(14.0, 700.0)).color(p.muted))
                .on_press(|s: &mut State| {
                    if !s.keeps_draft() {
                        s.admin.role = None;
                        s.admin.draft = Draft::default();
                        s.admin.find = TextEdit::default();
                    }
                }),
        )
        .child(icons::icon_button("role-new", tr("Create Role"), &icons::PLUS, false, p, |s, _| s.new_role()));
    let others = roles.iter().map(|r| {
            let on = r.id == open.id;
            let id = r.id.clone();
            let shown = if on && !everyone { s.admin.draft.typed("name").to_owned() } else { r.name.clone() };
            row()
                .key(format!("role-side-{}", r.id))
                .role("tab")
                .label(r.name.clone())
                .a11y_selected(on)
                .focusable(true)
                .w_full()
                .h(sc(34.0))
                .px(sc(10.0))
                .gap(sc(8.0))
                .center_y()
                .radius(sc(4.0))
                .chosen(on, p)
                .child(dot(r.color, 12.0, p))
                .child(text(shown).font(style(14.0, 500.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                .on_press(move |s: &mut State| s.open_role(&id))
    });
    let counts = s.admin.lists.get(&format!("/guilds/{guild}/roles/member-counts")).and_then(|r| r.as_ref().ok());
    let count = counts.and_then(|c| c[&open.id].as_u64()).unwrap_or(0);
    let tabs = [(RoleTab::Display, tr("Display").to_owned()), (RoleTab::Permissions, tr("Permissions").to_owned()), (RoleTab::Members, tf!("Manage Members ({count})", count = count))];
    let tabs = tabs.into_iter().filter(|t| !everyone || t.0 == RoleTab::Permissions).map(|(tab, name)| {
        let on = s.admin.role_tab == tab;
        col()
            .key(format!("role-tab-{tab:?}"))
            .role("tab")
            .label(name.clone())
            .a11y_selected(on)
            .focusable(true)
            .gap(sc(10.0))
            .hover_group()
            .press_scale(0.97)
            .child(text(name).font(style(15.0, 500.0)).color(if on { p.text } else { p.muted }).group_color(p.text))
            .child(el().w_full().h(sc(2.0)).fill(if on { p.blurple } else { Color::TRANSPARENT }).group_fill(if on { p.blurple_hover } else { p.muted }))
            .on_press(move |s: &mut State| {
                s.admin.role_tab = tab;
                s.admin.find = TextEdit::default();
                if tab == RoleTab::Members {
                    s.load_role_members();
                }
            })
    });
    let ours = s.may_edit(guild, &open.id);
    let body = match s.admin.role_tab {
        RoleTab::Display => locked(display(s, p), !ours),
        RoleTab::Permissions => permissions(s, guild, ours, p),
        RoleTab::Members => role_members(s, open, ours, p),
    };
    let main = sheet()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .child(
            row()
                .w_full()
                .h(sc(32.0))
                .center_y()
                .child(text(tf!("Edit role — {name}", name = open.name).to_uppercase()).font(style(14.0, 700.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                .child(menu_button(guild, &open.id, p)),
        )
        .child(
            col()
                .w_full()
                .child(row().w_full().flex_wrap().gaps(sc(8.0), sc(if room(s) < 480.0 { 12.0 } else { 24.0 })).children(tabs))
                .child(divider(p.selected)),
        )
        .children((!ours).then(|| lock_note(tr("Role is locked because it is your highest ranked role or has a higher rank than it."), p)))
        .child(body);
    if room(s) < 600.0 {
        // No room for the list beside it: only the way back stays.
        return col().w_full().gap(sc(12.0)).child(back).child(row().w_full().child(main));
    }
    let side = col().w(sc(180.0)).gap(sc(4.0)).child(back).children(others);
    row().w_full().gap(sc(24.0)).child(side).child(main)
}

fn display(s: &State, p: &Pal) -> El {
    let d = &s.admin.draft;
    let now = d.typed("hex").trim().to_lowercase();
    let color = people::profile::parse_color(&now).map_or(p.muted, rgb);
    let swatch = |key: String, name: String, w: f32, h: f32, fill: Color, on: bool, hex: &'static str| {
        el().key(key)
            .role("radio")
            .label(name)
            .a11y_selected(on)
            .focusable(true)
            .size(sc(w), sc(h))
            .center()
            .radius(sc(4.0))
            .fill(fill)
            .swells()
            .children(on.then(|| text("✓").font(style(if w > 30.0 { 22.0 } else { 12.0 }, 700.0)).color(Color::WHITE)))
            .on_press(move |s: &mut State| s.admin.draft.type_in("hex", hex))
    };
    let small = SWATCHES.chunks(10).map(|line| {
        row().gap(sc(8.0)).children(line.iter().map(|h| swatch(format!("swatch-{h}"), tf!("Colour {hex}", hex = h), 20.0, 20.0, c(h), now == *h, h)))
    });
    let custom = !now.is_empty() && !SWATCHES.contains(&now.as_str());
    let colors = row()
        .w_full()
        .flex_wrap()
        .gap(sc(10.0))
        .child(swatch("swatch-default".into(), tr("Default").into(), 60.0, 48.0, c("#99aab5"), now.is_empty(), ""))
        .child(
            el().size(sc(60.0), sc(48.0))
                .center()
                .radius(sc(4.0))
                .border(1.0, p.muted)
                .fill(if custom { color } else { Color::TRANSPARENT })
                .children(custom.then(|| text("✓").font(style(22.0, 700.0)).color(Color::WHITE))),
        )
        .child(col().gap(sc(8.0)).children(small));
    let me = s.session.me.clone().unwrap_or_default();
    let sample = |fill: Color, words: Color| {
        row()
            .w_full()
            .padding(sc(16.0))
            .gap(sc(16.0))
            .center_y()
            .fill(fill)
            .child(avatar(s, me.display(), &me.id, 40.0, me.avatar_url(), p))
            .child(
                col()
                    .gap(sc(2.0))
                    .child(text(me.display().to_owned()).font(style(16.0, 600.0)).color(if now.is_empty() { words } else { color }))
                    .child(text(tr("rocks are really old")).font(style(16.0, 400.0)).color(words)),
            )
    };
    let (hoist, mention) = (d.on("hoist"), d.on("mentionable"));
    sheet()
        .child(part(tr("Role name"), "", p, input(s, "name", tr("Role name"), p)).children(fault(s, "name", p)))
        .child(rule(p))
        .child(part(tr("Role color"), tr("Members use the color of the highest role they have on the roles list."), p, colors))
        .child(part(tr("Custom color"), "", p, input(s, "hex", tr("Custom color"), p).placeholder("#99aab5", p.muted)).children(fault(s, "hex", p)))
        .children(role_icon(s, p))
        .child(col().w_full().radius(sc(4.0)).border(1.0, p.hover).child(sample(Color::WHITE, c("#313338"))).child(sample(c("#313338"), c("#dbdee1"))))
        .child(rule(p))
        .child(switch_row("role-hoist", tr("Display role members separately from online members"), "", hoist, p, move |s, _| s.admin.draft.put("hoist", (!hoist).into())))
        .child(rule(p))
        .child(switch_row(
            "role-mention",
            tr("Allow anyone to @mention this role"),
            tr("Note: Members with the \"Mention @everyone, @here, and All Roles\" permission will always be able to ping this role."),
            mention,
            p,
            move |s, _| s.admin.draft.put("mentionable", (!mention).into()),
        ))
}

/// The picture or emoji next to the names of the role's members, which boosts unlock.
fn role_icon(s: &State, p: &Pal) -> Option<El> {
    let path = format!("/guilds/{}", s.admin.guild);
    let server = s.admin.lists.get(&path)?.as_ref().ok()?;
    if !has_feature(server, "ROLE_ICONS") {
        return None;
    }
    let d = &s.admin.draft;
    let (picture, emoji) = (d.value("icon").as_str(), d.value("unicode_emoji").as_str());
    let now = match (emoji, picture) {
        (Some(e), _) => e.to_owned(),
        (None, Some(data)) if data.starts_with("data:") => tr("A new picture").to_owned(),
        (None, Some(_)) => tr("A picture").to_owned(),
        (None, None) => tr("None").to_owned(),
    };
    let tools = row()
        .gap(sc(8.0))
        .center_y()
        .child(text(now).font(style(16.0, 500.0)).color(p.text))
        .child(button("role-icon-picture", tr("Choose a picture"), Tone::Plain, p, |s, tx| {
            s.pick_image(tr("Choose a role icon"), tx, |s, data, _| {
                s.admin.draft.put("icon", data.into());
                s.admin.draft.put("unicode_emoji", Value::Null);
            })
        }))
        .child(button("role-icon-emoji", tr("Use an emoji"), Tone::Plain, p, |s, tx| {
            s.open_dialog(Dialog::new(tr("Role icon"), tr("Done"), vec![Field::text("emoji", tr("Emoji"), "")], |s, v, _| {
                let typed = v.text("emoji");
                let glyph = crate::emoji::by_name(typed.trim_matches(':')).map_or(typed, |e| e.glyph).to_owned();
                if glyph.is_empty() || glyph.is_ascii() {
                    return s.dialog_error(tr("Write an emoji, or its name like :star:."));
                }
                s.admin.draft.put("icon", Value::Null);
                s.admin.draft.put("unicode_emoji", glyph.into());
                s.close_dialog();
            }), tx)
        }))
        .children((picture.is_some() || emoji.is_some()).then(|| {
            button("role-icon-none", tr("Remove"), Tone::Plain, p, |s, _| {
                s.admin.draft.put("icon", Value::Null);
                s.admin.draft.put("unicode_emoji", Value::Null);
            })
        }));
    Some(part(tr("Role icon"), tr("Shown next to the names of its members."), p, tools))
}

fn permissions(s: &State, guild: &str, ours: bool, p: &Pal) -> El {
    let mine = s.powers(guild);
    let now = s.admin.draft.permissions();
    let typed = s.admin.find.text.to_lowercase();
    let lacking = ours && GROUPS.iter().flat_map(|g| g.1).any(|b| mine & b.0 == 0);
    let mut out = sheet()
        .child(find_box(s, tr("Search permissions"), p))
        .children(lacking.then(|| lock_note(tr("You can't change the dimmed permissions, as you don't have them yourself."), p)));
    if typed.is_empty() && ours {
        // Only what we could give is ours to take.
        let kept = now & !mine;
        out = out.child(row().w_full().justify_end().child(link("permissions-clear", tr("Clear permissions"), p.link, move |s, _| s.admin.draft.put("permissions", kept.to_string().into()))));
    }
    for (group, list) in GROUPS {
        let found: Vec<_> = list.iter().filter(|b| tr(b.1).to_lowercase().contains(&typed)).collect();
        if found.is_empty() {
            continue;
        }
        out = out.child(field_label(tr(group), p));
        for &&(bit, name, hint) in &found {
            let line = switch_row(format!("permission-{bit}"), tr(name), tr(hint), now & bit != 0, p, move |s, _| s.put_permission(bit));
            out = out.child(locked(line, !ours || mine & bit == 0)).child(divider(p.selected));
        }
    }
    out
}

fn role_members(s: &State, open: &crate::model::GuildRole, ours: bool, p: &Pal) -> El {
    let managed = ours && open.managed;
    let ours = ours && !managed;
    let key = s.members_key();
    let head = row()
        .w_full()
        .gap(sc(12.0))
        .center_y()
        .child(el().w(0.0).grow(1.0).min_w(0.0).child(find_box(s, tr("Search Members"), p)))
        .children(ours.then(|| primary("role-member-add", tr("Add Members"), p, |s, tx| s.ask_role_member(tx))));
    let out = sheet().child(head).children(managed.then(|| lock_note(tr("An app or Discord manages this role. Nobody can be given it or lose it here."), p)));
    if let Some(note) = waiting(s, &key, p) {
        return out.child(note);
    }
    let typed = s.admin.find.text.to_lowercase();
    let list: Vec<&Value> = s.admin.lists[&key].as_ref().ok().and_then(|v| v["members"].as_array()).into_iter().flatten().map(|m| &m["member"]["user"]).collect();
    if list.is_empty() {
        return out.child(para(tr("No members were found."), p));
    }
    out.children(list.into_iter().filter(|u| str_of(u, "username").contains(&typed) || str_of(u, "global_name").to_lowercase().contains(&typed)).map(|u| {
        let id = str_of(u, "id").to_owned();
        table_row(format!("role-member-{id}"), p)
            .child(cell(0.0, row().w_full().gap(sc(8.0)).center_y().child(person(s, u, 24.0, p)).child(text(str_of(u, "username").to_owned()).font(style(13.0, 400.0)).color(p.muted).w(0.0).grow(1.0).min_w(0.0).max_lines(1))))
            .children(ours.then(|| round(format!("role-member-remove-{id}"), tr("Remove"), &icons::DELETE, p.muted, p, move |s, _| s.change_role_member(std::slice::from_ref(&id), false))))
    }))
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::super::testing::with_role;
    use super::*;

    #[test]
    fn a_role_saves_only_its_changes_and_keeps_permissions_we_cannot_grant() {
        let (mut s, mut rx) = calls::state();
        with_role(&mut s, perm::MANAGE_ROLES | perm::KICK_MEMBERS);
        for r in s.guilds.info_mut("100").unwrap().roles.iter_mut().filter(|r| r.id == "2") {
            r.permissions = perm::BAN_MEMBERS;
        }
        s.admin.guild = "100".into();
        s.admin.tab = Tab::Roles;
        s.open_role("2");
        assert!(!s.admin.draft.dirty());
        s.put_permission(perm::KICK_MEMBERS);
        s.save_draft();
        let (_, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PATCH", "/guilds/100/roles/2"));
        assert_eq!(r.body.unwrap(), json!({"permissions": (perm::BAN_MEMBERS | perm::KICK_MEMBERS).to_string()}));
        s.move_role("100", "2", |_, at| at + 1);
        assert!(calls::next_call(&mut rx).is_none(), "nothing is below it");
    }

    #[test]
    fn members_are_added_by_exact_username_or_by_choosing_among_names() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        with_role(&mut s, perm::MANAGE_ROLES);
        s.admin.guild = "100".into();
        s.admin.role = Some("2".into());
        let key = s.members_key();
        s.admin.lists.insert(key.clone(), Ok(json!({"members": []})));
        let mut search = |s: &mut State, typed: &str| {
            s.ask_role_member(&mut tx);
            if let Some(d) = &mut s.overlays.dialog { d.fields[0] = Field::text("user", "", typed) }
            s.submit_dialog(&mut tx);
            let (id, _) = calls::next_call(&mut rx).unwrap();
            s.answer_call(id, Ok(json!({"members": [{"member": {"nick": "Bobby", "user": {"id": "9", "username": "bob"}}}]})), &mut tx);
            if s.overlays.dialog.is_some() {
                s.submit_dialog(&mut tx);
                assert!(calls::next_call(&mut rx).is_none(), "nobody is chosen yet");
                s.close_dialog();
                return;
            }
            let (id, r) = calls::next_call(&mut rx).unwrap();
            assert_eq!((r.method, r.path.as_str(), r.body), ("PATCH", "/guilds/100/roles/2/members", Some(json!({"member_ids": ["9"]}))));
            s.answer_call(id, Ok(json!({"9": {"user": {"id": "9", "username": "bob"}}})), &mut tx);
            while calls::next_call(&mut rx).is_some() {}
        };
        search(&mut s, "bobby");
        search(&mut s, "@Bob");
        assert_eq!(s.admin.lists[&key].as_ref().unwrap()["members"][0]["member"]["user"]["id"], "9", "shown at once");
    }

    #[test]
    fn a_colour_is_checked_and_sent_as_a_number() {
        let changes = |hex: Value| json!({"hex": hex}).as_object().unwrap().clone();
        assert_eq!(role_body(changes("#0000ff".into())).unwrap()["color"], 255);
        assert_eq!(role_body(changes(Value::Null)).unwrap()["color"], 0);
        assert!(role_body(changes("blue".into())).is_err());
    }
}
