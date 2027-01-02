//! The image viewer, downloads, spoilers, inline players and voice messages.

use super::dialog::{Dialog, Field, Tone, button};
use super::menu::MenuItem;
use super::*;
use crate::guild::perm;
use crate::model::Attachment;
use crate::worker::recorder::Recording;
use base64::Engine;
use serde_json::{Value, json};
use std::time::Duration;

/// Text files up to this size can be read in place.
pub const MAX_TEXT_BYTES: u64 = 100 * 1024;
const VOICE_MESSAGE: u64 = 1 << 13;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Picture {
    /// The original file.
    url: String,
    /// What the message list already shows.
    preview: String,
    name: String,
    alt: Option<String>,
    size: [f32; 2],
}

struct Viewer {
    pictures: Vec<Picture>,
    at: usize,
    /// Shown at its own size instead of fitted.
    actual: bool,
}

enum TextFile {
    Loading,
    Loaded(String),
    Failed(String),
}

/// What sending adds to a chosen file.
#[derive(Clone, Default)]
struct FileOptions {
    alt: String,
    spoiler: bool,
}

#[derive(Default)]
pub struct Media {
    viewer: Option<Viewer>,
    full: HashMap<String, Image>,
    /// Originals asked for, and the ones that couldn't be loaded.
    wanted: HashSet<String>,
    failed: HashSet<String>,
    texts: HashMap<String, (bool, TextFile)>,
    options: HashMap<u64, FileOptions>,
    recording: Option<Recording>,
    /// Recorded for this channel.
    recording_channel: String,
    next_download: u64,
}

/// A file name that stays inside the chosen folder on any system.
pub(super) fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_start_matches('.').to_owned();
    if clean.is_empty() { "file".into() } else { clean }
}

pub(super) fn clock_time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Attachment {
    fn is_spoiler(&self) -> bool {
        self.filename.starts_with("SPOILER_") || self.flags & 8 != 0
    }

    pub(super) fn shown_name(&self) -> &str {
        self.filename.strip_prefix("SPOILER_").unwrap_or(&self.filename)
    }

    fn has_type(&self, prefix: &str) -> bool {
        self.content_type.as_deref().is_some_and(|t| t.starts_with(prefix))
    }

    fn extension(&self) -> String {
        self.filename.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase())
    }

    fn is_text(&self) -> bool {
        const TEXT: [&str; 30] = [
            "txt", "md", "log", "csv", "json", "toml", "yaml", "yml", "ini", "cfg", "xml", "html", "css", "js",
            "ts", "jsx", "tsx", "rs", "py", "c", "h", "cpp", "java", "go", "rb", "sh", "lua", "sql", "diff", "patch",
        ];
        self.size <= MAX_TEXT_BYTES && (self.has_type("text/") || TEXT.contains(&self.extension().as_str()))
    }

    fn picture(&self) -> Picture {
        Picture {
            url: self.url.clone(),
            preview: self.thumb_url(),
            name: self.shown_name().to_owned(),
            alt: self.description.clone().filter(|d| !d.is_empty()),
            size: [self.width.unwrap_or(400) as f32, self.height.unwrap_or(300) as f32],
        }
    }
}

impl Embed {
    fn picture(&self) -> Option<Picture> {
        let image = self.image.as_ref().or(self.thumbnail.as_ref())?;
        let url = image.proxy_url.clone().or_else(|| image.url.clone())?;
        let name = url.split(['?', '#']).next()?.rsplit('/').next()?.to_owned();
        Some(Picture {
            preview: self.image_preview_url().or_else(|| self.thumb_preview_url())?,
            url,
            name,
            alt: None,
            size: [image.width.unwrap_or(400) as f32, image.height.unwrap_or(300) as f32],
        })
    }
}

impl State {
    // Viewer

    pub(super) fn open_viewer(&mut self, pictures: Vec<Picture>, at: usize) {
        self.overlays.menu = None;
        self.media.viewer = Some(Viewer {
            pictures,
            at,
            actual: false,
        });
        self.want_original();
    }

    /// Whether a file of a message is a spoiler nobody opened yet.
    pub(super) fn is_spoilered(&self, message: &str, a: &Attachment) -> bool {
        a.is_spoiler() && self.is_covered(Self::cover_key(message, &a.url))
    }

    /// Opens the picture of a message whose preview is `preview`, with its others to page to.
    fn view_picture(&mut self, message: &str, preview: &str) {
        let Some(m) = self.current_messages().iter().find(|m| m.id == message) else {
            return;
        };
        let forwarded = m.message_snapshots.iter().map(|s| &s.message);
        let files = m.attachments.iter().chain(forwarded.clone().flat_map(|f| f.attachments.iter()));
        let embeds = m.embeds.iter().chain(forwarded.flat_map(|f| f.embeds.iter()));
        let pictures: Vec<Picture> = files
            .filter(|a| a.is_image())
            .filter(|a| !self.is_spoilered(&m.id, a))
            .map(Attachment::picture)
            .chain(embeds.filter(|e| e.video.is_none()).filter_map(Embed::picture))
            .collect();
        if let Some(at) = pictures.iter().position(|p| p.preview == preview) {
            self.open_viewer(pictures, at);
        }
    }

