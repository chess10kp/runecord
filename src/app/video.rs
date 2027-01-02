//! The call as pictures: cameras, screen shares, and what to share.

use super::dialog::{Dialog, Field, PageKind, Tone, button};
use super::icons::Round;
use super::*;
use crate::config::{Background, Tint};
use crate::worker::effects::{self, Look, Refused};
use crate::worker::{CameraTest, Quality, may_share, picture};
use std::cell::Cell;

#[derive(Default)]
pub struct Video {
    /// The call takes the place of the chat.
    open: bool,
    /// The one tile shown large.
    focus: Option<String>,
    /// The call fills the screen, whether one tile is large or not.
    full: bool,
    /// We told the window to fill the screen. Outlives the account, as the window does.
    window_full: bool,
    /// What the tiles have to share, before scale, as last laid out.
    room: Cell<[f32; 2]>,
    /// How tall the window is, before scale.
    height: Cell<f32>,
    preview: Option<CameraTest>,
    /// Camera effects being tried; only the preview has them until they are applied.
    trying: Option<Look>,
    /// A background picture was asked for since the page was opened.
    choosing: bool,
    /// Pages that were open when the camera was first used; the last of them shows the preview.
    pages: usize,
}

impl Video {
    /// Takes over the window from an account that is no longer shown. The full screen ends with
    /// that account, which the next tick tells the window.
    pub(super) fn take_window(&mut self, from: &mut Video) {
        self.window_full = std::mem::take(&mut from.window_full);
        from.full = false;
    }

    fn sync_window(&mut self, tx: &mut Tx) {
        if self.window_full != self.full {
            self.window_full = self.full;
            tx.set_full_screen(self.full);
        }
    }
}

/// One picture (or avatar) of the call.
struct Tile {
    /// What `picture` knows it by.
    key: String,
    user: String,
    screen: bool,
}

const HEIGHTS: [u32; 4] = [720, 1080, 1440, 2160];
const RATES: [u32; 3] = [15, 30, 60];

const BACKGROUNDS: [Background; 7] = [Background::None, Background::LightBlur, Background::StrongBlur, Background::Studio, Background::Sunset, Background::Hills, Background::Image];
const TINTS: [Tint; 6] = [Tint::None, Tint::Grey, Tint::Sepia, Tint::Warm, Tint::Cool, Tint::Bright];

// Sizes before scale.
const GAP: f32 = 8.0;
/// A tile's width for its height.
const RATIO: f32 = 16.0 / 9.0;
/// Narrower tiles would cover the avatar with the name, so the grid scrolls instead.
const TILE_MIN: f32 = 120.0;
/// A tile beside a large one.
const STRIP: [f32; 2] = [144.0, 81.0];
/// Someone in a stage's audience.
const LISTENER: [f32; 2] = [88.0, 80.0];
/// Shorter windows have no room for a call above the conversation.
const DOCK_WINDOW: f32 = 560.0;

/// How tiles of one size share a room.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    columns: usize,
    /// Of each tile, before scale.
    size: [f32; 2],
    /// They don't all fit at a readable size.
    scrolls: bool,
}

/// The columns that leave `count` tiles the largest in a room.
fn fit_tiles(count: usize, [width, height]: [f32; 2]) -> Grid {
    let share = |n: usize, room: f32| (room - GAP * (n - 1) as f32) / n as f32;
    let fit = |columns: usize| share(columns, width).min(share(count.div_ceil(columns).max(1), height) * RATIO);
    let columns = (1..=count.max(1)).fold(1, |best, n| if fit(n) > fit(best) { n } else { best });
    let grid = |columns, width: f32, scrolls| Grid { columns, size: [width, width / RATIO], scrolls };
    let best = fit(columns).floor();
    if best >= TILE_MIN.min(width.floor()) {
        return grid(columns, best, false);
    }
    let columns = (((width + GAP) / (TILE_MIN + GAP)) as usize).max(1);
    grid(columns, share(columns, width).floor().max(1.0), true)
}

impl State {
    pub(super) fn call_shown(&self) -> bool {
        self.video.open && self.voice_call.is_connected()
    }

    /// A private call sits above its own conversation, where the window leaves room for both.
    fn call_docked(&self) -> bool {
        !self.video.open
            && self.voice_call.guild().is_none()
            && self.voice_call.channel().is_some_and(|c| self.location.channel.as_deref() == Some(c))
            && !self.is_single_pane()
            && self.video.height.get() >= DOCK_WINDOW
    }

    /// The call's tiles are somewhere in the window.
    pub(super) fn call_seen(&self) -> bool {
        self.voice_call.is_connected() && (self.video.open || self.fills_screen() || self.call_docked())
    }

    /// Nothing else is open that Escape would close first.
    pub(super) fn call_on_top(&self) -> bool {
        self.location.screen == Screen::Main
            && self.overlays.dialog.is_none()
            && self.overlays.pages.is_empty()
            && self.overlays.menu.is_none()
            && self.people.profile().is_none()
            && self.palette.switcher.is_none()
            && self.palette.inbox.is_none()
            && !self.palette.shortcuts_open
    }

    pub(super) fn note_window_height(&self, height: f32) {
        self.video.height.set(height);
    }

    pub(super) fn note_call_room(&self, room: [f32; 2]) {
        self.video.room.set(room);
    }

    pub(super) fn show_call(&mut self, on: bool) {
        self.video.open = on;
        self.video.focus = None;
        if on {
            // Its way back is to the chat.
            self.location.behind = None;
        }
    }

    pub(super) fn toggle_camera(&mut self) {
        let ((guild, Some(channel)), on) = (self.voice_place(), !self.voice_call.camera()) else { return };
        self.voice_call.set_camera(on);
        self.voice_state(guild, Some(channel), self.voice_call.muted(), self.voice_call.deafened());
        if on && !self.call_seen() {
            self.video.open = true;
        }
    }

    pub(super) fn camera_failed(&mut self, why: &str) {
        self.overlays.notice = Some(tf!("Could not use the camera: {why}", why = why));
        if self.voice_call.camera() {
            self.toggle_camera();
        }
    }

    pub(super) fn may_show_video(&self) -> bool {
        self.voice_call.guild().is_none() || (!self.in_audience() && self.voice_call.channel().is_some_and(|c| self.can(c, perm::STREAM)))
    }

    fn boost_tier(&self) -> u8 {
        self.voice_call.guild().and_then(|g| self.guilds.info(g)).map_or(0, |info| info.premium_tier)
    }

    fn share_choices(&self) -> Vec<Quality> {
        let premium = self.session.me.as_ref().map_or(0, |me| me.premium_type);
        let all = HEIGHTS.iter().flat_map(|h| RATES.iter().map(|f| Quality { height: *h, fps: *f }));
        all.filter(|q| may_share(*q, premium, self.boost_tier())).collect()
    }

