//! The account's subscriptions, payment methods and payments.
//!
//! Nothing here pays or changes a payment method: Discord's own pages do, in the browser. Only
//! ending a subscription, and taking that back before it ends, are sent from here.

mod view;

pub(in crate::app) use view::*;

use super::*;
use crate::i18n::money;

const SUBSCRIPTIONS: &str = "/users/@me/billing/subscriptions";
/// Discord leaves "inactive" ones out unless asked, without saying which those are. One that is
/// paused or unpaid must not be missing.
const ALL_SUBSCRIPTIONS: &str = "/users/@me/billing/subscriptions?include_inactive=true";
/// The application Nitro belongs to, which credit for it is kept under.
const NITRO_APP: &str = "521842831262875670";
/// Discord counts "no Nitro" as a plan too, in a subscription to boosts alone.
const NO_NITRO_SKU: &str = "628379670982688768";

const MANAGE_PAGE: &str = "https://discord.com/settings/subscriptions";
const METHODS_PAGE: &str = "https://discord.com/settings/billing";
const PLANS_PAGE: &str = "https://discord.com/nitro";

/// How many payments come at a time.
const PAGE: usize = 20;

// A subscription's status.
const UNPAID: u64 = 0;
const ACTIVE: u64 = 1;
const PAST_DUE: u64 = 2;
const CANCELED: u64 = 3;
const ENDED: u64 = 4;
const ON_HOLD: u64 = 6;
const RETRYING: u64 = 7;
const PAUSED: u64 = 8;
const PAUSING: u64 = 9;

type Loaded<T> = Option<Result<T, String>>;

/// What the two sections show, fetched when they open.
#[derive(Default)]
pub(in crate::app) struct Billing {
    subscriptions: Loaded<Vec<Subscription>>,
    /// How many that are over were left out of those.
    left_out: usize,
    /// The next invoice of each subscription that goes on.
    upcoming: HashMap<String, Result<Invoice, String>>,
    plans: HashMap<String, Plan>,
    /// The products whose plans were asked for.
    asked: HashSet<String>,
    /// Plans that gifts already paid for, and how many times.
    credit: Loaded<Vec<(String, u64)>>,
    methods: Loaded<Vec<Method>>,
    payments: Loaded<Vec<Payment>>,
    older: Older,
    /// One of Discord's pages was opened, so what we show may have changed when we are back.
    away: bool,
}

/// Whether there are payments before the ones shown.
#[derive(Default, PartialEq)]
enum Older {
    #[default]
    None,
    Some,
    Loading,
    Failed(String),
}

struct Item {
    plan: String,
    quantity: u64,
}

struct Plan {
    name: String,
    sku: String,
    interval: u64,
    count: u64,
}

struct Subscription {
    id: String,
    kind: u64,
    status: Option<u64>,
    /// Who bills it, when that is an app store.
    store: Option<&'static str>,
    currency: String,
    items: Vec<Item>,
    /// The items it has after its next renewal, when they change.
    next: Vec<Item>,
    /// When the paid time ends.
    ends: Option<i64>,
    trial_ends: Option<i64>,
    ended: Option<i64>,
    /// How long it lasts although its payment failed.
    grace: Option<i64>,
    method: Option<String>,
    price: Option<i64>,
    latest: Option<Invoice>,
}

struct Line {
    plan: String,
    sku: String,
    price: Option<i64>,
    exponent: Option<u32>,
    credit: i64,
}

struct Invoice {
    total: i64,
    currency: String,
    lines: Vec<Line>,
}

/// Only what is needed to recognise it. Addresses, names and expiry dates aren't kept.
struct Method {
    id: String,
    name: String,
    default: bool,
    invalid: bool,
}

struct Payment {
    id: String,
    what: String,
    amount: Option<i64>,
    tax: i64,
    tax_included: bool,
    refunded: i64,
    currency: String,
    status: Option<u64>,
    at: Option<i64>,
    method: Option<String>,
    has_invoice: bool,
    invoice: Option<String>,
    has_refund_invoice: bool,
    refund_invoices: Vec<String>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn words(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_owned()
}

fn time(v: &Value) -> Option<i64> {
    v.as_str().and_then(crate::model::epoch_seconds)
}

/// What could be read of a list. One with nothing readable in it isn't an empty one.
fn list<T>(v: &Value, read: fn(&Value) -> Option<T>) -> Result<Vec<T>, String> {
    let odd = || tr("Discord's answer made no sense.").to_owned();
    let all = v.as_array().ok_or_else(odd)?;
    let known: Vec<T> = all.iter().filter_map(read).collect();
    if known.is_empty() && !all.is_empty() { Err(odd()) } else { Ok(known) }
}

/// Ids go into addresses, so only numbers pass.
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

impl Item {
    fn all(v: &Value) -> Vec<Self> {
        let read = |v: &Value| Some(Self { plan: v["plan_id"].as_str()?.to_owned(), quantity: v["quantity"].as_u64().unwrap_or(1) });
        v.as_array().into_iter().flatten().filter_map(read).collect()
    }
}

impl Invoice {
    fn read(v: &Value) -> Option<Self> {
        let lines = v["items"].as_array().into_iter().flatten().map(|l| {
            let unit = &l["unit_price"];
            let discounts = l["discounts"].as_array().into_iter().flatten();
            // What is left of an earlier plan, and gifts.
            let credit = discounts.filter(|d| matches!(d["type"].as_u64(), Some(1 | 2))).filter_map(|d| d["amount"].as_i64()).sum();
            Line {
                plan: words(&l["subscription_plan_id"]),
                sku: words(&l["sku_id"]),
                price: unit["amount"].as_i64().or_else(|| l["subscription_plan_price"].as_i64()),
                exponent: unit["exponent"].as_u64().and_then(|e| u32::try_from(e).ok()),
                credit,
            }
        });
        Some(Self { total: v["total"].as_i64()?, currency: words(&v["currency"]), lines: lines.collect() })
    }

