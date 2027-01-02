//! Monetization: whether the server may sell, its shop page, and the tiers it sells. Agreeing to
//! terms, going on sale and being paid happen on Discord's own pages.

use super::settings::*;
use super::subscriptions::*;
use super::*;

const PRICES: &str = "/store/price-tiers?price_tier_type=1";

fn requirements_path(guild: &str) -> String {
    format!("/guilds/{guild}/creator-monetization/requirements")
}

fn restrictions_path(guild: &str) -> String {
    format!("/guilds/{guild}/creator-monetization/restrictions")
}

/// The shop page's settings as the form holds them: the colour is written in hex.
pub(super) fn store_base(mut settings: Value) -> Value {
    if let Some(color) = settings["store_page_primary_color"].as_u64() {
        settings["store_page_primary_color"] = format!("#{color:06x}").into();
    }
    settings
}

/// The form's changes as Discord takes them.
pub(super) fn store_body(mut changes: serde_json::Map<String, Value>) -> Result<serde_json::Map<String, Value>, (&'static str, String)> {
    let count = |key: &str| changes.get(key).and_then(Value::as_str).map_or(0, |t| t.chars().count());
    if count("description") > 1500 {
        return Err(("description", tf!("Use at most {most} characters.", most = 1500)));
    }
    if changes.get("store_page_trailer_url").and_then(Value::as_str).is_some_and(|u| !u.starts_with("https://")) || count("store_page_trailer_url") > 8192 {
        return Err(("store_page_trailer_url", tr("Write a YouTube link that starts with https://").into()));
    }
    if let Some(hex) = changes.get("store_page_primary_color").and_then(Value::as_str) {
        let color = people::profile::parse_color(hex).ok_or_else(|| ("store_page_primary_color", tr("Write the colour as # and six hex digits.").to_owned()))?;
        changes.insert("store_page_primary_color".into(), color.into());
    }
    Ok(changes)
}

/// One tier and its address, for changing it.
#[derive(Clone)]
struct Place {
    id: String,
    path: String,
    name: String,
}

impl State {
    fn owns_server(&self, guild: &str) -> bool {
        self.guilds.info(guild).and_then(|i| i.owner_id.as_deref()).is_some_and(|o| self.is_me(o))
    }

    pub(super) fn load_monetization(&mut self) {
        let guild = self.admin.guild.clone();
        self.load_list(format!("/guilds/{guild}"));
        self.load_list(store_path(&guild));
        self.load_list(restrictions_path(&guild));
        if self.owns_server(&guild) {
            self.load_list(requirements_path(&guild));
        }
        self.load_tiers();
    }

    fn tier_changed(&mut self, done: &str) {
        self.toast(done);
        self.load_tiers();
    }

    fn change_tier(&mut self, place: &Place, body: Value) {
        self.submit_call(Request::patch(place.path.clone(), body), |s, _, _| s.tier_changed(tr("Saved")));
    }

    /// Changes a tier's benefits. Discord takes only the whole list, so it is fetched again first
    /// to keep what others changed; `change` says whether it still fits that list.
    fn change_benefits(&mut self, place: Place, change: impl FnOnce(&mut Vec<Value>) -> bool + 'static) {
        if let Some(d) = &mut self.overlays.dialog {
            d.busy = true;
        }
        self.call(Request::get(self.tiers_path(&self.admin.guild)), move |s, result, _| {
            // Closed meanwhile: nothing is to be changed any more.
            if !s.overlays.dialog.as_ref().is_some_and(|d| d.busy) {
                return;
            }
            let groups = match result {
                Ok(groups) => groups,
                Err(e) => return s.dialog_error(e),
            };
            let listing = array(&groups).iter().flat_map(|g| array(&g["subscription_listings"])).find(|l| l["id"] == place.id.as_str() && l["soft_deleted"] != true);
            let now = listing.and_then(|l| l["role_benefits"]["benefits"].as_array()).cloned();
            let changed = now.and_then(|mut list| change(&mut list).then_some(list));
            match changed {
                Some(list) => s.change_tier(&place, json!({"benefits": list})),
                None => {
                    s.overlays.dialog = None;
                    s.overlays.notice = Some(tf!("{tier} was changed by someone else meanwhile. Look at it again and repeat what you wanted to do.", tier = place.name));
                    s.load_tiers();
                }
            }
        });
    }

    fn ask_group_text(&mut self, group: &Value, tx: &mut Tx) {
        let path = format!("/guilds/{}/role-subscriptions/group-listings/{}", self.admin.guild, str_of(group, "id"));
        let fields = vec![Field::area("description", tr("Description"), str_of(group, "description").trim())];
        self.open_dialog(Dialog::new(tr("Describe these tiers"), tr("Save"), fields, move |s, v, _| {
            let text = v.text("description");
            if text.chars().count() > 1500 {
                return s.dialog_error(tf!("Use at most {most} characters.", most = 1500));
            }
            s.submit_call(Request::patch(path.clone(), json!({"description": text})), |s, _, _| s.tier_changed(tr("Saved")));
        }), tx);
    }

