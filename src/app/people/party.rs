//! Playing together: inviting people to a game that runs here, joining theirs, and answering
//! those who ask to join ours. Only what the game itself allows is offered.

use super::*;
use crate::app::dialog::{Tone, button};
use crate::presence::{self, Reported, Secret};
use settings_proto::Kind;

/// What a message about a game is for, as Discord numbers it.
const JOIN: u64 = 1;
const SPECTATE: u64 = 2;
const JOIN_REQUEST: u64 = 5;

/// What an activity says about itself, as Discord's bits.
pub(super) mod flag {
    pub const INSTANCE: u64 = 1;
    pub const JOIN: u64 = 1 << 1;
    pub const SPECTATE: u64 = 1 << 2;
    /// Friends may join without being invited.
    pub const FRIENDS: u64 = 1 << 6;
    /// So may people in the same voice channel.
    pub const VOICE: u64 = 1 << 7;
}

/// Seconds an invitation is good for, if its party lasts that long.
const LASTS: i64 = 6 * 60 * 60;
/// Discord follows at most this many parties for us.
const MAX_FOLLOWED: usize = 100;
/// The account's privacy settings.
const PRIVACY: u32 = 8;

/// A game someone is in that others may be able to enter.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Playing {
    app: String,
    name: String,
    /// The player's session with Discord; empty for our own activities.
    session: String,
    party: Option<String>,
    /// How many are in the party, and how many fit.
    size: Option<(u64, u64)>,
    flags: u64,
}

impl Playing {
    fn fits(&self, app: &str, party: Option<&str>) -> bool {
        self.app == app && party.is_none_or(|p| self.party.as_deref() == Some(p))
    }

    fn is_full(&self) -> bool {
        self.size.is_some_and(|(now, most)| most > 0 && now >= most)
    }
}

/// The joinable side of an activity; `None` when it has no party and can't be joined or watched.
pub(super) fn playing(a: &Value) -> Option<Playing> {
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let app = text(&a["application_id"])?;
    let party = text(&a["party"]["id"]);
    let flags = a["flags"].as_u64().unwrap_or(0);
    if party.is_none() && flags & (flag::JOIN | flag::SPECTATE) == 0 {
        return None;
    }
    let size = &a["party"]["size"];
    Some(Playing {
        app,
        name: text(&a["name"]).unwrap_or_default(),
        session: text(&a["session_id"]).unwrap_or_default(),
        party,
        size: size[0].as_u64().zip(size[1].as_u64()),
        flags,
    })
}

/// Someone who asked to join our game.
#[derive(Clone)]
struct Asked {
    app: String,
    user: String,
    channel: String,
    message: String,
    /// When they asked, in Unix seconds.
    at: i64,
}

#[derive(Default)]
pub struct Party {
    /// The apps connected here, as of `heard`.
    apps: Vec<Reported>,
    heard: Option<u64>,
    requests: Vec<Asked>,
    /// Messages whose button was pressed and isn't answered yet.
    busy: HashSet<String>,
    /// The parties Discord was asked to follow for us, as it takes them.
    followed: Vec<Value>,
    /// Invitations on screen that had run out at the last look.
    expired: usize,
}

/// How an invitation stands.
#[derive(Clone, Debug, PartialEq)]
enum Standing {
    Expired,
    Ended,
    /// Discord doesn't show us what the host does.
    Unseen,
    Full(Playing),
    Open(Playing),
}

/// Whether a game on this computer can take its player to someone.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Here {
    Ready,
    /// It runs, but never asked to hear of invitations.
    Deaf,
    Absent,
    /// Apps can't connect, by the settings.
    Off,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn sent_at(m: &Message) -> i64 {
    crate::model::epoch_seconds(&m.timestamp).unwrap_or(0)
}

fn app_of(m: &Message) -> Option<&str> {
    let named = m.application.as_deref().map(|a| a.id.as_str()).filter(|id| !id.is_empty());
    named.or(m.application_id.as_deref())
}

/// What the message is for, when it's about a game.
fn kind_of(m: &Message) -> Option<u64> {
    m.activity.as_deref().map(|a| a.kind).filter(|k| matches!(*k, JOIN | SPECTATE | JOIN_REQUEST))
}

/// The body of a message that invites to `game`, or asks to join it.
fn about(kind: u64, game: &Playing, session: &str) -> Value {
    let mut activity = json!({"type": kind, "session_id": session});
    if let Some(party) = &game.party {
        activity["party_id"] = party.as_str().into();
    }
    json!({"activity": activity, "application_id": game.app})
}

/// A line for previews.
pub(in crate::app) fn summary(m: &Message) -> Option<String> {
    let named = m.application.as_deref().map(|a| a.name.as_str()).filter(|n| !n.is_empty());
    let game = named.unwrap_or(tr("A game"));
    Some(match kind_of(m)? {
        JOIN_REQUEST => tf!("Asks to join: {game}", game = game),
        SPECTATE => tf!("Invitation to watch: {game}", game = game),
        _ => tf!("Invitation to play: {game}", game = game),
    })
}

impl State {
    /// Who may walk into a party its game calls open, by the account's settings.
    pub(super) fn open_to(&self) -> u64 {
        let Some(privacy) = self.synced(Kind::General).map(|all| all.msg(PRIVACY)) else { return 0 };
        // On unless turned off; an empty wrapper holds "off".
        let allowed = |field| privacy.wrapped(field).is_none_or(|m| m.varint(1) == Some(1));
        let friends = if allowed(1) { flag::FRIENDS } else { 0 };
        friends | if allowed(2) { flag::VOICE } else { 0 }
    }

    pub(super) fn party_dispatch(&mut self, kind: &str, data: &Value) {
        match kind {
            // A new session follows nothing.
            "READY" => self.people.party.followed.clear(),
            // They say who may walk into our party.
            "USER_SETTINGS_PROTO_UPDATE" => self.people.activities.stale = true,
            "MESSAGE_CREATE" if data["activity"]["type"] == JOIN_REQUEST => self.note_request(data),
            _ => {}
        }
    }