    fn exponent(&self) -> Option<u32> {
        self.lines.iter().find_map(|l| l.exponent)
    }

    fn total(&self) -> String {
        money(self.total, &self.currency, self.exponent())
    }
}

impl Subscription {
    fn read(v: &Value) -> Option<Self> {
        let meta = &v["metadata"];
        let store = match v["payment_gateway"].as_u64() {
            Some(3 | 9) => Some("Apple"),
            Some(4) => Some("Google Play"),
            _ if v["use_storekit_resubscribe"] == true => Some("Apple"),
            _ => None,
        };
        Some(Self {
            id: v["id"].as_str().filter(|id| is_id(id))?.to_owned(),
            kind: v["type"].as_u64().unwrap_or_default(),
            status: v["status"].as_u64(),
            store,
            currency: words(&v["currency"]),
            items: Item::all(&v["items"]),
            next: Item::all(&v["renewal_mutations"]["items"]),
            ends: time(&v["current_period_end"]),
            trial_ends: time(&v["trial_ends_at"]),
            ended: time(&meta["ended_at"]),
            grace: ["grace_period_expires_date", "apple_grace_period_expires_date", "google_grace_period_expires_date"].iter().find_map(|k| time(&meta[*k])),
            method: v["payment_source_id"].as_str().map(str::to_owned),
            price: v["price"].as_i64(),
            latest: Invoice::read(&v["latest_invoice"]),
        })
    }

    /// Only while its end is known: one that came from a trial keeps naming it afterwards.
    fn in_trial(&self) -> bool {
        self.status == Some(ACTIVE) && self.trial_ends.is_some_and(|t| t > now())
    }

    fn over(&self) -> bool {
        self.status == Some(ENDED) || (self.status == Some(CANCELED) && self.ends.is_some_and(|t| t <= now()))
    }

    /// Its payment failed, so the paid time may be over already.
    fn failing(&self) -> bool {
        matches!(self.status, Some(PAST_DUE | RETRYING))
    }

    fn may_cancel(&self) -> bool {
        self.store.is_none() && (self.status == Some(ACTIVE) || self.failing())
    }

    /// Before the paid time ends nothing is charged for taking a cancellation back.
    fn may_resume(&self) -> bool {
        self.store.is_none() && self.status == Some(CANCELED) && self.ends.is_some_and(|t| t > now())
    }

    /// Whether another invoice comes.
    fn goes_on(&self) -> bool {
        !matches!(self.status, Some(CANCELED | ENDED | PAUSED | UNPAID))
    }
}

/// Those to show, and how many that are over were left out. When nothing else is there, the last
/// one that ended stays.
fn current(all: Vec<Subscription>) -> (Vec<Subscription>, usize) {
    let (mut over, mut shown): (Vec<_>, Vec<_>) = all.into_iter().partition(Subscription::over);
    if shown.is_empty()
        && let Some(last) = (0..over.len()).max_by_key(|i| over[*i].ended.or(over[*i].ends))
    {
        shown.push(over.swap_remove(last));
    }
    (shown, over.len())
}

impl Method {
    fn read(v: &Value) -> Option<Self> {
        Some(Self {
            id: v["id"].as_str()?.to_owned(),
            name: Self::name(v),
            default: v["default"] == true,
            invalid: v["invalid"] == true,
        })
    }

