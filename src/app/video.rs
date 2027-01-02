//! The call as pictures: cameras, screen shares, and what to share.

use super::dialog::{Dialog, Field, Tone, button};
use super::*;
use crate::config::{Background, Tint};
use crate::worker::effects::{self, Look, Refused};
use crate::worker::{CameraTest, Quality, may_share, picture};

#[derive(Default)]
pub struct Video {
    /// The call takes the place of the chat.
    open: bool,
    /// The one tile shown large.
    focus: Option<String>,
    full: bool,
    preview: Option<CameraTest>,
    /// Camera effects being tried; only the preview has them until they are applied.
    trying: Option<Look>,
    /// A background picture was asked for since the page was opened.
    choosing: bool,
    /// Pages that were open with the preview, which closes with the top one.
    pages: usize,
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

impl State {
    pub(super) fn call_shown(&self) -> bool {
        self.video.open && self.voice_call.is_connected()
    }

    pub(super) fn show_call(&mut self, on: bool) {
        self.video.open = on;
        self.video.focus = None;
    }

    pub(super) fn toggle_camera(&mut self) {
        let ((guild, Some(channel)), on) = (self.voice_place(), !self.voice_call.camera()) else { return };
        self.voice_call.set_camera(on);
        self.voice_state(guild, Some(channel), self.voice_call.muted(), self.voice_call.deafened());
        if on {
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
        self.voice_call.guild().is_none() || self.voice_call.channel().is_some_and(|c| self.can(c, perm::STREAM))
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
            Field::choice("height", tr("Resolution"), heights.iter().map(|h| (h.to_string(), format!("{h}p"))).collect::<Vec<_>>(), &now.0.to_string()),
            Field::choice("fps", tr("Frames per second"), rates.iter().map(|f| (f.to_string(), f.to_string())).collect::<Vec<_>>(), &now.1.to_string()),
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

    fn call_tiles(&self) -> Vec<Tile> {
        let Some(channel) = self.voice_call.channel() else { return Vec::new() };
        let mut people: Vec<&String> = self.voice_call.participants_in(channel).map(|(user, _)| user).collect();
        people.sort_by_key(|user| voice_display_name(self, user).to_lowercase());
        let place = self.voice_call.guild().map_or_else(|| format!("call:{channel}"), |g| format!("guild:{g}:{channel}"));
        let screens = people.iter().filter(|u| self.voice_call.is_live(u)).map(|u| Tile { key: format!("stream:{place}:{u}"), user: (*u).clone(), screen: true });
        let faces = people.iter().map(|u| Tile { key: format!("camera:{u}"), user: (*u).clone(), screen: false });
        screens.chain(faces).collect()
    }

    /// Escape leaves the full screen first, then the large picture.
    pub(super) fn leave_picture(&mut self, tx: &mut Tx) -> bool {
        if self.video.full {
            self.video.full = false;
            tx.set_full_screen(false);
            return true;
        }
        self.call_shown() && self.video.focus.take().is_some()
    }

    fn fill_screen(&mut self, key: &str, tx: &mut Tx) {
        self.video.focus = Some(key.to_owned());
        self.video.full = true;
        tx.set_full_screen(true);
    }

    pub(super) fn video_tick(&mut self, tx: &mut Tx) {
        if !self.voice_call.is_connected() && (self.video.open || self.video.full) {
            self.leave_picture(tx);
            self.show_call(false);
        }
        let busy = self.video.preview.is_some() || self.video.trying.is_some() || self.video.choosing;
        if busy && self.overlays.pages.len() < self.video.pages {
            self.leave_camera_page();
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
        self.video.pages = self.overlays.pages.len();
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
    fn open_camera_page(&mut self, _: &mut Tx) {
        self.open_page(tr("Camera and effects"), camera_settings);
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
        self.video.pages = self.overlays.pages.len();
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
        self.video.pages = self.overlays.pages.len();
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
                    None => Err(Refused::Disk("no home directory".into())),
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

fn tile_view(s: &State, tile: &Tile, large: bool, p: &Pal) -> El {
    let person = s.voice_user(&tile.user);
    let mine = s.session.me.as_ref().is_some_and(|me| me.id == tile.user);
    let name = voice_display_name(s, &tile.user);
    let label = if tile.screen { tf!("{name}'s screen", name = name) } else { name };
    let picture = picture::picture(&tile.key);
    let speaking = !tile.screen && s.is_speaking(&tile.user);
    let shown = picture.is_some();
    let mut out = el()
        .key(format!("tile-{}", tile.key))
        .role("button")
        .label(label.clone())
        .w_full()
        .h_full()
        .center()
        .radius(sc(8.0))
        .fill(if shown { Color::BLACK } else { p.panel })
        .border(2.0, if speaking { p.green } else { Color::TRANSPARENT });
    out = match picture {
        Some(surface) => out.child(el().w_full().h_full().native_surface(&surface, SurfaceFit::Fit)),
        None if tile.screen => {
            let stream = tile.key.trim_start_matches("stream:").to_owned();
            let waiting = mine || s.voice_call.watching() == Some(stream.as_str());
            let face = if waiting {
                text(tr("Loading the picture…")).font(style(14.0, 500.0)).color(p.muted)
            } else {
                button("tile-watch", tr("Watch"), Tone::Primary, p, move |s: &mut State, _| s.toggle_watch_key(&stream))
            };
            out.child(face)
        }
        None => out.child(avatar(s, person.display(), &tile.user, if large { 120.0 } else { 72.0 }, person.avatar_url(), p)),
    };
    let bar = row()
        .pin(Some(sc(8.0)), None, Some(sc(8.0)), Some(sc(8.0)))
        .gap(sc(6.0))
        .center_y()
        .child(
            el().px(sc(8.0)).py(sc(3.0)).radius(sc(4.0)).fill(Color::BLACK.alpha(0.6))
                .child(text(label).font(style(13.0, 600.0)).color(Color::WHITE).max_lines(1)),
        )
        .child(el().grow(1.0))
        .children(shown.then(|| {
            let key = tile.key.clone();
            button(&format!("tile-full-{key}"), if s.video.full { tr("Leave full screen") } else { tr("Full screen") }, Tone::Plain, p, move |s: &mut State, tx| {
                if !s.leave_picture_full(tx) {
                    s.fill_screen(&key, tx);
                }
            })
        }));
    let key = tile.key.clone();
    out.child(bar)
        .on_press(move |s: &mut State| s.video.focus = if s.video.focus.as_ref() == Some(&key) { None } else { Some(key.clone()) })
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&person)))
}

impl State {
    fn leave_picture_full(&mut self, tx: &mut Tx) -> bool {
        self.video.full && self.leave_picture(tx)
    }
}

/// What to do in the call, under its pictures and in the sidebar.
pub(super) fn call_buttons(s: &State, p: &Pal) -> El {
    let mut out = row().w_full().gap(sc(6.0)).flex_wrap();
    let action = |key: &str, label: &str, on: bool, press: fn(&mut State, &mut Tx)| {
        el().key(key.to_owned()).role("button").label(label.to_owned()).grow(1.0).h(sc(28.0)).px(sc(8.0)).center().radius(sc(4.0))
            .fill(if on { p.blurple } else { Color::TRANSPARENT }).hover(if on { p.blurple_hover } else { p.hover })
            .child(text(label.to_owned()).font(style(12.0, 500.0)).color(if on { Color::WHITE } else { p.text })).on_press(press)
    };
    if s.may_show_video() {
        out = out.child(action("voice-camera", tr("Camera"), s.voice_call.camera(), |s, _| s.toggle_camera()));
        out = out.child(action("voice-effects", tr("Effects"), !Look::chosen().is_plain(), State::open_camera_page));
        if s.voice_call.guild().is_some() {
            out = out.child(action("voice-share", if s.voice_call.sharing() { tr("Stop sharing") } else { tr("Share") }, s.voice_call.sharing(), State::ask_screen_share));
        }
    }
    out.child(action("voice-leave", tr("Leave"), false, |s, _| s.disconnect_voice()))
}

/// The call instead of the chat.
pub(super) fn call_view(s: &State, p: &Pal) -> El {
    let tiles = s.call_tiles();
    let title = s.voice_call.channel().and_then(|id| s.channel(id)).map(Channel::title).unwrap_or_default();
    let focus = s.video.focus.as_ref().and_then(|key| tiles.iter().find(|t| t.key == *key));
    let mut stage = col().w_full().grow(1.0).min_h(0.0).padding(sc(12.0)).gap(sc(8.0));
    if let Some(large) = focus {
        stage = stage.child(el().w_full().grow(1.0).min_h(0.0).child(tile_view(s, large, true, p)));
        let others = tiles.iter().filter(|t| t.key != large.key).map(|t| el().w(sc(160.0)).h(sc(90.0)).child(tile_view(s, t, false, p)));
        stage = stage.child(row().w_full().h(sc(98.0)).gap(sc(8.0)).scroll(ScrollSpec::default()).children(others));
    } else {
        let columns = (1..).find(|n| n * n >= tiles.len()).unwrap_or(1).max(1);
        for line in tiles.chunks(columns) {
            stage = stage.child(row().w_full().grow(1.0).min_h(0.0).gap(sc(8.0)).children(line.iter().map(|t| el().w(0.0).grow(1.0).min_w(0.0).h_full().child(tile_view(s, t, false, p)))));
        }
    }
    col()
        .key("call-view")
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.rail)
        .child(
            row().w_full().h(sc(48.0)).px(sc(16.0)).gap(sc(8.0)).center_y()
                .child(text(title).font(style(16.0, 700.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                .child(button("call-chat", tr("Back to chat"), Tone::Plain, p, |s: &mut State, _| s.show_call(false))),
        )
        .child(divider(p.edge))
        .child(stage)
        .child(el().w_full().px(sc(12.0)).pb(sc(12.0)).child(call_buttons(s, p)))
}

/// One picture over everything.
pub(super) fn full_view(s: &State, p: &Pal) -> Option<El> {
    let key = s.video.focus.as_ref().filter(|_| s.video.full)?;
    let tile = s.call_tiles().into_iter().find(|t| t.key == *key)?;
    Some(col().key("full-picture").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(Color::BLACK).child(tile_view(s, &tile, true, p)))
}

/// Choosing and trying the camera and its effects, for the voice settings and the call.
pub(super) fn camera_settings(s: &State, p: &Pal) -> El {
    let cfg = crate::config::get();
    let known = rune::media::camera::Camera::devices();
    let mut list = col().w_full().py(sc(12.0)).gap(sc(6.0)).child(text(tr("Camera")).font(style(16.0, 600.0)).color(p.text));
    if known.is_empty() {
        list = list.child(text(tr("No camera is connected.")).font(style(13.0, 400.0)).color(p.muted));
    }
    for camera in known {
        let (id, name) = (camera.id().to_owned(), camera.name().to_owned());
        let picked = id == cfg.camera_device;
        list = list.child(
            el().key(format!("camera-{id}")).role("radio").label(name.clone()).checked(picked).w_full().min_h(sc(32.0)).px(sc(10.0)).center_y().radius(sc(4.0))
                .fill(if picked { p.selected } else { Color::TRANSPARENT }).hover(p.hover)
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
    list.child(row().child(segment("camera-test", if on { tr("Stop preview") } else { tr("Preview") }, on, p, State::toggle_camera_preview)))
        .child(look_settings(s, p))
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

fn look_settings(s: &State, p: &Pal) -> El {
    let look = s.shown_look();
    let heading = |label: &str| text(label.to_owned()).font(style(14.0, 600.0)).color(p.text).pt(sc(8.0));
    let choices = || row().w_full().gap(sc(6.0)).flex_wrap();
    let mut backgrounds = choices();
    for kind in [Background::None, Background::LightBlur, Background::StrongBlur, Background::Studio, Background::Sunset, Background::Hills, Background::Image] {
        if kind == Background::Image && look.image.is_empty() {
            continue;
        }
        let (on, name) = (look.background == kind, background_name(kind));
        backgrounds = backgrounds.child(segment(&format!("camera-background-{kind:?}"), name, on, p, move |s| {
            s.try_look(|look| look.background = kind);
            s.start_camera_preview();
        }).role("radio").label(name).checked(on).focusable(true));
    }
    let mut tints = choices();
    for kind in [Tint::None, Tint::Grey, Tint::Sepia, Tint::Warm, Tint::Cool, Tint::Bright] {
        let (on, name) = (look.tint == kind, tint_name(kind));
        tints = tints.child(segment(&format!("camera-tint-{kind:?}"), name, on, p, move |s| {
            s.try_look(|look| look.tint = kind);
            s.start_camera_preview();
        }).role("radio").label(name).checked(on).focusable(true));
    }
    let trying = s.video.trying.is_some();
    let mut confirm = choices().pt(sc(8.0));
    if trying {
        confirm = confirm
            .child(button("camera-look-apply", tr("Apply"), Tone::Primary, p, |s, _| s.apply_look()))
            .child(button("camera-look-discard", tr("Discard"), Tone::Plain, p, |s, _| s.discard_look()));
    }
    if s.voice_call.is_connected() && !s.voice_call.camera() && s.may_show_video() {
        let label = if trying { tr("Apply and turn on camera") } else { tr("Turn on camera") };
        confirm = confirm.child(button("camera-turn-on", label, if trying { Tone::Plain } else { Tone::Primary }, p, |s, _| s.turn_camera_on()));
    }
    col()
        .w_full()
        .gap(sc(6.0))
        .child(heading(tr("Background")))
        .child(backgrounds)
        .child(row().child(button("camera-background-choose", tr("Choose a picture"), Tone::Plain, p, State::choose_background)))
        .child(heading(tr("Colours")))
        .child(tints)
        .child(text(tr("Effects are made on this computer. Others see a change only once you apply it.")).font(style(13.0, 400.0)).color(p.muted).w_full().wrap())
        .child(confirm)
}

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

fn scene_look(s: &mut State, look: Look) {
    s.open_page(tr("Camera and effects"), camera_settings);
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
        s.end_call();
        s.video_tick(&mut tx);
        assert!(!s.video.open);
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
