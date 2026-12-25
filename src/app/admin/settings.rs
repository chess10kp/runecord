//! The server settings page.

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Tab {
    #[default]
    Overview,
    Channels,
    Roles,
    Emoji,
    Stickers,
    Invites,
    Webhooks,
    AutoMod,
    Bans,
    Log,
}

/// Each tab, its name and any permission that opens it.
const TABS: [(Tab, &str, u64); 10] = [
    (Tab::Overview, "Overview", perm::MANAGE_GUILD),
    (Tab::Channels, "Channels", perm::MANAGE_CHANNELS),
    (Tab::Roles, "Roles", perm::MANAGE_ROLES),
    (Tab::Emoji, "Emoji", perm::MANAGE_GUILD_EXPRESSIONS),
    (Tab::Stickers, "Stickers", perm::MANAGE_GUILD_EXPRESSIONS),
    (Tab::Invites, "Invites", perm::MANAGE_GUILD),
    (Tab::Webhooks, "Webhooks", perm::MANAGE_WEBHOOKS),
    (Tab::AutoMod, "AutoMod", perm::MANAGE_GUILD),
    (Tab::Bans, "Bans", perm::BAN_MEMBERS),
    (Tab::Log, "Audit log", perm::VIEW_AUDIT_LOG),
];

/// Where a tab's list comes from.
fn source(tab: Tab, guild: &str) -> Option<String> {
    Some(match tab {
        Tab::Overview => format!("/guilds/{guild}"),
        Tab::Channels | Tab::Roles => return None,
        Tab::Emoji => format!("/guilds/{guild}/emojis"),
        Tab::Stickers => format!("/guilds/{guild}/stickers"),
        Tab::Invites => format!("/guilds/{guild}/invites"),
        Tab::Webhooks => format!("/guilds/{guild}/webhooks"),
        Tab::AutoMod => format!("/guilds/{guild}/auto-moderation/rules"),
        Tab::Bans => log::bans_path(guild),
        Tab::Log => log::log_path(guild),
    })
}