    fn ask_tier_text(&mut self, place: Place, about: &str, tx: &mut Tx) {
        let fields = vec![Field::text("name", tr("Name"), &place.name), Field::area("description", tr("Description"), about)];
        self.open_dialog(Dialog::new(tr("Edit tier"), tr("Save"), fields, move |s, v, _| match tier_text(v.text("name"), v.text("description")) {
            Ok(body) => s.change_tier(&place, body),
            Err(why) => s.dialog_error(why),
        }), tx);
    }

    fn pick_tier_image(&mut self, place: Place, tx: &mut Tx) {
        self.pick_image(tr("Choose a picture for the tier"), tx, move |s, data, _| {
            s.call(Request::patch(place.path.clone(), json!({"image": data})), |s, result, _| match result {
                Ok(_) => s.tier_changed(tr("Saved")),
                Err(e) => s.overlays.notice = Some(tf!("Could not save that: {e}", e = e)),
            });
        });
    }

    /// Fetches the prices Discord allows, then goes on with them.
    fn with_prices(&mut self, tx: &mut Tx, then: impl FnOnce(&mut State, Vec<(String, String)>, &mut Tx) + 'static) {
        let options = |v: &Value| -> Vec<(String, String)> {
            let prices = v.as_array().into_iter().flatten().filter_map(Value::as_u64);
            prices.map(|n| (n.to_string(), i18n::money(n, None, "usd"))).collect()
        };
        if let Some(Ok(known)) = self.admin.lists.get(PRICES) {
            let options = options(known);
            return then(self, options, tx);
        }
        self.call(Request::get(PRICES), move |s, result, tx| match result {
            Ok(v) => {
                let options = options(&v);
                s.admin.lists.insert(PRICES.into(), Ok(v));
                then(s, options, tx);
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not load the prices: {e}", e = e)),
        });
    }

    fn ask_price(&mut self, place: Place, tx: &mut Tx) {
        self.with_prices(tx, move |s, options, tx| {
            let fields = vec![Field::note(tr("The price of each period, in US dollars. You see it in other currencies before it changes.")), Field::choice("price", tr("Price"), options, "")];
            s.open_dialog(Dialog::new(tf!("Price of {tier}", tier = place.name), tr("Next"), fields, move |s, v, _| {
                let Ok(tier) = v.text("price").parse::<u64>() else { return s.dialog_error(tr("Discord offers no prices now.")) };
                let place = place.clone();
                s.submit_call(Request::get(format!("/store/price-tiers/{tier}")), move |s, prices, tx| s.confirm_price(place, tier, &prices, tx));
            }), tx);
        });
    }

    /// Shows what a price comes to around the world before it is set.
    fn confirm_price(&mut self, place: Place, tier: u64, prices: &Value, tx: &mut Tx) {
        let listed: Vec<String> = prices.as_object().into_iter().flatten().filter_map(|(currency, n)| Some(i18n::money(n.as_u64()?, None, currency))).collect();
        let mut fields = vec![Field::note(tf!("New subscribers to {tier} will pay:", tier = place.name))];
        fields.push(Field::note(if listed.is_empty() { i18n::money(tier, None, "usd") } else { listed.join(" · ") }));
        self.open_dialog(Dialog::new(tr("Change the price"), tr("Change"), fields, move |s, _, _| s.change_tier(&place, json!({"price_tier": tier}))), tx);
    }

    fn ask_benefit(&mut self, place: Place, tx: &mut Tx) {
        let all = self.channels.get(&self.admin.guild).unwrap_or_default();
        let channels = all.iter().filter(|c| c.kind != 4).map(|c| (c.id.clone(), format!("#{}", c.title())));
        let channels: Vec<(String, String)> = std::iter::once((String::new(), tr("Something else").to_owned())).chain(channels).collect();
        let fields = vec![
            Field::text("name", tr("Name"), ""),
            Field::text("description", tr("Description"), ""),
            Field::text("emoji", tr("An emoji, like 🎁"), ""),
            Field::choice("channel", tr("Opens the channel"), channels, ""),
        ];
        self.open_dialog(Dialog::new(tr("Add a benefit"), tr("Add"), fields, move |s, v, _| {
            if v.text("name").is_empty() {
                return s.dialog_error(tr("Name the benefit."));
            }
            let (emoji, channel) = (Some(v.text("emoji")).filter(|e| !e.is_empty()), Some(v.text("channel")).filter(|c| !c.is_empty()));
            let new = json!({"name": v.text("name"), "description": v.text("description"), "emoji_id": null, "emoji_name": emoji, "ref_type": if channel.is_some() { 1 } else { 2 }, "ref_id": channel});
            s.change_benefits(place.clone(), move |list| {
                list.push(new);
                true
            });
        }), tx);
    }

    fn ask_remove_benefit(&mut self, place: Place, gone: Value, tx: &mut Tx) {
        let ask = tf!("Take {benefit} out of {tier}? Its subscribers lose it.", benefit = str_of(&gone, "name"), tier = place.name);
        self.open_dialog(Dialog::confirm(tr("Remove the benefit"), ask, tr("Remove"), move |s, _, _| {
            let gone = gone.clone();
            // Benefits have no id: it is the one that still reads the same.
            s.change_benefits(place.clone(), move |list| list.iter().position(|b| *b == gone).map(|at| list.remove(at)).is_some());
        }), tx);
    }

    fn ask_archive(&mut self, place: Place, tx: &mut Tx) {
        let ask = tf!("Nobody new can subscribe to {tier} any more. runecord can't put it back on sale.", tier = place.name);
        self.open_dialog(Dialog::confirm(tr("Archive tier"), ask, tr("Archive"), move |s, _, _| {
            s.submit_call(Request::post(format!("{}/archive", place.path), json!({})), |s, _, _| s.tier_changed(tr("Tier archived")));
        }), tx);
    }

    fn ask_delete_tier(&mut self, place: Place, tx: &mut Tx) {
        let ask = tf!("Delete {tier}? This can't be undone.", tier = place.name);
        self.open_dialog(Dialog::confirm(tr("Delete tier"), ask, tr("Delete"), move |s, _, _| {
            s.submit_call(Request::delete(place.path.clone()), |s, _, _| s.tier_changed(tr("Tier deleted")));
        }), tx);
    }

    /// A new tier needs a picture and a price before Discord takes it.
    fn ask_new_tier(&mut self, tx: &mut Tx) {
        self.with_prices(tx, |s, prices, tx| {
            s.pick_image(tr("Choose a picture for the tier"), tx, move |s, image, tx| {
                let fields = vec![
                    Field::text("name", tr("Name"), ""),
                    Field::area("description", tr("Description"), ""),
                    Field::toggle("all", tr("Subscribers can see every channel"), false),
                    Field::choice("price", tr("Price"), prices, ""),
                ];
                s.open_dialog(Dialog::new(tr("New tier"), tr("Create"), fields, move |s, v, _| {
                    let mut body = match tier_text(v.text("name"), v.text("description")) {
                        Ok(body) => body,
                        Err(why) => return s.dialog_error(why),
                    };
                    let Ok(price) = v.text("price").parse::<u64>() else { return s.dialog_error(tr("Discord offers no prices now.")) };
                    body["image"] = image.clone().into();
                    body["price_tier"] = price.into();
                    body["benefits"] = json!([]);
                    body["can_access_all_channels"] = v.on("all").into();
                    s.create_tier(body);
                }), tx);
            });
        });
    }

    /// Tiers live in a group; the first one makes it.
    fn create_tier(&mut self, body: Value) {
        let guild = self.admin.guild.clone();
        let groups = format!("/guilds/{guild}/role-subscriptions/group-listings");
        let known = self.admin.lists.get(&self.tiers_path(&guild)).and_then(|r| r.as_ref().ok()).and_then(|v| v[0]["id"].as_str()).map(str::to_owned);
        let create = move |s: &mut State, group: &str, groups: &str| {
            s.submit_call(Request::post(format!("{groups}/{group}/subscription-listings"), body), |s, _, _| s.tier_changed(tr("Tier created as a draft")));
        };
        if let Some(group) = known {
            return create(self, &group, &groups);
        }
        if let Some(d) = &mut self.overlays.dialog {
            d.busy = true;
        }
        self.call(Request::post(groups.clone(), json!({})), move |s, result, _| match result {
            Ok(v) if v["id"].is_string() => create(s, str_of(&v, "id"), &groups),
            Ok(_) => s.dialog_error(tr("Discord made no group for the tier. Try again.")),
            Err(e) if s.overlays.dialog.is_some() => s.dialog_error(e),
            Err(e) => s.overlays.notice = Some(e),
        });
    }
}

fn tier_text(name: &str, description: &str) -> Result<Value, String> {
    if !(1..=100).contains(&name.chars().count()) {
        return Err(tr("A tier's name has 1 to 100 characters.").into());
    }
    if !(1..=1500).contains(&description.chars().count()) {
        return Err(tr("A tier's description has 1 to 1500 characters.").into());
    }
    Ok(json!({"name": name, "description": description}))
}

// What is on screen

fn features(server: &Value) -> (&'static str, bool) {
    let has = |name: &str| has_feature(server, name);
    if has("CREATOR_MONETIZABLE_DISABLED") {
        (tr("Discord turned monetization off for this server for good."), false)
    } else if has("CREATOR_MONETIZABLE_PENDING_NEW_OWNER_ONBOARDING") {
        (tr("Waiting for the new owner to finish setting it up on Discord's page."), false)
    } else if has("CREATOR_MONETIZABLE_RESTRICTED") {
        (tr("On, with restrictions from Discord."), true)
    } else if has("CREATOR_MONETIZABLE") || has("CREATOR_MONETIZABLE_PROVISIONAL") {
        (tr("On. This server can sell subscriptions."), true)
    } else {
        (tr("Off. This server can't sell anything yet."), false)
    }
}

fn restrictions(s: &State, guild: &str) -> Vec<&'static str> {
    let listed = s.admin.lists.get(&restrictions_path(guild)).and_then(|r| r.as_ref().ok());
    let words = listed.and_then(|v| v["restrictions"].as_array()).into_iter().flatten().filter_map(Value::as_str);
    words
        .filter_map(|w| match w {
            "NEW_PURCHASES_DISABLED" => Some(tr("Nobody can buy anything new.")),
            "REAPPLICATION_DISABLED" => Some(tr("You can't apply again.")),
            "SETTINGS_READ_ONLY" => Some(tr("These settings can't be changed.")),
            "SUBSCRIPTIONS_ENDED_FULL_REFUND" => Some(tr("Subscriptions were ended and paid back in full.")),
            "SUBSCRIPTIONS_ENDED_PRORATED_REFUND" => Some(tr("Subscriptions were ended and paid back in part.")),
            _ => None,
        })
        .collect()
}

