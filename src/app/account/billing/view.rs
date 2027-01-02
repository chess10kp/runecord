//! The Subscriptions and Billing sections.

use super::super::settings::{fetched, page_failed};
use super::*;
use crate::app::settings::screen::{card, para, strong};

/// A line of a subscription's details.
fn fact(label: &str, value: String, p: &Pal) -> El {
    row()
        .w_full()
        .gap(sc(8.0))
        .child(text(label.to_owned()).font(style(14.0, 400.0)).color(p.muted).w(sc(116.0)).wrap())
        .child(text(value).font(style(14.0, 500.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).wrap_anywhere())
}

fn buttons(all: Vec<El>) -> El {
    row().w_full().flex_wrap().gap(sc(8.0)).children(all)
}

fn page_button(key: &str, label: &str, url: &'static str, p: &Pal) -> El {
    button(key, label, Tone::Plain, p, move |s, tx| s.open_checkout(url, tx))
}

fn hidden(p: &Pal) -> El {
    para(tr("Hidden by streamer mode"), p)
}

/// A subscription's status, whether it needs attention, and what it means.
fn status(sub: &Subscription) -> (&'static str, bool, String) {
    let ends = sub.ends.map(day);
    match sub.status {
        Some(UNPAID) => (tr("Unpaid"), true, tr("Its first payment hasn't gone through.").into()),
        Some(ACTIVE) if sub.in_trial() => (tr("Free trial"), false, sub.trial_ends.map_or(String::new(), |t| {
            tf!("The trial lasts until {day}. Unless you cancel before, you will be charged then.", day = day(t))
        })),
        Some(ACTIVE) => (tr("Active"), false, String::new()),
        Some(PAST_DUE) => (tr("Past due"), true, match sub.grace {
            Some(t) => tf!("The last payment failed. Fix your payment method before {day} to keep it.", day = day(t)),
            None => tr("The last payment failed. Fix your payment method to keep it.").into(),
        }),
        Some(CANCELED) => (tr("Cancelled"), false, match ends {
            Some(day) if sub.ends.is_some_and(|t| t > now()) => tf!("You keep it until {day}, and won't be charged again.", day = day),
            Some(day) => tf!("It ended on {day}.", day = day),
            None => tr("You won't be charged again.").into(),
        }),
        Some(ENDED) => (tr("Ended"), false, sub.ended.map_or(String::new(), |t| tf!("It ended on {day}.", day = day(t)))),
        Some(ON_HOLD) => (tr("On hold"), true, tr("A payment failed. Fix your payment method to get it back.").into()),
        Some(RETRYING) => (tr("Payment failed"), true, tr("Discord will try the payment again. Fix your payment method to keep it.").into()),
        Some(PAUSED) => (tr("Paused"), false, tr("Resume it on Discord's page.").into()),
        Some(PAUSING) => (tr("Pausing soon"), false, tr("Change or undo the pause on Discord's page.").into()),
        _ => (tr("Unknown"), false, tr("Discord gives it a status this version of runecord doesn't know.").into()),
    }
}

fn subscription_view(s: &State, sub: &Subscription, p: &Pal) -> El {
    let b = &s.account.billing;
    let private = s.hides_personal();
    let (state, attention, meaning) = status(sub);
    let upcoming = b.upcoming.get(&sub.id);
    let invoice = upcoming.and_then(|r| r.as_ref().ok()).or(sub.latest.as_ref());
    let plans = sub.items.iter().filter_map(|i| {
        let plan = b.plans.get(&i.plan).filter(|plan| plan.sku != NO_NITRO_SKU)?;
        let times = if i.quantity > 1 { format!("{} × ", i.quantity) } else { String::new() };
        let mut words = format!("{times}{}", plan.name);
        let line = invoice.and_then(|v| Some((v, v.lines.iter().find(|l| l.plan == i.plan)?)));
        let price = line.and_then(|(v, l)| Some(money(l.price?, &v.currency, l.exponent))).filter(|_| !private);
        match (price, every(plan.interval, plan.count)) {
            (Some(price), Some(every)) if i.quantity > 1 => words = tf!("{plan}: {price} each {every}", plan = words, price = price, every = every),
            (Some(price), Some(every)) => words = tf!("{plan}: {price} {every}", plan = words, price = price, every = every),
            (None, Some(every)) => words = tf!("{plan}: paid {every}", plan = words, every = every),
            _ => {}
        }
        Some(para(words, p).color(p.body))
    });
    let mut facts = Vec::new();
    if sub.goes_on() {
        facts.extend(sub.ends.map(|t| fact(tr("Renews"), day(t), p)));
        let next = match (upcoming, sub.price) {
            _ if private => tr("Hidden by streamer mode").to_owned(),
            (Some(Ok(v)), _) => v.total(),
            (_, Some(price)) => money(price, &sub.currency, None),
            (Some(Err(_)), _) => tr("Could not load the price").to_owned(),
            (None, _) => tr("Loading…").to_owned(),
        };
        facts.push(fact(tr("Next payment"), next, p));
        if let Some(Ok(v)) = upcoming {
            let credit: i64 = v.lines.iter().map(|l| l.credit).sum();
            facts.extend((credit > 0 && !private).then(|| fact(tr("Credit used"), money(credit, &v.currency, v.exponent()), p)));
        }
        facts.extend((!sub.next.is_empty()).then(|| fact(tr("Becomes"), s.plan_names(sub, &sub.next), p)));
    } else if let (Some(CANCELED), Some(t)) = (sub.status, sub.ends) {
        facts.push(fact(tr("Ends"), day(t), p));
    }
    let paid_with = sub.store.or_else(|| s.method_name(sub.method.as_deref()));
    facts.extend(paid_with.map(|m| fact(tr("Paid with"), if private { tr("Hidden by streamer mode") } else { m }.to_owned(), p)));
    let mut actions = Vec::new();
    if sub.may_resume() {
        let id = sub.id.clone();
        actions.push(button(format!("subscription-resume-{id}"), tr("Resume"), Tone::Primary, p, move |s, tx| s.ask_resume(&id, tx)));
    }
    if sub.store.is_none() {
        actions.push(page_button(&format!("subscription-manage-{}", sub.id), tr("Change on Discord"), MANAGE_PAGE, p));
    }
    if sub.may_cancel() {
        let id = sub.id.clone();
        actions.push(button(format!("subscription-cancel-{id}"), tr("Cancel subscription"), Tone::Danger, p, move |s, tx| s.ask_cancel(&id, tx)));
    }
    card(p)
        .key(format!("subscription-{}", sub.id))
        .role("group")
        .label(s.plan_names(sub, &sub.items))
        .padding(sc(16.0))
        .gap(sc(10.0))
        .child(strong(&s.plan_names(sub, &sub.items), p).w_full().wrap())
        .child(text(state).font(style(14.0, 600.0)).color(if attention { p.danger } else { p.green }))
        .children((!meaning.is_empty()).then(|| para(meaning, p)))
        .children(plans)
        .child(col().w_full().gap(sc(6.0)).children(facts))
        .children(sub.store.map(|store| para(tf!("You subscribed through {store}. Change or cancel it there.", store = store), p)))
        .children((!actions.is_empty()).then(|| buttons(actions)))
}

fn credit_view(s: &State, p: &Pal) -> Option<El> {
    let credit = match s.account.billing.credit.as_ref()? {
        Err(e) => return Some(failed("credit-retry", tf!("Could not load your credit: {e}", e = e), p, |s, _| s.load_account_page(SettingsPage::Subscriptions))),
        Ok(credit) if credit.is_empty() => return None,
        Ok(credit) => credit,
    };
    let rows = credit.iter().map(|(name, n)| para(format!("{n} × {name}"), p).color(p.body));
    Some(col().w_full().gap(sc(6.0)).child(strong(tr("Remaining credit"), p)).children(rows))
}

pub(in crate::app) fn subscriptions_page(s: &State, p: &Pal) -> El {
    let all = match fetched(&s.account.billing.subscriptions, SettingsPage::Subscriptions, p) {
        Err(note) => return note,
        Ok(all) => all,
    };
    let out = col().w_full().gap(sc(12.0));
    let out = if all.iter().all(Subscription::over) {
        let nitro = match s.session.me.as_ref().map_or(0, |me| me.premium_type) {
            1 => Some("Nitro Classic"),
            2 => Some("Nitro"),
            3 => Some("Nitro Basic"),
            _ => None,
        };
        let none = if all.is_empty() { tr("You have no subscriptions.") } else { tr("You have no current subscription. This was the last one:") };
        out.children(nitro.map(|name| para(tf!("Your account has {name}, but nothing that renews.", name = name), p)))
            .child(row().child(page_button("plans-open", tr("See Nitro plans"), PLANS_PAGE, p)))
            .child(para(none, p))
    } else {
        out
    };
    let left_out = s.account.billing.left_out;
    let out = out
        .children(all.iter().map(|sub| subscription_view(s, sub, p)))
        .children((left_out > 0).then(|| para(tf!("Ended subscriptions not listed: {n}", n = left_out), p)));
    out.children(credit_view(s, p))
        .child(para(tr("Plans and payment methods are changed on Discord's own pages, in your browser."), p))
}

fn tag(words: &str, color: Color) -> El {
    text(words.to_owned()).font(style(12.0, 600.0)).color(color)
}

fn method_view(m: &Method, p: &Pal) -> El {
    row()
        .key(format!("method-{}", m.id))
        .w_full()
        .flex_wrap()
        .min_h(sc(46.0))
        .px(sc(12.0))
        .py(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(6.0))
        .fill(p.side)
        .child(text(m.name.clone()).font(style(15.0, 600.0)).color(p.text).grow(1.0).flex_basis(sc(150.0)).min_w(0.0).wrap())
        .children(m.default.then(|| tag(tr("Default"), p.muted)))
        .children(m.invalid.then(|| tag(tr("No longer works"), p.danger)))
}

fn payment_status(status: Option<u64>) -> (&'static str, bool) {
    match status {
        Some(0) => (tr("Pending"), false),
        Some(1) => (tr("Paid"), false),
        Some(2) => (tr("Failed"), true),
        Some(3) => (tr("Reversed"), false),
        Some(4) => (tr("Refunded"), false),
        Some(5) => (tr("Cancelled"), false),
        _ => (tr("Unknown"), false),
    }
}

fn payment_view(v: &Payment, p: &Pal) -> El {
    let (state, failed) = payment_status(v.status);
    let about: Vec<String> = v.at.map(day).into_iter().chain(v.method.clone()).collect();
    let tax = match (v.tax, v.tax_included) {
        (..=0, _) => None,
        (tax, true) => Some(tf!("Includes {tax} of tax", tax = v.money(tax))),
        (tax, false) => Some(tf!("Plus {tax} of tax", tax = v.money(tax))),
    };
    let document = |key: &str, label: &str, refund: bool| {
        let id = v.id.clone();
        button(format!("{key}-{}", v.id), label, Tone::Plain, p, move |s, tx| s.open_invoice(&id, refund, tx))
    };
    let mut documents = Vec::new();
    documents.extend(v.has_invoice.then(|| document("invoice", tr("Invoice"), false)));
    documents.extend(v.has_refund_invoice.then(|| document("refund-invoice", tr("Refund invoice"), true)));
    col()
        .key(format!("payment-{}", v.id))
        .role("group")
        .label(about.iter().fold(v.what.clone(), |said, more| format!("{said}, {more}")))
        .w_full()
        .padding(sc(12.0))
        .gap(sc(4.0))
        .radius(sc(6.0))
        .fill(p.side)
        .child(
            row()
                .w_full()
                .gap(sc(8.0))
                .child(text(v.what.clone()).font(style(15.0, 600.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).wrap_anywhere())
                .child(text(v.amount.map_or_else(|| tr("Amount unavailable").to_owned(), |n| v.money(n))).font(style(15.0, 600.0)).color(p.text)),
        )
        .child(tag(state, if failed { p.danger } else { p.muted }))
        .children((!about.is_empty()).then(|| para(about.join(" · "), p)))
        .children(tax.map(|t| para(t, p)))
        .children((v.refunded > 0).then(|| para(tf!("{amount} refunded", amount = v.money(v.refunded)), p)))
        .children((!documents.is_empty()).then(|| buttons(documents).pt(sc(4.0))))
}

pub(in crate::app) fn billing_page(s: &State, p: &Pal) -> El {
    let b = &s.account.billing;
    let manage = row().child(page_button("methods-open", tr("Change payment methods on Discord"), METHODS_PAGE, p));
    if s.hides_personal() {
        return col().w_full().gap(sc(12.0)).child(hidden(p)).child(manage);
    }
    // One of them failing says enough, and trying again fetches both.
    let error = [b.methods.as_ref().and_then(|r| r.as_ref().err()), b.payments.as_ref().and_then(|r| r.as_ref().err())];
    if let Some(e) = error.into_iter().flatten().next() {
        return col().w_full().gap(sc(12.0)).child(page_failed(SettingsPage::Billing, e, p)).child(manage);
    }
    let part = |name: &str| col().w_full().gap(sc(8.0)).child(strong(name, p));
    let methods = part(tr("Payment methods"));
    let methods = match &b.methods {
        Some(Ok(all)) if all.is_empty() => methods.child(para(tr("No payment methods are saved."), p)),
        Some(Ok(all)) => methods.children(all.iter().map(|m| method_view(m, p))),
        _ => methods.child(ghost_cards(tr("Loading…"), p)),
    };
    let history = part(tr("Billing history"));
    let history = match &b.payments {
        Some(Ok(all)) if all.is_empty() => history.child(para(tr("No payments yet."), p)),
        Some(Ok(all)) => history.child(arrow_list(col()).w_full().gap(sc(8.0)).children(all.iter().map(|v| payment_view(v, p)))).children(match &b.older {
            Older::None => None,
            Older::Loading => Some(para(tr("Loading…"), p)),
            Older::Some => Some(row().child(button("payments-older", tr("Show older payments"), Tone::Plain, p, |s, _| s.load_older_payments()))),
            Older::Failed(e) => Some(failed("payments-older", tf!("Could not load older payments: {e}", e = e), p, |s, _| s.load_older_payments())),
        }),
        _ => history.child(ghost_cards(tr("Loading…"), p)),
    };
    col().w_full().gap(sc(24.0)).child(methods.child(manage)).child(history)
}

// Scenes, with made-up data

fn from_now(days: i64) -> String {
    (crate::clock::now() + chrono::Duration::days(days)).to_rfc3339()
}

fn demo_invoice(total: i64, plans: &[(&str, &str, i64)]) -> Value {
    let items: Vec<Value> = plans
        .iter()
        .map(|(plan, sku, price)| json!({"id": "1", "subscription_plan_id": plan, "sku_id": sku, "quantity": 1, "amount": price, "discounts": [],
            "unit_price": {"currency": "usd", "amount": price, "exponent": 2}}))
        .collect();
    json!({"id": "1", "total": total, "subtotal": total, "tax": 0, "currency": "usd", "items": items})
}

/// Nitro with two boosts, changed by `change`.
pub(super) fn demo_subscription(change: Value) -> Value {
    let mut v = json!({"id": "300", "type": 1, "status": 1, "currency": "usd", "payment_gateway": 1, "payment_source_id": "400",
        "items": [{"id": "1", "plan_id": "31", "quantity": 1}, {"id": "2", "plan_id": "32", "quantity": 2}],
        "current_period_start": from_now(-12), "current_period_end": from_now(18)});
    for (k, x) in change.as_object().into_iter().flatten() {
        v[k] = x.clone();
    }
    v
}

fn demo_methods() -> Value {
    json!([{"id": "400", "type": 1, "brand": "visa", "last_4": "4242", "default": true, "invalid": false},
        {"id": "401", "type": 1, "brand": "mastercard", "last_4": "0005", "default": false, "invalid": true},
        {"id": "402", "type": 2, "default": false, "invalid": false}])
}

fn scene_with(s: &mut State, subscriptions: Value) {
    scene_main(s);
    s.open_settings_page(SettingsPage::Subscriptions);
    let b = &mut s.account.billing;
    for (id, name, sku) in [("31", "Nitro Monthly", "310"), ("32", "Server Boost Monthly", "320"), ("33", "Nitro Yearly", "310")] {
        b.plans.insert(id.into(), Plan { name: name.into(), sku: sku.into(), interval: if id == "33" { 2 } else { 1 }, count: 1 });
    }
    let invoice = Invoice::read(&demo_invoice(1997, &[("31", "310", 999), ("32", "320", 499)]));
    b.upcoming.extend(invoice.map(|i| ("300".to_owned(), Ok(i))));
    let read = list(&subscriptions, Subscription::read).map(current);
    b.left_out = read.as_ref().map_or(0, |r| r.1);
    b.subscriptions = Some(read.map(|r| r.0));
    b.methods = Some(list(&demo_methods(), Method::read));
    b.credit = Some(Ok(vec![("Nitro Monthly".into(), 2)]));
}

pub(in crate::app) fn scene_subscriptions(s: &mut State) {
    scene_with(s, json!([demo_subscription(json!({"renewal_mutations": {"items": [{"id": "1", "plan_id": "33", "quantity": 1}]}}))]));
}

pub(in crate::app) fn scene_cancelled(s: &mut State) {
    scene_with(s, json!([demo_subscription(json!({"status": 3, "latest_invoice": demo_invoice(1997, &[("31", "310", 999), ("32", "320", 499)])}))]));
}

pub(in crate::app) fn scene_past_due(s: &mut State) {
    scene_with(s, json!([demo_subscription(json!({"status": 2, "metadata": {"grace_period_expires_date": from_now(3)}}))]));
}

pub(in crate::app) fn scene_paused(s: &mut State) {
    scene_with(s, json!([demo_subscription(json!({"status": 8}))]));
}

pub(in crate::app) fn scene_trial(s: &mut State) {
    scene_with(s, json!([demo_subscription(json!({"trial_id": "9", "trial_ends_at": from_now(18), "items": [{"id": "1", "plan_id": "31", "quantity": 1}]}))]));
    s.account.billing.credit = Some(Ok(Vec::new()));
}

pub(in crate::app) fn scene_store(s: &mut State) {
    scene_with(s, json!([demo_subscription(json!({"payment_gateway": 4, "payment_source_id": null, "items": [{"id": "1", "plan_id": "31", "quantity": 1}]}))]));
}

pub(in crate::app) fn scene_none(s: &mut State) {
    scene_with(s, json!([]));
    s.account.billing.credit = Some(Ok(Vec::new()));
}

pub(in crate::app) fn scene_ended(s: &mut State) {
    let ended = |id: &str, status: u64, days: i64| {
        demo_subscription(json!({"id": id, "status": status, "current_period_end": from_now(-days), "metadata": {"ended_at": from_now(-days)}}))
    };
    scene_with(s, json!([ended("301", 4, 40), ended("302", 3, 400), ended("303", 4, 800)]));
    s.account.billing.credit = Some(Ok(Vec::new()));
}

pub(in crate::app) fn scene_subscriptions_loading(s: &mut State) {
    scene_none(s);
    s.account.billing.subscriptions = None;
}

pub(in crate::app) fn scene_subscriptions_error(s: &mut State) {
    scene_none(s);
    s.account.billing.subscriptions = Some(Err("HTTP 503: upstream connect error".into()));
}

/// Sharing the screen turns streamer mode on by itself.
fn share(s: &mut State) {
    s.voice_call.note_own_state(Some("100".into()), Some("12".into()), false, false, true, true);
}

pub(in crate::app) fn scene_subscriptions_hidden(s: &mut State) {
    scene_subscriptions(s);
    share(s);
}

pub(in crate::app) fn scene_cancel(s: &mut State) {
    scene_subscriptions(s);
    s.ask_cancel("300", &mut Tx::default());
}

pub(in crate::app) fn scene_cancel_refused(s: &mut State) {
    scene_cancel(s);
    s.dialog_error("HTTP 503: upstream connect error");
}

pub(in crate::app) fn scene_resume(s: &mut State) {
    scene_cancelled(s);
    s.ask_resume("300", &mut Tx::default());
}

pub(in crate::app) fn scene_billing(s: &mut State) {
    scene_main(s);
    s.open_settings_page(SettingsPage::Billing);
    let payments = json!([
        {"id": "505", "description": "Nitro Monthly", "amount": 999, "tax": 0, "tax_inclusive": true, "currency": "usd", "amount_refunded": 0, "status": 0,
            "created_at": "2026-12-20T10:00:00+00:00", "payment_source": {"id": "402", "type": 2}},
        {"id": "504", "description": "Nitro Monthly", "amount": 999, "tax": 174, "tax_inclusive": true, "currency": "eur", "amount_refunded": 0, "status": 1,
            "created_at": "2026-11-20T10:00:00+00:00", "has_invoice_url": true, "payment_source": {"id": "400", "type": 1, "brand": "visa", "last_4": "4242"}},
        {"id": "503", "description": "Nitro Yearly and an unreasonable number of server boosts for the Shader Garden", "amount": 1_299_999, "tax": 0, "tax_inclusive": true,
            "currency": "jpy", "amount_refunded": 499_999, "status": 1, "created_at": "2026-10-02T10:00:00+00:00",
            "downloadable_invoice": "https://example.com/a", "downloadable_refund_invoices": ["https://example.com/b"]},
        {"id": "502", "description": "Avatar decoration", "amount": 700, "tax": 0, "tax_inclusive": true, "currency": "discord_orb", "amount_refunded": 0, "status": 4, "created_at": "2026-09-01T10:00:00+00:00"},
        {"id": "501", "description": "Nitro Monthly", "amount": 999, "tax": 80, "tax_inclusive": false, "currency": "usd", "amount_refunded": 0, "status": 2, "created_at": "2026-08-20T10:00:00+00:00"},
        {"id": "500", "description": "Server Boost Monthly", "amount": null, "currency": "usd", "status": 1, "created_at": "2026-07-20T10:00:00+00:00"}]);
    let b = &mut s.account.billing;
    b.methods = Some(list(&demo_methods(), Method::read));
    b.payments = Some(list(&payments, Payment::read));
    b.older = Older::Some;
}

pub(in crate::app) fn scene_billing_empty(s: &mut State) {
    scene_billing(s);
    let b = &mut s.account.billing;
    (b.methods, b.payments, b.older) = (Some(Ok(Vec::new())), Some(Ok(Vec::new())), Older::None);
}

pub(in crate::app) fn scene_billing_loading(s: &mut State) {
    scene_billing(s);
    let b = &mut s.account.billing;
    (b.methods, b.payments) = (None, None);
}

pub(in crate::app) fn scene_billing_error(s: &mut State) {
    scene_billing(s);
    s.account.billing.payments = Some(Err("HTTP 503: upstream connect error".into()));
}

pub(in crate::app) fn scene_billing_older_error(s: &mut State) {
    scene_billing(s);
    s.account.billing.older = Older::Failed("HTTP 503: upstream connect error".into());
}

pub(in crate::app) fn scene_billing_hidden(s: &mut State) {
    scene_billing(s);
    share(s);
}
