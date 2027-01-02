//! Server Subscriptions: the tiers a server sells, and our own subscriptions to them.

use super::settings::*;
use super::*;

/// Our subscriptions to tiers, in any server.
pub(super) const OWN: &str = "/users/@me/billing/subscriptions?subscription_type=2";
const ACTIVE: u64 = 1;
const CANCELED: u64 = 3;
const ENDED: u64 = 4;

// Discord's own pages. None of these addresses is documented, so any of them may be wrong or change.
/// The server's shop, by the name of its page.
const SHOP: &str = "https://discord.com/servers/{slug}";
/// The shop inside the server, for when its page has no name.
const SHOP_INSIDE: &str = "https://discord.com/channels/{guild}/role-subscriptions";
/// The account's subscriptions and how they are paid.
const BILLING: &str = "https://discord.com/settings/subscriptions";
/// Where a server applies, agrees to terms and publishes tiers.
pub(super) const SETUP: &str = "https://discord.com/guilds/{guild}/settings/role-subscriptions";
/// The teams that own what is sold, and their payouts.
pub(super) const PAYOUTS: &str = "https://discord.com/developers/teams";

#[derive(Default)]
pub(super) struct Selling {
    /// Discord's page was opened from here, so what we show may be out of date.
    away: bool,
    /// When to load again. It waits while another page is on top.
    again_at: Option<f64>,
}

/// A tier on sale or once on sale, in its group.
pub(super) struct Tier<'a> {
    pub group: &'a Value,
    pub listing: &'a Value,
}

fn seconds(v: &Value) -> Option<i64> {
    crate::model::epoch_seconds(v.as_str()?)
}

pub(super) fn day(at: i64) -> String {
    let at = chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&chrono::Local);
    i18n::date(&at, "%B %-d, %Y")
}

pub(super) fn store_path(guild: &str) -> String {
    format!("/guilds/{guild}/role-subscriptions/settings")
}

/// Where a tier's prices are; the tier itself comes without them.
fn plans_path(listing: &Value) -> String {
    let draft = if listing["published"] == false { "?include_unpublished=true" } else { "" };
    format!("/store/published-listings/skus/{}/subscription-plans{draft}", str_of(listing, "id"))
}

/// The price of a subscription plan, if it comes with one; only in `currency` when that is given.
fn plan_price(plan: &Value, currency: Option<&str>) -> Option<String> {
    let wanted = |v: &Value| currency.is_none_or(|w| v["currency"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(w)));
    let of = |v: &Value, amount: &str| Some(i18n::money(v[amount].as_u64()?, v["exponent"].as_u64().map(|e| e as u32), v["currency"].as_str()?));
    let listed = array(&plan["prices"]["0"]["country_prices"]["prices"]).iter().find(|v| wanted(v));
    let price = listed.and_then(|v| of(v, "amount")).or_else(|| of(plan, "price").filter(|_| wanted(plan)))?;
    let words = match (plan["interval"].as_u64(), plan["interval_count"].as_u64().unwrap_or(1)) {
        (Some(1), 1) => tf!("{price} a month", price = price),
        (Some(2), 1) => tf!("{price} a year", price = price),
        (Some(3), 1) => tf!("{price} a day", price = price),
        (Some(1), n) => tf!("{price} every {n} months", price = price, n = n),
        (Some(2), n) => tf!("{price} every {n} years", price = price, n = n),
        (Some(3), n) => tf!("{price} every {n} days", price = price, n = n),
        _ => price,
    };
    Some(if plan["tax_inclusive"] == false { tf!("{price}, plus tax", price = words) } else { words })
}

fn list_at<'a>(s: &'a State, path: &str) -> &'a [Value] {
    s.admin.lists.get(path).and_then(|r| r.as_ref().ok()).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

pub(super) fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// What is known of a tier's price, without its period when there is none.
fn price(s: &State, listing: &Value, currency: Option<&str>) -> Option<String> {
    array(&listing["subscription_plans"]).iter().chain(list_at(s, &plans_path(listing))).find_map(|plan| plan_price(plan, currency))
}

/// Still waiting for the price of a tier that came without one.
fn price_loading(s: &State, listing: &Value) -> bool {
    price(s, listing, None).is_none() && !s.admin.lists.contains_key(&plans_path(listing))
}

pub(super) fn price_words(s: &State, listing: &Value) -> String {
    price(s, listing, None).unwrap_or_else(|| if price_loading(s, listing) { tr("Loading the price…") } else { tr("Discord gave no price for this tier.") }.to_owned())
}