    fn want_original(&mut self) {
        let Some(url) = self.media.viewer.as_ref().and_then(|v| Some(v.pictures.get(v.at)?.url.clone())) else {
            return;
        };
        if self.media.wanted.insert(url.clone()) {
            self.cmd(Cmd::FetchImage { url });
        }
    }

    /// Keeps a downloaded original; false when `url` wasn't asked for by the viewer.
    pub(super) fn take_original(&mut self, url: &str, bytes: Option<&Arc<[u8]>>) -> bool {
        if !self.media.wanted.contains(url) {
            return false;
        }
        match (bytes, &self.assets.cache) {
            (Some(bytes), Some(cache)) => {
                let image = if is_gif_media_url(url) {
                    cache.load_scaled_with_limits(bytes.clone(), 1600.0, 1.0, GIF_DECODE_LIMITS)
                } else {
                    cache.load_scaled(bytes.clone(), 2400.0, 1.0)
                };
                self.media.full.insert(url.to_owned(), image);
            }
            _ => {
                self.media.failed.insert(url.to_owned());
            }
        }
        true
    }

    fn page_viewer(&mut self, step: isize) {
        if let Some(v) = &mut self.media.viewer {
            let n = v.pictures.len() as isize;
            v.at = (v.at as isize + step).rem_euclid(n.max(1)) as usize;
            v.actual = false;
            self.want_original();
        }
    }

    pub(super) fn close_viewer(&mut self) {
        self.media.viewer = None;
        // Originals are large; only what's on screen is worth keeping.
        self.media.full.clear();
        self.media.wanted.clear();
        self.media.failed.clear();
    }

    /// Keys while the viewer is open; None while it is closed. True when the viewer took the key.
    /// False for any other: the focused button gets it, and no shortcut of the window runs. An
    /// open menu lies over the viewer and has taken its keys before.
    pub(super) fn viewer_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> Option<bool> {
        self.media.viewer.as_ref()?;
        match ev.key {
            Key::Escape => self.close_viewer(),
            Key::Left => self.page_viewer(-1),
            Key::Right => self.page_viewer(1),
            Key::Command('s') => self.save_viewed(tx),
            // Tab, Enter and Space are its buttons'.
            _ => return Some(false),
        }
        Some(true)
    }

    fn save_viewed(&mut self, tx: &mut Tx) {
        let picture = self.media.viewer.as_ref().and_then(|v| v.pictures.get(v.at)).cloned();
        if let Some(p) = picture {
            self.save_attachment(&p.url, &p.name, tx);
        }
    }

    // Downloads

    /// Asks where to save a file from Discord's servers, then downloads it there.
    pub(super) fn save_attachment(&mut self, url: &str, name: &str, tx: &mut Tx) {
        if !worker::is_cdn(url) {
            self.toast(tr("Only files on Discord's servers can be saved. Open it in the browser instead."));
            return;
        }
        let url = url.to_owned();
        tx.save_file(
            FileDialogOptions {
                title: tr("Save file").into(),
                file_name: Some(safe_name(name)),
                ..Default::default()
            },
            move |s: &mut State, result, _| match result {
                Ok(Some(path)) => s.download(url, path),
                Ok(None) => {}
                Err(e) => s.overlays.notice = Some(tf!("The save dialog failed: {e}", e = e)),
            },
        );
    }

    fn download(&mut self, url: String, path: PathBuf) {
        self.media.next_download += 1;
        let id = self.media.next_download;
        self.toast(tr("Saving…"));
        self.cmd(Cmd::Download { id, url, path });
    }

    pub(super) fn apply_download(&mut self, id: u64, progress: worker::Download) {
        match progress {
            // Several downloads share one line: the newest speaks.
            worker::Download::Progress { done, total } if id == self.media.next_download => {
                let part = match total {
                    Some(t) if t > 0 => format!("{}%", done * 100 / t),
                    _ => attachment_size(Some(done)),
                };
                self.toast(tf!("Saving… {part}", part = part));
            }
            worker::Download::Progress { .. } => {}
            worker::Download::Done(path) => self.toast(tf!("Saved to {display}", display = path.display())),
            worker::Download::Failed(e) => self.overlays.notice = Some(tf!("Saving failed: {e}", e = e)),
        }
    }

    // Text files