    fn name(v: &Value) -> String {
        let other = match v["type"].as_u64() {
            Some(1) => {
                let brand = words(&v["brand"]).replace(['_', '-'], " ");
                let mut letters = brand.chars();
                let brand = match letters.next() {
                    Some(first) => first.to_uppercase().chain(letters).collect(),
                    None => tr("Card").to_owned(),
                };
                // Never more than the last four digits, whatever comes.
                let digits = words(&v["last_4"]);
                let last: String = digits.chars().skip(digits.chars().count().saturating_sub(4)).collect();
                return if last.is_empty() { brand } else { tf!("{brand} ending in {last}", brand = brand, last = last) };
            }
            Some(2) => "PayPal",
            Some(3) => "Giropay",
            Some(4) => "Sofort",
            Some(5) => "Przelewy24",
            Some(6) => tr("SEPA direct debit"),
            Some(7) => "Paysafecard",
            Some(8) => "GCash",
            Some(9) => "GrabPay",
            Some(10) => "MoMo",
            Some(11) => "Venmo",
            Some(12) => "GoPay",
            Some(13) => "KakaoPay",
            Some(14) => "Bancontact",
            Some(15) => "EPS",
            Some(16) => "iDEAL",
            Some(17) => "Cash App",
            Some(18) => "Apple Pay",
            _ => tr("Payment method"),
        };
        other.to_owned()
    }
}

impl Payment {
    fn read(v: &Value) -> Option<Self> {
        let invoice = v["downloadable_invoice"].as_str().map(str::to_owned);
        let refund_invoices: Vec<String> = v["downloadable_refund_invoices"].as_array().into_iter().flatten().filter_map(|u| u.as_str().map(str::to_owned)).collect();
        let what = [&v["description"], &v["sku"]["name"]].into_iter().map(words).find(|w| !w.is_empty());
        Some(Self {
            id: v["id"].as_str().filter(|id| is_id(id))?.to_owned(),
            what: what.unwrap_or_else(|| tr("Payment").to_owned()),
            amount: v["amount"].as_i64(),
            tax: v["tax"].as_i64().unwrap_or_default(),
            tax_included: v["tax_inclusive"] == true,
            refunded: v["amount_refunded"].as_i64().unwrap_or_default(),
            currency: words(&v["currency"]),
            status: v["status"].as_u64(),
            at: time(&v["created_at"]),
            method: v["payment_source"].is_object().then(|| Method::name(&v["payment_source"])),
            has_invoice: invoice.is_some() || v["has_invoice_url"] == true,
            invoice,
            has_refund_invoice: !refund_invoices.is_empty() || v["has_refund_invoice_urls"] == true,
            refund_invoices,
        })
    }

    fn money(&self, amount: i64) -> String {
        money(amount, &self.currency, None)
    }
}

/// Plans bought as gifts that no subscription used yet.
fn read_credit(v: &Value) -> Result<Vec<(String, u64)>, String> {
    let all = v.as_array().ok_or_else(|| tr("Discord's answer made no sense.").to_owned())?;
    let mut credit: Vec<(String, u64)> = Vec::new();
    for e in all {
        let spent = e["deleted"] == true || e["consumed"] == true || e["subscription_id"].is_string() || e["ends_at"].is_string();
        let name = words(&e["subscription_plan"]["name"]);
        if spent || name.is_empty() {
            continue;
        }
        match credit.iter_mut().find(|c| c.0 == name) {
            Some(c) => c.1 += 1,
            None => credit.push((name, 1)),
        }
    }
    Ok(credit)
}

/// A new try shows that it is under way.
fn forget_error<T>(slot: &mut Loaded<T>) {
    if matches!(slot, Some(Err(_))) {
        *slot = None;
    }
}

impl State {
    pub(super) fn load_subscriptions(&mut self) {
        let b = &mut self.account.billing;
        forget_error(&mut b.subscriptions);
        forget_error(&mut b.credit);
        self.load_methods();
        self.call(Request::get(ALL_SUBSCRIPTIONS), |s, result, _| {
            let read = result.and_then(|v| list(&v, Subscription::read)).map(current);
            if let Ok((shown, _)) = &read {
                s.load_invoices(shown);
            }
            s.account.billing.left_out = read.as_ref().map_or(0, |r| r.1);
            s.account.billing.subscriptions = Some(read.map(|r| r.0));
        });
        let path = format!("/users/@me/applications/{NITRO_APP}/entitlements?exclude_consumed=true");
        self.call(Request::get(path), |s, result, _| s.account.billing.credit = Some(result.and_then(|v| read_credit(&v))));
    }

    fn load_methods(&mut self) {
        forget_error(&mut self.account.billing.methods);
        self.call(Request::get("/users/@me/billing/payment-sources"), |s, result, _| {
            s.account.billing.methods = Some(result.and_then(|v| list(&v, Method::read)));
        });
    }

    /// A subscription names its plans by number only; its invoices say which product they are of.
    fn load_invoices(&mut self, all: &[Subscription]) {
        self.account.billing.upcoming.retain(|id, _| all.iter().any(|s| s.id == *id));
        for sub in all {
            if let Some(invoice) = &sub.latest {
                self.load_plans(invoice);
            }
            if sub.goes_on() {
                let id = sub.id.clone();
                self.call(Request::get(format!("{SUBSCRIPTIONS}/{id}/preview")), move |s, result, _| {
                    let read = result.and_then(|v| Invoice::read(&v).ok_or_else(|| tr("Discord's answer made no sense.").to_owned()));
                    if let Ok(invoice) = &read {
                        s.load_plans(invoice);
                    }
                    s.account.billing.upcoming.insert(id, read);
                });
            } else if sub.latest.is_none() {
                self.call(Request::get(format!("{SUBSCRIPTIONS}/{}/invoices", sub.id)), |s, result, _| {
                    // Without them the subscription goes by a general name.
                    for v in result.iter().flat_map(|v| v.as_array()).flatten() {
                        if let Some(invoice) = Invoice::read(v) {
                            s.load_plans(&invoice);
                        }
                    }
                });
            }
        }
    }