impl State {
    /// The way in for members who can't open any other server setting.
    pub(super) fn subscription_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        if !self.guilds.info(guild).is_some_and(|i| i.subscriptions) {
            return;
        }
        let g = guild.to_owned();
        items.push(MenuItem::new(tr("Server Subscriptions"), move |s, tx| {
            s.open_settings(&g, Tab::Subscriptions, tx);
            s.settings.list_open = false;
        }));
    }

    /// The server's tiers. Drafts come only to administrators, on the page that manages them.
    pub(super) fn tiers_path(&self, guild: &str) -> String {
        let drafts = self.admin.tab == Tab::Monetization && self.powers(guild) & perm::ADMINISTRATOR != 0;
        format!("/guilds/{guild}/role-subscriptions/group-listings{}", if drafts { "?include_draft_listings=true" } else { "" })
    }

    pub(super) fn load_tiers(&mut self) {
        let path = self.tiers_path(&self.admin.guild);
        self.call(Request::get(path.clone()), move |s, result, _| {
            let result = match result {
                // A server that never sold anything has no list.
                Err(e) if e.starts_with("HTTP 404") => Ok(json!([])),
                r => r,
            };
            s.admin.lists.insert(path.clone(), result);
            let bare: Vec<String> = tiers(s, &path).iter().filter(|t| !array(&t.listing["subscription_plans"]).iter().any(|p| plan_price(p, None).is_some())).map(|t| plans_path(t.listing)).collect();
            for plans in bare {
                s.load_list(plans);
            }
        });
    }

    pub(super) fn load_subscriptions(&mut self) {
        let guild = self.admin.guild.clone();
        self.load_list(format!("/guilds/{guild}"));
        self.load_list(store_path(&guild));
        self.load_list(OWN);
        self.load_tiers();
    }

    fn selling_open(&self) -> bool {
        self.selling_under() && self.overlays.pages.last().is_some_and(|p| p.kind == dialog::PageKind::ServerSettings)
    }

    /// One of the pages is open, maybe with another one over it.
    fn selling_under(&self) -> bool {
        matches!(self.admin.tab, Tab::Subscriptions | Tab::Monetization) && self.overlays.pages.iter().any(|p| p.kind == dialog::PageKind::ServerSettings)
    }

    /// Loads the page again, now or once it is on top.
    fn reload_selling(&mut self) {
        let open = self.selling_open();
        self.admin.selling.again_at = (!open && self.selling_under()).then_some(self.now);
        if open {
            match self.admin.tab {
                Tab::Monetization => self.load_monetization(),
                _ => self.load_subscriptions(),
            }
        }
    }

    /// The window is in front again, maybe after paying or setting something up in the browser.
    pub(in crate::app) fn selling_returned(&mut self) {
        if std::mem::take(&mut self.admin.selling.away) {
            self.reload_selling();
        }
    }

    pub(super) fn selling_dispatch(&mut self, kind: &str, tx: &mut Tx) {
        if kind == "USER_SUBSCRIPTIONS_UPDATE" && self.selling_under() {
            // Paying for something sends a few of these.
            self.admin.selling.again_at = Some(self.now + 1.0);
            tx.wake_after(std::time::Duration::from_secs(1));
        }
    }

    pub(super) fn selling_tick(&mut self, tx: &mut Tx) {
        let Some(at) = self.admin.selling.again_at else { return };
        if !self.selling_under() {
            self.admin.selling.again_at = None;
        } else if self.selling_open() {
            if self.now < at {
                return tx.wake_after(std::time::Duration::from_secs_f64(at - self.now));
            }
            self.reload_selling();
        }
    }

    /// Paying and setting up happen on Discord's own pages.
    pub(super) fn open_official(&mut self, url: &str, tx: &mut Tx) {
        if tx.open_url(url).is_ok() {
            self.admin.selling.away = true;
        } else {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }

    /// Asks Discord to cancel or resume, and believes only what it answers.
    fn change_subscription(&mut self, id: &str, status: u64, done: String) {
        self.submit_call(Request::patch(format!("/users/@me/billing/subscriptions/{id}"), json!({"status": status})), move |s, answer, _| {
            if answer["status"] == status {
                s.toast(done);
            } else {
                s.overlays.notice = Some(tr("Discord didn't confirm the change. This page shows what it says now.").into());
            }
            s.load_list(OWN);
        });
    }

    fn ask_cancel_subscription(&mut self, id: &str, tier: &str, tx: &mut Tx) {
        let end = list_at(self, OWN).iter().find(|o| o["id"] == id).and_then(|o| seconds(&o["current_period_end"]));
        let ask = match end {
            Some(at) => tf!("You keep {tier} and its benefits until {when}. Then they end and you aren't charged again. Until that day you can resume.", tier = tier, when = day(at)),
            None => tf!("You keep {tier} and its benefits until the time you already paid for runs out. Discord didn't say which day that is. You aren't charged again.", tier = tier),
        };
        let (id, done) = (id.to_owned(), tf!("{tier} was cancelled", tier = tier));
        self.open_dialog(Dialog::confirm(tr("Cancel subscription"), ask, tr("Cancel subscription"), move |s, _, _| s.change_subscription(&id, CANCELED, done.clone())), tx);
    }

    fn ask_resume(&mut self, id: &str, tier: &str, price: &str, tx: &mut Tx) {
        let end = list_at(self, OWN).iter().find(|o| o["id"] == id).and_then(|o| seconds(&o["current_period_end"]));
        let ask = match end {
            Some(at) => tf!("{tier} no longer ends on {when}. It renews then and you pay for it as before: {price}", tier = tier, when = day(at), price = price),
            None => tf!("{tier} no longer ends. It renews and you pay for it as before: {price}", tier = tier, price = price),
        };
        let (id, done) = (id.to_owned(), tf!("{tier} will renew", tier = tier));
        self.open_dialog(Dialog::new(tr("Resume subscription"), tr("Resume"), vec![Field::note(ask)], move |s, _, _| s.change_subscription(&id, ACTIVE, done.clone())), tx);
    }
}