    fn toggle_text(&mut self, url: &str) {
        match self.media.texts.get_mut(url) {
            Some((open, TextFile::Failed(_))) if !*open => {
                self.media.texts.remove(url);
                self.toggle_text(url);
            }
            Some((open, _)) => *open = !*open,
            None => {
                self.media.texts.insert(url.to_owned(), (true, TextFile::Loading));
                self.cmd(Cmd::FetchText { url: url.to_owned() });
            }
        }
    }

    pub(super) fn apply_text(&mut self, url: &str, result: Result<String, String>) {
        if let Some((_, file)) = self.media.texts.get_mut(url) {
            *file = match result {
                Ok(t) => TextFile::Loaded(t),
                Err(e) => TextFile::Failed(e),
            };
        }
    }

    // Upload options

    fn edit_alt(&mut self, id: u64, tx: &mut Tx) {
        let now = self.media.options.get(&id).map_or("", |o| o.alt.as_str()).to_owned();
        let dialog = Dialog::new(
            tr("Describe this file"),
            tr("Save"),
            vec![
                Field::note(tr("People using a screen reader hear this instead of seeing the picture.")),
                Field::area("alt", tr("Description"), &now),
            ],
            move |s, v, _| {
                let alt = v.text("alt");
                if alt.chars().count() > 1024 {
                    return s.dialog_error(tr("Descriptions can have up to 1024 characters."));
                }
                s.media.options.entry(id).or_default().alt = alt.to_owned();
                s.close_dialog();
            },
        );
        self.open_dialog(dialog, tx);
    }

    fn toggle_file_spoiler(&mut self, id: u64) {
        let o = self.media.options.entry(id).or_default();
        o.spoiler = !o.spoiler;
    }

    /// The name a chosen file is sent under.
    pub(super) fn upload_name(&self, file: &PendingAttachment) -> String {
        let spoiler = self.media.options.get(&file.id).is_some_and(|o| o.spoiler);
        if spoiler && !file.name.starts_with("SPOILER_") {
            format!("SPOILER_{}", file.name)
        } else {
            file.name.clone()
        }
    }

    /// The chosen files' descriptions, in order, when any has one.
    pub(super) fn upload_descriptions(&self) -> Option<Value> {
        let alt = |f: &PendingAttachment| {
            self.media.options.get(&f.id).map(|o| o.alt.as_str()).filter(|a| !a.is_empty())
        };
        self.composing.attachments().iter().any(|f| alt(f).is_some()).then(|| {
            let entry = |f| alt(f).map_or_else(|| json!({}), |a| json!({"description": a}));
            self.composing.attachments().iter().map(entry).collect()
        })
    }

    // Voice messages

    pub(super) fn can_record(&self) -> bool {
        self.location.channel.as_deref().is_some_and(|c| {
            self.can(c, perm::SEND_MESSAGES | perm::ATTACH_FILES | perm::SEND_VOICE_MESSAGES)
        })
    }

    pub(super) fn start_recording(&mut self, _tx: &mut Tx) {
        let Some(channel) = self.location.channel.clone().filter(|_| self.media.recording.is_none()) else {
            return;
        };
        self.media.recording = Some(Recording::start());
        self.media.recording_channel = channel;
    }

    fn cancel_recording(&mut self) {
        self.media.recording = None;
    }

    fn send_recording(&mut self) {
        let Some(recording) = self.media.recording.take() else {
            return;
        };
        if recording.seconds() < 0.5 {
            self.toast(tr("That recording is too short to send."));
            return;
        }
        let channel = std::mem::take(&mut self.media.recording_channel);
        let reply_to = if self.location.channel.as_ref() == Some(&channel) { self.composing.take_reply() } else { None };
        self.session.next_nonce += 1;
        self.cmd(Cmd::SendVoiceMessage {
            channel,
            pcm: recording.finish(),
            reply_to,
            nonce: format!("{}", 1_000_000_000_000_000_000u64 + self.session.next_nonce),
        });
        self.toast(tr("Sending voice message…"));
    }

    fn seek_to(&mut self, url: &str, tx: &Tx, length: Option<f64>) {
        let Some(at) = tx.press_point().filter(|p| p.w > 0.0) else {
            return;
        };
        let part = f64::from((at.x / at.w).clamp(0.0, 1.0));
        self.assets.players.seek(url, length, part);
    }

    pub(super) fn media_dispatch(&mut self, _kind: &str, _data: &Value, _tx: &mut Tx) -> bool {
        false
    }

    pub(super) fn media_tick(&mut self, tx: &mut Tx) -> bool {
        if let Some(e) = self.media.recording.as_ref().and_then(Recording::error) {
            self.media.recording = None;
            self.overlays.notice = Some(tf!("Recording failed: {e}", e = e));
            return true;
        }
        let playing = self.assets.players.audio_playing();
        if self.media.recording.is_some() || playing {
            tx.wake_after(Duration::from_millis(100));
            return true;
        }
        false
    }

