//! System messages, forwards, polls and stickers.

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use crate::guild::perm;
use crate::model::{Poll, SnapshotMessage, Sticker, lenient};
use serde::Deserialize;
use serde_json::{Value, json};

/// Where a message is forwarded to, while it's being chosen.
struct Forward {
    channel: String,
    message: String,
    guild: Option<String>,
    query: TextEdit,
    comment: TextEdit,
    to: Vec<String>,
    sending: usize,
}

#[derive(Default)]
struct StickerPicker {
    query: TextEdit,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct StickerPack {
    #[serde(default)]
    name: String,
    #[serde(default, deserialize_with = "lenient")]
    stickers: Vec<Sticker>,
}

#[derive(Default)]
enum Packs {
    #[default]
    Unasked,
    Loading,
    Loaded(Vec<StickerPack>),
    Failed(String),
}

#[derive(Default)]
pub struct Content {
    forward: Option<Forward>,
    picker: Option<StickerPicker>,
    /// Servers' own stickers.
    stickers: HashMap<String, Vec<Sticker>>,
    packs: Packs,
    lotties: HashMap<String, rune::LottieControl>,
    /// The stickers on screen: the message each is in, and its address.
    moving: HashMap<String, String>,
    /// The system asks for no motion.
    still: std::cell::Cell<bool>,
    /// The message under the pointer, kept only while motion is reduced.
    pub(super) pointed: Option<String>,
    /// Answers ticked but not yet sent, by message.
    ballots: HashMap<String, HashSet<u32>>,
    /// Polls showing results before we voted.
    peeking: HashSet<String>,
}

impl Content {
    pub(super) fn hold_still(&self, still: bool) {
        self.still.set(still);
    }
}

/// What a notice says after its author's name.
fn notice_text(m: &Message) -> String {
    let target = m.mentions.first();
    let name = || target.map_or("someone", User::display);
    let is_self = target.is_some_and(|t| t.id == m.author.id);
    match m.kind {
        1 => tf!("added {name} to the group.", name = name()),
        2 if is_self => tr("left the group.").into(),
        2 => tf!("removed {name} from the group.", name = name()),
        3 => match m.call.as_deref().and_then(|c| c.ended_timestamp.as_deref()) {
            None => tr("started a call.").into(),
            Some(end) => {
                let times = crate::model::epoch_seconds(end)
                    .zip(crate::model::epoch_seconds(&m.timestamp));
                let minutes = times.map_or(0, |(end, start)| (end - start).max(0) / 60);
                match minutes {
                    0 => tr("started a call that lasted less than a minute.").into(),
                    1 => tr("started a call that lasted a minute.").into(),
                    2..60 => tf!("started a call that lasted {minutes} minutes.", minutes = minutes),
                    _ => tf!("started a call that lasted {minutes60} h {minutes602} min.", minutes60 = minutes / 60, minutes602 = minutes % 60),
                }
            }
        },
        4 => tf!("changed the name to {content}.", content = m.content),
        5 => tr("changed the group icon.").into(),
        6 => tr("pinned a message to this channel.").into(),
        7 => {
            const GREETINGS: [&str; 5] = [
                "joined the server.",
                "is here.",
                "just showed up.",
                "just landed.",
                "hopped into the server.",
            ];
            let ms = m.id.parse::<u64>().map_or(0, |id| id >> 22);
            tr(GREETINGS[(ms % GREETINGS.len() as u64) as usize]).into()
        }
        8..=11 => {
            let times = m.content.parse::<u32>().ok().filter(|n| *n > 1);
            let mut t = match times {
                Some(n) => tf!("just boosted the server {n} times!", n = n),
                None => tr("just boosted the server!").into(),
            };
            if m.kind > 8 {
                t.push_str(&tf!(" It reached level {kind8}.", kind8 = m.kind - 8));
            }
            t
        }
        12 => tf!("added {content} to this channel. Its updates will show up here.", content = m.content),
        14 => tr("was told this server no longer qualifies for Server Discovery.").into(),
        15 => tr("was told this server qualifies for Server Discovery again.").into(),
        16 | 17 => tr("was warned that this server is about to leave Server Discovery.").into(),
        18 => tf!("started a thread: {content}", content = m.content),
        22 => tr("was reminded to invite friends to this server.").into(),
        24 => tr("AutoMod flagged a message.").into(),
        25 => tr("subscribed to a server role.").into(),
        27 => tf!("started the stage {content}.", content = m.content),
        28 => tf!("ended the stage {content}.", content = m.content),
        29 => tr("is now a speaker.").into(),
        31 => tf!("changed the stage topic to {content}.", content = m.content),
        36 => tr("turned on security actions.").into(),
        37 => tr("turned off security actions.").into(),
        38 => tr("reported a raid.").into(),
        39 => tr("reported a false alarm.").into(),
        41 => tr("sent a gift.").into(),
        44 => tr("bought something from this server's shop.").into(),
        46 => poll_result(m, poll_of_author),
        _ if !m.content.is_empty() => m.content.clone(),
        kind => tf!("did something runecord doesn't know yet (message type {kind}).", kind = kind),
    }
}

/// That a poll closed, to follow its author's name.
fn poll_of_author(question: Option<&str>) -> String {
    question.map_or_else(|| tr("'s poll has closed.").into(), |q| tf!("'s poll “{q}” has closed.", q = q))
}

/// The same where no name comes before it.
fn poll_alone(question: Option<&str>) -> String {
    question.map_or_else(|| tr("poll has closed.").into(), |q| tf!("poll “{q}” has closed.", q = q))
}

/// How a poll ended, after `start` has said that it did.
fn poll_result(m: &Message, start: fn(Option<&str>) -> String) -> String {
    let field = |name: &str| {
        let mut fields = m.embeds.first().into_iter().flat_map(|e| e.fields.iter());
        fields.find(|f| f.name == name).map(|f| f.value.as_str())
    };
    let mut t = start(field("poll_question_text"));
    if let Some(winner) = field("victor_answer_text") {
        t.push_str(&tf!(" The winner is {winner}", winner = winner));
        match (field("victor_answer_votes"), field("total_votes")) {
            (Some(v), Some(total)) => t.push_str(&tf!(" with {v} of {total} votes.", v = v, total = total)),
            _ => t.push('.'),
        }
    }
    t
}

/// A line for messages without text: notifications, search results and reply previews.
pub(super) fn summary(m: &Message) -> Option<String> {
    if m.kind == 46 {
        return Some(poll_result(m, poll_alone));
    }
    if m.is_notice() {
        return Some(notice_text(m));
    }
    if let Some(poll) = &m.poll {
        return Some(tf!("Poll: {unwrap_or}", unwrap_or = poll.question.text.as_deref().unwrap_or("")));
    }
    if let Some(s) = m.message_snapshots.first() {
        let text = covered_words(&s.message.content, &|_, _| None);
        return Some(tf!("Forwarded: {is_empty}", is_empty = if text.is_empty() { tr("a message") } else { &text }));
    }
    if let Some(words) = people::party::summary(m).filter(|_| m.content.is_empty()) {
        return Some(words);
    }
    m.sticker_items.first().map(|s| tf!("Sticker: {name}", name = s.name))
}

impl Forward {
    fn new(m: &Message, guild: Option<String>) -> Self {
        Self {
            channel: m.channel_id.clone(),
            message: m.id.clone(),
            guild,
            query: TextEdit::default(),
            comment: TextEdit::default(),
            to: Vec::new(),
            sending: 0,
        }
    }
}

fn poll_closed(poll: &Poll) -> bool {
    poll.results.is_finalized
        || poll
            .expiry
            .as_deref()
            .and_then(crate::model::epoch_seconds)
            .is_some_and(|t| t <= crate::clock::seconds())
}

fn time_left(seconds: i64) -> String {
    match seconds {
        ..60 => tr("less than a minute left").into(),
        60..3600 => tf!("{seconds60} min left", seconds60 = seconds / 60),
        3600..86_400 => tf!("{seconds3600} h left", seconds3600 = seconds / 3600),
        _ => tf!("{seconds86_400} d left", seconds86_400 = seconds / 86_400),
    }
}

impl State {
    pub(super) fn content_dispatch(&mut self, kind: &str, data: &Value, _tx: &mut Tx) -> bool {
        let list = |v: &Value| lenient::<_, Vec<Sticker>>(v.clone()).unwrap_or_default();
        match kind {
            "READY" => {
                for g in data["guilds"].as_array().into_iter().flatten() {
                    if let (Some(id), true) = (g["id"].as_str(), g["stickers"].is_array()) {
                        self.content.stickers.insert(id.to_owned(), list(&g["stickers"]));
                    }
                }
                false
            }
            "GUILD_CREATE" | "GUILD_STICKERS_UPDATE" => {
                let id = data["guild_id"].as_str().or_else(|| data["id"].as_str());
                if let (Some(id), true) = (id, data["stickers"].is_array()) {
                    self.content.stickers.insert(id.to_owned(), list(&data["stickers"]));
                }
                self.content.picker.is_some()
            }
            "MESSAGE_POLL_VOTE_ADD" | "MESSAGE_POLL_VOTE_REMOVE" => {
                let (Some(channel), Some(message), Some(user), Some(answer)) = (
                    data["channel_id"].as_str(),
                    data["message_id"].as_str(),
                    data["user_id"].as_str(),
                    data["answer_id"].as_u64(),
                ) else {
                    return false;
                };
                let mine = self.session.me.as_ref().is_some_and(|me| me.id == user);
                self.timeline.messages
                    .update(channel, message, |m| m.poll.as_mut().map(|poll| poll.apply_vote(answer as u32, mine, kind.ends_with("ADD"))).is_some())
                    .unwrap_or(false)
            }
            "MESSAGE_UPDATE" => {
                let (Some(channel), Some(message)) = (data["channel_id"].as_str(), data["id"].as_str()) else {
                    return false;
                };
                self.timeline.messages.update(channel, message, |m| {
                    if !data["poll"].is_null() {
                        m.poll = lenient(data["poll"].clone()).unwrap_or_default();
                    }
                    if !data["call"].is_null() {
                        m.call = lenient(data["call"].clone()).unwrap_or_default();
                    }
                    if data["sticker_items"].is_array() {
                        m.sticker_items = list(&data["sticker_items"]);
                    }
                    if data["message_snapshots"].is_array() {
                        m.message_snapshots = lenient(data["message_snapshots"].clone()).unwrap_or_default();
                    }
                    if data["mentions"].is_array() {
                        m.mentions = lenient(data["mentions"].clone()).unwrap_or_default();
                    }
                }).is_some()
            }
            _ => false,
        }
    }

