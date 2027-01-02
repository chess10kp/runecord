//! Family Center: linking a parent's and a teen's accounts, and the week's activity Discord
//! shares between them. The activity is someone's private life: it is kept in memory only, while
//! the page is open, and every load starts by forgetting what came before.

use super::settings::entry;
use super::*;
use crate::app::settings::screen::{card, para, sheet, strong, switch};

const WEB: &str = "https://discord.com/family-center";
/// Discord's own link behind the code, followed by the teen's id and the code.
const INVITE: &str = "https://discord.com/feature/family-center/my-family/";
/// The most teens one parent can be connected to.
const MOST: usize = 8;

/// Where a link is, as Discord numbers it.
const ASKED: u64 = 1;
const CONNECTED: u64 = 2;
const DISCONNECTED: u64 = 3;
const DECLINED: u64 = 4;
const EXPIRED: u64 = 5;

/// What the summary lists, by Discord's number. Accepting a request names all of it.
const GROUPS: [(u64, &str); 8] = [
    (1, "Friends added"),
    (2, "Servers joined"),
    (3, "People and groups interacted with, by message or reaction"),
    (4, "Servers interacted with"),
    (5, "People and groups called"),
    (6, "Minutes in voice"),
    (7, "Purchases"),
    (8, "Gifts"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Age {
    /// Not answered yet.
    #[default]
    Asking,
    Adult,
    Minor,
    /// Discord doesn't know it either.
    Unknown,
}

/// What we are to Family Center. Links say so; before there are any, only our age tells what we
/// could become.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Parent,
    Teen,
    /// Someone asked to be our parent, and we haven't accepted.
    Asked,
    /// We asked a teen, who hasn't accepted.
    Waiting,
    Adult,
    Minor,
    Asking,
    Unknown,
}

impl Role {
    fn may_ask(self) -> bool {
        matches!(self, Self::Parent | Self::Waiting | Self::Adult)
    }

    fn may_show_code(self) -> bool {
        matches!(self, Self::Teen | Self::Asked | Self::Minor)
    }
}

struct Link {
    /// The person at the other end, where Discord's answer tells.
    other: Option<String>,
    /// We are the parent of this link.
    parent: bool,
    state: u64,
}

struct Activity {
    teen: String,
    /// The day it starts, from an id of that time.
    since: Option<String>,
    /// By [`GROUPS`]' number: how many, and the names of those Discord lists.
    groups: Vec<(u64, u64, Vec<String>)>,
}

struct Overview {
    links: Vec<Link>,
    names: HashMap<String, String>,
    activity: Option<Activity>,
}

struct Code {
    link: String,
    /// In Unix milliseconds.
    expires: i64,
}

#[derive(Default)]
enum Invite {
    #[default]
    None,
    Loading,
    Shown(Code),
    Expired,
    Failed(String),
}

#[derive(Default)]
pub(super) struct Family {
    /// Counts loads and clears, so that a late answer can't bring anything back.
    turn: u64,
    /// Nothing was asked for since the page was cleared.
    idle: bool,
    overview: Option<Result<Overview, Failure>>,
    age: Age,
    /// Whether Discord sends the weekly email.
    digest: Option<bool>,
    invite: Invite,
    busy: bool,
    /// Discord's page was opened to go on there.
    away: bool,
}

/// The end of access, as opposed to a passing problem.
fn revoked(e: &Failure) -> bool {
    matches!(e.status, Some(403 | 404))
}

fn now_ms() -> i64 {
    crate::clock::now().timestamp_millis()
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

fn names(v: &Value) -> impl Iterator<Item = (String, String)> {
    list(v, "users").filter_map(|u| {
        let user: User = serde_json::from_value(u.clone()).ok()?;
        let name = Some(user.display()).filter(|n| !n.is_empty())?.to_owned();
        Some((user.id, name))
    })
}

impl Link {
    fn of(v: &Value, me: &str) -> Self {
        let parent = v["link_type"] == 2;
        let ends = if parent { ["user_id", "requestor_id"] } else { ["requestor_id", "user_id"] };
        let other = ends.iter().filter_map(|k| v[*k].as_str()).find(|id| !id.is_empty() && *id != me);
        Self { other: other.map(str::to_owned), parent, state: v["link_status"].as_u64().unwrap_or(0) }
    }

    /// Every link in an answer. A teen's links have the same id at both ends, so the parents are
    /// only in the list of people beside them. Who is who is filled in where it can't be wrong:
    /// with as many people as links, all of them alike.
    fn all(v: &Value, me: &str) -> Vec<Self> {
        let mut links: Vec<Self> = list(v, "linked_users").map(|l| Self::of(l, me)).collect();
        let mut seen = HashSet::new();
        let people = list(v, "users").filter_map(|u| u["id"].as_str()).filter(|id| *id != me && links.iter().all(|l| l.other.as_deref() != Some(*id)));
        let people: Vec<&str> = people.filter(|id| seen.insert(*id)).collect();
        let mut nameless: Vec<&mut Self> = links.iter_mut().filter(|l| !l.parent && l.other.is_none()).collect();
        if nameless.len() == people.len() && nameless.windows(2).all(|two| two[0].state == two[1].state) {
            for (link, id) in nameless.iter_mut().zip(people) {
                link.other = Some(id.to_owned());
            }
        }
        links
    }
}

impl Activity {
    fn of(v: &Value) -> Option<Self> {
        let teen = v["teen_user_id"].as_str()?.to_owned();
        let mut known: HashMap<String, String> = names(v).collect();
        known.extend(list(v, "guilds").filter_map(|g| Some((g["id"].as_str()?.to_owned(), g["name"].as_str()?.to_owned()))));
        let groups = GROUPS.iter().filter_map(|(kind, _)| {
            let mut ids: Vec<&str> = list(v, "actions").filter(|a| a["display_type"] == *kind).filter_map(|a| a["entity_id"].as_str()).collect();
            let mut seen = HashSet::new();
            ids.retain(|id| seen.insert(*id));
            let named: Vec<String> = ids.iter().filter_map(|id| known.get(*id).cloned()).collect();
            let total = v["totals"][kind.to_string()].as_u64().unwrap_or(0).max(ids.len() as u64);
            (total > 0).then_some((*kind, total, named))
        });
        Some(Self { teen, since: v["range_start_id"].as_str().and_then(people::profile::created), groups: groups.collect() })
    }
}

impl Overview {
    fn of(v: &Value, me: &str) -> Self {
        let links = Link::all(v, me);
        let connected = |parent: bool, id: Option<&str>| links.iter().any(|l| l.state == CONNECTED && l.parent == parent && (id.is_none() || l.other.as_deref() == id));
        // A summary without a link that allows it isn't ours to keep.
        let activity = Activity::of(&v["teen_audit_log"]).filter(|a| if a.teen == me { connected(false, None) } else { connected(true, Some(&a.teen)) });
        Self { activity, names: names(v).chain(names(&v["teen_audit_log"])).collect(), links }
    }

    fn name(&self, id: &str) -> String {
        self.names.get(id).cloned().unwrap_or_else(|| tf!("Account {id}", id = id))
    }

    fn other(&self, l: &Link) -> String {
        l.other.as_ref().map_or_else(|| tr("Someone Discord didn't name").to_owned(), |id| self.name(id))
    }

    fn connected(&self) -> impl Iterator<Item = &Link> {
        self.links.iter().filter(|l| l.state == CONNECTED)
    }
}

impl Family {
    fn role(&self) -> Role {
        let has = |state: u64, parent: bool| self.overview.iter().flatten().flat_map(|o| &o.links).any(|l| l.state == state && l.parent == parent);
        match self.age {
            _ if has(CONNECTED, true) => Role::Parent,
            _ if has(CONNECTED, false) => Role::Teen,
            _ if has(ASKED, false) => Role::Asked,
            _ if has(ASKED, true) => Role::Waiting,
            Age::Asking => Role::Asking,
            Age::Adult => Role::Adult,
            Age::Minor => Role::Minor,
            Age::Unknown => Role::Unknown,
        }
    }
}

impl Age {
    /// From our own account. A verified age counts before the date of birth we once entered, which
    /// `nsfw_allowed` follows. An adult by Discord's inference alone isn't one against that date.
    fn of(v: &Value) -> Self {
        match (v["age_verification_status"].as_u64(), v["nsfw_allowed"].as_bool()) {
            (Some(2), _) => Self::Minor,
            (Some(3), _) | (Some(4), None) | (_, Some(true)) => Self::Adult,
            (Some(4), _) | (_, None) => Self::Unknown,
            (_, Some(false)) => Self::Minor,
        }
    }
}

/// The teen's id and the code in a link from their device.
fn parse_link(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    // Also as browsers show it, without the scheme, or just its end.
    let rest = text.strip_prefix(INVITE).or_else(|| text.strip_prefix(INVITE.trim_start_matches("https://"))).unwrap_or(text);
    let (id, code) = rest.split(['?', '#']).next()?.trim_end_matches('/').split_once('/')?;
    let whole = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b));
    whole.then(|| (id.to_owned(), code.to_owned()))
}

