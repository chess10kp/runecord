//! Server Boost Status: the server's level and perks, who boosts it, and where our own boosts are.

use super::settings::*;
use super::*;

const SLOTS: &str = "/users/@me/guilds/premium/subscription-slots";
const COOLDOWN: &str = "/users/@me/guilds/premium/subscriptions/cooldown";
/// Says when a boost's paid time runs out.
const PAID: &str = "/users/@me/billing/subscriptions";
/// Boosters listed before the rest is asked for.
const SHOWN: usize = 20;
/// Subscription states whose paid time is certain.
const ACTIVE: u64 = 1;
const CANCELED: u64 = 3;

// What levels take and bring is from Discord's Server Boosting FAQ:
// https://support.discord.com/hc/en-us/articles/360028038352-Server-Boosting-FAQ
/// How many boosts each level takes.
pub(super) const LEVELS: [u64; 3] = [2, 7, 14];

/// What a server has room for; emoji count twice, as the animated ones have as much again.
#[derive(Debug, PartialEq)]
pub(super) struct Room {
    pub emoji: u64,
    pub stickers: u64,
    pub sounds: u64,
}

/// A server's room at a boost level. Some servers get more by a feature or by what they picked.
pub(super) fn room(server: &Value, level: u64) -> Room {
    let of = |levels: [u64; 4], feature: &str, most: u64, more: &str| {
        let own = if has_feature(server, feature) { most } else { levels[level.min(3) as usize] };
        // Discord doesn't say whether the additional ones hold a level's own, so those aren't counted twice.
        own.max(levels[0] + server["premium_features"][more].as_u64().unwrap_or(0))
    };
    Room {
        emoji: of([50, 100, 150, 250], "MORE_EMOJI", 200, "additional_emoji_slots"),
        stickers: of([5, 15, 30, 60], "MORE_STICKERS", 60, "additional_sticker_slots"),
        sounds: of([8, 24, 36, 48], "MORE_SOUNDBOARD", 96, "additional_sound_slots"),
    }
}

#[derive(Default)]
pub(super) struct Boosts {
    /// Every booster is listed.
    all: bool,
    /// Discord's page was opened from here, so what we show may be out of date.
    away: bool,
    /// The boosts between two servers: taken off one, not yet on the other.
    moving: Vec<String>,
    /// When to load everything again. It waits while another page is on top.
    again_at: Option<f64>,
}

impl Boosts {
    /// Starts over for a page just opened; boosts on their way stay so.
    pub(super) fn reopen(&mut self) {
        *self = Self { moving: std::mem::take(&mut self.moving), ..Self::default() };
    }
}

/// One of our boosts, in a server or not.
struct Slot<'a> {
    id: &'a str,
    canceled: bool,
    /// Until when it can't move, in Unix seconds.
    held: Option<i64>,
    /// The boost in a server, if it is in one.
    used: Option<&'a Value>,
    /// When Discord says this boost expires.
    ends: Option<i64>,
    /// Until when its subscription is paid, if that is certain.
    paid: Option<i64>,
    /// The subscription goes on after that.
    renews: bool,
    paused: Option<i64>,
    /// On its way to another server.
    moving: bool,
}

impl Slot<'_> {
    /// Ready to be put on a server.
    fn free(&self) -> bool {
        self.used.is_none() && self.held.is_none() && !self.moving
    }

    /// The last day it lasts without being paid for again.
    fn last(&self) -> Option<i64> {
        self.ends.or(self.paid)
    }
}

fn seconds(v: &Value) -> Option<i64> {
    crate::model::epoch_seconds(v.as_str()?)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn local(at: i64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&chrono::Local)
}

fn day(at: i64) -> String {
    i18n::date(&local(at), "%B %-d, %Y")
}

fn moment(at: i64) -> String {
    i18n::date(&local(at), "%B %-d, %Y %H:%M")
}

fn boosts(n: u64) -> String {
    if n == 1 { tr("1 Boost").into() } else { tf!("{count} Boosts", count = n) }
}

fn page_url(guild: &str) -> String {
    format!("https://discord.com/channels/{guild}/boosts")
}

pub(super) fn sources(guild: &str) -> Vec<String> {
    vec![format!("/guilds/{guild}/premium/subscriptions"), SLOTS.into(), COOLDOWN.into(), PAID.into()]
}

