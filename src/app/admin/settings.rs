//! The server settings: the window's frame, its pages, and the draft an open page edits.

use super::*;
use crate::app::dialog::PageKind;
use crate::app::settings::screen;
pub(super) use crate::app::settings::screen::{card, link, para, room, rule, sheet, strong, switch, title};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Tab {
    #[default]
    Profile,
    Tag,
    Engagement,
    Boosts,
    BoostStatus,
    Emoji,
    Stickers,
    Soundboard,
    Members,
    Roles,
    Invites,
    Access,
    Integrations,
    Apps,
    Safety,
    AutoMod,
    Log,
    Bans,
    Community,
    Welcome,
    Onboarding,
    Monetization,
    Subscriptions,
    Widget,
    Template,
    Vanity,
}

/// Adding emoji, stickers and sounds, and changing one's own.
pub(super) const CREATE_EXPRESSIONS: u64 = 1 << 43;
const EXPRESSIONS: u64 = perm::MANAGE_GUILD_EXPRESSIONS | CREATE_EXPRESSIONS;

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
    ("Apps", &[
        (Tab::Integrations, "Integrations", perm::MANAGE_GUILD | perm::MANAGE_WEBHOOKS),
        (Tab::Apps, "App Directory", perm::MANAGE_GUILD | perm::MANAGE_WEBHOOKS),
    ]),
    ("Moderation", &[
        (Tab::Safety, "Safety Setup", perm::MANAGE_GUILD),
        (Tab::AutoMod, "AutoMod", perm::MANAGE_GUILD),
        (Tab::Log, "Audit Log", perm::VIEW_AUDIT_LOG),
        (Tab::Bans, "Bans", perm::BAN_MEMBERS),
    ]),
    ("Community", &[(Tab::Community, "Overview", perm::MANAGE_GUILD), (Tab::Onboarding, "Onboarding", perm::MANAGE_GUILD | perm::MANAGE_ROLES), (Tab::Welcome, "Welcome Screen", perm::MANAGE_GUILD), (Tab::Monetization, "Monetization", perm::MANAGE_GUILD)]),
    ("Other", &[
        (Tab::Widget, "Widget", perm::MANAGE_GUILD),
        (Tab::Template, "Server Template", perm::MANAGE_GUILD),
        (Tab::Vanity, "Custom Invite Link", perm::MANAGE_GUILD),
    ]),
];

/// Whether `powers` open a page that needs one of `needs`.
fn opens(tab: Tab, needs: u64, powers: u64) -> bool {
    // Discord takes onboarding only from those who may change both the server and its roles.
    if tab == Tab::Onboarding { powers & needs == needs } else { powers & needs != 0 }
}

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
        // Which apps are in the server already.
        Tab::Apps if powers & perm::MANAGE_GUILD != 0 => of("integrations"),
        Tab::BoostStatus => boosts::sources(guild),
        Tab::AutoMod => of("auto-moderation/rules"),
        Tab::Bans => vec![log::bans_path(guild)],
        Tab::Welcome => of("welcome-screen"),
        Tab::Onboarding => of("onboarding"),
        Tab::Widget => of("widget"),
        Tab::Template => of("templates"),
        Tab::Vanity => of("vanity-url"),
        Tab::Engagement | Tab::Boosts | Tab::Members | Tab::Apps | Tab::Safety | Tab::Log | Tab::Community | Tab::Monetization | Tab::Subscriptions => Vec::new(),
    }
}

/// What the open page would change, against what Discord sent.
#[derive(Default)]
pub struct Draft {
    base: Value,
    texts: Vec<(&'static str, TextEdit)>,
    set: serde_json::Map<String, Value>,
    /// Why saving failed, unless one field is to blame.
    pub(super) error: Option<String>,
    fault: Option<Fault>,
    saving: bool,
}

/// What a draft held when it was sent.
struct Sent {
    texts: Vec<String>,
    set: serde_json::Map<String, Value>,
    /// The only thing changed, when that is a text: what Discord won't have is about it.
    only: Option<(&'static str, String)>,
}

/// What is wrong with a field. Changing its text takes the complaint back.
struct Fault {
    key: &'static str,
    why: String,
    text: String,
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

    pub(super) fn blame(&mut self, key: &'static str, why: impl Into<String>) {
        self.fault = Some(Fault { key, why: why.into(), text: self.typed(key).to_owned() });
    }

    fn faulty(&self) -> Option<&Fault> {
        self.fault.as_ref().filter(|f| self.typed(f.key) == f.text)
    }

    /// What is wrong with a field as it is now.
    pub(super) fn fault(&self, key: &str) -> Option<&str> {
        self.faulty().filter(|f| f.key == key).map(|f| f.why.as_str())
    }

