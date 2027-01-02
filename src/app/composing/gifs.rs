//! The GIF picker: trending categories, search, and the account's favourites.

use super::super::images::Images;
use super::super::settings_proto::Kind;
use super::*;
use crate::gif::{self, Gif};
use crate::model::percent_encode;
use crate::proto::{Msg, Wire};
use rune::{FocusGroupAxis, IntersectionEntry, IntersectionSpec};
use std::time::Duration;

/// FrecencyUserSettings.favorite_gifs
const FAVORITES: u32 = 2;
const COLUMNS: usize = 3;
const TILE: f32 = 92.0;
/// Typing pause before a search, in seconds.
const PAUSE: f64 = 0.4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Browse,
    Favorites,
}

enum Results {
    Loading,
    Loaded(Vec<Gif>),
    Failed(String),
}

pub(in crate::app) struct Picker {
    query: TextEdit,
    tab: Tab,
    /// Trending searches: name and picture; fetched when first shown.
    categories: Vec<(String, String)>,
    categories_asked: bool,
    results: Option<Results>,
    /// The search shown, and when a changed one runs.
    searched: String,
    due: Option<f64>,
    /// Kept to a budget: those out of view go first, and load again when scrolled back to.
    previews: Images,
}

impl Picker {
    pub(in crate::app) fn pictures(&self) -> impl Iterator<Item = &Image> {
        self.previews.all()
    }
}

/// The account's favourite GIFs, newest first.
#[derive(Default)]
pub(in crate::app) struct Favorites {
    list: Vec<Gif>,
    urls: HashSet<String>,
}

fn picture(url: &str) -> Option<String> {
    let url = match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_owned(),
    };
    gif::is_preview_url(&url).then_some(url)
}

impl State {
    /// The GIF picker from the keyboard: dismissing it goes back to the message box.
    pub(in crate::app) fn toggle_gif_picker(&mut self, tx: &mut Tx) {
        self.toggle_gif_picker_from(PickerOrigin::Composer, tx);
    }

    /// Opens or closes the GIF picker; dismissing it returns focus to `origin`.
    pub(in crate::app) fn toggle_gif_picker_from(&mut self, origin: PickerOrigin, tx: &mut Tx) {
        if self.composing.gifs.is_some() {
            self.dismiss_picker(tx);
            return;
        }
        self.open_gif_picker(Tab::Browse, origin, tx);
    }

    /// What `/gif` without a search opens, in place of the command in the box.
    pub(in crate::app) fn open_favorite_gifs(&mut self, tx: &mut Tx) {
        self.composing.draft_mut().clear();
        self.sync_commands(tx);
        self.overlays.notice = None;
        self.open_gif_picker(Tab::Favorites, PickerOrigin::Composer, tx);
    }

    fn open_gif_picker(&mut self, tab: Tab, origin: PickerOrigin, tx: &mut Tx) {
        self.begin_picker(origin);
        self.composing.gifs = Some(Picker {
            query: TextEdit::default(),
            tab,
            categories: Vec::new(),
            categories_asked: false,
            results: None,
            searched: String::new(),
            due: None,
            previews: Images::default(),
        });
        tx.focus_when_shown("gif-search-input", false);
        self.load_frecency();
        self.load_gif_categories();
    }

    /// Fetches the trending searches the first time they show.
    fn load_gif_categories(&mut self) {
        let Some(picker) = &mut self.composing.gifs else {
            return;
        };
        if picker.tab != Tab::Browse || picker.categories_asked || !picker.query.text.trim().is_empty() {
            return;
        }
        picker.categories_asked = true;
        self.call(
            Request::get(format!("/gifs/trending?media_format=tinygif&provider=tenor&locale={}", i18n::locale())),
            |s, result, _| {
                let Some(picker) = &mut s.composing.gifs else {
                    return;
                };
                match result {
                    Ok(v) => {
                        let named = |c: &Value| Some((c["name"].as_str()?.to_owned(), picture(c["src"].as_str()?)?));
                        picker.categories = v["categories"].as_array().into_iter().flatten().filter_map(named).collect();
                    }
                    Err(e) => picker.results = Some(Results::Failed(e)),
                }
            },
        );
    }