impl State {
    /// The way in for members who can't open any other server setting.
    pub(super) fn boost_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        let g = guild.to_owned();
        items.push(MenuItem::new(tr("Server Boost Status"), move |s, tx| {
            s.open_settings(&g, Tab::BoostStatus, tx);
            s.settings.list_open = false;
        }));
    }

    fn boosts_open(&self) -> bool {
        self.admin.tab == Tab::BoostStatus && self.overlays.pages.last().is_some_and(|p| p.kind == dialog::PageKind::ServerSettings)
    }

    /// The page is open, maybe with another one over it.
    fn boosts_under(&self) -> bool {
        self.admin.tab == Tab::BoostStatus && self.overlays.pages.iter().any(|p| p.kind == dialog::PageKind::ServerSettings)
    }

    /// Loads everything again, now or once the page is on top.
    fn refresh_boosts(&mut self) {
        let open = self.boosts_open();
        self.admin.boosts.again_at = (!open && self.boosts_under()).then_some(self.now);
        if open {
            self.load_boosts();
        }
    }

    fn load_boosts(&mut self) {
        let guild = self.admin.guild.clone();
        self.load_list(format!("/guilds/{guild}"));
        for path in sources(&guild) {
            self.load_list(path);
        }
    }

    /// The window is in front again, maybe after buying boosts in the browser.
    pub(in crate::app) fn boosts_returned(&mut self) {
        if std::mem::take(&mut self.admin.boosts.away) {
            self.refresh_boosts();
        }
    }

    pub(super) fn boosts_dispatch(&mut self, kind: &str, data: &Value, tx: &mut Tx) {
        let ours = kind.starts_with("USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_");
        if self.boosts_under() && (ours || kind == "GUILD_APPLIED_BOOSTS_UPDATE" && data["guild_id"] == self.admin.guild.as_str()) {
            // One change sends several of these.
            self.admin.boosts.again_at = Some(self.now + 1.0);
            tx.wake_after(std::time::Duration::from_secs(1));
        }
    }

    pub(super) fn boosts_tick(&mut self, tx: &mut Tx) {
        let Some(at) = self.admin.boosts.again_at else { return };
        if !self.boosts_under() {
            self.admin.boosts.again_at = None;
        } else if self.boosts_open() {
            if self.now < at {
                return tx.wake_after(std::time::Duration::from_secs_f64(at - self.now));
            }
            self.refresh_boosts();
        }
    }

    fn list_of(&self, path: &str) -> &[Value] {
        self.admin.lists.get(path).and_then(|r| r.as_ref().ok()).and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }

    fn slots(&self) -> Vec<Slot<'_>> {
        let now = now();
        let listed = self.list_of(SLOTS).iter().filter(|v| v["id"].is_string());
        listed
            .map(|v| {
                let used = Some(&v["premium_guild_subscription"]).filter(|b| b.is_object() && b["ended"] != true);
                let paid = self.list_of(PAID).iter().find(|p| p["id"].is_string() && p["id"] == v["subscription_id"]);
                let status = paid.and_then(|p| p["status"].as_u64());
                Slot {
                    id: str_of(v, "id"),
                    canceled: v["canceled"] == true,
                    held: seconds(&v["cooldown_ends_at"]).filter(|t| *t > now),
                    used,
                    ends: used.and_then(|b| seconds(&b["ends_at"])),
                    paid: paid.filter(|_| matches!(status, Some(ACTIVE | CANCELED))).and_then(|p| seconds(&p["current_period_end"])),
                    renews: status == Some(ACTIVE),
                    paused: used.and_then(|b| seconds(&b["pause_ends_at"])).filter(|t| *t > now),
                    moving: self.admin.boosts.moving.iter().any(|m| v["id"] == m.as_str()),
                }
            })
            .collect()
    }

    /// The moves left before Discord makes us wait, and until when, if it says.
    fn moves(&self) -> Option<(u64, u64, Option<i64>)> {
        let v = self.admin.lists.get(COOLDOWN)?.as_ref().ok()?;
        Some((v["remaining"].as_u64()?, v["limit"].as_u64()?, seconds(&v["ends_at"]).filter(|t| *t > now())))
    }

    /// Why none of our boosts can go anywhere now.
    fn all_held(&self) -> Option<String> {
        match self.moves() {
            Some((0, limit, Some(until))) => Some(tf!("You have used all {limit} moves Discord allows for now. You can move boosts again on {when}.", limit = limit, when = moment(until))),
            _ => None,
        }
    }

    fn server_name(&self, id: &str) -> String {
        self.guilds.list().iter().find(|g| g.id == id).map_or_else(|| tr("A server you're not in").to_owned(), |g| g.name.clone())
    }

    /// What putting a boost somewhere leads to, for the question before it.
    fn cooldown_note(&self) -> String {
        let mut note = tr("After this the boost can't be moved for 7 days.").to_owned();
        if let Some((left, limit, _)) = self.moves() {
            note.push(' ');
            note.push_str(&tf!("You have {left} of {limit} moves left.", left = left, limit = limit));
        }
        note
    }

    fn boosts_changed(&mut self, done: impl Into<String>) {
        self.toast(done);
        self.refresh_boosts();
    }

    fn ask_boost(&mut self, tx: &mut Tx) {
        let guild = self.admin.guild.clone();
        let free: Vec<String> = self.slots().iter().filter(|b| b.free()).map(|b| b.id.to_owned()).collect();
        let mut fields = vec![Field::note(tf!("Use your boosts on {server}?", server = self.server_name(&guild))), Field::note(self.cooldown_note())];
        if free.len() > 1 {
            fields.push(Field::choice("count", tr("How many"), (1..=free.len()).map(|n| (n.to_string(), boosts(n as u64))), "1"));
        }
        self.open_dialog(Dialog::new(tr("Boost this server"), tr("Boost"), fields, move |s, v, _| {
            let count = v.text("count").parse().unwrap_or(1);
            let ids: Vec<&String> = free.iter().take(count).collect();
            let to = guild.clone();
            s.submit_call(put_on(&guild, &json!(ids)), move |s, _, _| s.boosts_changed(tf!("Thank you for boosting {server}", server = s.server_name(&to))));
        }), tx);
    }

    /// Puts one boost on a server of choice, taking it off the one it is on.
    fn ask_move(&mut self, id: &str, tx: &mut Tx) {
        let slots = self.slots();
        let Some(slot) = slots.iter().find(|b| b.id == id) else { return };
        let from = slot.used.map(|b| (str_of(b, "guild_id").to_owned(), str_of(b, "id").to_owned()));
        let there = from.as_ref().map(|f| f.0.as_str());
        let to: Vec<(String, String)> = self.guilds.list().iter().filter(|g| Some(g.id.as_str()) != there).map(|g| (g.id.clone(), g.name.clone())).collect();
        if to.is_empty() {
            return self.toast(tr("You're in no other server to move it to"));
        }
        let mut fields = Vec::new();
        if let Some(g) = there {
            fields.push(Field::note(tf!("The boost leaves {server} at once. That server may drop to a lower level and lose perks.", server = self.server_name(g))));
        }
        fields.push(Field::note(self.cooldown_note()));
        fields.push(Field::choice("to", tr("Move to"), to, &self.admin.guild));
        let (title, action) = if from.is_some() { (tr("Move this boost"), tr("Move")) } else { (tr("Use this boost"), tr("Boost")) };
        let id = id.to_owned();
        self.open_dialog(Dialog::new(title, action, fields, move |s, v, _| {
            let (id, to) = (id.clone(), v.text("to").to_owned());
            let Some((old, boost)) = from.clone() else {
                return s.submit_call(put_on(&to, &json!([id])), move |s, _, _| s.boosts_changed(tf!("Your boost is now on {server}", server = s.server_name(&to))));
            };
            s.submit_call(Request::delete(format!("/guilds/{old}/premium/subscriptions/{boost}")), move |s, _, _| {
                s.admin.boosts.moving.push(id.clone());
                s.call(put_on(&to, &json!([id])), move |s, result, _| {
                    s.admin.boosts.moving.retain(|m| *m != id);
                    // A list fetched on the way has the boost on no server, as if it could be used.
                    s.admin.lists.remove(SLOTS);
                    let new = s.server_name(&to);
                    match result {
                        Ok(_) => s.boosts_changed(tf!("Your boost is now on {server}", server = new)),
                        Err(e) => {
                            s.overlays.notice = Some(tf!("The boost left {old}, but couldn't be put on {new}: {e}. It is unused until you place it again.", old = s.server_name(&old), new = new, e = e));
                            s.refresh_boosts();
                        }
                    }
                });
            });
        }), tx);
    }

    fn ask_cancel_boost(&mut self, id: &str, tx: &mut Tx) {
        let slots = self.slots();
        let Some(slot) = slots.iter().find(|b| b.id == id) else { return };
        let server = slot.used.map(|b| self.server_name(str_of(b, "guild_id")));
        let mut ask = match (slot.last(), server) {
            (Some(at), Some(server)) => tf!("It keeps boosting {server} until {when}. Then it ends and the server loses it.", server = server, when = day(at)),
            (Some(at), None) => tf!("You can use it until {when}. Then it ends.", when = day(at)),
            (None, _) => tr("It lasts until the time you already paid for runs out. Then it ends. Discord didn't say which day that is.").to_owned(),
        };
        ask.push(' ');
        ask.push_str(tr("Until then you can change your mind."));
        let path = format!("{SLOTS}/{id}/cancel");
        self.open_dialog(Dialog::confirm(tr("Cancel this boost"), ask, tr("Cancel boost"), move |s, _, _| {
            s.submit_call(Request::post(path.clone(), json!({})), |s, _, _| s.boosts_changed(tr("Boost cancelled")));
        }), tx);
    }

    fn ask_keep_boost(&mut self, id: &str, tx: &mut Tx) {
        let ends = self.slots().iter().find(|b| b.id == id).and_then(Slot::last);
        let ask = match ends {
            Some(at) => tf!("The boost no longer ends on {when}. It renews then, and you pay for it as before.", when = day(at)),
            None => tr("The boost no longer ends. It renews, and you pay for it as before.").to_owned(),
        };
        let path = format!("{SLOTS}/{id}/uncancel");
        self.open_dialog(Dialog::new(tr("Keep this boost"), tr("Keep boost"), vec![Field::note(ask)], move |s, _, _| {
            s.submit_call(Request::post(path.clone(), json!({})), |s, _, _| s.boosts_changed(tr("Your boost will renew")));
        }), tx);
    }

    /// Boosts are bought on Discord's own page.
    fn buy_boosts(&mut self, tx: &mut Tx) {
        if tx.open_url(&page_url(&self.admin.guild)).is_ok() {
            self.admin.boosts.away = true;
        } else {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }
}