fn read_only(s: &State, guild: &str) -> bool {
    let listed = s.admin.lists.get(&restrictions_path(guild)).and_then(|r| r.as_ref().ok());
    listed.and_then(|v| v["restrictions"].as_array()).is_some_and(|r| r.iter().any(|r| r == "SETTINGS_READ_ONLY"))
}

fn setup_url(guild: &str) -> String {
    SETUP.replace("{guild}", guild)
}

fn standing(s: &State, guild: &str, server: &Value, p: &Pal) -> El {
    let (words, on) = features(server);
    let url = setup_url(guild);
    card(p)
        .padding(sc(16.0))
        .gap(sc(10.0))
        .child(strong(words, p).w_full().wrap())
        .children(restrictions(s, guild).into_iter().map(|r| para(r, p)))
        .child(wrapped([
            button("monetization-setup", if on { tr("Manage on Discord") } else { tr("Set up on Discord") }, Tone::Primary, p, move |s, tx| s.open_official(&url, tx)),
            button("monetization-payouts", tr("Payouts on Discord"), Tone::Plain, p, |s, tx| s.open_official(PAYOUTS, tx)),
        ]))
        .child(para(tr("Applying, agreeing to terms, publishing tiers and being paid happen on Discord's pages in your browser. What changed shows here when you come back."), p))
}