    pub(super) fn media_message_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        let mut saves: Vec<MenuItem> = m
            .attachments
            .iter()
            .filter(|a| worker::is_cdn(&a.url))
            .map(|a| {
                let (url, name) = (a.url.clone(), a.shown_name().to_owned());
                MenuItem::new(tf!("Save {name}", name = name), move |s, tx| s.save_attachment(&url, &name, tx))
            })
            .collect();
        match saves.len() {
            0 => {}
            1 => items.push(saves.remove(0)),
            _ => items.push(MenuItem::sub(tr("Save files"), saves)),
        }
    }

    pub(super) fn media_user_items(&self, _user: &User, _items: &mut Vec<MenuItem>) {}

    pub(super) fn media_channel_items(&self, _c: &Channel, _items: &mut Vec<MenuItem>) {}

    pub(super) fn media_guild_items(&self, _guild: &str, _items: &mut Vec<MenuItem>) {}
}

/// Makes an embed's or attachment's picture open in the viewer.
pub(super) fn viewable(frame: El, message: &str, preview: String, label: &str) -> El {
    let message = message.trim_end_matches("-forward").to_owned();
    frame
        .role("link")
        .label(label.to_owned())
        .focusable(true)
        .keyboard_focus_only()
        .on_press(move |s: &mut State| s.view_picture(&message, &preview))
}

/// A play button, a seekable bar and the time. `waveform` draws the bar as loudness.
fn sound_view(s: &State, url: &str, name: &str, length: Option<f64>, waveform: &[u8], p: &Pal) -> El {
    let player = s.assets.players.get(url);
    if let Some(failed) = playback_failed(player, url, p) {
        return failed;
    }
    let playing = player.is_some_and(Player::is_playing);
    let length = player.and_then(Player::duration).or(length);
    let time = player.map_or(0.0, Player::time);
    let part = length.filter(|l| *l > 0.0).map_or(0.0, |l| (time / l).clamp(0.0, 1.0)) as f32;
    let (source, seek) = (url.to_owned(), url.to_owned());
    let play = keyed(el())
        .key(format!("play-{url}"))
        .role("button")
        .label(format!("{} {name}", if playing { tr("Pause") } else { tr("Play") }))
        .size(sc(34.0), sc(34.0))
        .radius(sc(17.0))
        .center()
        .fill(p.blurple)
        .reacts_deep(p.blurple_hover)
        .child(
            text(if playing { "❚❚" } else { "▶" })
                .font(style(13.0, 700.0))
                .color(Color::WHITE),
        )
        .on_press(move |s: &mut State| s.toggle_playback(&source, true));
    let mut bar = row().grow(1.0).shrink().min_w(sc(60.0)).h(sc(30.0)).center_y();
    if waveform.is_empty() {
        bar = bar.child(
            el().w_full().h(sc(6.0)).radius(sc(3.0)).fill(p.selected).child(
                el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                    .w_frac(part)
                    .radius(sc(3.0))
                    .fill(p.blurple),
            ),
        );
    } else {
        const BARS: usize = 48;
        let n = waveform.len().min(BARS);
        bar = bar.gap(sc(2.0)).children((0..n).map(|i| {
            let slice = &waveform[i * waveform.len() / n..((i + 1) * waveform.len() / n).max(i * waveform.len() / n + 1)];
            let loud = f32::from(slice.iter().copied().max().unwrap_or(0)) / 255.0;
            let passed = (i as f32 + 0.5) / n as f32 <= part;
            el().w(sc(0.0))
                .grow(1.0)
                .h(sc(3.0 + loud * 25.0))
                .radius(sc(1.5))
                .fill(if passed { p.blurple } else { p.muted.alpha(0.6) })
        }));
    }
    // Until the length is known there is nowhere to go in it.
    let bar = match length.filter(|l| *l > 0.0) {
        Some(end) => {
            let stepped = url.to_owned();
            keyed(bar)
                .key(format!("seek-{url}"))
                .role("slider")
                .label(tf!("Position in {name}", name = name))
                .range_value(time, 0.0, end)
                .a11y_value(clock_time(time))
                .on_step(move |s: &mut State, steps, _: &mut Tx| s.assets.players.skip(&stepped, length, f64::from(steps) * 5.0))
                .on_press(move |s: &mut State, tx: &mut Tx| s.seek_to(&seek, tx, length))
        }
        None => bar,
    };
    let shown = match (length, playing || time > 0.0) {
        (Some(l), true) => format!("{} / {}", clock_time(time), clock_time(l)),
        (Some(l), false) => clock_time(l),
        (None, _) => clock_time(time),
    };
    row()
        .w_full()
        .max_w(sc(400.0))
        .gap(sc(10.0))
        .padding(sc(10.0))
        .center_y()
        .radius(sc(8.0))
        .fill(p.hover)
        .child(play)
        .child(bar)
        .child(text(shown).font(style(12.0, 500.0)).color(p.muted))
}