    /// Stops sharing, or asks what to share.
    pub(super) fn ask_screen_share(&mut self, tx: &mut Tx) {
        if self.voice_call.sharing() {
            return self.toggle_screen_share();
        }
        let choices = self.share_choices();
        let cfg = crate::config::get();
        let now = (choices.iter().map(|q| q.height).filter(|h| *h <= cfg.share_height).max().unwrap_or(720), choices.iter().map(|q| q.fps).filter(|f| *f <= cfg.share_fps).max().unwrap_or(30));
        let mut heights: Vec<u32> = choices.iter().map(|q| q.height).collect();
        heights.dedup();
        let rates: Vec<u32> = RATES.into_iter().filter(|f| choices.iter().any(|q| q.fps == *f)).collect();
        let mut fields = vec![
            Field::segments("height", tr("Resolution"), heights.iter().map(|h| (h.to_string(), format!("{h}p"))), &now.0.to_string()),
            Field::segments("fps", tr("Frames per second"), rates.iter().map(|f| (f.to_string(), f.to_string())), &now.1.to_string()),
            Field::toggle("sound", tr("Share the sound of other programs"), cfg.share_sound),
        ];
        if choices.len() < HEIGHTS.len() * RATES.len() {
            fields.push(Field::note(tr("Higher quality needs Nitro or a boosted server.")));
        }
        self.open_dialog(Dialog::new(tr("Share your screen"), tr("Choose what to share"), fields, |s, v, _| {
            let number = |k: &str| v.text(k).parse().unwrap_or(0);
            let (height, fps, sound) = (number("height"), number("fps"), v.on("sound"));
            tweak(s, |c| (c.share_height, c.share_fps, c.share_sound) = (height, fps, sound));
            s.close_dialog();
            s.toggle_screen_share();
        }), tx);
    }

    /// Everyone's tile, shared screens first; a stage's audience has none.
    fn call_tiles(&self) -> Vec<Tile> {
        let Some(channel) = self.voice_call.channel() else { return Vec::new() };
        let stage = self.in_stage();
        let mut people: Vec<&String> = self.voice_call.participants_in(channel).map(|(user, _)| user).filter(|user| !(stage && self.listens(user))).collect();
        people.sort_by_cached_key(|user| (voice_display_name(self, user).to_lowercase(), *user));
        let screens = people.iter().filter(|u| self.voice_call.is_live(u)).map(|u| self.tile(channel, u, true));
        let faces = people.iter().map(|u| self.tile(channel, u, false));
        screens.chain(faces).collect()
    }

    fn tile(&self, channel: &str, user: &str, screen: bool) -> Tile {
        let key = match self.voice_call.guild() {
            _ if !screen => format!("camera:{user}"),
            Some(guild) => format!("stream:guild:{guild}:{channel}:{user}"),
            None => format!("stream:call:{channel}:{user}"),
        };
        Tile { key, user: user.to_owned(), screen }
    }

    /// The tile shown large, while its person is still here and still shares.
    fn large_tile(&self) -> Option<Tile> {
        let key = self.video.focus.as_ref()?;
        let channel = self.voice_call.channel()?;
        let user = key.rsplit(':').next()?;
        let screen = key.starts_with("stream:");
        let here = self.voice_call.participant(user).is_some_and(|at| at.channel == channel) && !(self.in_stage() && self.listens(user));
        if !here || (screen && !self.voice_call.is_live(user)) {
            return None;
        }
        Some(self.tile(channel, user, screen)).filter(|tile| tile.key == *key)
    }

    /// The call is over the whole window; whatever opens in its place ends that.
    pub(super) fn fills_screen(&self) -> bool {
        self.video.full && self.voice_call.is_connected() && self.location.screen == Screen::Main && self.overlays.pages.is_empty()
    }

    /// Escape leaves the full screen first, then the large picture.
    pub(super) fn leave_picture(&mut self, tx: &mut Tx) -> bool {
        if self.video.full {
            self.toggle_full(tx);
            return true;
        }
        self.call_shown() && self.back_to_grid()
    }

    /// Returns false when no tile was large.
    pub(super) fn back_to_grid(&mut self) -> bool {
        let large = self.large_tile().is_some();
        self.video.focus = None;
        large
    }

    fn toggle_full(&mut self, tx: &mut Tx) {
        self.video.full = !self.video.full;
        self.video.sync_window(tx);
    }

    /// Returns true when something changed.
    pub(super) fn video_tick(&mut self, tx: &mut Tx) -> bool {
        let shown = |v: &Video| (v.open, v.full, v.focus.is_some(), v.preview.is_some(), v.trying.is_some());
        let before = shown(&self.video);
        if !self.voice_call.is_connected() {
            self.show_call(false);
        }
        self.video.full = self.fills_screen();
        self.video.sync_window(tx);
        // Without us in it, the list of who is here is still on its way.
        if self.video.focus.is_some() && self.voice_call.in_voice(self.my_id()) && self.large_tile().is_none() {
            self.video.focus = None;
        }
        if self.camera_page_used() && !self.camera_page_open() {
            self.leave_camera_page();
        }
        shown(&self.video) != before
    }

    fn camera_page_used(&self) -> bool {
        self.video.preview.is_some() || self.video.trying.is_some() || self.video.choosing
    }

    /// The page the preview is on is still open, maybe under another one. In the settings that
    /// takes its section too.
    fn camera_page_open(&self) -> bool {
        let page = self.video.pages.checked_sub(1).and_then(|at| self.overlays.pages.get(at));
        page.is_some_and(|page| page.kind != PageKind::UserSettings || self.settings_section() == SettingsPage::Voice)
    }

    /// Remembers the open page as the one that uses the camera, unless one does already.
    fn use_camera_page(&mut self) {
        if !self.camera_page_used() {
            self.video.pages = self.overlays.pages.len();
        }
    }

    /// The program may go on in the tray, where nobody would see that the camera is on.
    pub fn window_closed(&mut self) {
        self.window_focus(false);
        self.leave_camera_page();
    }

    #[cfg(test)]
    pub(super) fn previewing(&self) -> bool {
        self.video.preview.is_some() || self.video.trying.is_some()
    }

    /// Turns the preview off and forgets what was tried.
    pub(super) fn leave_camera_page(&mut self) {
        self.video.preview = None;
        self.video.trying = None;
        if std::mem::take(&mut self.video.choosing) {
            forget_tried_pictures();
        }
    }

    pub(super) fn toggle_camera_preview(&mut self) {
        if self.video.preview.take().is_none() {
            self.start_camera_preview();
        }
    }

    fn start_camera_preview(&mut self) {
        if self.video.preview.is_some() {
            return;
        }
        self.use_camera_page();
        self.video.preview = Some(CameraTest::start(&crate::config::get().camera_device, self.shown_look(), |error| {
            if let Some(app) = notify::tray::APP.get() {
                app.update(move |s: &mut State, _| {
                    s.video.preview = None;
                    s.overlays.notice = Some(tf!("Could not use the camera: {why}", why = error));
                });
            }
        }));
    }