    /// Takes in what the local apps say, and notices invitations running out.
    pub(in crate::app) fn party_tick(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        // Only the account in front plays.
        let revision = (!self.is_behind()).then(presence::revision);
        if self.people.party.heard != revision {
            if self.people.party.heard.is_none() {
                // This account has just come to the front.
                presence::forget_asking();
                self.people.party.requests.clear();
            }
            self.people.party.heard = revision;
            self.people.party.apps = if revision.is_some() { presence::current() } else { Vec::new() };
            if revision.is_some() {
                for answer in presence::answers() {
                    self.app_answers(&answer);
                }
            }
            changed = true;
        }
        let now = now();
        self.people.party.requests.retain(|r| {
            let waits = r.at + LASTS > now;
            if !waits {
                presence::settle(&r.app, &r.user);
            }
            waits
        });
        let (mut expired, mut next) = (0, None::<i64>);
        for m in self.visible_history().filter(|m| m.activity.is_some()) {
            match sent_at(m) + LASTS - now {
                left if left > 0 => next = Some(next.map_or(left, |n| n.min(left))),
                _ => expired += 1,
            }
        }
        if let Some(left) = next {
            tx.wake_after(std::time::Duration::from_secs(left as u64));
        }
        changed | (std::mem::replace(&mut self.people.party.expired, expired) != expired)
    }

    // Our own games