fn save_button(a: &Attachment, p: &Pal) -> El {
    let (url, name) = (a.url.clone(), a.shown_name().to_owned());
    button(format!("save-{url}"), tr("Save"), Tone::Plain, p, move |s, tx| s.save_attachment(&url, &name, tx))
}

/// "report.pdf · 1.2 MB" with a Save button.
fn file_line(a: &Attachment, p: &Pal) -> El {
    let name = a.shown_name().to_owned();
    let mut title = text(name.clone()).font(style(14.0, 500.0)).color(p.link).w_full().max_lines(1);
    if a.url.starts_with("https://") {
        title = title
            .link(Link::new(0..name.len(), a.url.clone()).href(a.url.clone()))
            .on_link(|s: &mut State, url: &str, tx: &mut Tx| s.follow_link(url, tx));
    }
    row()
        .w_full()
        // The button goes below rather than hide the name.
        .flex_wrap()
        .gap(sc(8.0))
        .center_y()
        .child(
            col()
                .w(sc(120.0))
                .grow(1.0)
                .child(title)
                .child(
                    text(attachment_size(Some(a.size).filter(|s| *s > 0)))
                        .font(style(12.0, 400.0))
                        .color(p.muted),
                ),
        )
        .children(worker::is_cdn(&a.url).then(|| save_button(a, p)))
}

fn card(p: &Pal) -> El {
    col()
        .w_full()
        .max_w(sc(480.0))
        .gap(sc(8.0))
        .padding(sc(10.0))
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.edge)
}

fn text_file_view(s: &State, a: &Attachment, p: &Pal) -> El {
    let state = s.media.texts.get(&a.url);
    let open = state.is_some_and(|t| t.0);
    let url = a.url.clone();
    let toggle = button(
        format!("text-{url}"),
        if open { tr("Hide") } else { tr("Preview") },
        Tone::Plain,
        p,
        move |s, _| s.toggle_text(&url),
    );
    let mut view = card(p).max_w(sc(720.0)).child(
        row()
            .w_full()
            .flex_wrap()
            .gap(sc(8.0))
            .center_y()
            .child(el().w(sc(200.0)).max_w_full().grow(1.0).child(file_line(a, p)))
            .child(toggle),
    );
    if let Some((_, file)) = state.filter(|_| open) {
        let note = |t: String, color| text(t).font(style(13.0, 400.0)).color(color);
        view = view.child(match file {
            TextFile::Loading => note(tr("Loading…").into(), p.muted),
            TextFile::Failed(e) => {
                let url = a.url.clone();
                failed(format!("text-retry-{url}"), tf!("Could not load this file: {e}", e = e), p, move |s, _| {
                    s.media.texts.remove(&url);
                    s.toggle_text(&url);
                })
            }
            TextFile::Loaded(t) => el()
                .key(format!("text-body-{}", a.url))
                .w_full()
                .max_h(sc(320.0))
                .scroll(ScrollSpec::default())
                .child(reading::code_view(Some(&a.extension()), t.clone(), p))
                .slim_bar(p),
        });
    }
    view
}

/// One attachment of a message, covered while it's an unopened spoiler.
pub(super) fn attachment_view(s: &State, m: &Message, a: &Attachment, p: &Pal) -> El {
    let key = State::cover_key(&m.id, &a.url);
    let covered = s.is_spoilered(&m.id, a);
    if a.is_image() || a.has_type("video/") && a.width.is_some() {
        let [w, h] = a.fit(400.0, 300.0);
        // As large as fits, in the picture's own shape.
        let sized = |e: El| e.aspect_fit(w / h).max_w(sc(w)).max_h(sc(h));
        let alt = a.description.as_deref().filter(|d| !d.is_empty());
        let frame = el().radius(sc(8.0)).fill(p.hover);
        let frame = if alt.is_some() && a.is_image() && !covered { frame.w_full().h_full() } else { sized(frame) };
        if covered {
            // Blurring would still show the colours, so nothing of it is drawn.
            return frame.fill(p.rail).center().child(reading::cover(key, p));
        }
        let still = s.assets.images.pixels(&a.still_url());
        let frame = match still {
            Some(pixels) => frame.pixels_fit(&pixels, SurfaceFit::Fit),
            None => frame,
        };
        let frame = if a.is_image() {
            ring_outside(viewable(frame, &m.id, a.thumb_url(), alt.unwrap_or(a.shown_name())), p)
        } else {
            return col()
                .gap(sc(4.0))
                .child(video_player(s, &a.url, frame, Some(&a.url), p))
                .child(el().w_full().max_w(sc(w.max(220.0))).child(file_line(a, p)));
        };
        return match alt {
            Some(alt) => sized(el()).child(frame).child(
                el().pin(Some(sc(6.0)), None, None, Some(sc(6.0)))
                    .px(sc(6.0))
                    .radius(sc(4.0))
                    .fill(Color::BLACK.alpha(0.7))
                    .help(alt.to_owned())
                    .child(text("ALT").font(style(11.0, 700.0)).color(Color::WHITE)),
            ),
            None => frame,
        };
    }
    if covered {
        return reading::cover(key, p);
    }
    if a.has_type("audio/") && a.url.starts_with("https://") {
        let voice = m.flags & VOICE_MESSAGE != 0;
        let waveform = a
            .waveform
            .as_deref()
            .and_then(|w| base64::engine::general_purpose::STANDARD.decode(w).ok())
            .unwrap_or_default();
        let name = if voice { tr("voice message") } else { a.shown_name() };
        let sound = sound_view(s, &a.url, name, a.duration_secs, &waveform, p);
        return if voice {
            sound
        } else {
            card(p).child(file_line(a, p)).child(sound)
        };
    }
    if a.is_text() && worker::is_cdn(&a.url) {
        return text_file_view(s, a, p);
    }
    card(p).child(file_line(a, p))
}

