//! Discord's Quests: taking part, how far Discord says we are, and claiming what was earned.
//! Nothing here reports progress: that would claim play or watching that never happened.

mod page;

use super::dialog::{Dialog, Field, PageKind};
use super::*;
use crate::clock::seconds as now;
use crate::model::epoch_seconds;
use serde_json::{Value, json};

/// Discord's name for a full page of quests, sent with each action.
const PLACE: u64 = 11;
/// A quest marked with this is not to be shown.
const HIDDEN: u64 = 21;
const CDN: &str = "https://cdn.discordapp.com/assets/quests";

/// What a reward can be claimed for, by Discord's number.
const PLATFORMS: [(u64, &str); 5] = [(0, "Any platform"), (1, "Xbox"), (2, "PlayStation"), (3, "Nintendo Switch"), (4, "PC")];

struct Task {
    kind: String,
    target: u64,
    about: String,
}

struct Reward {
    name: String,
    /// It comes as a code to enter elsewhere.
    code: bool,
    orbs: Option<u64>,
    nitro_orbs: Option<u64>,
    /// Where the code is entered.
    link: Option<String>,
    expires: Option<i64>,
    /// How to use it, by platform.
    help: Vec<(u64, String)>,
}

/// How far Discord says we are.
#[derive(Default)]
struct Status {
    accepted: bool,
    completed: bool,
    claimed: bool,
    claimed_at: Option<i64>,
    tier: Option<usize>,
    /// By task: the value reached, and whether the task is done.
    progress: HashMap<String, (u64, bool)>,
}

struct Quest {
    id: String,
    name: String,
    game: String,
    publisher: String,
    starts: Option<i64>,
    ends: Option<i64>,
    claim_by: Option<i64>,
    /// All the tasks are needed, not just one.
    every: bool,
    tasks: Vec<Task>,
    rewards: Vec<Reward>,
    /// We get one of the rewards, by how early we are.
    tiered: bool,
    platforms: Vec<u64>,
    /// For light and for dark colours.
    picture: [Option<String>; 2],
    /// Goes back to Discord with what we do about the quest.
    sealed: Option<String>,
    status: Status,
}

/// Where a quest is in its life, for us.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    /// Completed, with its reward waiting.
    Earned,
    Accepted,
    Open,
    Upcoming,
    /// It ended before we completed it.
    Ended,
    /// Completed, but the time to claim ran out.
    TooLate,
    Claimed,
}

fn words(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

fn time(v: &Value, key: &str) -> Option<i64> {
    v[key].as_str().and_then(epoch_seconds)
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

impl Reward {
    fn of(v: &Value) -> Self {
        // Claimed quests carry the name beside the rest.
        let name = v["messages"]["name"].as_str().or(v["name"].as_str()).unwrap_or_default().to_owned();
        let help = v["messages"]["redemption_instructions_by_platform"].as_object().into_iter().flatten();
        Self {
            name,
            code: v["type"] == 1,
            orbs: v["orb_quantity"].as_u64().filter(|n| *n > 0),
            nitro_orbs: v["premium_orb_quantity"].as_u64().filter(|n| *n > 0),
            link: v["redemption_link"].as_str().filter(|l| l.starts_with("https://")).map(str::to_owned),
            expires: time(v, "expires_at"),
            help: help.filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_owned()))).collect(),
        }
    }
}

impl Status {
    fn of(v: &Value) -> Self {
        let progress = v["progress"].as_object().into_iter().flatten();
        Self {
            accepted: v["enrolled_at"].is_string(),
            completed: v["completed_at"].is_string(),
            claimed: v["claimed_at"].is_string(),
            claimed_at: time(v, "claimed_at"),
            tier: v["claimed_tier"].as_u64().and_then(|t| usize::try_from(t).ok()),
            progress: progress.map(|(k, p)| (k.clone(), (p["value"].as_u64().unwrap_or(0), p["completed_at"].is_string()))).collect(),
        }
    }
}

