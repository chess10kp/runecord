//! The GIF picker: trending categories, search, and the account's favourites.

use super::super::settings_proto::Kind;
use super::*;
use crate::gif::{self, Gif};
use crate::model::percent_encode;
use crate::proto::{Msg, Wire};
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
    /// Trending searches: name and picture.
    categories: Vec<(String, String)>,
    results: Option<Results>,
    /// The search shown, and when a changed one runs.
    searched: String,
    due: Option<f64>,
    previews: HashMap<String, Image>,
    asked: HashSet<String>,
}

fn picture(v: &Value) -> Option<String> {
    let url = v.as_str()?;
    let url = match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_owned(),
    };
    gif::is_preview_url(&url).then_some(url)
}

impl State {
    pub(in crate::app) fn toggle_gif_picker(&mut self, tx: &mut Tx) {
        if self.close_gif_picker() {
            tx.focus("composer", false);
            return;
        }
        self.close_emoji_picker(tx);
        self.close_sticker_picker();
        self.composing.gifs = Some(Picker {
            query: TextEdit::default(),
            tab: Tab::Browse,
            categories: Vec::new(),
            results: None,
            searched: String::new(),
            due: None,
            previews: HashMap::new(),
            asked: HashSet::new(),
        });
        tx.focus_when_shown("gif-search-input", false);
        self.load_frecency();
        self.call(
            Request::get("/gifs/trending?media_format=tinygif&provider=tenor&locale=en-US"),
            |s, result, _| {
                let Some(picker) = &mut s.composing.gifs else {
                    return;
                };
                match result {
                    Ok(v) => {
                        let named = |c: &Value| Some((c["name"].as_str()?.to_owned(), picture(&c["src"])?));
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
        let path = match &query {
            Some(q) => format!(
                "/gifs/search?q={}&media_format=tinygif&provider=tenor&locale=en-US&limit=50",
                percent_encode(q)
            ),
            None => "/gifs/trending-gifs?media_format=tinygif&provider=tenor&locale=en-US&limit=50".into(),
        };
        self.call(Request::get(path), move |s, result, _| {
            let Some(picker) = &mut s.composing.gifs else {
                return;
            };
            if picker.searched != query.unwrap_or_default() {
                return;
            }
            picker.results = Some(match result {
                Ok(v) => Results::Loaded(gif::parse_all(&v)),
                Err(e) => Results::Failed(e),
            });
        });
    }

    pub(super) fn gif_picker_tick(&mut self, tx: &mut Tx) -> bool {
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
        let (Some(picker), Some(cache), Some(bytes)) = (&mut self.composing.gifs, &self.cache, bytes) else {
            return;
        };
        if picker.asked.contains(url) {
            let image = cache.load_scaled_with_limits(bytes.clone(), 200.0, 1.0, GIF_DECODE_LIMITS);
            picker.previews.insert(url.to_owned(), image);
        }
    }

    /// The account's favourite GIFs, newest first.
    fn favorite_gifs(&self) -> Vec<Gif> {
        let Some(all) = self.synced(Kind::Frecency) else {
            return Vec::new();
        };
        let mut found: Vec<(u64, Gif)> = all
            .msg(FAVORITES)
            .map_entries(1)
            .filter_map(|(url, g)| {
                let preview = picture(&json!(g.string(2)?))?;
                Some((g.varint(5).unwrap_or(0), Gif { url, preview }))
            })
            .collect();
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        found.into_iter().map(|f| f.1).collect()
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
    let frame = el().w_full().h(sc(TILE)).radius(sc(6.0)).fill(p.input);
    if let Some(image) = picker.previews.get(url) {
        return frame.pixels_fit(image.pixels(), SurfaceFit::Fill);
    }
    let url = url.to_owned();
    frame.on_visible(move |s: &mut State, on, _: &mut Tx| {
        if let Some(picker) = s.composing.gifs.as_mut().filter(|_| on)
            && picker.asked.insert(url.clone())
        {
            s.cmd(Cmd::GifPreview(url.clone()));
        }
    })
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
            tile(picker, &g.preview, p)
                .key(format!("gif-{i}"))
                .role("button")
                .label(tf!("Send GIF {i1}", i1 = i + 1))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.close_gif_picker();
                    s.send_special(json!({"content": send}), tr("Sending the GIF"), tx)
                }),
        )
        .child(
            el().key(format!("gif-star-{i}"))
                .role("button")
                .label(if favorite { tr("Remove from favorites") } else { tr("Add to favorites") })
                .pin(None, Some(sc(4.0)), Some(sc(4.0)), None)
                .size(sc(24.0), sc(24.0))
                .center()
                .radius(sc(4.0))
                .fill(Color::BLACK.alpha(0.55))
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
            None => &mut s.scratch,
        });
    let tab = |tab: Tab, label: &'static str| {
        segment(&format!("gif-tab-{label}"), label, picker.tab == tab, p, move |s: &mut State| {
            if let Some(picker) = &mut s.composing.gifs {
                picker.tab = tab;
            }
        })
    };
    let note = |t: String| text(t).font(style(13.0, 400.0)).color(p.muted).w_full().wrap();
    let favorites = s.favorite_gifs();
    let gifs = |list: &[Gif]| {
        let cells = list.iter().enumerate().map(|(i, g)| {
            let favorite = favorites.iter().any(|f| f.url == g.url);
            gif_cell(picker, i, g, favorite, p)
        });
        grid(cells.collect())
    };
    let body = match (picker.tab, &picker.results) {
        (Tab::Favorites, _) if favorites.is_empty() => {
            note(tr("No favorites yet. Press the star on a GIF to keep it here.").into())
        }
        (Tab::Favorites, _) => gifs(&favorites),
        (_, Some(Results::Loading)) => note(tr("Loading GIFs…").into()),
        (_, Some(Results::Failed(e))) => note(tf!("GIFs are unavailable: {e}", e = e)),
        (_, Some(Results::Loaded(list))) if list.is_empty() => note(tr("No GIFs found.").into()),
        (_, Some(Results::Loaded(list))) => gifs(list),
        (_, None) => {
            let named = |key: String, label: &str, tile: El, on: Box<dyn Fn(&mut State)>| {
                el().key(key)
                    .role("button")
                    .label(label.to_owned())
                    .w_full()
                    .h(sc(TILE))
                    .child(tile)
                    .child(
                        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                            .center()
                            .radius(sc(6.0))
                            .fill(Color::BLACK.alpha(0.45))
                            .child(text(label.to_owned()).font(style(14.0, 700.0)).color(Color::WHITE)),
                    )
                    .on_press(move |s: &mut State| on(s))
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
                    .child(input.min_w(sc(140.0)))
                    .child(tab(Tab::Browse, tr("Browse")))
                    .child(tab(Tab::Favorites, tr("Favorites"))),
            )
            .child(
                col()
                    .key("gif-list")
                    .w_full()
                    .h(sc(300.0))
                    .scroll(ScrollSpec::default())
                    .child(body),
            ),
    )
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
        assert_eq!(s.favorite_gifs(), [gif("b"), gif("a")]);
        s.toggle_favorite_gif(&gif("b"));
        assert_eq!(s.favorite_gifs(), [gif("a")]);
        assert_eq!(s.synced(Kind::Frecency).unwrap().msg(FAVORITES).varint(2), Some(1));
        assert_eq!(testing::next_call(&mut rx).unwrap().1.path, "/users/@me/settings-proto/2");
    }
}