fn put_on(guild: &str, slots: &Value) -> Request {
    Request::put(format!("/guilds/{guild}/premium/subscriptions"), json!({"user_premium_guild_subscription_slot_ids": slots}))
}

// What is on screen

/// What stands in for a part that is on its way or was refused.
fn missing(s: &State, path: &str, p: &Pal) -> Option<El> {
    let note = waiting(s, path, p)?;
    let refused = s.admin.lists.contains_key(path);
    let again = path.to_owned();
    Some(
        col()
            .w_full()
            .gap(sc(10.0))
            .child(note)
            .children(refused.then(|| row().child(button(format!("boosts-retry-{path}"), tr("Retry"), Tone::Plain, p, move |s, _| s.load_list(again.clone()))))),
    )
}

fn wrapped(list: impl IntoIterator<Item = El>) -> El {
    row().w_full().flex_wrap().gap(sc(8.0)).children(list)
}

fn status(server: &Value, p: &Pal) -> El {
    let level = server["premium_tier"].as_u64().unwrap_or(0).min(3);
    let count = server["premium_subscription_count"].as_u64().unwrap_or(0);
    let mut out = card(p).key("boost-level").padding(sc(16.0)).gap(sc(10.0)).child(
        row()
            .w_full()
            .gap(sc(8.0))
            .center_y()
            .child(strong(&if level == 0 { tr("No level yet").to_owned() } else { tf!("Level {level}", level = level) }, p))
            .child(el().grow(1.0))
            .child(text(boosts(count)).font(style(14.0, 600.0)).color(p.body)),
    );
    if let Some(&target) = LEVELS.get(level as usize) {
        let done = (count as f32 / target as f32).clamp(0.0, 1.0);
        let fill = |share: f32, color: Color| el().w(0.0).grow(share).h_full().radius(sc(4.0)).fill(color);
        out = out.child(
            row()
                .w_full()
                .h(sc(8.0))
                .radius(sc(4.0))
                .fill(p.input)
                .children((done > 0.0).then(|| fill(done, p.blurple)))
                .children((done < 1.0).then(|| fill(1.0 - done, Color::TRANSPARENT))),
        );
        let more = target.saturating_sub(count);
        let words = match more {
            0 => tf!("This server has the boosts Level {level} takes.", level = level + 1),
            1 => tf!("1 more boost reaches Level {level}.", level = level + 1),
            n => tf!("{n} more boosts reach Level {level}.", n = n, level = level + 1),
        };
        out = out.child(para(words, p)).child(para(tr("Boosts used for other perks, like a Server Tag, don't count toward a level."), p));
    } else {
        out = out.child(para(tr("This server has the highest level."), p));
    }
    out.children(has_feature(server, "TIERLESS_BOOSTING").then(|| para(tr("This server picks what its boosts unlock, so its level and perks may differ from the ones listed here."), p)))
}

