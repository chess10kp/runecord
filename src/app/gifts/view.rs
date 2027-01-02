//! The gift inventory in the settings, and the cards gift links get in chat.

use super::*;
use crate::app::dialog::{Tone, button};
use crate::app::settings::screen::{card, para, strong};

/// Cards for the gifts in a message. Their keys count them, as the codes are secret.
pub(in crate::app) fn cards(s: &State, m: &Message, p: &Pal) -> Vec<El> {
    codes_in(m)
        .enumerate()
        .map(|(n, code)| (n, code, s.gifts.known.get(code).and_then(Option::as_ref)))
        .map(|(n, code, state)| {
            let title = match state {
                Some(Ok(gift)) => gift.title(),
                _ => tr("Gift"),
            };
            let card = card(p).key(format!("gift-{}-{n}", m.id)).role("group").label(title.to_owned()).max_w(sc(420.0)).padding(sc(12.0)).gap(sc(8.0));
            let code = code.to_owned();
            match state {
                None => card.child(ghost_section(tr("Loading gift…"), p)),
                Some(Err(e)) if e.again => card.child(failed(format!("gift-again-{}-{n}", m.id), e.why.clone(), p, move |s, _| s.look_up_gift(code.clone()))),
                Some(Err(e)) => card.child(para(e.why.clone(), p)),
                Some(Ok(gift)) => {
                    let about: Vec<String> = gift.gives().into_iter().chain(gift.conditions()).collect();
                    let card = card.child(strong(title, p).w_full().wrap()).children((!about.is_empty()).then(|| para(about.join(" · "), p)));
                    let label = match gift.standing(s.session.me.as_ref()) {
                        Standing::No(why) => return card.child(para(why, p)),
                        Standing::Claim => tr("Accept"),
                        Standing::OnDiscord => tr("Details"),
                    };
                    let (gift, said) = (gift.clone(), format!("{label}: {title}"));
                    let open = button(format!("gift-accept-{}-{n}", m.id), label, Tone::Primary, p, move |s, tx| {
                        let channel = s.location.channel.clone();
                        s.show_gift(gift.clone(), channel, tx)
                    });
                    card.child(row().child(open.label(said)))
                }
            }
        })
        .collect()
}