    /// The camera and its effects, with a preview, from the call.
    fn open_camera_page(&mut self) {
        self.open_page(tr("Camera and effects"), camera_page);
        self.start_camera_preview();
    }

    fn shown_look(&self) -> Look {
        self.video.trying.clone().unwrap_or_else(Look::chosen)
    }

    /// Changes the look of the preview only.
    fn try_look(&mut self, change: impl FnOnce(&mut Look)) {
        let mut look = self.shown_look();
        change(&mut look);
        if let Some(preview) = &self.video.preview {
            preview.show(look.clone());
        }
        self.use_camera_page();
        self.video.trying = Some(look).filter(|look| *look != Look::chosen());
    }

    /// The camera in the call takes the new look with its next picture.
    fn apply_look(&mut self) {
        if let Some(look) = self.video.trying.take() {
            tweak(self, |c| look.store(c));
        }
    }

    fn discard_look(&mut self) {
        self.video.trying = None;
        if let Some(preview) = &self.video.preview {
            preview.show(Look::chosen());
        }
    }

    fn turn_camera_on(&mut self) {
        self.apply_look();
        self.leave_camera_page();
        self.close_page();
        if !self.voice_call.camera() {
            self.toggle_camera();
        }
    }

    fn choose_background(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: tr("Choose a background picture").into(),
            filters: vec![(tr("Images").into(), ["png", "jpg", "jpeg", "webp"].map(String::from).to_vec())],
            ..Default::default()
        };
        self.use_camera_page();
        self.video.choosing = true;
        tx.open_files(options, |s: &mut State, result, _| {
            let file = match result {
                Ok(paths) => paths.and_then(|p| p.into_iter().next()),
                Err(e) => return s.overlays.notice = Some(tf!("File picker failed: {e}", e = e)),
            };
            let (Some(file), Some(app)) = (file, notify::tray::APP.get().cloned()) else { return };
            // Large photos take a moment.
            std::thread::spawn(move || {
                let taken = match effects::directory() {
                    Some(dir) => effects::import(&file, &dir),
                    None => Err(Refused::Disk(tr("no home directory").into())),
                };
                app.update(move |s: &mut State, _| {
                    if s.background_taken(taken) {
                        s.start_camera_preview();
                    }
                });
            });
        });
    }

    /// Whether the picture is now being tried.
    fn background_taken(&mut self, taken: Result<String, Refused>) -> bool {
        match taken {
            // The page was left meanwhile.
            Ok(_) if !self.video.choosing => forget_tried_pictures(),
            Ok(image) => {
                self.try_look(|look| (look.background, look.image) = (Background::Image, image));
                return true;
            }
            Err(Refused::Picture) => self.overlays.notice = Some(tr("Choose a PNG, JPEG or WebP picture of at most 20 MB and 50 megapixels.").into()),
            Err(Refused::Disk(why)) => self.overlays.notice = Some(tf!("Could not keep the picture: {why}", why = why)),
        }
        false
    }
}

/// Deletes background pictures that were chosen but not applied, and ones since replaced.
fn forget_tried_pictures() {
    if let Some(dir) = effects::directory() {
        effects::keep_only(&dir, &Look::chosen().image);
    }
}

/// A small round button on a tile.
fn tile_action(key: String, label: &str, glyph: &'static rune::Icon, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().key(key)
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .focus_ring(sc(2.0), -sc(2.0), Color::WHITE)
        .size(sc(24.0), sc(24.0))
        .center()
        .radius(sc(12.0))
        .over_picture(0.65)
        .child(rune::icon(glyph, sc(14.0)).color(Color::WHITE))
        .on_press(press)
}

fn tile_view(s: &State, tile: &Tile, [width, height]: [f32; 2], p: &Pal) -> El {
    let person = s.voice_user(&tile.user);
    let mine = s.session.me.as_ref().is_some_and(|me| me.id == tile.user);
    let name = voice_display_name(s, &tile.user);
    let speaking = !tile.screen && s.is_speaking(&tile.user);
    let held = if tile.screen { None } else { s.voice_held(&tile.user) };
    let shown = if tile.screen { tf!("{name}'s screen", name = name) } else { name.clone() };
    let words = if speaking { tr(" · speaking") } else { held.as_ref().map_or("", |h| h.words) };
    let picture = picture::picture(&tile.key);
    let preview = if tile.screen && picture.is_none() { s.voice_call.preview(&tile.user) } else { None };
    let cover = || el().pin(Some(sc(2.0)), Some(sc(2.0)), Some(sc(2.0)), Some(sc(2.0))).radius(sc(6.0));
    // In a low tile the name needs its own line under the avatar.
    let small = height < 140.0;
    let middle = |content: El| el().w_full().h(sc(if small { height - 30.0 } else { height })).center().child(content);
    let mut out = col()
        .key(format!("tile-{}", tile.key))
        .role("button")
        .label(format!("{shown}{words}"))
        .focusable(true)
        .focus_ring(sc(2.0), -sc(2.0), if picture.is_some() { Color::WHITE } else { p.text })
        .size(sc(width), sc(height))
        .radius(sc(8.0))
        .fill(if picture.is_some() { Color::BLACK } else { p.panel })
        // A picture leaves its edge free, which then shows this as a frame.
        .reacts(p.selected)
        .border(sc(2.0), if speaking { p.green } else { Color::TRANSPARENT });
    let mut watched = None;
    if tile.screen && !mine {
        let stream = tile.key.trim_start_matches("stream:");
        if s.voice_call.watching() == Some(stream) {
            watched = Some(stream.to_owned());
        }
    }
    out = match picture {
        Some(surface) => out.child(cover().native_surface(&surface, SurfaceFit::Fit)),
        None if tile.screen => {
            if let Some(image) = preview {
                // Dimmed, as it is only a still of a while ago.
                out = out.child(cover().pixels_fit(image.pixels(), SurfaceFit::Fill)).child(cover().fill(Color::BLACK.alpha(0.5)));
            }
            out.child(middle(if mine || watched.is_some() {
                text(tr("Loading the picture…"))
                    .font(style(if small { 12.0 } else { 14.0 }, 500.0))
                    .color(if preview.is_some() { Color::WHITE } else { p.muted })
                    .max_lines(1)
            } else {
                let (key, stream) = (tile.key.clone(), tile.key.trim_start_matches("stream:").to_owned());
                button(format!("tile-watch-{}", tile.user), tr("Watch"), Tone::Primary, p, move |s, _| {
                    s.toggle_watch_key(&stream);
                    s.video.focus = Some(key.clone());
                })
                .label(tf!("Watch {name}", name = name))
            }))
        }
        None => {
            let size = if small { (height - 30.0) * 0.8 } else { (height * 0.5).min(120.0) };
            out.child(middle(avatar(s, person.display(), &tile.user, size, person.avatar_url(), p)))
        }
    };
    let mut tag = row().shrink().min_w(0.0).h(sc(22.0)).px(sc(6.0)).gap(sc(4.0)).center_y().radius(sc(4.0)).fill(Color::BLACK.alpha(0.65));
    if tile.screen {
        tag = tag.child(rune::icon(&icons::SCREEN, sc(14.0)).color(Color::WHITE));
    }
    if let Some(held) = &held {
        // Light enough to be read on the dark tag in every theme.
        tag = tag.child(rune::icon(held.glyph, sc(14.0)).color(if held.by_server { c("#ff8a8c") } else { Color::WHITE }));
    }
    tag = tag.child(text(shown).font(style(12.0, 600.0)).color(Color::WHITE).max_lines(1).shrink().min_w(0.0));
    let mut bar = row().pin(Some(sc(6.0)), None, Some(sc(6.0)), Some(sc(6.0))).gap(sc(4.0)).center_y().child(tag).child(el().grow(1.0));
    if let Some(stream) = watched {
        bar = bar.child(tile_action(format!("tile-stop-{}", tile.user), &tf!("Stop watching {name}", name = name), &icons::CLOSE, move |s, _| {
            s.toggle_watch_key(&stream);
        }));
    }
    if width >= 180.0 {
        let menu = person.clone();
        let key = format!("tile-more-{}", tile.key);
        bar = bar.child(tile_action(key.clone(), tr("More"), &icons::MORE, move |s, tx| {
            s.open_menu_from(key.clone(), s.user_menu(&menu), tx)
        }));
    }
    if tile.screen {
        out = out.child(calls::live_badge().pin(None, Some(sc(8.0)), Some(sc(8.0)), None));
    }
    let key = tile.key.clone();
    out.child(bar)
        .on_press(move |s: &mut State| s.video.focus = if s.video.focus.as_ref() == Some(&key) { None } else { Some(key.clone()) })
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&person)))
}