impl Quest {
    fn of(v: &Value) -> Option<Self> {
        let c = &v["config"];
        let id = v["id"].as_str().or(c["id"].as_str()).filter(|id| !id.is_empty())?.to_owned();
        let (rewards, tasks) = (&c["rewards_config"], &c["task_config_v2"]);
        let still = |name: &&str| [".png", ".jpg", ".jpeg", ".webp"].iter().any(|end| name.to_lowercase().ends_with(end));
        let picture = |theme: &str| {
            let name = |key: &str| c["assets"][key].as_str().filter(still);
            // The plain name is that of a file each theme has in its own folder.
            let themed = || name("game_tile").map(|name| format!("{CDN}/{id}/{theme}/{name}"));
            name(&format!("game_tile_{theme}")).map(|name| format!("{CDN}/{id}/{name}")).or_else(themed)
        };
        Some(Self {
            name: words(&c["messages"], "quest_name"),
            game: words(&c["messages"], "game_title"),
            publisher: words(&c["messages"], "game_publisher"),
            starts: time(c, "starts_at"),
            ends: time(c, "expires_at"),
            claim_by: time(rewards, "rewards_expire_at"),
            every: tasks["join_operator"] == "and",
            tasks: tasks["tasks"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(kind, t)| Task { kind: kind.clone(), target: t["target"].as_u64().unwrap_or(0), about: words(&t["messages"], "task_description") })
                .collect(),
            rewards: list(rewards, "rewards").chain(list(c, "rewards")).map(Reward::of).collect(),
            tiered: rewards["assignment_method"] == 2,
            platforms: list(rewards, "platforms").filter_map(Value::as_u64).collect(),
            picture: [picture("light"), picture("dark")],
            sealed: v["traffic_metadata_sealed"].as_str().map(str::to_owned),
            status: Status::of(&v["user_status"]),
            id,
        })
    }

    fn stage(&self, now: i64) -> Stage {
        let over = |t: Option<i64>| t.is_some_and(|t| t <= now);
        if self.status.claimed {
            Stage::Claimed
        } else if self.status.completed {
            if over(self.claim_by) { Stage::TooLate } else { Stage::Earned }
        } else if over(self.ends) {
            Stage::Ended
        } else if self.status.accepted {
            Stage::Accepted
        } else if self.starts.is_some_and(|t| t > now) {
            Stage::Upcoming
        } else {
            Stage::Open
        }
    }

    /// The rewards that are ours once claimed, else all there are.
    fn ours(&self) -> &[Reward] {
        match self.status.tier {
            Some(t) if self.tiered && t < self.rewards.len() => &self.rewards[t..=t],
            _ => &self.rewards,
        }
    }

    /// What every action on the quest sends.
    fn action(&self) -> Value {
        let mut body = json!({"location": PLACE});
        if let Some(sealed) = &self.sealed {
            body["traffic_metadata_sealed"] = sealed.as_str().into();
        }
        body
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Now,
    Claimed,
}

#[derive(Default)]
pub struct Quests {
    tab: Tab,
    /// `None` until they arrive.
    now: Option<Result<Vec<Quest>, String>>,
    claimed: Option<Result<Vec<Quest>, String>>,
    /// How many Discord keeps from this account.
    excluded: usize,
    /// Discord takes no new acceptances from us until then.
    blocked_until: Option<i64>,
    /// Quests with an action on its way.
    busy: HashSet<String>,
    /// Discord's page was opened to go on there.
    away: bool,
}

impl Quests {
    fn all(&self) -> impl Iterator<Item = &Quest> {
        self.now.iter().chain(&self.claimed).flatten().flatten()
    }

    fn get(&self, id: &str) -> Option<&Quest> {
        self.all().find(|q| q.id == id)
    }

    fn note(&mut self, id: &str, status: &Value) -> bool {
        let mut found = false;
        for q in self.now.iter_mut().chain(&mut self.claimed).flatten().flatten().filter(|q| q.id == id) {
            q.status = Status::of(status);
            found = true;
        }
        found
    }

    fn note_claimed(&mut self, id: &str, at: Option<i64>) {
        for q in self.now.iter_mut().chain(&mut self.claimed).flatten().flatten().filter(|q| q.id == id) {
            (q.status.claimed, q.status.claimed_at) = (true, at);
        }
    }