fn line(key: String, name: &str, about: Vec<String>, p: &Pal, action: Option<El>) -> El {
    row()
        .key(key)
        .role("group")
        .label(name.to_owned())
        .w_full()
        .flex_wrap()
        .px(sc(12.0))
        .py(sc(10.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(6.0))
        .fill(p.side)
        .child(
            col()
                .grow(1.0)
                .flex_basis(sc(180.0))
                .min_w(0.0)
                .gap(sc(2.0))
                .child(text(name.to_owned()).font(style(15.0, 600.0)).color(p.text).w_full().wrap())
                .children((!about.is_empty()).then(|| para(about.join(" · "), p))),
        )
        .children(action)
}

fn spare_line(n: usize, v: &Spare, p: &Pal) -> El {
    let name = v.name.as_deref().unwrap_or(tr("Gift"));
    let name = if v.count > 1 { format!("{} × {name}", v.count) } else { name.to_owned() };
    let length = v.length.as_ref().map(|l| tf!("Lasts {length}", length = l));
    let expires = v.expires.map(|t| tf!("Valid until {day}", day = day(t)));
    line(format!("gift-spare-{n}"), &name, length.into_iter().chain(expires).collect(), p, None)
}

fn made_line(s: &State, n: usize, made: &Gift, p: &Pal) -> El {
    // Its own look-up knows what it gives; the list knows best whether it was claimed.
    let known = match s.gifts.known.get(&made.code) {
        Some(Some(Ok(g))) => g,
        _ => made,
    };
    let length = known.length.as_ref().map(|l| tf!("Lasts {length}", length = l));
    let open = !made.used_up() && !made.expired();
    let state = if made.used_up() {
        tr("Claimed").to_owned()
    } else {
        match made.expires {
            Some(t) if made.expired() => tf!("Expired on {day}", day = day(t)),
            Some(t) => tf!("Not claimed yet, works until {day}", day = day(t)),
            None => tr("Not claimed yet").to_owned(),
        }
    };
    let code = made.code.clone();
    let copy = open.then(|| {
        button(format!("gift-copy-{n}"), tr("Copy link"), Tone::Plain, p, move |s, tx| {
            tx.copy(format!("https://discord.gift/{code}"));
            s.toast(tr("Gift link copied. Whoever has it can claim the gift."));
        })
        .label(format!("{}: {}", tr("Copy link"), known.title()))
    });
    line(format!("gift-made-{n}"), known.title(), length.into_iter().chain([state]).collect(), p, copy)
}

pub(in crate::app) fn page(s: &State, p: &Pal) -> El {
    let out = col()
        .w_full()
        .gap(sc(24.0))
        .child(
            col()
                .w_full()
                .gap(sc(12.0))
                .child(para(tr("Redeem a code someone gave you, or see the gifts you can give."), p))
                .child(row().child(button("gift-redeem", tr("Redeem a code"), Tone::Primary, p, |s, tx| s.ask_gift_code(tx)))),
        );
    let (spare, made) = match (&s.gifts.spare, &s.gifts.made) {
        (Some(Ok(spare)), Some(Ok(made))) => (spare, made),
        // One of them failing says enough, and trying again fetches both.
        (Some(Err(e)), _) | (_, Some(Err(e))) => {
            return out.child(failed("settings-retry", tf!("Could not load your gifts: {e}", e = e), p, |s, _| s.load_gifts()));
        }
        _ => return out.child(ghost_cards(tr("Loading…"), p)),
    };
    let part = |name: &str| col().w_full().gap(sc(8.0)).child(strong(name, p));
    let gifts = part(tr("Gifts to give"));
    let gifts = if spare.is_empty() {
        gifts.child(para(tr("You have no gifts to give."), p))
    } else {
        gifts
            .children(spare.iter().enumerate().map(|(n, v)| spare_line(n, v, p)))
            .child(row().child(button("gift-send", tr("Give them on Discord"), Tone::Plain, p, |s, tx| s.open_gift_page(INVENTORY_PAGE, None, tx))))
    };
    let links = part(tr("Gift links you made"));
    let links = if made.is_empty() {
        links.child(para(tr("You haven't made any gift links."), p))
    } else {
        links.child(arrow_list(col()).w_full().gap(sc(8.0)).children(made.iter().enumerate().map(|(n, g)| made_line(s, n, g, p))))
    };
    out.child(gifts).child(links)
}

// Scenes, with made-up data

/// A month of Nitro from Bob, changed by `change`.
pub(super) fn demo_gift(change: Value) -> Value {
    let mut v = json!({"code": "DEMO1", "uses": 0, "max_uses": 1, "redeemed": false, "expires_at": in_days(20), "flags": 0,
        "user": {"id": "9", "username": "bob", "global_name": "Bob"},
        "store_listing": {"summary": " ", "sku": {"name": "Nitro"}},
        "subscription_plan": {"name": "Nitro Monthly", "interval": 1, "interval_count": 1}});
    for (k, x) in change.as_object().into_iter().flatten() {
        v[k] = x.clone();
    }
    v
}

fn scene_page(s: &mut State) {
    scene_main(s);
    s.open_settings_page(SettingsPage::Gifts);
    (s.gifts.spare, s.gifts.made) = (Some(Ok(Vec::new())), Some(Ok(Vec::new())));
}

pub(in crate::app) fn scene_gifts(s: &mut State) {
    scene_page(s);
    let nitro = json!({"sku": {"name": "Nitro"}, "subscription_plan": {"name": "Nitro Yearly", "interval": 2, "interval_count": 1}});
    s.gifts.spare = Some(read_spare(&json!([nitro, nitro, {"sku": {"name": "Starfall: The Collector's Edition of Everything We Ever Made"}, "ends_at": in_days(9)}])));
    s.gifts.made = Some(read_made(&json!([
        demo_gift(json!({"code": "DEMO1"})), demo_gift(json!({"code": "DEMO2", "uses": 1})), demo_gift(json!({"code": "DEMO3", "expires_at": "2026-01-02T00:00:00+00:00"}))])));
}

pub(in crate::app) fn scene_gifts_empty(s: &mut State) {
    scene_page(s);
}

pub(in crate::app) fn scene_gifts_loading(s: &mut State) {
    scene_page(s);
    s.gifts.spare = None;
}

pub(in crate::app) fn scene_gifts_error(s: &mut State) {
    scene_page(s);
    s.gifts.made = Some(Err("HTTP 503: upstream connect error".into()));
}

pub(in crate::app) fn scene_redeem(s: &mut State) {
    scene_page(s);
    s.ask_gift_code(&mut Tx::default());
}

pub(in crate::app) fn scene_redeem_unknown(s: &mut State) {
    scene_redeem(s);
    let why = refused(Failure { why: "HTTP 404: Unknown Gift Code".into(), invalid: false, code: Some(10038) }).why;
    s.dialog_error(why);
}

fn scene_gift(s: &mut State, change: Value) {
    scene_page(s);
    s.show_answer(&demo_gift(change), None, &mut Tx::default());
}

pub(in crate::app) fn scene_claim(s: &mut State) {
    scene_gift(s, json!({"promotion": {"outbound_terms_and_conditions": "One per person. Ends when the partner runs out."}}));
}

pub(in crate::app) fn scene_claim_late(s: &mut State) {
    scene_claim(s);
    let why = refused(Failure { why: "This gift has been redeemed already.".into(), invalid: true, code: Some(50050) }).why;
    s.dialog_error(why);
}

pub(in crate::app) fn scene_on_discord(s: &mut State) {
    scene_gift(s, json!({"flags": 1, "subscription_trial": {"interval": 3, "interval_count": 14}}));
}

pub(in crate::app) fn scene_claimed(s: &mut State) {
    scene_gift(s, json!({"uses": 1}));
}

pub(in crate::app) fn scene_expired(s: &mut State) {
    scene_gift(s, json!({"expires_at": "2026-01-02T00:00:00+00:00"}));
}

/// Gift links in chat in every state their cards have.
pub(in crate::app) fn scene_cards(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let mut list = s.timeline.messages.take("20");
    list.truncate(3);
    list[0].content = "Happy birthday! https://discord.gift/DEMO1 and https://discord.gift/DEMO2".into();
    list[1].content = "First come, first served: discord.gift/DEMO3 discord.gift/DEMO4".into();
    (list[2].content, list[2].embeds) = ("https://discord.gift/DEMO5 https://discord.gift/DEMO6".into(), Vec::new());
    s.timeline.messages.replace("20", list);
    let gift = |change: Value| Some(Gift::read(&demo_gift(change)).ok_or(Refused { why: odd(), again: true }));
    let states = [
        ("DEMO1", gift(json!({}))),
        ("DEMO2", gift(json!({"flags": 1, "subscription_trial": {"interval": 3, "interval_count": 14}}))),
        ("DEMO3", gift(json!({"uses": 1}))),
        ("DEMO4", gift(json!({"expires_at": "2026-01-02T00:00:00+00:00"}))),
        ("DEMO5", None),
        ("DEMO6", Some(Err(Refused { why: tf!("Discord didn't answer as expected: {e}", e = "HTTP 503: upstream connect error"), again: true }))),
    ];
    s.gifts.known.extend(states.map(|(code, state)| (code.to_owned(), state)));
}
