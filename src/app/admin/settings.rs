//! The server settings: the window's frame, its pages, and the draft an open page edits.

use super::*;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Tab {
    #[default]
    Profile,
    Tag,
    Engagement,
    Boosts,
    Emoji,
    Stickers,
    Soundboard,
    Members,
    Roles,
    Invites,
    Access,
    Integrations,
    Safety,
    AutoMod,
    Log,
    Bans,
    Community,
    Welcome,
    Onboarding,
    Widget,
    Template,
    Vanity,
}

const EXPRESSIONS: u64 = perm::MANAGE_GUILD_EXPRESSIONS | 1 << 43;

/// The sidebar: each heading with its pages, their names and any permission that opens them.
const GROUPS: [(&str, &[(Tab, &str, u64)]); 7] = [
    ("", &[
        (Tab::Profile, "Server Profile", perm::MANAGE_GUILD),
        (Tab::Tag, "Server Tag", perm::MANAGE_GUILD),
        (Tab::Engagement, "Engagement", perm::MANAGE_GUILD),
        (Tab::Boosts, "Boost Perks", perm::MANAGE_GUILD),
    ]),
    ("Expression", &[(Tab::Emoji, "Emoji", EXPRESSIONS), (Tab::Stickers, "Stickers", EXPRESSIONS), (Tab::Soundboard, "Soundboard", EXPRESSIONS)]),
    ("People", &[
        (Tab::Members, "Members", perm::MANAGE_GUILD),
        (Tab::Roles, "Roles", perm::MANAGE_ROLES),
        (Tab::Invites, "Invites", perm::MANAGE_GUILD),
        (Tab::Access, "Access", perm::MANAGE_GUILD),
    ]),
    ("Apps", &[(Tab::Integrations, "Integrations", perm::MANAGE_GUILD | perm::MANAGE_WEBHOOKS)]),
    ("Moderation", &[
        (Tab::Safety, "Safety Setup", perm::MANAGE_GUILD),
        (Tab::AutoMod, "AutoMod", perm::MANAGE_GUILD),
        (Tab::Log, "Audit Log", perm::VIEW_AUDIT_LOG),
        (Tab::Bans, "Bans", perm::BAN_MEMBERS),
    ]),
    ("Community", &[(Tab::Community, "Overview", perm::MANAGE_GUILD), (Tab::Onboarding, "Onboarding", perm::MANAGE_GUILD | perm::MANAGE_ROLES), (Tab::Welcome, "Welcome Screen", perm::MANAGE_GUILD)]),
    ("Other", &[
        (Tab::Widget, "Widget", perm::MANAGE_GUILD),
        (Tab::Template, "Server Template", perm::MANAGE_GUILD),
        (Tab::Vanity, "Custom Invite Link", perm::MANAGE_GUILD),
    ]),
];

/// What a page asks for when it opens, beside the server itself.
fn sources(tab: Tab, guild: &str, powers: u64) -> Vec<String> {
    let of = |rest: &str| vec![format!("/guilds/{guild}/{rest}")];
    match tab {
        Tab::Profile | Tab::Tag => of("profile"),
        Tab::Emoji => of("emojis"),
        Tab::Stickers => of("stickers"),
        Tab::Soundboard => of("soundboard-sounds"),
        Tab::Roles => of("roles/member-counts"),
        Tab::Invites => of("invites"),
        Tab::Access => of("member-verification"),
        Tab::Integrations => {
            let lists = [("webhooks", perm::MANAGE_WEBHOOKS), ("integrations", perm::MANAGE_GUILD)];
            lists.iter().filter(|l| powers & l.1 != 0).flat_map(|l| of(l.0)).collect()
        }
        Tab::AutoMod => of("auto-moderation/rules"),
        Tab::Bans => vec![log::bans_path(guild)],
        Tab::Welcome => of("welcome-screen"),
        Tab::Onboarding => of("onboarding"),
        Tab::Widget => of("widget"),
        Tab::Template => of("templates"),
        Tab::Vanity => of("vanity-url"),
        Tab::Engagement | Tab::Boosts | Tab::Members | Tab::Safety | Tab::Log | Tab::Community => Vec::new(),
    }
}

/// What the open page would change, against what Discord sent.
#[derive(Default)]
pub struct Draft {
    base: Value,
    texts: Vec<(&'static str, TextEdit)>,
    set: serde_json::Map<String, Value>,
    pub(super) error: Option<String>,
    saving: bool,
}

impl Draft {
    pub(super) fn new(base: Value, keys: &[&'static str]) -> Self {
        let texts = keys.iter().map(|k| (*k, TextEdit::new(str_of(&base, k)))).collect();
        Self { base, texts, ..Self::default() }
    }

    fn text(&self, key: &str) -> Option<&TextEdit> {
        self.texts.iter().find(|t| t.0 == key).map(|t| &t.1)
    }

    pub(super) fn typed(&self, key: &str) -> &str {
        self.text(key).map_or("", |t| t.text.as_str())
    }

    pub(super) fn type_in(&mut self, key: &str, value: &str) {
        if let Some(t) = self.texts.iter_mut().find(|t| t.0 == key) {
            t.1 = TextEdit::new(value);
        }
    }

    pub(super) fn value(&self, key: &str) -> &Value {
        self.set.get(key).unwrap_or(&self.base[key])
    }

    pub(super) fn on(&self, key: &str) -> bool {
        self.value(key) == true
    }

    pub(super) fn put(&mut self, key: &str, value: Value) {
        if self.base[key] == value {
            self.set.remove(key);
        } else {
            self.set.insert(key.to_owned(), value);
        }
    }

    /// Sets what the base holds under another name, like a picture's hash.
    pub(super) fn replace(&mut self, key: &str, value: Value) {
        self.set.insert(key.to_owned(), value);
    }

    pub(super) fn changes(&self) -> serde_json::Map<String, Value> {
        let mut out = self.set.clone();
        for (key, edit) in &self.texts {
            if edit.text != str_of(&self.base, key) {
                let text = edit.text.trim();
                out.insert((*key).to_owned(), if text.is_empty() && *key != "name" { Value::Null } else { text.into() });
            }
        }
        out
    }

    pub(super) fn dirty(&self) -> bool {
        !self.set.is_empty() || self.texts.iter().any(|(k, e)| e.text != str_of(&self.base, k))
    }
}

impl State {
    pub(super) fn settings_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        if let Some(id) = self.invite_channel(guild) {
            items.push(MenuItem::new(tr("Invite people"), move |s, tx| s.ask_invite(&id, tx)));
        }
        if let Some(tab) = self.first_tab(guild) {
            let g = guild.to_owned();
            items.push(MenuItem::new(tr("Server settings"), move |s, tx| s.open_settings(&g, tab, tx)));
        }
        if self.powers(guild) & perm::MANAGE_CHANNELS != 0 {
            let g = guild.to_owned();
            items.push(MenuItem::new(tr("Create channel"), move |s, tx| s.ask_new_channel(&g, None, tx)));
        }
    }