    fn load_plans(&mut self, invoice: &Invoice) {
        for sku in invoice.lines.iter().map(|l| &l.sku).filter(|sku| is_id(sku)) {
            if !self.account.billing.asked.insert(sku.clone()) {
                continue;
            }
            let sku = sku.clone();
            self.call(Request::get(format!("/store/published-listings/skus/{sku}/subscription-plans")), move |s, result, _| {
                let b = &mut s.account.billing;
                let Ok(Value::Array(plans)) = result else {
                    b.asked.remove(&sku);
                    return;
                };
                for v in &plans {
                    let name = words(&v["name"]);
                    if let Some(id) = v["id"].as_str().filter(|_| !name.is_empty()) {
                        let number = |k: &str| v[k].as_u64().unwrap_or_default();
                        b.plans.insert(id.to_owned(), Plan { name, sku: sku.clone(), interval: number("interval"), count: number("interval_count") });
                    }
                }
            });
        }
    }

    pub(super) fn load_billing(&mut self) {
        self.load_methods();
        forget_error(&mut self.account.billing.payments);
        self.call(Request::get(format!("/users/@me/billing/payments?limit={PAGE}")), |s, result, _| {
            let b = &mut s.account.billing;
            b.older = more(&result);
            b.payments = Some(result.and_then(|v| list(&v, Payment::read)));
        });
    }

    fn load_older_payments(&mut self) {
        let b = &mut self.account.billing;
        let Some(Ok(shown)) = &b.payments else { return };
        let Some(last) = shown.last().map(|p| p.id.clone()).filter(|_| b.older != Older::Loading) else { return };
        b.older = Older::Loading;
        self.call(Request::get(format!("/users/@me/billing/payments?limit={PAGE}&before={last}")), move |s, result, _| {
            let b = &mut s.account.billing;
            // The list may have been fetched anew meanwhile.
            let Some(Ok(shown)) = &mut b.payments else { return };
            if shown.last().is_none_or(|p| p.id != last) {
                return;
            }
            b.older = more(&result);
            if let Ok(older) = result.and_then(|v| list(&v, Payment::read)) {
                shown.extend(older);
            }
        });
    }

    fn billing_page(&self) -> Option<SettingsPage> {
        self.settings_page().filter(|p| matches!(p, SettingsPage::Subscriptions | SettingsPage::Billing))
    }

    /// Something was bought, changed or ended, here or elsewhere.
    pub(super) fn billing_dispatch(&mut self, kind: &str) {
        if matches!(kind, "USER_SUBSCRIPTIONS_UPDATE" | "USER_PAYMENT_SOURCES_UPDATE" | "PAYMENT_UPDATE")
            && let Some(page) = self.billing_page()
        {
            self.load_account_page(page);
        }
    }

    /// The window has the focus again, maybe after a visit to one of Discord's pages. It may take
    /// more than one visit to finish there, so each return counts.
    pub(in crate::app) fn back_from_checkout(&mut self) {
        if self.account.billing.away
            && let Some(page) = self.billing_page()
        {
            self.load_account_page(page);
        }
    }