    /// Our games as Discord knows them, while their app is still here.
    fn our_games(&self) -> impl Iterator<Item = Playing> + '_ {
        let here = move |g: &Playing| self.people.party.apps.iter().any(|a| a.app == g.app);
        self.shared_activities().iter().filter_map(playing).filter(here)
    }

    /// Our parties that people can be invited to, full ones included.
    fn our_parties(&self) -> Vec<Playing> {
        // Whoever gets the invitation has to see us playing.
        if self.own_status() == "invisible" || self.hides_activity() {
            return Vec::new();
        }
        let joinable = |g: &Playing| {
            g.party.is_some()
                && g.flags & flag::JOIN != 0
                && self.people.party.apps.iter().any(|a| a.app == g.app && a.secrets.join.is_some())
        };
        self.our_games().filter(joinable).collect()
    }

    fn our_party(&self, app: &str) -> Option<Playing> {
        self.our_parties().into_iter().find(|g| g.app == app)
    }

    /// Entries of the message box's menu, one for each game with room in its party.
    pub(in crate::app) fn game_invite_items(&self) -> Vec<MenuItem> {
        let open = self.our_parties().into_iter().filter(|g| !g.is_full());
        open.map(|g| MenuItem::new(tf!("Invite to {game}", game = g.name), move |s, tx| s.invite_here(&g.app, tx))).collect()
    }

    /// Invites the open channel to our party.
    fn invite_here(&mut self, app: &str, tx: &mut Tx) {
        let Some(game) = self.our_party(app) else {
            return self.toast(tr("You're no longer in a party others can join"));
        };
        let Some(session) = self.slash.session.clone() else {
            return self.toast(tr("Still connecting to Discord"));
        };
        self.send_special(about(JOIN, &game, &session), tr("Sending the invitation"), tx);
    }

    // People asking to join us

    /// Passes a request to join us on to the game, which may show it and answer.
    fn note_request(&mut self, data: &Value) {
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let app = text(&data["application"]["id"]).or_else(|| text(&data["application_id"]));
        let (Some(app), Some(user), Some(channel), Some(message)) =
            (app, text(&data["author"]["id"]), text(&data["channel_id"]), text(&data["id"]))
        else {
            return;
        };
        if self.is_behind() || self.is_me(&user) || self.is_hidden(&user) || self.our_party(&app).is_none() {
            return;
        }
        let mut activity = self.shared_activities().iter().find(|a| a["application_id"] == app.as_str()).cloned().unwrap_or_default();
        if let Some(a) = activity.as_object_mut() {
            a.remove("secrets");
            a.remove("metadata");
        }
        let who = &data["author"];
        let request = json!({
            "user": {
                "id": user,
                "username": who["username"],
                "discriminator": who["discriminator"].as_str().unwrap_or("0"),
                "global_name": who["global_name"],
                "avatar": who["avatar"],
                "avatar_decoration_data": who["avatar_decoration_data"],
                "bot": who["bot"] == true,
                "flags": who["public_flags"].as_u64().unwrap_or(0),
                "premium_type": 0,
            },
            "activity": activity,
            "type": JOIN_REQUEST,
            "channel_id": channel,
            "message_id": message,
        });
        presence::ask(&app, &user, &request);
        let at = data["timestamp"].as_str().and_then(crate::model::epoch_seconds).unwrap_or_else(now);
        self.people.party.requests.retain(|r| r.app != app || r.user != user);
        self.people.party.requests.push(Asked { app, user, channel, message, at });
    }

    /// The player answered in the game itself.
    fn app_answers(&mut self, answer: &presence::Answer) {
        let asked = self.people.party.requests.iter().find(|r| r.app == answer.app && r.user == answer.user);
        if let Some(asked) = asked.filter(|r| r.at + LASTS > now()).cloned() {
            self.answer_request(asked, answer.accept);
        }
    }

    /// Saying yes sends an invitation. Discord has no way to say no, so that stays with us.
    fn answer_request(&mut self, asked: Asked, accept: bool) {
        if !accept {
            return self.request_answered(&asked, false);
        }
        let Some(game) = self.our_party(&asked.app) else {
            return self.toast(tr("You're no longer in a party others can join"));
        };
        let Some(session) = self.slash.session.clone() else {
            return self.toast(tr("Still connecting to Discord"));
        };
        if !self.people.party.busy.insert(asked.message.clone()) {
            return;
        }
        let request = Request::post(format!("/channels/{}/messages", asked.channel), about(JOIN, &game, &session));
        self.call(request, move |s, result, _| {
            s.people.party.busy.remove(&asked.message);
            match result {
                Ok(_) => s.request_answered(&asked, true),
                Err(e) => s.overlays.notice = Some(tf!("Could not send the invitation: {e}", e = e)),
            }
        });
    }

    fn request_answered(&mut self, asked: &Asked, accept: bool) {
        presence::settle(&asked.app, &asked.user);
        self.people.party.requests.retain(|r| r.message != asked.message);
        // Those that ran out need no answer, so the list stays short.
        let since = (now() - LASTS) * 1000 - 1_420_070_400_000;
        let recent = |id: &String| id.parse::<u64>().is_ok_and(|id| (id >> 22) as i64 > since);
        self.local.game_requests.retain(|id, _| recent(id));
        self.local.game_requests.insert(asked.message.clone(), accept);
    }

    /// Whether someone else invited to the same game after this request.
    fn invited_since(&self, m: &Message) -> bool {
        let after = self.timeline.messages.get(&m.channel_id).unwrap_or_default().iter().rev();
        after
            .take_while(|n| snowflake_cmp(&n.id, &m.id).is_gt())
            .any(|n| kind_of(n) == Some(JOIN) && n.author.id != m.author.id && app_of(n) == app_of(m))
    }

    // Other people's games

    /// How the invitation in a message stands now.
    fn party_standing(&self, m: &Message) -> Standing {
        let (Some(activity), Some(app)) = (m.activity.as_deref(), app_of(m)) else { return Standing::Ended };
        if sent_at(m) + LASTS <= now() {
            return Standing::Expired;
        }
        let wanted = if activity.kind == SPECTATE { flag::SPECTATE } else { flag::JOIN };
        let right = |g: &Playing| g.fits(app, activity.party_id.as_deref()) && g.flags & wanted != 0;
        let host = &m.author.id;
        let known = self.people.presences.get(host);
        let game = if self.is_me(host) {
            self.our_games().find(right)
        } else {
            known.and_then(|p| p.games.iter().find(|g| right(g)).cloned())
        };
        match game {
            // A spectator takes no place.
            Some(g) if activity.kind == JOIN && g.is_full() => Standing::Full(g),
            Some(g) => Standing::Open(g),
            // Friends without a presence are offline.
            None if self.is_me(host) || known.is_some() || self.people.is_friend(host) => Standing::Ended,
            None => Standing::Unseen,
        }
    }

    /// Has Discord tell us of the parties behind the invitations on screen, which it otherwise
    /// only does for people whose activity we see anyway.
    pub(in crate::app) fn follow_hosts(&mut self) {
        let new: Vec<Value> = self
            .visible_history()
            .filter(|m| matches!(kind_of(m), Some(JOIN | SPECTATE)) && !self.is_me(&m.author.id))
            .filter(|m| matches!(self.party_standing(m), Standing::Ended | Standing::Unseen))
            .filter(|m| !self.people.party.followed.iter().any(|f| f["message_id"] == m.id.as_str()))
            .filter_map(|m| {
                let party = m.activity.as_deref()?.party_id.as_deref()?;
                Some(json!({"user_id": m.author.id, "application_id": app_of(m)?, "party_id": party, "message_id": m.id, "channel_id": m.channel_id}))
            })
            .collect();
        if new.is_empty() {
            return;
        }
        let followed = &mut self.people.party.followed;
        followed.extend(new);
        followed.drain(..followed.len().saturating_sub(MAX_FOLLOWED));
        let body = json!({"subscriptions": followed});
        // What it finds arrives as presences; without an answer the card says what we know.
        self.call(Request::post("/users/@me/activities/subscribe", body), |_, _, _| {});
    }

    fn game_here(&self, app: &str, event: &str) -> Here {
        if !crate::config::get().rich_presence {
            return Here::Off;
        }
        let mut apps = self.people.party.apps.iter().filter(|a| a.app == app).peekable();
        if apps.peek().is_some() {
            return if apps.any(|a| a.events.iter().any(|e| *e == event)) { Here::Ready } else { Here::Deaf };
        }
        if crate::games::current().iter().any(|g| g.id == app) { Here::Deaf } else { Here::Absent }
    }

    /// Gets the host's secret and hands it to the game here. `invite` is the channel and message
    /// of the invitation; without one the party has to be open to us.
    fn enter(&mut self, host: &str, game: &Playing, kind: u64, invite: Option<(String, String)>) {
        let event = event_of(kind);
        if let Some(why) = not_ready(self.game_here(&game.app, event), &game.name) {
            return self.toast(why);
        }
        let key = invite.as_ref().map_or_else(|| host.to_owned(), |i| i.1.clone());
        if !self.people.party.busy.insert(key.clone()) {
            return;
        }
        // All of these come from someone else's message or presence.
        let part = crate::model::percent_encode;
        let mut path = format!("/users/{}/sessions/{}/activities/{}/{kind}", part(host), part(&game.session), part(&game.app));
        if let Some((channel, message)) = invite {
            path.push_str(&format!("?channel_id={}&message_id={}", part(&channel), part(&message)));
        }
        let (app, name) = (game.app.clone(), game.name.clone());
        self.call(Request::get(path), move |s, result, _| {
            s.people.party.busy.remove(&key);
            match result.map(|v| Secret::new(&v["secret"])) {
                Ok(Some(secret)) if presence::let_in(&app, event, &secret) => s.toast(tf!("{game} takes it from here", game = name)),
                Ok(Some(_)) => s.overlays.notice = Some(tf!("{game} stopped running before you could join.", game = name)),
                Ok(None) => s.overlays.notice = Some(tr("This invitation no longer works.").into()),
                Err(e) => s.overlays.notice = Some(tf!("Could not join {game}: {e}", game = name, e = e)),
            }
        });
    }

    /// A friend's games with room for us, and whether we may walk in without asking.
    fn games_to_join(&self, user: &str) -> Vec<(Playing, bool)> {
        if !self.people.is_friend(user) {
            return Vec::new();
        }
        let games = self.people.presences.get(user).into_iter().flat_map(|p| &p.games);
        games
            .filter(|g| g.flags & flag::JOIN != 0 && g.party.is_some() && !g.session.is_empty() && !g.is_full())
            .map(|g| (g.clone(), g.flags & flag::FRIENDS != 0 && self.game_here(&g.app, presence::JOIN) == Here::Ready))
            .collect()
    }

    pub(super) fn party_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        items.extend(self.games_to_join(&user.id).into_iter().map(|(game, free)| {
            let user = user.clone();
            MenuItem::new(join_label(&game, free), move |s, _| s.join_friend(&user, &game, free))
        }));
    }

    fn join_friend(&mut self, user: &User, game: &Playing, free: bool) {
        if free { self.enter(&user.id, game, JOIN, None) } else { self.ask_to_join(user, game) }
    }

    /// Asks for an invitation in our DM, which is made if there is none.
    fn ask_to_join(&mut self, user: &User, game: &Playing) {
        if !self.people.party.busy.insert(user.id.clone()) {
            return;
        }
        let dm = self.location.dms.iter().find(|c| c.kind == 1 && c.recipients.iter().any(|u| u.id == user.id)).map(|c| c.id.clone());
        let (user, game) = (user.clone(), game.clone());
        if let Some(channel) = dm {
            return self.post_question(&channel, user, game);
        }
        self.call(Request::post("/users/@me/channels", json!({"recipients": [user.id]})), move |s, result, _| {
            let why = match result {
                Ok(v) => match v["id"].as_str() {
                    Some(channel) => {
                        s.note_dm(&v);
                        return s.post_question(channel, user, game);
                    }
                    None => tr("Discord gave no conversation").to_owned(),
                },
                Err(e) => e,
            };
            s.people.party.busy.remove(&user.id);
            s.overlays.notice = Some(tf!("Could not ask {name}: {e}", name = user.display(), e = why));
        });
    }

    fn post_question(&mut self, channel: &str, user: User, game: Playing) {
        let request = Request::post(format!("/channels/{channel}/messages"), about(JOIN_REQUEST, &game, &game.session));
        self.call(request, move |s, result, _| {
            s.people.party.busy.remove(&user.id);
            match result {
                Ok(_) => s.toast(tf!("Asked {name} to let you in", name = user.display())),
                Err(e) => s.overlays.notice = Some(tf!("Could not ask {name}: {e}", name = user.display(), e = e)),
            }
        });
    }

    fn game_name(&self, m: &Message, app: &str) -> String {
        let own = m.activity.as_deref().and_then(|a| a.name_override.as_deref());
        let named = own.or(m.application.as_deref().map(|a| a.name.as_str())).filter(|n| !n.is_empty());
        let played = || {
            let games = &self.people.presences.get(&m.author.id)?.games;
            games.iter().find(|g| g.app == app).map(|g| g.name.as_str()).filter(|n| !n.is_empty())
        };
        named.or_else(played).or_else(|| self.local_app_name(app)).unwrap_or(tr("A game")).to_owned()
    }
}