    pub(in crate::app) fn close_gif_picker(&mut self) -> bool {
        self.composing.gifs.take().is_some()
    }

    /// Runs a search; an empty one shows what's trending.
    fn search_gifs(&mut self, query: Option<String>) {
        let Some(picker) = &mut self.composing.gifs else {
            return;
        };
        picker.due = None;
        picker.results = Some(Results::Loading);
        picker.searched = query.clone().unwrap_or_default();
        let locale = i18n::locale();
        let path = match &query {
            Some(q) => format!("/gifs/search?q={}&media_format=tinygif&provider=tenor&locale={locale}&limit=50", percent_encode(q)),
            None => format!("/gifs/trending-gifs?media_format=tinygif&provider=tenor&locale={locale}&limit=50"),
        };
        self.call(Request::get(path), move |s, result, _| {
            let Some(picker) = &mut s.composing.gifs else {
                return;
            };
            if picker.results.is_none() || picker.searched != query.unwrap_or_default() {
                return;
            }
            picker.results = Some(match result {
                Ok(v) => Results::Loaded(gif::parse_all(&v)),
                Err(e) => Results::Failed(e),
            });
        });
    }

    /// Asks again for what didn't load: the search, or the trending ones before any.
    fn retry_gifs(&mut self) {
        let Some(picker) = &mut self.composing.gifs else { return };
        let typed = picker.query.text.trim().to_owned();
        if typed.is_empty() && picker.categories.is_empty() {
            picker.results = None;
            picker.categories_asked = false;
            self.load_gif_categories();
        } else {
            self.search_gifs((!typed.is_empty()).then_some(typed));
        }
    }

    pub(super) fn gif_picker_tick(&mut self, tx: &mut Tx) -> bool {
        self.load_gif_categories();
        let now = self.now;
        let Some(picker) = &mut self.composing.gifs else {
            return false;
        };
        let typed = picker.query.text.trim();
        if typed == picker.searched && picker.due.is_none() {
            return false;
        }
        if typed.is_empty() {
            picker.searched.clear();
            picker.results = None;
            picker.due = None;
            return true;
        }
        match picker.due {
            Some(due) if due <= now => {
                let query = typed.to_owned();
                self.search_gifs(Some(query));
                true
            }
            Some(due) => {
                tx.wake_after(Duration::from_secs_f64(due - now));
                false
            }
            None => {
                picker.due = Some(now + PAUSE);
                tx.wake_after(Duration::from_secs_f64(PAUSE));
                false
            }
        }
    }

    pub(in crate::app) fn take_gif_picker_preview(&mut self, url: &str, bytes: Option<&Arc<[u8]>>) {
        let (Some(picker), Some(cache), Some(bytes)) = (&mut self.composing.gifs, &self.assets.cache, bytes) else {
            return;
        };
        if picker.previews.requested(url) {
            let image = cache.load_scaled_with_limits(bytes.clone(), 200.0, 1.0, GIF_DECODE_LIMITS);
            picker.previews.insert(url.to_owned(), image);
        }
    }

    /// A tile showing `url` came near the visible part of the list (`on`) or left it.
    fn gif_preview_visible(&mut self, url: &str, on: bool) {
        let Some(picker) = &mut self.composing.gifs else {
            return;
        };
        picker.previews.set_visible(url, on);
        let visible: Vec<String> = picker.previews.visible().map(str::to_owned).collect();
        picker.previews.trim(&visible);
        if on && picker.previews.request(url) {
            self.cmd(Cmd::GifPreview(url.to_owned()));
        }
    }

    fn favorite_gifs(&self) -> &Favorites {
        self.synced.favorite_gifs.get_or_init(|| {
            let Some(all) = self.synced(Kind::Frecency) else {
                return Favorites::default();
            };
            let mut found: Vec<(u64, Gif)> = all
                .msg(FAVORITES)
                .map_entries(1)
                .filter_map(|(url, g)| {
                    let preview = picture(&g.string(2)?)?;
                    Some((g.varint(5).unwrap_or(0), Gif { url, preview }))
                })
                .collect();
            found.sort_by_key(|f| std::cmp::Reverse(f.0));
            let list: Vec<Gif> = found.into_iter().map(|f| f.1).collect();
            let urls = list.iter().map(|g| g.url.clone()).collect();
            Favorites { list, urls }
        })
    }