    pub(super) fn content_tick(&mut self, _tx: &mut Tx) -> bool {
        false
    }

    /// Images a message's stickers and forwards need.
    pub(super) fn content_urls(m: &Message, urls: &mut Vec<String>) {
        urls.extend(m.sticker_items.iter().map(Sticker::url));
        urls.extend(m.application.as_deref().filter(|_| m.activity.is_some()).and_then(|a| a.icon_url()));
        for s in &m.message_snapshots {
            let s = &s.message;
            urls.extend(s.sticker_items.iter().map(Sticker::url));
            urls.extend(s.attachments.iter().filter(|a| a.is_image()).map(|a| a.thumb_url()));
            urls.extend(markdown::inline_emojis(&s.content).iter().filter_map(Emoji::image_url));
            for e in &s.embeds {
                urls.extend(e.image_preview_url());
                urls.extend(e.poster_url().or_else(|| e.thumb_preview_url()));
            }
        }
        for a in m.poll.iter().flat_map(|p| p.answers.iter()) {
            urls.extend(a.poll_media.emoji.as_ref().and_then(Emoji::image_url));
        }
    }

    /// Images the open sticker picker shows.
    pub(super) fn picker_sticker_urls(&self) -> Vec<String> {
        match self.content.picker {
            Some(_) => self.sticker_groups().iter().flat_map(|g| g.1.iter().map(|s| s.url())).collect(),
            None => Vec::new(),
        }
    }

    /// Keeps a downloaded Lottie sticker; false when `url` isn't one.
    pub(super) fn take_lottie(&mut self, url: &str, bytes: Option<&[u8]>) -> bool {
        if !url.ends_with(".json") {
            return false;
        }
        if let Some(animation) = bytes.and_then(|b| rune::LottieAnimation::from_json_slice(b).ok()) {
            let control = rune::LottieControl::new(animation);
            control.set_looping(true);
            self.content.lotties.insert(url.to_owned(), control);
        }
        true
    }

    // Stickers

    /// Moves the stickers on screen on, and asks for the next picture while there are any.
    pub(super) fn play_stickers(&mut self, now: f64, tx: &mut Tx) {
        const STEP: std::time::Duration = std::time::Duration::from_millis(33);
        if !crate::config::get().animate_stickers || self.is_behind() {
            return;
        }
        let still = self.content.still.get();
        let moving = self.content.moving.iter().filter(|(key, _)| !still || self.reaches_sticker(key));
        let urls: HashSet<&String> = moving.map(|(_, url)| url).collect();
        let mut advancing = false;
        for control in urls.into_iter().filter_map(|url| self.content.lotties.get(url)) {
            let step = control.step(now, false, true);
            advancing |= step.advancing || step.changed;
        }
        if advancing {
            tx.wake_after(STEP);
        }
    }

    /// Whether the message of a sticker on screen is pointed at or selected.
    fn reaches_sticker(&self, key: &str) -> bool {
        let messages = [&self.content.pointed, &self.timeline.selected_message];
        let sticker = key.strip_prefix("sticker-").unwrap_or(key);
        messages.into_iter().flatten().any(|m| sticker.strip_prefix(m.as_str()).is_some_and(|rest| rest.starts_with('-')))
    }

    /// The sticker picker from the keyboard: dismissing it goes back to the message box.
    pub fn toggle_sticker_picker(&mut self, tx: &mut Tx) {
        self.toggle_sticker_picker_from(PickerOrigin::Composer, tx);
    }