    fn blocked(&self, now: i64) -> Option<i64> {
        self.blocked_until.filter(|t| *t > now)
    }
}

impl State {
    pub(super) fn open_quests(&mut self) {
        self.quests.tab = Tab::Now;
        self.quests.away = false;
        self.push_page(tr("Quests").into(), PageKind::Quests, Rc::new(page::view));
        self.load_quests();
    }

    /// The quests of an answer that Discord wants shown.
    fn shown_quests(v: &Value) -> Vec<Quest> {
        list(v, "quests").filter(|q| !list(&q["config"], "features").any(|f| *f == HIDDEN)).filter_map(Quest::of).collect()
    }

    /// What came last time stays on screen meanwhile.
    fn load_quests(&mut self) {
        let q = &mut self.quests;
        for slot in [&mut q.now, &mut q.claimed] {
            if matches!(slot, Some(Err(_))) {
                *slot = None;
            }
        }
        self.call(Request::get("/quests/@me"), |s, result, _| match result {
            Ok(v) => {
                s.quests.now = Some(Ok(Self::shown_quests(&v)));
                s.quests.excluded = list(&v, "excluded_quests").count();
                s.quests.blocked_until = time(&v, "quest_enrollment_blocked_until");
            }
            Err(e) => s.quests_failed(e, |q| &mut q.now),
        });
        self.call(Request::get("/quests/@me/claimed"), |s, result, _| match result {
            Ok(v) => {
                let mut quests = Self::shown_quests(&v);
                // Being in this list is what says so; its entries may lack a status.
                for q in &mut quests {
                    q.status.claimed = true;
                }
                s.quests.claimed = Some(Ok(quests));
            }
            Err(e) => s.quests_failed(e, |q| &mut q.claimed),
        });
    }

    fn quests_failed(&mut self, error: String, slot: fn(&mut Quests) -> &mut Option<Result<Vec<Quest>, String>>) {
        let slot = slot(&mut self.quests);
        if matches!(slot, Some(Ok(_))) {
            self.overlays.notice = Some(tf!("Could not load your quests: {e}", e = error));
        } else {
            *slot = Some(Err(error));
        }
    }

    pub(super) fn quests_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        match kind {
            "QUESTS_USER_STATUS_UPDATE" => {
                let status = &data["user_status"];
                status["quest_id"].as_str().is_some_and(|id| self.quests.note(id, status))
            }
            "QUESTS_USER_COMPLETION_UPDATE" if data.get("quest_enrollment_blocked_until").is_some() => {
                self.quests.blocked_until = time(data, "quest_enrollment_blocked_until");
                true
            }
            _ => false,
        }
    }

    /// Something may have been done while Discord's page had the focus.
    pub(super) fn quests_refocused(&mut self) {
        if std::mem::take(&mut self.quests.away) && self.overlays.pages.iter().any(|p| p.kind == PageKind::Quests) {
            self.load_quests();
        }
    }

    fn open_quest_web(&mut self, id: Option<&str>, tx: &mut Tx) {
        let url = id.map_or("https://discord.com/quest-home".to_owned(), |id| format!("https://discord.com/quests/{id}"));
        self.quests.away = self.open_web(&url, tx);
    }

    fn accept_quest(&mut self, id: &str) {
        let at = now();
        let Some(q) = self.quests.get(id).filter(|q| q.stage(at) == Stage::Open) else { return };
        let request = Request::post(format!("/quests/{id}/enroll"), q.action());
        if self.quests.blocked(at).is_some() || !self.quests.busy.insert(id.to_owned()) {
            return;
        }
        let id = id.to_owned();
        self.call_typed(request, move |s, result, tx| {
            s.quests.busy.remove(&id);
            match result {
                Ok(v) => {
                    s.quests.note(&id, &v);
                    s.toast(tr("Quest accepted"));
                }
                Err(e) => s.quest_refused(&id, e, tx),
            }
        });
    }

