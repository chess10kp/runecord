//! What the shop shows: its categories, what is in them, our things, and things tried on.

use super::*;
use crate::app::dialog::{Tone, button};
use crate::app::settings::screen::{para, strong};

/// How wide a card of the grid is: two fit in the narrowest window.
const CARD: f32 = 146.0;

fn failed(error: &str, p: &Pal, again: fn(&mut State)) -> El {
    col()
        .w_full()
        .gap(sc(12.0))
        .child(text(tf!("Could not load this: {e}", e = error)).font(style(14.0, 400.0)).color(p.danger).w_full().wrap())
        .child(row().child(button("shop-retry", tr("Retry"), Tone::Plain, p, move |s, _| again(s))))
}

pub(super) fn shop(s: &State, p: &Pal) -> El {
    let tab = |key: &str, label: &str, tab: Tab| segment(key, label, s.shop.tab == tab, p, move |s: &mut State| s.shop.tab = tab);
    let top = row()
        .w_full()
        .flex_wrap()
        .gap(sc(8.0))
        .center_y()
        .child(tab("shop-tab-shop", tr("Shop"), Tab::Shop))
        .child(tab("shop-tab-owned", tr("Owned"), Tab::Owned))
        .child(button("shop-web", tr("Open on Discord"), Tone::Plain, p, |s, tx| s.open_shop_web(None, tx)).radius(control_radius()));
    let out = col().w_full().gap(sc(12.0)).child(top);
    match s.shop.tab {
        Tab::Shop => out.child(categories(s, p)),
        Tab::Owned => out.child(owned(s, p)),
    }
}

/// Said where a price would otherwise pass for something we don't have.
fn unsure(s: &State, p: &Pal) -> Option<El> {
    matches!(s.shop.owned, Some(Err(_))).then(|| {
        col()
            .w_full()
            .gap(sc(8.0))
            .child(para(tr("What you own couldn't be loaded, so it isn't marked here."), p))
            .child(row().child(button("shop-owned-retry", tr("Retry"), Tone::Plain, p, |s, _| s.load_owned())))
    })
}

fn categories(s: &State, p: &Pal) -> El {
    let list = match &s.shop.categories {
        None => return para(tr("Loading…"), p),
        Some(Err(e)) => return failed(e, p, State::load_shop),
        Some(Ok(list)) if list.is_empty() => return para(tr("The shop has nothing for your account right now."), p),
        Some(Ok(list)) => list,
    };
    let at = now();
    col().w_full().gap(sc(8.0)).children(unsure(s, p)).children(list.iter().map(|c| {
        let ours = c.products.iter().filter(|x| s.shop.standing(x, at) == Standing::Owned).count();
        let mut count = match c.products.len() {
            1 => tr("1 item").to_owned(),
            n => tf!("{count} items", count = n),
        };
        if ours > 0 {
            count = format!("{count} · {}", tf!("{count} owned", count = ours));
        }
        let (sku, name) = (c.sku.clone(), c.name.clone());
        col()
            .key(format!("shop-category-{}", c.sku))
            .role("button")
            .label(format!("{}, {count}", c.name))
            .focusable(true)
            .w_full()
            .padding(sc(14.0))
            .gap(sc(3.0))
            .radius(control_radius())
            .fill(p.side)
            .hover(p.hover)
            .border(1.0, p.edge)
            .child(strong(&c.name, p).w_full().wrap())
            .children((!c.about.is_empty()).then(|| text(c.about.clone()).font(style(14.0, 400.0)).color(p.body).w_full().wrap().max_lines(2)))
            .child(text(count).font(style(12.0, 500.0)).color(p.muted).w_full().wrap())
            .on_press(move |s: &mut State| {
                let sku = sku.clone();
                s.open_page(name.clone(), move |s, p| category(s, &sku, p))
            })
    }))
}

pub(super) fn category(s: &State, sku: &str, p: &Pal) -> El {
    let found = s.shop.categories.iter().flatten().flatten().find(|c| c.sku == sku);
    let Some(c) = found else { return para(tr("The shop no longer has this category."), p) };
    col()
        .w_full()
        .gap(sc(12.0))
        .children((!c.about.is_empty()).then(|| para(c.about.clone(), p)))
        .children(leaving(c.leaves).map(|words| para(words, p)))
        .children(unsure(s, p))
        .child(grid(s, c.products.iter(), p))
}

/// When something stops being sold, if it does.
fn leaving(at: Option<i64>) -> Option<String> {
    let left = at? - now();
    Some(if left > 0 { tf!("Leaves the shop {when}", when = markdown::relative(left)) } else { tr("No longer sold").to_owned() })
}

fn day(at: i64) -> String {
    let at = chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&chrono::Local);
    i18n::date(&at, "%B %-d, %Y")
}

