//! Gifts: the links in chat, redeeming a code, and the gifts of our own.
//!
//! A gift is always shown, with its terms, before it is claimed. One that needs a payment method
//! is claimed on Discord's own page.

mod view;

pub(super) use view::*;

use super::dialog::{Dialog, Field};
use super::*;
use crate::clock::seconds as now;
use crate::gift;
use crate::i18n::day;
use serde_json::{Value, json};

/// Of each message, as looking codes up is limited and a message can hold dozens.
const MOST_PER_MESSAGE: usize = 3;
/// How many links of our own are looked up for what they give.
const MOST_OWN: usize = 10;
/// How many are looked up at the same time.
const MOST_AT_ONCE: usize = 3;

const INVENTORY_PAGE: &str = "https://discord.com/settings/inventory";

// What a gift's flags say.
const NEEDS_PAYMENT_METHOD: u64 = 1;
const NO_SUBSCRIBERS: u64 = 1 << 1;
const NOT_BY_GIVER: u64 = 1 << 2;

#[derive(Default)]
pub struct Gifts {
    /// Looked up gifts by code; `None` while one loads.
    known: HashMap<String, Option<Result<Gift, Refused>>>,
    /// What we have to give away.
    spare: Option<Result<Vec<Spare>, String>>,
    /// The links we made.
    made: Option<Result<Vec<Gift>, String>>,
    /// Discord's page was opened for this gift, or for our gifts, and we aren't back yet.
    away: Option<Option<String>>,
}

/// Why a gift can't be shown or claimed.
struct Refused {
    why: String,
    /// The code may be fine: asking again could work.
    again: bool,
}

#[derive(Clone)]
pub(super) struct Gift {
    code: String,
    name: Option<String>,
    /// How long it lasts.
    length: Option<String>,
    trial: bool,
    about: Option<String>,
    /// The game or app it is for.
    app: Option<String>,
    from: Option<User>,
    flags: u64,
    uses: u64,
    max_uses: u64,
    redeemed: bool,
    expires: Option<i64>,
    /// Discord said that it never expires.
    lasting: bool,
    /// Discord's or the partner's own terms.
    terms: Vec<String>,
}

/// A gift bought but not given yet, as often as we have it.
struct Spare {
    name: Option<String>,
    length: Option<String>,
    expires: Option<i64>,
    count: usize,
}

/// What we may do with a gift.
enum Standing {
    Claim,
    /// Discord wants a payment method first.
    OnDiscord,
    No(String),
}

fn time(v: &Value) -> Option<i64> {
    v.as_str().and_then(crate::model::epoch_seconds)
}