fn tile_lines(s: &State, tiles: &[Tile], grid: &Grid, p: &Pal) -> Vec<El> {
    tiles.chunks(grid.columns).map(|line| row().gap(sc(GAP)).children(line.iter().map(|t| tile_view(s, t, grid.size, p)))).collect()
}

/// Everyone alike; only tiles near the viewport are built when they don't all fit.
fn grid_view(s: &State, tiles: Vec<Tile>, room: [f32; 2], p: &Pal) -> El {
    let grid = fit_tiles(tiles.len(), room);
    if !grid.scrolls {
        return col().w_full().h_full().center().gap(sc(GAP)).children(tile_lines(s, &tiles, &grid, p));
    }
    let tiles: Rc<[Tile]> = tiles.into();
    let (keys, colors, [width, height]) = (tiles.clone(), p.clone(), grid.size);
    col().key("call-scroll").w_full().h_full().items_center().scroll(ScrollSpec::default()).child(
        col()
            .key("call-grid")
            .w(sc(grid.columns as f32 * (width + GAP) - GAP))
            .gap(sc(GAP))
            .virtual_grid(
                tiles.len(),
                (sc(width), sc(height)),
                move |_: &State, i| format!("tile-{}", keys[i].key).into(),
                move |s: &State, i| tile_view(s, &tiles[i], [width, height], &colors),
            )
            .virtual_grid_cols(grid.columns),
    )
    .slim_bar(p)
}

/// One tile large, and the others in a strip where there is height for it.
fn focus_view(s: &State, large: &Tile, tiles: Vec<Tile>, [width, height]: [f32; 2], p: &Pal) -> El {
    let strip = !tiles.is_empty() && height >= 200.0;
    let rest = if strip { height - STRIP[1] - GAP } else { height };
    let view = col().w_full().h_full().gap(sc(GAP)).child(tile_view(s, large, [width, rest], p));
    if !strip {
        return view;
    }
    let tiles: Rc<[Tile]> = tiles.into();
    let (keys, colors) = (tiles.clone(), p.clone());
    view.child(
        row().key("call-strip").w_full().h(sc(STRIP[1])).scroll_x().scroll_x_wheel(true).child(
            row().key("call-strip-tiles").h_full().gap(sc(GAP)).virtual_cols(
                tiles.len(),
                sc(STRIP[0]),
                move |_: &State, i| format!("tile-{}", keys[i].key).into(),
                move |s: &State, i| tile_view(s, &tiles[i], STRIP, &colors),
            ),
        )
        .slim_bar_x(p),
    )
}

/// A stage: who speaks as tiles, and under them the audience.
fn stage_view(s: &State, tiles: Vec<Tile>, [width, height]: [f32; 2], p: &Pal) -> El {
    let speakers = tiles.iter().filter(|t| !t.screen).count();
    let audience = s.audience();
    let heading = |glyph: &'static rune::Icon, label: &str, count: usize| {
        row()
            .w_full()
            .gap(sc(6.0))
            .center_y()
            .child(rune::icon(glyph, sc(16.0)).color(p.muted))
            .child(text(format!("{label} — {count}")).font(style(13.0, 600.0)).color(p.text))
    };
    let mut view = col().key("call-scroll").w_full().h_full().gap(sc(GAP)).items_center().scroll(ScrollSpec::default()).child(heading(&icons::MIC, tr("Speakers"), speakers));
    view = if tiles.is_empty() {
        view.child(text(tr("No one is speaking yet.")).font(style(14.0, 400.0)).color(p.muted).w_full().wrap())
    } else {
        // The audience stays in view under them.
        let room = [width, if audience.is_empty() { height - 30.0 } else { height * 0.55 }];
        view.children(tile_lines(s, &tiles, &fit_tiles(tiles.len(), room), p))
    };
    if audience.is_empty() {
        return view.slim_bar(p);
    }
    let (keys, colors) = (audience.clone(), p.clone());
    view.child(heading(&icons::PEOPLE, tr("Audience"), audience.len())).child(
        col().key("call-audience").w_full().gap(sc(GAP)).virtual_grid(
            audience.len(),
            (sc(LISTENER[0]), sc(LISTENER[1])),
            move |_: &State, i| format!("audience-{}", keys[i]).into(),
            move |s: &State, i| listener_view(s, &audience[i], &colors),
        ),
    )
    .slim_bar(p)
}