    fn toggle_favorite_gif(&mut self, g: &Gif) {
        let g = g.clone();
        self.change_synced(Kind::Frecency, FAVORITES, move |favorites| {
            let entries: Vec<Vec<u8>> = favorites
                .all(1)
                .filter_map(|w| match w {
                    Wire::Bytes(b) => Some(b.clone()),
                    _ => None,
                })
                .collect();
            let key = |b: &[u8]| Msg::decode(b).and_then(|e| e.string(1));
            let known = entries.iter().any(|b| key(b).as_deref() == Some(g.url.as_str()));
            let order = favorites.map_entries(1).filter_map(|(_, m)| m.varint(5)).max().unwrap_or(0) + 1;
            favorites.clear(1);
            for b in entries.into_iter().filter(|b| key(b).as_deref() != Some(g.url.as_str())) {
                favorites.push(1, Wire::Bytes(b));
            }
            if !known {
                let mut value = Msg::default();
                // GIF_TYPE_IMAGE
                value.set(1, Wire::Varint(1));
                value.set_string(2, &g.preview);
                value.set(3, Wire::Varint(220));
                value.set(4, Wire::Varint(220));
                value.set(5, Wire::Varint(order));
                let mut entry = Msg::default();
                entry.set_string(1, &g.url);
                entry.set_msg(2, &value);
                favorites.push(1, Wire::Bytes(entry.encode()));
            }
        });
    }
}

fn tile(picker: &Picker, url: &str, p: &Pal) -> El {
    let mut frame = el().w_full().h(sc(TILE)).radius(sc(6.0)).fill(p.input);
    if let Some(image) = picker.previews.get(url) {
        frame = frame.pixels_fit(image.pixels(), SurfaceFit::Fill);
    }
    // A row's margin, so a tile that shows only in part keeps its picture.
    let near = IntersectionSpec::new().root("gif-list").root_margin_all(sc(TILE));
    let (moved, gone) = (url.to_owned(), url.to_owned());
    // Keyed by picture: another one in the same place has to report for itself.
    frame
        .key(format!("gif-preview-{url}"))
        .on_intersection(near, move |s: &mut State, entry: IntersectionEntry, _: &mut Tx| {
            s.gif_preview_visible(&moved, entry.is_intersecting)
        })
        .on_unmount(move |s: &mut State, _: &mut Tx| s.gif_preview_visible(&gone, false))
}

fn grid(cells: Vec<El>) -> El {
    let mut rows = col().w_full().gap(sc(6.0));
    let mut cells = cells.into_iter().peekable();
    while cells.peek().is_some() {
        let mut line = row().w_full().gap(sc(6.0));
        for _ in 0..COLUMNS {
            let cell = cells.next().unwrap_or_else(el);
            line = line.child(el().w(sc(0.0)).grow(1.0).min_w(0.0).child(cell));
        }
        rows = rows.child(line);
    }
    rows
}

fn gif_cell(picker: &Picker, i: usize, g: &Gif, favorite: bool, p: &Pal) -> El {
    let (send, star) = (g.url.clone(), g.clone());
    el().w_full()
        .child(
            el().w_full()
                .child(tile(picker, &g.preview, p))
                .key(format!("gif-{i}"))
                .role("button")
                .focusable(true)
                .label(tf!("Send GIF {i1}", i1 = i + 1))
                .help(tf!("Send GIF {i1}", i1 = i + 1))
                .framed(p)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.hide_picker();
                    s.send_special(json!({"content": send}), tr("Sending the GIF"), tx)
                }),
        )
        .child(
            el().key(format!("gif-star-{i}"))
                .role("button")
                .focusable(true)
                .label(if favorite { tr("Remove from favorites") } else { tr("Add to favorites") })
                .help(if favorite { tr("Remove from favorites") } else { tr("Add to favorites") })
                .pin(None, Some(sc(4.0)), Some(sc(4.0)), None)
                .size(sc(24.0), sc(24.0))
                .center()
                .radius(sc(4.0))
                .over_picture(0.55)
                .child(text(if favorite { "★" } else { "☆" }).font(style(15.0, 600.0)).color(if favorite {
                    c("#f0b232")
                } else {
                    Color::WHITE
                }))
                .on_press(move |s: &mut State| s.toggle_favorite_gif(&star)),
        )
}