fn event_of(kind: u64) -> &'static str {
    if kind == SPECTATE { presence::SPECTATE } else { presence::JOIN }
}

/// Why the game here can't take us in.
fn not_ready(here: Here, game: &str) -> Option<String> {
    match here {
        Here::Ready => None,
        Here::Deaf => Some(tf!("{game} is running here, but it isn't taking invitations.", game = game)),
        Here::Absent => Some(tf!("{game} isn't running here. Start it to join.", game = game)),
        Here::Off => Some(tr("To join from here, turn on activity from local apps in the settings.").into()),
    }
}

fn join_label(game: &Playing, free: bool) -> String {
    if free { tf!("Join {game}", game = game.name) } else { tf!("Ask to join {game}", game = game.name) }
}

/// What can be done about a game message: a line that says how it stands, and its buttons.
struct Offer {
    line: Option<String>,
    size: Option<(u64, u64)>,
    buttons: Vec<El>,
}

fn invitation(s: &State, m: &Message, app: &str, name: &str, kind: u64, p: &Pal) -> Offer {
    let closed = |line: String, size| Offer { line: Some(line), size, buttons: Vec::new() };
    let game = match s.party_standing(m) {
        Standing::Expired => return closed(tr("This invitation has expired.").into(), None),
        Standing::Ended => return closed(tr("This invitation has ended.").into(), None),
        Standing::Unseen => return closed(tf!("Can't tell whether {name} is still playing.", name = s.name_here(&m.author)), None),
        Standing::Full(g) => return closed(tr("The party is full.").into(), g.size),
        Standing::Open(g) => g,
    };
    let size = game.size;
    if s.is_me(&m.author.id) {
        return Offer { line: None, size, buttons: Vec::new() };
    }
    if let Some(why) = not_ready(s.game_here(app, event_of(kind)), name) {
        return closed(why, size);
    }
    let busy = s.people.party.busy.contains(&m.id);
    let label = match (busy, kind) {
        (true, _) => tr("Joining…"),
        (_, SPECTATE) => tr("Spectate"),
        _ => tr("Join"),
    };
    let (host, invite) = (m.author.id.clone(), (m.channel_id.clone(), m.id.clone()));
    let game = Playing { name: name.to_owned(), ..game };
    let join = button(format!("game-join-{}", m.id), label, Tone::Primary, p, move |s, _| s.enter(&host, &game, kind, Some(invite.clone())));
    Offer { line: None, size, buttons: vec![join.disabled(busy)] }
}