    /// Opens or closes the sticker picker; dismissing it returns focus to `origin`.
    pub(super) fn toggle_sticker_picker_from(&mut self, origin: PickerOrigin, tx: &mut Tx) {
        if self.content.picker.is_some() {
            self.dismiss_picker(tx);
            return;
        }
        self.begin_picker(origin);
        self.content.picker = Some(StickerPicker::default());
        tx.focus_when_shown("sticker-search", false);
        self.load_sticker_packs();
        if let Some(guild) = self.location.guild.clone().filter(|g| g != DMS && g != FRIENDS)
            && !self.content.stickers.contains_key(&guild)
        {
            self.call(Request::get(format!("/guilds/{guild}/stickers")), move |s, result, _| {
                match result {
                    Ok(v) => {
                        let list = lenient(v).unwrap_or_default();
                        s.content.stickers.insert(guild, list);
                    }
                    Err(e) => s.overlays.notice = Some(tf!("Could not load this server's stickers: {e}", e = e)),
                }
            });
        }
    }

    pub(super) fn sticker_picker_open(&self) -> bool {
        self.content.picker.is_some()
    }

    /// Closes the sticker picker; false when it isn't open.
    pub(super) fn close_sticker_picker(&mut self) -> bool {
        self.content.picker.take().is_some()
    }

    fn load_sticker_packs(&mut self) {
        if matches!(self.content.packs, Packs::Loading | Packs::Loaded(_)) {
            return;
        }
        self.content.packs = Packs::Loading;
        self.call(Request::get("/sticker-packs"), |s, result, _| {
            s.content.packs = match result {
                Ok(v) => Packs::Loaded(lenient(v["sticker_packs"].clone()).unwrap_or_default()),
                Err(e) => Packs::Failed(e),
            };
        });
    }

    /// Why a server's sticker can't be sent here, if it can't.
    fn sticker_blocked(&self, sticker: &Sticker) -> Option<&'static str> {
        let guild = sticker.guild_id.as_deref()?;
        if sticker.available == Some(false) {
            return Some(tr("This server lost the boosts this sticker needs."));
        }
        if self.location.guild.as_deref() == Some(guild) {
            return None;
        }
        let nitro = self.session.me.as_ref().is_some_and(|me| matches!(me.premium_type, 2 | 3));
        if !nitro {
            return Some(tr("Stickers from other servers need Discord Nitro."));
        }
        let channel = self.location.channel.as_deref()?;
        (!self.can(channel, perm::USE_EXTERNAL_STICKERS))
            .then_some(tr("Stickers from other servers aren't allowed in this channel."))
    }

    /// Sticker sections matching the search: this server's, other servers', then packs.
    fn sticker_groups(&self) -> Vec<(String, Vec<&Sticker>)> {
        let query = self
            .content
            .picker
            .as_ref()
            .map_or(String::new(), |p| p.query.text.trim().to_lowercase());
        let here = self.location.guild.as_deref();
        let mut guilds: Vec<&Guild> = self.guilds.list().iter().collect();
        guilds.sort_by_key(|g| Some(g.id.as_str()) != here);
        let own = guilds
            .into_iter()
            .filter_map(|g| Some((g.name.as_str(), self.content.stickers.get(&g.id)?)));
        let packs = match &self.content.packs {
            Packs::Loaded(packs) => packs.as_slice(),
            _ => &[],
        };
        own.chain(packs.iter().map(|p| (p.name.as_str(), &p.stickers)))
            .map(|(name, list)| {
                let found = list
                    .iter()
                    .filter(|s| {
                        s.name.to_lowercase().contains(&query)
                            || s.tags.as_deref().is_some_and(|t| t.to_lowercase().contains(&query))
                    })
                    .collect::<Vec<_>>();
                (name.to_owned(), found)
            })
            .filter(|(_, found)| !found.is_empty())
            .collect()
    }

    /// Enter moves into the grid. Sending requires an explicit choice, even with one result.
    fn focus_first_sticker(&self, tx: &mut Tx) {
        if let Some(sticker) = self
            .sticker_groups()
            .into_iter()
            .flat_map(|g| g.1)
            .find(|s| self.sticker_blocked(s).is_none())
        {
            tx.focus(format!("sticker-{}", sticker.id), true);
        }
    }

    fn send_sticker(&mut self, sticker: &Sticker, tx: &mut Tx) {
        if let Some(why) = self.sticker_blocked(sticker) {
            self.toast(why);
            return;
        }
        self.hide_picker();
        self.send_special(json!({"sticker_ids": [sticker.id]}), tr("Sending the sticker"), tx);
    }