/// An attachment in the edit box: a small still of a picture or video, else its usual view.
pub(super) fn edit_preview(s: &State, m: &Message, a: &Attachment, p: &Pal) -> El {
    let covered = s.is_spoilered(&m.id, a);
    let Some(pixels) = s.assets.images.pixels(&a.still_url()).filter(|_| a.width.is_some() && !covered) else {
        return attachment_view(s, m, a, p);
    };
    let [w, h] = a.fit(240.0, 180.0);
    el().aspect_fit(w / h).max_w(sc(w)).max_h(sc(h)).radius(sc(6.0)).role("img").label(a.shown_name().to_owned()).pixels_fit(&pixels, SurfaceFit::Fit)
}

/// Buttons for a chosen file's description and spoiler.
pub(super) fn pending_buttons(s: &State, id: u64, p: &Pal) -> El {
    let o = s.media.options.get(&id).cloned().unwrap_or_default();
    let toggle = |key: &str, label: &str, on: bool, press: Box<dyn Fn(&mut State, &mut Tx)>| {
        keyed(el())
            .key(format!("{key}-{id}"))
            .checked(on)
            .role("button")
            .label(label.to_owned())
            .help(label.to_owned())
            .h(sc(26.0))
            .px(sc(8.0))
            .center()
            .radius(sc(4.0))
            .fill(if on { p.wash(p.blurple, 0.35) } else { Color::TRANSPARENT })
            .reacts(p.selected)
            .child(
                text(if key == "alt" { "ALT" } else { tr("Spoiler") })
                    .font(style(12.0, 700.0))
                    .color(if on { p.text } else { p.muted }),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| press(s, tx))
    };
    row()
        .gap(sc(4.0))
        .child(toggle("alt", tr("Add a description"), !o.alt.is_empty(), Box::new(move |s, tx| s.edit_alt(id, tx))))
        .child(toggle("spoiler", tr("Mark as spoiler"), o.spoiler, Box::new(move |s, _| s.toggle_file_spoiler(id))))
}