    fn send(&mut self) -> Sent {
        self.saving = true;
        let mut changed = self.texts.iter().filter(|(k, e)| e.text != str_of(&self.base, k));
        let only = changed.next().filter(|_| self.set.is_empty() && changed.next().is_none()).map(|(k, e)| (*k, e.text.clone()));
        Sent { texts: self.texts.iter().map(|t| t.1.text.clone()).collect(), set: self.set.clone(), only }
    }

    /// Starts from what was sent and what Discord made of it, keeping what changed since.
    fn saved(&mut self, sent: Sent, answer: &Value) {
        let mut later = serde_json::Map::new();
        for key in sent.set.keys().chain(self.set.keys()) {
            let now = self.value(key);
            if now != sent.set.get(key).unwrap_or(&self.base[key]) {
                later.insert(key.clone(), now.clone());
            }
        }
        for (key, value) in sent.set {
            self.base[key] = value;
        }
        for ((key, _), text) in self.texts.iter().zip(&sent.texts) {
            self.base[*key] = text.as_str().into();
        }
        for (key, value) in answer.as_object().into_iter().flatten() {
            self.base[key] = value.clone();
        }
        for ((key, edit), text) in self.texts.iter_mut().zip(&sent.texts) {
            // Discord trims, among others.
            if edit.text == *text && edit.text != str_of(&self.base, key) {
                *edit = TextEdit::new(str_of(&self.base, key));
            }
        }
        self.set = later;
    }

    /// The first changed field Discord would refuse, and why.
    fn check(&self, tab: Tab) -> Result<(), (&'static str, String)> {
        for (key, edit) in self.texts.iter().filter(|(k, e)| e.text != str_of(&self.base, k)) {
            let text = edit.text.trim();
            let count = text.chars().count();
            let most = |most: usize| (count > most).then(|| tf!("Use at most {most} characters.", most = most));
            let why = match (tab, *key) {
                (Tab::Profile, "name") => (!(2..=100).contains(&count)).then(|| tr("A server name has 2 to 100 characters.").to_owned()),
                (Tab::Profile | Tab::Community, "description") => most(300),
                (Tab::Welcome, "description") => most(140),
                (Tab::Tag, "tag") => (!(2..=4).contains(&count)).then(|| tr("A tag has 2 to 4 characters.").to_owned()),
                (Tab::Tag, _) => (count > 0 && people::profile::parse_color(text).is_none()).then(|| tr("Write the colour as # and six hex digits.").to_owned()),
                (Tab::Vanity, "code") => text
                    .chars()
                    .any(|c| !c.is_ascii_alphanumeric() && c != '-')
                    .then(|| tr("Use letters, digits and dashes only.").to_owned()),
                _ => None,
            };
            if let Some(why) = why {
                return Err((*key, why));
            }
        }
        Ok(())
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
        GROUPS.iter().flat_map(|g| g.1).find(|t| opens(t.0, t.2, powers)).map(|t| t.0)
    }

    /// Whether our roles still let us see the open page; they can change under it.
    fn sees_tab(&self) -> bool {
        let powers = self.powers(&self.admin.guild);
        // Any member may look at the boosts and at what the server sells, and manage their own.
        matches!(self.admin.tab, Tab::BoostStatus | Tab::Subscriptions) || GROUPS.iter().flat_map(|g| g.1).any(|t| t.0 == self.admin.tab && opens(t.0, t.2, powers))
    }

    pub(super) fn open_settings(&mut self, guild: &str, tab: Tab, tx: &mut Tx) {
        // Member menus on these pages act in the open server.
        if self.location.guild.as_deref() != Some(guild) {
            self.visit_guild(guild, tx);
        }
        self.admin.guild = guild.to_owned();
        self.admin.draft = Draft::default();
        self.admin.lists.clear();
        self.forget_apps();
        self.admin.boosts.reopen();
        self.admin.reload = Reload::default();
        self.load_list(format!("/guilds/{guild}"));
        self.open_tab(tab);
        let g = guild.to_owned();
        self.open_bare_page(tr("Server settings"), PageKind::ServerSettings, move |s, p| view(s, &g, p));
        self.settings.list_open = screen::narrow(self);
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
        a.page = 0;
        self.settings.list_open = false;
        for path in sources(tab, &guild, self.powers(&guild)) {
            self.load_list(path);
        }
        match tab {
            Tab::Members => self.search_members(),
            Tab::Log => self.load_log(false),
            Tab::Apps => self.open_apps(),
            Tab::Subscriptions => self.load_tier_page(),
            Tab::Monetization => self.load_monetization(),
            _ => {}
        }
        self.settle_draft();
    }