impl State {
    /// Forgets everything the page has shown.
    pub(in crate::app) fn drop_family(&mut self) {
        let turn = self.account.family.turn.wrapping_add(1);
        self.account.family = Family { turn, idle: true, ..Family::default() };
    }

    /// Called where the page may have been left.
    pub(in crate::app) fn left_family(&mut self) {
        if self.settings_page() != Some(SettingsPage::Family) && !self.account.family.idle {
            self.drop_family();
        }
    }

    pub(super) fn load_family(&mut self) {
        let away = self.account.family.away;
        self.drop_family();
        self.account.family.idle = false;
        self.account.family.away = away;
        let Some(me) = self.session.me.as_ref().map(|m| m.id.clone()) else { return };
        self.family_call(Request::get("/family-center/@me"), move |s, result, _| {
            if result.as_ref().is_err_and(revoked) {
                // Nothing of it stays, not even a code to link with.
                s.drop_family();
                s.account.family.idle = false;
            }
            s.account.family.overview = Some(result.map(|v| Overview::of(&v, &me)));
        });
        self.family_call(Request::get("/users/@me"), |s, result, _| {
            s.account.family.age = result.map_or(Age::Unknown, |v| Age::of(&v));
        });
        self.family_call(Request::get("/users/@me/email-settings"), |s, result, _| {
            s.account.family.digest = result.ok().and_then(|v| v["categories"]["family_center_digest"].as_bool());
        });
    }

    /// A request whose answer is dropped once the page was left or loaded again.
    fn family_call(&mut self, request: Request, then: impl FnOnce(&mut State, Result<Value, Failure>, &mut Tx) + 'static) {
        let turn = self.account.family.turn;
        self.call_typed(request, move |s, result, tx| {
            if s.account.family.turn == turn {
                then(s, result, tx);
            }
        });
    }