    /// Discord's page can show the captcha that we can't.
    fn quest_refused(&mut self, id: &str, e: Failure, tx: &mut Tx) {
        if e.captcha {
            self.open_quest_web(Some(id), tx);
            self.toast(tr("Discord wants a captcha for this. Continue in your browser."));
        } else {
            self.overlays.notice = Some(tf!("Discord refused that: {e}", e = e.why));
        }
    }

    /// Claims the reward, asking what it's for where there is a choice.
    fn ask_claim(&mut self, id: &str, tx: &mut Tx) {
        let Some(q) = self.quests.get(id).filter(|q| q.stage(now()) == Stage::Earned) else { return };
        let known: Vec<(u64, &str)> = PLATFORMS.iter().filter(|p| q.platforms.contains(&p.0)).map(|p| (p.0, tr(p.1))).collect();
        match known[..] {
            // Nothing we could name to Discord.
            [] => self.open_quest_web(Some(id), tx),
            [(only, _)] => self.claim_quest(id, only),
            _ => {
                let options = known.iter().map(|(n, name)| (n.to_string(), *name));
                let fields = vec![Field::note(tr("The reward only works where you choose it for.")), Field::choice("platform", tr("Platform"), options, "")];
                let id = id.to_owned();
                self.open_dialog(Dialog::new(tr("Claim reward"), tr("Claim reward"), fields, move |s, v, _| {
                    let Ok(platform) = v.text("platform").parse() else { return };
                    s.close_dialog();
                    s.claim_quest(&id, platform);
                }), tx);
            }
        }
    }

    fn claim_quest(&mut self, id: &str, platform: u64) {
        let Some(q) = self.quests.get(id).filter(|q| q.stage(now()) == Stage::Earned) else { return };
        let mut body = q.action();
        body["platform"] = platform.into();
        if !self.quests.busy.insert(id.to_owned()) {
            return;
        }
        let id = id.to_owned();
        self.call_typed(Request::post(format!("/quests/{id}/claim-reward"), body), move |s, result, tx| {
            s.quests.busy.remove(&id);
            match result {
                Ok(v) => {
                    let claimed = v["claimed_at"].is_string();
                    if claimed {
                        // Before the new list comes, so that it isn't claimed twice.
                        s.quests.note_claimed(&id, time(&v, "claimed_at"));
                    }
                    match list(&v, "errors").next() {
                        Some(e) => {
                            let why = e["message"].as_str().unwrap_or(tr("It gave no reason.")).to_owned();
                            s.quest_refused(&id, Failure { why, ..Default::default() }, tx);
                        }
                        None if claimed => s.toast(tr("Reward claimed")),
                        None => s.toast(tr("Discord is still working on the reward")),
                    }
                    s.load_quests();
                }
                Err(e) => s.quest_refused(&id, e, tx),
            }
        });
    }

    /// Fetches the code of a claimed reward. It is only ever in the dialog that shows it.
    fn show_reward_code(&mut self, id: &str) {
        if !self.quests.busy.insert(id.to_owned()) {
            return;
        }
        let id = id.to_owned();
        self.call(Request::get(format!("/quests/{id}/reward-code")), move |s, result, tx| {
            s.quests.busy.remove(&id);
            let v = match result {
                Ok(v) => v,
                Err(e) => return s.overlays.notice = Some(tf!("Could not get the code: {e}", e = e)),
            };
            let Some(code) = v["code"].as_str().filter(|c| !c.is_empty()).map(str::to_owned) else {
                return s.overlays.notice = Some(tr("Discord has no code for this reward.").into());
            };
            let platform = v["platform"].as_u64().unwrap_or(0);
            let help = s.quests.all().filter(|q| q.id == id).flat_map(Quest::ours).flat_map(|r| &r.help).find(|h| h.0 == platform).map(|h| h.1.clone());
            let shown = if s.hides_personal() { tr("Hidden by streamer mode").to_owned() } else { code.clone() };
            let fields = std::iter::once(Field::note(shown)).chain(help.map(Field::note)).collect();
            s.open_dialog(Dialog::new(tr("Your code"), tr("Copy"), fields, move |s, _, tx| {
                tx.copy(code.clone());
                s.close_dialog();
                s.toast(tr("Copied"));
            }), tx);
        });
    }
}