/// The tiers in the list at `path`, without the deleted ones.
pub(super) fn tiers<'a>(s: &'a State, path: &str) -> Vec<Tier<'a>> {
    let groups = list_at(s, path).iter();
    groups.flat_map(|group| array(&group["subscription_listings"]).iter().filter(|l| l["id"].is_string() && l["soft_deleted"] != true).map(move |listing| Tier { group, listing })).collect()
}

/// Whether one of a subscription's `items` is for a tier.
fn covers(items: &Value, listing: &Value) -> bool {
    let plans = array(&listing["subscription_plans"]);
    array(items).iter().any(|i| i["plan_id"].is_string() && plans.iter().any(|p| p["id"] == i["plan_id"]))
}

/// Our subscription to a tier, while it lasts.
fn own<'a>(s: &'a State, listing: &Value) -> Option<&'a Value> {
    list_at(s, OWN).iter().find(|o| o["status"] != ENDED && covers(&o["items"], listing))
}

// What is on screen

/// What stands in for a part that is on its way or was refused.
pub(super) fn missing(s: &State, path: &str, p: &Pal, again: fn(&mut State)) -> Option<El> {
    let note = waiting(s, path, p)?;
    let refused = s.admin.lists.contains_key(path);
    Some(
        col()
            .w_full()
            .gap(sc(10.0))
            .child(note)
            .children(refused.then(|| row().child(button(format!("retry-{path}"), tr("Retry"), Tone::Plain, p, move |s, _| again(s))))),
    )
}

pub(super) fn wrapped(list: impl IntoIterator<Item = El>) -> El {
    row().w_full().flex_wrap().gap(sc(8.0)).children(list)
}

pub(super) fn badge(words: &str, color: Color, p: &Pal) -> El {
    el().px(sc(8.0)).py(sc(3.0)).radius(control_radius()).fill(p.panel).child(text(words.to_owned()).font(style(12.0, 600.0)).color(color))
}

/// A tier's picture, name, badge and price.
pub(super) fn tier_head(s: &State, listing: &Value, mark: Option<El>, p: &Pal) -> El {
    let (app, asset) = (str_of(listing, "application_id"), str_of(&listing["image_asset"], "id"));
    let picture = (!app.is_empty() && !asset.is_empty()).then(|| {
        let url = format!("https://cdn.discordapp.com/app-assets/{app}/store/{asset}.png?size=128");
        let frame = el().size(sc(56.0), sc(56.0)).radius(control_radius());
        let frame = match s.assets.images.get(&url) {
            Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fill),
            None => frame.fill(p.hover),
        };
        composing::emoji::wanting(frame, url)
    });
    row()
        .w_full()
        .gap(sc(12.0))
        .center_y()
        .children(picture)
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(4.0))
                .child(text(str_of(listing, "name").to_owned()).font(style(16.0, 600.0)).color(p.text).w_full().wrap())
                .child(text(price_words(s, listing)).font(style(14.0, 500.0)).color(p.body).w_full().wrap())
                .children(mark.map(|m| row().child(m))),
        )
}