    /// Posts a message made of something other than the draft, as a reply if one is set up. It
    /// appears when the gateway echoes it.
    pub(super) fn send_special(&mut self, mut message: Value, what: &'static str, tx: &mut Tx) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        if let Some(id) = self.composing.take_reply() {
            message["message_reference"] = json!({"message_id": id, "channel_id": channel, "fail_if_not_exists": false});
        }
        self.call_or_notice(what, Request::post(format!("/channels/{channel}/messages"), message));
        self.scroll_to_newest(tx);
        tx.focus("composer", false);
    }

    // Polls

    pub fn create_poll(&mut self, tx: &mut Tx) {
        let durations = [
            ("1", tr("1 hour")),
            ("4", tr("4 hours")),
            ("8", tr("8 hours")),
            ("24", tr("1 day")),
            ("72", tr("3 days")),
            ("168", tr("1 week")),
            ("336", tr("2 weeks")),
        ];
        let dialog = Dialog::new(
            tr("Create a poll"),
            tr("Post poll"),
            vec![
                Field::text("question", tr("Question"), ""),
                Field::area("answers", tr("Answers, one per line"), ""),
                Field::choice("hours", tr("Ends after"), durations, "24"),
                Field::toggle("multi", tr("Allow several answers"), false),
            ],
            |s, v, _| {
                let question = v.text("question");
                let answers: Vec<&str> = v
                    .text("answers")
                    .lines()
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .collect();
                if question.is_empty() || question.chars().count() > 300 {
                    return s.dialog_error(tr("Write a question of up to 300 characters."));
                }
                if !(2..=10).contains(&answers.len()) {
                    return s.dialog_error(tr("Write 2 to 10 answers, each on its own line."));
                }
                if let Some(long) = answers.iter().find(|a| a.chars().count() > 55) {
                    return s.dialog_error(tf!("“{long}” is longer than 55 characters.", long = long));
                }
                let Some(channel) = s.location.channel.clone() else {
                    return s.close_dialog();
                };
                let poll = json!({
                    "question": {"text": question},
                    "answers": answers.iter().map(|a| json!({"poll_media": {"text": a}})).collect::<Vec<_>>(),
                    "duration": v.text("hours").parse::<u32>().unwrap_or(24),
                    "allow_multiselect": v.on("multi"),
                    "layout_type": 1,
                });
                s.submit_call(
                    Request::post(format!("/channels/{channel}/messages"), json!({"poll": poll})),
                    |s, _, tx| s.scroll_to_newest(tx),
                );
            },
        );
        self.open_dialog(dialog, tx);
    }

    fn tick_answer(&mut self, message: &str, answer: u32, multi: bool) {
        let ballot = self.content.ballots.entry(message.to_owned()).or_default();
        if !ballot.remove(&answer) {
            if !multi {
                ballot.clear();
            }
            ballot.insert(answer);
        }
    }

    /// Sends the ticked answers, or takes our vote back.
    fn vote(&mut self, channel: &str, message: &str, answers: Vec<u32>) {
        self.content.ballots.remove(message);
        self.call_or_notice(
            tr("Voting"),
            Request::put(
                format!("/channels/{channel}/polls/{message}/answers/@me"),
                json!({"answer_ids": answers}),
            ),
        );
    }

    // Forwards

    fn open_forward(&mut self, message: &str) {
        let Some(m) = self.current_messages().iter().find(|m| m.id == message) else {
            return;
        };
        let guild = self.channel_guild(&m.channel_id).map(str::to_owned);
        self.content.forward = Some(Forward::new(m, guild));
        self.open_page(tr("Forward to"), forward_page);
    }

    /// Channels and DMs we can post in, most recently visited first, matching the search.
    fn forward_targets(&self, query: &str) -> Vec<(&Channel, String)> {
        let query = query.trim().trim_start_matches(['#', '@']).to_lowercase();
        let dms = self.location.dms.iter().map(|c| (c, tr("Direct message").to_owned()));
        let channels = self.guilds.list().iter().flat_map(|g| {
            self.channels
                .get(&g.id)
                .into_iter()
                .flatten()
                .filter(|c| c.is_textual() && !c.is_forum())
                .flat_map(|c| std::iter::once(c).chain(self.thread_tools.active(&c.id).iter()))
                .map(|c| (c, g.name.clone()))
        });
        let mut found: Vec<_> = dms
            .chain(channels)
            .filter(|(c, _)| c.title().to_lowercase().contains(&query) && self.can(&c.id, perm::SEND_MESSAGES))
            .collect();
        found.sort_by_key(|(c, _)| {
            self.navigation.recents().iter().position(|v| v.channel == c.id).unwrap_or(usize::MAX)
        });
        found.truncate(50);
        found
    }

    fn send_forward(&mut self) {
        let Some(f) = self.content.forward.as_mut().filter(|f| f.sending == 0) else {
            return;
        };
        f.sending = f.to.len();
        let to = f.to.clone();
        let comment = f.comment.text.trim().to_owned();
        let mut reference = json!({"type": 1, "message_id": f.message, "channel_id": f.channel});
        if let Some(guild) = &f.guild {
            reference["guild_id"] = json!(guild);
        }
        let message = f.message.clone();
        for channel in to {
            let path = format!("/channels/{channel}/messages");
            let (comment, message) = (comment.clone(), message.clone());
            self.call(
                Request::post(path.clone(), json!({"content": "", "message_reference": reference})),
                move |s, result, _| {
                    if result.is_ok() && !comment.is_empty() {
                        s.call_or_notice(tr("Sending the comment"), Request::post(path, json!({"content": comment})));
                    }
                    let open = s.content.forward.as_mut().filter(|f| f.message == message);
                    match result {
                        Ok(_) => {
                            if let Some(f) = open {
                                f.sending = f.sending.saturating_sub(1);
                                f.to.retain(|c| *c != channel);
                                if f.to.is_empty() {
                                    s.content.forward = None;
                                    s.close_page();
                                    s.toast(tr("Forwarded"));
                                }
                            }
                        }
                        Err(e) => {
                            if let Some(f) = open {
                                f.sending = f.sending.saturating_sub(1);
                            }
                            let name = channel_label(s, &channel);
                            s.overlays.notice = Some(tf!("Forwarding to {name} failed: {e}", name = name, e = e));
                            s.toast(tf!("Forwarding to {name} failed: {e}", name = name, e = e));
                        }
                    }
                },
            );
        }
    }

    pub(super) fn content_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        // Discord refuses to forward notices, polls and calls.
        if !m.is_notice() && m.poll.is_none() {
            let id = m.id.clone();
            items.push(MenuItem::new(tr("Forward"), move |s, _| s.open_forward(&id)));
        }
        if let Some(poll) = &m.poll {
            let (channel, id) = (m.channel_id.clone(), m.id.clone());
            if self.is_mine(m) && !poll_closed(poll) {
                items.push(MenuItem::new(tr("End poll now"), move |s, _| {
                    s.call_or_notice(
                        tr("Ending the poll"),
                        Request::post(format!("/channels/{channel}/polls/{id}/expire"), json!({})),
                    )
                }));
            }
        }
    }

    pub(super) fn content_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn content_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn content_guild_items(&self, _guild: &str, _items: &mut Vec<MenuItem>) {}
}

/// The one-line form of a notice.
pub(super) fn notice_view(m: &Message, p: &Pal) -> El {
    let author = m.author.clone();
    let glyph = match m.kind {
        1 | 7 => "→",
        2 => "←",
        3 => "☏",
        8..=11 => "◆",
        18 => "↳",
        _ => "•",
    };
    let mut words = notice_text(m);
    let possessive = words.strip_prefix("'s ").map(str::to_owned);
    let name = if possessive.is_some() {
        format!("{}'s", author.display())
    } else {
        author.display().to_owned()
    };
    if let Some(rest) = possessive {
        words = rest;
    }
    let mut line = row()
        .w_full()
        .gap(sc(6.0))
        .center_y()
        .child(if m.kind == 6 {
            rune::icon(&icons::PIN, sc(16.0)).color(p.muted)
        } else {
            text(glyph).font(style(14.0, 600.0)).color(p.muted).w(sc(16.0))
        });
    if m.kind != 24 {
        line = line.child(
            keyed(el())
                .role("button")
                .label(tf!("View {display}'s profile", display = author.display()))
                .radius(sc(3.0))
                .reacts(p.hover)
                .child(text(name).font(style(15.0, 600.0)).color(p.text))
                .on_press(move |s: &mut State, tx: &mut Tx| s.show_profile_at(author.clone(), tx)),
        );
    }
    let mut said = text(words.clone()).font(style(15.0, 400.0)).color(p.muted).shrink().wrap();
    let reference = m.message_reference.clone();
    let go: Option<(&str, Box<dyn Fn(&mut State, &mut Tx)>)> = match (m.kind, reference) {
        (6, Some(r)) => r.message_id.map(|id| {
            let channel = r.channel_id.unwrap_or_else(|| m.channel_id.clone());
            let jump = move |s: &mut State, tx: &mut Tx| s.go_to_message(&channel, &id, tx);
            (tr("Go to the pinned message"), Box::new(jump) as Box<_>)
        }),
        (18, Some(r)) => r.channel_id.map(|id| {
            let open = move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx);
            (tr("Open the thread"), Box::new(open) as Box<_>)
        }),
        _ => None,
    };
    if let Some((label, go)) = go {
        said = keyed(el())
            .key(format!("notice-go-{}", m.id))
            .role("button")
            .label(label)
            .help(label)
            .shrink()
            .radius(sc(3.0))
            .reacts(p.hover)
            .child(text(words).font(style(15.0, 500.0)).color(p.link).wrap())
            .on_press(move |s: &mut State, tx: &mut Tx| go(s, tx));
    }
    line.child(said)
        .child(text(m.clock()).font(style(12.0, 400.0)).color(p.muted))
}