    fn open_checkout(&mut self, url: &str, tx: &mut Tx) {
        if tx.open_url(url).is_ok() {
            self.account.billing.away = true;
            self.toast(tr("Finish in your browser; this page updates when you come back"));
        } else {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }

    /// What a subscription is for, like "Nitro Monthly, 2 × Server Boost Monthly".
    fn plan_names(&self, sub: &Subscription, items: &[Item]) -> String {
        let plans = &self.account.billing.plans;
        let names: Vec<String> = items
            .iter()
            .filter_map(|i| {
                let plan = plans.get(&i.plan)?;
                let name = &plan.name;
                (plan.sku != NO_NITRO_SKU).then(|| if i.quantity > 1 { format!("{} × {name}", i.quantity) } else { name.clone() })
            })
            .collect();
        if !names.is_empty() {
            return names.join(", ");
        }
        let general = match sub.kind {
            1 => tr("Discord subscription"),
            2 => tr("Server subscription"),
            3 => tr("App subscription"),
            _ => tr("Subscription"),
        };
        general.to_owned()
    }

    fn method_name(&self, id: Option<&str>) -> Option<&str> {
        let Some(Ok(all)) = &self.account.billing.methods else { return None };
        all.iter().find(|m| Some(m.id.as_str()) == id).map(|m| m.name.as_str())
    }

    fn subscription(&self, id: &str) -> Option<&Subscription> {
        let Some(Ok(all)) = &self.account.billing.subscriptions else { return None };
        all.iter().find(|s| s.id == id)
    }

    fn ask_cancel(&mut self, id: &str, tx: &mut Tx) {
        let Some(sub) = self.subscription(id) else { return };
        let what = self.plan_names(sub, &sub.items);
        let mut fields = vec![Field::note(match sub.ends {
            _ if sub.failing() => tf!("{what} may end at once, as its last payment failed. You won't be charged for it again.", what = what),
            Some(t) => tf!("You keep {what} until {day}. Then it ends, and you won't be charged for it again.", what = what, day = day(t)),
            None => tf!("{what} ends when the time you paid for is over, and you won't be charged for it again.", what = what),
        })];
        let plans = &self.account.billing.plans;
        if sub.items.iter().filter(|i| plans.get(&i.plan).is_none_or(|p| p.sku != NO_NITRO_SKU)).count() > 1 {
            fields.push(Field::note(tr("This ends everything in the subscription. To keep a part of it, change it on Discord's page instead.")));
        }
        let id = id.to_owned();
        let ask = Dialog::new(tr("Cancel this subscription?"), tr("Cancel subscription"), fields, move |s, _, _| {
            s.change_subscription(&id, CANCELED);
        });
        self.open_dialog(ask.danger().way_out(tr("Keep it")).other_way(tr("Change on Discord"), Self::leave_for_discord), tx);
    }

    fn ask_resume(&mut self, id: &str, tx: &mut Tx) {
        let Some(sub) = self.subscription(id) else { return };
        let Some(ends) = sub.ends else { return };
        let hidden = self.hides_personal();
        let what = self.plan_names(sub, &sub.items);
        let mut fields = vec![Field::note(tf!("{what} goes on. You will be charged on {day}, and again at every renewal until you cancel.", what = what, day = day(ends)))];
        if let Some(method) = self.method_name(sub.method.as_deref()).filter(|_| !hidden) {
            fields.push(Field::note(tf!("Paid with {method}.", method = method)));
        }
        if let Some(last) = sub.latest.as_ref().filter(|i| i.total > 0 && !hidden) {
            fields.push(Field::note(tf!("The last invoice was {total}. The price may have changed since.", total = last.total())));
        }
        let id = id.to_owned();
        let ask = Dialog::new(tr("Resume this subscription?"), tr("Resume"), fields, move |s, _, _| s.change_subscription(&id, ACTIVE));
        self.open_dialog(ask.other_way(tr("Change on Discord"), Self::leave_for_discord), tx);
    }

    fn leave_for_discord(&mut self, tx: &mut Tx) {
        self.close_dialog();
        self.open_checkout(MANAGE_PAGE, tx);
    }

    fn change_subscription(&mut self, id: &str, status: u64) {
        let request = Request::patch(format!("{SUBSCRIPTIONS}/{id}"), json!({"status": status}));
        self.submit_call(request, move |s, v, tx| {
            // Discord may take the request and still leave the subscription as it was.
            match v["status"].as_u64() {
                // One whose payment failed may end at once.
                Some(CANCELED | ENDED) if status == CANCELED => s.toast(tr("Subscription cancelled")),
                Some(now) if now == status => s.toast(tr("Subscription resumed")),
                _ => {
                    let why = tr("Discord's answer doesn't confirm the change. Check the subscription on Discord's page, and change it there if needed.");
                    // Another dialog may have been opened meanwhile.
                    if s.overlays.dialog.is_some() {
                        s.overlays.notice = Some(why.into());
                    } else {
                        let ask = Dialog::new(tr("The subscription may not have changed"), tr("Change on Discord"), vec![Field::note(why)], |s, _, tx| s.leave_for_discord(tx));
                        s.open_dialog(ask.way_out(tr("Close")), tx);
                    }
                }
            }
            let shown = &mut s.account.billing.subscriptions;
            if let (Some(Ok(all)), Some(new)) = (shown, Subscription::read(&v))
                && let Some(old) = all.iter_mut().find(|s| s.id == new.id)
            {
                *old = new;
            }
            s.load_subscriptions();
        });
    }

    /// Opens a payment's invoice, or the one of its refund. Its address may come with the payment,
    /// and is asked for otherwise.
    fn open_invoice(&mut self, id: &str, refund: bool, tx: &mut Tx) {
        let Some(Ok(all)) = &self.account.billing.payments else { return };
        let Some(payment) = all.iter().find(|p| p.id == id) else { return };
        let known = if refund { payment.refund_invoices.clone() } else { payment.invoice.iter().cloned().collect() };
        if !known.is_empty() {
            return self.open_documents(&known, tx);
        }
        self.call(Request::get(format!("/users/@me/billing/invoice/breakdown?payment_id={id}")), move |s, result, tx| match result {
            Ok(v) => {
                let links = if refund { v["refundInvoiceLinks"].as_array().map_or(&[][..], Vec::as_slice) } else { std::slice::from_ref(&v["invoiceLink"]) };
                let links: Vec<String> = links.iter().filter_map(|u| u.as_str().map(str::to_owned)).collect();
                s.open_documents(&links, tx);
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not get the invoice: {e}", e = e)),
        });
    }

    /// The addresses let whoever has them read the invoice, so they stay out of logs.
    fn open_documents(&mut self, links: &[String], tx: &mut Tx) {
        let safe: Vec<&String> = links.iter().filter(|u| u.starts_with("https://")).collect();
        if safe.is_empty() {
            self.overlays.notice = Some(tr("Discord has no invoice for that payment.").into());
        } else if safe.into_iter().any(|u| tx.open_url_redacted(u).is_err()) {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }
}

/// Whether a full page came, so another may follow.
fn more(result: &Result<Value, String>) -> Older {
    match result {
        Ok(v) if v.as_array().is_some_and(|l| l.len() >= PAGE) => Older::Some,
        Ok(_) => Older::None,
        Err(e) => Older::Failed(e.clone()),
    }
}

/// How often a plan is paid, from Discord's interval and how many of them pass between payments.
fn every(interval: u64, count: u64) -> Option<String> {
    Some(match (interval, count) {
        (1, 1) => tr("every month").to_owned(),
        (1, n) => tf!("every {n} months", n = n),
        (2, 1) => tr("every year").to_owned(),
        (2, n) => tf!("every {n} years", n = n),
        (3, 1) => tr("every day").to_owned(),
        (3, n) => tf!("every {n} days", n = n),
        _ => return None,
    })
}

/// A day in the interface's language.
fn day(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map_or(String::new(), |t| i18n::date(&t.with_timezone(&chrono::Local), "%B %-d, %Y"))
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::view::demo_subscription;
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// Every call waiting, by path.
    fn calls(rx: &mut UnboundedReceiver<Cmd>) -> Vec<(u64, Request)> {
        std::iter::from_fn(|| testing::next_call(rx)).collect()
    }

    fn to<'a>(calls: &'a [(u64, Request)], path: &str) -> &'a (u64, Request) {
        calls.iter().find(|c| c.1.path == path).unwrap_or_else(|| panic!("no {path} in {calls:?}"))
    }

    fn texts(s: State) -> Vec<String> {
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 1600.0), rune::Env::new(true, 1.0));
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    fn has(shown: &[String], words: &str) -> bool {
        shown.iter().any(|t| t.contains(words))
    }