/// Replaces the message box while recording.
pub(super) fn recording_view(s: &State, p: &Pal) -> Option<El> {
    let r = s.media.recording.as_ref()?;
    let place = (s.location.channel.as_ref() != Some(&s.media.recording_channel))
        .then(|| tf!(" for {recording_channel}", recording_channel = channel_label(s, &s.media.recording_channel)));
    Some(
        row()
            .key("recording")
            .w_full()
            .min_h(sc(44.0))
            .px(sc(10.0))
            .gap(sc(10.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.composer)
            .child(el().size(sc(10.0), sc(10.0)).radius(sc(5.0)).fill(p.danger))
            .child(
                text(tf!("Recording{unwrap_or_default} {seconds}", unwrap_or_default = place.unwrap_or_default(), seconds = clock_time(r.seconds())))
                    .font(style(14.0, 600.0))
                    .color(p.text),
            )
            .child(
                el().grow(1.0).h(sc(6.0)).radius(sc(3.0)).fill(p.hover).child(
                    el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                        .w_frac(r.level().sqrt())
                        .radius(sc(3.0))
                        .fill(p.green),
                ),
            )
            .child(button("recording-cancel", tr("Cancel"), Tone::Plain, p, |s, _| s.cancel_recording()))
            .child(button("recording-send", tr("Send"), Tone::Primary, p, |s, _| s.send_recording())),
    )
}

pub(super) fn viewer_view(s: &State, p: &Pal, window: [f32; 2]) -> Option<El> {
    let v = s.media.viewer.as_ref()?;
    let picture = v.pictures.get(v.at)?;
    let image = s.media.full.get(&picture.url).filter(|i| i.is_ready());
    let pixels = match image {
        Some(i) => Some(i.pixels().clone()),
        None => s.assets.images.pixels(&picture.preview),
    };
    // In a narrow window the buttons take several lines.
    let under = if window[0] < sc(700.0) { 190.0 } else { 130.0 };
    let room = [(window[0] - sc(160.0)).max(200.0), (window[1] - sc(under)).max(150.0)];
    let [w, h] = picture.size;
    let k = if v.actual { 1.0 } else { (room[0] / w).min(room[1] / h).min(1.0) };
    let mut frame = el()
        .key("viewer-image")
        .role("img")
        .label(picture.alt.clone().unwrap_or_else(|| picture.name.clone()))
        .w((w * k).max(1.0))
        .h((h * k).max(1.0))
        .on_press(|s: &mut State| {
            if let Some(v) = &mut s.media.viewer {
                v.actual = !v.actual;
            }
        });
    frame = match pixels {
        Some(pixels) => frame.pixels_fit(&pixels, SurfaceFit::Fit),
        None => frame.fill(p.rail),
    };
    let stage = if v.actual && (w > room[0] || h > room[1]) {
        el().key("viewer-scroll").w(room[0]).h(room[1]).scroll_xy().child(frame).slim_bars_xy(p)
    } else {
        frame
    };
    let arrow = |key: &str, label: &str, glyph: &str, step| {
        outlined(el(), p)
            .key(key.to_owned())
            .role("button")
            .label(label.to_owned())
            .focusable(true)
            .size(sc(44.0), sc(44.0))
            .center()
            .radius(sc(22.0))
            .fill(p.panel)
            .reacts(p.selected)
            .child(text(glyph.to_owned()).font(style(22.0, 600.0)).color(p.text))
            .on_press(move |s: &mut State| s.page_viewer(step))
    };
    let several = v.pictures.len() > 1;
    let line = row()
        .gap(sc(16.0))
        .center_y()
        .children(several.then(|| arrow("viewer-previous", tr("Previous picture"), "‹", -1)))
        .child(stage)
        .children(several.then(|| arrow("viewer-next", tr("Next picture"), "›", 1)));
    let caption = if s.media.failed.contains(&picture.url) {
        tr("The original didn't load; this is its preview.").to_owned()
    } else {
        match &picture.alt {
            Some(alt) => alt.clone(),
            None if several => tf!("{name} · {at1} of {len}", name = picture.name, at1 = v.at + 1, len = v.pictures.len()),
            None => picture.name.clone(),
        }
    };
    let (open, copy) = (picture.url.clone(), picture.url.clone());
    let bar = row()
        .w_full()
        .px(sc(16.0))
        .flex_wrap()
        .gap(sc(8.0))
        .center()
        .child(
            text(caption)
                .font(style(14.0, 500.0))
                .color(Color::WHITE)
                .max_w(sc(420.0))
                .wrap()
                .shrink(),
        )
        .child(button("viewer-open", tr("Open in browser"), Tone::Plain, p, move |_, tx| {
            let _ = tx.open_url(&open);
        }))
        .child(button("viewer-copy", tr("Copy link"), Tone::Plain, p, move |s, tx| {
            tx.copy(copy.clone());
            s.toast(tr("Link copied"));
        }))
        .child(button("viewer-save", tr("Save"), Tone::Primary, p, |s, tx| s.save_viewed(tx)))
        .child(button("viewer-close", tr("Close"), Tone::Plain, p, |s, _| s.close_viewer()));
    Some(
        layer(col())
            .key("viewer")
            .role("dialog")
            .label(tr("Picture"))
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.85))
            .center()
            .gap(sc(16.0))
            .modal_trap()
            .child(line)
            .child(bar)
            .on_press(|s: &mut State| s.close_viewer()),
    )
}

pub(super) fn scene_attachments(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let cdn = |n: &str| format!("https://cdn.discordapp.com/attachments/1/2/{n}");
    let file = |name: &str, kind: &str| Attachment {
        filename: name.into(),
        url: cdn(name),
        content_type: Some(kind.into()),
        size: 52_000,
        ..Default::default()
    };
    let wave: Vec<u8> = (0..60).map(|i| ((i as f32 * 0.35).sin().abs() * 255.0) as u8).collect();
    let mut list = s.timeline.messages.take("20");
    list.truncate(1);
    let base = Message {
        author: list[0].author.clone(),
        channel_id: "20".into(),
        timestamp: list[0].timestamp.clone(),
        ..Default::default()
    };
    list.clear();
    list.push(Message {
        id: "901".into(),
        attachments: vec![
            Attachment {
                width: Some(260),
                height: Some(120),
                description: Some("A gradient".into()),
                ..file("sky.png", "image/png")
            },
            Attachment {
                width: Some(260),
                height: Some(80),
                ..file("SPOILER_end.png", "image/png")
            },
            file("song.mp3", "audio/mpeg"),
            file("main.rs", "text/x-rust"),
            file("report.pdf", "application/pdf"),
        ],
        ..base.clone()
    });
    list.push(Message {
        id: "902".into(),
        flags: VOICE_MESSAGE,
        attachments: vec![Attachment {
            waveform: Some(base64::engine::general_purpose::STANDARD.encode(wave)),
            duration_secs: Some(14.0),
            ..file("voice-message.ogg", "audio/ogg")
        }],
        ..base
    });
    s.timeline.messages.replace("20", list);
    let art = ImageCache::new(Arc::new(|| {})).load(demo_png(260, 120, [88, 101, 242]));
    s.assets.images.insert(s.timeline.messages["20"][0].attachments[0].thumb_url(), art);
    s.media.texts.insert(
        cdn("main.rs"),
        (true, TextFile::Loaded("fn main() {\n    println!(\"hi\");\n}".into())),
    );
}