/// Store texts come alone or with their translations.
fn words(v: &Value) -> Option<String> {
    let text = v.as_str().or_else(|| v["default"].as_str())?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// How long a plan or trial lasts.
fn length(v: &Value) -> Option<String> {
    let n = v["interval_count"].as_u64().filter(|n| *n > 0)?;
    Some(match (v["interval"].as_u64()?, n) {
        (1, 1) => tr("1 month").to_owned(),
        (1, n) => tf!("{n} months", n = n),
        (2, 1) => tr("1 year").to_owned(),
        (2, n) => tf!("{n} years", n = n),
        (3, 1) => tr("1 day").to_owned(),
        (3, n) => tf!("{n} days", n = n),
        _ => return None,
    })
}

fn path(code: &str) -> String {
    format!("/entitlements/gift-codes/{code}?with_application=true&with_subscription_plan=true")
}

fn odd() -> String {
    tr("Discord's answer made no sense.").to_owned()
}

impl Gift {
    fn read(v: &Value) -> Option<Self> {
        let listing = &v["store_listing"];
        let sku = &listing["sku"];
        let (plan, trial, promotion) = (&v["subscription_plan"], &v["subscription_trial"], &v["promotion"]);
        let about = [&listing["summary"], &sku["summary"], &promotion["inbound_body_text"]];
        // The product of a subscription is its own app, which says nothing new.
        let app = words(&sku["application"]["name"]).filter(|_| plan.is_null() && trial.is_null());
        Some(Self {
            code: v["code"].as_str()?.to_owned(),
            name: [&sku["name"], &plan["name"], &promotion["inbound_header_text"]].into_iter().find_map(words),
            length: if trial.is_object() { length(trial) } else { length(plan) },
            trial: trial.is_object(),
            about: about.into_iter().find_map(words),
            app,
            from: serde_json::from_value(v["user"].clone()).ok(),
            flags: v["flags"].as_u64().unwrap_or_default(),
            uses: v["uses"].as_u64().unwrap_or_default(),
            max_uses: v["max_uses"].as_u64().unwrap_or_default(),
            redeemed: v["redeemed"] == true,
            expires: time(&v["expires_at"]),
            lasting: v.get("expires_at").is_some_and(Value::is_null),
            terms: [&sku["legal_notice"], &promotion["outbound_terms_and_conditions"]].into_iter().filter_map(words).collect(),
        })
    }

    fn title(&self) -> &str {
        self.name.as_deref().unwrap_or(tr("Gift"))
    }

    fn expired(&self) -> bool {
        self.expires.is_some_and(|t| t <= now())
    }

    fn used_up(&self) -> bool {
        self.max_uses > 0 && self.uses >= self.max_uses
    }

    /// What it gives and who sent it.
    fn gives(&self) -> Vec<String> {
        let length = self.length.as_ref().map(|l| if self.trial { tf!("Free trial of {length}", length = l) } else { tf!("Lasts {length}", length = l) });
        let app = self.app.as_ref().map(|a| tf!("For {app}", app = a));
        let from = self.from.as_ref().map(|u| tf!("From {name}", name = u.display()));
        [length, app, from].into_iter().flatten().collect()
    }

    /// What to know before claiming it.
    fn conditions(&self) -> Vec<String> {
        let mut all = Vec::new();
        match self.expires {
            Some(t) if self.expired() => all.push(tf!("Expired on {day}", day = day(t))),
            Some(t) => all.push(tf!("Claim it by {day}", day = day(t))),
            None if self.lasting => all.push(tr("Doesn't expire").to_owned()),
            None => {}
        }
        if self.max_uses > 1 {
            all.push(tf!("{left} of {all} left", left = self.max_uses.saturating_sub(self.uses), all = self.max_uses));
        }
        if self.flags & NEEDS_PAYMENT_METHOD != 0 {
            all.push(tr("Needs a payment method on your account").to_owned());
        }
        if self.flags & NO_SUBSCRIBERS != 0 {
            all.push(tr("Only for accounts without a Nitro subscription").to_owned());
        }
        all
    }

    fn standing(&self, me: Option<&User>) -> Standing {
        let own = self.from.as_ref().zip(me).is_some_and(|(from, me)| from.id == me.id);
        if self.redeemed {
            Standing::No(tr("You already claimed this gift.").into())
        } else if self.used_up() {
            Standing::No(tr("This gift was already claimed.").into())
        } else if let Some(t) = self.expires.filter(|_| self.expired()) {
            Standing::No(tf!("This gift expired on {day}.", day = day(t)))
        } else if own && self.flags & NOT_BY_GIVER != 0 {
            Standing::No(tr("You can't claim your own gift.").into())
        } else if self.flags & NO_SUBSCRIBERS != 0 && me.is_some_and(|m| m.premium_type > 0) {
            Standing::No(tr("This gift is only for accounts without a Nitro subscription.").into())
        } else if self.flags & NEEDS_PAYMENT_METHOD != 0 {
            Standing::OnDiscord
        } else {
            Standing::Claim
        }
    }
}

fn read_spare(v: &Value) -> Result<Vec<Spare>, String> {
    let mut all: Vec<Spare> = Vec::new();
    for e in v.as_array().ok_or_else(odd)?.iter().filter(|e| e["deleted"] != true && e["consumed"] != true) {
        let plan = &e["subscription_plan"];
        let new = Spare { name: words(&e["sku"]["name"]).or_else(|| words(&plan["name"])), length: length(plan), expires: time(&e["ends_at"]), count: 1 };
        match all.iter_mut().find(|s| s.name == new.name && s.length == new.length && s.expires == new.expires) {
            Some(same) => same.count += 1,
            None => all.push(new),
        }
    }
    Ok(all)
}

fn read_made(v: &Value) -> Result<Vec<Gift>, String> {
    Ok(v.as_array().ok_or_else(odd)?.iter().filter_map(Gift::read).collect())
}

/// The gift an embed shows. One bought for someone comes in the message's first embed.
fn gift_of<'a>(m: &Message, i: usize, e: &'a Embed) -> Option<&'a str> {
    let shows = e.kind.as_deref() == Some("gift") || (m.kind == 41 && i == 0);
    e.url.as_deref().filter(|_| shows).and_then(gift::parse)
}