fn request(s: &State, m: &Message, app: &str, name: &str, p: &Pal) -> Offer {
    let closed = |line: String| Offer { line: Some(line), size: None, buttons: Vec::new() };
    let mine = s.is_me(&m.author.id);
    match s.local.game_requests.get(&m.id) {
        Some(false) => return closed(tr("You declined.").into()),
        Some(true) => return closed(tr("You sent an invitation.").into()),
        None if s.invited_since(m) => return closed(if mine { tr("You were invited.") } else { tr("You sent an invitation.") }.into()),
        None => {}
    }
    if sent_at(m) + LASTS <= now() {
        return closed(tr("This request has expired.").into());
    }
    if mine {
        return closed(tr("Waiting for an invitation.").into());
    }
    let Some(game) = s.our_party(app) else {
        return closed(tf!("You aren't in a party of {game} that others can join.", game = name));
    };
    let asked = Asked {
        app: app.to_owned(),
        user: m.author.id.clone(),
        channel: m.channel_id.clone(),
        message: m.id.clone(),
        at: sent_at(m),
    };
    let busy = s.people.party.busy.contains(&m.id);
    let who = s.name_here(&m.author);
    let yes = asked.clone();
    let accept = button(format!("game-accept-{}", m.id), tr("Accept"), Tone::Primary, p, move |s, _| s.answer_request(yes.clone(), true))
        .label(tf!("Accept {name}'s request to join", name = who))
        .disabled(busy);
    let decline = button(format!("game-decline-{}", m.id), tr("Decline"), Tone::Plain, p, move |s, _| s.answer_request(asked.clone(), false))
        .label(tf!("Decline {name}'s request to join", name = who))
        .disabled(busy);
    if game.is_full() {
        return Offer { line: Some(tr("Your party is full.").into()), size: game.size, buttons: vec![decline] };
    }
    Offer { line: None, size: game.size, buttons: vec![accept, decline] }
}

/// The card of a message that invites to a game or asks to join ours.
pub(in crate::app) fn card(s: &State, m: &Message, p: &Pal) -> Option<El> {
    let (kind, app) = (kind_of(m)?, app_of(m)?);
    let name = s.game_name(m, app);
    let mine = s.is_me(&m.author.id);
    let heading = match kind {
        JOIN_REQUEST if mine => tr("You asked to join").to_owned(),
        JOIN_REQUEST => tf!("{name} asks to join your game", name = s.name_here(&m.author)),
        SPECTATE => tr("Invitation to watch").to_owned(),
        _ => tr("Invitation to play").to_owned(),
    };
    let offer = if kind == JOIN_REQUEST { request(s, m, app, &name, p) } else { invitation(s, m, app, &name, kind, p) };
    let line = |t: String, size: f32, weight: f32, color: Color| text(t).font(style(size, weight)).color(color).w_full().wrap();
    // A small window leaves little beside the channel list: first the picture goes, then the frame.
    let width = s.admin.width.get();
    let (pictured, framed) = (width >= 520.0, width >= 440.0);
    let picture = pictured.then(|| {
        let icon = m.application.as_deref().and_then(|a| a.icon_url());
        avatar(s, &name, app, 44.0, icon, p)
    });
    let buttons = (!offer.buttons.is_empty()).then(|| {
        if framed {
            row().w_full().flex_wrap().gap(sc(8.0)).pt(sc(6.0)).children(offer.buttons)
        } else {
            col().w_full().gap(sc(6.0)).pt(sc(6.0)).children(offer.buttons.into_iter().map(|b| b.w_full().px(0.0)))
        }
    });
    let words = col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .gap(sc(3.0))
        .child(line(heading, 12.0, 600.0, p.muted))
        .child(line(name.clone(), 15.0, 700.0, p.text))
        .children(offer.size.filter(|s| s.1 > 0).map(|(now, most)| line(tf!("{now} of {most} in the party", now = now, most = most), 12.0, 400.0, p.muted)))
        .children(offer.line.map(|t| line(t, 13.0, 400.0, p.body)))
        .children(buttons);
    let card = row().key(format!("game-{}", m.id)).max_w(sc(420.0)).w_full().gap(sc(12.0)).children(picture).child(words);
    Some(if framed { card.padding(sc(12.0)).radius(sc(8.0)).fill(p.side).border(1.0, p.edge) } else { card })
}

/// Buttons on a friend's profile for the games they can be joined in.
pub(super) fn profile_actions(s: &State, user: &User, p: &Pal) -> Vec<El> {
    let busy = s.people.party.busy.contains(&user.id);
    let games = s.games_to_join(&user.id).into_iter();
    games
        .map(|(game, free)| {
            let (key, label) = (format!("profile-join-{}", game.app), join_label(&game, free));
            let user = user.clone();
            row().w_full().child(button(key, &label, Tone::Primary, p, move |s, _| s.join_friend(&user, &game, free)).max_w_full().disabled(busy))
        })
        .collect()
}

// Scenes

const RIFT: &str = "400000000000000077";

/// A game on this computer with a party of `size`, as far as Discord and we know.
pub(in crate::app) fn scene_our_game(s: &mut State, size: [u64; 2]) {
    let activity = json!({"application_id": RIFT, "name": "Deep Rift", "type": 0, "party": {"id": "ours", "size": size}, "flags": flag::JOIN});
    s.people.activities.sent = vec![activity.clone()];
    s.people.party.apps = vec![Reported {
        app: RIFT.into(),
        activity,
        secrets: presence::Secrets { join: Secret::new(&"demo".into()), spectate: None },
        events: vec![presence::JOIN, presence::SPECTATE, presence::JOIN_REQUEST],
    }];
    s.slash.session = Some("demo".into());
}

/// Cleo's presence in a party of `size`; what may be done with it is in `flags`.
fn scene_their_game(s: &mut State, size: [u64; 2], flags: u64) {
    let activity = json!({"application_id": RIFT, "name": "Deep Rift", "type": 0, "session_id": "cleo", "party": {"id": "theirs", "size": size}, "flags": flags});
    s.presence_dispatch("PRESENCE_UPDATE", &json!({"user": {"id": "8"}, "status": "online", "activities": [activity]}));
}

/// The last message shown becomes Cleo's about a game, sent `ago` seconds ago.
fn scene_message(s: &mut State, kind: u64, ago: i64) {
    scene_main(s);
    s.composing.take_reply();
    let mut list = s.timeline.messages.take("20");
    list.truncate(3);
    let m = &mut list[2];
    m.content.clear();
    m.embeds.clear();
    m.mentions.clear();
    m.timestamp = (chrono::Utc::now() - chrono::Duration::seconds(ago)).to_rfc3339();
    m.activity = Some(Box::new(crate::model::MessageActivity { kind, party_id: Some("theirs".into()), name_override: None }));
    m.application = Some(Box::new(crate::model::MessageApplication { id: RIFT.into(), name: "Deep Rift".into(), icon: None }));
    s.timeline.messages.replace("20", list);
}