/// What each level brings over the one before.
fn perks(server: &Value, level: u64) -> Vec<String> {
    let Room { emoji, stickers, sounds } = room(server, level);
    let streams = |height: u32| tf!("Streams at up to {height}p and 60 fps", height = height);
    let files = |n: u32| tf!("Files of up to {n} MB for everyone", n = n);
    let stage = |n: u32| tf!("Video on stages for {n} people", n = n);
    let (voice, more) = match level {
        1 => (128, vec![streams(720), tr("Background for invites").into(), tr("Animated server icon").into()]),
        2 => (256, vec![streams(1080), files(50), stage(150), tr("Icons for roles").into(), tr("Banner over the channel list").into()]),
        _ => (384, vec![files(100), stage(300), tr("Custom Invite Link").into(), tr("Animated banner over the channel list").into()]),
    };
    let mut out = vec![
        tf!("{n} emoji, and as many animated ones", n = emoji),
        tf!("{n} stickers", n = stickers),
        tf!("{n} soundboard sounds", n = sounds),
        tf!("Voice at up to {n} kbps", n = voice),
    ];
    out.extend(more);
    out
}

fn levels(server: &Value, p: &Pal) -> El {
    let have = server["premium_tier"].as_u64().unwrap_or(0);
    col().w_full().gap(sc(8.0)).children(LEVELS.iter().zip(1u64..).map(|(&takes, level)| {
        let open = have >= level;
        let (words, color) = if open { (tr("Unlocked").to_owned(), p.green) } else { (boosts(takes), p.muted) };
        card(p)
            .key(format!("boost-perks-{level}"))
            .padding(sc(16.0))
            .gap(sc(6.0))
            .child(
                row()
                    .w_full()
                    .gap(sc(8.0))
                    .center_y()
                    .pb(sc(4.0))
                    .children((!open).then(|| rune::icon(&icons::LOCK, sc(16.0)).color(p.muted)))
                    .child(strong(&tf!("Level {level}", level = level), p))
                    .child(el().grow(1.0))
                    .child(text(words).font(style(13.0, 600.0)).color(color)),
            )
            .children(perks(server, level).into_iter().map(|perk| text(perk).font(style(14.0, 400.0)).color(if open { p.body } else { p.muted }).w_full().wrap()))
    }))
}