pub(super) fn scene_image_viewer(s: &mut State) {
    scene_attachments(s);
    let m = s.timeline.messages["20"][0].clone();
    let mut second = m.attachments[0].picture();
    second.name = "sea.png".into();
    let first = Picture {
        size: [1600.0, 740.0],
        ..m.attachments[0].picture()
    };
    s.open_viewer(vec![first, second], 0);
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    #[test]
    fn saved_names_cannot_leave_the_folder() {
        for (from, to) in [
            ("../../etc/passwd", "_.._etc_passwd"),
            ("a/b\\c:d.txt", "a_b_c_d.txt"),
            (".bashrc", "bashrc"),
            ("  ", "file"),
            ("naïve photo.png", "naïve photo.png"),
        ] {
            assert_eq!(safe_name(from), to);
        }
    }

    #[test]
    fn the_viewer_pages_through_pictures_but_not_covered_ones() {
        let (mut s, mut rx) = testing::state();
        scene_attachments(&mut s);
        let first = s.timeline.messages["20"][0].attachments[0].clone();
        let second = s.timeline.messages["20"][0].attachments[1].clone();
        while rx.try_recv().is_ok() {}
        s.view_picture("901", &first.thumb_url());
        assert_eq!(s.media.viewer.as_ref().unwrap().pictures.len(), 1);
        assert!(matches!(rx.try_recv(), Ok(Cmd::FetchImage { url }) if url == first.url));
        s.close_viewer();
        s.uncover(State::cover_key("901", &second.url));
        s.view_picture("901", &first.thumb_url());
        s.page_viewer(-1);
        let v = s.media.viewer.as_ref().unwrap();
        assert_eq!((v.at, v.pictures[1].name.as_str()), (1, "end.png"));
        assert!(s.take_original(&second.url, None) && s.media.failed.contains(&second.url));
        assert!(!s.take_original("https://cdn.discordapp.com/other.png", None));
    }

    #[test]
    fn uploads_carry_descriptions_and_the_spoiler_name() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.composing.take_reply();
        for _ in [1, 2] {
            s.composing.attach(|id| PendingAttachment {
                id,
                source: FileSource::Memory(Arc::from(&b"x"[..])),
                name: format!("{id}.png"),
                size: Some(1),
                content_type: "image/png".into(),
                loading: false,
                error: None,
                preview: None,
            });
        }
        s.toggle_file_spoiler(1);
        s.media.options.entry(2).or_default().alt = "A cat".into();
        while rx.try_recv().is_ok() {}
        s.send_draft(&mut tx);
        let Ok(Cmd::Send { files, extra, .. }) = rx.try_recv() else { panic!() };
        assert_eq!([&files[0].filename, &files[1].filename], ["SPOILER_1.png", "2.png"]);
        assert_eq!(extra["attachments"], json!([{}, {"description": "A cat"}]));
    }

    #[test]
    fn text_files_load_once_and_retry_after_a_failure() {
        let (mut s, mut rx) = testing::state();
        while rx.try_recv().is_ok() {}
        let url = "https://cdn.discordapp.com/attachments/1/2/a.txt";
        s.toggle_text(url);
        assert!(matches!(rx.try_recv(), Ok(Cmd::FetchText { .. })));
        s.toggle_text(url);
        s.toggle_text(url);
        assert!(rx.try_recv().is_err());
        s.apply_text(url, Err("offline".into()));
        s.toggle_text(url);
        s.toggle_text(url);
        assert!(matches!(rx.try_recv(), Ok(Cmd::FetchText { .. })));
        let big = Attachment { filename: "a.log".into(), size: MAX_TEXT_BYTES + 1, ..Default::default() };
        assert!(!big.is_text());
    }

    #[test]
    fn only_discords_files_are_saved() {
        let (mut s, _rx) = testing::state();
        s.save_attachment("https://evil.example/x", "x", &mut Tx::default());
        assert!(s.overlays.toast.is_some());
    }
}
