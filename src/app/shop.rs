//! Discord's Shop: what it sells, what we own, trying things on and wearing them. Paying is done
//! on Discord's own page.

mod page;
mod price;

use super::dialog::{Dialog, Field, PageKind};
use super::*;
use crate::model::{Asset, Collectibles, PrimaryGuild, epoch_seconds};
use price::Price;
use serde_json::{Value, json};

const WEB: &str = "https://discord.com/shop";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Decoration,
    Effect,
    Nameplate,
    Frame,
    Bundle,
    Other,
}

impl Kind {
    fn of(v: &Value) -> Self {
        match v["type"].as_u64() {
            Some(0) => Self::Decoration,
            Some(1) => Self::Effect,
            Some(2) => Self::Nameplate,
            Some(3) => Self::Frame,
            Some(1000) => Self::Bundle,
            _ => Self::Other,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Decoration => tr("Avatar decoration"),
            Self::Effect => tr("Profile effect"),
            Self::Nameplate => tr("Nameplate"),
            Self::Frame => tr("Profile frame"),
            Self::Bundle => tr("Bundle"),
            Self::Other => tr("Other item"),
        }
    }
}

/// One thing to wear.
#[derive(Clone, Debug, PartialEq)]
struct Item {
    kind: Kind,
    sku: String,
    /// What our profile names it by while we wear it: a picture, or an effect's id. Empty for an
    /// effect sent without one: the id of the thing sold isn't said to be the same.
    mark: String,
    thumb: Option<String>,
    /// The picture of an effect that covers a whole profile.
    cover: Option<String>,
}

impl Item {
    fn of(v: &Value) -> Option<Self> {
        let sku = words(v, "sku_id");
        let asset = words(v, "asset");
        let picture = |keys: &[&str]| keys.iter().find_map(|k| v[*k].as_str()).filter(|u| !u.is_empty()).map(str::to_owned);
        let (kind, mark, thumb, cover) = match Kind::of(v) {
            kind @ Kind::Decoration => (kind, asset.clone(), Some(people::flair::decoration_picture(&asset)), None),
            kind @ Kind::Nameplate => (kind, asset.clone(), Some(people::flair::nameplate_picture(&asset)), None),
            kind @ Kind::Effect => {
                let cover = picture(&["staticFrameSrc", "reducedMotionSrc", "thumbnailPreviewSrc"]);
                (kind, words(v, "id"), picture(&["thumbnailPreviewSrc", "staticFrameSrc", "reducedMotionSrc"]), cover)
            }
            kind => (kind, sku.clone(), None, None),
        };
        (!sku.is_empty() && (kind == Kind::Effect || !mark.is_empty())).then_some(Self { kind, sku, mark, thumb, cover })
    }