    #[test]
    fn the_plan_its_price_and_its_renewal_come_from_the_invoice_and_its_product() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_settings_page(SettingsPage::Subscriptions);
        let first = calls(&mut rx);
        let one = json!({"id": "300", "type": 1, "status": 1, "currency": "usd", "payment_source_id": "400",
            "items": [{"plan_id": "31", "quantity": 1}, {"plan_id": "99", "quantity": 1}], "current_period_end": "2099-03-04T12:00:00+00:00"});
        s.answer_call(to(&first, ALL_SUBSCRIPTIONS).0, Ok(json!([one])), &mut tx);
        s.answer_call(to(&first, "/users/@me/billing/payment-sources").0, Ok(json!([{"id": "400", "type": 1, "brand": "visa", "last_4": "4242"}])), &mut tx);
        let credit = json!([{"subscription_plan": {"name": "Nitro Basic Monthly"}}, {"subscription_plan": {"name": "Nitro Basic Monthly"}},
            {"subscription_plan": {"name": "Nitro Yearly"}, "consumed": true}]);
        s.answer_call(to(&first, "/users/@me/applications/521842831262875670/entitlements?exclude_consumed=true").0, Ok(credit), &mut tx);
        let second = calls(&mut rx);
        let invoice = json!({"total": 999, "currency": "usd", "items": [{"subscription_plan_id": "31", "sku_id": "310",
            "unit_price": {"amount": 999, "currency": "usd", "exponent": 2}, "discounts": [{"type": 1, "amount": 250}]},
            {"subscription_plan_id": "99", "sku_id": NO_NITRO_SKU, "discounts": []}]});
        s.answer_call(to(&second, "/users/@me/billing/subscriptions/300/preview").0, Ok(invoice), &mut tx);
        let third = calls(&mut rx);
        let plans = json!([{"id": "31", "name": "Nitro Monthly", "interval": 1, "interval_count": 1}]);
        s.answer_call(to(&third, "/store/published-listings/skus/310/subscription-plans").0, Ok(plans), &mut tx);
        let none = json!([{"id": "99", "name": "None Month", "interval": 1, "interval_count": 1}]);
        s.answer_call(to(&third, &format!("/store/published-listings/skus/{NO_NITRO_SKU}/subscription-plans")).0, Ok(none), &mut tx);
        let shown = texts(s);
        for words in ["Nitro Monthly: $9.99 every month", "March 4, 2099", "$2.50", "Visa ending in 4242", "2 × Nitro Basic Monthly"] {
            assert!(has(&shown, words), "{words}: {shown:?}");
        }
        assert!(!has(&shown, "None Month") && !has(&shown, "Nitro Yearly"));
    }