fn listener_view(s: &State, user: &str, p: &Pal) -> El {
    let person = s.voice_user(user);
    let name = voice_display_name(s, user);
    let hand = s.raised_hand(user);
    let (menu, key) = (person.clone(), format!("audience-{user}"));
    let face = el().child(avatar(s, person.display(), user, 44.0, person.avatar_url(), p)).children(hand.then(|| {
        el().pin(None, None, Some(sc(-6.0)), Some(sc(-4.0)))
            .size(sc(22.0), sc(22.0))
            .center()
            .radius(sc(11.0))
            .fill(p.blurple)
            .child(rune::icon(&icons::HAND, sc(13.0)).color(Color::WHITE))
    }));
    col()
        .key(format!("audience-{user}"))
        .role("button")
        .label(format!("{name}{}", if hand { tr(" · raised hand") } else { "" }))
        .focusable(true)
        .size(sc(LISTENER[0]), sc(LISTENER[1]))
        .center()
        .gap(sc(6.0))
        .radius(control_radius())
        .reacts(p.hover)
        .child(face)
        .child(text(name).font(style(12.0, 500.0)).color(p.body).w_full().px(sc(4.0)).align(rune::Align::Center).max_lines(1))
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_menu_from(key.clone(), s.user_menu(&menu), tx))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&person)))
}

/// What we can do in the call, as round buttons under it.
fn controls(s: &State, p: &Pal) -> El {
    let call = &s.voice_call;
    let audience = s.in_audience();
    let mut out = row().key("call-controls").flex_wrap().justify_center().gap(sc(8.0));
    if !audience {
        let (label, glyph, look) = if call.muted() { (tr("Unmute microphone"), &icons::MIC_OFF, Round::Held) } else { (tr("Mute microphone"), &icons::MIC, Round::Plain) };
        out = out.child(icons::round_button("call-mute", label, glyph, look, p, |s, _| s.toggle_voice_mute()));
    }
    let (label, glyph, look) = if call.deafened() { (tr("Undeafen"), &icons::HEADPHONES_OFF, Round::Held) } else { (tr("Deafen"), &icons::HEADPHONES, Round::Plain) };
    out = out.child(icons::round_button("call-deafen", label, glyph, look, p, |s, _| s.toggle_voice_deafen()));
    if s.may_show_video() {
        let (label, glyph, look) = camera_face(s);
        out = out.child(icons::round_button("call-camera", label, glyph, look, p, |s, _| s.toggle_camera()));
        // Lit while others see them.
        let used = call.camera() && !Look::chosen().is_plain();
        let look = if used { Round::On } else { Round::Plain };
        let button = icons::round_button("call-effects", tr("Camera and effects"), &icons::EFFECTS, look, p, |s, _| s.open_camera_page());
        out = out.child(icons::pressed(button, used));
        if call.guild().is_some() {
            let (label, glyph, look) = share_face(s);
            out = out.child(icons::round_button("call-share", label, glyph, look, p, State::ask_screen_share));
        }
    }
    if let Some(channel) = call.channel() {
        // An invitation has its own line above the tiles.
        for step in s.stage_steps(channel).iter().copied().filter(|step| !step.answers()) {
            let id = channel.to_owned();
            out = out.child(icons::round_button(format!("call-{}", step.key()), step.label(), step.glyph(), Round::Plain, p, move |s, _| s.take_stage_step(&id, step)));
        }
    }
    if s.fills_screen() {
        out = out.child(icons::round_button("call-full", tr("Leave full screen"), &icons::LESS, Round::Plain, p, State::toggle_full));
    } else if s.call_docked() {
        out = out.child(icons::round_button("call-expand", tr("Expand the call"), &icons::EXPAND, Round::Plain, p, |s, _| s.show_call(true)));
    }
    out.child(icons::round_button("call-leave", tr("Leave call"), &icons::HANG_UP, Round::Leave, p, |s, _| s.disconnect_voice()))
}

pub(super) fn camera_face(s: &State) -> (&'static str, &'static rune::Icon, Round) {
    if s.voice_call.camera() { (tr("Turn off camera"), &icons::CAMERA, Round::On) } else { (tr("Turn on camera"), &icons::CAMERA_OFF, Round::Plain) }
}

pub(super) fn share_face(s: &State) -> (&'static str, &'static rune::Icon, Round) {
    if s.voice_call.sharing() { (tr("Stop sharing"), &icons::SHARE_OFF, Round::On) } else { (tr("Share your screen"), &icons::SHARE, Round::Plain) }
}

/// The tiles with what is going on above them and the controls below.
fn call_body(s: &State, p: &Pal) -> El {
    let mut tiles = s.call_tiles();
    let room = match s.video.room.get() {
        [w, h] if w > 0.0 && h > 0.0 => [w, h],
        // Nothing has been laid out yet.
        _ => [480.0, 270.0],
    };
    let shown = match s.large_tile() {
        Some(large) => {
            tiles.retain(|t| t.key != large.key);
            focus_view(s, &large, tiles, room, p)
        }
        None if s.in_stage() => stage_view(s, tiles, room, p),
        None => grid_view(s, tiles, room, p),
    };
    col()
        .w_full()
        .h(0.0)
        .grow(1.0)
        .min_h(0.0)
        .padding(sc(12.0))
        .gap(sc(8.0))
        .children(s.call_trouble(p).map(|(words, color)| {
            text(words).key("call-status").role("status").font(style(13.0, 600.0)).color(color).w_full().align(rune::Align::Center).wrap().max_lines(2)
        }))
        .children(calls::invitation_view(s, p))
        .child(el().key("call-stage").w_full().h(0.0).grow(1.0).min_h(0.0).child(shown))
        .child(row().w_full().justify_center().child(controls(s, p)))
}

fn call_alerts(alerts: Vec<El>) -> Option<El> {
    (!alerts.is_empty()).then(|| col().w_full().px(sc(12.0)).pt(sc(12.0)).gap(sc(8.0)).children(alerts))
}

/// The call instead of the chat.
pub(super) fn call_view(s: &State, p: &Pal) -> El {
    let narrow = s.is_single_pane();
    let channel = s.voice_call.channel().and_then(|id| s.channel(id));
    let glyph = match channel {
        Some(c) if c.is_dm() => &icons::PHONE,
        _ if s.in_stage() => &icons::STAGE,
        _ => &icons::SPEAKER,
    };
    let about = if narrow { String::new() } else { s.call_about().unwrap_or_default() };
    let head = row()
        .w_full()
        .h(sc(48.0))
        .px(sc(if narrow { 8.0 } else { 16.0 }))
        .gap(sc(8.0))
        .center_y()
        .children(narrow.then(|| icons::icon_button("call-chat", tr("Back to chat"), &icons::BACK, false, p, |s, _| s.show_call(false))))
        .child(rune::icon(glyph, sc(20.0)).color(p.muted))
        .child(text(channel.map(Channel::title).unwrap_or_default()).font(style(16.0, 700.0)).color(p.text).max_lines(1).shrink().min_w(0.0))
        .child(text(about).font(style(13.0, 400.0)).color(p.muted).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
        .child(icons::icon_button("call-full-open", tr("Full screen"), &icons::MORE_ROOM, false, p, State::toggle_full))
        .children((!narrow).then(|| button("call-chat", tr("Back to chat"), Tone::Plain, p, |s, _| s.show_call(false))));
    col()
        .key("call-view")
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.rail)
        .child(head)
        .child(divider(p.edge))
        .children(call_alerts(shell::pane_alerts(s, p)))
        // Drawn over everything instead while it fills the screen.
        .children((!s.fills_screen()).then(|| call_body(s, p)))
}