fn demo_quest(id: &str, name: &str, game: &str, days: i64, tasks: Value, status: Value) -> Value {
    json!({"id": id, "user_status": status, "config": {"id": id, "starts_at": in_days(-20), "expires_at": in_days(days), "features": [3],
        "assets": {"game_tile": "tile.png"},
        "messages": {"quest_name": name, "game_title": game, "game_publisher": "Alien Studios"},
        "task_config_v2": {"join_operator": "or", "tasks": tasks},
        "rewards_config": {"assignment_method": 1, "platforms": [0], "rewards_expire_at": in_days(days + 20), "rewards": [
            {"type": 1, "sku_id": "1", "messages": {"name": "Cybernetic Headgear", "redemption_instructions_by_platform": {"0": "Enter the code at alien.studios/redeem"}}, "redemption_link": "https://alien.studios/redeem"}]}}})
}

fn demo_status(progress: Value, done: bool, claimed: bool) -> Value {
    let at = "2026-12-20T10:00:00+00:00";
    json!({"enrolled_at": at, "completed_at": done.then_some(at), "claimed_at": claimed.then_some(at), "progress": progress})
}

fn demo_quests(s: &mut State) {
    scene_main(s);
    let play = json!({"PLAY_ON_DESKTOP": {"target": 900}, "PLAY_ON_XBOX": {"target": 900}});
    let played = json!({"PLAY_ON_DESKTOP": {"value": 900, "completed_at": "2026-12-20T10:00:00+00:00"}});
    let quests = [
        demo_quest("80", "Kill the Aliens", "Cyberalien 2077", 5, play.clone(), demo_status(json!({"PLAY_ON_DESKTOP": {"value": 405}}), false, false)),
        demo_quest("81", "A Long Evening With Every Friend You Have", "Lantern Festival of the Northern Reaches", 12, json!({"WATCH_VIDEO": {"target": 30}, "STREAM_ON_DESKTOP": {"target": 900}}), Value::Null),
        demo_quest("82", "First Harvest", "Tiny Farm", 2, json!({"ACHIEVEMENT_IN_GAME": {"target": 3, "messages": {"task_description": "Bring in three harvests."}}}), demo_status(json!({"ACHIEVEMENT_IN_GAME": {"value": 3, "completed_at": "2026-12-20T10:00:00+00:00"}}), true, false)),
        demo_quest("86", "High Score", "Word Garden", 6, json!({"ACHIEVEMENT_IN_ACTIVITY": {"target": 1}}), demo_status(json!({}), false, false)),
        demo_quest("83", "Night Race", "Drift City", -3, play.clone(), demo_status(json!({}), false, false)),
        demo_quest("84", "Old Times", "Retro Box", -40, play.clone(), demo_status(played.clone(), true, false)),
    ];
    let claimed = demo_quest("85", "Deep Dive", "Sea of Glass", -8, play, demo_status(played, true, true));
    s.quests.now = Some(Ok(quests.iter().filter_map(Quest::of).collect()));
    s.quests.claimed = Some(Ok(Quest::of(&claimed).into_iter().collect()));
    s.push_page(tr("Quests").into(), PageKind::Quests, Rc::new(page::view));
}

pub(super) fn scene_quests(s: &mut State) {
    demo_quests(s);
}

pub(super) fn scene_claimed(s: &mut State) {
    demo_quests(s);
    s.quests.tab = Tab::Claimed;
}

pub(super) fn scene_blocked(s: &mut State) {
    demo_quests(s);
    s.quests.blocked_until = Some(now() + 3 * 86_400);
    s.quests.excluded = 2;
}

pub(super) fn scene_empty(s: &mut State) {
    demo_quests(s);
    s.quests.now = Some(Ok(Vec::new()));
}

pub(super) fn scene_claimed_empty(s: &mut State) {
    scene_claimed(s);
    s.quests.claimed = Some(Ok(Vec::new()));
}

pub(super) fn scene_loading(s: &mut State) {
    demo_quests(s);
    s.quests.now = None;
}