    /// Linking changes arrive as a change to our account.
    pub(super) fn family_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        if kind != "USER_UPDATE" || !data["linked_users"].is_array() || self.account.family.idle || self.settings_page() != Some(SettingsPage::Family) {
            return false;
        }
        self.load_family();
        true
    }

    pub(in crate::app) fn family_refocused(&mut self) {
        if std::mem::take(&mut self.account.family.away) && self.settings_page() == Some(SettingsPage::Family) {
            self.load_family();
        }
    }

    /// A code that ran out leaves the screen.
    pub(super) fn family_tick(&mut self, tx: &mut Tx) -> bool {
        let Invite::Shown(code) = &self.account.family.invite else { return false };
        let left = code.expires - now_ms();
        if left > 0 {
            tx.wake_after(std::time::Duration::from_millis(left as u64));
            return false;
        }
        self.account.family.invite = Invite::Expired;
        true
    }

    fn open_family_web(&mut self, tx: &mut Tx) {
        self.account.family.away = self.open_web(WEB, tx);
    }

    fn get_family_code(&mut self) {
        let Some(me) = self.session.me.as_ref().map(|m| m.id.clone()) else { return };
        if !self.account.family.role().may_show_code() || matches!(self.account.family.invite, Invite::Loading) {
            return;
        }
        self.account.family.invite = Invite::Loading;
        self.family_call(Request::get("/family-center/@me/link-code"), move |s, result, _| {
            s.account.family.invite = match result {
                Ok(v) => match (v["link_code"].as_str().filter(|c| !c.is_empty()), v["expires_at"].as_i64()) {
                    (Some(code), Some(expires)) => Invite::Shown(Code { link: format!("{INVITE}{me}/{code}"), expires }),
                    _ => Invite::Failed(tr("Discord sent no code.").into()),
                },
                Err(e) => Invite::Failed(e.why),
            };
        });
    }

    /// Asks a teen to connect, with the link their device shows.
    fn ask_family_link(&mut self, tx: &mut Tx) {
        let fields = vec![
            Field::note(tr("On your teen's device, open Family Center and show the code. Copy the link behind it and paste it here.")),
            Field::note(tr("They have to accept before you see anything, and they see the same summary as you.")),
            Field::text("link", tr("Link from their device"), ""),
        ];
        self.open_dialog(Dialog::new(tr("Connect to a teen"), tr("Send request"), fields, |s, v, _| {
            let Some((id, code)) = parse_link(v.text("link")) else {
                return s.dialog_error(tr("That isn't a Family Center link."));
            };
            if s.is_me(&id) {
                return s.dialog_error(tr("That link is your own."));
            }
            s.submit_call(Request::post("/users/@me/linked-users", json!({"recipient_id": id, "code": code})), |s, _, _| {
                s.toast(tr("Request sent"));
                s.family_changed();
            });
        }), tx);
    }

    /// Loads again after a change, if the page is still there to show it. One that was cleared
    /// stays so: its account may be behind another by now.
    fn family_changed(&mut self) {
        if !self.account.family.idle && self.settings_page() == Some(SettingsPage::Family) {
            self.load_family();
        }
    }

    fn change_link(&mut self, other: &str, state: u64, done: &'static str) {
        if std::mem::replace(&mut self.account.family.busy, true) {
            return;
        }
        let turn = self.account.family.turn;
        let body = json!({"link_status": state, "linked_user_id": other});
        self.call_typed(Request::patch("/users/@me/linked-users", body), move |s, result, _| {
            if s.account.family.turn == turn {
                s.account.family.busy = false;
            }
            match result {
                Ok(_) => {
                    s.toast(done);
                    s.family_changed();
                }
                Err(e) => {
                    s.overlays.notice = Some(tf!("Could not change the connection: {e}", e = e.why));
                    // The other side may have ended it: what we hold of it goes too.
                    if revoked(&e) {
                        s.family_changed();
                    }
                }
            }
        });
    }

    fn ask_accept_link(&mut self, other: String, name: &str, tx: &mut Tx) {
        let shared = GROUPS.iter().map(|g| tr(g.1)).collect::<Vec<_>>().join("\n");
        let fields = vec![
            Field::note(tf!("{name} will see this about your last 7 days:", name = name)),
            Field::note(shared),
            Field::note(tr("They can't read what you write. Either of you can disconnect at any time.")),
        ];
        self.open_dialog(Dialog::new(tf!("Connect with {name}?", name = name), tr("Accept"), fields, move |s, _, _| {
            s.close_dialog();
            s.change_link(&other, CONNECTED, tr("Connected"));
        }), tx);
    }

    fn ask_unlink(&mut self, other: String, name: &str, parent: bool, tx: &mut Tx) {
        let ask = if parent {
            tf!("You will no longer see {name}'s activity. To connect again, they have to accept a new request.", name = name)
        } else {
            tf!("{name} will no longer see your activity. To connect again, you have to accept a new request.", name = name)
        };
        self.open_dialog(Dialog::confirm(tr("Disconnect"), ask, tr("Disconnect"), move |s, _, _| {
            s.close_dialog();
            s.change_link(&other, DISCONNECTED, tr("Disconnected"));
        }), tx);
    }

    fn set_family_digest(&mut self, on: bool) {
        if std::mem::replace(&mut self.account.family.busy, true) {
            return;
        }
        let body = json!({"settings": {"categories": {"family_center_digest": on}}});
        self.family_call(Request::patch("/users/@me/email-settings", body), move |s, result, _| {
            s.account.family.busy = false;
            match result {
                Ok(v) => s.account.family.digest = Some(v["categories"]["family_center_digest"].as_bool().unwrap_or(on)),
                Err(e) => s.overlays.notice = Some(tf!("Could not save that: {e}", e = e.why)),
            }
        });
    }
}

/// A named part of the page.
fn part(name: &str, body: impl IntoIterator<Item = El>, p: &Pal) -> El {
    col().role("group").label(name.to_owned()).w_full().gap(sc(8.0)).child(strong(name, p)).children(body)
}

fn web_button(key: impl Into<String>, p: &Pal) -> El {
    button(key, tr("Open on Discord"), Tone::Plain, p, |s, tx| s.open_family_web(tx))
}