    /// Whether Discord documents a way to put it on, and sent what that takes.
    fn wearable(&self) -> bool {
        matches!(self.kind, Kind::Decoration | Kind::Nameplate | Kind::Effect) && !self.mark.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Product {
    sku: String,
    name: String,
    about: String,
    kind: Kind,
    items: Vec<Item>,
    /// The ids of everything in it, also of what we can't show; empty for a part without one.
    parts: Vec<String>,
    regular: Vec<Price>,
    sale: Vec<Price>,
    nitro: Vec<Price>,
    /// Only people with Nitro may buy it.
    needs_nitro: bool,
    /// When the shop stops selling it.
    leaves: Option<i64>,
    /// When ours runs out.
    expires: Option<i64>,
}

impl Product {
    fn of(v: &Value) -> Option<Self> {
        let sku = words(v, "sku_id");
        let bundled = || v["bundled_products"].as_array().into_iter().flatten();
        let ids = |v: &Value| v["items"].as_array().into_iter().flatten().map(|i| words(i, "sku_id")).collect::<Vec<_>>();
        let mut parts = ids(v);
        for b in bundled() {
            let inside = ids(b);
            if inside.is_empty() {
                parts.push(words(b, "sku_id"));
            }
            parts.extend(inside);
        }
        let prices = |kind: &str| price::of(&v["prices"][kind]);
        (!sku.is_empty()).then(|| Self {
            sku,
            name: words(v, "name"),
            about: words(v, "summary"),
            kind: Kind::of(v),
            items: std::iter::once(v).chain(bundled()).flat_map(|p| p["items"].as_array().into_iter().flatten()).filter_map(Item::of).collect(),
            parts,
            regular: prices("0"),
            sale: prices("2"),
            nitro: prices("4"),
            needs_nitro: v["premium_type"].as_u64().unwrap_or(0) > 0,
            leaves: time(v, "unpublished_at"),
            expires: time(v, "expires_at"),
        })
    }

    fn for_sale(&self, now: i64) -> bool {
        self.leaves.is_none_or(|t| t > now) && !(self.regular.is_empty() && self.sale.is_empty() && self.nitro.is_empty())
    }
}

/// Products under `key`, each colour of one that comes in several by itself.
fn products(v: &Value) -> Vec<Rc<Product>> {
    let mut out = Vec::new();
    for p in v.as_array().into_iter().flatten() {
        match p["variants"].as_array().filter(|list| !list.is_empty()) {
            Some(variants) => out.extend(variants.iter().filter_map(Product::of).map(Rc::new)),
            None => out.extend(Product::of(p).map(Rc::new)),
        }
    }
    out
}

struct Category {
    sku: String,
    name: String,
    about: String,
    leaves: Option<i64>,
    products: Vec<Rc<Product>>,
}

fn words(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

fn time(v: &Value, key: &str) -> Option<i64> {
    v[key].as_str().and_then(epoch_seconds)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// How a product stands with us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Owned,
    /// It was ours for a while.
    Expired,
    ForSale,
    /// The shop no longer has it, or has no price for it here.
    Unavailable,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Shop,
    Owned,
}

#[derive(Default)]
pub struct Shop {
    tab: Tab,
    /// `None` until they arrive.
    categories: Option<Result<Vec<Category>, String>>,
    owned: Option<Result<Vec<Rc<Product>>, String>>,
    /// The id of the profile effect we wear.
    effect: Option<String>,
    /// A change to what we wear is on its way.
    busy: bool,
    /// Discord's page was opened to buy something.
    away: bool,
}

impl Shop {
    fn bought(&self) -> &[Rc<Product>] {
        self.owned.as_ref().and_then(|r| r.as_ref().ok()).map_or(&[], Vec::as_slice)
    }

    fn owns(&self, sku: &str, now: i64) -> bool {
        self.until(sku).is_some_and(|t| t > now)
    }

    /// When the last of our purchases with `sku` in it runs out, `i64::MAX` for never. `None` if
    /// there is none.
    fn until(&self, sku: &str) -> Option<i64> {
        let with = self.bought().iter().filter(|b| !sku.is_empty() && (b.sku == sku || b.parts.iter().any(|i| i == sku)));
        with.map(|b| b.expires.unwrap_or(i64::MAX)).max()
    }

    /// [`Self::until`] for a product, which we also have while we have all of its parts.
    fn lasts(&self, p: &Product, now: i64) -> Option<i64> {
        let parts = p.parts.iter().map(|sku| self.until(sku)).min().flatten();
        self.until(&p.sku).max(parts.filter(|t| *t > now))
    }

    fn standing(&self, p: &Product, now: i64) -> Standing {
        match self.lasts(p, now) {
            Some(t) if t > now => Standing::Owned,
            Some(_) => Standing::Expired,
            None if p.for_sale(now) => Standing::ForSale,
            None => Standing::Unavailable,
        }
    }
}

impl State {
    pub(super) fn open_shop(&mut self) {
        self.shop.tab = Tab::Shop;
        self.shop.away = false;
        self.push_page(tr("Shop").into(), PageKind::Shop, Rc::new(page::shop));
        self.load_shop();
        self.load_owned();
    }

    /// Prices depend on the country, which Discord tells us first.
    fn load_shop(&mut self) {
        if matches!(self.shop.categories, Some(Err(_))) {
            self.shop.categories = None;
        }
        self.call(Request::get("/users/@me/billing/country-code"), |s, result, _| {
            let code = result.ok().and_then(|v| v["country_code"].as_str().map(str::to_owned));
            let mut path = "/collectibles-categories/v2?include_bundles=true&variants_return_style=1".to_owned();
            // Without one Discord picks the country itself.
            if let Some(code) = code.filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic())) {
                path.push_str(&format!("&country_code={code}"));
            }
            s.call(Request::get(path), |s, result, _| match result {
                Ok(v) => {
                    let list = v["categories"].as_array().into_iter().flatten().map(|c| Category {
                        sku: words(c, "sku_id"),
                        name: words(c, "name"),
                        about: words(c, "summary"),
                        leaves: time(c, "unpublished_at"),
                        products: products(&c["products"]),
                    });
                    s.shop.categories = Some(Ok(list.filter(|c| !c.products.is_empty()).collect()));
                }
                // What came before stays on screen.
                Err(e) if matches!(s.shop.categories, Some(Ok(_))) => s.overlays.notice = Some(tf!("Could not load the shop: {e}", e = e)),
                Err(e) => s.shop.categories = Some(Err(e)),
            });
        });
    }

    /// What we own and wear.
    fn load_owned(&mut self) {
        if matches!(self.shop.owned, Some(Err(_))) {
            self.shop.owned = None;
        }
        self.call(Request::get("/users/@me/collectibles-purchases?variants_return_style=1"), |s, result, _| match result {
            Ok(v) => s.shop.owned = Some(Ok(products(&v))),
            Err(e) if matches!(s.shop.owned, Some(Ok(_))) => s.overlays.notice = Some(tf!("Could not load what you own: {e}", e = e)),
            Err(e) => s.shop.owned = Some(Err(e)),
        });
        let Some(me) = self.session.me.as_ref().map(|m| m.id.clone()) else { return };
        self.call(Request::get(format!("/users/{me}/profile")), |s, result, _| {
            if let Ok(v) = result {
                s.shop.effect = v["user_profile"]["profile_effect"]["id"].as_str().map(str::to_owned);
            }
        });
    }

    /// Something may have been bought while Discord's page had the focus.
    pub(super) fn shop_refocused(&mut self) {
        if std::mem::take(&mut self.shop.away) && self.overlays.pages.iter().any(|p| p.kind == PageKind::Shop) {
            self.load_owned();
        }
    }

    fn open_shop_web(&mut self, sku: Option<&str>, tx: &mut Tx) {
        let url = sku.map_or(WEB.to_owned(), |sku| format!("{WEB}#itemSkuId={sku}"));
        if tx.open_url(&url).is_ok() {
            self.shop.away = true;
            self.toast(tr("Continue in your browser. What you own is loaded again when you come back."));
        } else {
            self.overlays.notice = Some(tr("No browser could be opened.").into());
        }
    }

    /// What we wear of this kind, as [`Item::mark`] names it.
    fn worn(&self, kind: Kind) -> Option<&str> {
        let me = self.session.me.as_ref()?;
        let mark = match kind {
            Kind::Decoration => &me.avatar_decoration_data.as_ref()?.asset,
            Kind::Nameplate => &me.collectibles.as_ref()?.nameplate.as_ref()?.asset,
            Kind::Effect => self.shop.effect.as_ref()?,
            _ => return None,
        };
        Some(mark.as_str()).filter(|m| !m.is_empty())
    }

    fn wears(&self, item: &Item) -> bool {
        self.worn(item.kind) == Some(item.mark.as_str())
    }

    /// Puts an item we own on, or takes off what we wear of that kind.
    fn wear(&mut self, kind: Kind, item: Option<&Item>) {
        if self.shop.busy || item.is_some_and(|i| !i.wearable() || !self.shop.owns(&i.sku, now())) {
            return;
        }
        let id = item.map(|i| if kind == Kind::Effect { i.mark.clone() } else { i.sku.clone() });
        let request = match kind {
            Kind::Decoration => Request::patch("/users/@me", json!({"avatar_decoration_sku_id": id})),
            Kind::Nameplate => Request::patch("/users/@me", json!({"nameplate_sku_id": id})),
            Kind::Effect => Request::patch("/users/@me/profile", json!({"profile_effect_id": id})),
            _ => return,
        };
        let on = item.is_some();
        self.change_look(request, move |s, v| {
            if kind == Kind::Effect {
                s.shop.effect = id;
            } else {
                s.note_me(v);
            }
            s.toast(if on { tr("You're wearing it now") } else { tr("Taken off") });
        });
    }

    fn change_look(&mut self, request: Request, then: impl FnOnce(&mut State, &Value) + 'static) {
        self.shop.busy = true;
        self.call(request, |s, result, _| {
            s.shop.busy = false;
            match result {
                Ok(v) => then(s, &v),
                Err(e) => s.overlays.notice = Some(tf!("Could not change what you wear: {e}", e = e)),
            }
        });
    }

    /// Asks for one of our servers and shows its tag on us.
    fn choose_tag(&mut self, tx: &mut Tx) {
        let servers: Vec<(String, String)> = self.guilds.list().iter().map(|g| (g.id.clone(), g.name.clone())).collect();
        if servers.is_empty() {
            return self.toast(tr("You aren't in any server."));
        }
        let worn = self.session.me.as_ref().and_then(|m| m.primary_guild.as_ref()?.identity_guild_id.clone()).unwrap_or_default();
        let fields = vec![Field::choice("guild", tr("Server"), servers, &worn)];
        self.open_dialog(Dialog::new(tr("Server tag"), tr("Preview"), fields, |s, v, _| {
            let guild = v.text("guild").to_owned();
            s.submit_call(Request::get(format!("/guilds/{guild}/profile")), move |s, v, _| {
                let Some(tag) = v["tag"].as_str().filter(|t| !t.is_empty()) else {
                    return s.toast(tr("That server has no tag."));
                };
                let tag = PrimaryGuild {
                    identity_enabled: Some(true),
                    identity_guild_id: Some(guild),
                    tag: Some(tag.to_owned()),
                    badge: v["badge_hash"].as_str().map(str::to_owned),
                };
                s.open_page(tr("Server tag"), move |s, p| page::try_tag(s, &tag, p));
            });
        }), tx);
    }

    fn wear_tag(&mut self, guild: Option<String>) {
        if self.shop.busy {
            return;
        }
        let on = guild.is_some();
        let body = json!({"identity_enabled": on, "identity_guild_id": guild});
        self.change_look(Request::put("/users/@me/clan", body), move |s, v| {
            s.note_me(v);
            s.toast(if on { tr("You're wearing it now") } else { tr("Taken off") });
        });
    }
}

fn demo_shop(s: &mut State) {
    scene_main(s);
    let day = |n: i64| chrono::DateTime::from_timestamp(now() + n * 86_400, 0).map(|t| t.to_rfc3339());
    let price = |amount: u64| json!({"country_prices": {"country_code": "US", "prices": [{"currency": "usd", "amount": amount, "exponent": 2}]}});
    let decoration = |sku: &str| json!({"type": 0, "sku_id": format!("{sku}1"), "asset": format!("a_{sku}"), "label": ""});
    let plate = |sku: &str| json!({"type": 2, "sku_id": format!("{sku}2"), "asset": format!("nameplates/{sku}/"), "label": ""});
    let effect = |sku: &str| json!({"type": 1, "sku_id": format!("{sku}3"), "title": "", "thumbnailPreviewSrc": format!("https://cdn.discordapp.com/assets/demo/{sku}.png")});
    let lantern = json!({"sku_id": "500", "type": 0, "name": "Paper Lantern", "summary": "A warm light around your face.", "premium_type": 0,
        "items": [decoration("lantern")], "prices": {"0": price(499), "4": price(349)}});
    let all = json!([
        lantern,
        {"sku_id": "501", "type": 2, "name": "Night Market", "summary": "Stalls and steam behind your name.", "premium_type": 0, "items": [plate("market")], "prices": {"0": price(599), "4": price(419)}},
        {"sku_id": "502", "type": 1, "name": "Falling Petals", "summary": "Petals drift over your profile.", "premium_type": 2, "items": [effect("petals")], "prices": {"0": price(799)}, "unpublished_at": day(3)},
        {"sku_id": "503", "type": 1000, "name": "Festival Evening With Everything Anyone Could Want", "summary": "A decoration and a nameplate.", "premium_type": 0, "items": [],
            "bundled_products": [{"items": [decoration("drum")]}, {"items": [plate("drum")]}], "prices": {"0": price(999), "2": price(799)}},
        {"sku_id": "504", "type": 0, "name": "Old Kite", "summary": "", "premium_type": 0, "items": [decoration("kite")], "prices": {"0": price(499)}, "unpublished_at": day(-2)},
        {"sku_id": "505", "type": 3, "name": "Gilded Edge", "summary": "", "premium_type": 0, "items": [{"type": 3, "sku_id": "5053"}]}]);
    let kite = json!({"sku_id": "506", "type": 0, "name": "Borrowed Crown", "summary": "", "items": [decoration("crown")], "expires_at": day(-1), "purchase_type": 7});
    let category = |sku: &str, name: &str, about: &str, products: Vec<Rc<Product>>| Category { sku: sku.into(), name: name.into(), about: about.into(), leaves: None, products };
    let market = products(&all);
    let some = market[..2].to_vec();
    s.shop.categories = Some(Ok(vec![
        category("50", "Night Festival", "Lanterns, drums and sweets until late.", market),
        category("51", "Deep Sea", "Everything that glows where no light reaches, and a few things that only pretend to.", some),
    ]));
    s.shop.owned = Some(Ok(products(&json!([lantern, kite]))));
    if let Some(me) = &mut s.session.me {
        me.avatar_decoration_data = Some(Box::new(Asset { asset: "a_lantern".into() }));
    }
    let cache = ImageCache::new(Arc::new(|| {}));
    for product in s.shop.categories.iter().flatten().flatten().flat_map(|c| &c.products) {
        for item in &product.items {
            let (w, h, color) = match item.kind {
                Kind::Nameplate => (224, 42, [90, 60, 140]),
                Kind::Effect => (90, 160, [220, 120, 160]),
                _ => (96, 96, [240, 180, 60]),
            };
            if let Some(url) = &item.thumb {
                s.assets.images.insert(url.clone(), cache.load(demo_png(w, h, color)));
            }
        }
    }
    s.push_page(tr("Shop").into(), PageKind::Shop, Rc::new(page::shop));
}

pub(super) fn scene_shop(s: &mut State) {
    demo_shop(s);
}

pub(super) fn scene_category(s: &mut State) {
    demo_shop(s);
    s.open_page("Night Festival", |s, p| page::category(s, "50", p));
}

fn scene_trying(s: &mut State, at: usize) {
    scene_category(s);
    let product = s.shop.categories.iter().flatten().flatten().next().map(|c| c.products[at].clone());
    if let Some(product) = product {
        s.open_page(product.name.clone(), move |s, p| page::try_on(s, &product, p));
    }
}

pub(super) fn scene_try_on(s: &mut State) {
    scene_trying(s, 1);
}

pub(super) fn scene_bundle(s: &mut State) {
    scene_trying(s, 3);
}

pub(super) fn scene_wearing(s: &mut State) {
    scene_trying(s, 0);
}

pub(super) fn scene_gone(s: &mut State) {
    scene_trying(s, 4);
}

pub(super) fn scene_tag(s: &mut State) {
    demo_shop(s);
    let tag = PrimaryGuild { identity_enabled: Some(true), identity_guild_id: Some("100".into()), tag: Some("RUNE".into()), badge: None };
    s.open_page(tr("Server tag"), move |s, p| page::try_tag(s, &tag, p));
}

pub(super) fn scene_owned(s: &mut State) {
    demo_shop(s);
    s.shop.tab = Tab::Owned;
}

pub(super) fn scene_owned_empty(s: &mut State) {
    scene_owned(s);
    s.shop.owned = Some(Ok(Vec::new()));
    if let Some(me) = &mut s.session.me {
        me.avatar_decoration_data = None;
    }
}

pub(super) fn scene_loading(s: &mut State) {
    demo_shop(s);
    (s.shop.categories, s.shop.owned) = (None, None);
}

pub(super) fn scene_error(s: &mut State) {
    demo_shop(s);
    s.shop.categories = Some(Err("HTTP 503: upstream connect error".into()));
}

pub(super) fn scene_empty(s: &mut State) {
    demo_shop(s);
    s.shop.categories = Some(Ok(Vec::new()));
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    fn product(v: Value) -> Rc<Product> {
        products(&json!([v])).remove(0)
    }

    #[test]
    fn owned_expired_and_missing_things_are_told_apart() {
        let (mut s, _rx) = testing::state();
        demo_shop(&mut s);
        let all = match &s.shop.categories {
            Some(Ok(list)) => list[0].products.clone(),
            _ => unreachable!(),
        };
        let standing = |s: &State| all.iter().map(|p| s.shop.standing(p, now())).collect::<Vec<_>>();
        use Standing::*;
        assert_eq!(standing(&s), [Owned, ForSale, ForSale, ForSale, Unavailable, Unavailable]);
        let lent = s.shop.bought()[1].clone();
        assert_eq!(s.shop.standing(&lent, now()), Expired);
        // The parts of the bundle, bought apart.
        let parts = json!([{"sku_id": "a", "items": [{"type": 0, "sku_id": "drum1", "asset": "x"}]}, {"sku_id": "b", "items": [{"type": 2, "sku_id": "drum2", "asset": "y"}]}]);
        s.shop.owned = Some(Ok(products(&parts)));
        assert_eq!(standing(&s)[3], Owned);
        assert_eq!(standing(&s)[0], ForSale);
    }

    #[test]
    fn a_bundle_is_ours_only_with_every_part_even_those_we_cant_show() {
        let (mut s, _rx) = testing::state();
        let known = json!({"type": 0, "sku_id": "a1", "asset": "x"});
        s.shop.owned = Some(Ok(products(&json!([{"sku_id": "a", "items": [known]}]))));
        let price = json!({"0": {"country_prices": {"prices": [{"currency": "usd", "amount": 1, "exponent": 2}]}}});
        // One without a picture, one without an id, and a product that lists nothing.
        for other in [json!({"items": [{"type": 2, "sku_id": "b1"}]}), json!({"items": [{"type": 9}]}), json!({"sku_id": "b"})] {
            let bundle = product(json!({"sku_id": "z", "type": 1000, "bundled_products": [{"items": [known]}, other], "prices": price}));
            assert_eq!(s.shop.standing(&bundle, now()), Standing::ForSale, "{other}");
        }
        let bundle = product(json!({"sku_id": "z", "type": 1000, "bundled_products": [{"items": [known]}, {"items": [{"type": 2, "sku_id": "b1"}]}]}));
        s.shop.owned = Some(Ok(products(&json!([{"sku_id": "a", "items": [known]}, {"sku_id": "b", "items": [{"type": 2, "sku_id": "b1"}]}]))));
        assert_eq!(s.shop.standing(&bundle, now()), Standing::Owned);
    }

    #[test]
    fn the_purchase_that_lasts_longest_counts() {
        let (mut s, _rx) = testing::state();
        let at = now();
        let bought = |ends: &[Option<i64>]| {
            let list: Vec<Value> = ends.iter().map(|t| json!({"sku_id": "1", "expires_at": t.and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|t| t.to_rfc3339())})).collect();
            Some(Ok(products(&json!(list))))
        };
        let thing = product(json!({"sku_id": "1"}));
        s.shop.owned = bought(&[Some(at - 100), Some(at + 1000), Some(at + 500)]);
        assert_eq!((s.shop.standing(&thing, at), s.shop.lasts(&thing, at)), (Standing::Owned, Some(at + 1000)));
        s.shop.owned = bought(&[Some(at - 100), None]);
        assert_eq!(s.shop.lasts(&thing, at), Some(i64::MAX));
        s.shop.owned = bought(&[Some(at - 100), Some(at - 50)]);
        assert_eq!((s.shop.standing(&thing, at), s.shop.lasts(&thing, at)), (Standing::Expired, Some(at - 50)));
    }