    /// Whether unsaved changes stop leaving the page; the bar flashes to say so.
    pub(in crate::app) fn keeps_draft(&mut self) -> bool {
        let open = self.overlays.pages.last().is_some_and(|p| p.kind == PageKind::ServerSettings);
        let kept = open && self.admin.draft.dirty() && self.sees_tab();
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
            Tab::Monetization => (got(subscriptions::store_path(&guild)).map(monetization::store_base), &["description", "store_page_trailer_url", "store_page_primary_color"]),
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
        if self.admin.tab == Tab::Access {
            // A rule that was written but not added is meant too.
            self.add_typed_rule();
        }
        if !self.admin.draft.dirty() {
            return;
        }
        self.admin.draft.error = None;
        self.admin.draft.fault = None;
        if let Err((key, why)) = self.admin.draft.check(self.admin.tab) {
            return self.admin.draft.blame(key, why);
        }
        let guild = self.admin.guild.clone();
        let mut changes = self.admin.draft.changes();
        let path = match self.admin.tab {
            Tab::Profile | Tab::Tag => format!("/guilds/{guild}/profile"),
            Tab::Engagement | Tab::Boosts | Tab::Community => format!("/guilds/{guild}"),
            Tab::Welcome => format!("/guilds/{guild}/welcome-screen"),
            Tab::Onboarding => {
                changes = onboarding::body(&self.admin.draft);
                format!("/guilds/{guild}/onboarding")
            }
            Tab::Vanity => format!("/guilds/{guild}/vanity-url"),
            Tab::Monetization => {
                match monetization::store_body(changes) {
                    Ok(body) => changes = body,
                    Err((key, why)) => return self.admin.draft.blame(key, why),
                }
                subscriptions::store_path(&guild)
            }
            Tab::Access => {
                changes = pages::rules_body(&self.admin.draft);
                format!("/guilds/{guild}/member-verification")
            }
            Tab::Roles => {
                let Some(role) = self.admin.role.clone() else { return };
                match roles::role_body(changes) {
                    Ok(body) => changes = body,
                    Err((key, why)) => return self.admin.draft.blame(key, why),
                }
                format!("/guilds/{guild}/roles/{role}")
            }
            _ => return,
        };
        let sent = self.admin.draft.send();
        let tab = self.admin.tab;
        let method = if tab == Tab::Onboarding { "PUT" } else { "PATCH" };
        self.call_typed(Request::new(method, path.clone()).body(Value::Object(changes)), move |s, result, tx| {
            if s.admin.tab != tab || !s.admin.draft.saving {
                return;
            }
            s.admin.draft.saving = false;
            match result {
                Ok(answer) => {
                    s.admin.draft.saved(sent, &answer);
                    if !s.admin.draft.set.contains_key("icon") {
                        s.assets.images.remove(NEW_ICON);
                    }
                    match tab {
                        // The old lists would bring the old values back until the new ones are here.
                        Tab::Vanity => s.load_list(path),
                        Tab::Access | Tab::Welcome => {
                            s.admin.lists.insert(path, Ok(answer));
                            // Whether the page is on is one of the server's features.
                            s.load_list(format!("/guilds/{}", s.admin.guild));
                        }
                        Tab::Roles => {
                            s.take_role(&answer);
                            s.settle_draft();
                        }
                        _ => {
                            s.admin.lists.insert(path, Ok(answer));
                            s.settle_draft();
                        }
                    }
                }
                Err(e) => match sent.only.filter(|(key, text)| e.invalid && s.admin.draft.typed(key) == text) {
                    Some((key, _)) => {
                        s.admin.draft.blame(key, e.why);
                        s.show_fault(tx);
                    }
                    None => s.admin.draft.error = Some(e.why),
                },
            }
        });
    }