/// What Discord asks of a server before it may sell, as far as it says.
fn eligibility(s: &State, guild: &str, p: &Pal) -> El {
    if !s.owns_server(guild) {
        return lock_note(tr("Only the owner can see whether this server is eligible."), p);
    }
    let path = requirements_path(guild);
    if let Some(note) = missing(s, &path, p, State::load_monetization) {
        return note;
    }
    let Some(Ok(v)) = s.admin.lists.get(&path) else { return el() };
    let least = |key: &str, some: fn(u64) -> String, none: &'static str| v[key].as_u64().map_or_else(|| none.to_owned(), some);
    let checks = [
        ("size", least("minimum_size", |n| tf!("Has at least {n} members", n = n), tr("Has enough members"))),
        ("age", least("minimum_age_in_days", |n| tf!("Is at least {n} days old", n = n), tr("Is old enough"))),
        ("owner_age", least("minimum_owner_age_in_years", |n| tf!("Its owner is at least {n} years old", n = n), tr("Its owner is old enough"))),
        ("country", tr("Its owner is in a country where Discord pays creators").to_owned()),
        ("mfa", tr("Asks moderators for two-factor login").to_owned()),
        ("safe_environment", tr("Has no safety problems").to_owned()),
        ("retention_healthy", tr("New members stay").to_owned()),
        ("engagement_healthy", tr("Members visit and talk every week").to_owned()),
    ];
    let lines = checks.into_iter().filter_map(|(key, words)| {
        let met = v[key].as_bool()?;
        let mark = text(if met { "✓" } else { "✕" }).font(style(14.0, 700.0)).color(if met { p.green } else { p.danger });
        let said = format!("{words}: {}", if met { tr("yes") } else { tr("no") });
        Some(row().key(format!("eligible-{key}")).label(said).w_full().gap(sc(10.0)).child(el().w(sc(18.0)).child(mark)).child(text(words).font(style(14.0, 400.0)).color(p.body).w(0.0).grow(1.0).min_w(0.0).wrap()))
    });
    let verdict = match (v["sufficient"].as_bool(), v["can_apply"].as_bool()) {
        (Some(true), _) => tr("This server meets what Discord asks for."),
        (_, Some(true)) => tr("This server can apply."),
        (None, None) => tr("Discord didn't say whether this server can apply."),
        _ => tr("This server doesn't meet what Discord asks for yet."),
    };
    let request = match v["latest_request"]["state"].as_str() {
        Some("OPEN") => Some(tr("Discord is looking at your application.")),
        Some("REJECTED") => Some(tr("Discord turned your last application down.")),
        Some("APPROVED") => Some(tr("Discord approved your application.")),
        Some("ACTION_REQUIRED") => Some(tr("Your application needs something from you on Discord's page.")),
        _ => None,
    };
    let again = v["rejection"]["can_reapply_at"].as_str().and_then(crate::model::epoch_seconds).map(|at| tf!("You can apply again on {when}.", when = day(at)));
    col()
        .w_full()
        .gap(sc(8.0))
        .child(strong(verdict, p).w_full().wrap())
        .children(request.map(|r| para(r, p)))
        .children(again.map(|a| para(a, p)))
        .children((v["health_score_pending"] == true).then(|| para(tr("Discord is still measuring how active this server is."), p)))
        .children(lines)
}