/// One thing a tier brings, with room for a button after it.
pub(super) fn benefit(s: &State, group: &Value, b: &Value, p: &Pal) -> El {
    let channel = (b["ref_type"] == 1).then(|| str_of(b, "ref_id")).filter(|id| !id.is_empty()).map(|id| {
        let sent = array(&group["benefit_channels"]).iter().find(|c| c["id"] == id).map(|c| str_of(c, "name").to_owned());
        let name = sent.or_else(|| s.channel(id).map(|c| c.title())).unwrap_or_else(|| tr("a channel you can't see").to_owned());
        format!("#{name}")
    });
    let about = str_of(b, "description").trim();
    let hint: Vec<String> = channel.into_iter().chain((!about.is_empty()).then(|| about.to_owned())).collect();
    let mark = match b["emoji_name"].as_str().filter(|e| !e.is_empty() && b["emoji_id"].is_null()) {
        Some(emoji) => text(emoji.to_owned()).font(style(16.0, 400.0)).color(p.text),
        None => text("•").font(style(16.0, 700.0)).color(p.muted),
    };
    row().w_full().gap(sc(10.0)).child(el().w(sc(22.0)).child(mark)).child(
        col()
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .child(text(str_of(b, "name").to_owned()).font(style(14.0, 500.0)).color(p.text).w_full().wrap())
            .children((!hint.is_empty()).then(|| para(hint.join(" · "), p))),
    )
}

pub(super) fn benefits_of(listing: &Value) -> &[Value] {
    array(&listing["role_benefits"]["benefits"])
}

/// The store that bills a subscription when Discord doesn't, and where it has to be changed.
fn elsewhere(own: &Value) -> Option<&'static str> {
    match own["payment_gateway"].as_u64() {
        Some(3 | 9) => Some(tr("You pay for this through Apple. Change or cancel it in your Apple subscriptions.")),
        Some(4) => Some(tr("You pay for this through Google Play. Change or cancel it in your Google Play subscriptions.")),
        _ => None,
    }
}

fn shop_url(s: &State, guild: &str) -> String {
    let settings = s.admin.lists.get(&store_path(guild)).and_then(|r| r.as_ref().ok());
    match settings.and_then(|v| v["store_page_slug"].as_str()).filter(|slug| !slug.is_empty()) {
        Some(slug) => SHOP.replace("{slug}", &crate::model::percent_encode(slug)),
        None => SHOP_INSIDE.replace("{guild}", guild),
    }
}

/// How our subscription stands, and what can be done about it.
fn own_state(s: &State, guild: &str, tier: &Tier, own: &Value, p: &Pal) -> El {
    // Nothing is said about a status we don't know.
    let status = own["status"].as_u64().unwrap_or(u64::MAX);
    let end = seconds(&own["current_period_end"]);
    let (id, name) = (str_of(own, "id").to_owned(), str_of(tier.listing, "name").to_owned());
    let mut lines = Vec::new();
    match (status, end) {
        (ACTIVE, Some(at)) => {
            let next = &own["renewal_mutations"]["items"];
            let other = tiers(s, &s.tiers_path(guild)).into_iter().find(|t| !covers(next, tier.listing) && covers(next, t.listing));
            lines.push(match other {
                Some(t) => tf!("Changes to {tier} on {when}.", tier = str_of(t.listing, "name"), when = day(at)),
                None => tf!("Renews on {when}.", when = day(at)),
            });
        }
        (CANCELED, Some(at)) => lines.push(tf!("Cancelled. You keep it until {when}.", when = day(at))),
        (CANCELED, None) => lines.push(tr("Cancelled. You keep it until its paid time runs out.").into()),
        (0 | 2 | 6 | 7, _) => lines.push(tr("Discord couldn't collect the payment. Check how you pay on Discord's page, or you may lose this tier.").into()),
        (8, _) => lines.push(tr("Paused.").into()),
        (9, Some(at)) => lines.push(tf!("Pauses on {when}.", when = day(at))),
        _ => {}
    }
    lines.extend(seconds(&own["trial_ends_at"]).filter(|at| *at > chrono::Utc::now().timestamp()).map(|at| tf!("Free trial until {when}.", when = day(at))));
    let store = elsewhere(own);
    lines.extend(store.map(str::to_owned));
    let mut tools = Vec::new();
    if store.is_none() {
        if matches!(status, 0 | 2 | 6 | 7) {
            tools.push(button(format!("tier-pay-{id}"), tr("Open billing on Discord"), Tone::Primary, p, |s, tx| s.open_official(BILLING, tx)));
        }
        if status == CANCELED {
            // Resuming agrees to a price, so it takes the one in the currency we are billed in.
            if let Some(price) = price(s, tier.listing, own["currency"].as_str()) {
                let (id, name) = (id.clone(), name.clone());
                tools.push(button(format!("tier-resume-{id}"), tr("Resume"), Tone::Primary, p, move |s, tx| s.ask_resume(&id, &name, &price, tx)));
            } else if !price_loading(s, tier.listing) {
                lines.push(tr("The price it renews at isn't known here, so resume it on Discord's page.").into());
                tools.push(button(format!("tier-resume-web-{id}"), tr("Resume on Discord"), Tone::Primary, p, |s, tx| s.open_official(BILLING, tx)));
            }
        } else {
            tools.push(button(format!("tier-cancel-{id}"), tr("Cancel subscription"), Tone::Plain, p, move |s, tx| s.ask_cancel_subscription(&id, &name, tx)));
        }
    }
    col().w_full().gap(sc(8.0)).children(lines.into_iter().map(|l| para(l, p))).children((!tools.is_empty()).then(|| wrapped(tools)))
}