/// `message` is the one the sticker is in; there it moves.
fn sticker_view(s: &State, sticker: &Sticker, message: Option<&str>, size: f32, p: &Pal) -> El {
    let url = sticker.url();
    let frame = el()
        .size(sc(size), sc(size))
        .center()
        .role("img")
        .label(tf!("Sticker: {name}", name = sticker.name));
    if let Some(animation) = s.content.lotties.get(&url) {
        let Some(message) = message else {
            return frame.child(rune::lottie_static(animation.animation(), 0.0, rune::VectorFit::Contain).size(sc(size), sc(size)));
        };
        let key = format!("sticker-{message}-{}", sticker.id);
        return frame.child(rune::lottie(animation).size(sc(size), sc(size))).key(key.clone()).on_visible(move |s: &mut State, on, tx: &mut Tx| {
            if on {
                s.content.moving.insert(key.clone(), url.clone());
                tx.wake_after(std::time::Duration::ZERO);
            } else {
                s.content.moving.remove(&key);
            }
        });
    }
    match s.assets.images.pixels(&url) {
        Some(pixels) => frame.pixels_fit(&pixels, SurfaceFit::Fit),
        None => frame.radius(sc(8.0)).fill(p.hover).padding(sc(6.0)).child(
            text(sticker.name.clone())
                .font(style(12.0, 500.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        ),
    }
}

fn forward_view(s: &State, m: &Message, forwarded: &SnapshotMessage, p: &Pal) -> El {
    let copy = Message {
        // A key of its own: the forward and its source may both be on screen.
        id: format!("{}-forward", m.id),
        channel_id: m.channel_id.clone(),
        content: forwarded.content.clone(),
        attachments: forwarded.attachments.clone(),
        embeds: forwarded.embeds.clone(),
        mentions: forwarded.mentions.clone(),
        sticker_items: forwarded.sticker_items.clone(),
        timestamp: forwarded.timestamp.clone(),
        ..Default::default()
    };
    let mut quote = col()
        .grow(1.0)
        .shrink()
        .gap(sc(4.0))
        .child(text(tr("↪ Forwarded")).font(style(12.0, 600.0)).color(p.muted))
        .child(message_body(s, &copy, p));
    let source = m.message_reference.as_ref().and_then(|r| Some((r.channel_id.clone()?, r.message_id.clone()?)));
    let when = [copy.date_label(), copy.clock()].join(" ");
    quote = quote.child(match source {
        Some((channel, id)) if s.channel(&channel).is_some() => {
            keyed(el())
                .key(format!("forward-source-{}", m.id))
                .role("button")
                .label(tr("Go to the original message"))
                .radius(sc(3.0))
                .reacts(p.hover)
                .child(
                    text(format!("{} · {when} ›", channel_label(s, &channel)))
                        .font(style(12.0, 600.0))
                        .color(p.link),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.go_to(None, &channel, Some(&id), tx))
        }
        _ => text(when).font(style(12.0, 400.0)).color(p.muted),
    });
    row()
        .w_full()
        .gap(sc(10.0))
        .child(el().w(sc(4.0)).h_full().radius(sc(2.0)).fill(p.muted))
        .child(quote)
}

fn poll_view(s: &State, m: &Message, poll: &Poll, p: &Pal) -> El {
    let closed = poll_closed(poll);
    let voted = poll.voted();
    let peeking = s.content.peeking.contains(&m.id);
    let results = closed || voted || peeking;
    let total = poll.total();
    let most = poll.answers.iter().map(|a| poll.votes(a.answer_id).0).max().unwrap_or(0);
    let ballot = s.content.ballots.get(&m.id);
    let mut card = col()
        .w_full()
        .max_w(sc(440.0))
        .gap(sc(8.0))
        .padding(sc(14.0))
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.edge)
        .child(
            text(poll.question.text.clone().unwrap_or_default())
                .font(style(16.0, 600.0))
                .color(p.text)
                .w_full()
                .wrap(),
        )
        .child(
            text(if closed {
                tr("This poll has closed.")
            } else if poll.allow_multiselect {
                tr("Select one or more answers")
            } else {
                tr("Select one answer")
            })
            .font(style(12.0, 400.0))
            .color(p.muted),
        );
    for a in &poll.answers {
        let (count, mine) = poll.votes(a.answer_id);
        let label = a.poll_media.text.clone().unwrap_or_default();
        let ticked = ballot.is_some_and(|b| b.contains(&a.answer_id));
        let percent = if total == 0 { 0 } else { (count * 100 + total / 2) / total };
        let winner = closed && count == most && count > 0;
        let mut line = row()
            .w_full()
            .px(sc(12.0))
            .py(sc(10.0))
            .gap(sc(8.0))
            .center_y();
        if let Some(emoji) = &a.poll_media.emoji {
            line = line.child(match emoji.image_url().and_then(|u| s.assets.images.get(&u)) {
                Some(img) => el().size(sc(20.0), sc(20.0)).pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => text(emoji.label()).font(style(16.0, 500.0)).color(p.text),
            });
        }
        line = line.child(
            text(label.clone())
                .font(style(14.0, if mine || winner { 700.0 } else { 500.0 }))
                .color(p.text)
                .grow(1.0)
                .shrink()
                .wrap(),
        );
        if mine {
            line = line.child(text("✓").font(style(14.0, 700.0)).color(p.link));
        }
        if results {
            line = line.child(
                text(format!("{count} · {percent}%"))
                    .font(style(13.0, 600.0))
                    .color(p.muted),
            );
        } else {
            line = line.child(
                text(if ticked { "●" } else { "○" })
                    .font(style(16.0, 600.0))
                    .color(if ticked { p.link } else { p.muted }),
            );
        }
        let bar = el()
            .pin(Some(0.0), Some(0.0), None, Some(0.0))
            .w_frac(if results { percent as f32 / 100.0 } else { 0.0 })
            .fill(if winner { p.wash(p.green, 0.3) } else { p.wash(p.blurple, if mine { 0.4 } else { 0.2 }) });
        let mut answer = outlined(el(), p)
            .key(format!("poll-{}-{}", m.id, a.answer_id))
            .role(if poll.allow_multiselect { "checkbox" } else { "radio" })
            .checked(if results { mine } else { ticked })
            .description(if winner { tr("Most votes") } else { "" })
            .label(if results { tf!("{label}, {count} votes, {percent}%", label = label, count = count, percent = percent) } else { label })
            .w_full()
            .radius(sc(6.0))
            .fill(p.hover)
            .clip_rounded(sc(6.0))
            .border(1.0, if ticked { p.blurple } else { Color::TRANSPARENT })
            .child(bar)
            .child(line);
        if !results {
            let (id, answer_id, multi) = (m.id.clone(), a.answer_id, poll.allow_multiselect);
            answer = keyed(answer)
                .reacts(p.selected)
                .on_press(move |s: &mut State| s.tick_answer(&id, answer_id, multi));
        }
        card = card.child(answer);
    }
    let left = poll
        .expiry
        .as_deref()
        .and_then(crate::model::epoch_seconds)
        .filter(|_| !closed)
        .map(|t| format!(" · {}", time_left(t - crate::clock::seconds())));
    let total = if total == 1 { tr("1 vote").to_owned() } else { tf!("{n} votes", n = total) };
    let mut foot = row().w_full().flex_wrap().gap(sc(8.0)).center_y().child(
        text(format!("{total}{}", left.unwrap_or_default()))
            .font(style(12.0, 500.0))
            .color(p.muted)
            .grow(1.0),
    );
    if !closed {
        let (channel, id) = (m.channel_id.clone(), m.id.clone());
        if voted {
            foot = foot.child(button(format!("poll-unvote-{id}"), tr("Remove vote"), Tone::Plain, p, move |s, _| {
                s.vote(&channel, &id, Vec::new())
            }));
        } else {
            let peek = id.clone();
            let label = if peeking { tr("Back to voting") } else { tr("Show results") };
            foot = foot.child(button(format!("poll-peek-{id}"), label, Tone::Plain, p, move |s, _| {
                if !s.content.peeking.remove(&peek) {
                    s.content.peeking.insert(peek.clone());
                }
            }));
            if !peeking && ballot.is_some_and(|b| !b.is_empty()) {
                foot = foot.child(button(format!("poll-vote-{id}"), tr("Vote"), Tone::Primary, p, move |s, _| {
                    let mut answers: Vec<u32> = s.content.ballots.get(&id).into_iter().flatten().copied().collect();
                    answers.sort_unstable();
                    s.content.peeking.remove(&id);
                    s.vote(&channel, &id, answers)
                }));
            }
        }
    }
    card.child(foot)
}

/// Forwards, a game invitation, the poll and stickers, under a message's text.
pub(super) fn parts(s: &State, m: &Message, p: &Pal) -> Vec<El> {
    let mut parts = Vec::new();
    parts.extend(m.message_snapshots.iter().map(|f| forward_view(s, m, &f.message, p)));
    parts.extend(people::party::card(s, m, p));
    parts.extend(m.poll.as_deref().map(|poll| poll_view(s, m, poll, p)));
    parts.extend(m.sticker_items.iter().map(|sticker| sticker_view(s, sticker, Some(&m.id), 160.0, p)));
    parts
}

/// The sticker picker above the message box, when open.
pub(super) fn sticker_picker_view(s: &State, p: &Pal) -> Option<El> {
    // Fixed sizes keep the grid bounded and let category jumps land on their headings.
    const COLUMNS: usize = 4;
    const CELL: f32 = 92.0;
    const HEADING: f32 = 20.0;
    const GAP: f32 = 6.0;
    const JUMPS: usize = 10;
    let picker = s.content.picker.as_ref()?;
    let input = text_input(&picker.query, body_style())
        .key("sticker-search")
        .label(tr("Search stickers"))
        .placeholder(tr("Search stickers"), p.muted)
        .color(p.text)
        .w_full()
        .h(sc(34.0))
        .padding(sc(8.0))
        .radius(sc(5.0))
        .fill(p.input)
        .on_edit(|s: &mut State| match &mut s.content.picker {
            Some(picker) => &mut picker.query,
            None => &mut s.overlays.scratch,
        })
        .on_submit(|s: &mut State, tx: &mut Tx| s.focus_first_sticker(tx));
    let groups = s.sticker_groups();
    let mut panel = col()
        .key("sticker-picker")
        .w_full()
        .max_w(sc(COLUMNS as f32 * (CELL + GAP) + 20.0))
        .gap(sc(8.0))
        .padding(sc(10.0))
        .radius(sc(8.0))
        .fill(p.panel)
        .border(1.0, p.edge)
        .child(input);
    if let Packs::Failed(e) = &s.content.packs {
        panel = panel.child(failed("stickers-retry", tf!("Discord's sticker packs are unavailable: {e}", e = e), p, |s, _| s.load_sticker_packs()));
    }
    if groups.is_empty() {
        return Some(match s.content.packs {
            Packs::Failed(_) => panel,
            Packs::Loading => panel.child(ghost_tiles(tr("Loading stickers…"), 3, COLUMNS, CELL, GAP, p)),
            _ => panel.child(text(tr("No stickers found.")).font(style(13.0, 400.0)).color(p.muted).w_full().wrap()),
        });
    }
    // Where each section starts in the scrolled list.
    let mut starts = Vec::with_capacity(groups.len());
    let mut y = 0.0;
    for (_, stickers) in &groups {
        starts.push(y);
        y += HEADING + GAP + stickers.len().div_ceil(COLUMNS) as f32 * (CELL + GAP);
    }
    if picker.query.text.trim().is_empty() && groups.len() > 1 {
        let jumps = groups.iter().zip(&starts).enumerate().map(|(i, ((name, stickers), &at))| {
            el().key(format!("sticker-group-{i}"))
                .role("button")
                .focusable(true)
                .label(name.as_str())
                .help(name.as_str())
                .h(sc(34.0))
                .center()
                .radius(sc(4.0))
                .reacts(p.hover)
                .children(stickers.first().map(|first| sticker_view(s, first, None, 26.0, p)))
                .on_press(move |_: &mut State, tx: &mut Tx| tx.scroll_to_y("sticker-list", sc(at)))
        });
        panel = panel.child(jump_bar("sticker-groups", jumps, JUMPS, 2.0));
    }
    // Cells share the row's width so four fit a narrow window; their height stays fixed so jumps
    // still land on their headings.
    let art = if s.is_narrow() { 60.0 } else { 84.0 };
    let mut list = col()
        .key("sticker-list")
        .directional_focus()
        .w_full()
        .h(sc(y.min(320.0)))
        .gap(sc(GAP))
        .scroll(ScrollSpec::default());
    for (name, stickers) in groups {
        list = list.child(
            text(name.to_uppercase()).font(style(11.0, 700.0)).color(p.muted).h(sc(HEADING)).w_full(),
        );
        for line in stickers.chunks(COLUMNS) {
            let pad = COLUMNS - line.len();
            list = list.child(row().w_full().h(sc(CELL)).gap(sc(GAP)).children(line.iter().map(|sticker| {
                let blocked = s.sticker_blocked(sticker);
                let chosen = (*sticker).clone();
                let opacity = if blocked.is_some() { 0.35 } else { 1.0 };
                el().key(format!("sticker-{}", sticker.id))
                    .role("button")
                    .focusable(blocked.is_none())
                    .label(tf!("Send {name}", name = sticker.name))
                    .help(blocked.map_or_else(|| sticker.name.clone(), str::to_owned))
                    .w(sc(0.0))
                    .grow(1.0)
                    .h(sc(CELL))
                    .center()
                    .radius(sc(6.0))
                    .reacts(p.hover)
                    .group_opacity(opacity, opacity)
                    .child(sticker_view(s, sticker, None, art, p))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.send_sticker(&chosen, tx))
            })).children((0..pad).map(|_| el().w(sc(0.0)).grow(1.0))));
        }
    }
    Some(panel.child(list.slim_bar(p)))
}