    /// Goes to the field that kept the draft from being saved.
    pub(super) fn show_fault(&self, tx: &mut Tx) {
        if let Some(fault) = self.admin.draft.faulty() {
            tx.scroll_into_view(format!("draft-{}", fault.key));
            tx.focus(format!("draft-{}", fault.key), false);
        }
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

fn view(s: &State, guild: &str, p: &Pal) -> El {
    let a = &s.admin;
    let powers = s.powers(guild);
    let server = a.lists.get(&format!("/guilds/{guild}")).and_then(|r| r.as_ref().ok());
    let community = server.is_some_and(|g| has_feature(g, "COMMUNITY"));
    let name = s.guilds.list().iter().find(|g| g.id == guild).map_or("", |g| g.name.as_str());
    let mut nav = Vec::new();
    let mut page = match a.tab {
        Tab::BoostStatus => tr("Server Boost Status"),
        Tab::Subscriptions => tr("Server Subscriptions"),
        _ => tr("Server settings"),
    };
    for (heading, pages) in GROUPS {
        let open: Vec<_> = pages.iter().filter(|t| opens(t.0, t.2, powers) && (!matches!(t.0, Tab::Welcome | Tab::Onboarding) || community)).collect();
        if open.is_empty() {
            continue;
        }
        if !heading.is_empty() {
            nav.push(screen::line(p));
        }
        match heading {
            "" => nav.push(screen::heading(name, p).max_lines(1)),
            "Other" => {}
            h => nav.push(screen::heading(tr(h), p)),
        }
        for &&(tab, name, _) in &open {
            let name = if tab == Tab::Community && !community { tr("Enable Community") } else { tr(name) };
            if a.tab == tab {
                page = name;
            }
            nav.push(screen::section(format!("server-tab-{tab:?}"), name, a.tab == tab, p, move |s| s.open_tab(tab)));
        }
    }
    nav.push(if nav.is_empty() { screen::heading(name, p).max_lines(1) } else { screen::line(p) });
    nav.push(screen::section("server-tab-BoostStatus", tr("Server Boost Status"), a.tab == Tab::BoostStatus, p, |s| s.open_tab(Tab::BoostStatus)));
    if s.guilds.info(guild).is_some_and(|i| i.subscriptions) || a.tab == Tab::Subscriptions {
        nav.push(screen::section("server-tab-Subscriptions", tr("Server Subscriptions"), a.tab == Tab::Subscriptions, p, |s| s.open_tab(Tab::Subscriptions)));
    }
    if s.guilds.info(guild).and_then(|i| i.owner_id.as_deref()).is_some_and(|o| s.is_me(o)) {
        let g = guild.to_owned();
        nav.push(screen::line(p));
        nav.push(
            screen::item("server-delete", tr("Delete Server"), false, p.danger, p)
                .role("button")
                .child(rune::icon(&icons::DELETE, sc(16.0)).color(p.danger))
                .on_press(move |s: &mut State, tx: &mut Tx| s.ask_delete_server(&g, tx)),
        );
    }
    let seen = s.sees_tab();
    let body = match a.tab {
        _ if !seen && a.draft.dirty() => lock_note(tr("Your roles no longer let you see this page. What you changed on it was not saved."), p),
        _ if !seen => lock_note(tr("Your roles no longer let you see this page."), p),
        Tab::Profile => pages::profile(s, guild, p),
        Tab::Tag => pages::tag(s, guild, p),
        Tab::Engagement => pages::engagement(s, guild, p),
        Tab::Boosts => pages::boosts(s, guild, p),
        Tab::BoostStatus => boosts::view(s, guild, p),
        Tab::Emoji => pages::emoji(s, guild, p),
        Tab::Stickers => pages::stickers(s, guild, p),
        Tab::Soundboard => pages::soundboard(s, guild, p),
        Tab::Members => members::members_view(s, guild, p),
        Tab::Roles => roles::roles_view(s, guild, p),
        Tab::Invites => pages::invites(s, guild, p),
        Tab::Access => pages::access(s, guild, p),
        Tab::Integrations => pages::integrations(s, guild, p),
        Tab::Apps => apps::view(s, guild, p),
        Tab::Safety => pages::safety(s, guild, p),
        Tab::AutoMod => pages::automod(s, guild, p),
        Tab::Log => log::log_view(s, guild, p),
        Tab::Bans => log::bans_view(s, guild, p),
        Tab::Community => pages::community(s, guild, p),
        Tab::Welcome => pages::welcome(s, guild, p),
        Tab::Onboarding => onboarding::view(s, guild, p),
        Tab::Monetization => monetization::view(s, guild, p),
        Tab::Subscriptions => subscriptions::view(s, guild, p),
        Tab::Widget => pages::widget(s, guild, p),
        Tab::Template => pages::template(s, guild, p),
        Tab::Vanity => pages::vanity(s, guild, p),
    };
    let parts = screen::Parts {
        title: tr("Server settings"),
        page,
        section: format!("{:?}{}{}{}", a.tab, if a.tab == Tab::Apps { a.apps.section() } else { String::new() }, if a.sub { "-sub" } else { "" }, a.role.as_ref().map_or(String::new(), |r| format!("-{r}-{:?}", a.role_tab))),
        search: None,
        list: nav,
        body,
        bar: (seen && a.draft.dirty()).then(|| bar(s)),
    };
    screen::frame(s, parts, p)
}

/// "Careful — you have unsaved changes!"
fn bar(s: &State) -> El {
    let d = &s.admin.draft;
    let nag = s.now < s.admin.nag_until;
    let narrow = screen::narrow(s);
    let words = match &d.error {
        Some(e) => e.clone(),
        None if s.admin.tab == Tab::Template => tr("Generate the template to keep what you wrote, or reset it to leave.").to_owned(),
        None if d.faulty().is_some() => tr("Fix the marked field to save your changes.").to_owned(),
        None => tr("Careful — you have unsaved changes!").to_owned(),
    };
    let color = if (d.error.is_some() || d.faulty().is_some()) && !nag { c("#fa777c") } else { Color::WHITE };
    let words = text(words).key("unsaved-words").font(style(16.0, 500.0)).color(color).wrap();
    let side = Some(sc(if narrow { 8.0 } else { 20.0 }));
    // The template page makes its template itself.
    let save = (s.admin.tab != Tab::Template).then(|| {
        solid("draft-save", if d.saving { tr("Saving…") } else { tr("Save Changes") }, c("#248046"), c("#1a6334"), |s, tx| {
            s.save_draft();
            s.show_fault(tx);
        })
        .usable(!d.saving)
    });
    let tools = row().gap(sc(8.0)).center_y().child(locked(link("draft-reset", tr("Reset"), Color::WHITE, |s, _| s.reset_draft()), d.saving)).children(save);
    let bar = if narrow {
        // Beside the buttons the words would be squeezed into a column.
        col().pt(sc(12.0)).pb(sc(10.0)).child(words.w_full()).child(tools.w_full().justify_end())
    } else {
        row().center_y().child(words.w(0.0).grow(1.0).min_w(0.0)).child(tools)
    };
    bar.key("unsaved-bar")
        .role("status")
        .pin(side, None, side, side.filter(|_| narrow).or(Some(sc(20.0))))
        .min_h(sc(52.0))
        .pl(sc(16.0))
        .pr(sc(10.0))
        .gap(sc(8.0))
        .radius(sc(5.0))
        .fill(if nag { c("#da373c") } else { c("#111214") })
}

// What the pages are made of

/// A control we can't use now, dimmed. Why goes beside it.
pub(super) fn locked(e: El, on: bool) -> El {
    e.usable(!on)
}

/// Why something on the page can't be changed.
pub(super) fn lock_note(why: &str, p: &Pal) -> El {
    card(p).child(
        row()
            .w_full()
            .padding(sc(12.0))
            .gap(sc(10.0))
            .center_y()
            .child(rune::icon(&icons::LOCK, sc(18.0)).color(p.muted))
            .child(para(why, p).w(0.0).grow(1.0).min_w(0.0)),
    )
}

/// What is wrong with a field of the draft, for under it.
pub(super) fn fault(s: &State, key: &str, p: &Pal) -> Option<El> {
    let why = s.admin.draft.fault(key)?;
    Some(text(why.to_owned()).key(format!("fault-{key}")).role("status").font(style(13.0, 500.0)).color(p.danger).w_full().wrap())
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
        .reacts_deep(hover)
        .child(text(label.to_owned()).font(style(14.0, 500.0)).color(Color::WHITE))
        .on_press(on)
}

pub(super) fn primary(key: impl Into<String>, label: &str, p: &Pal, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    solid(key, label, p.blurple, p.blurple_hover, on)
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
        .reacts(p.selected)
        .child(rune::icon(glyph, sc(16.0)).color(color))
        .on_press(on)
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
        .child(switch(key, name, on, p, press))
}

/// A one-line field of the draft.
pub(super) fn input(s: &State, key: &'static str, label: &str, p: &Pal) -> El {
    let Some(edit) = s.admin.draft.text(key) else { return el() };
    let wrong = s.admin.draft.fault(key).is_some();
    text_input(edit, body_style())
        .key(format!("draft-{key}"))
        .label(label.to_owned())
        .color(p.text)
        .w_full()
        .padding(sc(10.0))
        .radius(sc(3.0))
        .border(1.0, if wrong { p.danger } else { Color::TRANSPARENT })
        .invalid(wrong)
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
        .children(fault(s, key, p))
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
    let (pick, key): (_, String) = (Rc::new(pick), key.into());
    let at = key.clone();
    outlined(row(), p)
        .key(key)
        .role("combobox")
        .has_popup(rune::HasPopup::Menu)
        .label(format!("{label}: {shown}"))
        .focusable(true)
        .w_full()
        .h(sc(40.0))
        .px(sc(12.0))
        .center_y()
        .radius(sc(4.0))
        .fill(p.input)
        .reacts(p.selected)
        .child(text(shown.to_owned()).font(style(16.0, 400.0)).color(p.text).grow(1.0).shrink())
        .child(text("⌄").font(style(16.0, 700.0)).color(p.muted))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let items = options.iter().map(|(value, label)| {
                let (pick, value) = (pick.clone(), value.clone());
                MenuItem::new(label.clone(), move |s, _| pick(s, &value))
            });
            s.open_menu_from(at.clone(), items.collect(), tx)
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
        .description(hint.to_owned())
        .checked(on)
        .focusable(true)
        .w_full()
        .radius(sc(4.0))
        .fill(p.side)
        .chosen(on, p)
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
                        .child(text(name.to_owned()).font(style(16.0, 500.0)).color(p.text).w_full().wrap())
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
    row().key(key).w_full().min_h(sc(56.0)).px(sc(8.0)).gap(sc(12.0)).center_y().radius(sc(4.0)).reacts(p.hover)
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
        Some(Err(e)) => Some(list_failed(path, e, p)),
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
    s.open_bare_page("Server settings", PageKind::ServerSettings, |s, p| view(s, "100", p));
}

pub(in crate::app) fn scene_server_settings(s: &mut State) {
    scene_open(s, Tab::Profile);
    s.admin.draft.type_in("name", "Rune Club!");
}

pub(in crate::app) fn scene_list(s: &mut State) {
    scene_open(s, Tab::Profile);
    s.settings.list_open = true;
}

pub(in crate::app) fn scene_invalid(s: &mut State) {
    scene_open(s, Tab::Profile);
    s.admin.draft.type_in("name", "R");
    s.save_draft();
}

pub(in crate::app) fn scene_refused(s: &mut State) {
    scene_server_settings(s);
    s.admin.draft.error = Some("HTTP 429: You are being rate limited. Try again in 12 seconds.".into());
}

/// Our roles stopped allowing the page while it was open.
pub(in crate::app) fn scene_lost(s: &mut State) {
    scene_restricted(s, Tab::Engagement, perm::MANAGE_ROLES);
    s.admin.draft.put("afk_timeout", 60.into());
}

/// Another's server, where our only role is under one with a long name and over "Artist".
pub(super) fn scene_restricted(s: &mut State, tab: Tab, powers: u64) {
    scene_open(s, tab);
    let info = s.guilds.info_mut("100").expect("the scene's server");
    info.owner_id = Some("9".into());
    info.my_roles = vec!["5".into()];
    for r in info.roles.iter_mut().filter(|r| r.id == "5") {
        r.permissions = powers;
    }
    let role = |id: &str, name: &str, position: i32, managed: bool| crate::model::GuildRole { id: id.into(), name: name.into(), color: 0xeb459e, position, managed, ..Default::default() };
    info.roles.push(role("7", "Keepers of the Shader Archive and the Northern Render Farm", 3, false));
    info.roles.push(role("8", "Build Bot", 1, true));
    s.admin.lists.insert("/guilds/100/roles/member-counts".into(), Ok(json!({"5": 2, "6": 9, "7": 3, "8": 1})));
}

pub(in crate::app) fn scene_role_locked(s: &mut State) {
    scene_restricted(s, Tab::Roles, perm::MANAGE_ROLES | perm::KICK_MEMBERS);
    s.open_role("7");
}

pub(in crate::app) fn scene_role_managed(s: &mut State) {
    scene_restricted(s, Tab::Roles, perm::MANAGE_ROLES | perm::KICK_MEMBERS);
    s.admin.role_tab = roles::RoleTab::Members;
    s.open_role("8");
    let bot = json!({"members": [{"member": {"user": {"id": "275928847299117063", "username": "build-bot", "bot": true}}}]});
    s.admin.lists.insert("role members 8".into(), Ok(bot));
}

pub(in crate::app) fn scene_permissions_locked(s: &mut State) {
    scene_restricted(s, Tab::Roles, perm::MANAGE_ROLES | perm::KICK_MEMBERS);
    s.admin.role_tab = roles::RoleTab::Permissions;
    s.open_role("6");
}

pub(in crate::app) fn scene_emoji_locked(s: &mut State) {
    scene_restricted(s, Tab::Emoji, CREATE_EXPRESSIONS);
    let me = s.session.me.as_ref().map(|m| m.id.clone());
    let list = json!([{"id": "31", "name": "rune_wave", "user": {"id": me, "username": "ann"}},
        {"id": "30", "name": "an_emoji_with_thirty_two_letters", "user": {"id": "9", "username": "bob"}}]);
    s.admin.lists.insert("/guilds/100/emojis".into(), Ok(list));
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

pub(in crate::app) fn scene_role_invalid(s: &mut State) {
    scene_role_edit(s);
    s.admin.draft.type_in("hex", "orange");
    s.save_draft();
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
    use crate::app::tests::settle;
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

    fn runtime(s: State, size: (f32, f32)) -> rune::Runtime<State> {
        let mut rt = rune::Runtime::new(s, crate::app::view, size, rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt
    }

    fn find(rt: &rune::Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key))
    }

    #[test]
    fn a_wrong_field_says_so_under_it_until_it_is_changed() {
        let (mut s, mut rx) = opened(Tab::Profile);
        s.admin.draft.type_in("name", "R");
        let mut rt = runtime(s, (360.0, 700.0));
        assert!(find(&rt, "fault-name").is_none(), "not before saving");
        rt.click("draft-save");
        settle(&mut rt);
        assert!(calls::next_call(&mut rx).is_none());
        let (field, fault) = (find(&rt, "draft-name").unwrap(), find(&rt, "fault-name").unwrap());
        assert_eq!(fault.text.as_deref(), Some("A server name has 2 to 100 characters."));
        assert!(fault.rect[1] >= field.rect[1] + field.rect[3] && fault.rect[1] < field.rect[1] + field.rect[3] + 30.0);
        rt.update(|s, _| s.draft_edit("name").text = "Ru".into());
        settle(&mut rt);
        assert!(find(&rt, "fault-name").is_none());
        rt.click("draft-save");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        // What Discord says about the only change belongs there too, but not a failing network.
        rt.update(|s, tx| s.finish_call(id, Err(Failure { why: "This name is taken.".into(), invalid: true, code: None }), tx));
        settle(&mut rt);
        assert_eq!(find(&rt, "fault-name").unwrap().text.as_deref(), Some("This name is taken."));
        rt.update(|s, _| s.save_draft());
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.finish_call(id, Err(Failure { why: "Discord wants a captcha".into(), invalid: false, code: None }), tx));
        assert!(rt.state.admin.draft.fault("name").is_none());
        assert_eq!(rt.state.admin.draft.error.as_deref(), Some("Discord wants a captcha"));
        // Nor is a field at fault for a value it no longer has.
        rt.update(|s, _| s.save_draft());
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| {
            s.draft_edit("name").text = "Rune".into();
            s.finish_call(id, Err(Failure { why: "This name is taken.".into(), invalid: true, code: None }), tx);
        });
        assert!(rt.state.admin.draft.fault("name").is_none() && rt.state.admin.draft.error.is_some());
    }