fn shop(s: &State, guild: &str, p: &Pal) -> El {
    if let Some(note) = missing(s, &store_path(guild), p, |s| s.load_list(store_path(&s.admin.guild))) {
        return note;
    }
    let d = &s.admin.draft;
    let (gate, count) = (d.on("full_server_gate"), d.on("store_page_show_subscriber_count"));
    let orders = [(1, tr("Subscriptions first")), (2, tr("Products first"))].map(|o| (Value::from(o.0), o.1.to_owned())).to_vec();
    let sorts = [(1, tr("Name")), (2, tr("Cheapest first")), (3, tr("Most expensive first")), (4, tr("Newest first"))].map(|o| (Value::from(o.0), o.1.to_owned())).to_vec();
    let form = sheet()
        .child(part(tr("Description"), "", p, area(s, "description", tr("Description"), 1500, p)))
        .child(part(tr("Trailer"), tr("A YouTube link shown on the shop page."), p, input(s, "store_page_trailer_url", tr("Trailer"), p)).children(fault(s, "store_page_trailer_url", p)))
        .child(part(tr("Colour"), "", p, input(s, "store_page_primary_color", tr("Colour"), p)).children(fault(s, "store_page_primary_color", p)))
        .child(halves(
            s,
            part(tr("Order of the shop"), "", p, choose(s, "server_shop_tab_order", tr("Order of the shop"), orders, p)),
            part(tr("Order of products"), "", p, choose(s, "store_page_guild_products_default_sort", tr("Order of products"), sorts, p)),
        ))
        .child(switch_row("shop-count", tr("Show how many people subscribe"), "", count, p, move |s, _| s.admin.draft.put("store_page_show_subscriber_count", (!count).into())))
        .child(switch_row("shop-gate", tr("Only subscribers can use the server"), tr("Everyone else sees just the shop page."), gate, p, move |s, _| s.admin.draft.put("full_server_gate", (!gate).into())));
    locked(form, read_only(s, guild))
}

fn tier_card(s: &State, guild: &str, tier: &Tier, edits: bool, p: &Pal) -> El {
    let listing = tier.listing;
    let id = str_of(listing, "id").to_owned();
    let place = Place {
        id: id.clone(),
        path: format!("/guilds/{guild}/role-subscriptions/group-listings/{}/subscription-listings/{id}", str_of(tier.group, "id")),
        name: str_of(listing, "name").to_owned(),
    };
    let archived = listing["archived"] == true;
    let mark = if archived {
        badge(tr("Archived"), p.muted, p)
    } else if listing["published"] == true {
        badge(tr("Published"), p.green, p)
    } else {
        badge(tr("Draft"), p.body, p)
    };
    let about = str_of(listing, "description").trim().to_owned();
    let now = benefits_of(listing);
    let lines = now.iter().enumerate().map(|(at, b)| {
        let (place, gone, name) = (place.clone(), b.clone(), str_of(b, "name"));
        row().w_full().gap(sc(8.0)).child(benefit(s, tier.group, b, p).w(0.0).grow(1.0).min_w(0.0)).children(edits.then(|| {
            round(format!("benefit-remove-{id}-{at}"), &tf!("Remove {name}", name = name), &icons::DELETE, p.danger, p, move |s, tx| s.ask_remove_benefit(place.clone(), gone.clone(), tx))
        }))
    });
    let out = card(p)
        .key(format!("tier-{id}"))
        .padding(sc(16.0))
        .gap(sc(12.0))
        .child(tier_head(s, listing, Some(mark), p))
        .children((!about.is_empty()).then(|| text(about.clone()).font(style(14.0, 400.0)).color(p.body).w_full().wrap()))
        .child(part(tr("Benefits"), "", p, if now.is_empty() { para(tr("None yet."), p) } else { col().w_full().gap(sc(8.0)).children(lines) }));
    if !edits {
        return out;
    }
    let act = |key: &str, label: &str, tone: Tone, press: fn(&mut State, Place, &mut Tx)| {
        let place = place.clone();
        button(format!("{key}-{id}"), label, tone, p, move |s, tx| press(s, place.clone(), tx))
    };
    let text_place = place.clone();
    let mut tools = vec![
        button(format!("tier-edit-{id}"), tr("Edit"), Tone::Plain, p, move |s, tx| s.ask_tier_text(text_place.clone(), &about, tx)),
        act("tier-price", tr("Price"), Tone::Plain, State::ask_price),
        act("tier-image", tr("Picture"), Tone::Plain, State::pick_tier_image),
        act("tier-benefit", tr("Add a benefit"), Tone::Plain, State::ask_benefit),
    ];
    if !archived {
        tools.push(act("tier-archive", tr("Archive"), Tone::Plain, State::ask_archive));
    }
    tools.push(act("tier-delete", tr("Delete"), Tone::Danger, State::ask_delete_tier));
    out.child(wrapped(tools))
}