pub(in crate::app) fn picker_view(s: &State, p: &Pal) -> Option<El> {
    let picker = s.composing.gifs.as_ref()?;
    let input = text_input(&picker.query, body_style())
        .key("gif-search-input")
        .label(tr("Search GIFs"))
        .placeholder(tr("Search GIFs"), p.muted)
        .color(p.text)
        .grow(1.0)
        .h(sc(34.0))
        .padding(sc(8.0))
        .radius(sc(5.0))
        .fill(p.input)
        .on_edit(|s: &mut State| match &mut s.composing.gifs {
            Some(picker) => {
                picker.tab = Tab::Browse;
                &mut picker.query
            }
            None => &mut s.overlays.scratch,
        })
        // Enter searches at once and moves to the first result.
        .on_submit(|s: &mut State, tx: &mut Tx| {
            let Some(picker) = &s.composing.gifs else {
                return;
            };
            let typed = picker.query.text.trim().to_owned();
            if typed.is_empty() {
                return;
            }
            if typed != picker.searched {
                s.search_gifs(Some(typed));
            }
            tx.focus_when_shown("gif-0", true);
        });
    let tab = |tab: Tab, label: &'static str| {
        let on = picker.tab == tab;
        segment(&format!("gif-tab-{label}"), label, on, p, move |s: &mut State| {
            if let Some(picker) = &mut s.composing.gifs {
                picker.tab = tab;
            }
        })
        .role("tab")
        .focusable(true)
        .focus_selected(on)
        .help(label)
    };
    let note = |t: String| text(t).font(style(13.0, 400.0)).color(p.muted).w_full().wrap();
    let waiting = || ghost_tiles(tr("Loading GIFs…"), 3, COLUMNS, TILE, 6.0, p);
    let favorites = s.favorite_gifs();
    let gifs = |list: &[Gif]| {
        let all = picker.tab == Tab::Favorites;
        let cells = list
            .iter()
            .enumerate()
            .map(|(i, g)| gif_cell(picker, i, g, all || favorites.urls.contains(&g.url), p));
        grid(cells.collect())
    };
    let body = match (picker.tab, &picker.results) {
        (Tab::Favorites, _) if s.frecency_loading() => waiting(),
        (Tab::Favorites, _) if favorites.list.is_empty() => {
            note(tr("No favorites yet. Press the star on a GIF to keep it here.").into())
        }
        (Tab::Favorites, _) => gifs(&favorites.list),
        (_, Some(Results::Loading)) => waiting(),
        (_, Some(Results::Failed(e))) => failed("gif-retry", tf!("GIFs are unavailable: {e}", e = e), p, |s, _| s.retry_gifs()),
        (_, Some(Results::Loaded(list))) if list.is_empty() => note(tr("No GIFs found.").into()),
        (_, Some(Results::Loaded(list))) => gifs(list),
        (_, None) => {
            let named = |key: String, label: &str, tile: El, on: Box<dyn Fn(&mut State)>| {
                el().key(key)
                    .role("button")
                    .focusable(true)
                    .label(label.to_owned())
                    .help(label.to_owned())
                    .w_full()
                    .h(sc(TILE))
                    .child(tile)
                    .child(
                        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                            .center()
                            .px(sc(4.0))
                            .radius(sc(6.0))
                            .fill(Color::BLACK.alpha(0.45))
                            .child(text(label.to_owned()).font(style(14.0, 700.0)).color(Color::WHITE).align(rune::Align::Center).wrap().shrink()),
                    )
                    .framed(p)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        on(s);
                        // Keyboard users land on the first GIF of the category.
                        let ring = tx.focus_visible();
                        tx.focus_when_shown("gif-0", ring);
                    })
            };
            let mut cells = vec![named(
                "gif-trending".into(),
                tr("Trending GIFs"),
                el().w_full().h(sc(TILE)).radius(sc(6.0)).fill(p.blurple),
                Box::new(|s| s.search_gifs(None)),
            )];
            cells.extend(picker.categories.iter().enumerate().map(|(i, (name, src))| {
                let query = name.clone();
                named(
                    format!("gif-category-{i}"),
                    name,
                    tile(picker, src, p),
                    Box::new(move |s| {
                        if let Some(picker) = &mut s.composing.gifs {
                            picker.query = TextEdit::new(query.clone());
                        }
                        s.search_gifs(Some(query.clone()));
                    }),
                )
            }));
            grid(cells)
        }
    };
    Some(
        col()
            .key("gif-picker")
            .w_full()
            .max_w(sc(440.0))
            .gap(sc(8.0))
            .padding(sc(10.0))
            .radius(sc(8.0))
            .fill(p.panel)
            .border(1.0, p.edge)
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(sc(6.0))
                    .children((picker.tab == Tab::Browse && picker.results.is_some()).then(|| {
                        el().key("gif-back").role("button").label(tr("Back")).help(tr("Back"))
                            .focusable(true).size(sc(30.0), sc(34.0)).center().radius(sc(4.0)).reacts(p.hover)
                            .child(text("←").font(style(18.0, 600.0)).color(p.text))
                            .on_press(|s: &mut State, tx: &mut Tx| {
                                if let Some(picker) = &mut s.composing.gifs {
                                    picker.query.clear();
                                    picker.results = None;
                                    picker.searched.clear();
                                    picker.due = None;
                                    tx.focus("gif-search-input", false);
                                }
                            })
                    }))
                    .child(input.min_w(sc(140.0)))
                    .child(
                        row()
                            .role("tablist")
                            .focus_group()
                            .focus_group_axis(FocusGroupAxis::Horizontal)
                            .gap(sc(6.0))
                            .child(tab(Tab::Browse, tr("Browse")))
                            .child(tab(Tab::Favorites, tr("Favorites"))),
                    ),
            )
            .child(
                col()
                    .key("gif-list")
                    .w_full()
                    .h(sc(300.0))
                    .scroll(ScrollSpec::default())
                    // Arrow keys move between tiles, a row at a time up and down.
                    .child(body.directional_focus())
                    .slim_bar(p),
            ),
    )
}