/// How much of the chat's height a private call takes.
pub(super) fn dock_height(s: &State) -> f32 {
    if s.call_docked() && s.voice_call.is_connected() { sc((s.video.height.get() * 0.42).clamp(230.0, 420.0)) } else { 0.0 }
}

/// A private call above its conversation.
pub(super) fn dock_view(s: &State, p: &Pal) -> Option<El> {
    let height = dock_height(s);
    (height > 0.0).then(|| {
        col().key("call-dock").w_full().h(height).fill(p.rail).children((!s.fills_screen()).then(|| call_body(s, p))).child(divider(p.edge))
    })
}

/// The call over everything.
pub(super) fn full_view(s: &State, p: &Pal) -> Option<El> {
    if !s.fills_screen() {
        return None;
    }
    let over = popup(col()).key("full-picture").role("dialog").label(tr("Full screen")).modal_trap().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let alerts = call_alerts(alerts_view(s, p));
    let Some(tile) = s.large_tile() else {
        return Some(over.fill(p.rail).children(alerts).child(call_body(s, p)));
    };
    let size = [s.admin.width.get(), s.video.height.get()];
    // Faint until pointed at or reached by key, so the picture stays clear.
    // It is on black in every theme.
    let bar = row().hover_group().w_full().justify_center().child(controls(s, &pal(Mode::Dark, true)).group_opacity(0.45, 1.0));
    Some(
        over.fill(Color::BLACK)
            .child(tile_view(s, &tile, size, p))
            .child(col().pin(Some(0.0), None, Some(0.0), Some(sc(36.0))).gap(sc(12.0)).children(alerts).child(bar)),
    )
}

/// The camera and its effects, opened from the call.
fn camera_page(s: &State, p: &Pal) -> El {
    setting_list(camera_settings(s, p), p)
}

/// Choosing and trying the camera and its effects, for the voice settings and the call.
pub(super) fn camera_settings(s: &State, p: &Pal) -> Vec<El> {
    let cfg = crate::config::get();
    // A scene doesn't depend on the cameras of the computer it is drawn on.
    let known = if crate::drawing_scene() { Vec::new() } else { rune::media::camera::Camera::devices() };
    let mut list = col().w_full().py(sc(12.0)).gap(sc(6.0)).child(text(tr("Camera")).font(style(16.0, 600.0)).color(p.text));
    if known.is_empty() {
        list = list.child(text(tr("No camera is connected.")).font(style(13.0, 400.0)).color(p.muted));
    }
    for camera in known {
        let (id, name) = (camera.id().to_owned(), camera.name().to_owned());
        let picked = id == cfg.camera_device;
        list = list.child(
            el().key(format!("camera-{id}")).role("radio").label(name.clone()).checked(picked).focusable(true).w_full().min_h(sc(32.0)).px(sc(10.0)).center_y().radius(sc(4.0))
                .chosen(picked, p)
                .child(text(name).font(style(14.0, 500.0)).color(if picked { p.text } else { p.body }).w_full().max_lines(1))
                .on_press(move |s: &mut State| {
                    let id = id.clone();
                    tweak(s, |c| c.camera_device = id);
                    if s.video.preview.take().is_some() {
                        s.toggle_camera_preview();
                    }
                }),
        );
    }
    let on = s.video.preview.is_some();
    if on {
        let frame = el().key("camera-preview").role("img").label(tr("Camera preview")).w(sc(320.0)).h(sc(180.0)).radius(sc(8.0)).center().fill(Color::BLACK);
        list = list.child(match picture::picture("preview") {
            Some(surface) => frame.native_surface(&surface, SurfaceFit::Fit),
            None => frame.child(text(tr("Loading the picture…")).font(style(13.0, 500.0)).color(Color::WHITE)),
        });
    }
    let list = list.child(row().child(segment("camera-test", if on { tr("Stop preview") } else { tr("Preview") }, on, p, State::toggle_camera_preview)));
    std::iter::once(list).chain(look_settings(s, p)).collect()
}

fn background_name(background: Background) -> &'static str {
    match background {
        Background::None => tr("None"),
        Background::LightBlur => tr("Light blur"),
        Background::StrongBlur => tr("Strong blur"),
        Background::Studio => tr("Studio"),
        Background::Sunset => tr("Sunset"),
        Background::Hills => tr("Hills"),
        Background::Image => tr("Your picture"),
    }
}

fn tint_name(tint: Tint) -> &'static str {
    match tint {
        Tint::None => tr("None"),
        Tint::Grey => tr("Black and white"),
        Tint::Sepia => tr("Sepia"),
        Tint::Warm => tr("Warm"),
        Tint::Cool => tr("Cool"),
        Tint::Bright => tr("Brighter"),
    }
}

fn look_settings(s: &State, p: &Pal) -> Vec<El> {
    let look = s.shown_look();
    let choice = |key: String, name: &str, on: bool, change: fn(&mut State, usize), at: usize| {
        let pick = move |s: &mut State| {
            change(s, at);
            s.start_camera_preview();
        };
        segment(&key, name, on, p, pick).role("radio").focus_selected(on)
    };
    let kinds = BACKGROUNDS.iter().enumerate().filter(|(_, kind)| **kind != Background::Image || !look.image.is_empty());
    let backgrounds = kinds.map(|(at, kind)| {
        choice(format!("camera-background-{kind:?}"), background_name(*kind), look.background == *kind, |s, at| s.try_look(|look| look.background = BACKGROUNDS[at]), at)
    });
    let tints = TINTS.iter().enumerate().map(|(at, kind)| {
        choice(format!("camera-tint-{kind:?}"), tint_name(*kind), look.tint == *kind, |s, at| s.try_look(|look| look.tint = TINTS[at]), at)
    });
    // Going past a choice doesn't turn the camera on.
    let group = |label: &str| choices().role("radiogroup").label(label.to_owned()).focus_group().no_focus_follows();
    let mut rows = vec![
        setting_row(
            tr("Background"),
            tr("Effects are made on this computer. Others see a change only once you apply it."),
            p,
            group(tr("Background")).children(backgrounds).child(button("camera-background-choose", tr("Choose a picture"), Tone::Plain, p, State::choose_background).focus_group_item(false)),
        ),
        setting_row(tr("Colours"), "", p, group(tr("Colours")).children(tints)),
    ];
    let trying = s.video.trying.is_some();
    let mut confirm = Vec::new();
    if trying {
        confirm.push(button("camera-look-apply", tr("Apply"), Tone::Primary, p, |s, _| s.apply_look()));
        confirm.push(button("camera-look-discard", tr("Discard"), Tone::Plain, p, |s, _| s.discard_look()));
    }
    if s.voice_call.is_connected() && !s.voice_call.camera() && s.may_show_video() {
        let label = if trying { tr("Apply and turn on camera") } else { tr("Turn on camera") };
        confirm.push(button("camera-turn-on", label, if trying { Tone::Plain } else { Tone::Primary }, p, |s, _| s.turn_camera_on()));
    }
    if !confirm.is_empty() {
        rows.push(choices().py(sc(12.0)).children(confirm));
    }
    rows
}