    /// The first channel we may invite people to.
    pub(super) fn invite_channel(&self, guild: &str) -> Option<String> {
        if self.powers(guild) == 0 {
            return None;
        }
        let mut list = self.channels.get(guild)?.iter();
        list.find(|c| c.is_textual() && self.can(&c.id, perm::CREATE_INSTANT_INVITE)).map(|c| c.id.clone())
    }

    fn first_tab(&self, guild: &str) -> Option<Tab> {
        let powers = self.powers(guild);
        GROUPS.iter().flat_map(|g| g.1).find(|t| powers & t.2 != 0).map(|t| t.0)
    }

    fn open_settings(&mut self, guild: &str, tab: Tab, tx: &mut Tx) {
        // Member menus on these pages act in the open server.
        if self.location.guild.as_deref() != Some(guild) {
            self.visit_guild(guild, tx);
        }
        self.admin.guild = guild.to_owned();
        self.admin.draft = Draft::default();
        self.admin.lists.clear();
        self.load_list(format!("/guilds/{guild}"));
        self.open_tab(tab);
        let g = guild.to_owned();
        self.open_bare_page(tr("Server settings"), move |s, p| frame(s, &g, p));
    }

    fn show_settings_pages(&mut self) {
        if !self.keeps_draft() {
            self.admin.nav_open = true;
        }
    }

    pub(super) fn open_tab(&mut self, tab: Tab) {
        if self.keeps_draft() {
            return;
        }
        let guild = self.admin.guild.clone();
        let a = &mut self.admin;
        a.tab = tab;
        a.draft = Draft::default();
        a.find = TextEdit::default();
        a.role = None;
        a.open_row = None;
        a.sub = false;
        a.nav_open = false;
        a.page = 0;
        for path in sources(tab, &guild, self.powers(&guild)) {
            self.load_list(path);
        }
        match tab {
            Tab::Members => self.search_members(),
            Tab::Log => self.load_log(false),
            _ => {}
        }
        self.settle_draft();
    }

    /// Whether unsaved changes stop leaving the page; the bar flashes to say so.
    pub(super) fn keeps_draft(&mut self) -> bool {
        let kept = self.admin.draft.dirty();
        if kept {
            self.admin.nag_until = self.now + 0.7;
        }
        kept
    }