fn forward_page(s: &State, p: &Pal) -> El {
    let Some(f) = &s.content.forward else {
        return el();
    };
    let field = |e: El| {
        e.color(p.text)
            .w_full()
            .padding(sc(10.0))
            .radius(sc(4.0))
            .fill(p.input)
    };
    let search = field(text_input(&f.query, body_style()))
        .key("forward-search")
        .label(tr("Search channels and people"))
        .placeholder(tr("Search channels and people"), p.muted)
        .on_edit(|s: &mut State| match &mut s.content.forward {
            Some(f) => &mut f.query,
            None => &mut s.overlays.scratch,
        });
    let comment = field(text_input(&f.comment, body_style()))
        .key("forward-comment")
        .label(tr("Add a message"))
        .placeholder(tr("Add a message (optional)"), p.muted)
        .on_edit(|s: &mut State| match &mut s.content.forward {
            Some(f) => &mut f.comment,
            None => &mut s.overlays.scratch,
        });
    let mut list = arrow_list(col()).role("group").label(tr("Forward to")).w_full().gap(sc(2.0));
    for (c, place) in s.forward_targets(&f.query.text) {
        let on = f.to.contains(&c.id);
        let id = c.id.clone();
        list = list.child(
            row()
                .key(format!("forward-{}", c.id))
                .role("checkbox")
                .label(format!("{}, {place}", channel_label(s, &c.id)))
                .checked(on)
                .focusable(true)
                .w_full()
                .h(sc(38.0))
                .px(sc(10.0))
                .gap(sc(8.0))
                .center_y()
                .radius(sc(4.0))
                .chosen(on, p)
                .child(text(if on { "✓" } else { "" }).font(style(14.0, 700.0)).color(p.link).w(sc(16.0)))
                .child(text(channel_label(s, &c.id)).font(style(15.0, 500.0)).color(p.text).grow(1.0))
                .child(text(place).font(style(12.0, 400.0)).color(p.muted))
                .on_press(move |s: &mut State| {
                    let Some(f) = &mut s.content.forward else { return };
                    match f.to.iter().position(|c| *c == id) {
                        Some(i) => {
                            f.to.remove(i);
                        }
                        None if f.to.len() < 5 => f.to.push(id.clone()),
                        None => s.toast(tr("Forward to at most 5 places at once")),
                    }
                }),
        );
    }
    let label = match (f.sending, f.to.len()) {
        (0, 0) => tr("Pick where to forward").to_owned(),
        (0, 1) => tr("Forward").to_owned(),
        (0, n) => tf!("Forward to {n}", n = n),
        _ => tr("Forwarding…").to_owned(),
    };
    let ready = f.sending == 0 && !f.to.is_empty();
    col()
        .w_full()
        .gap(sc(12.0))
        .child(search)
        .child(row().w_full().gap(sc(8.0)).center_y().child(comment.grow(1.0)).child(
            button("forward-send", &label, if ready { Tone::Primary } else { Tone::Plain }, p, |s, _| s.send_forward())
                .usable(ready),
        ))
        .child(list)
}