fn tier_card(s: &State, guild: &str, tier: &Tier, open: bool, p: &Pal) -> El {
    let listing = tier.listing;
    let id = str_of(listing, "id").to_owned();
    let mine = own(s, listing);
    let about = str_of(listing, "description").trim();
    let benefits = benefits_of(listing);
    let out = card(p)
        .key(format!("tier-{id}"))
        .padding(sc(16.0))
        .gap(sc(12.0))
        .child(tier_head(s, listing, mine.map(|_| badge(tr("Subscribed"), p.green, p)), p))
        .children((!about.is_empty()).then(|| text(about.to_owned()).font(style(14.0, 400.0)).color(p.body).w_full().wrap()))
        .children((!benefits.is_empty()).then(|| part(tr("Benefits"), "", p, col().w_full().gap(sc(8.0)).children(benefits.iter().map(|b| benefit(s, tier.group, b, p))))));
    if let Some(mine) = mine {
        return out.child(divider(p.selected)).child(own_state(s, guild, tier, mine, p));
    }
    // Unknown until our own list is here, and another press could pay twice.
    let known = matches!(s.admin.lists.get(OWN), Some(Ok(_)));
    let url = shop_url(s, guild);
    out.child(row().child(locked(button(format!("tier-subscribe-{id}"), tr("Subscribe on Discord"), Tone::Primary, p, move |s, tx| s.open_official(&url, tx)), !open || !known)))
}

pub(super) fn view(s: &State, guild: &str, p: &Pal) -> El {
    let path = s.tiers_path(guild);
    let out = sheet().child(title(tr("Server Subscriptions"), p)).child(para(tr("Support this server with a monthly subscription and get what its tiers offer."), p));
    if let Some(note) = missing(s, &path, p, State::load_subscriptions) {
        return out.child(note);
    }
    // An archived tier stays with those who have it.
    let list: Vec<Tier> = tiers(s, &path).into_iter().filter(|t| own(s, t.listing).is_some() || t.listing["published"] != false && t.listing["archived"] != true).collect();
    if list.is_empty() {
        return out.child(para(tr("This server sells no subscriptions."), p));
    }
    let server = format!("/guilds/{guild}");
    // Until the server is here, whether it sells isn't known.
    let sells = s.admin.lists.get(&server).and_then(|r| r.as_ref().ok()).map(|g| has_feature(g, "ROLE_SUBSCRIPTIONS_AVAILABLE_FOR_PURCHASE"));
    let open = sells == Some(true);
    let unsure = missing(s, &server, p, |s| s.load_list(format!("/guilds/{}", s.admin.guild)));
    let about = s.admin.lists.get(&store_path(guild)).and_then(|r| r.as_ref().ok()).map_or("", |v| str_of(v, "description")).trim();
    let refused = matches!(s.admin.lists.get(OWN), Some(Err(_))).then(|| missing(s, OWN, p, |s| s.load_list(OWN))).flatten();
    out.children((!about.is_empty()).then(|| text(about.to_owned()).font(style(14.0, 400.0)).color(p.body).w_full().wrap()))
        .children(refused.map(|note| part(tr("Your subscriptions"), "", p, note)))
        .children(unsure.map(|note| part(tr("New subscriptions"), "", p, note)))
        .children((sells == Some(false)).then(|| lock_note(tr("This server isn't taking new subscriptions now."), p)))
        .child(col().w_full().gap(sc(12.0)).children(list.iter().map(|t| tier_card(s, guild, t, open, p))))
        .children(open.then(|| para(tr("Subscribing and changing tiers happen on Discord's page in your browser. What you have shows here when you come back."), p)))
}

// Scenes

pub(super) fn in_days(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days)).to_rfc3339()
}