pub(in crate::app) fn scene_gif_error(s: &mut State) {
    scene_gif_picker(s);
    if let Some(picker) = &mut s.composing.gifs {
        picker.results = Some(Results::Failed("HTTP 503".into()));
    }
}

pub(in crate::app) fn scene_gif_picker(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.toggle_gif_picker(&mut Tx::default());
    let art = ImageCache::new(Arc::new(|| {})).load(demo_png(220, 160, [235, 69, 158]));
    if let Some(picker) = &mut s.composing.gifs {
        for name in ["happy", "thank you", "facepalm", "dance", "wow"] {
            let url = format!("https://media.tenor.com/{name}.gif");
            picker.previews.insert(url.clone(), art.clone());
            picker.categories.push((name.into(), url));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::super::super::settings_proto::set_for_test;
    use super::*;

    fn gif(n: &str) -> Gif {
        Gif {
            url: format!("https://tenor.com/view/{n}"),
            preview: format!("https://media.tenor.com/{n}.gif"),
        }
    }

    #[test]
    fn typing_searches_after_a_pause_and_a_late_answer_is_dropped() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.toggle_gif_picker(&mut tx);
        while testing::next_call(&mut rx).is_some() {}
        let kind = |s: &mut State, t: &str| s.composing.gifs.as_mut().unwrap().query = TextEdit::new(t);
        kind(&mut s, "cat");
        s.gif_picker_tick(&mut tx);
        assert!(testing::next_call(&mut rx).is_none());
        s.now += 1.0;
        s.gif_picker_tick(&mut tx);
        let (cat, request) = testing::next_call(&mut rx).unwrap();
        assert!(request.path.starts_with("/gifs/search?q=cat&"));
        kind(&mut s, "dog");
        s.gif_picker_tick(&mut tx);
        s.now += 1.0;
        s.gif_picker_tick(&mut tx);
        let (dog, _) = testing::next_call(&mut rx).unwrap();
        let answer = |n: &str| json!([{"url": gif(n).url, "src": gif(n).preview}]);
        s.answer_call(dog, Ok(answer("dog")), &mut tx);
        s.answer_call(cat, Ok(answer("cat")), &mut tx);
        let Some(Results::Loaded(list)) = &s.composing.gifs.as_ref().unwrap().results else { panic!() };
        assert_eq!(*list, [gif("dog")]);
    }

    #[test]
    fn favorites_keep_the_others_and_toggle_off() {
        let (mut s, mut rx) = testing::state();
        let mut unknown = Msg::default();
        unknown.set(2, Wire::Varint(1));
        let mut all = Msg::default();
        all.set_msg(FAVORITES, &unknown);
        set_for_test(&mut s, Kind::Frecency, all);
        s.toggle_favorite_gif(&gif("a"));
        s.toggle_favorite_gif(&gif("b"));
        assert_eq!(s.favorite_gifs().list, [gif("b"), gif("a")]);
        s.toggle_favorite_gif(&gif("b"));
        assert_eq!(s.favorite_gifs().list, [gif("a")]);
        assert_eq!(s.synced(Kind::Frecency).unwrap().msg(FAVORITES).varint(2), Some(1));
        let mut last = None;
        while let Some((id, request)) = testing::next_call(&mut rx) {
            assert_eq!(request.path, "/users/@me/settings-proto/2");
            last = Some(id);
        }
        // A save that fails puts the star back.
        s.answer_call(last.unwrap(), Err("offline".into()), &mut Tx::default());
        assert_eq!(s.favorite_gifs().list, [gif("b"), gif("a")]);
        assert!(s.favorite_gifs().urls.contains(&gif("b").url));
        // Another account starts without them.
        s.synced_dispatch("READY", &json!({}));
        assert!(s.favorite_gifs().list.is_empty() && s.favorite_gifs().urls.is_empty());
    }

    /// Favourites `0..n`, the highest number newest.
    fn with_favorites(s: &mut State, n: usize) {
        let mut all = Msg::default();
        all.set_msg(FAVORITES, &Msg::default());
        set_for_test(s, Kind::Frecency, all);
        for i in 0..n {
            s.toggle_favorite_gif(&gif(&i.to_string()));
        }
    }

    #[test]
    fn favorites_arriving_after_the_picker_opened_show() {
        use base64::Engine;
        let (mut s, mut rx) = testing::state();
        with_favorites(&mut s, 2);
        let saved = s.synced(Kind::Frecency).unwrap().encode();
        s.synced_dispatch("READY", &json!({}));
        while testing::next_call(&mut rx).is_some() {}
        let mut tx = Tx::default();
        s.open_favorite_gifs(&mut tx);
        assert!(s.frecency_loading() && s.favorite_gifs().list.is_empty());
        let (id, _) = testing::next_call(&mut rx).unwrap();
        let settings = base64::engine::general_purpose::STANDARD.encode(saved);
        s.answer_call(id, Ok(json!({"settings": settings})), &mut tx);
        assert_eq!(s.favorite_gifs().list, [gif("1"), gif("0")]);
    }

    #[test]
    fn trending_is_fetched_once_and_only_for_browse() {
        let (mut s, mut rx) = testing::state();
        with_favorites(&mut s, 1);
        while testing::next_call(&mut rx).is_some() {}
        let mut tx = Tx::default();
        s.open_favorite_gifs(&mut tx);
        s.gif_picker_tick(&mut tx);
        assert!(testing::next_call(&mut rx).is_none());
        for tab in [Tab::Browse, Tab::Favorites, Tab::Browse] {
            s.composing.gifs.as_mut().unwrap().tab = tab;
            s.gif_picker_tick(&mut tx);
        }
        assert!(testing::next_call(&mut rx).unwrap().1.path.starts_with("/gifs/trending?"));
        assert!(testing::next_call(&mut rx).is_none());
        s.close_gif_picker();
        s.toggle_gif_picker(&mut tx);
        assert!(testing::next_call(&mut rx).unwrap().1.path.starts_with("/gifs/trending?"));
    }

    #[test]
    fn what_failed_is_asked_for_again() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.toggle_gif_picker(&mut tx);
        let trending = std::iter::from_fn(|| testing::next_call(&mut rx)).find(|c| c.1.path.starts_with("/gifs/trending?")).unwrap().0;
        s.answer_call(trending, Err("HTTP 503".into()), &mut tx);
        s.retry_gifs();
        assert!(testing::next_call(&mut rx).unwrap().1.path.starts_with("/gifs/trending?"));
        s.composing.gifs.as_mut().unwrap().query = TextEdit::new("cat");
        s.search_gifs(Some("cat".into()));
        let (search, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(search, Err("HTTP 503".into()), &mut tx);
        s.retry_gifs();
        assert!(testing::next_call(&mut rx).unwrap().1.path.starts_with("/gifs/search?q=cat&"));
    }

    fn previews_asked(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<String> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|c| match c {
                Cmd::GifPreview(url) => Some(url),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn previews_out_of_view_are_evicted_and_asked_for_again() {
        let (mut s, mut rx) = testing::state();
        s.toggle_gif_picker(&mut Tx::default());
        let cache = ImageCache::new(Arc::new(|| {}));
        let urls: Vec<String> = (0..5).map(|i| gif(&i.to_string()).preview).collect();
        let has = |s: &State, i: usize| s.composing.gifs.as_ref().unwrap().previews.get(&urls[i]).is_some();
        for url in &urls {
            s.gif_preview_visible(url, true);
            // 4 MiB each: the budget holds three.
            let image = cache.rgba(1024, 1024, vec![255; 4 << 20]);
            image.wait().unwrap();
            s.composing.gifs.as_mut().unwrap().previews.insert(url.clone(), image);
        }
        assert_eq!(previews_asked(&mut rx), urls);
        assert!((0..5).all(|i| has(&s, i)), "nothing in view goes, even over the budget");
        for url in &urls[..3] {
            s.gif_preview_visible(url, false);
        }
        assert!(!has(&s, 0) && !has(&s, 1), "the ones that left first go");
        assert!((2..5).all(|i| has(&s, i)));
        s.gif_preview_visible(&urls[2], true);
        s.gif_preview_visible(&urls[0], true);
        assert_eq!(previews_asked(&mut rx), urls[..1]);
    }

    #[test]
    fn only_tiles_near_view_load_and_one_moved_into_place_loads_too() {
        let (mut s, mut rx) = testing::state();
        with_favorites(&mut s, 60);
        s.open_favorite_gifs(&mut Tx::default());
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        let settle = |rt: &mut rune::Runtime<State>| {
            for _ in 0..3 {
                rt.settle_all();
                rt.frame(1.0 / 60.0);
            }
        };
        settle(&mut rt);
        let first = previews_asked(&mut rx);
        assert!(first.contains(&gif("59").preview));
        assert!((9..=18).contains(&first.len()), "{}", first.len());
        rt.click("gif-star-0");
        settle(&mut rt);
        let next = previews_asked(&mut rx);
        assert_eq!(next, [gif(&(59 - first.len()).to_string()).preview]);
        let visible = |rt: &rune::Runtime<State>| {
            rt.state.composing.gifs.as_ref().unwrap().previews.visible().count()
        };
        assert_eq!(visible(&rt), first.len());
        rt.click(&format!("gif-tab-{}", tr("Browse")));
        settle(&mut rt);
        assert_eq!(visible(&rt), 0, "tiles of the other tab no longer count as in view");
    }

    #[test]
    fn the_gif_command_without_a_search_opens_favorites() {
        // Enter on the listed command, and sending it once completed or with its list closed.
        for (typed, escape) in [("/gif", false), ("/gi", false), ("/gif ", false), ("/gif", true), ("/gif ", true)] {
            let (mut s, _rx) = testing::state();
            scene_slash(&mut s);
            let mut tx = Tx::default();
            s.composing.draft_mut().clear();
            s.composing.draft_mut().focused = true;
            s.composing.draft_mut().insert(typed);
            s.sync_commands(&mut tx);
            let press = |s: &mut State, key: Key, tx: &mut Tx| s.on_key(&KeyEvent { key, mods: rune::Mods::default() }, tx);
            if escape {
                press(&mut s, Key::Escape, &mut tx);
            }
            if !press(&mut s, Key::Enter, &mut tx) {
                s.send_draft(&mut tx);
            }
            let picker = s.composing.gifs.as_ref().unwrap_or_else(|| panic!("{typed:?} {escape}"));
            assert!(picker.tab == Tab::Favorites);
            assert_eq!(s.composing.draft().text, "");
            assert!(s.overlays.notice.is_none());
        }
    }
}