pub(super) fn scene_error(s: &mut State) {
    demo_quests(s);
    s.quests.now = Some(Err("HTTP 503: upstream connect error".into()));
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    fn stage(s: &State, id: &str) -> Stage {
        s.quests.get(id).unwrap().stage(now())
    }

    fn calls(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<(u64, Request)> {
        std::iter::from_fn(|| testing::next_call(rx)).collect()
    }

    #[test]
    fn a_quest_says_where_it_is() {
        let (mut s, _rx) = testing::state();
        demo_quests(&mut s);
        let stages: Vec<Stage> = ["80", "81", "82", "83", "84", "85"].iter().map(|id| stage(&s, id)).collect();
        use Stage::*;
        assert_eq!(stages, [Accepted, Open, Earned, Ended, TooLate, Claimed]);
        assert!(Quest::of(&json!({"config": 3})).is_none());
        let bare = Quest::of(&json!({"id": "1", "config": {"starts_at": "2999-01-01T00:00:00+00:00"}})).unwrap();
        assert!(bare.stage(now()) == Upcoming && bare.tasks.is_empty());
        let odd = Quest::of(&json!({"id": "1", "config": {}, "user_status": {"claimed_at": "soon"}})).unwrap();
        assert!(odd.stage(now()) == Claimed && odd.status.claimed_at.is_none(), "claimed, at a time we can't tell");
    }

    #[test]
    fn a_picture_is_looked_for_in_its_themes_folder() {
        let picture = |assets: Value| Quest::of(&json!({"id": "7", "config": {"assets": assets}})).unwrap().picture;
        let at = |path: &str| Some(format!("https://cdn.discordapp.com/assets/quests/7/{path}"));
        assert_eq!(picture(json!({"game_tile": "tile.jpg"})), [at("light/tile.jpg"), at("dark/tile.jpg")]);
        assert_eq!(picture(json!({"game_tile": "tile.jpg", "game_tile_dark": "night.png"})), [at("light/tile.jpg"), at("night.png")]);
        assert_eq!(picture(json!({"game_tile": "tile.mp4"})), [None, None]);
    }

    #[test]
    fn a_block_on_accepting_comes_and_goes_over_the_gateway() {
        let (mut s, mut rx) = testing::state();
        demo_quests(&mut s);
        let update = |s: &mut State, until: Value| s.quests_dispatch("QUESTS_USER_COMPLETION_UPDATE", &json!({"quest_enrollment_blocked_until": until}));
        assert!(update(&mut s, json!("2999-01-01T00:00:00+00:00")));
        s.accept_quest("81");
        assert!(calls(&mut rx).is_empty());
        assert!(!s.quests_dispatch("QUESTS_USER_COMPLETION_UPDATE", &json!({})) && s.quests.blocked(now()).is_some());
        assert!(update(&mut s, Value::Null));
        s.accept_quest("81");
        assert_eq!(calls(&mut rx).len(), 1);
    }

    #[test]
    fn progress_is_what_discord_reports_over_the_gateway() {
        let (mut s, _rx) = testing::state();
        demo_quests(&mut s);
        let mut status = demo_status(json!({"PLAY_ON_DESKTOP": {"value": 600}}), false, false);
        status["quest_id"] = "80".into();
        assert!(s.quests_dispatch("QUESTS_USER_STATUS_UPDATE", &json!({"user_status": status})));
        assert_eq!(s.quests.get("80").unwrap().status.progress["PLAY_ON_DESKTOP"], (600, false));
        status["quest_id"] = "999".into();
        assert!(!s.quests_dispatch("QUESTS_USER_STATUS_UPDATE", &json!({"user_status": status})));
    }

    #[test]
    fn accepting_is_one_request_and_nothing_else_is_ever_sent() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_quests(&mut s);
        s.accept_quest("80");
        assert!(calls(&mut rx).is_empty(), "it's accepted already");
        s.quests.blocked_until = Some(now() + 60);
        s.accept_quest("81");
        assert!(calls(&mut rx).is_empty(), "Discord takes none now");
        s.quests.blocked_until = Some(now() - 60);
        s.accept_quest("81");
        s.accept_quest("81");
        let sent = calls(&mut rx);
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].1.path.as_str(), sent[0].1.body.clone().unwrap()), ("/quests/81/enroll", json!({"location": 11})));
        s.answer_call(sent[0].0, Err("HTTP 403: no".into()), &mut tx);
        assert!(stage(&s, "81") == Stage::Open && s.overlays.notice.is_some());
        s.accept_quest("81");
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(demo_status(json!({}), false, false)), &mut tx);
        assert_eq!(stage(&s, "81"), Stage::Accepted);
        for n in 1..200 {
            s.tick(n as f64, &mut tx);
        }
        assert!(calls(&mut rx).iter().all(|(_, r)| !r.path.starts_with("/quests")), "an accepted quest stays as Discord has it");
    }

    #[test]
    fn claiming_needs_an_earned_reward_and_shows_what_discord_answers() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_quests(&mut s);
        for id in ["80", "81", "83", "84", "85"] {
            s.ask_claim(id, &mut tx);
        }
        assert!(calls(&mut rx).is_empty());
        s.ask_claim("82", &mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body.unwrap()), ("/quests/82/claim-reward", json!({"location": 11, "platform": 0})));
        s.answer_call(id, Ok(json!({"claimed_at": null, "errors": [{"message": "Out of codes"}]})), &mut tx);
        assert!(s.overlays.notice.as_ref().unwrap().contains("Out of codes") && stage(&s, "82") == Stage::Earned);
        calls(&mut rx);
        s.ask_claim("82", &mut tx);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"claimed_at": "2027-01-01T00:00:00+00:00", "errors": []})), &mut tx);
        let again: Vec<String> = calls(&mut rx).into_iter().map(|(_, r)| r.path).collect();
        assert_eq!(again, ["/quests/@me", "/quests/@me/claimed"]);
        assert_eq!(stage(&s, "82"), Stage::Claimed);
        s.ask_claim("82", &mut tx);
        assert!(calls(&mut rx).is_empty(), "not twice, even before the new list is here");
    }

    #[test]
    fn a_choice_of_platforms_is_asked_for() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_quests(&mut s);
        let platforms = |s: &mut State, list: &[u64]| {
            if let Some(Ok(all)) = &mut s.quests.now {
                all.iter_mut().find(|q| q.id == "82").unwrap().platforms = list.to_vec();
            }
        };
        platforms(&mut s, &[1, 2, 99]);
        s.ask_claim("82", &mut tx);
        assert!(s.overlays.dialog.is_some() && calls(&mut rx).is_empty());
        s.submit_dialog(&mut tx);
        assert_eq!(calls(&mut rx)[0].1.body.as_ref().unwrap()["platform"], 1);
        s.quests.busy.clear();
        platforms(&mut s, &[99]);
        s.ask_claim("82", &mut tx);
        assert!(s.quests.away && calls(&mut rx).is_empty(), "one we don't know is left to Discord");
    }

    #[test]
    fn a_captcha_goes_to_discords_page_and_coming_back_loads_again() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_quests(&mut s);
        s.ask_claim("82", &mut tx);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        let refused = crate::api::ApiError::Http(400, r#"{"captcha_sitekey":"x","captcha_key":["captcha-required"]}"#.into());
        s.finish_call(id, Err(refused.into()), &mut tx);
        assert!(s.quests.away && s.overlays.notice.is_none());
        s.quests.away = false;
        s.quest_refused("82", Failure { why: "No captcha today".into(), ..Default::default() }, &mut tx);
        assert!(!s.quests.away && s.overlays.notice.take().is_some(), "the words alone mean nothing");
        s.quest_refused("82", Failure { why: "Nein".into(), captcha: true, ..Default::default() }, &mut tx);
        assert!(s.quests.away && s.overlays.notice.is_none());
        s.window_focus(true);
        assert_eq!(calls(&mut rx).len(), 2);
        s.window_focus(true);
        assert!(calls(&mut rx).is_empty(), "once for each visit");
        s.open_quest_web(None, &mut tx);
        s.open_page("Above", |_, _| el());
        s.window_focus(true);
        assert_eq!(calls(&mut rx).len(), 2, "the quests are still open underneath");
        s.close_page();
        s.open_quest_web(None, &mut tx);
        s.close_page();
        s.open_page("Another", |_, _| el());
        s.window_focus(true);
        assert!(calls(&mut rx).is_empty() && !s.quests.away);
    }

    #[test]
    fn a_reward_code_is_shown_and_never_part_of_a_notice() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_quests(&mut s);
        s.show_reward_code("85");
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("GET", "/quests/85/reward-code"));
        s.answer_call(id, Ok(json!({"code": "111-1111111", "platform": 0})), &mut tx);
        let notes: Vec<&str> = s.overlays.dialog.as_ref().unwrap().fields.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(notes, ["111-1111111", "Enter the code at alien.studios/redeem"]);
        s.close_dialog();
        // Sharing the screen turns streamer mode on.
        s.voice_call.note_own_state(Some("100".into()), Some("12".into()), true, false, true, true);
        s.show_reward_code("85");
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"code": "111-1111111", "platform": 0})), &mut tx);
        assert!(s.overlays.dialog.as_ref().unwrap().fields.iter().all(|f| !f.label.contains("111")));
        s.close_dialog();
        s.show_reward_code("85");
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"code": null})), &mut tx);
        assert!(s.overlays.dialog.is_none() && s.overlays.notice.is_some());
    }

    #[test]
    fn claimed_quests_without_a_status_still_count_as_claimed() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_quests();
        let sent = calls(&mut rx);
        s.answer_call(sent[0].0, Ok(json!({"quests": [{"id": "1", "config": {"features": [21]}}, {"id": "2", "config": {}}], "excluded_quests": [{"id": "3"}], "quest_enrollment_blocked_until": null})), &mut tx);
        assert!(s.quests.get("1").is_none() && s.quests.get("2").is_some() && s.quests.excluded == 1);
        s.answer_call(sent[1].0, Ok(json!({"quests": [{"id": "9", "user_status": null, "config": {"rewards": [{"type": 4, "name": "Orbs", "orb_quantity": 700}]}}, {"id": "10", "config": {"features": [21]}}]})), &mut tx);
        assert!(s.quests.get("10").is_none(), "Discord wants it out of sight");
        let q = s.quests.get("9").unwrap();
        assert!(q.stage(now()) == Stage::Claimed && q.rewards[0].orbs == Some(700));
        s.load_quests();
        let sent = calls(&mut rx);
        s.answer_call(sent[0].0, Err("HTTP 500: no".into()), &mut tx);
        assert!(s.quests.get("2").is_some() && s.overlays.notice.is_some(), "what was shown stays");
    }

    #[test]
    fn the_quests_fit_a_narrow_window_and_flag_what_cant_be_done_here() {
        for (name, scene) in SCENES.iter().filter(|s| s.0.starts_with("quests")) {
            let mut s = State::default();
            scene(&mut s);
            // Tall enough for every quest, to look at their buttons.
            let height = if *name == "quests" { 3000.0 } else { 700.0 };
            let mut rt = rune::Runtime::new(s, view, (360.0, height), rune::Env::new(true, 1.0));
            crate::app::tests::settle(&mut rt);
            let page: Vec<_> = rt.elements().into_iter().filter(|e| e.path.contains("page-body") && e.rect[2] > 0.0).collect();
            assert!(!page.is_empty(), "{name}");
            for e in &page {
                let [x, _, w, _] = e.rect;
                assert!(x >= -0.5 && x + w <= 360.5, "{name}: {} {:?} at {:?}", e.path, e.text, e.rect);
            }
            if *name == "quests" {
                let has = |key: &str| page.iter().any(|e| e.key.as_deref() == Some(key));
                assert!(has("quest-unsupported-80") && has("quest-unsupported-81") && !has("quest-unsupported-82"));
                assert!(has("quest-web-86") && !has("quest-unsupported-86"), "the activity reports by itself, but runs on Discord");
                assert!(has("quest-accept-81") && has("quest-claim-82") && !has("quest-accept-83") && !has("quest-claim-84"));
            }
        }
    }
}