fn tier_list(s: &State, guild: &str, p: &Pal) -> El {
    let path = s.tiers_path(guild);
    if let Some(note) = missing(s, &path, p, State::load_tiers) {
        return note;
    }
    let admin = s.powers(guild) & perm::ADMINISTRATOR != 0;
    let edits = admin && !read_only(s, guild);
    let list = tiers(s, &path);
    let groups = s.admin.lists.get(&path).and_then(|r| r.as_ref().ok()).and_then(Value::as_array).into_iter().flatten().filter(|g| g["id"].is_string());
    let about = groups.filter(|_| edits).map(|g| {
        let (group, name) = (g.clone(), str_of(g, "name"));
        let words = str_of(g, "description").trim();
        row()
            .w_full()
            .gap(sc(12.0))
            .center_y()
            .child(col().w(0.0).grow(1.0).min_w(0.0).gap(sc(2.0)).child(strong(if name.is_empty() { tr("About these tiers") } else { name }, p).w_full().wrap()).child(para(if words.is_empty() { tr("No description yet.") } else { words }, p)))
            .child(button(format!("group-edit-{}", str_of(g, "id")), tr("Describe"), Tone::Plain, p, move |s, tx| s.ask_group_text(&group, tx)))
    });
    col()
        .w_full()
        .gap(sc(12.0))
        .children((!admin).then(|| lock_note(tr("Only administrators can change tiers and see drafts."), p)))
        .children(about)
        .children(list.is_empty().then(|| para(tr("No tiers yet."), p)))
        .children(list.iter().map(|t| tier_card(s, guild, t, edits, p)))
        .children(edits.then(|| row().child(button("tier-new", tr("New tier"), Tone::Primary, p, |s, tx| s.ask_new_tier(tx)))))
}

pub(super) fn view(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}");
    let out = sheet().child(title(tr("Monetization"), p)).child(para(tr("Sell subscriptions to your server and choose what each tier brings."), p));
    if let Some(note) = missing(s, &path, p, State::load_monetization) {
        return out.child(note);
    }
    let Some(Ok(server)) = s.admin.lists.get(&path) else { return out };
    let on = features(server).1;
    out.child(standing(s, guild, server, p))
        .child(part(tr("Eligibility"), "", p, eligibility(s, guild, p)))
        .children(on.then(|| part(tr("Tiers"), "", p, tier_list(s, guild, p))))
        .children(on.then(|| rule(p)))
        .children(on.then(|| strong(tr("Shop page"), p)))
        .children(on.then(|| shop(s, guild, p)))
}

// Scenes

/// The page of someone with `powers`, in a server that may sell.
fn scene_with(s: &mut State, powers: u64) {
    scene_restricted(s, Tab::Monetization, powers);
    if let Some(Ok(server)) = s.admin.lists.get_mut("/guilds/100") {
        server["features"] = json!(["CREATOR_MONETIZABLE", "ROLE_SUBSCRIPTIONS_ENABLED"]);
    }
    s.admin.lists.insert(s.tiers_path("100"), Ok(sample(powers & perm::ADMINISTRATOR != 0)));
    s.admin.lists.insert(restrictions_path("100"), Ok(json!({"restrictions": []})));
    let shop = json!({"guild_id": "100", "full_server_gate": false, "description": "Rune Club runs on what its members give.", "server_shop_tab_order": 1, "store_page_primary_color": 11427390,
        "store_page_trailer_url": null, "store_page_show_subscriber_count": true, "store_page_guild_products_default_sort": 1, "store_page_slug": "rune-club-100"});
    s.admin.lists.insert(store_path("100"), Ok(shop));
    s.settle_draft();
}

pub(in crate::app) fn scene_on(s: &mut State) {
    scene_with(s, perm::ADMINISTRATOR);
}

/// Managing the server shows its tiers, but changes only the shop page.
pub(in crate::app) fn scene_manager(s: &mut State) {
    scene_with(s, perm::MANAGE_GUILD);
}