/// Three tiers as Discord lists them: on sale, on sale, and a draft.
pub(super) fn sample(drafts: bool) -> Value {
    let plan = |id: &str, amount: u64| {
        json!([{"id": id, "name": "Monthly", "interval": 1, "interval_count": 1, "tax_inclusive": true, "sku_id": "0",
        "prices": {"0": {"country_prices": {"country_code": "US", "prices": [{"currency": "usd", "amount": amount, "exponent": 2}]}}}}])
    };
    let of = |id: &str, name: &str, about: &str, plans: Value, published: bool, benefits: Value| {
        json!({"id": id, "application_id": "500", "name": name, "description": about, "image_asset": null, "subscription_plans": plans,
        "published": published, "soft_deleted": false, "archived": false, "role_id": "6", "role_benefits": {"sku_id": id, "benefits": benefits}})
    };
    let mut list = vec![
        of("801", "Friend of the Club", "Help pay for the build machines.", plan("p1", 299), true, json!([
            {"name": "The lounge", "description": "Chat with the people who run the club.", "emoji_name": "🛋️", "emoji_id": null, "ref_type": 1, "ref_id": "22"},
            {"name": "Our thanks", "description": "", "emoji_name": null, "emoji_id": null, "ref_type": 2, "ref_id": null}])),
        of("802", "Patron of the Northern Shader Archive and Render Farm", "Everything before, and a say in what we teach next.", plan("p2", 149_900), true, json!([
            {"name": "Monthly workshop", "description": "Two hours with questions, recorded for later.", "emoji_name": "🎨", "emoji_id": null, "ref_type": 2, "ref_id": null}])),
    ];
    if drafts {
        list.push(of("803", "Founders", "Not ready yet.", plan("p3", 999), false, json!([])));
    }
    json!([{"id": "800", "guild_id": "100", "application_id": "500", "name": "Membership", "description": "", "subscription_listings": list, "benefit_channels": [{"id": "22", "name": "random"}]}])
}

/// The page as a member without any permission sees it. `own` is their subscription.
fn scene_with(s: &mut State, own: Value) {
    scene_restricted(s, Tab::Subscriptions, 0);
    if let Some(Ok(server)) = s.admin.lists.get_mut("/guilds/100") {
        server["features"] = json!(["ROLE_SUBSCRIPTIONS_ENABLED", "ROLE_SUBSCRIPTIONS_AVAILABLE_FOR_PURCHASE"]);
    }
    s.admin.lists.insert(s.tiers_path("100"), Ok(sample(false)));
    s.admin.lists.insert(store_path("100"), Ok(json!({"guild_id": "100", "description": "Rune Club runs on what its members give.", "store_page_slug": "rune-club-100"})));
    s.admin.lists.insert(OWN.into(), Ok(own));
}

fn mine(status: u64, gateway: u64) -> Value {
    json!([{"id": "70", "type": 2, "status": status, "payment_gateway": gateway, "currency": "usd", "current_period_end": in_days(12), "items": [{"id": "1", "quantity": 1, "plan_id": "p1"}]}])
}

pub(in crate::app) fn scene_subscribed(s: &mut State) {
    scene_with(s, mine(ACTIVE, 1));
}

pub(in crate::app) fn scene_available(s: &mut State) {
    scene_with(s, json!([]));
}

pub(in crate::app) fn scene_cancelled(s: &mut State) {
    scene_with(s, mine(CANCELED, 1));
}

/// Cancelled, and Discord gave no price for the tier.
pub(in crate::app) fn scene_no_price(s: &mut State) {
    scene_cancelled(s);
    let mut list = sample(false);
    let tier = &mut list[0]["subscription_listings"][0];
    tier["subscription_plans"] = json!([{"id": "p1", "interval": 1, "interval_count": 1}]);
    s.admin.lists.insert(plans_path(tier), Ok(json!([])));
    s.admin.lists.insert(s.tiers_path("100"), Ok(list));
}

/// The tiers came, but not whether the server sells them now.
pub(in crate::app) fn scene_unsure(s: &mut State) {
    scene_available(s);
    s.admin.lists.insert("/guilds/100".into(), Err("HTTP 503: upstream connect error".into()));
}

pub(in crate::app) fn scene_unpaid(s: &mut State) {
    scene_with(s, mine(2, 1));
}

/// Paid through Apple, in a server that stopped selling.
pub(in crate::app) fn scene_elsewhere(s: &mut State) {
    scene_with(s, mine(ACTIVE, 3));
    if let Some(Ok(server)) = s.admin.lists.get_mut("/guilds/100") {
        server["features"] = json!(["ROLE_SUBSCRIPTIONS_ENABLED"]);
    }
}

pub(in crate::app) fn scene_empty(s: &mut State) {
    scene_available(s);
    s.admin.lists.insert(s.tiers_path("100"), Ok(json!([])));
}

pub(in crate::app) fn scene_loading(s: &mut State) {
    scene_available(s);
    s.admin.lists.clear();
}

pub(in crate::app) fn scene_error(s: &mut State) {
    scene_available(s);
    s.admin.lists.insert(s.tiers_path("100"), Err("HTTP 503: upstream connect error".into()));
}

/// The tiers came, but not what we subscribe to.
pub(in crate::app) fn scene_unknown(s: &mut State) {
    scene_available(s);
    s.admin.lists.insert(OWN.into(), Err("HTTP 503: upstream connect error".into()));
}