impl State {
    pub(super) fn settings_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        let powers = self.powers(guild);
        let g = guild.to_owned();
        let first = self.channels.get(guild).into_iter().flatten().find(|c| {
            c.is_textual() && powers != 0 && self.can(&c.id, perm::CREATE_INSTANT_INVITE)
        });
        if let Some(id) = first.map(|c| c.id.clone()) {
            items.push(MenuItem::new(tr("Invite people"), move |s, tx| s.ask_invite(&id, tx)));
        }
        if let Some(tab) = TABS.iter().find(|t| powers & t.2 != 0).map(|t| t.0) {
            items.push(MenuItem::new(tr("Server settings"), move |s, _| {
                s.open_tab(&g, tab);
                let g = g.clone();
                s.open_page(tr("Server settings"), move |s, p| page(s, &g, p));
            }));
        }
    }

    fn open_tab(&mut self, guild: &str, tab: Tab) {
        self.admin.tab = tab;
        if let Some(path) = source(tab, guild) {
            self.load_list(path);
        }
    }

    fn edit_overview(&mut self, guild: &str, tx: &mut Tx) {
        let path = format!("/guilds/{guild}");
        let Some(Ok(g)) = self.admin.lists.get(&path) else { return };
        let n = |k: &str| g[k].as_u64().unwrap_or(0).to_string();
        let channels = |voice: bool| {
            let list = self.channels.get(guild).into_iter().flatten();
            let named = list.filter(move |c| if voice { c.is_voice() } else { c.kind == 0 }).map(|c| (c.id.clone(), c.title()));
            std::iter::once((String::new(), tr("None").to_owned())).chain(named).collect::<Vec<_>>()
        };
        let fields = vec![
            Field::text("name", tr("Server name"), str_of(g, "name")),
            Field::area("description", tr("Description"), str_of(g, "description")),
            Field::choice("verification", tr("Before talking, new members need"), [
                ("0", tr("Nothing")),
                ("1", tr("A verified email")),
                ("2", tr("An account over 5 minutes old")),
                ("3", tr("10 minutes in the server")),
                ("4", tr("A verified phone")),
            ], &n("verification_level")),
            Field::choice("notify", tr("Notify members about"), [("0", tr("All messages")), ("1", tr("Only mentions"))], &n("default_message_notifications")),
            Field::choice("filter", tr("Scan pictures from"), [("0", tr("Nobody")), ("1", tr("Members without a role")), ("2", tr("Everyone"))], &n("explicit_content_filter")),
            Field::choice("system", tr("Announce joins and boosts in"), channels(false), str_of(g, "system_channel_id")),
            Field::choice("afk", tr("Move idle people in voice to"), channels(true), str_of(g, "afk_channel_id")),
            Field::choice("afk_after", tr("After"), [("60", tr("1 minute")), ("300", tr("5 minutes")), ("900", tr("15 minutes")), ("1800", tr("30 minutes")), ("3600", tr("1 hour"))], &n("afk_timeout")),
        ];
        self.open_dialog(Dialog::new(tr("Edit server"), tr("Save"), fields, move |s, v, _| {
            let name = v.text("name").trim();
            if !(2..=100).contains(&name.chars().count()) {
                return s.dialog_error(tr("A server name has 2 to 100 characters."));
            }
            let number = |k: &str| v.text(k).parse::<u64>().unwrap_or(0);
            let id = |k: &str| Some(v.text(k).to_owned()).filter(|c| !c.is_empty());
            let body = json!({
                "name": name,
                "description": Some(v.text("description").trim()).filter(|d| !d.is_empty()),
                "verification_level": number("verification"),
                "default_message_notifications": number("notify"),
                "explicit_content_filter": number("filter"),
                "system_channel_id": id("system"),
                "afk_channel_id": id("afk"),
                "afk_timeout": number("afk_after"),
            });
            s.submit_to_list(Request::patch(path.clone(), body), &path);
        }), tx);
    }

    fn ask_transfer(&mut self, guild: &str, tx: &mut Tx) {
        let fields = vec![
            Field::note(tr("The new owner can do anything, including removing you. Only they can give it back.")),
            Field::text("user", tr("New owner's username"), ""),
        ];
        let g = guild.to_owned();
        self.open_dialog(Dialog::new(tr("Transfer the server"), tr("Transfer"), fields, move |s, v, _| {
            let typed = v.text("user").trim().trim_start_matches('@').to_lowercase();
            let listed = s.members.get(&g).into_iter().flatten().filter_map(|i| match i {
                MemberItem::Member { user, .. } => Some(user),
                MemberItem::Group { .. } => None,
            });
            let found = s.search.members.get(&g).into_iter().flat_map(|m| m.values());
            let user = listed.chain(found).find(|u| u.username.to_lowercase() == typed && !u.bot).map(|u| u.id.clone());
            let Some(user) = user.filter(|u| !s.is_me(u)) else {
                s.look_up_members(&typed);
                return s.dialog_error(tr("No such member yet: check the username and try again in a moment."));
            };
            s.submit_call(Request::patch(format!("/guilds/{g}"), json!({"owner_id": user})), |s, _, _| s.toast(tr("Server transferred")));
        }).danger(), tx);
    }

    fn ask_delete_server(&mut self, guild: &str, tx: &mut Tx) {
        let name = self.guilds.iter().find(|x| x.id == guild).map_or(String::new(), |x| x.name.clone());
        let g = guild.to_owned();
        let fields = vec![Field::note(tf!("This deletes {name} and everything in it, for everyone.", name = name)), Field::text("name", tr("Type its name to confirm"), "")];
        self.open_dialog(Dialog::new(tr("Delete the server"), tr("Delete"), fields, move |s, v, _| {
            if v.text("name").trim() != name {
                return s.dialog_error(tr("That isn't the server's name."));
            }
            s.submit_call(Request::delete(format!("/guilds/{g}")), |s, _, _| s.close_page());
        }).danger(), tx);
    }

    fn add_emoji(&mut self, guild: &str, tx: &mut Tx) {
        let path = format!("/guilds/{guild}/emojis");
        self.pick_image(tr("Choose an emoji picture (up to 256 KB)"), tx, move |s, image, tx| {
            let fields = vec![Field::text("name", tr("Name, used as :name:"), "")];
            s.open_dialog(Dialog::new(tr("Add emoji"), tr("Add"), fields, move |s, v, _| {
                let name = v.text("name").trim().trim_matches(':').to_owned();
                if !valid_emoji_name(&name) {
                    return s.dialog_error(tr("Use 2 to 32 letters, digits or underscores."));
                }
                s.submit_to_list(Request::post(path.clone(), json!({"name": name, "image": image})), &path);
            }), tx);
        });
    }

    fn add_sticker(&mut self, guild: &str, tx: &mut Tx) {
        let path = format!("/guilds/{guild}/stickers");
        let options = FileDialogOptions {
            title: tr("Choose a sticker (320 × 320, up to 512 KB)").into(),
            filters: vec![(tr("Stickers").into(), ["png", "gif", "json"].map(String::from).to_vec())],
            ..Default::default()
        };
        tx.open_files(options, move |s: &mut State, result, tx| {
            let file = match result {
                Ok(paths) => paths.and_then(|p| p.into_iter().next()),
                Err(e) => return s.notice = Some(tf!("File picker failed: {e}", e = e)),
            };
            let Some(file) = file else { return };
            let fields = vec![
                Field::text("name", tr("Name"), ""),
                Field::text("description", tr("Description"), ""),
                Field::text("tags", tr("Matching emoji, like 😀"), ""),
            ];
            s.open_dialog(Dialog::new(tr("Add sticker"), tr("Add"), fields, move |s, v, _| {
                let (name, tags) = (v.text("name").trim(), v.text("tags").trim());
                if !(2..=30).contains(&name.chars().count()) || tags.is_empty() {
                    return s.dialog_error(tr("Give it a name of 2 to 30 characters and a matching emoji."));
                }
                let mut request = Request::post(path.clone(), json!({"name": name, "description": v.text("description").trim(), "tags": tags}));
                let kind = match file.extension().and_then(|e| e.to_str()) {
                    Some("gif") => "image/gif",
                    Some("json") => "application/json",
                    _ => "image/png",
                };
                request.form = true;
                request.files.push(UploadFile {
                    source: FileSource::Path(file.clone()),
                    filename: file.file_name().map_or_else(|| "sticker".into(), |n| n.to_string_lossy().into_owned()),
                    content_type: kind.into(),
                });
                s.submit_to_list(request, &path);
            }), tx);
        });
    }

    /// Renames something with one text field.
    fn rename_in_list(&mut self, title: &str, now: &str, path: String, list: String, check: fn(&str) -> bool, tx: &mut Tx) {
        let fields = vec![Field::text("name", tr("Name"), now)];
        self.open_dialog(Dialog::new(title, tr("Save"), fields, move |s, v, _| {
            let name = v.text("name").trim();
            if !check(name) {
                return s.dialog_error(tr("That name can't be used."));
            }
            s.submit_to_list(Request::patch(path.clone(), json!({"name": name})), &list);
        }), tx);
    }

    fn edit_webhook(&mut self, guild: &str, old: Option<&Value>, tx: &mut Tx) {
        let list = self.channels.get(guild).into_iter().flatten().filter(|c| matches!(c.kind, 0 | 5 | 15));
        let channels: Vec<(String, String)> = list.map(|c| (c.id.clone(), format!("#{}", c.title()))).collect();
        let at = old.map_or("", |o| str_of(o, "channel_id"));
        let fields = vec![Field::text("name", tr("Name"), old.map_or("runecord", |o| str_of(o, "name"))), Field::choice("channel", tr("Posts in"), channels, at)];
        let (id, reload) = (old.map(|o| str_of(o, "id").to_owned()), format!("/guilds/{guild}/webhooks"));
        self.open_dialog(Dialog::new(if id.is_some() { tr("Edit webhook") } else { tr("New webhook") }, tr("Save"), fields, move |s, v, _| {
            let (name, channel) = (v.text("name").trim(), v.text("channel"));
            if name.is_empty() {
                return s.dialog_error(tr("Name the webhook."));
            }
            let request = match &id {
                Some(id) => Request::patch(format!("/webhooks/{id}"), json!({"name": name, "channel_id": channel})),
                None => Request::post(format!("/channels/{channel}/webhooks"), json!({"name": name})),
            };
            s.submit_to_list(request, &reload);
        }), tx);
    }

    fn edit_rule(&mut self, guild: &str, old: Option<&Value>, tx: &mut Tx) {
        let o = old.cloned().unwrap_or(Value::Null);
        let kind = o["trigger_type"].as_u64().unwrap_or(1);
        let meta = o["trigger_metadata"].clone();
        let action = |t: u64| o["actions"].as_array().into_iter().flatten().find(|a| a["type"] == t);
        let words = |k: &str| {
            let list = meta[k].as_array().into_iter().flatten();
            list.filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
        };
        let mut fields = vec![Field::text("name", tr("Name"), str_of(&o, "name")), Field::toggle("on", tr("On"), o["enabled"] != false)];
        if old.is_none() {
            fields.push(Field::choice("kind", tr("Watch for"), KINDS.map(|k| (k.0.to_string(), tr(k.1))), "1"));
        }
        let new = old.is_none();
        if new || kind == 1 || kind == 6 {
            fields.push(Field::area("words", tr("Words, separated by commas (* matches anything)"), &words("keyword_filter")));
        }
        if new || kind == 4 {
            let on = |n: u64| meta["presets"].as_array().is_some_and(|p| p.contains(&json!(n)));
            let presets = [(1, tr("Swearing")), (2, tr("Sexual content")), (3, tr("Slurs"))];
            fields.push(Field::checks("presets", tr("Ready-made word lists"), presets.iter().map(|p| (p.0.to_string(), p.1.to_owned(), on(p.0))).collect()));
        }
        if new || matches!(kind, 1 | 4 | 6) {
            fields.push(Field::area("allowed", tr("Always allowed words, separated by commas"), &words("allow_list")));
        }
        if new || kind == 5 {
            fields.push(Field::text("mentions", tr("Most mentions in a message"), &meta["mention_total_limit"].as_u64().unwrap_or(20).to_string()));
        }
        let alerts = self.channels.get(guild).into_iter().flatten().filter(|c| c.kind == 0).map(|c| (c.id.clone(), format!("#{}", c.title())));
        let alerts: Vec<(String, String)> = std::iter::once((String::new(), tr("Nowhere").to_owned())).chain(alerts).collect();
        let alert = action(2).map_or("", |a| str_of(&a["metadata"], "channel_id")).to_owned();
        fields.push(Field::toggle("block", tr("Block the message"), new || action(1).is_some()));
        fields.push(Field::choice("alert", tr("Send an alert in"), alerts, &alert));
        let timeout = action(3).and_then(|a| a["metadata"]["duration_seconds"].as_u64()).unwrap_or(0).to_string();
        fields.push(Field::choice("timeout", tr("Time them out (word and mention rules)"), [("0", tr("No")), ("60", tr("1 minute")), ("300", tr("5 minutes")), ("3600", tr("1 hour")), ("86400", tr("1 day"))], &timeout));
        let base = format!("/guilds/{guild}/auto-moderation/rules");
        let id = (!new).then(|| str_of(&o, "id").to_owned());
        self.open_dialog(Dialog::new(if new { tr("New AutoMod rule") } else { tr("Edit AutoMod rule") }, tr("Save"), fields, move |s, v, _| {
            let kind = if new { v.text("kind").parse().unwrap_or(1) } else { kind };
            let split = |k: &str| v.text(k).split([',', '\n']).map(str::trim).filter(|w| !w.is_empty()).map(str::to_owned).collect::<Vec<_>>();
            // Parts of the rule this form doesn't show are sent back as they were.
            let mut m = if meta.is_object() { meta.clone() } else { json!({}) };
            match kind {
                1 | 6 => {
                    m["keyword_filter"] = json!(split("words"));
                    m["allow_list"] = json!(split("allowed"));
                    let patterns = m["regex_patterns"].as_array().is_some_and(|p| !p.is_empty());
                    if split("words").is_empty() && !patterns {
                        return s.dialog_error(tr("Add at least one word."));
                    }
                }
                4 => {
                    m["presets"] = json!(v.many("presets").iter().filter_map(|p| p.parse::<u64>().ok()).collect::<Vec<_>>());
                    m["allow_list"] = json!(split("allowed"));
                    if v.many("presets").is_empty() {
                        return s.dialog_error(tr("Choose at least one word list."));
                    }
                }
                5 => match v.text("mentions").trim().parse::<u64>() {
                    Ok(n) if (1..=50).contains(&n) => m["mention_total_limit"] = n.into(),
                    _ => return s.dialog_error(tr("The most mentions is a number from 1 to 50.")),
                },
                _ => {}
            }
            let mut actions = Vec::new();
            // A profile can't be blocked like a message: its owner is kept from talking.
            if v.on("block") {
                actions.push(json!({"type": if kind == 6 { 4 } else { 1 }}));
            }
            if !v.text("alert").is_empty() {
                actions.push(json!({"type": 2, "metadata": {"channel_id": v.text("alert")}}));
            }
            let seconds: u64 = v.text("timeout").parse().unwrap_or(0);
            if seconds > 0 && matches!(kind, 1 | 5) {
                actions.push(json!({"type": 3, "metadata": {"duration_seconds": seconds}}));
            }
            if actions.is_empty() {
                return s.dialog_error(tr("Choose what the rule does."));
            }
            let name = v.text("name").trim();
            if name.is_empty() {
                return s.dialog_error(tr("Name the rule."));
            }
            let mut body = json!({"name": name, "enabled": v.on("on"), "actions": actions, "trigger_metadata": m});
            let request = match &id {
                Some(id) => Request::patch(format!("{base}/{id}"), body),
                None => {
                    body["trigger_type"] = kind.into();
                    body["event_type"] = json!(if kind == 6 { 2 } else { 1 });
                    Request::post(base.clone(), body)
                }
            };
            s.submit_to_list(request, &base);
        }), tx);
    }
}