fn grid<'a>(s: &State, products: impl Iterator<Item = &'a Rc<Product>>, p: &Pal) -> El {
    row().w_full().flex_wrap().gap(sc(12.0)).children(products.map(|x| tile(s, x, p)))
}

/// How a product stands, in words, and whether that is ours to use.
fn standing_words(s: &State, x: &Product) -> (String, bool) {
    let at = now();
    match s.shop.standing(x, at) {
        Standing::Owned if x.items.iter().any(|i| s.wears(i)) => (tr("Wearing").into(), true),
        Standing::Owned => (tr("Owned").into(), true),
        Standing::Expired => (tr("Expired").into(), false),
        Standing::Unavailable if x.leaves.is_some_and(|t| t <= at) => (tr("No longer sold").into(), false),
        Standing::Unavailable => (tr("Not for sale right now").into(), false),
        Standing::ForSale => (cost(x), false),
    }
}

pub(super) fn cost(x: &Product) -> String {
    match (price::words(&x.regular), price::words(&x.sale)) {
        (Some(regular), Some(sale)) => tf!("{sale} on sale, usually {regular}", sale = sale, regular = regular),
        (None, Some(sale)) => tf!("{price} on sale", price = sale),
        (regular, None) => regular.or_else(|| with_nitro(x)).unwrap_or_default(),
    }
}

fn with_nitro(x: &Product) -> Option<String> {
    Some(tf!("{price} with Nitro", price = price::words(&x.nitro)?))
}

/// The Nitro price, where it isn't the only one.
fn nitro_beside(x: &Product) -> Option<String> {
    with_nitro(x).filter(|_| !(x.regular.is_empty() && x.sale.is_empty()))
}

fn tile(s: &State, x: &Rc<Product>, p: &Pal) -> El {
    let (state, good) = standing_words(s, x);
    let selling = s.shop.standing(x, now()) == Standing::ForSale;
    let small = |t: String, color| text(t).font(style(12.0, 500.0)).color(color).w_full().wrap();
    let open = x.clone();
    col()
        .key(format!("shop-item-{}", x.sku))
        .role("button")
        .label(format!("{}, {}, {state}", x.name, x.kind.name()))
        .focusable(true)
        .w(sc(CARD))
        .padding(sc(10.0))
        .gap(sc(4.0))
        .radius(control_radius())
        .fill(p.side)
        .hover(p.hover)
        .border(1.0, p.edge)
        .child(pictures(s, x, p))
        .child(text(x.name.clone()).font(style(14.0, 600.0)).color(p.text).w_full().wrap().max_lines(2))
        .child(small(x.kind.name().to_owned(), p.muted))
        .child(small(state, if good { p.green } else { p.body }))
        .children(nitro_beside(x).filter(|_| selling).map(|t| small(t, p.muted)))
        .on_press(move |s: &mut State| {
            let product = open.clone();
            s.open_page(product.name.clone(), move |s, p| try_on(s, &product, p))
        })
}

/// The things in a product, side by side.
fn pictures(s: &State, x: &Product, p: &Pal) -> El {
    let shown: Vec<(&Item, &String)> = x.items.iter().filter_map(|i| Some((i, i.thumb.as_ref()?))).take(2).collect();
    let space = row().w_full().h(sc(84.0)).gap(sc(6.0)).center().radius(sc(6.0)).fill(p.panel).a11y_hidden();
    if shown.is_empty() {
        return space.child(rune::icon(&icons::SHOP, sc(28.0)).color(p.muted));
    }
    let wide = (CARD - 32.0 - 6.0 * (shown.len() - 1) as f32) / shown.len() as f32;
    space.children(shown.into_iter().map(|(item, url)| {
        let (w, h) = match item.kind {
            Kind::Nameplate => (wide, wide * 42.0 / 224.0),
            _ => (wide.min(72.0), wide.min(72.0)),
        };
        picture(s, el().size(sc(w), sc(h)).radius(sc(4.0)), url, SurfaceFit::Fit)
    }))
}

fn picture(s: &State, frame: El, url: &str, fit: SurfaceFit) -> El {
    let frame = match s.assets.images.get(url) {
        Some(img) => frame.pixels_fit(img.pixels(), fit),
        None => frame,
    };
    composing::emoji::wanting(frame.key(format!("shop-picture-{url}")), url.to_owned())
}