pub(in crate::app) fn page(s: &State, p: &Pal) -> El {
    let f = &s.account.family;
    let again = |label: &str| row().child(button("family-retry", label, Tone::Plain, p, |s, _| s.load_family()));
    let overview = match &f.overview {
        // The list of settings was opened over it, or another account was.
        None if f.idle => return sheet().child(para(tr("This was cleared when you left the page."), p)).child(again(tr("Show again"))),
        None => return ghost_cards(tr("Loading…"), p),
        Some(Err(e)) if revoked(e) => {
            return sheet()
                .child(para(tr("Discord doesn't share Family Center with this account, or no longer does. Nothing of it is kept here."), p))
                .child(row().gap(sc(8.0)).child(again(tr("Try again"))).child(web_button("family-web", p)));
        }
        Some(Err(e)) => return failed("family-retry", tf!("Could not load this: {e}", e = e.why), p, |s, _| s.load_family()),
        Some(Ok(overview)) => overview,
    };
    let role = f.role();
    sheet()
        .child(role_view(role, p))
        // For a look back before things were finished on Discord's page.
        .child(again(tr("Refresh")))
        .children(people_view(s, overview, p))
        .children(link_view(s, role, overview, p))
        .children(activity_view(s, role, overview, p))
        .child(settings_view(s, role, p))
}

fn role_view(role: Role, p: &Pal) -> El {
    let (title, words) = match role {
        Role::Parent => (tr("You're a parent or guardian"), tr("You see who your teen is in touch with, never what they write.")),
        Role::Teen => (tr("You're a connected teen"), tr("Your family sees who you're in touch with, never what you write.")),
        Role::Asked => (tr("Someone wants to connect with you"), tr("They see nothing of yours unless you accept.")),
        Role::Waiting => (tr("Your request is waiting"), tr("You see nothing of theirs unless they accept.")),
        Role::Adult => (tr("No one is connected yet"), tr("You can connect to a teen with the code their device shows.")),
        Role::Minor => (tr("No one is connected yet"), tr("You can connect to a parent or guardian by showing them your code.")),
        Role::Asking => (tr("No one is connected yet"), tr("Loading…")),
        Role::Unknown => (tr("No one is connected yet"), tr("Discord didn't say how old this account is, so linking isn't offered here. Discord's own app can set it up.")),
    };
    card(p).key("family-role").padding(sc(16.0)).gap(sc(4.0)).child(strong(title, p).w_full().wrap()).child(para(words, p))
}

/// A name as it may be shown on a shared screen.
fn shared(s: &State, name: String) -> String {
    if s.hides_personal() { tr("This person").to_owned() } else { name }
}

fn people_view(s: &State, overview: &Overview, p: &Pal) -> Vec<El> {
    let busy = s.account.family.busy;
    let line = |(at, l): (usize, &Link), under: &str, actions: Vec<El>| entry(&format!("family-link-{at}"), &shared(s, overview.other(l)), under, p, actions);
    let of = |state: u64, parent: bool| overview.links.iter().enumerate().filter(move |(_, l)| l.state == state && l.parent == parent);
    // Without knowing who it is, nothing can be said or sent about them.
    let elsewhere = |at: usize| vec![web_button(format!("family-web-{at}"), p)];
    let mut out = Vec::new();
    let asked: Vec<El> = of(ASKED, false)
        .map(|(at, l)| {
            let asks = tr("Wants to be your parent or guardian");
            let Some(id) = &l.other else { return line((at, l), asks, elsewhere(at)) };
            let (yes, no, name) = (id.clone(), id.clone(), shared(s, overview.name(id)));
            let accept = button(format!("family-accept-{at}"), tr("Accept"), Tone::Primary, p, {
                let name = name.clone();
                move |s: &mut State, tx: &mut Tx| s.ask_accept_link(yes.clone(), &name, tx)
            });
            let decline = button(format!("family-decline-{at}"), tr("Decline"), Tone::Plain, p, move |s, _| s.change_link(&no, DECLINED, tr("Request declined")));
            line((at, l), asks, vec![accept.label(tf!("Accept {name}", name = name)).usable(!busy), decline.label(tf!("Decline {name}", name = name)).usable(!busy)])
        })
        .chain(of(ASKED, true).map(|l| line(l, tr("Waiting for them to accept"), Vec::new())))
        .collect();
    if !asked.is_empty() {
        out.push(part(tr("Requests"), asked, p));
    }
    let connected: Vec<El> = of(CONNECTED, true)
        .chain(of(CONNECTED, false))
        .map(|(at, l)| {
            let parent = l.parent;
            let whose = if parent { tr("Your teen") } else { tr("Your parent or guardian") };
            let Some(id) = l.other.clone() else { return line((at, l), whose, elsewhere(at)) };
            let name = shared(s, overview.name(&id));
            let label = tf!("Disconnect {name}", name = name);
            let end = button(format!("family-unlink-{at}"), tr("Disconnect"), Tone::Plain, p, move |s, tx| s.ask_unlink(id.clone(), &name, parent, tx));
            line((at, l), whose, vec![end.label(label).usable(!busy)])
        })
        .collect();
    if !connected.is_empty() {
        out.push(part(tr("Connected people"), connected, p));
    }
    let past: Vec<El> = overview
        .links
        .iter()
        .enumerate()
        .filter(|(_, l)| !matches!(l.state, ASKED | CONNECTED))
        .map(|(at, l)| {
            let state = match l.state {
                DISCONNECTED => tr("Disconnected"),
                DECLINED => tr("Request declined"),
                EXPIRED => tr("Request expired"),
                _ => tr("Unknown"),
            };
            line((at, l), state, Vec::new())
        })
        .collect();
    if !past.is_empty() {
        out.push(part(tr("Earlier"), past, p));
    }
    out
}