    #[test]
    fn what_changes_while_saving_is_kept_for_the_next_save() {
        let (mut s, mut rx) = opened(Tab::Profile);
        let mut tx = Tx::default();
        s.admin.draft.type_in("name", "New name ");
        s.admin.draft.put("visibility", 1.into());
        s.save_draft();
        let (id, _) = calls::next_call(&mut rx).unwrap();
        s.admin.draft.type_in("description", "Later");
        s.admin.draft.put("visibility", 2.into());
        s.answer_call(id, Ok(json!({"name": "New name", "description": "Graphics people.", "visibility": 1})), &mut tx);
        assert_eq!((s.admin.draft.typed("name"), s.admin.draft.typed("description")), ("New name", "Later"));
        s.leave_page();
        assert_eq!(s.overlays.pages.len(), 1, "the rest is still unsaved");
        s.save_draft();
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap(), json!({"description": "Later", "visibility": 2}), "putting a switch back is a change too");
        s.answer_call(id, Ok(json!({"name": "New name", "description": "Later", "visibility": 2})), &mut tx);
        assert!(!s.admin.draft.dirty());
    }

    #[test]
    fn a_saved_link_does_not_jump_back_while_it_is_fetched_again() {
        let (mut s, mut rx) = opened(Tab::Vanity);
        let mut tx = Tx::default();
        s.admin.lists.insert("/guilds/100/vanity-url".into(), Ok(json!({"code": "old", "uses": 3})));
        s.settle_draft();
        s.admin.draft.type_in("code", "new");
        s.save_draft();
        let (id, _) = calls::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"code": "new"})), &mut tx);
        assert!(!s.admin.draft.dirty() && s.admin.draft.typed("code") == "new");
        s.admin.draft.type_in("code", "newer");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.method, "GET");
        s.answer_call(id, Ok(json!({"code": "new", "uses": 0})), &mut tx);
        assert!(s.admin.draft.dirty() && s.admin.draft.typed("code") == "newer");
    }

    #[test]
    fn the_template_bar_says_how_to_get_out() {
        let (mut s, _rx) = calls::state();
        scene_template(&mut s);
        s.admin.draft.type_in("name", "Starter");
        let mut rt = runtime(s, (360.0, 700.0));
        rt.click("page-close");
        settle(&mut rt);
        assert_eq!(rt.state.overlays.pages.len(), 1);
        let words = find(&rt, "unsaved-words").unwrap();
        assert!(words.text.as_deref().is_some_and(|t| t.contains("Generate the template")));
        assert!(find(&rt, "template-make").is_some() && find(&rt, "draft-save").is_none());
        rt.click("draft-reset");
        settle(&mut rt);
        rt.click("page-close");
        assert!(rt.state.overlays.pages.is_empty());
    }

    #[test]
    fn the_unsaved_bar_stays_and_keeps_its_words_clear_of_its_buttons() {
        let (mut s, _rx) = opened(Tab::Profile);
        s.admin.draft.type_in("name", "Rune Club!");
        let mut rt = runtime(s, (360.0, 700.0));
        rt.click("page-close");
        settle(&mut rt);
        rt.click("settings-pages");
        settle(&mut rt);
        assert!(!rt.state.settings.list_open && rt.state.overlays.pages.len() == 1);
        let at = |key: &str| find(&rt, key).unwrap_or_else(|| panic!("no {key}")).rect;
        let (bar, words, reset, save) = (at("unsaved-bar"), at("unsaved-words"), at("draft-reset"), at("draft-save"));
        assert!(words[1] + words[3] <= reset[1] + 0.5 && reset[0] + reset[2] <= save[0] && bar[1] + bar[3] <= 700.0, "{bar:?} {words:?} {reset:?} {save:?}");
        rt.click("draft-reset");
        settle(&mut rt);
        assert!(find(&rt, "unsaved-bar").is_none());
        rt.click("page-close");
        assert!(rt.state.overlays.pages.is_empty());
    }

    #[test]
    fn a_notification_does_not_throw_away_changes() {
        let (mut s, _rx) = opened(Tab::Profile);
        let mut tx = Tx::default();
        s.admin.draft.type_in("name", "Rune Club!");
        s.open_notification("22", Some("100"), &mut tx);
        assert!(s.admin.draft.dirty() && s.overlays.pages.len() == 1 && s.location.channel.as_deref() != Some("22"));
        assert!(s.now < s.admin.nag_until, "the bar says why nothing opened");
        s.admin.nag_until = 0.0;
        // A link whose channel had to be fetched ends the same way.
        s.go_to(Some("100"), "22", None, &mut tx);
        assert!(s.overlays.pages.len() == 1 && s.now < s.admin.nag_until);
        s.reset_draft();
        s.open_notification("22", Some("100"), &mut tx);
        assert!(s.overlays.pages.is_empty() && s.location.channel.as_deref() == Some("22"));
    }

    #[test]
    fn a_rule_still_being_written_is_saved_with_the_rest() {
        let (mut s, mut rx) = calls::state();
        scene_access(&mut s);
        s.admin.draft.type_in("rule", " No spam ");
        s.leave_page();
        assert_eq!(s.overlays.pages.len(), 1, "it would be lost");
        s.save_draft();
        let (_, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap()["form_fields"][0]["values"], json!(["Be kind", "No spam"]));
    }

    #[test]
    fn a_role_above_ours_shows_everything_but_changes_nothing() {
        let (mut s, _rx) = calls::state();
        scene_role_locked(&mut s);
        let mut rt = runtime(s, (1040.0, 1400.0));
        for key in ["draft-name", "swatch-default", "role-hoist"] {
            assert!(find(&rt, key).unwrap_or_else(|| panic!("no {key}")).disabled, "{key}");
            let _ = rt.try_click(key);
        }
        assert!(!rt.state.admin.draft.dirty());
        let items = rt.state.role_items("100", "7");
        assert!(items.iter().filter(|i| matches!(i, MenuItem::Locked { .. })).count() == 3);
        // Ours to change is what is below us, but only permissions we have.
        rt.update(|s, _| {
            s.admin.role_tab = roles::RoleTab::Permissions;
            s.open_role("6");
        });
        settle(&mut rt);
        let off = |key: u64| find(&rt, &format!("permission-{key}")).unwrap().disabled;
        assert!(off(perm::MANAGE_CHANNELS) && !off(perm::MANAGE_ROLES) && !off(perm::KICK_MEMBERS));
    }

    #[test]
    fn only_our_own_emoji_can_be_changed_without_managing_them_all() {
        let (mut s, _rx) = calls::state();
        scene_emoji_locked(&mut s);
        let rt = runtime(s, (1040.0, 900.0));
        let off = |key: &str| find(&rt, key).unwrap_or_else(|| panic!("no {key}")).disabled;
        assert!(!off("emoji-add") && !off("rename-31") && !off("delete-31"));
        assert!(off("rename-30") && off("delete-30"));
        // Our own take the permission to add, which managing them all makes up for.
        let may = |powers: u64| {
            let (mut s, _rx) = calls::state();
            scene_restricted(&mut s, Tab::Emoji, powers);
            let mine = json!({"user": {"id": s.session.me.as_ref().unwrap().id}});
            let e = pages::Expressions::of(&s, "100");
            (e.change(&s, &mine), e.change(&s, &json!({"user": {"id": "9"}})))
        };
        assert_eq!(may(0), (false, false));
        assert_eq!(may(CREATE_EXPRESSIONS), (true, false));
        assert_eq!(may(perm::MANAGE_GUILD_EXPRESSIONS), (true, true));
    }

    #[test]
    fn losing_a_permission_closes_its_page_to_us() {
        let (mut s, _rx) = calls::state();
        scene_lost(&mut s);
        let mut rt = runtime(s, (1040.0, 700.0));
        assert!(find(&rt, "server-tab-Engagement").is_none() && find(&rt, "server-tab-Roles").is_some());
        assert!(find(&rt, "notify-0").is_none() && find(&rt, "unsaved-bar").is_none());
        assert!(rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("was not saved"))), "the lost changes are mentioned");
        rt.state.leave_page();
        assert!(rt.state.overlays.pages.is_empty(), "what can't be saved doesn't keep us");
        let onboarding = perm::MANAGE_GUILD | perm::MANAGE_ROLES;
        assert!(!opens(Tab::Onboarding, onboarding, perm::MANAGE_GUILD) && opens(Tab::Onboarding, onboarding, onboarding));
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