/// `me`, as others would see us; `cover` is the picture of a profile effect.
fn dressed(s: &State, me: &User, cover: Option<&str>, p: &Pal) -> El {
    let face = |size: f32| people::flair::wearing(s, me, size, avatar(s, me.display(), &me.id, size, me.avatar_url(), p));
    let banner = el().w_full().h(sc(72.0));
    let banner = match me.banner_url().and_then(|url| s.assets.images.get(&url)) {
        Some(img) => banner.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => banner.fill(me.accent_color.map_or(p.blurple, rgb)),
    };
    let name = |size: f32| text(me.display().to_owned()).font(style(size, 600.0)).color(p.text).shrink().min_w(0.0).max_lines(1);
    let tag = || people::flair::tag_of(s, me, p);
    let over = || el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(sc(10.0)).a11y_hidden();
    let profile = el()
        .key("shop-preview-profile")
        .role("img")
        .label(tr("Your profile with it on"))
        .w_full()
        .radius(sc(10.0))
        .clip_rounded(sc(10.0))
        .fill(p.side)
        .border(1.0, p.edge)
        .child(
            col().w_full().child(banner).child(
                col()
                    .w_full()
                    .padding(sc(16.0))
                    .gap(sc(10.0))
                    .child(row().child(face(72.0)))
                    .child(row().w_full().gap(sc(6.0)).center_y().child(name(20.0)).children(tag()))
                    .child(text(me.username.clone()).font(style(14.0, 400.0)).color(p.body).w_full().max_lines(1)),
            ),
        )
        .children(cover.map(|url| picture(s, over(), url, SurfaceFit::Fill)));
    let line = el()
        .key("shop-preview-row")
        .role("img")
        .label(tr("You in a list with it on"))
        .w_full()
        .h(sc(44.0))
        .radius(sc(4.0))
        .fill(p.side)
        .children(people::flair::plate(s, me))
        .child(row().w_full().h_full().px(sc(8.0)).gap(sc(10.0)).center_y().child(face(32.0)).child(name(15.0)).children(tag()));
    let caption = |t: &str| text(t.to_owned()).font(style(12.0, 600.0)).color(p.muted);
    col()
        .w_full()
        .max_w(sc(320.0))
        .gap(sc(6.0))
        .child(caption(tr("On your profile")))
        .child(profile)
        .child(caption(tr("In lists of people")).pt(sc(6.0)))
        .child(line)
}

/// A product on our own profile, and what can be done about it.
pub(super) fn try_on(s: &State, x: &Product, p: &Pal) -> El {
    let Some(me) = &s.session.me else { return el() };
    let mut me = me.clone();
    let mut cover = None;
    for item in &x.items {
        match item.kind {
            Kind::Decoration => me.avatar_decoration_data = Some(Box::new(Asset { asset: item.mark.clone() })),
            Kind::Nameplate => me.collectibles = Some(Box::new(Collectibles { nameplate: Some(Asset { asset: item.mark.clone() }) })),
            Kind::Effect => cover = item.cover.as_deref(),
            _ => {}
        }
    }
    let at = now();
    let standing = s.shop.standing(x, at);
    let (state, good) = standing_words(s, x);
    let mut about = col()
        .grow(1.0)
        .flex_basis(sc(240.0))
        .min_w(0.0)
        .gap(sc(10.0))
        .child(text(x.kind.name().to_owned()).font(style(13.0, 600.0)).color(p.muted))
        .children((!x.about.is_empty()).then(|| text(x.about.clone()).font(style(15.0, 400.0)).color(p.body).w_full().wrap()))
        .child(strong(&state, p).color(if good { p.green } else { p.text }).w_full().wrap());
    let ours = s.shop.lasts(x, at).filter(|t| *t < i64::MAX);
    about = about.children(ours.map(|t| para(if t > at { tf!("Yours until {day}", day = day(t)) } else { tf!("It ran out on {day}", day = day(t)) }, p)));
    if standing != Standing::Owned {
        about = about.children(unsure(s, p));
        if x.for_sale(at) {
            about = about
                .children((standing == Standing::Expired).then(|| para(cost(x), p)))
                .children(nitro_beside(x).map(|t| para(t, p)))
                .children(leaving(x.leaves).map(|t| para(t, p)))
                .children((x.needs_nitro && me.premium_type == 0).then(|| para(tr("Only people with Nitro can buy this."), p)));
            let sku = x.sku.clone();
            about = about
                .child(row().child(button("shop-buy", tr("Buy on Discord"), Tone::Primary, p, move |s, tx| s.open_shop_web(Some(&sku), tx))))
                .child(para(tr("You pay on Discord's page, which opens in your browser."), p));
        }
    }
    for (i, item) in x.items.iter().enumerate() {
        about = about.children(wearing_row(s, x, i, item, p));
    }
    let shown = x.items.iter().any(|i| matches!(i.kind, Kind::Decoration | Kind::Nameplate | Kind::Effect));
    let preview = if shown {
        col().w_full().max_w(sc(320.0)).gap(sc(8.0)).child(dressed(s, &me, cover, p)).child(para(tr("Only you see this preview, as a still picture."), p))
    } else {
        para(tr("This can't be shown here. Discord's page has a preview."), p)
    };
    row().w_full().flex_wrap().gap(sc(24.0)).items_start().child(preview).child(about)
}