fn link_view(s: &State, role: Role, overview: &Overview, p: &Pal) -> Option<El> {
    if role.may_ask() {
        let full = overview.connected().filter(|l| l.parent).count() >= MOST;
        let body = if full {
            para(tf!("You're connected to {count} teens, the most Discord allows.", count = MOST), p)
        } else {
            row().child(button("family-connect", tr("Connect to a teen"), Tone::Primary, p, |s, tx| s.ask_family_link(tx)))
        };
        return Some(part(tr("Connect someone"), [body], p));
    }
    if !role.may_show_code() {
        return None;
    }
    let get = |label: &str, tone| row().child(button("family-code", label, tone, p, |s, _| s.get_family_code()));
    let body = match &s.account.family.invite {
        Invite::None => vec![get(tr("Show my code"), Tone::Primary)],
        Invite::Loading => vec![para(tr("Getting a code…"), p)],
        Invite::Expired => vec![para(tr("The code expired."), p), get(tr("Get a new code"), Tone::Primary)],
        Invite::Failed(e) => vec![failed("family-code", tf!("Discord gave no code: {e}", e = e), p, |s, _| s.get_family_code())],
        Invite::Shown(_) if s.hides_personal() => vec![para(tr("Hidden by streamer mode"), p)],
        Invite::Shown(code) => {
            let (link, left) = (code.link.clone(), (code.expires - now_ms()) / 1000);
            vec![
                row().child(login::code_view(&code.link, tr("Family Center code to scan"))),
                para(tr("Your parent or guardian scans this with Discord on their phone. You then get a request to accept."), p),
                para(tf!("It expires {when}.", when = markdown::relative(left)), p),
                choices()
                    .child(button("family-copy", tr("Copy link"), Tone::Plain, p, move |s, tx| {
                        tx.copy(link.clone());
                        s.toast(tr("Copied. The link stays on your clipboard after it expires."));
                    }))
                    .child(button("family-code", tr("Get a new code"), Tone::Plain, p, |s, _| s.get_family_code())),
            ]
        }
    };
    Some(part(tr("Connect a parent or guardian"), body, p))
}

fn activity_view(s: &State, role: Role, overview: &Overview, p: &Pal) -> Option<El> {
    if !matches!(role, Role::Parent | Role::Teen) || overview.connected().next().is_none() {
        return None;
    }
    let Some(a) = &overview.activity else {
        return Some(part(tr("Activity"), [para(tr("Discord has no summary to share right now."), p)], p));
    };
    let mine = s.is_me(&a.teen);
    let title = if mine { tr("Your activity, as your family sees it").to_owned() } else { tf!("Activity of {name}", name = shared(s, overview.name(&a.teen))) };
    let mut body = Vec::new();
    body.extend(a.since.as_ref().map(|day| para(tf!("The 7 days from {day}", day = day), p)));
    if s.hides_personal() {
        body.push(para(tr("Hidden by streamer mode"), p));
    } else if a.groups.is_empty() {
        body.push(para(tr("Nothing happened in this time."), p));
    } else {
        // Names only: pictures would stay in the cache on disk.
        body.extend(a.groups.iter().map(|(kind, total, named)| {
            let name = GROUPS.iter().find(|g| g.0 == *kind).map_or("", |g| tr(g.1));
            let rest = total.saturating_sub(named.len() as u64);
            let people = named.iter().cloned().chain((!named.is_empty() && rest > 0).then(|| tf!("{count} more", count = i18n::number(rest)))).collect::<Vec<_>>().join(", ");
            col()
                .key(format!("family-group-{kind}"))
                .w_full()
                .padding(sc(12.0))
                .gap(sc(4.0))
                .radius(sc(6.0))
                .fill(p.side)
                .child(text(format!("{name}: {}", i18n::number(*total))).font(style(15.0, 600.0)).color(p.text).w_full().wrap())
                .children((!people.is_empty()).then(|| para(people, p)))
        }));
    }
    if overview.connected().any(|l| l.parent && l.other.as_ref() != Some(&a.teen)) {
        body.push(para(tr("This page shows the one summary Discord sent, not those of your other teens."), p));
    }
    Some(part(&title, body, p))
}

fn settings_view(s: &State, role: Role, p: &Pal) -> El {
    let digest = s.account.family.digest.filter(|_| role == Role::Parent).map(|on| {
        let flip = switch("family-digest", tr("Weekly summary by email"), on, p, move |s, _| s.set_family_digest(!on));
        setting_row(tr("Weekly summary by email"), tr("Discord mails you the week's activity."), p, flip.usable(!s.account.family.busy))
    });
    let rows = digest.into_iter().chain([setting_row(tr("More on Discord"), tr("This page shows no other settings."), p, web_button("family-web", p))]);
    setting_list(rows, p)
}

fn demo(s: &mut State, overview: Value, age: Age) {
    scene_main(s);
    s.open_settings_page(SettingsPage::Family);
    let me = s.session.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
    let turn = s.account.family.turn;
    s.account.family = Family { turn, overview: Some(Ok(Overview::of(&overview, &me))), age, digest: Some(true), ..Family::default() };
}

/// A link we sent to `teen`.
fn demo_sent(teen: &str, state: u64) -> Value {
    json!({"user_id": teen, "requestor_id": "1", "link_type": 2, "link_status": state})
}

/// A link someone sent us, which has our id at both ends.
fn demo_received(state: u64) -> Value {
    json!({"user_id": "1", "requestor_id": "1", "link_type": 1, "link_status": state})
}

fn demo_log(teen: &str) -> Value {
    let user = |id: &str, name: &str| json!({"id": id, "username": name.to_lowercase(), "global_name": name});
    let act = |kind: u64, entity: &str| json!({"event_id": "1", "user_id": teen, "entity_id": entity, "display_type": kind});
    json!({"teen_user_id": teen, "range_start_id": "1328607677722394624",
        "actions": [act(1, "31"), act(2, "100"), act(3, "31"), act(3, "32"), act(3, "99"), act(5, "32")],
        "users": [user("31", "Dana"), user("32", "Maximiliana Featherstonehaugh-Cholmondeley of the Northern Reaches")],
        "guilds": [{"id": "100", "name": "Rune Club"}],
        "totals": {"1": 1, "2": 1, "3": 6, "4": 0, "5": 1, "6": 95}})
}