fn own_boost(s: &State, b: &Slot, all_held: bool, p: &Pal) -> El {
    let place = b.used.map(|u| s.server_name(str_of(u, "guild_id")));
    let mut lines = Vec::new();
    if b.moving {
        lines.push(tr("Moving…").to_owned());
    }
    if let Some(at) = b.held {
        lines.push(tf!("On cooldown. It can move on {when}.", when = moment(at)));
    }
    if let Some(at) = b.paused {
        lines.push(tf!("Paused until {when}.", when = day(at)));
    }
    lines.extend(match (b.canceled, b.last()) {
        (true, Some(at)) => Some(tf!("Cancelled. It ends on {when}.", when = day(at))),
        (true, None) => Some(tr("Cancelled. It ends when its paid time runs out.").to_owned()),
        (false, _) if b.renews && b.paid.is_some() => b.paid.map(|at| tf!("Renews on {when}.", when = day(at))),
        (false, last) => last.map(|at| tf!("Paid until {when}.", when = day(at))),
    });
    let id = b.id;
    let act = |key: &str, label: &str, tone: Tone, press: fn(&mut State, &str, &mut Tx)| {
        let id = id.to_owned();
        button(format!("{key}-{id}"), label, tone, p, move |s, tx| press(s, &id, tx))
    };
    let go = act("boost-move", if b.used.is_some() { tr("Move") } else { tr("Use") }, Tone::Primary, State::ask_move);
    let end = if b.canceled { act("boost-keep", tr("Keep boost"), Tone::Plain, State::ask_keep_boost) } else { act("boost-cancel", tr("Cancel boost"), Tone::Plain, State::ask_cancel_boost) };
    card(p)
        .key(format!("boost-{id}"))
        .padding(sc(16.0))
        .gap(sc(6.0))
        .child(text(place.unwrap_or_else(|| tr("Unused boost").to_owned())).font(style(16.0, 600.0)).color(p.text).w_full().wrap())
        .children(lines.into_iter().map(|l| para(l, p)))
        .child(wrapped([locked(go, b.moving || all_held || b.held.is_some()), locked(end, b.moving)]).pt(sc(6.0)))
}

fn own(s: &State, p: &Pal) -> El {
    let buy = |tone: Tone| button("boosts-buy", tr("Get boosts"), tone, p, |s, tx| s.buy_boosts(tx));
    let hint = para(tr("Discord's page opens in your browser. New boosts show here when you come back."), p);
    if let Some(note) = missing(s, SLOTS, p) {
        return note;
    }
    let slots = s.slots();
    if slots.is_empty() {
        return col().w_full().gap(sc(12.0)).child(para(tr("You have no boosts."), p)).child(row().child(buy(Tone::Primary))).child(hint);
    }
    let held = s.all_held();
    let free = slots.iter().filter(|b| b.free()).count();
    let moves = s.moves().filter(|_| held.is_none());
    let boost = (free > 0).then(|| locked(button("boosts-use", tr("Boost this server"), Tone::Primary, p, |s, tx| s.ask_boost(tx)), held.is_some()));
    col()
        .w_full()
        .gap(sc(12.0))
        .children(held.as_ref().map(|why| lock_note(why, p)))
        .children(moves.map(|(left, limit, _)| para(tf!("You have {left} of {limit} moves left.", left = left, limit = limit), p)))
        .children(matches!(s.admin.lists.get(COOLDOWN), Some(Err(_))).then(|| missing(s, COOLDOWN, p)).flatten())
        .children(slots.iter().map(|b| own_boost(s, b, held.is_some(), p)))
        .child(wrapped(boost.into_iter().chain([buy(Tone::Plain)])))
        .child(hint)
}

fn boosters(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/premium/subscriptions");
    if let Some(note) = missing(s, &path, p) {
        return note;
    }
    // One line for each person, however often they boost.
    let mut people: Vec<(&str, User, u64, Option<i64>)> = Vec::new();
    for b in s.list_of(&path).iter().filter(|b| b["ended"] != true) {
        let id = str_of(b, "user_id");
        let ends = seconds(&b["ends_at"]);
        match people.iter_mut().find(|x| x.0 == id) {
            Some(known) => {
                known.2 += 1;
                known.3 = [known.3, ends].into_iter().flatten().min();
            }
            None => {
                let sent = serde_json::from_value::<User>(b["user"].clone()).ok();
                let user = sent.or_else(|| s.known_user(id).cloned()).unwrap_or_else(|| User { id: id.to_owned(), username: tr("Unknown").into(), ..Default::default() });
                people.push((id, user, 1, ends));
            }
        }
    }
    if people.is_empty() {
        return para(tr("Nobody boosts this server yet."), p);
    }
    let count = people.len();
    let most = if s.admin.boosts.all { count } else { SHOWN };
    col()
        .w_full()
        .gap(sc(8.0))
        .children(people.into_iter().take(most).map(|(id, u, n, ends)| {
            let mut words = boosts(n);
            if let Some(at) = ends {
                words = format!("{words} · {}", if n == 1 { tf!("paid until {when}", when = day(at)) } else { tf!("the first is paid until {when}", when = day(at)) });
            }
            row().key(format!("booster-{id}")).w_full().gap(sc(12.0)).center_y().child(avatar(s, u.display(), &u.id, 32.0, u.avatar_url(), p)).child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(text(u.display().to_owned()).font(style(14.0, 600.0)).color(p.text).w_full().max_lines(1))
                    .child(para(words, p)),
            )
        }))
        .children((count > most).then(|| row().child(button("boosters-all", &tf!("Show all {n}", n = count), Tone::Plain, p, |s, _| s.admin.boosts.all = true))))
}