pub(in crate::app) fn scene_invite(s: &mut State) {
    scene_message(s, JOIN, 60);
    scene_our_game(s, [1, 4]);
    scene_their_game(s, [2, 4], flag::JOIN);
}

pub(in crate::app) fn scene_invite_not_running(s: &mut State) {
    scene_invite(s);
    s.people.party.apps.clear();
}

pub(in crate::app) fn scene_invite_full(s: &mut State) {
    scene_invite(s);
    scene_their_game(s, [4, 4], flag::JOIN);
}

pub(in crate::app) fn scene_invite_ended(s: &mut State) {
    scene_invite(s);
    s.presence_dispatch("PRESENCE_UPDATE", &json!({"user": {"id": "8"}, "status": "online", "activities": []}));
}

pub(in crate::app) fn scene_invite_expired(s: &mut State) {
    scene_message(s, JOIN, LASTS + 60);
    scene_our_game(s, [1, 4]);
    scene_their_game(s, [2, 4], flag::JOIN);
}

pub(in crate::app) fn scene_invite_unseen(s: &mut State) {
    scene_invite(s);
    s.people.presences.remove("8");
}

pub(in crate::app) fn scene_spectate(s: &mut State) {
    scene_message(s, SPECTATE, 60);
    scene_our_game(s, [1, 4]);
    scene_their_game(s, [4, 4], flag::SPECTATE);
}

pub(in crate::app) fn scene_request(s: &mut State) {
    scene_message(s, JOIN_REQUEST, 60);
    scene_our_game(s, [2, 4]);
}

pub(in crate::app) fn scene_request_full(s: &mut State) {
    scene_message(s, JOIN_REQUEST, 60);
    scene_our_game(s, [4, 4]);
}

pub(in crate::app) fn scene_request_declined(s: &mut State) {
    scene_request(s);
    s.local.game_requests.insert("13".into(), false);
}

pub(in crate::app) fn scene_request_expired(s: &mut State) {
    scene_message(s, JOIN_REQUEST, LASTS + 60);
    scene_our_game(s, [2, 4]);
}

pub(in crate::app) fn scene_invite_menu(s: &mut State) {
    scene_main(s);
    scene_our_game(s, [2, 4]);
    s.open_menu(rune::PointerPress { x: 320.0, y: 480.0 }, s.attach_menu());
}