/// Our own server, which may not sell yet.
pub(in crate::app) fn scene_off(s: &mut State) {
    scene_on(s);
    let me = s.session.me.as_ref().map(|m| m.id.clone());
    s.guilds.info_mut("100").expect("the scene's server").owner_id = me;
    if let Some(Ok(server)) = s.admin.lists.get_mut("/guilds/100") {
        server["features"] = json!([]);
    }
    let asked = json!({"guild_id": "100", "can_apply": false, "sufficient": false, "country": true, "mfa": true, "size": false, "minimum_size": 500, "safe_environment": true, "retention_healthy": false,
        "engagement_healthy": true, "age": true, "minimum_age_in_days": 56, "owner_age": true, "minimum_owner_age_in_years": 18, "health_score_pending": true,
        "latest_request": {"id": "1", "state": "REJECTED"}, "rejection": {"can_reapply_at": in_days(20)}});
    s.admin.lists.insert(requirements_path("100"), Ok(asked));
}

pub(in crate::app) fn scene_read_only(s: &mut State) {
    scene_on(s);
    if let Some(Ok(server)) = s.admin.lists.get_mut("/guilds/100") {
        server["features"] = json!(["CREATOR_MONETIZABLE", "CREATOR_MONETIZABLE_RESTRICTED"]);
    }
    s.admin.lists.insert(restrictions_path("100"), Ok(json!({"restrictions": ["NEW_PURCHASES_DISABLED", "SETTINGS_READ_ONLY"]})));
}

pub(in crate::app) fn scene_loading(s: &mut State) {
    scene_on(s);
    s.admin.lists.clear();
}

pub(in crate::app) fn scene_error(s: &mut State) {
    scene_on(s);
    for path in [s.tiers_path("100"), store_path("100")] {
        s.admin.lists.insert(path, Err("HTTP 503: upstream connect error".into()));
    }
}