pub(super) fn scene_system_messages(s: &mut State) {
    scene_main(s);
    let mut list = s.timeline.messages.take("20");
    let base = list[0].clone();
    list.clear();
    for (i, (kind, content)) in [
        (7, ""),
        (6, ""),
        (9, "2"),
        (18, "Weekend plans"),
        (3, ""),
        (1, ""),
        (4, "The Rune Club"),
        (12, "Rune News #releases"),
        (199, ""),
    ]
    .into_iter()
    .enumerate()
    {
        list.push(Message {
            id: format!("{}", 900 + i),
            kind,
            content: content.into(),
            mentions: vec![demo_user("8", "Cleo")],
            message_reference: Some(crate::model::MessageReference {
                message_id: Some("1".into()),
                channel_id: Some("20".into()),
                ..Default::default()
            }),
            reactions: Vec::new(),
            embeds: Vec::new(),
            attachments: Vec::new(),
            ..base.clone()
        });
    }
    s.timeline.messages.replace("20", list);
}

fn demo_poll() -> Poll {
    serde_json::from_value(json!({
        "question": {"text": "Where should we meet?"},
        "answers": [
            {"answer_id": 1, "poll_media": {"text": "The park", "emoji": {"name": "🌳"}}},
            {"answer_id": 2, "poll_media": {"text": "The café on the corner"}},
            {"answer_id": 3, "poll_media": {"text": "Online"}}],
        "expiry": "2099-01-01T00:00:00+00:00",
        "allow_multiselect": true,
        "results": {"answer_counts": [{"id": 1, "count": 5, "me_voted": true}, {"id": 2, "count": 2}]}
    }))
    .expect("demo poll")
}

pub(super) fn scene_poll(s: &mut State) {
    scene_main(s);
    let mut list = s.timeline.messages.take("20");
    list.truncate(2);
    for m in list.iter_mut() {
        m.content.clear();
        m.embeds.clear();
        m.poll = Some(Box::new(demo_poll()));
    }
    list[1].poll.as_mut().expect("poll").results.answer_counts[0].me_voted = false;
    let id = list[1].id.clone();
    s.timeline.messages.replace("20", list);
    s.tick_answer(&id, 2, true);
}

pub(super) fn scene_forward(s: &mut State) {
    scene_main(s);
    let mut list = s.timeline.messages.take("20");
    let source = list[1].clone();
    list.truncate(3);
    let last = list.last_mut().expect("message");
    last.content.clear();
    last.message_reference = Some(crate::model::MessageReference {
        kind: 1,
        message_id: Some(source.id.clone()),
        channel_id: Some("20".into()),
        guild_id: None,
    });
    last.message_snapshots = vec![crate::model::MessageSnapshot {
        message: SnapshotMessage {
            content: "The **release** is out. Notes are in the usual place.".into(),
            timestamp: source.timestamp,
            ..Default::default()
        },
    }];
    s.timeline.messages.replace("20", list);
}

pub(super) fn scene_forward_to(s: &mut State) {
    scene_main(s);
    let id = s.current_messages()[0].id.clone();
    s.open_forward(&id);
    if let Some(f) = &mut s.content.forward {
        f.to.push("22".into());
    }
}

pub(super) fn scene_sticker_error(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.content.picker = Some(StickerPicker::default());
    s.content.packs = Packs::Failed("HTTP 503".into());
}