/// Codes of the gifts a message shows cards for.
fn codes_in(m: &Message) -> impl Iterator<Item = &str> {
    let mut codes = gift::codes(&m.content);
    for code in m.embeds.iter().enumerate().filter_map(|(i, e)| gift_of(m, i, e)) {
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    codes.into_iter().take(MOST_PER_MESSAGE)
}

/// Which of a message's embeds a card stands in for.
pub(super) fn embedded(m: &Message) -> Vec<usize> {
    let shown = |code: &str| codes_in(m).any(|c| c == code);
    m.embeds.iter().enumerate().filter(|(i, e)| gift_of(m, *i, e).is_some_and(shown)).map(|(i, _)| i).collect()
}

/// Puts a refusal in the user's words.
fn refused(e: Failure) -> Refused {
    let why = match e.code {
        Some(10038 | 420_007) => tr("This gift code doesn't work. It may be mistyped, taken back or expired."),
        Some(50050 | 420_004) => tr("This gift was already claimed."),
        Some(50051 | 50092) => tr("You already have what this gift gives."),
        Some(50054 | 100_168) => tr("You can't claim your own gift."),
        Some(50070) => tr("Discord wants a payment method on your account for this gift. Claim it on Discord's page."),
        Some(50071) => tr("This gift only starts a new subscription, and you already have one."),
        Some(50193) => tr("The promotion this gift is from has ended."),
        Some(50194) => tr("This gift is for someone else."),
        Some(50283) => tr("Discord gives this one only in its own app or on its page."),
        Some(100_021 | 100_022) => tr("Your subscription is billed by an app store, so this gift can't be added to it."),
        Some(100_023) => tr("This gift doesn't fit the subscription you have."),
        Some(100_024 | 100_025) => tr("Your subscription has an unpaid invoice. Pay it on Discord's page, then claim the gift."),
        Some(40002) => tr("Confirm your email address or phone number with Discord first."),
        // Without a reason of Discord's own the code may be fine.
        _ => {
            let why = if e.status == Some(429) {
                tr("Discord wants you to wait before trying another code.").to_owned()
            } else if e.captcha {
                tr("Discord wants to see a captcha first. Claim the gift on its page.").to_owned()
            } else {
                tf!("Discord didn't answer as expected: {e}", e = e.why)
            };
            return Refused { why, again: true };
        }
    };
    Refused { why: why.to_owned(), again: false }
}

impl State {
    /// The gifts on screen: those in chat, and links of ours the list gives no name for.
    fn wanted_gifts(&self) -> Vec<String> {
        let open = self.settings_page() == Some(SettingsPage::Gifts);
        let made = self.gifts.made.iter().filter(|_| open).flatten().flatten().filter(|g| g.name.is_none());
        self.visible_history().flat_map(codes_in).map(str::to_owned).chain(made.take(MOST_OWN).map(|g| g.code.clone())).collect()
    }

    /// Looks up the gifts on screen, once each and a few at a time.
    pub(super) fn request_gifts(&mut self) {
        let wanted = self.wanted_gifts();
        let known = &mut self.gifts.known;
        // One that failed for the moment is tried again when it is next on screen.
        known.retain(|code, gift| !matches!(gift, Some(Err(e)) if e.again) || wanted.contains(code));
        let mut under_way = known.values().filter(|g| g.is_none()).count();
        for code in wanted {
            if under_way >= MOST_AT_ONCE {
                break;
            }
            if !self.gifts.known.contains_key(&code) {
                self.look_up_gift(code);
                under_way += 1;
            }
        }
    }

    fn look_up_gift(&mut self, code: String) {
        self.gifts.known.insert(code.clone(), None);
        self.call_typed(Request::get(path(&code)), move |s, result, _| {
            let gift = match result {
                Ok(v) => Gift::read(&v).ok_or_else(|| Refused { why: odd(), again: true }),
                Err(e) => Err(refused(e)),
            };
            s.gifts.known.insert(code, Some(gift));
            s.request_gifts();
        });
    }

    /// Shows the gift a link leads to.
    pub(super) fn open_gift(&mut self, code: &str) {
        let channel = self.location.channel.clone();
        self.call_typed(Request::get(path(code)), move |s, result, tx| match result {
            Ok(v) => s.show_answer(&v, channel, tx),
            Err(e) => s.overlays.notice = Some(refused(e).why),
        });
    }

    pub(super) fn ask_gift_code(&mut self, tx: &mut Tx) {
        let fields = vec![
            Field::note(tr("You see what the gift is before you claim it.")),
            Field::text("code", tr("Gift code or link"), ""),
        ];
        self.open_dialog(Dialog::new(tr("Redeem a code"), tr("Continue"), fields, |s, v, _| {
            let Some(code) = gift::typed(v.text("code")) else {
                return s.dialog_error(tr("Enter a code, or a link like discord.gift/example."));
            };
            s.submit_call_explained(Request::get(path(code)), |_, e| refused(e).why, |s, v, tx| s.show_answer(&v, None, tx));
        }), tx);
    }

    fn show_answer(&mut self, v: &Value, channel: Option<String>, tx: &mut Tx) {
        match Gift::read(v) {
            Some(gift) => {
                self.gifts.known.insert(gift.code.clone(), Some(Ok(gift.clone())));
                self.show_gift(gift, channel, tx);
            }
            None => self.overlays.notice = Some(odd()),
        }
    }

    /// What a gift is and its terms, with what can be done about it. `channel` is where it was sent.
    fn show_gift(&mut self, gift: Gift, channel: Option<String>, tx: &mut Tx) {
        let standing = gift.standing(self.session.me.as_ref());
        let title = gift.title().to_owned();
        let lines = gift.about.iter().cloned().chain(gift.gives()).chain(gift.conditions()).chain(gift.terms.iter().cloned());
        let mut fields: Vec<Field> = lines.map(Field::note).collect();
        let code = gift.code;
        let dialog = match standing {
            Standing::Claim => Dialog::new(tf!("Claim {name}?", name = title), tr("Claim"), fields, move |s, _, _| s.claim_gift(&code, channel.clone())),
            Standing::OnDiscord => {
                fields.push(Field::note(tr("You claim this one on Discord's page, in your browser.")));
                Dialog::new(title, tr("Open Discord"), fields, move |s, _, tx| {
                    s.close_dialog();
                    s.open_gift_page(&format!("https://discord.gift/{code}"), Some(code.clone()), tx);
                })
            }
            Standing::No(why) => {
                fields.push(Field::note(why));
                Dialog::new(title, tr("Enter another code"), fields, |s, _, tx| s.ask_gift_code(tx))
            }
        };
        self.open_dialog(dialog, tx);
    }

    fn claim_gift(&mut self, code: &str, channel: Option<String>) {
        let request = Request::post(format!("/entitlements/gift-codes/{code}/redeem"), json!({"channel_id": channel}));
        let (tried, code) = (code.to_owned(), code.to_owned());
        let explain = move |s: &mut State, e: Failure| {
            let why = refused(e).why;
            // Someone may have been faster; its card should say so.
            s.look_up_gift(tried);
            why
        };
        self.submit_call_explained(request, explain, move |s, _, _| {
            s.toast(tr("Gift claimed"));
            s.look_up_gift(code);
            s.reload_open_gifts();
        });
    }

    /// Opens one of Discord's pages.
    fn open_gift_page(&mut self, url: &str, gift: Option<String>, tx: &mut Tx) {
        if self.open_web(url, tx) {
            self.gifts.away = Some(gift);
        }
    }

    /// The window has the focus again, maybe after a visit to one of Discord's pages.
    pub(super) fn back_from_gift_page(&mut self) {
        // Once for each visit; what happens later comes as an event.
        let Some(away) = self.gifts.away.take() else { return };
        if let Some(code) = away {
            self.look_up_gift(code);
        }
        self.reload_open_gifts();
    }

    fn reload_open_gifts(&mut self) {
        if self.settings_page() == Some(SettingsPage::Gifts) {
            self.load_gifts();
        }
    }

    /// Someone claimed a gift sent in a channel of ours, or our gifts changed.
    pub(super) fn gifts_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        match kind {
            "GIFT_CODE_UPDATE" => {
                let known = data["code"].as_str().and_then(|c| self.gifts.known.get_mut(c));
                let Some(Some(Ok(gift))) = known else { return false };
                gift.uses = data["uses"].as_u64().unwrap_or(gift.uses);
                gift.redeemed = data["redeemed"].as_bool().unwrap_or(gift.redeemed);
                true
            }
            "GIFT_CODE_CREATE" | "ENTITLEMENT_CREATE" | "ENTITLEMENT_UPDATE" | "ENTITLEMENT_DELETE" => {
                self.reload_open_gifts();
                false
            }
            _ => false,
        }
    }

    pub(super) fn load_gifts(&mut self) {
        // A new try shows that it is under way.
        self.gifts.spare.take_if(|r| r.is_err());
        self.gifts.made.take_if(|r| r.is_err());
        self.call(Request::get("/users/@me/entitlements/gifts"), |s, result, _| s.gifts.spare = Some(result.and_then(|v| read_spare(&v))));
        self.call(Request::get("/users/@me/entitlements/gift-codes"), |s, result, _| {
            s.gifts.made = Some(result.and_then(|v| read_made(&v)));
            // The list says what each gives by number only.
            s.request_gifts();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use crate::app::tests::settle;
    use super::view::demo_gift;
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    const REDEEM: &str = "/entitlements/gift-codes/SECRET1/redeem";

    fn refuse(s: &mut State, id: u64, code: Option<u64>, error: &str, tx: &mut Tx) {
        s.apply(Event::Called { id, result: Err(Failure { why: error.into(), code, ..Default::default() }) }, tx);
    }

    fn error(s: &State) -> Option<&str> {
        s.overlays.dialog.as_ref()?.error.as_deref()
    }

    fn type_code(s: &mut State, typed: &str, tx: &mut Tx) {
        s.ask_gift_code(tx);
        s.overlays.dialog.as_mut().unwrap().fields[1] = Field::text("code", "", typed);
        s.submit_dialog(tx);
    }

    fn asked(rx: &mut UnboundedReceiver<Cmd>) -> (u64, Request) {
        testing::next_call(rx).expect("a request")
    }

    fn texts(s: State, size: (f32, f32)) -> Vec<String> {
        let mut rt = rune::Runtime::new(s, crate::app::view, size, rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    #[test]
    fn a_typed_code_is_shown_before_it_is_claimed() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        type_code(&mut s, "two words", &mut tx);
        assert!(error(&s).is_some() && testing::next_call(&mut rx).is_none());
        type_code(&mut s, " https://discord.gift/SECRET1 ", &mut tx);
        let (id, r) = asked(&mut rx);
        assert_eq!((r.method, r.path), ("GET", path("SECRET1")));
        s.answer_call(id, Ok(demo_gift(json!({"code": "SECRET1"}))), &mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "nothing is claimed yet");
        let notes: Vec<&str> = s.overlays.dialog.as_ref().unwrap().fields.iter().map(|f| f.label.as_str()).collect();
        assert!(notes.contains(&"Lasts 1 month") && notes.contains(&"From Bob") && notes.iter().any(|n| n.starts_with("Claim it by ")), "{notes:?}");

        s.submit_dialog(&mut tx);
        let (id, r) = asked(&mut rx);
        assert_eq!((r.method, r.path.as_str(), r.body), ("POST", REDEEM, Some(json!({"channel_id": null}))));
        s.answer_call(id, Ok(json!({"id": "1"})), &mut tx);
        assert!(s.overlays.dialog.is_none() && s.overlays.toast.is_some());
    }

    #[test]
    fn refusals_are_put_in_plain_words_without_the_code() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        type_code(&mut s, "SECRET1", &mut tx);
        let (id, _) = asked(&mut rx);
        refuse(&mut s, id, Some(10038), "HTTP 404: Unknown Gift Code", &mut tx);
        assert!(error(&s).unwrap().starts_with("This gift code doesn't work."));
        s.submit_dialog(&mut tx);
        let (id, _) = asked(&mut rx);
        s.answer_call(id, Ok(demo_gift(json!({"code": "SECRET1"}))), &mut tx);
        for (code, words) in [(50050, "already claimed"), (50051, "already have"), (50054, "own gift"), (50070, "payment method"), (100_024, "unpaid invoice")] {
            s.submit_dialog(&mut tx);
            let (id, r) = asked(&mut rx);
            assert_eq!(r.path, REDEEM);
            refuse(&mut s, id, Some(code), "no", &mut tx);
            let shown = error(&s).unwrap();
            assert!(shown.contains(words) && !shown.contains("SECRET1"), "{code}: {shown}");
            // The card in chat is brought up to date too.
            assert_eq!(asked(&mut rx).1.path, path("SECRET1"));
        }
        // A reason isn't carried over to the next refusal.
        s.submit_dialog(&mut tx);
        let (id, _) = asked(&mut rx);
        s.answer_call(id, Err("HTTP 503: busy".into()), &mut tx);
        assert!(error(&s).unwrap().contains("HTTP 503: busy"));
    }

    #[test]
    fn a_captcha_or_a_wait_is_known_by_its_kind_not_its_words() {
        let why = |e: Failure| refused(e).why;
        assert!(why(Failure { why: "Nein".into(), captcha: true, ..Default::default() }).contains("captcha first"));
        assert!(why(Failure { why: "Nein".into(), status: Some(429), ..Default::default() }).contains("wait before"));
        let worded = why(Failure { why: "HTTP 429: captcha".into(), ..Default::default() });
        assert_eq!(worded, "Discord didn't answer as expected: HTTP 429: captcha");
    }

    #[test]
    fn only_gifts_that_can_be_claimed_offer_it() {
        let me = User { id: "1".into(), premium_type: 2, ..Default::default() };
        let standing = |change: Value| Gift::read(&demo_gift(change)).unwrap().standing(Some(&me));
        assert!(matches!(standing(json!({})), Standing::Claim));
        assert!(matches!(standing(json!({"expires_at": null, "max_uses": 5, "uses": 4})), Standing::Claim));
        assert!(matches!(standing(json!({"flags": NEEDS_PAYMENT_METHOD})), Standing::OnDiscord));
        for change in [
            json!({"uses": 1}),
            json!({"redeemed": true, "max_uses": 5}),
            json!({"expires_at": "2020-01-01T00:00:00+00:00"}),
            json!({"flags": NO_SUBSCRIBERS}),
            json!({"flags": NOT_BY_GIVER, "user": {"id": "1", "username": "ann"}}),
        ] {
            assert!(matches!(standing(change.clone()), Standing::No(_)), "{change}");
        }
    }

    #[test]
    fn a_gift_in_chat_shows_a_card_until_someone_claims_it() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.timeline.messages.edit("20", |l| {
            l.truncate(1);
            l[0].content = "https://discord.gift/SECRET1".into();
        });
        s.request_gifts();
        assert!(testing::next_call(&mut rx).is_none(), "the message is off screen");
        let message = s.timeline.messages["20"][0].id.clone();
        s.timeline.visible_messages.insert(message.clone());
        s.request_gifts();
        s.request_gifts();
        let (id, _) = asked(&mut rx);
        assert!(testing::next_call(&mut rx).is_none(), "each gift is looked up once");
        s.answer_call(id, Ok(demo_gift(json!({"code": "SECRET1"}))), &mut tx);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 900.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt.click(&format!("gift-accept-{message}-0"));
        assert!(rt.state.overlays.dialog.is_some());
        rt.update(|s, tx| {
            s.close_dialog();
            s.apply_dispatch("GIFT_CODE_UPDATE", &json!({"code": "SECRET1", "uses": 1}), tx);
        });
        settle(&mut rt);
        let all = rt.elements();
        assert!(!all.iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("gift-accept-"))));
        assert!(all.iter().any(|e| e.text.as_deref() == Some("This gift was already claimed.")));
        assert!(!all.iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("gift-") && k.contains("SECRET1"))));
    }

    #[test]
    fn a_gift_embed_is_left_out_only_where_a_card_stands_in_for_it() {
        let gift = |code: &str| json!({"type": "gift", "title": "A gift", "url": format!("https://discord.gift/{code}")});
        let message = |kind: u8, embeds: Value| Message { kind, embeds: serde_json::from_value(embeds).unwrap(), ..Default::default() };
        let m = message(0, json!([{"type": "rich", "title": "Hi", "url": "https://discord.gift/OTHER"}, gift("A1"), {"type": "gift", "title": "No link"}]));
        assert_eq!((codes_in(&m).collect::<Vec<_>>(), embedded(&m)), (vec!["A1"], vec![1]));
        let m = message(0, json!([gift("A1"), gift("A2"), gift("A3"), gift("A4")]));
        assert_eq!((codes_in(&m).count(), embedded(&m)), (3, vec![0, 1, 2]), "one without a card stays");
        let m = message(41, json!([{"type": "rich", "title": "For you", "url": "https://discord.gift/A1"}]));
        assert_eq!((codes_in(&m).collect::<Vec<_>>(), embedded(&m)), (vec!["A1"], vec![0]));
    }

    #[test]
    fn gifts_are_looked_up_a_few_at_a_time_and_a_passing_failure_is_forgotten() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let ids = s.timeline.messages.edit("20", |l| {
            l.truncate(2);
            l[0].content = "discord.gift/A1 discord.gift/A2 discord.gift/A3".into();
            l[1].content = "discord.gift/A1 discord.gift/A4".into();
            l.iter().map(|m| m.id.clone()).collect::<HashSet<_>>()
        });
        s.timeline.visible_messages = ids.unwrap();
        s.request_gifts();
        let first: Vec<_> = std::iter::from_fn(|| testing::next_call(&mut rx)).collect();
        assert_eq!(first.len(), MOST_AT_ONCE);
        refuse(&mut s, first[0].0, None, "HTTP 503: busy", &mut tx);
        let (next, r) = asked(&mut rx);
        assert!(first.iter().all(|c| c.1.path != r.path), "the one still waiting follows");
        refuse(&mut s, next, Some(10038), "HTTP 404: Unknown Gift Code", &mut tx);
        for (id, _) in &first[1..] {
            s.answer_call(*id, Ok(demo_gift(json!({}))), &mut tx);
        }
        s.request_gifts();
        assert!(testing::next_call(&mut rx).is_none(), "nothing is asked again while it stays on screen");
        let ids = std::mem::take(&mut s.timeline.visible_messages);
        s.request_gifts();
        s.timeline.visible_messages = ids;
        s.request_gifts();
        assert_eq!(asked(&mut rx).1.path, first[0].1.path);
        assert!(testing::next_call(&mut rx).is_none(), "a definite refusal is kept");
    }

    #[test]
    fn an_update_says_whether_we_claimed_it_when_discord_tells() {
        let mut s = State::default();
        let mut tx = Tx::default();
        s.gifts.known.insert("SECRET1".into(), Gift::read(&demo_gift(json!({"code": "SECRET1", "max_uses": 5}))).map(Ok));
        let now = |s: &State| s.gifts.known["SECRET1"].as_ref().and_then(|g| g.as_ref().ok()).map(|g| (g.uses, g.redeemed));
        s.apply_dispatch("GIFT_CODE_UPDATE", &json!({"code": "SECRET1", "uses": 1}), &mut tx);
        assert_eq!(now(&s), Some((1, false)));
        s.apply_dispatch("GIFT_CODE_UPDATE", &json!({"code": "SECRET1", "uses": 2, "redeemed": true}), &mut tx);
        assert_eq!(now(&s), Some((2, true)));
    }

    #[test]
    fn a_gift_that_needs_a_payment_method_opens_discord_and_is_checked_on_return() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.show_answer(&demo_gift(json!({"code": "SECRET1", "flags": NEEDS_PAYMENT_METHOD})), None, &mut tx);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt.click("dialog-submit");
        assert_eq!(rt.take_url_requests(), ["https://discord.gift/SECRET1"]);
        while let Some((_, r)) = testing::next_call(&mut rx) {
            assert!(!r.path.contains("redeem"));
        }
        rt.update(|s, _| s.window_focus(true));
        assert_eq!(asked(&mut rx).1.path, path("SECRET1"));
        rt.update(|s, _| s.window_focus(false));
        rt.update(|s, _| s.window_focus(true));
        while let Some((_, r)) = testing::next_call(&mut rx) {
            assert!(!r.path.contains("gift-codes"), "one visit is checked once");
        }
    }

    #[test]
    fn the_inventory_counts_gifts_and_offers_only_links_that_still_work() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_settings_page(SettingsPage::Gifts);
        let (spare, r) = asked(&mut rx);
        assert_eq!(r.path, "/users/@me/entitlements/gifts");
        let (made, r) = asked(&mut rx);
        assert_eq!(r.path, "/users/@me/entitlements/gift-codes");
        let nitro = json!({"sku": {"name": "Nitro"}, "subscription_plan": {"interval": 1, "interval_count": 1}});
        s.answer_call(spare, Ok(json!([nitro, nitro, {"sku": {"name": "Old"}, "consumed": true}])), &mut tx);
        s.answer_call(made, Ok(json!([{"code": "SECRET1", "uses": 0, "max_uses": 1}, demo_gift(json!({"code": "SECRET2", "uses": 1}))])), &mut tx);
        let (id, r) = asked(&mut rx);
        assert_eq!(r.path, path("SECRET1"), "a link without a name is looked up");
        s.answer_call(id, Ok(demo_gift(json!({"code": "SECRET1"}))), &mut tx);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 900.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        let all = rt.elements();
        let has = |key: &str| all.iter().any(|e| e.key.as_deref() == Some(key));
        assert!(has("gift-copy-0") && !has("gift-copy-1"));
        assert!(all.iter().any(|e| e.text.as_deref() == Some("2 × Nitro")));
        assert!(!all.iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("SECRET") || t == "Old")));
    }

    #[test]
    fn codes_stay_out_of_debug_output_notifications_and_names() {
        let request = Request::post(REDEEM, json!({"channel_id": "SECRET1"}));
        assert!(!format!("{request:?}").contains("SECRET1") && format!("{request:?}").contains("/entitlements/gift-codes/"));
        let message = Message { content: "here: https://discord.gift/SECRET1".into(), ..Default::default() };
        let s = State::default();
        for words in [notification_preview(&s, &message), search::card::shown_text(&s, &message), plain_text(&s, &message)] {
            assert_eq!(words, "here: https://discord.gift/…");
        }
        let mut s = State::default();
        view::scene_cards(&mut s);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 900.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        let named: Vec<String> = rt.elements().into_iter().filter(|e| e.role == "article" || e.key.as_deref().is_some_and(|k| k.starts_with("gift-"))).filter_map(|e| e.label).collect();
        assert!(named.len() > 6 && named.iter().all(|name| !name.contains("DEMO")), "{named:?}");
    }

    #[test]
    fn cards_stay_inside_a_small_window() {
        let mut s = State::default();
        view::scene_cards(&mut s);
        let mut rt = rune::Runtime::new(s, crate::app::view, (640.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        let cards: Vec<_> = rt.elements().into_iter().filter(|e| e.path.contains("gift-") && e.rect[2] > 0.0).collect();
        assert!(!cards.is_empty());
        for e in cards {
            assert!(e.rect[0] >= -0.5 && e.rect[0] + e.rect[2] <= 640.5, "{} {:?}", e.path, e.rect);
        }
        let mut s = State::default();
        view::scene_gifts_error(&mut s);
        assert!(texts(s, (360.0, 700.0)).iter().any(|t| t.contains("HTTP 503")));
    }
}