pub(in crate::app) fn scene_cancel(s: &mut State) {
    scene_subscribed(s);
    s.ask_cancel_subscription("70", "Friend of the Club", &mut Tx::default());
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;
    use crate::app::rest::testing as calls;
    use crate::worker::Cmd;
    use tokio::sync::mpsc::UnboundedReceiver;

    pub fn runtime(scene: fn(&mut State)) -> (rune::Runtime<State>, UnboundedReceiver<Cmd>) {
        let (mut s, rx) = calls::state();
        scene(&mut s);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 3000.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        (rt, rx)
    }

    pub fn settle(rt: &mut rune::Runtime<State>) {
        for _ in 0..3 {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
    }

    pub fn find(rt: &rune::Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key))
    }

    pub fn says(rt: &rune::Runtime<State>, words: &str) -> bool {
        rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(words)))
    }

    /// The paths asked for since the last look.
    pub fn asked(rx: &mut UnboundedReceiver<Cmd>) -> Vec<String> {
        std::iter::from_fn(|| calls::next_call(rx)).map(|c| c.1.path).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::testing::*;
    use super::*;

    #[test]
    fn a_member_sees_tiers_prices_benefits_and_their_own() {
        let (rt, _rx) = runtime(scene_subscribed);
        for words in ["Friend of the Club", "2.99 USD a month", "1,499.00 USD a month", "#random", "Monthly workshop", "Subscribed", "Renews on"] {
            assert!(says(&rt, words), "{words}");
        }
        assert!(find(&rt, "tier-cancel-70").is_some() && find(&rt, "tier-subscribe-801").is_none() && find(&rt, "tier-subscribe-802").is_some());
        assert!(find(&rt, "server-tab-Monetization").is_none(), "creator tools are for those who manage the server");
    }

    #[test]
    fn prices_are_asked_for_where_the_list_leaves_them_out() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_available(&mut s);
        s.load_tiers();
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/guilds/100/role-subscriptions/group-listings");
        let mut list = sample(false);
        list[0]["subscription_listings"][0]["subscription_plans"] = json!([{"id": "p1", "interval": 1, "interval_count": 1}]);
        s.answer_call(id, Ok(list), &mut tx);
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/store/published-listings/skus/801/subscription-plans");
        assert!(asked(&mut rx).is_empty(), "the other tier came with its price");
        let words = |s: &State| price_words(s, tiers(s, &s.tiers_path("100"))[0].listing);
        assert_eq!(words(&s), "Loading the price…");
        s.answer_call(id, Ok(json!([{"id": "p1", "interval": 1, "interval_count": 3, "currency": "jpy", "price": 1500, "tax_inclusive": false}])), &mut tx);
        assert_eq!(words(&s), "1,500 JPY every 3 months, plus tax");
    }

    #[test]
    fn cancelling_says_until_when_and_trusts_only_discords_answer() {
        for answer in [json!({"id": "70", "status": 3}), Value::Null] {
            let (mut rt, mut rx) = runtime(scene_cancel);
            let ends = day(chrono::Utc::now().timestamp() + 12 * 86400);
            assert!(says(&rt, &format!("until {ends}")));
            rt.click("dialog-submit");
            let (id, r) = calls::next_call(&mut rx).unwrap();
            assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PATCH", "/users/@me/billing/subscriptions/70", json!({"status": 3})));
            rt.update(|s, tx| s.answer_call(id, Err("no".into()), tx));
            assert!(rt.state.overlays.dialog.is_some(), "a refusal stays in the question");
            rt.click("dialog-submit");
            let (id, _) = calls::next_call(&mut rx).unwrap();
            let sure = !answer.is_null();
            rt.update(|s, tx| s.answer_call(id, Ok(answer), tx));
            assert_eq!((rt.state.overlays.toast.is_some(), rt.state.overlays.notice.is_some()), (sure, !sure));
            assert_eq!(asked(&mut rx), [OWN]);
        }
    }

    #[test]
    fn a_cancelled_tier_can_be_resumed_knowing_what_it_costs() {
        let (mut rt, mut rx) = runtime(scene_cancelled);
        assert!(says(&rt, "You keep it until") && find(&rt, "tier-cancel-70").is_none());
        rt.click("tier-resume-70");
        settle(&mut rt);
        assert!(says(&rt, "you pay for it as before: 2.99 USD a month") && asked(&mut rx).is_empty());
        rt.click("dialog-submit");
        assert_eq!(calls::next_call(&mut rx).unwrap().1.body.unwrap(), json!({"status": 1}));
    }

    #[test]
    fn resuming_waits_for_the_price_or_happens_on_discords_page() {
        let (mut rt, mut rx) = runtime(scene_no_price);
        assert!(find(&rt, "tier-resume-70").is_none());
        rt.click("tier-resume-web-70");
        assert_eq!(rt.take_url_requests(), [BILLING]);
        assert!(asked(&mut rx).is_empty());
        rt.update(|s, _| s.admin.lists.retain(|path, _| !path.starts_with("/store/")));
        settle(&mut rt);
        assert!(says(&rt, "Loading the price…") && find(&rt, "tier-resume-70").is_none() && find(&rt, "tier-resume-web-70").is_none());
        // A price in another currency than the one we are billed in isn't ours.
        let (mut rt, _rx) = runtime(scene_cancelled);
        rt.update(|s, _| {
            let Some(Ok(own)) = s.admin.lists.get_mut(OWN) else { panic!() };
            own[0]["currency"] = "eur".into();
        });
        settle(&mut rt);
        assert!(find(&rt, "tier-resume-70").is_none() && find(&rt, "tier-resume-web-70").is_some());
    }

    #[test]
    fn nothing_is_sold_before_the_server_is_known_to_sell() {
        let (mut rt, mut rx) = runtime(scene_unsure);
        assert!(find(&rt, "tier-subscribe-801").unwrap().disabled && !says(&rt, "isn't taking new subscriptions"));
        rt.click("retry-/guilds/100");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(json!({"id": "100", "features": ["ROLE_SUBSCRIPTIONS_AVAILABLE_FOR_PURCHASE"]})), tx));
        settle(&mut rt);
        assert!(!find(&rt, "tier-subscribe-801").unwrap().disabled);
    }

    #[test]
    fn what_another_store_bills_is_changed_there_and_nothing_new_is_sold() {
        let (rt, _rx) = runtime(scene_elsewhere);
        assert!(says(&rt, "through Apple") && find(&rt, "tier-cancel-70").is_none());
        assert!(says(&rt, "isn't taking new subscriptions") && find(&rt, "tier-subscribe-802").unwrap().disabled);
        let (rt, _rx) = runtime(scene_unknown);
        assert!(find(&rt, "tier-subscribe-801").unwrap().disabled, "we may have it already");
    }

    #[test]
    fn paying_happens_on_discords_page_and_coming_back_reloads() {
        let (mut rt, mut rx) = runtime(scene_available);
        rt.update(|s, _| s.window_focus(true));
        assert!(asked(&mut rx).is_empty());
        rt.click("tier-subscribe-801");
        assert_eq!(rt.take_url_requests(), [SHOP.replace("{slug}", "rune-club-100")]);
        assert!(asked(&mut rx).is_empty(), "no payment is sent from here");
        rt.update(|s, _| s.window_focus(true));
        let all = asked(&mut rx);
        assert!(all.iter().any(|p| p == OWN) && all.iter().any(|p| p.ends_with("/group-listings")), "{all:?}");
        rt.update(|s, _| s.window_focus(true));
        assert!(asked(&mut rx).is_empty(), "it was taken in already");
    }

    #[test]
    fn only_servers_that_sell_offer_it_in_their_menu() {
        let (mut s, _rx) = calls::state();
        super::super::testing::with_role(&mut s, 0);
        let offered = |s: &State| {
            let mut items = Vec::new();
            s.admin_guild_items("100", &mut items);
            items.iter().any(|i| i.label() == "Server Subscriptions")
        };
        assert!(!offered(&s));
        let changed = json!({"id": "100", "owner_id": "9", "features": ["ROLE_SUBSCRIPTIONS_ENABLED"]});
        s.apply_guild_update(crate::guild::parse_dispatch("GUILD_UPDATE", &changed, "1").unwrap());
        assert!(offered(&s));
    }

    #[test]
    fn a_change_reported_by_discord_reloads_once() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_available(&mut s);
        for _ in 0..2 {
            s.admin_dispatch("USER_SUBSCRIPTIONS_UPDATE", &Value::Null, &mut tx);
        }
        s.now += 2.0;
        s.admin_tick(&mut tx);
        s.admin_tick(&mut tx);
        assert_eq!(asked(&mut rx).iter().filter(|p| *p == OWN).count(), 1);
    }

    #[test]
    fn a_change_under_another_page_is_taken_in_once_that_one_closes() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_available(&mut s);
        s.admin.selling.away = true;
        s.open_page("Over it", |_, _| el());
        s.window_focus(true);
        s.admin_dispatch("USER_SUBSCRIPTIONS_UPDATE", &Value::Null, &mut tx);
        s.now += 2.0;
        s.admin_tick(&mut tx);
        assert!(asked(&mut rx).is_empty());
        s.close_page();
        s.admin_tick(&mut tx);
        s.admin_tick(&mut tx);
        assert_eq!(asked(&mut rx).iter().filter(|p| *p == OWN).count(), 1);
    }
}