fn demo_parent() -> Value {
    json!({"linked_users": [demo_sent("40", CONNECTED), demo_sent("41", ASKED), demo_sent("42", EXPIRED)],
        "users": [{"id": "40", "username": "kit", "global_name": "Kit"}, {"id": "41", "username": "robin", "global_name": "Robin"}],
        "teen_audit_log": demo_log("40")})
}

fn demo_teen(state: u64) -> Value {
    json!({"linked_users": [demo_received(state)], "users": [{"id": "50", "username": "sam", "global_name": "Sam"}], "teen_audit_log": demo_log("1")})
}

pub(in crate::app) fn scene_parent(s: &mut State) {
    demo(s, demo_parent(), Age::Adult);
}

pub(in crate::app) fn scene_teen(s: &mut State) {
    demo(s, demo_teen(CONNECTED), Age::Minor);
}

pub(in crate::app) fn scene_request(s: &mut State) {
    demo(s, demo_teen(ASKED), Age::Minor);
}

pub(in crate::app) fn scene_waiting(s: &mut State) {
    demo(s, json!({"linked_users": [demo_sent("41", ASKED)], "users": [{"id": "41", "username": "robin", "global_name": "Robin"}]}), Age::Adult);
}

/// Two links to the same kind of person, and only one of them named.
pub(in crate::app) fn scene_unnamed(s: &mut State) {
    demo(s, json!({"linked_users": [demo_received(CONNECTED), demo_received(ASKED)], "users": [{"id": "50", "username": "sam", "global_name": "Sam"}]}), Age::Minor);
}

pub(in crate::app) fn scene_code(s: &mut State) {
    demo(s, json!({}), Age::Minor);
    s.account.family.invite = Invite::Shown(Code { link: format!("{INVITE}801318363472330772/made-up-code-for-this-scene"), expires: now_ms() + 600_000 });
}

pub(in crate::app) fn scene_adult(s: &mut State) {
    demo(s, json!({}), Age::Adult);
}

pub(in crate::app) fn scene_unknown(s: &mut State) {
    demo(s, json!({}), Age::Unknown);
}

pub(in crate::app) fn scene_loading(s: &mut State) {
    scene_adult(s);
    s.account.family.overview = None;
}

pub(in crate::app) fn scene_error(s: &mut State) {
    scene_adult(s);
    s.account.family.overview = Some(Err(Failure { why: "HTTP 503: upstream connect error".into(), status: Some(503), ..Default::default() }));
}

pub(in crate::app) fn scene_revoked(s: &mut State) {
    scene_adult(s);
    s.account.family.overview = Some(Err(Failure { why: "Missing Access (HTTP 403)".into(), status: Some(403), ..Default::default() }));
}