pub(in crate::app) fn scene_price(s: &mut State) {
    scene_on(s);
    let place = Place { id: "803".into(), path: "/tier".into(), name: "Founders".into() };
    s.confirm_price(place, 999, &json!({"usd": 999, "eur": 999, "gbp": 849, "jpy": 1500, "brl": 4990}), &mut Tx::default());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing as calls;
    use super::super::subscriptions::testing::*;
    use super::*;

    const TIER: &str = "/guilds/100/role-subscriptions/group-listings/800/subscription-listings/803";

    #[test]
    fn administrators_see_drafts_and_change_tiers() {
        let (mut rt, mut rx) = runtime(scene_on);
        assert!(says(&rt, "Founders") && says(&rt, "Draft") && says(&rt, "Published"));
        rt.click("tier-edit-803");
        settle(&mut rt);
        rt.click("dialog-submit");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PATCH", TIER, json!({"name": "Founders", "description": "Not ready yet."})));
        rt.update(|s, tx| s.answer_call(id, Ok(json!({})), tx));
        assert_eq!(asked(&mut rx)[0], "/guilds/100/role-subscriptions/group-listings?include_draft_listings=true");
        rt.click("tier-delete-803");
        settle(&mut rt);
        assert!(says(&rt, "Delete Founders?") && asked(&mut rx).is_empty());
        rt.click("dialog-submit");
        assert_eq!(calls::next_call(&mut rx).unwrap().1, Request::delete(TIER));
    }

    #[test]
    fn who_only_manages_the_server_changes_the_shop_but_no_tier() {
        let (mut rt, mut rx) = runtime(scene_manager);
        assert!(says(&rt, "Only administrators") && find(&rt, "tier-edit-801").is_none() && find(&rt, "tier-new").is_none());
        assert!(says(&rt, "Only the owner can see") && !says(&rt, "Founders"));
        rt.update(|s, _| {
            s.admin.draft.type_in("store_page_primary_color", "#0000ff");
            s.admin.draft.put("full_server_gate", true.into());
            s.save_draft();
        });
        let (_, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PATCH", "/guilds/100/role-subscriptions/settings"));
        assert_eq!(r.body.unwrap(), json!({"full_server_gate": true, "store_page_primary_color": 255}));
    }

    #[test]
    fn the_shop_page_refuses_what_discord_would() {
        let (mut s, mut rx) = calls::state();
        scene_on(&mut s);
        s.admin.draft.type_in("store_page_trailer_url", "youtube");
        s.save_draft();
        assert!(calls::next_call(&mut rx).is_none() && s.admin.draft.fault("store_page_trailer_url").is_some());
        // Clearing a field takes it off the page.
        s.reset_draft();
        s.admin.draft.type_in("description", "");
        s.save_draft();
        assert_eq!(calls::next_call(&mut rx).unwrap().1.body.unwrap(), json!({"description": null}));
    }

    #[test]
    fn members_see_none_of_it() {
        let (mut s, _rx) = calls::state();
        scene_with(&mut s, 0);
        let mut rt = rune::Runtime::new(s, crate::app::view, (1040.0, 900.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        assert!(says(&rt, "Your roles no longer") && find(&rt, "monetization-setup").is_none() && !says(&rt, "Founders"));
    }

    #[test]
    fn the_owner_learns_what_is_missing_and_sets_up_on_discords_page() {
        let (mut rt, mut rx) = runtime(scene_off);
        assert!(says(&rt, "Has at least 500 members") && says(&rt, "turned your last application down") && says(&rt, "You can apply again on"));
        assert!(!says(&rt, "Shop page"), "there is nothing to sell with yet");
        rt.click("monetization-setup");
        assert_eq!(rt.take_url_requests(), [setup_url("100")]);
        assert!(asked(&mut rx).is_empty(), "nothing is agreed to from here");
        rt.update(|s, _| s.window_focus(true));
        assert!(asked(&mut rx).contains(&requirements_path("100")));
    }

    #[test]
    fn restricted_settings_are_shown_but_locked() {
        let (rt, _rx) = runtime(scene_read_only);
        assert!(says(&rt, "These settings can't be changed."));
        assert!(find(&rt, "tier-edit-801").is_none() && find(&rt, "shop-gate").unwrap().disabled);
    }

    #[test]
    fn a_price_is_shown_in_currencies_before_it_is_set() {
        let (mut rt, mut rx) = runtime(scene_on);
        rt.click("tier-price-803");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.path, PRICES);
        rt.update(|s, tx| s.answer_call(id, Ok(json!([299, 499])), tx));
        settle(&mut rt);
        rt.click("dialog-1-1");
        rt.click("dialog-submit");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("GET", "/store/price-tiers/499"));
        rt.update(|s, tx| s.answer_call(id, Ok(json!({"usd": 499, "jpy": 750})), tx));
        settle(&mut rt);
        assert!(says(&rt, "4.99 USD · 750 JPY"));
        rt.click("dialog-submit");
        assert_eq!(calls::next_call(&mut rx).unwrap().1, Request::patch(TIER, json!({"price_tier": 499})));
    }

    #[test]
    fn changing_benefits_keeps_what_others_changed_meanwhile() {
        fn benefits(list: &mut Value) -> &mut Vec<Value> {
            list[0]["subscription_listings"][0]["role_benefits"]["benefits"].as_array_mut().unwrap()
        }
        let path = "/guilds/100/role-subscriptions/group-listings?include_draft_listings=true";
        let theirs = json!({"name": "From another admin", "description": "", "emoji_name": null, "emoji_id": null, "ref_type": 2, "ref_id": null});
        let mut fresh = sample(true);
        benefits(&mut fresh).insert(0, theirs.clone());
        let lounge = benefits(&mut fresh)[1].clone();

        let (mut rt, mut rx) = runtime(scene_on);
        rt.click("benefit-remove-801-1");
        settle(&mut rt);
        assert!(says(&rt, "Take Our thanks out of Friend of the Club?"));
        rt.click("dialog-submit");
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r, Request::get(path));
        rt.update(|s, tx| s.answer_call(id, Ok(fresh.clone()), tx));
        assert_eq!(calls::next_call(&mut rx).unwrap().1.body.unwrap(), json!({"benefits": [theirs, lounge]}));

        let (mut rt, mut rx) = runtime(scene_on);
        rt.click("tier-benefit-801");
        settle(&mut rt);
        rt.update(|s, _| s.overlays.dialog.as_mut().unwrap().fields[0] = Field::text("name", "", "Stickers"));
        rt.click("dialog-submit");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        rt.update(|s, tx| s.answer_call(id, Ok(fresh.clone()), tx));
        let sent = calls::next_call(&mut rx).unwrap().1.body.unwrap();
        assert_eq!(sent["benefits"].as_array().unwrap()[..3], benefits(&mut fresh)[..]);
        assert_eq!(sent["benefits"][3]["name"], "Stickers");
    }

    #[test]
    fn a_benefit_changed_meanwhile_is_not_removed() {
        let (mut rt, mut rx) = runtime(scene_on);
        rt.click("benefit-remove-801-1");
        settle(&mut rt);
        rt.click("dialog-submit");
        let (id, _) = calls::next_call(&mut rx).unwrap();
        let mut fresh = sample(true);
        fresh[0]["subscription_listings"][0]["role_benefits"]["benefits"][1]["name"] = "Our deepest thanks".into();
        rt.update(|s, tx| s.answer_call(id, Ok(fresh), tx));
        assert!(rt.state.overlays.dialog.is_none() && rt.state.overlays.notice.as_ref().unwrap().contains("changed by someone else"));
        let (_, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!((r.method, calls::next_call(&mut rx).is_none()), ("GET", true), "only the tiers are loaded again");
    }

    #[test]
    fn the_first_tier_makes_its_group() {
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        scene_on(&mut s);
        s.admin.lists.insert(s.tiers_path("100"), Ok(json!([])));
        let body = json!({"name": "Friend"});
        s.create_tier(body.clone());
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r, Request::post("/guilds/100/role-subscriptions/group-listings", json!({})));
        s.answer_call(id, Ok(json!({"id": "800"})), &mut tx);
        assert_eq!(calls::next_call(&mut rx).unwrap().1, Request::post("/guilds/100/role-subscriptions/group-listings/800/subscription-listings", body));
    }
}