/// Someone shares, someone speaks, and someone is muted.
pub(super) fn scene_call(s: &mut State) {
    calls::scene_people(s, 2);
    s.voice_call.note_participant("8".into(), Some("12".into()), "session-8".into(), true, false, true);
    s.show_call(true);
}

pub(super) fn scene_share(s: &mut State) {
    calls::scene_people(s, 2);
    s.show_call(true);
    s.ask_screen_share(&mut Tx::default());
}

/// Nobody else came yet.
pub(super) fn scene_alone(s: &mut State) {
    calls::scene_people(s, 2);
    for user in ["8", "9"] {
        s.voice_call.note_participant(user.into(), None, format!("session-{user}"), false, false, false);
    }
    s.show_call(true);
}

/// More people than fit, some with long names, with us muted.
pub(super) fn scene_crowd(s: &mut State) {
    calls::scene_people(s, 2);
    calls::scene_join(s, 24);
    s.voice_call.set_muted(true);
    s.show_call(true);
}

pub(super) fn scene_deafened(s: &mut State) {
    scene_call(s);
    s.voice_call.set_muted(true);
    s.voice_call.set_deafened(true);
    s.voice_call.set_camera(true);
}

/// A stream we watch, large, before its first picture.
pub(super) fn scene_focus(s: &mut State) {
    scene_call(s);
    calls::scene_join(s, 5);
    s.voice_call.watch(Some("guild:100:12:8".into()));
    s.video.focus = Some("stream:guild:100:12:8".into());
}

pub(super) fn scene_full(s: &mut State) {
    scene_focus(s);
    s.video.full = true;
    // Snapshots draw it in an ordinary window.
    s.video.window_full = true;
}

pub(super) fn scene_reconnecting(s: &mut State) {
    scene_call(s);
    s.quiet_everyone();
    s.voice_call.set_status(VoiceStatus::Retrying("voice heartbeat was not acknowledged".into()));
}

pub(super) fn scene_stage_call(s: &mut State) {
    calls::scene_stage(s);
    calls::scene_audience(s, 30);
    s.show_call(true);
}

/// The stage has nobody speaking, and we are asked to.
pub(super) fn scene_stage_invited(s: &mut State) {
    calls::scene_invited(s);
    s.show_call(true);
}

/// A group call above its conversation.
pub(super) fn scene_dm_call(s: &mut State) {
    calls::scene_private(s);
}

fn scene_look(s: &mut State, look: Look) {
    s.open_page(tr("Camera and effects"), camera_page);
    s.video.pages = s.overlays.pages.len();
    s.video.preview = Some(CameraTest::drawn(look.clone()));
    s.video.trying = Some(look).filter(|look| !look.is_plain());
}

/// Opened from the call: nothing chosen yet.
pub(super) fn scene_effects(s: &mut State) {
    scene_call(s);
    scene_look(s, Look::default());
}

pub(super) fn scene_effects_blur(s: &mut State) {
    scene_call(s);
    scene_look(s, Look { background: Background::StrongBlur, ..Default::default() });
}

/// While the camera is on, with a picture of one's own among the choices.
pub(super) fn scene_effects_background(s: &mut State) {
    scene_call(s);
    s.voice_call.set_camera(true);
    scene_look(s, Look { background: Background::Hills, image: "mine.png".into(), tint: Tint::Warm });
}