    /// Starts the page over from what Discord sent, unless something was changed on it.
    pub(super) fn settle_draft(&mut self) {
        if self.admin.draft.dirty() || self.admin.draft.saving {
            return;
        }
        let guild = self.admin.guild.clone();
        let got = |path: String| self.admin.lists.get(&path).and_then(|r| r.as_ref().ok()).cloned();
        let server = || got(format!("/guilds/{guild}"));
        let (base, keys): (Option<Value>, &[&'static str]) = match self.admin.tab {
            Tab::Profile => (got(format!("/guilds/{guild}/profile")), &["name", "description"]),
            Tab::Tag => (got(format!("/guilds/{guild}/profile")), &["tag", "badge_color_primary", "badge_color_secondary"]),
            Tab::Engagement | Tab::Boosts => (server(), &[]),
            Tab::Community => (server(), &["description"]),
            Tab::Welcome => (got(format!("/guilds/{guild}/welcome-screen")).zip(server()).map(|(mut w, g)| {
                w["enabled"] = has_feature(&g, "WELCOME_SCREEN_ENABLED").into();
                w
            }), &["description"]),
            Tab::Onboarding => (got(format!("/guilds/{guild}/onboarding")), &[]),
            Tab::Vanity => (got(format!("/guilds/{guild}/vanity-url")), &["code"]),
            Tab::Access => (got(format!("/guilds/{guild}/member-verification")).zip(server()).map(|(v, g)| pages::rules_base(&v, &g)), &["rule"]),
            Tab::Template => (Some(json!({"name": "", "description": ""})), &["name", "description"]),
            Tab::Roles => return self.settle_role(),
            _ => (None, &[]),
        };
        if let Some(base) = base {
            self.admin.draft = Draft::new(base, keys);
        }
    }

    fn draft_edit(&mut self, key: &'static str) -> &mut TextEdit {
        let State { admin, overlays: OverlaysState { scratch, .. }, .. } = self;
        admin.draft.texts.iter_mut().find(|t| t.0 == key).map_or(scratch, |t| &mut t.1)
    }

    pub(super) fn reset_draft(&mut self) {
        self.admin.draft = Draft::default();
        self.settle_draft();
    }

    pub(super) fn save_draft(&mut self) {
        if self.admin.draft.saving {
            return;
        }
        let guild = self.admin.guild.clone();
        let mut changes = self.admin.draft.changes();
        if let Some(name) = changes.get("name").and_then(Value::as_str)
            && !(2..=100).contains(&name.chars().count())
            && self.admin.tab == Tab::Profile
        {
            self.admin.draft.error = Some(tr("A server name has 2 to 100 characters.").into());
            return;
        }
        let path = match self.admin.tab {
            Tab::Profile | Tab::Tag => format!("/guilds/{guild}/profile"),
            Tab::Engagement | Tab::Boosts | Tab::Community => format!("/guilds/{guild}"),
            Tab::Welcome => format!("/guilds/{guild}/welcome-screen"),
            Tab::Onboarding => {
                changes = onboarding::body(&self.admin.draft);
                format!("/guilds/{guild}/onboarding")
            }
            Tab::Vanity => format!("/guilds/{guild}/vanity-url"),
            Tab::Access => {
                changes = pages::rules_body(&self.admin.draft);
                format!("/guilds/{guild}/member-verification")
            }
            Tab::Roles => {
                let Some(role) = self.admin.role.clone() else { return };
                match roles::role_body(changes) {
                    Ok(body) => changes = body,
                    Err(e) => return self.admin.draft.error = Some(e.into()),
                }
                format!("/guilds/{guild}/roles/{role}")
            }
            _ => return,
        };
        self.admin.draft.saving = true;
        self.admin.draft.error = None;
        let tab = self.admin.tab;
        let method = if tab == Tab::Onboarding { "PUT" } else { "PATCH" };
        self.call(Request::new(method, path.clone()).body(Value::Object(changes)), move |s, result, _| {
            if s.admin.tab != tab || !s.admin.draft.saving {
                return;
            }
            s.admin.draft.saving = false;
            match result {
                Ok(answer) => {
                    s.admin.draft = Draft::default();
                    s.assets.images.remove(NEW_ICON);
                    if tab == Tab::Roles {
                        s.take_role(&answer);
                    } else if tab != Tab::Vanity {
                        s.admin.lists.insert(path, Ok(answer));
                    } else {
                        s.load_list(path);
                    }
                    if matches!(tab, Tab::Access | Tab::Welcome) {
                        // Whether the page is on is one of the server's features.
                        s.load_list(format!("/guilds/{}", s.admin.guild));
                    }
                    s.settle_draft();
                }
                Err(e) => s.admin.draft.error = Some(e),
            }
        });
    }

    /// Changes the server at once, for pages without the bar.
    pub(super) fn change_server(&mut self, body: Value) {
        let path = format!("/guilds/{}", self.admin.guild);
        self.change_list(Request::patch(path.clone(), body), &path);
    }

    pub(super) fn ask_transfer(&mut self, guild: &str, to: &User, tx: &mut Tx) {
        let server = self.guilds.list().iter().find(|x| x.id == guild).map_or(String::new(), |x| x.name.clone());
        let (name, id, g) = (to.display().to_owned(), to.id.clone(), guild.to_owned());
        let fields = vec![
            Field::note(tf!("This will transfer ownership of {server} to {name}. This cannot be undone!", server = server, name = name)),
            Field::toggle("agree", tf!("I acknowledge that by transferring ownership of this server to {name}, it officially belongs to them.", name = name), false),
        ];
        self.open_dialog(Dialog::new(tr("Transfer Ownership"), tr("Transfer Ownership"), fields, move |s, v, _| {
            if !v.on("agree") {
                return s.dialog_error(tr("Tick the box first."));
            }
            s.submit_call(Request::patch(format!("/guilds/{g}"), json!({"owner_id": id})), |s, _, _| {
                s.admin.draft = Draft::default();
                s.close_page();
                s.toast(tr("Server transferred"));
            });
        }).danger(), tx);
    }

    fn ask_delete_server(&mut self, guild: &str, tx: &mut Tx) {
        let name = self.guilds.list().iter().find(|x| x.id == guild).map_or(String::new(), |x| x.name.clone());
        let g = guild.to_owned();
        let fields = vec![Field::note(tf!("This deletes {name} and everything in it, for everyone.", name = name)), Field::text("name", tr("Type its name to confirm"), "")];
        self.open_dialog(Dialog::new(tr("Delete the server"), tr("Delete"), fields, move |s, v, _| {
            if v.text("name").trim() != name {
                return s.dialog_error(tr("That isn't the server's name."));
            }
            s.submit_call(Request::delete(format!("/guilds/{g}")), |s, _, _| s.close_page());
        }).danger(), tx);
    }

    pub(super) fn add_emoji(&mut self, guild: &str, tx: &mut Tx) {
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

    pub(super) fn add_sticker(&mut self, guild: &str, tx: &mut Tx) {
        let path = format!("/guilds/{guild}/stickers");
        let options = FileDialogOptions {
            title: tr("Choose a sticker (320 × 320, up to 512 KB)").into(),
            filters: vec![(tr("Stickers").into(), ["png", "gif", "json"].map(String::from).to_vec())],
            ..Default::default()
        };
        tx.open_files(options, move |s: &mut State, result, tx| {
            let file = match result {
                Ok(paths) => paths.and_then(|p| p.into_iter().next()),
                Err(e) => return s.overlays.notice = Some(tf!("File picker failed: {e}", e = e)),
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
    pub(super) fn rename_in_list(&mut self, title: &str, now: &str, path: String, list: String, check: fn(&str) -> bool, tx: &mut Tx) {
        let fields = vec![Field::text("name", tr("Name"), now)];
        self.open_dialog(Dialog::new(title, tr("Save"), fields, move |s, v, _| {
            let name = v.text("name").trim();
            if !check(name) {
                return s.dialog_error(tr("That name can't be used."));
            }
            s.submit_to_list(Request::patch(path.clone(), json!({"name": name})), &list);
        }), tx);
    }

    pub(super) fn edit_webhook(&mut self, guild: &str, old: Option<&Value>, tx: &mut Tx) {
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

    pub(super) fn edit_rule(&mut self, guild: &str, old: Option<&Value>, tx: &mut Tx) {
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
        fields.push(Field::toggle("block", tr("Block the message"), new || action(1).is_some() || action(4).is_some()));
        fields.push(Field::choice("alert", tr("Send an alert in"), alerts, &alert));
        let timeout = action(3).and_then(|a| a["metadata"]["duration_seconds"].as_u64()).unwrap_or(0).to_string();
        fields.push(Field::choice("timeout", tr("Time them out (word and mention rules)"), [("0", tr("No")), ("60", tr("1 minute")), ("300", tr("5 minutes")), ("3600", tr("1 hour")), ("86400", tr("1 day"))], &timeout));
        let base = format!("/guilds/{guild}/auto-moderation/rules");
        let id = o["id"].as_str().map(str::to_owned);
        self.open_dialog(Dialog::new(if id.is_none() { tr("New AutoMod rule") } else { tr("Edit AutoMod rule") }, tr("Save"), fields, move |s, v, _| {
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

/// Inviting people and the settings, beside the open server's name.
pub(in crate::app) fn header_buttons(s: &State, p: &Pal) -> Vec<El> {
    let Some(guild) = s.location.guild.as_deref() else { return Vec::new() };
    let invite = s.invite_channel(guild).map(|channel| {
        icons::icon_button("server-invite", tr("Invite people"), &icons::INVITE, false, p, move |s, tx| s.ask_invite(&channel, tx))
    });
    let settings = s.first_tab(guild).map(|tab| {
        let g = guild.to_owned();
        icons::icon_button("server-settings", tr("Server settings"), &icons::SETTINGS, false, p, move |s, tx| s.open_settings(&g, tab, tx))
    });
    invite.into_iter().chain(settings).collect()
}

/// Where a chosen but unsaved server icon is kept among the pictures.
pub(super) const NEW_ICON: &str = "new server icon";

pub(super) fn has_feature(guild: &Value, name: &str) -> bool {
    guild["features"].as_array().is_some_and(|f| f.iter().any(|f| f == name))
}

pub(super) const KINDS: [(u64, &str); 5] = [(1, "Words you choose"), (4, "Ready-made word lists"), (3, "Spam"), (5, "Too many mentions"), (6, "Words in profiles")];

pub(super) fn valid_emoji_name(name: &str) -> bool {
    (2..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

// The frame

/// The pages at the left, the open one beside them, as wide as Discord's.
fn frame(s: &State, guild: &str, p: &Pal) -> El {
    let a = &s.admin;
    let powers = s.powers(guild);
    let server = a.lists.get(&format!("/guilds/{guild}")).and_then(|r| r.as_ref().ok());
    let community = server.is_some_and(|g| has_feature(g, "COMMUNITY"));
    let name = s.guilds.list().iter().find(|g| g.id == guild).map_or("", |g| g.name.as_str());
    let mut nav = col().w(sc(218.0)).pt(sc(60.0)).pb(sc(40.0)).pl(sc(20.0)).pr(sc(6.0)).gap(sc(2.0));
    let item = |key: String, label: &str, on: bool, color: Color| {
        row()
            .key(key)
            .label(label.to_owned())
            .focusable(true)
            .w_full()
            .h(sc(32.0))
            .px(sc(10.0))
            .center_y()
            .radius(sc(4.0))
            .fill(if on { p.selected } else { Color::TRANSPARENT })
            .hover(if on { p.selected } else { p.hover })
            .child(text(label.to_owned()).font(style(16.0, 500.0)).color(color).grow(1.0))
    };
    let line = || el().w_full().px(sc(10.0)).py(sc(8.0)).child(divider(p.selected));
    let web = |key: &str, label: &str, url: String| {
        item(key.to_owned(), label, false, p.muted)
            .role("link")
            .child(text("↗").font(style(14.0, 600.0)).color(p.muted))
            .on_press(move |s: &mut State, tx: &mut Tx| s.follow_link(&url, tx))
    };
    for (heading, pages) in GROUPS {
        let open: Vec<_> = pages.iter().filter(|t| powers & t.2 != 0 && (!matches!(t.0, Tab::Welcome | Tab::Onboarding) || community)).collect();
        if open.is_empty() {
            continue;
        }
        if !heading.is_empty() {
            nav = nav.child(line());
        }
        let heading = match heading {
            "" => name.to_uppercase(),
            "Other" => String::new(),
            h => tr(h).to_uppercase(),
        };
        if !heading.is_empty() {
            nav = nav.child(text(heading).font(style(12.0, 700.0)).color(p.muted).px(sc(10.0)).py(sc(6.0)));
        }
        for &&(tab, name, _) in &open {
            let name = if tab == Tab::Community && !community { tr("Enable Community") } else { tr(name) };
            let on = a.tab == tab;
            nav = nav.child(
                item(format!("server-tab-{tab:?}"), name, on, if on { p.text } else { p.muted })
                    .role("tab")
                    .a11y_selected(on)
                    .on_press(move |s: &mut State| s.open_tab(tab)),
            );
            if tab == Tab::Integrations {
                nav = nav.child(web("app-directory", tr("App Directory"), "https://discord.com/application-directory".into()));
            }
        }
    }
    nav = nav.child(line()).child(web("boost-status", tr("Server Boost Status"), format!("https://discord.com/channels/{guild}/boosts")));
    if s.guilds.info(guild).and_then(|i| i.owner_id.as_deref()).is_some_and(|o| s.is_me(o)) {
        let g = guild.to_owned();
        nav = nav.child(line()).child(
            item("server-delete".into(), tr("Delete Server"), false, p.danger)
                .role("button")
                .child(rune::icon(&icons::DELETE, sc(16.0)).color(p.danger))
                .on_press(move |s: &mut State, tx: &mut Tx| s.ask_delete_server(&g, tx)),
        );
    }
    let body = match a.tab {
        Tab::Profile => pages::profile(s, guild, p),
        Tab::Tag => pages::tag(s, guild, p),
        Tab::Engagement => pages::engagement(s, guild, p),
        Tab::Boosts => pages::boosts(s, guild, p),
        Tab::Emoji => pages::emoji(s, guild, p),
        Tab::Stickers => pages::stickers(s, guild, p),
        Tab::Soundboard => pages::soundboard(s, guild, p),
        Tab::Members => members::members_view(s, guild, p),
        Tab::Roles => roles::roles_view(s, guild, p),
        Tab::Invites => pages::invites(s, guild, p),
        Tab::Access => pages::access(s, guild, p),
        Tab::Integrations => pages::integrations(s, guild, p),
        Tab::Safety => pages::safety(s, guild, p),
        Tab::AutoMod => pages::automod(s, guild, p),
        Tab::Log => log::log_view(s, guild, p),
        Tab::Bans => log::bans_view(s, guild, p),
        Tab::Community => pages::community(s, guild, p),
        Tab::Welcome => pages::welcome(s, guild, p),
        Tab::Onboarding => onboarding::view(s, guild, p),
        Tab::Widget => pages::widget(s, guild, p),
        Tab::Template => pages::template(s, guild, p),
        Tab::Vanity => pages::vanity(s, guild, p),
    };
    let cross = el()
        .key("page-close")
        .role("button")
        .label(tr("Close"))
        .focusable(true)
        .size(sc(36.0), sc(36.0))
        .center()
        .radius(sc(18.0))
        .border(sc(2.0), p.muted)
        .hover(p.hover)
        .child(text("✕").font(style(14.0, 700.0)).color(p.muted))
        .on_press(|s: &mut State| s.leave_page());
    if narrow(s) {
        let shown = if a.nav_open { nav.w_full().pt(0.0) } else { col().w_full().px(sc(16.0)).pb(sc(100.0)).child(body) };
        let pages = if a.nav_open { el() } else { link("settings-pages", tr("‹ All settings"), p.link, |s, _| s.show_settings_pages()) };
        return col()
            .w_full()
            .h_full()
            .fill(if a.nav_open { p.side } else { p.chat })
            .child(row().w_full().px(sc(16.0)).py(sc(12.0)).center_y().child(pages).child(el().grow(1.0)).child(cross))
            .child(col().key(if a.nav_open { "settings-nav" } else { "settings-body" }).w_full().h(0.0).grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(shown))
            .children(savable(s).then(|| bar(s, p)));
    }
    let close = col()
        .items_center()
        .gap(sc(8.0))
        .pt(sc(60.0))
        .pr(sc(20.0))
        .child(cross)
        .child(text("ESC").font(style(13.0, 600.0)).color(p.muted));
    let main = row()
        .w(0.0)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .fill(p.chat)
        .child(
            col()
                .key("settings-body")
                .w(sc(740.0))
                .shrink()
                .min_w(0.0)
                .h_full()
                .scroll(ScrollSpec::default())
                .child(col().w_full().pt(sc(60.0)).pb(sc(100.0)).px(sc(40.0)).child(body)),
        )
        .child(close)
        .children(savable(s).then(|| bar(s, p)));
    row()
        .w_full()
        .h_full()
        .child(col().key("settings-nav").w(sc(218.0)).h_full().fill(p.side).items_end().scroll(ScrollSpec::default()).child(nav))
        .child(main)
}

/// Whether the list of pages takes turns with the open one instead of standing beside it.
fn narrow(s: &State) -> bool {
    s.admin.width.get() < 760.0
}

/// How wide the open page is, inside its margins.
pub(super) fn room(s: &State) -> f32 {
    if narrow(s) {
        return s.admin.width.get() - 32.0;
    }
    (s.admin.width.get() - 218.0 - 56.0).min(740.0) - 80.0
}

/// Whether the open page has something its bar would save.
fn savable(s: &State) -> bool {
    let d = &s.admin.draft;
    // A template and a rule being typed have buttons of their own.
    match s.admin.tab {
        Tab::Template => false,
        Tab::Access => !d.set.is_empty(),
        _ => d.dirty(),
    }
}

/// "Careful — you have unsaved changes!"
fn bar(s: &State, p: &Pal) -> El {
    let d = &s.admin.draft;
    let nag = s.now < s.admin.nag_until;
    let words = match &d.error {
        Some(e) => e.clone(),
        None => tr("Careful — you have unsaved changes!").to_owned(),
    };
    let color = if d.error.is_some() && !nag { p.danger } else { Color::WHITE };
    row()
        .key("unsaved-bar")
        .pin(Some(sc(if narrow(s) { 8.0 } else { 20.0 })), None, Some(sc(if narrow(s) { 8.0 } else { 20.0 })), Some(sc(20.0)))
        .min_h(sc(52.0))
        .pl(sc(16.0))
        .pr(sc(10.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(5.0))
        .fill(if nag { c("#da373c") } else { c("#111214") })
        .child(text(words).font(style(16.0, 500.0)).color(color).w(0.0).grow(1.0).min_w(0.0).wrap())
        .child(link("draft-reset", tr("Reset"), Color::WHITE, |s, _| s.reset_draft()))
        .child(solid("draft-save", if d.saving { tr("Saving…") } else { tr("Save Changes") }, c("#248046"), c("#1a6334"), |s, _| s.save_draft()))
}

// What the pages are made of

pub(super) fn title(t: &str, p: &Pal) -> El {
    text(t.to_owned()).font(style(20.0, 600.0)).color(p.text)
}

pub(super) fn strong(t: &str, p: &Pal) -> El {
    text(t.to_owned()).font(style(16.0, 600.0)).color(p.text)
}

pub(super) fn para(t: impl Into<String>, p: &Pal) -> El {
    text(t.into()).font(style(14.0, 400.0)).color(p.muted).w_full().wrap()
}

pub(super) fn sheet() -> El {
    col().w_full().gap(sc(20.0))
}

/// A labelled part of a page.
pub(super) fn part(label: &str, hint: &str, p: &Pal, control: El) -> El {
    col()
        .w_full()
        .gap(sc(8.0))
        .child(field_label(label, p))
        .children((!hint.is_empty()).then(|| para(hint, p)))
        .child(control)
}

/// Two parts side by side.
pub(super) fn halves(s: &State, a: El, b: El) -> El {
    if room(s) < 480.0 {
        return col().w_full().gap(sc(16.0)).child(a).child(b);
    }
    let half = |e: El| col().w(0.0).grow(1.0).min_w(0.0).child(e);
    row().w_full().gap(sc(16.0)).child(half(a)).child(half(b))
}

pub(super) fn rule(p: &Pal) -> El {
    el().w_full().py(sc(8.0)).child(divider(p.selected))
}

pub(super) fn card(p: &Pal) -> El {
    col().w_full().radius(sc(8.0)).fill(p.side).border(1.0, p.edge)
}

pub(super) fn solid(key: impl Into<String>, label: &str, fill: Color, hover: Color, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .h(sc(36.0))
        .px(sc(16.0))
        .center()
        .radius(sc(4.0))
        .fill(fill)
        .hover(hover)
        .child(text(label.to_owned()).font(style(14.0, 500.0)).color(Color::WHITE))
        .on_press(on)
}

pub(super) fn primary(key: impl Into<String>, label: &str, p: &Pal, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    solid(key, label, p.blurple, p.blurple_hover, on)
}

pub(super) fn link(key: impl Into<String>, label: &str, color: Color, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .h(sc(36.0))
        .px(sc(12.0))
        .center()
        .child(text(label.to_owned()).font(style(14.0, 500.0)).color(color))
        .on_press(on)
}

/// A round button for one row, like Discord's pencil and cross.
pub(super) fn round(key: impl Into<String>, label: &str, glyph: &'static rune::Icon, color: Color, p: &Pal, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .size(sc(32.0), sc(32.0))
        .center()
        .radius(sc(16.0))
        .fill(p.panel)
        .hover(p.selected)
        .child(rune::icon(glyph, sc(16.0)).color(color))
        .on_press(on)
}

pub(super) fn switch(key: impl Into<String>, label: &str, on: bool, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let knob = el()
        .size(sc(18.0), sc(18.0))
        .center()
        .radius(sc(9.0))
        .fill(Color::WHITE)
        .child(text(if on { "✓" } else { "✕" }).font(style(10.0, 800.0)).color(if on { c("#23a55a") } else { c("#80848e") }));
    let track = row()
        .key(key.into())
        .role("switch")
        .label(label.to_owned())
        .a11y_selected(on)
        .focusable(true)
        .size(sc(40.0), sc(24.0))
        .px(sc(3.0))
        .center_y()
        .radius(sc(12.0))
        .fill(if on { c("#23a55a") } else { c("#80848e") })
        .on_press(press);
    if on { track.justify_end().child(knob) } else { track.child(knob) }
}

pub(super) fn switch_row(key: impl Into<String>, name: &str, hint: &str, on: bool, p: &Pal, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    row()
        .w_full()
        .gap(sc(16.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(sc(6.0))
                .child(text(name.to_owned()).font(style(16.0, 500.0)).color(p.text).w_full().wrap())
                .children((!hint.is_empty()).then(|| para(hint, p))),
        )
        .child(switch(key, name, on, press))
}

/// A one-line field of the draft.
pub(super) fn input(s: &State, key: &'static str, label: &str, p: &Pal) -> El {
    let Some(edit) = s.admin.draft.text(key) else { return el() };
    text_input(edit, body_style())
        .key(format!("draft-{key}"))
        .label(label.to_owned())
        .color(p.text)
        .w_full()
        .padding(sc(10.0))
        .radius(sc(3.0))
        .fill(p.input)
        .on_edit(move |s: &mut State| s.draft_edit(key))
}

/// Several lines with how many characters are left.
pub(super) fn area(s: &State, key: &'static str, label: &str, most: usize, p: &Pal) -> El {
    if s.admin.draft.text(key).is_none() {
        return el();
    }
    let left = most as i64 - s.admin.draft.typed(key).chars().count() as i64;
    col()
        .w_full()
        .gap(sc(4.0))
        .child(auto_grow(input(s, key, label, p), 3, 8).w_full())
        .child(row().w_full().justify_end().child(text(left.to_string()).font(style(12.0, 500.0)).color(if left < 0 { p.danger } else { p.muted })))
}

/// The search box of a page.
pub(super) fn find_box(s: &State, hint: &str, p: &Pal) -> El {
    row()
        .w_full()
        .h(sc(36.0))
        .px(sc(8.0))
        .gap(sc(6.0))
        .center_y()
        .radius(sc(4.0))
        .fill(p.input)
        .child(
            text_input(&s.admin.find, style(14.0, 400.0))
                .key("settings-find")
                .label(hint.to_owned())
                .placeholder(hint.to_owned(), p.muted)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|s: &mut State| &mut s.admin.find),
        )
        .child(rune::icon(&icons::SEARCH, sc(18.0)).color(p.muted))
}

/// A closed list that opens as a menu.
pub(super) fn select(key: impl Into<String>, label: &str, shown: &str, options: Vec<(String, String)>, p: &Pal, pick: impl Fn(&mut State, &str) + 'static) -> El {
    let pick = Rc::new(pick);
    row()
        .key(key.into())
        .role("combobox")
        .label(format!("{label}: {shown}"))
        .focusable(true)
        .w_full()
        .h(sc(40.0))
        .px(sc(12.0))
        .center_y()
        .radius(sc(4.0))
        .fill(p.input)
        .child(text(shown.to_owned()).font(style(16.0, 400.0)).color(p.text).grow(1.0).shrink())
        .child(text("⌄").font(style(16.0, 700.0)).color(p.muted))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let at = tx.press_point().map_or(rune::PointerPress { x: 600.0, y: 300.0 }, |p| p.window());
            let items = options.iter().map(|(value, label)| {
                let (pick, value) = (pick.clone(), value.clone());
                MenuItem::new(label.clone(), move |s, _| pick(s, &value))
            });
            s.open_menu(at, items.collect())
        })
}

/// A [`select`] of one of the draft's values.
pub(super) fn choose(s: &State, key: &'static str, label: &str, options: Vec<(Value, String)>, p: &Pal) -> El {
    let now = s.admin.draft.value(key);
    let shown = options.iter().find(|o| o.0 == *now).or(options.first()).map_or(String::new(), |o| o.1.clone());
    let named = options.iter().enumerate().map(|(i, o)| (i.to_string(), o.1.clone())).collect();
    let values: Vec<Value> = options.into_iter().map(|o| o.0).collect();
    select(format!("draft-{key}"), label, &shown, named, p, move |s, i| {
        if let Some(v) = i.parse::<usize>().ok().and_then(|i| values.get(i)) {
            s.admin.draft.put(key, v.clone());
        }
    })
}

/// One of several described answers, with a ring at its end.
pub(super) fn answer(key: impl Into<String>, name: &str, hint: &str, mark: Option<Color>, on: bool, p: &Pal, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let ring = el().size(sc(20.0), sc(20.0)).center().radius(sc(10.0)).border(sc(2.0), if on { p.text } else { p.muted });
    row()
        .key(key.into())
        .role("radio")
        .label(name.to_owned())
        .a11y_selected(on)
        .focusable(true)
        .w_full()
        .radius(sc(4.0))
        .fill(if on { p.selected } else { p.side })
        .hover(p.hover)
        .child(el().w(sc(3.0)).h_full().radius(sc(2.0)).fill(mark.unwrap_or(Color::TRANSPARENT)))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .px(sc(14.0))
                .py(sc(10.0))
                .gap(sc(12.0))
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(sc(2.0))
                        .child(text(name.to_owned()).font(style(16.0, 500.0)).color(p.text))
                        .child(para(hint, p)),
                )
                .child(if on { ring.child(el().size(sc(10.0), sc(10.0)).radius(sc(5.0)).fill(p.text)) } else { ring }),
        )
        .on_press(press)
}

/// A table's headings; `0.0` takes the room that is left.
pub(super) fn heads(names: &[(&str, f32)], p: &Pal) -> El {
    row().w_full().px(sc(8.0)).gap(sc(12.0)).children(names.iter().map(|(n, w)| cell(*w, text(n.to_uppercase()).font(style(12.0, 700.0)).color(p.muted))))
}

pub(super) fn cell(width: f32, e: El) -> El {
    let cell = row().center_y().child(e);
    if width == 0.0 { cell.w(0.0).grow(1.0).min_w(0.0) } else { cell.w(sc(width)) }
}

pub(super) fn table_row(key: String, p: &Pal) -> El {
    row().key(key).w_full().min_h(sc(56.0)).px(sc(8.0)).gap(sc(12.0)).center_y().radius(sc(4.0)).hover(p.hover)
}

pub(super) fn person(s: &State, user: &Value, size: f32, p: &Pal) -> El {
    let u: User = serde_json::from_value(user.clone()).unwrap_or_default();
    row()
        .gap(sc(8.0))
        .center_y()
        .child(avatar(s, u.display(), &u.id, size, u.avatar_url(), p))
        .child(text(u.display().to_owned()).font(style(14.0, 500.0)).color(p.text))
}

/// What stands in for a page that is on its way or was refused.
pub(super) fn waiting(s: &State, path: &str, p: &Pal) -> Option<El> {
    match s.admin.lists.get(path) {
        None => Some(para(tr("Loading…"), p)),
        Some(Err(e)) => Some(para(tf!("Could not load this: {e}", e = e), p)),
        Some(Ok(_)) => None,
    }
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
    let me = s.session.me.as_ref().map(|m| m.id.clone());
    let roles = vec![role("100", "@everyone", 0, 0, perm::VIEW_CHANNEL), role("5", "Moderator", 0x5865f2, 2, perm::KICK_MEMBERS), role("6", "Artist", 0xf0b232, 1, 0)];
    s.guilds.set_info("100".into(), GuildInfo { roles, owner_id: me, ..Default::default() });
}

fn scene_open(s: &mut State, tab: Tab) {
    scene_main(s);
    scene_role(s);
    s.location.guild = Some("100".into());
    s.admin.guild = "100".into();
    s.admin.tab = tab;
    let me = s.session.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
    let server = json!({"id": "100", "name": "Rune Club", "description": "Graphics people.", "owner_id": me, "icon": null, "features": ["COMMUNITY"],
        "verification_level": 1, "explicit_content_filter": 2, "premium_tier": 1, "premium_subscription_count": 3, "system_channel_id": "20", "system_channel_flags": 4,
        "afk_timeout": 300, "default_message_notifications": 1});
    s.admin.lists.insert("/guilds/100".into(), Ok(server));
    let profile = json!({"id": "100", "name": "Rune Club", "description": "Graphics people.", "member_count": 128, "online_count": 31, "brand_color_primary": "#ae5c3e",
        "visibility": 2, "traits": [{"emoji_name": "🎨", "label": "Shaders", "position": 0}], "features": [], "premium_tier": 1});
    s.admin.lists.insert("/guilds/100/profile".into(), Ok(profile));
    s.settle_draft();
    s.open_bare_page("Server settings", |s, p| frame(s, "100", p));
}

pub(in crate::app) fn scene_server_settings(s: &mut State) {
    scene_open(s, Tab::Profile);
    s.admin.draft.type_in("name", "Rune Club!");
}

pub(in crate::app) fn scene_engagement(s: &mut State) {
    scene_open(s, Tab::Engagement);
}

pub(in crate::app) fn scene_safety(s: &mut State) {
    scene_open(s, Tab::Safety);
}

pub(in crate::app) fn scene_access(s: &mut State) {
    scene_open(s, Tab::Access);
    s.admin.lists.insert("/guilds/100/member-verification".into(), Ok(json!({"form_fields": [{"field_type": "TERMS", "values": ["Be kind"], "required": true}]})));
    s.settle_draft();
}

pub(in crate::app) fn scene_template(s: &mut State) {
    scene_open(s, Tab::Template);
    s.admin.lists.insert("/guilds/100/templates".into(), Ok(json!([])));
}

pub(in crate::app) fn scene_soundboard(s: &mut State) {
    scene_open(s, Tab::Soundboard);
    let sounds = json!({"items": [{"sound_id": "1", "name": "Awoo", "emoji_name": "🐕", "volume": 1.0, "user": {"id": "9", "username": "bob"}}]});
    s.admin.lists.insert("/guilds/100/soundboard-sounds".into(), Ok(sounds));
}

pub(in crate::app) fn scene_members(s: &mut State) {
    scene_open(s, Tab::Members);
    let list = json!({"total_result_count": 2, "members": [
        {"member": {"user": {"id": "175928847299117063", "username": "bob", "global_name": "Bob"}, "roles": ["5", "6"], "joined_at": "2026-02-10T10:00:00+00:00"}, "source_invite_code": "Zm7JpF9x", "join_source_type": 5},
        {"member": {"user": {"id": "275928847299117063", "username": "cleo"}, "roles": [], "joined_at": "2026-11-10T10:00:00+00:00"}, "join_source_type": 0}]});
    s.admin.lists.insert(members::list_key("100"), Ok(list));
}

pub(in crate::app) fn scene_roles(s: &mut State) {
    scene_open(s, Tab::Roles);
    s.admin.lists.insert("/guilds/100/roles/member-counts".into(), Ok(json!({"5": 2, "6": 9})));
}

pub(in crate::app) fn scene_role_edit(s: &mut State) {
    scene_roles(s);
    s.open_role("6");
}

pub(in crate::app) fn scene_role_permissions(s: &mut State) {
    scene_role_edit(s);
    s.admin.role_tab = roles::RoleTab::Permissions;
}

pub(in crate::app) fn scene_onboarding(s: &mut State) {
    scene_open(s, Tab::Onboarding);
    s.admin.lists.insert("/guilds/100/onboarding".into(), Ok(onboarding::sample()));
    s.settle_draft();
}

pub(in crate::app) fn scene_automod(s: &mut State) {
    scene_open(s, Tab::AutoMod);
    let rules = json!([{"id": "1", "name": "Bad words", "trigger_type": 4, "enabled": true, "actions": [{"type": 1}]}, {"id": "2", "name": "Mention floods", "trigger_type": 5, "enabled": false, "actions": [{"type": 2}]}]);
    s.admin.lists.insert("/guilds/100/auto-moderation/rules".into(), Ok(rules));
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::super::testing::with_role;
    use super::*;

    #[test]
    fn the_server_header_offers_what_our_roles_allow() {
        let shown = |bits: u64| {
            let (mut s, _rx) = calls::state();
            with_role(&mut s, bits);
            let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 700.0), rune::Env::new(true, 1.0));
            for _ in 0..3 {
                rt.settle_all();
                rt.frame(1.0 / 60.0);
            }
            let has = |rt: &rune::Runtime<State>, name: &str| rt.find_by_role("button", name).is_ok();
            (has(&rt, "Invite people"), has(&rt, "Server settings"), rt)
        };
        let (invite, settings, _) = shown(0);
        assert!(!invite && !settings);
        let (invite, settings, mut rt) = shown(perm::CREATE_INSTANT_INVITE);
        assert!(invite && !settings);
        rt.click("server-invite");
        assert!(rt.state.overlays.dialog.is_some());
        let (_, settings, mut rt) = shown(perm::MANAGE_GUILD);
        assert!(settings);
        rt.click("server-settings");
        assert_eq!(rt.state.overlays.pages.len(), 1);
    }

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
        s.admin.guild = "100".into();
        s.open_tab(Tab::Invites);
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

    /// Our own server's settings open on `tab`, with everything asked for answered.
    fn opened(tab: Tab) -> (State, tokio::sync::mpsc::UnboundedReceiver<crate::worker::Cmd>) {
        let (mut s, rx) = calls::state();
        scene_open(&mut s, tab);
        (s, rx)
    }

    #[test]
    fn only_changes_are_saved_and_leaving_with_some_is_refused() {
        let (mut s, mut rx) = opened(Tab::Profile);
        let mut tx = Tx::default();
        assert!(!s.admin.draft.dirty());
        s.draft_edit("name").text = "New name".into();
        s.leave_page();
        s.open_tab(Tab::Engagement);
        assert_eq!((s.overlays.pages.len(), s.admin.tab), (1, Tab::Profile));
        assert!(s.now < s.admin.nag_until);
        s.save_draft();
        s.save_draft();
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PATCH", "/guilds/100/profile", json!({"name": "New name"})));
        assert!(calls::next_call(&mut rx).is_none(), "saved once");
        s.answer_call(id, Err("no".into()), &mut tx);
        assert!(s.admin.draft.dirty(), "a refusal keeps what was typed");
        s.save_draft();
        let (id, _) = calls::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"name": "New name", "description": "Graphics people."})), &mut tx);
        assert!(!s.admin.draft.dirty() && s.admin.draft.typed("name") == "New name");
        s.leave_page();
        assert!(s.overlays.pages.is_empty());
    }

    #[test]
    fn a_draft_forgets_a_change_taken_back_and_can_clear_a_picture() {
        let mut d = Draft::new(json!({"name": "a", "hoist": false, "icon_hash": "x"}), &["name"]);
        d.put("hoist", true.into());
        d.put("hoist", false.into());
        assert!(!d.dirty());
        d.replace("icon", Value::Null);
        assert_eq!(Value::Object(d.changes()), json!({"icon": null}));
    }

    #[test]
    fn rules_are_saved_beside_the_questions_they_share_a_form_with() {
        let form = json!({"form_fields": [{"field_type": "TERMS", "values": ["Be kind"]}, {"field_type": "TEXT_INPUT", "label": "Why?"}]});
        let mut d = Draft::new(pages::rules_base(&form, &json!({"features": []})), &["rule"]);
        d.put("rules", json!(["Be kind", "No spam"]));
        d.put("enabled", true.into());
        let body = Value::Object(pages::rules_body(&d));
        assert_eq!(body["enabled"], true);
        assert_eq!(body["form_fields"][0]["values"], json!(["Be kind", "No spam"]));
        assert_eq!(body["form_fields"][1]["label"], "Why?");
    }

    #[test]
    fn every_page_draws_with_and_without_its_data() {
        for (_, pages) in GROUPS {
            for &(tab, ..) in pages {
                for (features, answer) in [(json!([]), json!([])), (json!(["COMMUNITY", "GUILD_TAGS", "VANITY_URL", "INVITES_DISABLED"]), json!({}))] {
                    let (mut s, _rx) = opened(tab);
                    s.admin.lists.get_mut("/guilds/100").unwrap().as_mut().unwrap()["features"] = features;
                    for path in sources(tab, "100", perm::ALL) {
                        let answer = if matches!(tab, Tab::Welcome | Tab::Onboarding) { json!({}) } else { answer.clone() };
                        s.admin.lists.entry(path).or_insert(Ok(answer));
                    }
                    s.settle_draft();
                    let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 700.0), rune::Env::new(true, 1.0));
                    for _ in 0..3 {
                        rt.settle_all();
                        rt.frame(1.0 / 60.0);
                    }
                    assert!(rt.find_by_role("button", "Close").is_ok(), "{tab:?}");
                }
            }
        }
    }
}