pub(super) fn scene_stickers(s: &mut State) {
    scene_main(s);
    let sticker = |id: &str, name: &str| Sticker {
        id: id.into(),
        name: name.into(),
        format_type: 1,
        ..Default::default()
    };
    s.timeline.messages.edit("20", |list| if let Some(m) = list.last_mut() {
        m.attachments.clear();
        m.content.clear();
        m.sticker_items = vec![sticker("1", "Wave")];
    });
    s.content.stickers.insert(
        "100".into(),
        ["Wave", "Party", "Nope", "Coffee", "Ship it"].iter().map(|n| sticker(n, n)).collect(),
    );
    let art = ImageCache::new(Arc::new(|| {})).load(demo_png(160, 160, [88, 101, 242]));
    for n in ["1", "Wave", "Party"] {
        s.assets.images.insert(sticker(n, n).url(), art.clone());
    }
    s.content.packs = Packs::Loaded(Vec::new());
    s.content.picker = Some(StickerPicker::default());
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    fn message(extra: Value) -> Message {
        let mut v = json!({"id": "900", "channel_id": "20", "author": {"id": "9", "username": "bob"}, "timestamp": "2026-12-20T05:59:03+00:00"});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn every_notice_says_something_and_ordinary_kinds_are_not_notices() {
        for kind in [0, 19, 20, 21, 23] {
            assert!(!message(json!({"type": kind})).is_notice());
        }
        for kind in (1..=60).filter(|k| ![19, 20, 21, 23].contains(k)) {
            let m = message(json!({"type": kind}));
            assert!(m.is_notice() && notice_text(&m).len() > 5, "type {kind}");
        }
        let left = message(json!({"type": 2, "mentions": [{"id": "9", "username": "bob"}]}));
        assert_eq!(notice_text(&left), "left the group.");
        let call = message(json!({"type": 3, "call": {"participants": [], "ended_timestamp": "2026-12-20T07:04:03+00:00"}}));
        assert_eq!(notice_text(&call), "started a call that lasted 1 h 5 min.");
        assert!(notice_text(&message(json!({"type": 10, "content": "3"}))).contains("3 times! It reached level 2"));
        let closed = message(json!({"type": 46, "embeds": [{"type": "poll_result", "fields": [
            {"name": "poll_question_text", "value": "Lunch?"}, {"name": "victor_answer_text", "value": "Soup"},
            {"name": "victor_answer_votes", "value": "3"}, {"name": "total_votes", "value": "4"}]}]}));
        let english = summary(&closed).unwrap();
        assert_eq!(english, "poll “Lunch?” has closed. The winner is Soup with 3 of 4 votes.");
        assert!(notice_text(&closed).starts_with("'s poll “Lunch?” has closed. The winner"));
        for l in i18n::LANGUAGES.iter().filter(|l| l.code != "en") {
            let alone = i18n::in_language(l.code, || summary(&closed).unwrap());
            assert!(alone.starts_with(char::is_alphabetic), "{}: {alone}", l.code);
            for left in ["has closed", "The winner", "votes"] {
                assert!(!alone.contains(left), "{}: still English: {alone}", l.code);
            }
        }
    }

    #[test]
    fn the_sticker_grid_fits_a_narrow_window() {
        const WIDTH: f32 = 360.0;
        let mut s = State::default();
        scene_stickers(&mut s);
        let mut rt = rune::Runtime::new(s, view, (WIDTH, 700.0), rune::Env::new(true, 1.0));
        crate::app::tests::settle(&mut rt);
        let elements = rt.elements();
        let rect = |key: &str| elements.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}")).rect;
        let [px, _, pw, _] = rect("sticker-picker");
        assert!(px >= 0.0 && px + pw <= WIDTH, "picker {px} + {pw}");
        for name in ["Wave", "Party", "Nope", "Coffee", "Ship it"] {
            let [x, _, w, h] = rect(&format!("sticker-{name}"));
            assert!(w >= sc(60.0) && x >= px && x + w <= px + pw + 0.5, "{name}: {x} + {w} outside {px} + {pw}");
            assert!((h - sc(92.0)).abs() < 0.5, "{name} keeps its height for the jumps");
        }
    }

    #[test]
    fn malformed_extras_do_not_lose_the_message() {
        let m = message(json!({"content": "hi", "poll": "?", "sticker_items": {"a": 1}, "message_snapshots": [3], "call": []}));
        assert_eq!(m.content, "hi");
        assert!(m.poll.is_none() && m.sticker_items.is_empty() && m.message_snapshots.is_empty());
    }

    #[test]
    fn votes_from_the_gateway_update_counts_and_ours() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let me = s.session.me.clone().unwrap().id;
        let mut m = message(json!({}));
        m.poll = Some(Box::new(demo_poll()));
        s.timeline.messages.edit("20", |l| l.push(m));
        let vote = |user: &str, answer: u32| json!({"channel_id": "20", "message_id": "900", "user_id": user, "answer_id": answer});
        s.content_dispatch("MESSAGE_POLL_VOTE_ADD", &vote("9", 3), &mut tx);
        s.content_dispatch("MESSAGE_POLL_VOTE_REMOVE", &vote(&me, 1), &mut tx);
        let poll = s.timeline.messages.message("20", "900").unwrap().poll.clone().unwrap();
        assert_eq!((poll.votes(3), poll.votes(1)), ((1, false), (4, false)));
        assert!(!poll.voted());
    }

    #[test]
    fn single_choice_replaces_and_voting_sends_the_ballot() {
        let (mut s, mut rx) = testing::state();
        s.tick_answer("900", 1, false);
        s.tick_answer("900", 2, false);
        assert_eq!(s.content.ballots["900"], [2].into());
        s.tick_answer("900", 3, true);
        let mut answers: Vec<u32> = s.content.ballots["900"].iter().copied().collect();
        answers.sort_unstable();
        s.vote("20", "900", answers);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PUT", "/channels/20/polls/900/answers/@me"));
        assert_eq!(r.body, Some(json!({"answer_ids": [2, 3]})));
    }

    #[test]
    fn forwards_go_to_every_target_and_failures_keep_the_page() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let id = s.current_messages()[0].id.clone();
        s.open_forward(&id);
        let f = s.content.forward.as_mut().unwrap();
        f.to = vec!["20".into(), "22".into()];
        f.comment = TextEdit::new("look");
        s.send_forward();
        s.send_forward();
        let (a, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap()["message_reference"], json!({"type": 1, "message_id": id, "channel_id": "20", "guild_id": "100"}));
        let (b, _) = testing::next_call(&mut rx).unwrap();
        assert!(testing::next_call(&mut rx).is_none(), "sent once");
        s.answer_call(a, Ok(Value::Null), &mut tx);
        assert_eq!(testing::next_call(&mut rx).unwrap().1.body, Some(json!({"content": "look"})));
        s.answer_call(b, Err("no access".into()), &mut tx);
        assert_eq!(s.content.forward.as_ref().unwrap().to, ["22"]);
        assert_eq!(s.overlays.pages.len(), 1);
    }

    #[test]
    fn an_animated_sticker_moves_only_on_screen() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let square = json!({"v": "5.12.2", "fr": 60, "ip": 0, "op": 60, "w": 100, "h": 100, "layers": [{"ty": 4, "ip": 0, "op": 60, "st": 0,
            "ks": {"p": {"a": 1, "k": [{"t": 0, "s": [10, 10], "o": {"x": 0, "y": 0}, "i": {"x": 1, "y": 1}}, {"t": 60, "s": [90, 90]}]}, "a": {"a": 0, "k": [0, 0]}, "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}},
            "shapes": [{"ty": "rc", "p": {"a": 0, "k": [0, 0]}, "s": {"a": 0, "k": [20, 20]}, "r": {"a": 0, "k": 0}}, {"ty": "fl", "c": {"a": 0, "k": [1, 1, 1, 1]}, "o": {"a": 0, "k": 100}}]}]});
        assert!(s.take_lottie("https://x/1.json", Some(square.to_string().as_bytes())));
        let frame = |s: &State| s.content.lotties["https://x/1.json"].current_frame();
        s.play_stickers(1.0, &mut tx);
        s.play_stickers(1.5, &mut tx);
        assert_eq!(frame(&s), 0.0);
        s.content.moving.insert("m".into(), "https://x/1.json".into());
        s.play_stickers(2.0, &mut tx);
        s.play_stickers(2.5, &mut tx);
        assert!(frame(&s) > 10.0, "{}", frame(&s));
        let before = frame(&s);
        s.content.still.set(true);
        s.play_stickers(2.7, &mut tx);
        assert_eq!(frame(&s), before);
    }

    #[test]
    fn other_servers_stickers_need_nitro() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let sticker = |guild: &str| Sticker { id: "5".into(), guild_id: Some(guild.into()), ..Default::default() };
        s.send_sticker(&sticker("999"), &mut tx);
        assert!(testing::next_call(&mut rx).is_none() && s.overlays.toast.is_some());
        s.send_sticker(&sticker("100"), &mut tx);
        assert_eq!(testing::next_call(&mut rx).unwrap().1.body.unwrap()["sticker_ids"], json!(["5"]));
        s.session.me.as_mut().unwrap().premium_type = 2;
        assert!(s.sticker_blocked(&sticker("999")).is_none());
    }
}