/// Putting one thing of a product on if we own it, or taking it off.
fn wearing_row(s: &State, x: &Product, i: usize, item: &Item, p: &Pal) -> Option<El> {
    let worn = s.wears(item);
    if !worn && !s.shop.owns(&item.sku, now()) {
        return None;
    }
    if !item.wearable() {
        let sku = x.sku.clone();
        let web = button(format!("shop-wear-{i}"), tr("Open on Discord"), Tone::Plain, p, move |s, tx| s.open_shop_web(Some(&sku), tx));
        return Some(setting_row(item.kind.name(), tr("This can only be put on in Discord's own app."), p, web));
    }
    let (label, tone) = if worn { (tr("Take off"), Tone::Plain) } else { (tr("Wear"), Tone::Primary) };
    let (kind, item) = (item.kind, item.clone());
    let act = button(format!("shop-wear-{i}"), label, tone, p, move |s, _| s.wear(kind, Some(&item).filter(|_| !worn)));
    Some(setting_row(kind.name(), if worn { tr("You're wearing this.") } else { "" }, p, act.disabled(s.shop.busy)))
}

/// A server's tag beside our name.
pub(super) fn try_tag(s: &State, tag: &PrimaryGuild, p: &Pal) -> El {
    let Some(me) = &s.session.me else { return el() };
    let worn = me.primary_guild.as_ref().is_some_and(|g| g.identity_enabled != Some(false) && g.identity_guild_id == tag.identity_guild_id);
    let me = User { primary_guild: Some(Box::new(tag.clone())), ..me.clone() };
    let guild = tag.identity_guild_id.clone();
    let (label, tone) = if worn { (tr("Take off"), Tone::Plain) } else { (tr("Wear"), Tone::Primary) };
    let act = button("shop-wear-tag", label, tone, p, move |s, _| s.wear_tag(guild.clone().filter(|_| !worn)));
    let name = tag.identity_guild_id.as_deref().and_then(|g| s.guilds.get(g)).map_or("", |g| g.name.as_str());
    col()
        .w_full()
        .gap(sc(12.0))
        .child(dressed(s, &me, None, p))
        .child(setting_row(tr("Server tag"), name, p, act.disabled(s.shop.busy)))
}

fn owned(s: &State, p: &Pal) -> El {
    let off = |key: &str, kind: Kind| {
        s.worn(kind).map(|_| {
            let act = button(format!("shop-off-{key}"), tr("Take off"), Tone::Plain, p, move |s, _| s.wear(kind, None));
            setting_row(kind.name(), tr("You're wearing one."), p, act.label(format!("{}: {}", tr("Take off"), kind.name())).disabled(s.shop.busy))
        })
    };
    let tag = s.session.me.as_ref().and_then(|m| m.primary_guild.as_ref()).filter(|g| g.identity_enabled != Some(false)).and_then(|g| g.tag.as_deref());
    let tags = choices()
        .child(button("shop-tag", tr("Choose"), Tone::Plain, p, |s, tx| s.choose_tag(tx)).label(tr("Choose a server tag")))
        .children(tag.map(|_| {
            button("shop-off-tag", tr("Take off"), Tone::Plain, p, |s, _| s.wear_tag(None)).label(format!("{}: {}", tr("Take off"), tr("Server tag"))).disabled(s.shop.busy)
        }));
    let worn = [off("decoration", Kind::Decoration), off("nameplate", Kind::Nameplate), off("effect", Kind::Effect)];
    let rows = worn.into_iter().flatten().chain([setting_row(tr("Server tag"), tag.unwrap_or(tr("The tag of a server you're in, beside your name.")), p, tags)]);
    let list = match &s.shop.owned {
        None => para(tr("Loading…"), p),
        Some(Err(e)) => failed(e, p, State::load_owned),
        Some(Ok(list)) if list.is_empty() => para(tr("You don't own anything from the shop yet."), p),
        Some(Ok(list)) => {
            // Something bought again is still one thing.
            let mut seen = HashSet::new();
            grid(s, list.iter().filter(|x| seen.insert(x.sku.as_str())), p)
        }
    };
    // For a look back before the purchase was finished.
    let again = matches!(s.shop.owned, Some(Ok(_))).then(|| row().child(button("shop-refresh", tr("Refresh"), Tone::Plain, p, |s, _| s.load_owned())));
    col().w_full().gap(sc(12.0)).children(again).child(list).child(strong(tr("Wearing now"), p)).child(setting_list(rows, p))
}