pub(super) fn view(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}");
    let out = sheet().child(title(tr("Server Boost Status"), p));
    let server = s.admin.lists.get(&path).and_then(|r| r.as_ref().ok());
    let out = match server {
        Some(server) => out.child(status(server, p)),
        None => out.children(missing(s, &path, p)),
    };
    out.child(part(tr("Your boosts"), "", p, own(s, p)))
        .children(server.map(|server| part(tr("Perks"), "", p, levels(server, p))))
        .child(part(tr("Boosters"), "", p, boosters(s, guild, p)))
}

// Scenes

fn in_days(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days)).to_rfc3339()
}

fn slot(id: &str, guild: Option<&str>, canceled: bool, cooldown: Option<i64>) -> Value {
    let boost = guild.map(|g| json!({"id": format!("b{id}"), "user_id": "1", "guild_id": g, "ended": false, "ends_at": canceled.then(|| in_days(12)), "pause_ends_at": null}));
    json!({"id": id, "subscription_id": "70", "canceled": canceled, "cooldown_ends_at": cooldown.map(in_days), "premium_guild_subscription": boost})
}

/// The page as a member without any permission sees it.
fn scene_with(s: &mut State, slots: Value) {
    scene_restricted(s, Tab::BoostStatus, 0);
    let who = |id: &str, name: &str| json!({"id": id, "username": name.to_lowercase(), "global_name": name});
    let of = |id: &str, name: &str| json!({"id": format!("g{id}"), "guild_id": "100", "user_id": id, "ended": false, "user": who(id, name)});
    let mut list = json!([of("9", "Bob"), of("9", "Bob"), of("8", "The Shader Wizard of the Northern Reaches")]);
    list[2]["ends_at"] = in_days(9).into();
    s.admin.lists.insert("/guilds/100/premium/subscriptions".into(), Ok(list));
    s.admin.lists.insert(SLOTS.into(), Ok(slots));
    s.admin.lists.insert(COOLDOWN.into(), Ok(json!({"ends_at": in_days(20), "limit": 15, "remaining": 13})));
    s.admin.lists.insert(PAID.into(), Ok(json!([{"id": "70", "type": 1, "status": 1, "current_period_end": in_days(12)}])));
}

pub(in crate::app) fn scene_boosts(s: &mut State) {
    scene_with(s, json!([slot("1", Some("100"), false, Some(5)), slot("2", Some("101"), false, None), slot("3", Some("555"), true, None), slot("4", None, false, None)]));
}

pub(in crate::app) fn scene_none(s: &mut State) {
    scene_with(s, json!([]));
    s.admin.lists.insert("/guilds/100/premium/subscriptions".into(), Ok(json!([])));
    let Some(Ok(server)) = s.admin.lists.get_mut("/guilds/100") else { return };
    (server["premium_tier"], server["premium_subscription_count"]) = (0.into(), 0.into());
}

pub(in crate::app) fn scene_highest(s: &mut State) {
    scene_boosts(s);
    let Some(Ok(server)) = s.admin.lists.get_mut("/guilds/100") else { return };
    (server["premium_tier"], server["premium_subscription_count"], server["features"]) = (3.into(), 16.into(), json!(["TIERLESS_BOOSTING"]));
}

/// Every move Discord allows was made.
pub(in crate::app) fn scene_held(s: &mut State) {
    scene_boosts(s);
    s.admin.lists.insert(COOLDOWN.into(), Ok(json!({"ends_at": in_days(3), "limit": 15, "remaining": 0})));
}

pub(in crate::app) fn scene_loading(s: &mut State) {
    scene_boosts(s);
    s.admin.lists.clear();
}

pub(in crate::app) fn scene_error(s: &mut State) {
    scene_boosts(s);
    for answer in s.admin.lists.values_mut() {
        *answer = Err("HTTP 503: upstream connect error".into());
    }
}

pub(in crate::app) fn scene_move(s: &mut State) {
    scene_boosts(s);
    s.ask_move("2", &mut Tx::default());
}

pub(in crate::app) fn scene_cancel(s: &mut State) {
    scene_boosts(s);
    s.ask_cancel_boost("1", &mut Tx::default());
}