    #[test]
    fn cancelling_asks_first_keeps_the_plan_when_refused_and_then_offers_to_resume() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        view::scene_subscriptions(&mut s);
        calls(&mut rx);
        s.ask_cancel("300", &mut tx);
        assert!(calls(&mut rx).is_empty(), "it asks first");
        s.submit_dialog(&mut tx);
        let (id, r) = calls(&mut rx).remove(0);
        assert_eq!((r.method, r.path.as_str(), r.body), ("PATCH", "/users/@me/billing/subscriptions/300", Some(json!({"status": 3}))));
        s.answer_call(id, Err("Invalid subscription".into()), &mut tx);
        assert_eq!(s.overlays.dialog.as_ref().unwrap().error.as_deref(), Some("Invalid subscription"));
        assert!(s.subscription("300").unwrap().may_cancel());

        s.submit_dialog(&mut tx);
        let (id, _) = calls(&mut rx).remove(0);
        s.answer_call(id, Ok(demo_subscription(json!({"status": 3}))), &mut tx);
        let sub = s.subscription("300").unwrap();
        assert!(!sub.may_cancel() && sub.may_resume());
        assert!(calls(&mut rx).iter().any(|c| c.1.path == ALL_SUBSCRIPTIONS), "the list is fetched again");

        s.ask_resume("300", &mut tx);
        s.submit_dialog(&mut tx);
        let (id, r) = calls(&mut rx).remove(0);
        assert_eq!((r.method, r.body), ("PATCH", Some(json!({"status": 1}))));
        // An answer that says otherwise isn't taken for success.
        s.overlays.toast = None;
        s.answer_call(id, Ok(demo_subscription(json!({"status": 3}))), &mut tx);
        assert!(s.overlays.toast.is_none() && !s.account.billing.away);
        s.submit_dialog(&mut tx);
        assert!(s.account.billing.away && s.overlays.dialog.is_none(), "Discord's page is offered instead");
    }

    #[test]
    fn a_refused_cancellation_offers_discords_page() {
        let mut s = State::default();
        view::scene_cancel_refused(&mut s);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 900.0), rune::Env::new(true, 1.0));
        rt.settle_all();
        rt.click("dialog-other-way");
        assert_eq!(rt.take_url_requests(), [MANAGE_PAGE]);
        assert!(rt.state.overlays.dialog.is_none() && rt.state.account.billing.away);
    }

    #[test]
    fn a_trial_is_named_only_while_its_end_is_ahead() {
        let read = |change: Value| Subscription::read(&demo_subscription(change)).unwrap();
        assert!(!read(json!({"trial_id": "9"})).in_trial());
        assert!(!read(json!({"trial_id": "9", "trial_ends_at": "2020-01-01T00:00:00+00:00"})).in_trial());
        assert!(read(json!({"trial_id": "9", "trial_ends_at": "2099-01-01T00:00:00+00:00"})).in_trial());
    }

    #[test]
    fn subscriptions_that_are_over_are_counted_and_the_last_one_shows_when_it_is_alone() {
        let read = |id: &str, status: u64, end: &str| Subscription::read(&demo_subscription(json!({"id": id, "status": status, "current_period_end": end}))).unwrap();
        let (past, later, ahead) = ("2020-01-01T00:00:00+00:00", "2021-01-01T00:00:00+00:00", "2099-01-01T00:00:00+00:00");
        let ids = |all: &[Subscription]| all.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        let mut all: Vec<Subscription> = [UNPAID, ACTIVE, PAST_DUE, CANCELED, ON_HOLD, RETRYING, PAUSED, PAUSING].iter().map(|n| read(&format!("1{n}"), *n, ahead)).collect();
        all.extend([read("20", ENDED, past), read("21", CANCELED, later)]);
        let (shown, left_out) = current(all);
        assert_eq!((ids(&shown).join(" ").as_str(), left_out), ("10 11 12 13 16 17 18 19", 2));
        let (shown, left_out) = current(vec![read("20", ENDED, past), read("21", CANCELED, later)]);
        assert_eq!((ids(&shown).join(" ").as_str(), left_out), ("21", 1));

        let mut s = State::default();
        view::scene_ended(&mut s);
        let shown = texts(s);
        for words in ["You have no current subscription", "It ended on", "Ended subscriptions not listed: 2"] {
            assert!(has(&shown, words), "{words}: {shown:?}");
        }
    }

    #[test]
    fn a_payment_without_an_amount_stays_in_the_history() {
        let mut s = State::default();
        view::scene_billing(&mut s);
        let shown = texts(s);
        assert!(has(&shown, "Server Boost Monthly") && has(&shown, "Amount unavailable"), "{shown:?}");
    }

    #[test]
    fn only_what_costs_nothing_now_can_be_changed_here() {
        let read = |change: Value| Subscription::read(&demo_subscription(change)).unwrap();
        let over = read(json!({"status": 3, "current_period_end": "2020-01-01T00:00:00+00:00"}));
        assert!(!over.may_resume(), "starting again after the end is a purchase");
        for change in [json!({"payment_gateway": 3}), json!({"payment_gateway": 4}), json!({"use_storekit_resubscribe": true})] {
            let sub = read(change);
            assert!(!sub.may_cancel() && sub.store.is_some());
        }
        for status in [0, 4, 6, 8, 9, 77] {
            let sub = read(json!({"status": status}));
            assert!(!sub.may_cancel() && !sub.may_resume(), "status {status}");
        }
        assert!(read(json!({"status": 2})).may_cancel());
    }

    #[test]
    fn payment_methods_keep_only_the_brand_and_last_four_digits() {
        let source = json!({"id": "1", "type": 1, "brand": "american_express", "last_4": "4111111111111234", "email": "ann@example.com",
            "billing_address": {"name": "Ann Example", "line_1": "1 Main Street"}});
        assert_eq!(Method::read(&source).unwrap().name, "American express ending in 1234");
        assert_eq!(Method::name(&json!({"type": 2, "email": "ann@example.com"})), "PayPal");
        assert_eq!(Method::name(&json!({"type": 99})), "Payment method");
    }

    #[test]
    fn older_payments_join_the_list_and_a_failure_keeps_it() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let page = |from: usize, n: usize| (0..n).map(|i| json!({"id": (from - i).to_string(), "description": "Nitro", "amount": 999, "currency": "usd", "status": 1})).collect::<Value>();
        s.open_settings_page(SettingsPage::Billing);
        let first = calls(&mut rx);
        s.answer_call(to(&first, "/users/@me/billing/payments?limit=20").0, Ok(page(100, PAGE)), &mut tx);
        let count = |s: &State| s.account.billing.payments.as_ref().unwrap().as_ref().unwrap().len();
        s.load_older_payments();
        s.load_older_payments();
        let (id, r) = calls(&mut rx).remove(0);
        assert_eq!(r.path, "/users/@me/billing/payments?limit=20&before=81");
        assert!(calls(&mut rx).is_empty());
        s.answer_call(id, Err("HTTP 503".into()), &mut tx);
        assert!(count(&s) == PAGE && matches!(s.account.billing.older, Older::Failed(_)));
        s.load_older_payments();
        let (id, _) = calls(&mut rx).remove(0);
        s.answer_call(id, Ok(page(80, 3)), &mut tx);
        assert!(count(&s) == PAGE + 3 && s.account.billing.older == Older::None);
    }

    #[test]
    fn coming_back_from_the_browser_fetches_everything_again() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_settings_page(SettingsPage::Billing);
        calls(&mut rx);
        s.window_focus(true);
        assert!(!calls(&mut rx).iter().any(|c| c.1.path.contains("/billing/")), "nothing was opened");
        s.open_checkout(METHODS_PAGE, &mut tx);
        s.window_focus(false);
        s.window_focus(true);
        let again = calls(&mut rx);
        to(&again, "/users/@me/billing/payment-sources");
        to(&again, "/users/@me/billing/payments?limit=20");
        s.apply_dispatch("USER_PAYMENT_SOURCES_UPDATE", &Value::Null, &mut tx);
        to(&calls(&mut rx), "/users/@me/billing/payment-sources");
    }

    #[test]
    fn an_invoice_without_an_address_is_asked_for_and_opened() {
        let mut s = State::default();
        view::scene_billing(&mut s);
        let (mut live, mut rx) = testing::state();
        live.account.billing = s.account.billing;
        live.open_settings_page(SettingsPage::Billing);
        calls(&mut rx);
        let mut rt = rune::Runtime::new(live, crate::app::view, (1040.0, 1600.0), rune::Env::new(true, 1.0));
        rt.settle_all();
        rt.click("invoice-503");
        assert_eq!(rt.take_url_requests(), ["https://example.com/a"]);
        rt.click("invoice-504");
        let waiting = calls(&mut rx);
        let id = to(&waiting, "/users/@me/billing/invoice/breakdown?payment_id=504").0;
        rt.update(|s, tx| s.answer_call(id, Ok(json!({"invoiceLink": "https://example.com/c"})), tx));
        assert_eq!(rt.take_url_requests(), ["https://example.com/c"]);
        rt.click("invoice-504");
        let (id, _) = calls(&mut rx).remove(0);
        rt.update(|s, tx| s.answer_call(id, Ok(json!({})), tx));
        assert!(rt.take_url_requests().is_empty() && rt.state.overlays.notice.is_some());
    }

    #[test]
    fn streamer_mode_hides_prices_methods_and_history() {
        for scene in [view::scene_subscriptions_hidden, view::scene_billing_hidden] {
            let mut s = State::default();
            scene(&mut s);
            let shown = texts(s);
            assert!(has(&shown, "Hidden by streamer mode"));
            for words in ["4242", "$", "€", "PayPal"] {
                assert!(!has(&shown, words), "{words}: {shown:?}");
            }
        }
    }
}