const KINDS: [(u64, &str); 5] = [(1, "Words you choose"), (4, "Ready-made word lists"), (3, "Spam"), (5, "Too many mentions"), (6, "Words in profiles")];

fn valid_emoji_name(name: &str) -> bool {
    (2..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn page(s: &State, guild: &str, p: &Pal) -> El {
    let powers = s.powers(guild);
    let tabs = TABS.iter().filter(|t| powers & t.2 != 0).map(|&(tab, name, _)| {
        let on = s.admin.tab == tab;
        let name = tr(name);
        let g = guild.to_owned();
        el().key(format!("server-tab-{tab:?}"))
            .role("tab")
            .label(name)
            .a11y_selected(on)
            .focusable(true)
            .w_full()
            .h(sc(34.0))
            .px(sc(10.0))
            .center_y()
            .radius(sc(4.0))
            .fill(if on { p.selected } else { Color::TRANSPARENT })
            .hover(p.hover)
            .child(text(name).font(style(14.0, 500.0)).color(if on { p.text } else { p.muted }))
            .on_press(move |s: &mut State| s.open_tab(&g, tab))
    });
    let body = match s.admin.tab {
        Tab::Overview => overview(s, guild, p),
        Tab::Channels => channels::channels_view(s, guild, p),
        Tab::Roles => roles::roles_view(s, guild, p),
        Tab::Emoji => emoji(s, guild, p),
        Tab::Stickers => stickers(s, guild, p),
        Tab::Invites => invites(s, guild, p),
        Tab::Webhooks => webhooks(s, guild, p),
        Tab::AutoMod => automod(s, guild, p),
        Tab::Bans => log::bans_view(s, guild, p),
        Tab::Log => log::log_view(s, guild, p),
    };
    row()
        .w_full()
        .gap(sc(20.0))
        .child(col().w(sc(150.0)).gap(sc(2.0)).children(tabs))
        .child(col().grow(1.0).shrink().child(body))
}

/// A list tab: a button that adds, then the rows.
fn listing(s: &State, path: &str, empty: &str, add: Option<El>, p: &Pal, view: impl Fn(&Value) -> El) -> El {
    let out = col().w_full().gap(sc(6.0)).children(add.map(|b| row().child(b)));
    match rows(s, path, empty, p) {
        Ok(list) => out.children(list.into_iter().map(view)),
        Err(note) => out.child(note),
    }
}

fn overview(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}");
    let note = |t: String| text(t).font(style(14.0, 400.0)).color(p.muted).w_full().wrap();
    let g = match s.admin.lists.get(&path) {
        None => return note(tr("Loading…").into()),
        Some(Err(e)) => return note(tf!("Could not load the server: {e}", e = e)),
        Some(Ok(g)) => g,
    };
    let (a, b) = (guild.to_owned(), path.clone());
    let mut actions = vec![
        button("server-edit", tr("Edit"), Tone::Primary, p, move |s, tx| s.edit_overview(&a, tx)),
        button("server-icon", tr("Change icon"), Tone::Plain, p, move |s, tx| {
            let path = b.clone();
            s.pick_image(tr("Choose a server icon"), tx, move |s, data, _| s.change_list(Request::patch(path.clone(), json!({"icon": data})), &path))
        }),
    ];
    if g["icon"].is_string() {
        actions.push(button("server-icon-remove", tr("Remove icon"), Tone::Plain, p, move |s, _| s.change_list(Request::patch(path.clone(), json!({"icon": null})), &path)));
    }
    let mut out = col()
        .w_full()
        .gap(sc(12.0))
        .child(text(str_of(g, "name").to_owned()).font(style(22.0, 700.0)).color(p.text))
        .children(g["description"].as_str().map(|d| note(d.to_owned())))
        .child(row().gap(sc(8.0)).children(actions));
    if g["owner_id"].as_str().is_some_and(|o| s.is_me(o)) {
        let (a, b) = (guild.to_owned(), guild.to_owned());
        out = out.child(divider(p.edge)).child(
            row()
                .gap(sc(8.0))
                .child(button("server-transfer", tr("Transfer ownership"), Tone::Danger, p, move |s, tx| s.ask_transfer(&a, tx)))
                .child(button("server-delete", tr("Delete server"), Tone::Danger, p, move |s, tx| s.ask_delete_server(&b, tx))),
        );
    }
    out
}

/// "Rename" and "Delete" for a named entry of a list.
fn entry_actions(list: &str, what: &'static str, v: &Value, check: fn(&str) -> bool, p: &Pal) -> Vec<El> {
    let (id, name) = (str_of(v, "id"), str_of(v, "name").to_owned());
    let path = format!("{list}/{id}");
    let (a, b, c, d) = (path.clone(), list.to_owned(), list.to_owned(), name.clone());
    vec![
        button(format!("rename-{id}"), tr("Rename"), Tone::Plain, p, move |s, tx| s.rename_in_list(tr("Rename"), &name, a.clone(), b.clone(), check, tx)),
        button(format!("delete-{id}"), tr("Delete"), Tone::Plain, p, move |s, tx| s.ask_delete(what, tf!("Delete {d}?", d = d), Request::delete(path.clone()), &c, tx)),
    ]
}

fn emoji(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/emojis");
    let g = guild.to_owned();
    let add = button("emoji-add", tr("Add emoji"), Tone::Primary, p, move |s, tx| s.add_emoji(&g, tx));
    listing(s, &path, tr("No emoji yet."), Some(add), p, |e| {
        let by = e["user"]["username"].as_str().map_or(String::new(), |u| tf!("Added by {u}", u = u));
        let picture: Option<Emoji> = serde_json::from_value(e.clone()).ok();
        let url = picture.and_then(|e| e.image_url());
        let frame = el().size(sc(32.0), sc(32.0));
        let frame = match url.as_ref().and_then(|u| s.images.get(u)) {
            Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => frame,
        };
        let frame = match url {
            Some(u) => composing::emoji::wanting(frame, u),
            None => frame,
        };
        let entry = line(format!("emoji-{}", str_of(e, "id")), &format!(":{}:", str_of(e, "name")), &by, p, entry_actions(&path, tr("Delete emoji"), e, valid_emoji_name, p));
        row().w_full().gap(sc(8.0)).center_y().child(frame).child(entry.grow(1.0).shrink())
    })
}

fn stickers(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/stickers");
    let g = guild.to_owned();
    let add = button("sticker-add", tr("Add sticker"), Tone::Primary, p, move |s, tx| s.add_sticker(&g, tx));
    listing(s, &path, tr("No stickers yet."), Some(add), p, |e| {
        let fits = |n: &str| (2..=30).contains(&n.chars().count());
        line(format!("sticker-{}", str_of(e, "id")), str_of(e, "name"), str_of(e, "description"), p, entry_actions(&path, tr("Delete sticker"), e, fits, p))
    })
}

fn invites(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/invites");
    listing(s, &path, tr("No invites."), None, p, |i| {
        let code = str_of(i, "code").to_owned();
        let uses = i["uses"].as_u64().unwrap_or(0);
        let most = i["max_uses"].as_u64().filter(|m| *m > 0).map_or(String::new(), |m| tf!(" of {m}", m = m));
        let mut hint = format!("#{} · {uses}{most} uses", str_of(&i["channel"], "name"));
        if let Some(who) = i["inviter"]["username"].as_str() {
            hint.push_str(&tf!(" · by {who}", who = who));
        }
        let (a, b, reload) = (code.clone(), code.clone(), path.clone());
        let actions = vec![
            button(format!("invite-copy-{code}"), tr("Copy"), Tone::Plain, p, move |_, tx| tx.copy(format!("https://discord.gg/{a}"))),
            button(format!("invite-revoke-{code}"), tr("Revoke"), Tone::Plain, p, move |s, _| s.change_list(Request::delete(format!("/invites/{b}")), &reload)),
        ];
        line(format!("invite-row-{code}"), &code, &hint, p, actions)
    })
}

fn webhooks(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/webhooks");
    let g = guild.to_owned();
    let add = button("webhook-add", tr("New webhook"), Tone::Primary, p, move |s, tx| s.edit_webhook(&g, None, tx));
    listing(s, &path, tr("No webhooks."), Some(add), p, |w| {
        let id = str_of(w, "id").to_owned();
        let place = s.channel(str_of(w, "channel_id")).map_or(String::new(), |c| format!("#{}", c.title()));
        let mut actions = Vec::new();
        if let Some(token) = w["token"].as_str() {
            let url = format!("https://discord.com/api/webhooks/{id}/{token}");
            actions.push(button(format!("webhook-copy-{id}"), tr("Copy URL"), Tone::Plain, p, move |_, tx| tx.copy(url.clone())));
        }
        let (g, old) = (guild.to_owned(), w.clone());
        actions.push(button(format!("webhook-edit-{id}"), tr("Edit"), Tone::Plain, p, move |s, tx| s.edit_webhook(&g, Some(&old), tx)));
        let (reload, name, target) = (path.clone(), str_of(w, "name").to_owned(), format!("/webhooks/{id}"));
        actions.push(button(format!("webhook-delete-{id}"), tr("Delete"), Tone::Plain, p, move |s, tx| {
            s.ask_delete(tr("Delete webhook"), tf!("Delete {name}? Whatever posts with it stops working.", name = name), Request::delete(target.clone()), &reload, tx)
        }));
        line(format!("webhook-{id}"), str_of(w, "name"), &place, p, actions)
    })
}

fn automod(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/auto-moderation/rules");
    let g = guild.to_owned();
    let add = button("rule-add", tr("New rule"), Tone::Primary, p, move |s, tx| s.edit_rule(&g, None, tx));
    listing(s, &path, tr("No AutoMod rules."), Some(add), p, |r| {
        let id = str_of(r, "id").to_owned();
        let kind = KINDS.iter().find(|k| r["trigger_type"] == k.0).map_or(tr("Server rules"), |k| tr(k.1));
        let on = r["enabled"] == true;
        let hint = format!("{kind} · {}", if on { tr("On") } else { tr("Off") });
        let (target, reload) = (format!("{path}/{id}"), path.clone());
        let flip = button(format!("rule-flip-{id}"), if on { tr("Turn off") } else { tr("Turn on") }, Tone::Plain, p, {
            let (target, reload) = (target.clone(), reload.clone());
            move |s, _| s.change_list(Request::patch(target.clone(), json!({"enabled": !on})), &reload)
        });
        let (g, old) = (guild.to_owned(), r.clone());
        let edit = button(format!("rule-edit-{id}"), tr("Edit"), Tone::Plain, p, move |s, tx| s.edit_rule(&g, Some(&old), tx));
        let name = str_of(r, "name").to_owned();
        let delete = button(format!("rule-delete-{id}"), tr("Delete"), Tone::Plain, p, move |s, tx| {
            s.ask_delete(tr("Delete rule"), tf!("Delete {name}?", name = name), Request::delete(target.clone()), &reload, tx)
        });
        line(format!("rule-{id}"), str_of(r, "name"), &hint, p, vec![flip, edit, delete])
    })
}

fn scene_role(s: &mut State) {
    let role = |id: &str, name: &str, color: u32, position: i32, permissions: u64| crate::model::GuildRole {
        id: id.into(),
        name: name.into(),
        color,
        position,
        permissions,
        ..Default::default()
    };
    let me = s.me.as_ref().map(|m| m.id.clone());
    let roles = vec![role("100", "@everyone", 0, 0, perm::VIEW_CHANNEL), role("5", "Moderator", 0x5865f2, 2, perm::KICK_MEMBERS), role("6", "Artist", 0xf0b232, 1, 0)];
    s.guild_info.insert("100".into(), GuildInfo { roles, owner_id: me, ..Default::default() });
}

pub(in crate::app) fn scene_server_settings(s: &mut State) {
    scene_main(s);
    scene_role(s);
    let me = s.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
    s.admin.lists.insert("/guilds/100".into(), Ok(json!({"name": "Rune Club", "description": "Graphics people.", "owner_id": me, "icon": "x"})));
    s.open_page("Server settings", |s, p| page(s, "100", p));
}

pub(in crate::app) fn scene_roles(s: &mut State) {
    scene_server_settings(s);
    s.admin.tab = Tab::Roles;
}

pub(in crate::app) fn scene_channels(s: &mut State) {
    scene_server_settings(s);
    s.admin.tab = Tab::Channels;
}

pub(in crate::app) fn scene_automod(s: &mut State) {
    scene_server_settings(s);
    s.admin.tab = Tab::AutoMod;
    let rules = json!([{"id": "1", "name": "Bad words", "trigger_type": 4, "enabled": true}, {"id": "2", "name": "Mention floods", "trigger_type": 5, "enabled": false}]);
    s.admin.lists.insert("/guilds/100/auto-moderation/rules".into(), Ok(rules));
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::super::testing::with_role;
    use super::*;

    #[test]
    fn tabs_need_their_permission_and_reload_after_a_change() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        let labels = |s: &State| {
            let mut items = Vec::new();
            s.settings_items("100", &mut items);
            items.iter().map(|i| i.label().to_owned()).collect::<Vec<_>>()
        };
        assert!(labels(&s).is_empty());
        with_role(&mut s, perm::VIEW_AUDIT_LOG);
        assert_eq!(labels(&s), ["Server settings"]);
        s.open_tab("100", Tab::Invites);
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/guilds/100/invites");
        s.answer_call(id, Ok(json!([{"code": "abc"}])), &mut tx);
        s.change_list(Request::delete("/invites/abc"), "/guilds/100/invites");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert_eq!(calls::next_call(&mut rx).unwrap().1.path, "/guilds/100/invites");
    }

    #[test]
    fn an_edited_rule_keeps_what_the_form_leaves_out() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        let old = json!({"id": "7", "name": "Words", "trigger_type": 1, "enabled": true, "actions": [{"type": 1}, {"type": 3, "metadata": {"duration_seconds": 60}}],
            "trigger_metadata": {"keyword_filter": ["a*", "b"], "regex_patterns": ["c+"], "allow_list": []}});
        s.edit_rule("100", Some(&old), &mut tx);
        s.submit_dialog(&mut tx);
        let (_, r) = calls::next_call(&mut rx).unwrap();
        let body = r.body.unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PATCH", "/guilds/100/auto-moderation/rules/7"));
        assert_eq!(body["trigger_metadata"], old["trigger_metadata"]);
        assert_eq!(body["actions"], json!([{"type": 1}, {"type": 3, "metadata": {"duration_seconds": 60}}]));
        s.close_dialog();
        s.edit_rule("100", None, &mut tx);
        s.submit_dialog(&mut tx);
        assert!(calls::next_call(&mut rx).is_none(), "a word rule needs words");
    }
}