pub(in crate::app) fn scene_keep(s: &mut State) {
    scene_boosts(s);
    s.ask_keep_boost("3", &mut Tx::default());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::*;
    use crate::worker::Cmd;
    use tokio::sync::mpsc::UnboundedReceiver;

    fn runtime(scene: fn(&mut State)) -> (rune::Runtime<State>, UnboundedReceiver<Cmd>) {
        let (mut s, rx) = calls::state();
        scene(&mut s);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 2400.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        (rt, rx)
    }

    fn settle(rt: &mut rune::Runtime<State>) {
        for _ in 0..3 {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
    }

    fn find(rt: &rune::Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key))
    }

    fn says(rt: &rune::Runtime<State>, words: &str) -> bool {
        rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(words)))
    }

    /// The paths asked for since the last look.
    fn asked(rx: &mut UnboundedReceiver<Cmd>) -> Vec<String> {
        std::iter::from_fn(|| calls::next_call(rx)).map(|c| c.1.path).collect()
    }

    /// Everything the page shows, as after a change.
    const ALL: [&str; 5] = ["/guilds/100", "/guilds/100/premium/subscriptions", SLOTS, COOLDOWN, PAID];

    #[test]
    fn any_member_can_open_the_page_from_the_servers_menu() {
        let (mut s, mut rx) = calls::state();
        super::super::testing::with_role(&mut s, 0);
        let mut items = Vec::new();
        s.admin_guild_items("100", &mut items);
        assert!(items.iter().any(|i| i.label() == "Server Boost Status"));
        s.open_settings("100", Tab::BoostStatus, &mut Tx::default());
        s.settings.list_open = false;
        assert_eq!(asked(&mut rx), ALL);
        let mut rt = rune::Runtime::new(s, crate::app::view, (360.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        assert!(says(&rt, "Loading…") && !says(&rt, "Your roles no longer"));
    }

    #[test]
    fn a_boost_on_cooldown_stays_and_says_until_when() {
        let (rt, _rx) = runtime(scene_boosts);
        assert!(find(&rt, "boost-move-1").unwrap().disabled && !find(&rt, "boost-move-2").unwrap().disabled);
        assert!(says(&rt, "On cooldown") && says(&rt, "4 more boosts reach Level 2."));
        let (rt, _rx) = runtime(scene_held);
        for key in ["boost-move-2", "boost-move-4", "boosts-use"] {
            assert!(find(&rt, key).unwrap().disabled, "{key}");
        }
        assert!(!find(&rt, "boost-cancel-2").unwrap().disabled, "ending one is no move");
    }

    #[test]
    fn using_boosts_asks_first_and_reloads_everything() {
        let (mut rt, mut rx) = runtime(scene_boosts);
        rt.click("boosts-use");
        settle(&mut rt);
        assert!(says(&rt, "can't be moved") && asked(&mut rx).is_empty());
        rt.click("dialog-submit");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PUT", "/guilds/100/premium/subscriptions", json!({"user_premium_guild_subscription_slot_ids": ["4"]})));
        rt.update(|s, tx| s.answer_call(id, Err("You are on cooldown".into()), tx));
        settle(&mut rt);
        assert!(says(&rt, "You are on cooldown") && asked(&mut rx).is_empty());
        rt.click("dialog-submit");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(json!([])), tx));
        assert!(rt.state.overlays.dialog.is_none());
        assert_eq!(asked(&mut rx), ALL);
    }

    #[test]
    fn a_move_that_stops_halfway_says_where_the_boost_is() {
        for lands in [true, false] {
            let (mut rt, mut rx) = runtime(scene_move);
            assert!(says(&rt, "leaves Rust Lang at once"));
            rt.click("dialog-submit");
            let (id, r) = calls::next_call(&mut rx).unwrap();
            assert_eq!((r.method, r.path.as_str()), ("DELETE", "/guilds/101/premium/subscriptions/b2"));
            assert!(asked(&mut rx).is_empty(), "it must be off the old server first");
            rt.update(|s, tx| s.answer_call(id, Ok(Value::Null), tx));
            settle(&mut rt);
            assert!(says(&rt, "Moving…"));
            let (id, r) = calls::next_call(&mut rx).unwrap();
            assert_eq!((r.method, r.path.as_str()), ("PUT", "/guilds/100/premium/subscriptions"));
            rt.update(|s, tx| s.answer_call(id, if lands { Ok(json!([])) } else { Err("no".into()) }, tx));
            let notice = rt.state.overlays.notice.clone().unwrap_or_default();
            assert_eq!(notice.contains("The boost left Rust Lang, but couldn't be put on Rune Club: no."), !lands);
            assert_eq!(asked(&mut rx), ALL);
        }
    }

    #[test]
    fn a_boost_that_cant_leave_its_server_stays_there() {
        let (mut rt, mut rx) = runtime(scene_move);
        rt.click("dialog-submit");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Err("You are on cooldown".into()), tx));
        settle(&mut rt);
        assert!(says(&rt, "You are on cooldown") && !says(&rt, "Moving…"));
        assert!(asked(&mut rx).is_empty(), "nothing is put anywhere");
    }

    #[test]
    fn a_boost_goes_to_the_server_picked() {
        let (mut rt, mut rx) = runtime(scene_move);
        // After two notes, the servers it isn't on: Rune Club, where the page is, and Game Night.
        rt.click("dialog-2-1");
        rt.click("dialog-submit");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(Value::Null), tx));
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PUT", "/guilds/102/premium/subscriptions", json!({"user_premium_guild_subscription_slot_ids": ["2"]})));
        rt.update(|s, tx| s.answer_call(id, Ok(json!([])), tx));
        assert_eq!(rt.state.overlays.toast.as_ref().unwrap().0, "Your boost is now on Game Night");
    }

    #[test]
    fn a_boost_on_its_way_cant_be_used_from_a_page_opened_meanwhile() {
        let (mut rt, mut rx) = runtime(scene_move);
        rt.click("dialog-submit");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(Value::Null), tx));
        let (put, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.open_settings("101", Tab::BoostStatus, tx));
        let (list, _) = std::iter::from_fn(|| calls::next_call(&mut rx)).find(|c| c.1.path == SLOTS).unwrap();
        rt.update(|s, tx| s.answer_call(list, Ok(json!([slot("2", None, false, None)])), tx));
        settle(&mut rt);
        assert!(says(&rt, "Moving…") && find(&rt, "boost-move-2").unwrap().disabled && find(&rt, "boosts-use").is_none());
        asked(&mut rx);
        rt.update(|s, tx| s.answer_call(put, Ok(json!([])), tx));
        settle(&mut rt);
        assert!(!says(&rt, "Moving…") && find(&rt, "boost-move-2").is_none(), "where it is now isn't known yet");
        assert_eq!(rt.state.overlays.toast.as_ref().unwrap().0, "Your boost is now on Rune Club");
        assert!(asked(&mut rx).iter().any(|p| p == SLOTS));
    }

    #[test]
    fn an_end_date_reads_the_same_for_us_and_others() {
        let (mut rt, _rx) = runtime(scene_boosts);
        let on = |days: i64| day(chrono::Utc::now().timestamp() + days * 86400);
        assert!(says(&rt, &format!("Renews on {}", on(12))) && says(&rt, &format!("paid until {}", on(9))));
        rt.update(|s, _| {
            let mut own = slot("1", Some("100"), false, None);
            own["premium_guild_subscription"]["ends_at"] = in_days(5).into();
            s.admin.lists.insert(SLOTS.into(), Ok(json!([own])));
            s.admin.lists.insert(PAID.into(), Ok(json!([])));
        });
        settle(&mut rt);
        assert!(says(&rt, &format!("Paid until {}", on(5))) && !says(&rt, "Renews on"));
    }

    #[test]
    fn room_follows_the_level_the_features_and_what_was_picked() {
        let of = |emoji, stickers, sounds| Room { emoji, stickers, sounds };
        assert_eq!([0, 1, 2, 3].map(|l| room(&Value::Null, l)), [of(50, 5, 8), of(100, 15, 24), of(150, 30, 36), of(250, 60, 48)]);
        assert_eq!(room(&json!({"features": ["MORE_EMOJI", "MORE_STICKERS", "MORE_SOUNDBOARD"]}), 1), of(200, 60, 96));
        let picked = json!({"premium_features": {"additional_emoji_slots": 100, "additional_sticker_slots": 10, "additional_sound_slots": 0}});
        assert_eq!((room(&picked, 0), room(&picked, 2)), (of(150, 15, 8), of(150, 30, 36)));
    }

    #[test]
    fn cancelling_and_keeping_state_the_day() {
        let (mut rt, mut rx) = runtime(scene_cancel);
        let ends = day(chrono::Utc::now().timestamp() + 12 * 86400);
        assert!(says(&rt, &format!("until {ends}")));
        rt.click("dialog-submit");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path), ("POST", format!("{SLOTS}/1/cancel")));
        rt.update(|s, tx| s.answer_call(id, Ok(slot("1", Some("100"), true, None)), tx));
        assert_eq!(asked(&mut rx), ALL);
        let (mut rt, mut rx) = runtime(scene_keep);
        assert!(says(&rt, "you pay for it as before"));
        rt.click("dialog-submit");
        assert_eq!(calls::next_call(&mut rx).unwrap().1.path, format!("{SLOTS}/3/uncancel"));
    }

    #[test]
    fn buying_happens_in_the_browser_and_coming_back_reloads() {
        let (mut rt, mut rx) = runtime(scene_none);
        rt.update(|s, _| s.window_focus(true));
        assert!(asked(&mut rx).is_empty(), "nothing was bought");
        rt.click("boosts-buy");
        assert_eq!(rt.take_url_requests(), ["https://discord.com/channels/100/boosts"]);
        assert!(asked(&mut rx).is_empty());
        rt.update(|s, _| s.window_focus(true));
        assert_eq!(asked(&mut rx), ALL);
        rt.update(|s, _| s.window_focus(true));
        assert!(asked(&mut rx).is_empty(), "it was taken in already");
    }

    #[test]
    fn changes_discord_reports_are_taken_in_together() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_boosts(&mut s);
        s.admin_dispatch("GUILD_APPLIED_BOOSTS_UPDATE", &json!({"guild_id": "101"}), &mut tx);
        s.now += 2.0;
        s.admin_tick(&mut tx);
        assert!(asked(&mut rx).is_empty(), "another server");
        s.admin_dispatch("USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_UPDATE", &json!({"id": "1"}), &mut tx);
        s.admin_dispatch("GUILD_APPLIED_BOOSTS_UPDATE", &json!({"guild_id": "100"}), &mut tx);
        s.now += 2.0;
        s.admin_tick(&mut tx);
        s.admin_tick(&mut tx);
        assert_eq!(asked(&mut rx), ALL);
    }

    #[test]
    fn a_change_under_another_page_is_taken_in_once_that_one_closes() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_boosts(&mut s);
        s.admin.boosts.away = true;
        s.open_page("Over it", |_, _| el());
        s.window_focus(true);
        s.admin_dispatch("USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_CREATE", &json!({"id": "5"}), &mut tx);
        s.now += 2.0;
        s.admin_tick(&mut tx);
        assert!(asked(&mut rx).is_empty());
        s.close_page();
        s.admin_tick(&mut tx);
        s.admin_tick(&mut tx);
        assert_eq!(asked(&mut rx), ALL);
    }
}