    #[test]
    fn a_lone_sale_price_is_called_one() {
        let price = json!({"country_prices": {"prices": [{"currency": "usd", "amount": 399, "exponent": 2}]}});
        assert_eq!(page::cost(&product(json!({"sku_id": "1", "prices": {"2": price}}))), "$3.99 on sale");
        assert_eq!(page::cost(&product(json!({"sku_id": "1", "prices": {"0": price}}))), "$3.99");
    }

    #[test]
    fn colours_of_one_thing_are_listed_apart_and_odd_data_is_skipped() {
        let v = json!([{"sku_id": "1", "type": 2000, "items": [], "variants": [{"sku_id": "2", "name": "Red"}, {"sku_id": "3", "name": "Blue"}]}, {"name": "no id"}, 7]);
        assert_eq!(products(&v).iter().map(|p| p.name.clone()).collect::<Vec<_>>(), ["Red", "Blue"]);
        assert!(products(&Value::Null).is_empty());
        assert!(product(json!({"sku_id": "1", "items": [{"type": 0}]})).items.is_empty());
    }

    #[test]
    fn the_shop_asks_in_the_accounts_country_and_keeps_an_error_apart_from_empty() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_shop();
        let (country, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/users/@me/billing/country-code");
        s.answer_call(country, Ok(json!({"country_code": "ES"})), &mut tx);
        let paths: Vec<(u64, String)> = std::iter::from_fn(|| testing::next_call(&mut rx)).map(|(id, r)| (id, r.path)).collect();
        let shop = paths.iter().find(|p| p.1.starts_with("/collectibles-categories/v2")).unwrap();
        assert!(shop.1.ends_with("&country_code=ES"));
        s.answer_call(shop.0, Err("HTTP 500: no".into()), &mut tx);
        assert!(matches!(s.shop.categories, Some(Err(_))));
        s.load_shop();
        assert!(s.shop.categories.is_none(), "a new try shows");
        let (country, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(country, Err("no".into()), &mut tx);
        let (shop, r) = testing::next_call(&mut rx).unwrap();
        assert!(!r.path.contains("country_code"));
        s.answer_call(shop, Ok(json!({"categories": [{"sku_id": "9", "name": "A", "products": [{"sku_id": "1", "name": "B"}]}]})), &mut tx);
        assert!(matches!(&s.shop.categories, Some(Ok(list)) if list.len() == 1));
    }

    #[test]
    fn only_owned_things_are_put_on_and_a_refusal_leaves_us_as_we_were() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_shop(&mut s);
        let all = match &s.shop.categories {
            Some(Ok(list)) => list[0].products.clone(),
            _ => unreachable!(),
        };
        s.wear(Kind::Nameplate, Some(&all[1].items[0]));
        assert!(testing::next_call(&mut rx).is_none(), "it isn't ours");

        s.wear(Kind::Decoration, None);
        s.wear(Kind::Decoration, None);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PATCH", "/users/@me", json!({"avatar_decoration_sku_id": null})));
        assert!(testing::next_call(&mut rx).is_none(), "one change at a time");
        s.answer_call(id, Err("no".into()), &mut tx);
        assert!(s.wears(&all[0].items[0]) && s.overlays.notice.is_some());

        let me = s.session.me.as_ref().unwrap().id.clone();
        s.wear(Kind::Decoration, None);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"id": me, "username": "ann", "avatar_decoration_data": null})), &mut tx);
        assert!(!s.wears(&all[0].items[0]));
        s.wear(Kind::Decoration, Some(&all[0].items[0]));
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap(), json!({"avatar_decoration_sku_id": "lantern1"}));
        s.answer_call(id, Ok(json!({"id": me, "username": "ann", "avatar_decoration_data": {"asset": "a_lantern", "sku_id": "lantern1"}})), &mut tx);
        assert!(s.wears(&all[0].items[0]));
    }

    #[test]
    fn an_effect_is_worn_by_its_id_on_the_profile() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let owned = json!([{"sku_id": "1", "type": 1, "items": [{"type": 1, "sku_id": "2", "id": "77"}]}]);
        s.shop.owned = Some(Ok(products(&owned)));
        let item = s.shop.bought()[0].items[0].clone();
        s.wear(Kind::Effect, Some(&item));
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body.unwrap()), ("/users/@me/profile", json!({"profile_effect_id": "77"})));
        s.answer_call(id, Ok(json!({})), &mut tx);
        assert!(s.wears(&item));
    }

    #[test]
    fn an_effect_without_an_id_of_its_own_is_left_to_discord() {
        let (mut s, mut rx) = testing::state();
        s.shop.owned = Some(Ok(products(&json!([{"sku_id": "1", "type": 1, "items": [{"type": 1, "sku_id": "2"}]}]))));
        let product = s.shop.bought()[0].clone();
        assert!(s.shop.standing(&product, now()) == Standing::Owned && !product.items[0].wearable());
        s.wear(Kind::Effect, Some(&product.items[0]));
        assert!(testing::next_call(&mut rx).is_none(), "the id of the thing sold is no stand-in");
        s.shop.effect = Some("2".into());
        s.wear(Kind::Effect, None);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap(), json!({"profile_effect_id": null}));
    }

    #[test]
    fn what_we_own_is_loaded_again_after_discords_page() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_shop(&mut s);
        s.window_focus(true);
        assert!(testing::next_call(&mut rx).is_none(), "nothing was opened");
        s.open_shop_web(Some("501"), &mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "buying sends Discord nothing from here");
        s.window_focus(false);
        s.window_focus(true);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert!(r.method == "GET" && r.path.starts_with("/users/@me/collectibles-purchases"));
        let bought = json!([{"sku_id": "501", "type": 2, "name": "Night Market", "items": [{"type": 2, "sku_id": "market2", "asset": "nameplates/market/"}]}]);
        s.answer_call(id, Ok(bought), &mut tx);
        assert!(s.shop.owns("501", now()) && s.shop.owns("market2", now()));
        while testing::next_call(&mut rx).is_some() {}
        s.window_focus(false);
        s.window_focus(true);
        assert!(testing::next_call(&mut rx).is_none(), "once for each visit");
        s.open_shop_web(None, &mut tx);
        s.close_page();
        s.open_page("Another", |_, _| el());
        s.window_focus(true);
        assert!(testing::next_call(&mut rx).is_none(), "the shop is closed");
    }

    #[test]
    fn a_servers_tag_is_shown_before_it_is_worn() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        demo_shop(&mut s);
        s.choose_tag(&mut tx);
        s.submit_dialog(&mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/guilds/100/profile");
        let pages = s.overlays.pages.len();
        s.answer_call(id, Ok(json!({"tag": "RUNE", "badge_hash": "b"})), &mut tx);
        assert_eq!(s.overlays.pages.len(), pages + 1);
        assert!(testing::next_call(&mut rx).is_none(), "nothing changes yet");
        s.wear_tag(Some("100".into()));
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str(), r.body.unwrap()), ("PUT", "/users/@me/clan", json!({"identity_enabled": true, "identity_guild_id": "100"})));
    }

    #[test]
    fn the_shop_fits_a_narrow_window() {
        for (name, scene) in SCENES.iter().filter(|s| s.0.starts_with("shop")) {
            let mut s = State::default();
            scene(&mut s);
            let mut rt = rune::Runtime::new(s, view, (360.0, 700.0), rune::Env::new(true, 1.0));
            for _ in 0..3 {
                rt.settle_all();
                rt.frame(1.0 / 60.0);
            }
            let page: Vec<_> = rt.elements().into_iter().filter(|e| e.path.contains("page-body") && e.rect[2] > 0.0).collect();
            assert!(!page.is_empty(), "{name}");
            for e in page {
                let [x, _, w, _] = e.rect;
                assert!(x >= -0.5 && x + w <= 360.5, "{name}: {} {:?} at {:?}", e.path, e.text, e.rect);
            }
        }
    }
}