pub(super) fn scene_effects_refused(s: &mut State) {
    scene_effects(s);
    s.background_taken(Err(Refused::Picture));
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    #[test]
    fn the_camera_is_told_to_discord_and_goes_off_when_it_fails() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        calls::scene_people(&mut s, 2);
        let mut sent = move || std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| if let Cmd::VoiceStateUpdate { self_video, .. } = c { Some(self_video) } else { None }).collect::<Vec<_>>();
        s.toggle_camera();
        assert_eq!(sent(), [true]);
        s.toggle_voice_mute();
        assert_eq!(sent(), [true], "muting leaves the camera on");
        s.apply(Event::VoiceStatus(VoiceStatus::CameraFailed("busy".into())), &mut tx);
        assert_eq!(sent(), [false]);
        assert!(!s.voice_call.camera() && s.overlays.notice.is_some() && s.voice_call.is_connected());
        s.toggle_camera();
        s.join_voice_channel(Some("100".into()), "13".into());
        assert_eq!(sent(), [true, false], "a new call starts without it");
    }

    #[test]
    fn only_what_nitro_and_boosts_allow_can_be_shared() {
        let (mut s, _rx) = testing::state();
        calls::scene_people(&mut s, 2);
        let best = |s: &State| s.share_choices().into_iter().max_by_key(|q| (q.height, q.fps)).unwrap();
        assert_eq!(best(&s), Quality { height: 720, fps: 30 });
        s.guilds.info_entry("100".into()).premium_tier = 2;
        assert_eq!(best(&s), Quality { height: 1080, fps: 60 });
        s.session.me.as_mut().unwrap().premium_type = 2;
        assert_eq!(best(&s), Quality { height: 2160, fps: 60 });
    }

    #[test]
    fn everyone_gets_a_tile_and_sharers_two() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        scene_call(&mut s);
        let keys: Vec<String> = s.call_tiles().into_iter().map(|t| t.key).collect();
        assert_eq!(keys, ["stream:guild:100:12:8", "camera:1", "camera:9", "camera:8"]);
        s.video.focus = Some("camera:9".into());
        assert!(s.leave_picture(&mut tx) && !s.leave_picture(&mut tx));
        assert!(s.call_shown());
        s.video.focus = Some("camera:9".into());
        s.voice_call.note_participant("9".into(), None, "session-9".into(), false, false, false);
        assert!(!s.leave_picture(&mut tx), "whoever was large has left, so Escape is for something else");
        s.end_call();
        s.video_tick(&mut tx);
        assert!(!s.video.open);
    }

    #[test]
    fn tiles_fill_the_room_without_leaving_it() {
        for room in [[336.0, 540.0], [900.0, 500.0], [320.0, 150.0], [1600.0, 900.0]] {
            for count in 1..=40 {
                let g = fit_tiles(count, room);
                let lines = count.div_ceil(g.columns) as f32;
                let used = [g.columns as f32 * (g.size[0] + GAP) - GAP, lines * (g.size[1] + GAP) - GAP];
                assert!(used[0] <= room[0], "{count} in {room:?}: {g:?}");
                assert!(g.scrolls || used[1] <= room[1] + 0.01, "{count} in {room:?}: {g:?}");
                assert!(g.size[0] >= TILE_MIN, "{count} in {room:?}: {g:?}");
            }
        }
        assert_eq!(fit_tiles(2, [336.0, 540.0]).columns, 1, "tall rooms stack");
        assert_eq!(fit_tiles(2, [900.0, 400.0]).columns, 2, "wide ones don't");
        assert!(fit_tiles(40, [336.0, 540.0]).scrolls);
    }

    #[test]
    fn a_stages_audience_has_no_tiles_or_camera() {
        let (mut s, _rx) = testing::state();
        scene_stage_call(&mut s);
        let users: Vec<String> = s.call_tiles().into_iter().map(|t| t.user).collect();
        assert_eq!(users, ["9"]);
        assert!(!s.may_show_video());
    }

    #[test]
    fn a_large_tile_ends_with_its_person_or_stream() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        let bob = |s: &mut State, channel: &str| s.voice_call.note_participant("9".into(), Some(channel.to_owned()), "session-9".into(), false, false, false);
        let cleo = |s: &mut State, live: bool| s.voice_call.note_participant("8".into(), Some("12".into()), "session-8".into(), true, false, live);
        scene_call(&mut s);
        for t in s.call_tiles() {
            s.video.focus = Some(t.key.clone());
            assert_eq!(s.large_tile().map(|l| l.key), Some(t.key), "every tile can be large");
        }
        s.video.focus = Some("camera:9".into());
        bob(&mut s, "13");
        assert!(s.video_tick(&mut tx) && s.video.focus.is_none());
        bob(&mut s, "12");
        assert!(s.large_tile().is_none(), "coming back doesn't make it large again");
        s.video.focus = Some("stream:guild:100:12:8".into());
        cleo(&mut s, false);
        s.video_tick(&mut tx);
        cleo(&mut s, true);
        assert!(s.large_tile().is_none());
        // A new gateway session tells again who is here; that isn't leaving.
        s.video.focus = Some("camera:9".into());
        s.apply(Event::CallsRestart, &mut tx);
        s.video_tick(&mut tx);
        bob(&mut s, "12");
        s.voice_call.note_participant("1".into(), Some("12".into()), "session-1".into(), false, false, false);
        s.video_tick(&mut tx);
        assert!(s.large_tile().is_some());
    }

    #[test]
    fn the_window_leaves_full_screen_with_the_call_or_the_account() {
        let open = || {
            let (mut s, rx) = testing::state();
            let mut tx = Tx::default();
            scene_call(&mut s);
            s.toggle_full(&mut tx);
            s.tick(1.0, &mut tx);
            assert!(s.fills_screen() && s.video.window_full);
            (s, rx, tx)
        };
        let (mut s, _rx, mut tx) = open();
        s.end_call();
        s.tick(2.0, &mut tx);
        assert!(!s.video.full && !s.video.window_full, "the call ended");

        let (mut s, _rx, mut tx) = open();
        s.logout();
        assert!(s.video.window_full, "the next tick still has to take the window back");
        s.tick(2.0, &mut tx);
        assert!(!s.video.full && !s.video.window_full, "logged out");

        let (mut s, _rx, mut tx) = open();
        s.start_accounts(Rc::new(|| {
            let (_, events) = std::sync::mpsc::channel();
            crate::worker::Handle { cmds: tokio::sync::mpsc::unbounded_channel().0, events }
        }));
        s.add_account(&mut tx);
        s.tick(2.0, &mut tx);
        assert!(s.session.me.is_none() && !s.video.window_full, "another account took the window");
        assert!(s.switch_to("1", &mut tx));
        s.tick(3.0, &mut tx);
        assert!(!s.video.full && !s.video.window_full, "coming back doesn't fill the screen again");
    }

    #[test]
    fn effects_are_tried_first_and_forgotten_when_the_page_is_left() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        scene_call(&mut s);
        scene_look(&mut s, Look::default());
        s.try_look(|look| look.background = Background::StrongBlur);
        s.try_look(|look| look.tint = Tint::Warm);
        let tried = s.video.trying.clone().unwrap();
        assert_eq!((tried.background, tried.tint), (Background::StrongBlur, Tint::Warm));
        assert!(Look::chosen().is_plain(), "the call doesn't have it yet");
        // Something over the page leaves it alone.
        s.open_page("Other", |_, _| el());
        s.video_tick(&mut tx);
        assert!(s.video.trying.is_some() && s.video.preview.is_some());
        s.close_page();
        s.try_look(|look| *look = Look::default());
        assert!(s.video.trying.is_none(), "back to what is chosen: nothing to apply");
        s.try_look(|look| look.background = Background::Hills);
        s.close_page();
        s.video_tick(&mut tx);
        assert!(s.video.trying.is_none() && s.video.preview.is_none());
        let sent = std::iter::from_fn(|| rx.try_recv().ok()).any(|c| matches!(c, Cmd::VoiceStateUpdate { .. }));
        assert!(!sent, "the call isn't told, and nothing in it starts again");
    }

    #[test]
    fn the_preview_ends_with_its_section_of_the_settings() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        voice::scene_voice_settings(&mut s);
        s.try_look(|look| look.tint = Tint::Warm);
        s.video.preview = Some(CameraTest::drawn(Look::default()));
        s.open_page("Other", |_, _| el());
        s.video_tick(&mut tx);
        assert!(s.previewing(), "something over the page leaves it alone");
        s.close_page();
        s.open_settings_page(SettingsPage::Language);
        assert!(s.video_tick(&mut tx) && !s.previewing());
    }

    #[test]
    fn a_background_picture_is_tried_only_while_its_page_is_open() {
        let (mut s, _rx) = testing::state();
        scene_call(&mut s);
        scene_look(&mut s, Look::default());
        s.video.choosing = true;
        assert!(!s.background_taken(Err(Refused::Picture)));
        assert!(s.overlays.notice.take().is_some() && s.video.trying.is_none());
        assert!(s.background_taken(Ok("mine.png".into())));
        let tried = s.video.trying.clone().unwrap();
        assert_eq!((tried.background, tried.image.as_str()), (Background::Image, "mine.png"));
        s.close_page();
        s.video_tick(&mut Tx::default());
        assert!(!s.background_taken(Ok("late.png".into())) && s.video.trying.is_none());
    }

    #[test]
    fn turning_the_camera_on_from_the_preview_closes_it() {
        let (mut s, mut rx) = testing::state();
        scene_call(&mut s);
        scene_look(&mut s, Look::default());
        s.turn_camera_on();
        assert!(s.voice_call.camera() && s.overlays.pages.is_empty() && s.video.preview.is_none());
        let sent = std::iter::from_fn(|| rx.try_recv().ok()).any(|c| matches!(c, Cmd::VoiceStateUpdate { self_video: true, .. }));
        assert!(sent);
    }
}