pub(in crate::app) fn scene_cleared(s: &mut State) {
    scene_parent(s);
    s.drop_family();
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    fn calls(rx: &mut UnboundedReceiver<Cmd>) -> Vec<(u64, Request)> {
        std::iter::from_fn(|| testing::next_call(rx)).collect()
    }

    fn holds_summary(s: &State) -> bool {
        s.account.family.overview.iter().flatten().any(|o| o.activity.is_some())
    }

    fn shown(s: State, height: f32) -> Vec<String> {
        let mut rt = rune::Runtime::new(s, view, (1040.0, height), rune::Env::new(true, 1.0));
        crate::app::tests::settle(&mut rt);
        rt.elements().into_iter().filter_map(|e| e.key).collect()
    }

    #[test]
    fn each_role_is_offered_only_what_it_may_do() {
        type Case = (fn(&mut State), Role, bool, bool, bool);
        let cases: [Case; 7] = [
            (scene_parent, Role::Parent, true, false, true),
            (scene_teen, Role::Teen, false, true, false),
            (scene_request, Role::Asked, false, true, false),
            (scene_waiting, Role::Waiting, true, false, false),
            (scene_adult, Role::Adult, true, false, false),
            (|s| demo(s, json!({}), Age::Minor), Role::Minor, false, true, false),
            (scene_unknown, Role::Unknown, false, false, false),
        ];
        for (scene, role, connect, code, digest) in cases {
            let (mut s, _rx) = testing::state();
            scene(&mut s);
            assert_eq!(s.account.family.role(), role);
            let keys = shown(s, 2400.0);
            let has = |key: &str| keys.iter().any(|k| k == key);
            assert_eq!((has("family-connect"), has("family-code"), has("family-digest")), (connect, code, digest), "{role:?}");
        }
    }

    #[test]
    fn the_summary_names_what_discord_lists_and_counts_the_rest() {
        let a = Activity::of(&demo_log("40")).unwrap();
        let group = |kind: u64| a.groups.iter().find(|g| g.0 == kind).map(|g| (g.1, g.2.len()));
        assert_eq!((group(2), group(3), group(4), group(6)), (Some((1, 1)), Some((6, 2)), None, Some((95, 0))));
        assert!(Activity::of(&json!({"teen_user_id": null, "actions": []})).is_none());
        // Discord's log comes without a link that allows it.
        assert!(Overview::of(&demo_teen(ASKED), "1").activity.is_none());
        assert!(Overview::of(&json!({"linked_users": [demo_sent("41", CONNECTED)], "teen_audit_log": demo_log("40")}), "1").activity.is_none());
        assert!(Overview::of(&demo_teen(CONNECTED), "1").activity.is_some());
    }

    #[test]
    fn a_link_is_shown_even_when_discord_doesnt_say_with_whom() {
        let others = |links: Value, users: Value| -> Vec<Option<String>> { Link::all(&json!({"linked_users": links, "users": users}), "1").into_iter().map(|l| l.other).collect() };
        let some = |id: &str| Some(id.to_owned());
        let (sam, alex) = (json!({"id": "50"}), json!({"id": "51"}));
        assert_eq!(others(json!([demo_received(ASKED)]), json!([sam])), [some("50")]);
        assert_eq!(others(json!([demo_received(ASKED), demo_received(ASKED)]), json!([sam, alex])), [some("50"), some("51")]);
        // Which of them asked and which is connected would be a guess.
        assert_eq!(others(json!([demo_received(ASKED), demo_received(CONNECTED)]), json!([sam, alex])), [None, None]);
        assert_eq!(others(json!([demo_received(ASKED), demo_received(ASKED)]), json!([sam])), [None, None]);
        assert_eq!(others(json!([demo_received(ASKED)]), json!([])), [None]);
        // Where the ends do differ, they say it.
        let told = json!({"user_id": "1", "requestor_id": "50", "link_type": 1, "link_status": 1});
        assert_eq!(others(json!([told, demo_received(CONNECTED)]), json!([sam, alex])), [some("50"), some("51")]);

        let (mut s, _rx) = testing::state();
        scene_unnamed(&mut s);
        let keys = shown(s, 2400.0);
        let has = |key: &str| keys.iter().any(|k| k == key);
        assert!(has("family-link-0") && has("family-link-1") && has("family-web-0") && has("family-web-1"));
        assert!(!has("family-accept-1") && !has("family-unlink-0"), "nobody to send it about");
    }

    #[test]
    fn only_what_discord_knows_of_our_age_counts() {
        let age = |status: Value, nsfw: Value| Age::of(&json!({"age_verification_status": status, "nsfw_allowed": nsfw}));
        assert!(age(json!(1), json!(true)) == Age::Adult && age(json!(1), json!(false)) == Age::Minor);
        assert!(age(json!(2), json!(true)) == Age::Minor && age(json!(3), json!(false)) == Age::Adult);
        assert!(age(json!(4), Value::Null) == Age::Adult && age(json!(4), json!(false)) == Age::Unknown);
        assert!(age(json!(1), Value::Null) == Age::Unknown && Age::of(&json!({})) == Age::Unknown);
    }

    #[test]
    fn an_answer_for_an_account_now_behind_loads_nothing_there() {
        let ways: [fn(&mut State, &mut Tx); 2] = [
            |s, _| s.change_link("40", DISCONNECTED, ""),
            |s, tx| {
                s.ask_family_link(tx);
                s.overlays.dialog.as_mut().unwrap().fields[2] = Field::text("link", "", "80/abc");
                s.submit_dialog(tx);
            },
        ];
        for way in ways {
            let (mut s, mut rx) = testing::state();
            let mut tx = Tx::default();
            scene_parent(&mut s);
            calls(&mut rx);
            way(&mut s, &mut tx);
            let (id, _) = testing::next_call(&mut rx).unwrap();
            s.account.spawn = Some(std::rc::Rc::new(|| {
                let (cmds, _) = tokio::sync::mpsc::unbounded_channel();
                let (_, events) = std::sync::mpsc::channel();
                Handle { cmds, events }
            }));
            s.add_account(&mut tx);
            calls(&mut rx);
            let behind = &mut s.account.others[0];
            behind.answer_call(id, Ok(json!([])), &mut tx);
            assert!(calls(&mut rx).is_empty() && behind.account.family.idle);
        }
    }

    #[test]
    fn leaving_the_page_in_any_way_forgets_the_summary() {
        let leave: [fn(&mut State); 6] = [
            |s| s.close_page(),
            |s| s.leave_page(),
            |s| s.close_all_pages(),
            |s| s.open_settings_page(SettingsPage::Devices),
            |s| s.show_settings_list(),
            |s| s.logout(),
        ];
        for (i, leave) in leave.into_iter().enumerate() {
            let (mut s, _rx) = testing::state();
            scene_parent(&mut s);
            assert!(holds_summary(&s));
            leave(&mut s);
            assert!(!holds_summary(&s), "way {i}");
        }
    }

    #[test]
    fn an_account_going_behind_another_takes_no_summary_along() {
        let (mut s, _rx) = testing::state();
        scene_parent(&mut s);
        s.account.spawn = Some(std::rc::Rc::new(|| {
            let (cmds, _) = tokio::sync::mpsc::unbounded_channel();
            let (_, events) = std::sync::mpsc::channel();
            Handle { cmds, events }
        }));
        s.add_account(&mut Tx::default());
        assert!(s.account.others.len() == 1 && !holds_summary(&s.account.others[0]) && !holds_summary(&s));
    }

    #[test]
    fn an_answer_after_leaving_brings_nothing_back() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_settings_page(SettingsPage::Family);
        let sent = calls(&mut rx);
        assert_eq!(sent.iter().map(|c| c.1.path.as_str()).collect::<Vec<_>>(), ["/family-center/@me", "/users/@me", "/users/@me/email-settings"]);
        s.close_page();
        s.answer_call(sent[0].0, Ok(demo_parent()), &mut tx);
        assert!(!holds_summary(&s));
        s.open_settings_page(SettingsPage::Family);
        let sent = calls(&mut rx);
        s.answer_call(sent[0].0, Ok(demo_parent()), &mut tx);
        s.answer_call(sent[1].0, Ok(json!({"nsfw_allowed": null})), &mut tx);
        assert!(holds_summary(&s) && s.account.family.age == Age::Unknown);
    }

    #[test]
    fn coming_back_from_discords_page_loads_once() {
        let (mut s, mut rx) = testing::state();
        scene_parent(&mut s);
        calls(&mut rx);
        s.open_family_web(&mut Tx::default());
        s.window_focus(true);
        assert_eq!(calls(&mut rx).len(), 3);
        s.window_focus(true);
        assert!(calls(&mut rx).is_empty());
    }

    #[test]
    fn revoked_access_keeps_nothing() {
        for (status, ended) in [(403, true), (404, true), (500, false)] {
            let (mut s, mut rx) = testing::state();
            let mut tx = Tx::default();
            scene_parent(&mut s);
            calls(&mut rx);
            s.load_family();
            assert!(!holds_summary(&s), "a new load starts empty");
            let sent = calls(&mut rx);
            let e = Failure { why: "Nein".into(), status: Some(status), ..Default::default() };
            assert_eq!(revoked(&e), ended, "{status}");
            s.finish_call(sent[0].0, Err(e), &mut tx);
            assert!(!holds_summary(&s) && matches!(s.account.family.overview, Some(Err(_))));
        }
    }

    #[test]
    fn a_link_ended_elsewhere_drops_the_summary_at_once() {
        let (mut s, mut rx) = testing::state();
        scene_parent(&mut s);
        calls(&mut rx);
        assert!(!s.family_dispatch("USER_UPDATE", &json!({"id": "1"})) && holds_summary(&s));
        assert!(s.family_dispatch("USER_UPDATE", &json!({"id": "1", "linked_users": []})));
        assert!(!holds_summary(&s) && calls(&mut rx).len() == 3);
        s.close_page();
        assert!(!s.family_dispatch("USER_UPDATE", &json!({"linked_users": []})) && calls(&mut rx).is_empty());
    }

    #[test]
    fn disconnecting_asks_first_and_names_the_other_side() {
        for (scene, other) in [(scene_parent as fn(&mut State), "40"), (scene_teen as fn(&mut State), "50")] {
            let (mut s, mut rx) = testing::state();
            let mut tx = Tx::default();
            scene(&mut s);
            calls(&mut rx);
            s.ask_unlink(other.into(), "Kit", other == "40", &mut tx);
            assert!(calls(&mut rx).is_empty());
            s.submit_dialog(&mut tx);
            let (id, r) = testing::next_call(&mut rx).unwrap();
            assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PATCH", "/users/@me/linked-users", json!({"link_status": 3, "linked_user_id": other})));
            s.answer_call(id, Ok(json!([])), &mut tx);
            assert!(!holds_summary(&s) && calls(&mut rx).len() == 3);
        }
    }

    #[test]
    fn a_request_is_accepted_only_after_saying_what_is_shared() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_request(&mut s);
        calls(&mut rx);
        s.ask_accept_link("50".into(), "Sam", &mut tx);
        let said: String = s.overlays.dialog.as_ref().unwrap().fields.iter().map(|f| f.label.as_str()).collect();
        assert!(said.contains("Sam") && calls(&mut rx).is_empty());
        for (_, kind) in GROUPS {
            assert!(said.contains(kind), "{kind}");
        }
        s.submit_dialog(&mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap(), json!({"link_status": 2, "linked_user_id": "50"}));
        s.answer_call(id, Err("HTTP 400: no".into()), &mut tx);
        assert!(s.overlays.notice.is_some() && !s.account.family.busy);
        s.change_link("50", DECLINED, "");
        assert_eq!(testing::next_call(&mut rx).unwrap().1.body.unwrap()["link_status"], 4);
    }

    #[test]
    fn a_teens_link_is_read_and_others_are_refused() {
        let pair = Some(("80".to_owned(), "a-B_1".to_owned()));
        assert_eq!(parse_link(" https://discord.com/feature/family-center/my-family/80/a-B_1/?x=1 "), pair);
        assert_eq!(parse_link("80/a-B_1"), pair);
        assert_eq!(parse_link("discord.com/feature/family-center/my-family/80/a-B_1"), pair);
        for bad in ["", "80", "a-B_1", "80/", "x/y", "https://evil.example/80/abc", "https://evil.example/discord.com/feature/family-center/my-family/80/abc", "https://notdiscord.com/feature/family-center/my-family/80/abc", "https://discord.com/feature/family-center/my-family/80/a/b"] {
            assert_eq!(parse_link(bad), None, "{bad}");
        }
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_adult(&mut s);
        calls(&mut rx);
        s.ask_family_link(&mut tx);
        let enter = |s: &mut State, text: &str| s.overlays.dialog.as_mut().unwrap().fields[2] = Field::text("link", "", text);
        enter(&mut s, "1/abc");
        s.submit_dialog(&mut tx);
        assert!(s.overlays.dialog.as_ref().unwrap().error.is_some() && calls(&mut rx).is_empty(), "our own");
        enter(&mut s, "80/abc");
        s.submit_dialog(&mut tx);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("POST", "/users/@me/linked-users", json!({"recipient_id": "80", "code": "abc"})));
    }

    #[test]
    fn a_code_is_for_teens_only_and_leaves_the_screen_when_it_expires() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_adult(&mut s);
        calls(&mut rx);
        s.get_family_code();
        assert!(calls(&mut rx).is_empty());
        s.account.family.age = Age::Minor;
        s.get_family_code();
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/family-center/@me/link-code");
        s.answer_call(id, Ok(json!({"link_code": "abc", "expires_at": now_ms() + 60_000})), &mut tx);
        assert!(matches!(&s.account.family.invite, Invite::Shown(c) if c.link.ends_with("/my-family/1/abc")));
        assert!(!s.family_tick(&mut tx));
        if let Invite::Shown(code) = &mut s.account.family.invite {
            code.expires = now_ms() - 1;
        }
        assert!(s.family_tick(&mut tx) && matches!(s.account.family.invite, Invite::Expired));
        s.get_family_code();
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Err("HTTP 403: no".into()), &mut tx);
        assert!(matches!(s.account.family.invite, Invite::Failed(_)));
    }

    #[test]
    fn the_weekly_email_changes_once_discord_agrees() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_parent(&mut s);
        calls(&mut rx);
        s.set_family_digest(false);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body.unwrap()), ("/users/@me/email-settings", json!({"settings": {"categories": {"family_center_digest": false}}})));
        s.answer_call(id, Err("no".into()), &mut tx);
        assert_eq!(s.account.family.digest, Some(true));
        s.set_family_digest(false);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"initialized": true, "categories": {"family_center_digest": false}})), &mut tx);
        assert_eq!(s.account.family.digest, Some(false));
    }
}