pub(in crate::app) fn scene_ask(s: &mut State) {
    scene_main(s);
    let cleo = demo_user("8", "Cleo");
    s.people.replace_friends(None, vec![Relationship { id: "8".into(), kind: 1, user: Some(cleo.clone()), nickname: None }]);
    scene_their_game(s, [2, 4], flag::JOIN);
    let request = s.people.open_profile(cleo.clone());
    s.people.profile_loaded("8", request, cleo);
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    fn calls(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<(u64, Request)> {
        std::iter::from_fn(|| testing::next_call(rx)).collect()
    }

    fn labels(items: &[MenuItem]) -> Vec<String> {
        items.iter().map(|i| i.label().to_owned()).collect()
    }

    /// The scene's message about a game.
    fn shown(s: &State) -> Message {
        s.timeline.messages.message("20", "13").unwrap().clone()
    }

    #[test]
    fn a_card_offers_only_what_still_works() {
        let buttons = |scene: fn(&mut State)| {
            let mut s = State::default();
            scene(&mut s);
            let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
            for _ in 0..3 {
                rt.settle_all();
                rt.frame(1.0 / 60.0);
            }
            let keys: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key.as_deref().map(str::to_owned)).collect();
            assert!(keys.iter().any(|k| k == "game-13"), "the card shows");
            let of_game = |k: &&String| ["game-join-", "game-accept-", "game-decline-"].iter().any(|b| k.starts_with(b));
            keys.iter().filter(of_game).cloned().collect::<Vec<_>>()
        };
        assert_eq!(buttons(scene_invite), ["game-join-13"]);
        assert_eq!(buttons(scene_spectate), ["game-join-13"], "a full party can still be watched");
        assert_eq!(buttons(scene_request), ["game-accept-13", "game-decline-13"]);
        assert_eq!(buttons(scene_request_full), ["game-decline-13"]);
        let deaf = |s: &mut State| {
            scene_request(s);
            s.people.party.apps[0].events.clear();
        };
        assert_eq!(buttons(deaf), ["game-accept-13", "game-decline-13"], "the invitation is Discord's; the game needn't hear of the request");
        let invisible = |s: &mut State| {
            scene_request(s);
            s.people.own.status = "invisible".into();
        };
        let private = |s: &mut State| {
            scene_request(s);
            s.people.own.private = true;
        };
        assert!(buttons(invisible).is_empty() && buttons(private).is_empty(), "nobody sees the party");
        let closed: [fn(&mut State); 7] = [
            scene_invite_not_running, scene_invite_full, scene_invite_ended, scene_invite_expired, scene_invite_unseen,
            scene_request_declined, scene_request_expired,
        ];
        for (at, scene) in closed.into_iter().enumerate() {
            assert!(buttons(scene).is_empty(), "closed scene {at}");
        }
    }

    #[test]
    fn a_card_keeps_its_buttons_in_a_small_window() {
        for width in [360.0, 450.0, 560.0] {
            let scenes: [(fn(&mut State), &[&str]); 2] = [(scene_invite, &["game-join-13"]), (scene_request, &["game-accept-13", "game-decline-13"])];
            for (scene, keys) in scenes {
                let mut s = State::default();
                scene(&mut s);
                let mut rt = rune::Runtime::new(s, view, (width, 700.0), rune::Env::new(true, 1.0));
                for _ in 0..3 {
                    rt.settle_all();
                    rt.frame(1.0 / 60.0);
                }
                for key in keys {
                    let [x, y, w, h] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(*key)).unwrap_or_else(|| panic!("no {key} at {width}")).rect;
                    assert!(w >= 40.0 && x >= 0.0 && x + w <= width && y >= 48.0 && y + h <= 700.0, "{key} at {width}: {x} {y} {w} {h}");
                }
            }
        }
    }

    #[test]
    fn a_hidden_player_invites_nobody() {
        let hide: [fn(&mut State); 2] = [|s| s.people.own.status = "invisible".into(), |s| s.people.own.private = true];
        for hide in hide {
            let (mut s, mut rx) = testing::state();
            scene_our_game(&mut s, [1, 4]);
            assert_eq!(s.game_invite_items().len(), 1);
            hide(&mut s);
            assert!(s.game_invite_items().is_empty(), "at once, whatever was sent last");
            s.party_dispatch("MESSAGE_CREATE", &json!({"id": "900", "channel_id": "70", "author": {"id": "8", "username": "cleo"},
                "activity": {"type": 5, "party_id": "ours"}, "application": {"id": RIFT, "name": "Deep Rift"}}));
            assert!(s.people.party.requests.is_empty(), "the game isn't told");
            // Asked before, and accepted from a card still on screen.
            let asked = Asked { app: RIFT.into(), user: "8".into(), channel: "70".into(), message: "899".into(), at: now() };
            s.answer_request(asked, true);
            assert!(calls(&mut rx).is_empty() && s.overlays.toast.is_some());
        }
    }

    #[test]
    fn ids_from_a_message_stay_inside_their_part_of_the_request() {
        let (mut s, mut rx) = testing::state();
        scene_our_game(&mut s, [1, 4]);
        s.people.party.apps[0].app = "a/b".into();
        let game = Playing { app: "a/b".into(), session: "c d".into(), ..Default::default() };
        s.enter("8?x", &game, JOIN, Some(("2&0".into(), "1#3".into())));
        assert_eq!(calls(&mut rx).remove(0).1.path, "/users/8%3Fx/sessions/c%20d/activities/a%2Fb/1?channel_id=2%260&message_id=1%233");
    }

    #[test]
    fn an_invitation_follows_its_host() {
        let (mut s, _rx) = testing::state();
        scene_invite(&mut s);
        let m = shown(&s);
        assert!(matches!(s.party_standing(&m), Standing::Open(_)));
        scene_their_game(&mut s, [2, 4], flag::SPECTATE);
        assert_eq!(s.party_standing(&m), Standing::Ended, "the game no longer lets people join");
        let other = json!({"application_id": RIFT, "session_id": "cleo", "party": {"id": "another", "size": [1, 4]}, "flags": 2});
        s.presence_dispatch("PRESENCE_UPDATE", &json!({"user": {"id": "8"}, "status": "online", "activities": [other]}));
        assert_eq!(s.party_standing(&m), Standing::Ended, "they moved on to another party");
        s.people.presences.remove("8");
        assert_eq!(s.party_standing(&m), Standing::Unseen);
        let cleo = demo_user("8", "Cleo");
        s.people.replace_friends(None, vec![Relationship { id: "8".into(), kind: 1, user: Some(cleo), nickname: None }]);
        assert_eq!(s.party_standing(&m), Standing::Ended, "a friend without a presence is offline");
    }

    #[test]
    fn parties_we_cannot_see_are_followed_once_per_session() {
        let (mut s, mut rx) = testing::state();
        scene_invite(&mut s);
        s.timeline.visible_messages.insert("13".into());
        s.follow_hosts();
        assert!(calls(&mut rx).is_empty(), "this one is in plain sight");
        s.people.presences.remove("8");
        s.follow_hosts();
        s.follow_hosts();
        let sent = calls(&mut rx);
        assert_eq!((sent.len(), sent[0].1.path.as_str()), (1, "/users/@me/activities/subscribe"));
        let party = json!({"user_id": "8", "application_id": RIFT, "party_id": "theirs", "message_id": "13", "channel_id": "20"});
        assert_eq!(sent[0].1.body, Some(json!({"subscriptions": [party]})));
        s.party_dispatch("READY", &Value::Null);
        s.follow_hosts();
        assert_eq!(calls(&mut rx).len(), 1);
    }

    #[test]
    fn joining_hands_the_secret_to_the_game_and_nobody_else() {
        let socket = presence::testing::open();
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_invite(&mut s);
        let mut game = socket.connect(RIFT);
        s.party_tick(&mut tx);
        let m = shown(&s);
        let Standing::Open(theirs) = s.party_standing(&m) else { panic!("open") };
        let invite = || Some(("20".to_owned(), "13".to_owned()));
        s.enter("8", &theirs, JOIN, invite());
        assert!(calls(&mut rx).is_empty(), "the game never asked to hear of invitations");
        game.subscribe("SUBSCRIBE", presence::JOIN);
        s.party_tick(&mut tx);
        s.enter("8", &theirs, JOIN, invite());
        s.enter("8", &theirs, JOIN, invite());
        let sent = calls(&mut rx);
        assert_eq!(sent.len(), 1, "one press at a time");
        assert_eq!((sent[0].1.method, sent[0].1.path.as_str()),
            ("GET", format!("/users/8/sessions/cleo/activities/{RIFT}/1?channel_id=20&message_id=13").as_str()));
        let answer = json!({"secret": "open-sesame"});
        let event = Event::Called { id: sent[0].0, result: Ok(crate::model::Sealed(answer.clone())) };
        let raw = crate::gateway::GwCmd::Raw(crate::model::Sealed(answer));
        assert!(!format!("{event:?} {raw:?}").contains("sesame"));
        s.apply(event, &mut tx);
        assert_eq!(game.hear()["data"], json!({"secret": "open-sesame"}));
        let said = format!("{:?} {:?}", s.overlays.toast, s.overlays.notice);
        assert!(said.contains("Deep Rift") && !said.contains("sesame"), "{said}");

        // An invitation that stopped working says so, and can be tried again.
        s.enter("8", &theirs, JOIN, invite());
        let (id, _) = calls(&mut rx).remove(0);
        s.answer_call(id, Err("Unknown activity".into()), &mut tx);
        assert!(s.overlays.notice.take().unwrap().contains("Unknown activity"));
        s.enter("8", &theirs, JOIN, invite());
        assert_eq!(calls(&mut rx).len(), 1);
    }

    #[test]
    fn the_game_hears_of_a_request_and_its_answer_is_sent() {
        let socket = presence::testing::open();
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_our_game(&mut s, [1, 4]);
        s.people.activities.sent[0]["secrets"] = json!({"join": "hush"});
        let mut game = socket.connect(RIFT);
        game.command("SET_ACTIVITY", json!({"activity": {"party": {"id": "ours"}, "secrets": {"join": "hush"}}}));
        game.subscribe("SUBSCRIBE", presence::JOIN_REQUEST);
        s.party_tick(&mut tx);
        let ask = |s: &mut State, id: &str, ago: i64| {
            let at = (chrono::Utc::now() - chrono::Duration::seconds(ago)).to_rfc3339();
            s.party_dispatch("MESSAGE_CREATE", &json!({"id": id, "channel_id": "70", "timestamp": at, "author": {"id": "8", "username": "cleo"},
                "activity": {"type": 5, "party_id": "ours"}, "application": {"id": RIFT, "name": "Deep Rift"}}));
        };
        ask(&mut s, "900", 5);
        let heard = game.hear();
        assert_eq!((&heard["evt"], &heard["data"]["user"]["username"], &heard["data"]["type"]), (&json!("ACTIVITY_JOIN_REQUEST"), &json!("cleo"), &json!(5)));
        assert_eq!(heard["data"]["activity"]["party"]["id"], "ours");
        assert!(!heard.to_string().contains("hush"));
        game.command("SEND_ACTIVITY_JOIN_INVITE", json!({"user_id": "8"}));
        s.party_tick(&mut tx);
        let (id, r) = calls(&mut rx).remove(0);
        assert_eq!(r.path, "/channels/70/messages");
        assert_eq!(r.body, Some(json!({"activity": {"type": 1, "session_id": "demo", "party_id": "ours"}, "application_id": RIFT})));
        assert!(s.local.game_requests.is_empty(), "nothing is settled before Discord takes it");
        s.answer_call(id, Ok(json!({})), &mut tx);
        assert_eq!(s.local.game_requests.get("900"), Some(&true));

        ask(&mut s, "901", 5);
        game.hear();
        game.command("CLOSE_ACTIVITY_REQUEST", json!({"user_id": "8"}));
        s.party_tick(&mut tx);
        assert!(calls(&mut rx).is_empty());
        assert_eq!(s.local.game_requests.get("901"), Some(&false));

        ask(&mut s, "902", LASTS + 5);
        game.hear();
        s.party_tick(&mut tx);
        let late = game.command("SEND_ACTIVITY_JOIN_INVITE", json!({"user_id": "8"}));
        assert_eq!(late["data"]["code"], 4012, "it ran out");
        s.people.ignored.insert("8".into());
        ask(&mut s, "903", 5);
        assert!(s.people.party.requests.is_empty(), "ignored people don't reach the game");
    }

    #[test]
    fn invitations_are_offered_only_for_a_party_the_game_opened() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let offered = |s: &State| labels(&s.attach_menu()).contains(&"Invite to Deep Rift".to_owned());
        assert!(!offered(&s));
        s.composing.take_reply();
        scene_our_game(&mut s, [1, 4]);
        assert!(offered(&s));
        let item = s.game_invite_items().remove(0);
        item.run(&mut s, &mut tx);
        let (_, r) = calls(&mut rx).remove(0);
        assert_eq!(r.path, "/channels/20/messages");
        assert_eq!(r.body, Some(json!({"activity": {"type": 1, "session_id": "demo", "party_id": "ours"}, "application_id": RIFT})));
        scene_our_game(&mut s, [4, 4]);
        assert!(!offered(&s), "there's no room");
        scene_our_game(&mut s, [1, 4]);
        s.people.party.apps[0].secrets.join = None;
        assert!(!offered(&s), "the game took its secret back");
        s.people.party.apps.clear();
        item.run(&mut s, &mut tx);
        assert!(calls(&mut rx).is_empty() && s.overlays.toast.is_some(), "the game ended with the menu open");
    }

    #[test]
    fn a_friend_is_asked_in_a_dm_or_joined_when_the_party_is_open() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_ask(&mut s);
        let cleo = demo_user("8", "Cleo");
        let items = |s: &State| {
            let mut items = Vec::new();
            s.party_user_items(&cleo, &mut items);
            items
        };
        let ask = items(&s);
        assert_eq!(labels(&ask), ["Ask to join Deep Rift"]);
        ask[0].run(&mut s, &mut tx);
        ask[0].run(&mut s, &mut tx);
        let mut sent = calls(&mut rx);
        assert_eq!(sent.len(), 1);
        let (id, r) = sent.remove(0);
        assert_eq!((r.path.as_str(), r.body), ("/users/@me/channels", Some(json!({"recipients": ["8"]}))));
        s.answer_call(id, Ok(json!({"id": "70", "type": 1, "recipients": [{"id": "8", "username": "cleo"}]})), &mut tx);
        let (id, r) = calls(&mut rx).remove(0);
        assert_eq!(r.path, "/channels/70/messages");
        assert_eq!(r.body, Some(json!({"activity": {"type": 5, "session_id": "cleo", "party_id": "theirs"}, "application_id": RIFT})));
        s.answer_call(id, Ok(json!({})), &mut tx);
        ask[0].run(&mut s, &mut tx);
        assert_eq!(calls(&mut rx).remove(0).1.path, "/channels/70/messages", "the DM is there now");

        scene_their_game(&mut s, [4, 4], flag::JOIN);
        assert!(items(&s).is_empty(), "full");
        scene_their_game(&mut s, [1, 4], 0);
        assert!(items(&s).is_empty(), "the game doesn't let people join");
        scene_their_game(&mut s, [1, 4], flag::JOIN | flag::FRIENDS);
        assert_eq!(labels(&items(&s)), ["Ask to join Deep Rift"], "it isn't running here");
        scene_our_game(&mut s, [1, 4]);
        assert_eq!(labels(&items(&s)), ["Join Deep Rift"]);
        s.people.remove_relationship("8");
        assert!(items(&s).is_empty(), "only friends");
    }
}
