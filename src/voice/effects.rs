//! What can be done to camera pictures before anyone sees them: blurring or replacing what is
//! behind the person, and simple colour changes. Nothing here runs while no effect is chosen.
//!
//! Pictures are I420 (a plane of brightness, then two of colour at half the size) in video-range
//! BT.709, all of the camera's one size. A small neural network marks the person on a picture
//! scaled down to 256x144; the mark is steadied over time, its edges softened, and then scaled up
//! to mix the camera's picture with what goes behind.

use std::{
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use rten::{ModelOptions, RunOptions, ThreadPool};
use rten_tensor::{NdTensor, NdTensorView};
use rune::ImageLimits;
use sha2::{Digest, Sha256};

use super::{capture::CAMERA, transport::log};
use crate::config::{Background, Config, Tint};

pub(super) const WIDTH: usize = CAMERA.width() as usize;
pub(super) const HEIGHT: usize = CAMERA.height as usize;
/// Bytes of one picture.
pub(super) const FRAME: usize = WIDTH * HEIGHT * 3 / 2;
const PLANES: [(usize, usize); 3] = [(WIDTH, HEIGHT), (WIDTH / 2, HEIGHT / 2), (WIDTH / 2, HEIGHT / 2)];

/// MediaPipe's selfie segmentation; see THIRD_PARTY_NOTICES.txt.
static MODEL: &[u8] = include_bytes!("selfie_segmenter_landscape.onnx");
/// The size the model sees.
const MARK: (usize, usize) = (256, 144);
const BLOCK: usize = WIDTH / MARK.0;
const _: () = assert!(MARK.0 * BLOCK == WIDTH && MARK.1 * BLOCK == HEIGHT);

/// The background is blurred at a quarter of the size, which nobody can tell.
const SMALL: (usize, usize) = (WIDTH / 4, HEIGHT / 4);

/// Time for the effects of one picture, of the 33 ms between two.
const BUDGET_MS: f32 = 20.0;
/// However slow the computer is, the person is looked for again after this many pictures.
const MAX_AGE: u32 = 4;

/// The effects of one picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub background: Background,
    /// File name of the user's own picture, in [`directory`].
    pub image: String,
    pub tint: Tint,
}

impl Look {
    /// What the user has confirmed.
    pub fn chosen() -> Self {
        Self::of(&crate::config::get())
    }

    fn of(cfg: &Config) -> Self {
        Self { background: cfg.camera_background, image: cfg.camera_image.clone(), tint: cfg.camera_tint }
    }

    pub fn store(self, cfg: &mut Config) {
        (cfg.camera_background, cfg.camera_image, cfg.camera_tint) = (self.background, self.image, self.tint);
    }

    /// The camera's picture as it is.
    pub fn is_plain(&self) -> bool {
        self.background == Background::None && self.tint == Tint::None
    }
}

/// Gives how likely each point of a small picture (red, then green, then blue, 0 to 1) is a person.
type Finder = Box<dyn FnMut(&[f32]) -> Result<Vec<f32>, String> + Send>;

/// Buffers used again for every picture.
#[derive(Default)]
struct Scratch {
    picture: Vec<f32>,
    sums: [Vec<f32>; 4],
    spare: Vec<f32>,
    small: [Vec<u8>; 3],
}

#[derive(Default)]
pub(super) struct Effects {
    finder: Option<Finder>,
    /// The last search failed.
    faulty: bool,
    /// How sure we are of a person at each point, steadied over time.
    person: Vec<f32>,
    /// The same with soft edges, 255 for the person.
    mask: Vec<u8>,
    /// Pictures since the person was last looked for.
    age: u32,
    find_ms: f32,
    mix_ms: f32,
    /// Backgrounds at full size: the one that is sent and the one being tried.
    rooms: Vec<(Background, String, Vec<u8>)>,
    scratch: Scratch,
}

impl Effects {
    /// Call before the looks of each new picture.
    pub(super) fn next_frame(&mut self) {
        self.age = self.age.saturating_add(1);
    }

    /// Draws `frame` with a look into `out`. Several looks of one picture share finding the person.
    pub(super) fn draw(&mut self, look: &Look, frame: &[u8], out: &mut Vec<u8>) {
        out.resize(FRAME, 0);
        if look.background == Background::None {
            out.copy_from_slice(frame);
        } else {
            if (self.mask.is_empty() || self.age >= self.find_every())
                && let Some(fault) = self.find(frame)
            {
                log(format_args!("could not find the person: {fault}"));
            }
            let started = Instant::now();
            match look.background {
                Background::LightBlur => self.blur(frame, 4, out),
                Background::StrongBlur => self.blur(frame, 14, out),
                _ => {
                    let room = self.room(look);
                    let planes = planes(&self.rooms[room].2);
                    mix(frame, &self.mask, out, |plane, y, line| {
                        let width = line.len();
                        line.copy_from_slice(&planes[plane][y * width..][..width]);
                    });
                }
            }
            self.mix_ms = average(self.mix_ms, started);
        }
        tint(look.tint, out);
    }

    /// A slow computer looks for the person less often, rather than holding pictures up.
    fn find_every(&self) -> u32 {
        let left = (BUDGET_MS - self.mix_ms).max(1.0);
        ((self.find_ms / left).ceil() as u32).clamp(1, MAX_AGE)
    }

    /// Gives what went wrong when it starts to, not again for every picture after.
    fn find(&mut self, frame: &[u8]) -> Option<String> {
        let finder = self.finder.get_or_insert_with(|| {
            model().unwrap_or_else(|error| Box::new(move |_| Err(error.clone())))
        });
        let started = Instant::now();
        scale_for_model(frame, &mut self.scratch.picture);
        let found = finder(&self.scratch.picture);
        let fault = found.as_ref().err().filter(|_| !self.faulty).cloned();
        self.faulty = found.is_err();
        match found {
            // Something from long ago would only leave a ghost.
            Ok(found) if self.person.len() != found.len() || self.age > 2 * MAX_AGE => self.person = found,
            Ok(found) => {
                // Small changes are mostly flicker, large ones are movement.
                for (old, new) in self.person.iter_mut().zip(found) {
                    let change = new - *old;
                    *old += change * (0.4 + 0.6 * change.abs());
                }
            }
            // Hide everything: the room must not show because of a fault.
            Err(_) => self.person = vec![0.0; MARK.0 * MARK.1],
        }
        soften(&self.person, &mut self.mask);
        self.age = 0;
        self.find_ms = average(self.find_ms, started);
        fault
    }

    fn blur(&mut self, frame: &[u8], reach: usize, out: &mut [u8]) {
        let Self { mask, scratch: Scratch { sums, spare, small, .. }, .. } = self;
        let (width, height) = SMALL;
        spare.resize(width * height, 0.0);
        // The person counts for next to nothing, or they would glow around their edges.
        let [colors @ .., weights] = sums;
        weights.resize(width * height, 0.0);
        let mut line = [0u8; SMALL.0];
        let mut person = Stretch::new(mask, MARK, SMALL);
        for (y, weights) in weights.chunks_exact_mut(width).enumerate() {
            person.row(y, &mut line);
            for (weight, person) in weights.iter_mut().zip(line) {
                *weight = 259.0 - f32::from(person);
            }
        }
        for ((color, plane), (wide, _)) in colors.iter_mut().zip(planes(frame)).zip(PLANES) {
            shrink(plane, wide, color);
            for (color, weight) in color.iter_mut().zip(&*weights) {
                *color *= weight;
            }
        }
        for plane in colors.iter_mut().chain([&mut *weights]) {
            box_blur(plane, spare, width, reach);
            box_blur(plane, spare, width, reach);
        }
        for (small, color) in small.iter_mut().zip(&*colors) {
            small.clear();
            small.extend(color.iter().zip(&*weights).map(|(color, weight)| (color / weight + 0.5) as u8));
        }
        let mut behind: [Stretch; 3] = std::array::from_fn(|i| Stretch::new(&small[i], SMALL, PLANES[i]));
        mix(frame, mask, out, |plane, y, line| behind[plane].row(y, line));
    }

    /// Where the background of this look is in `rooms`.
    fn room(&mut self, look: &Look) -> usize {
        let image = if look.background == Background::Image { look.image.as_str() } else { "" };
        if let Some(at) = self.rooms.iter().position(|(kind, name, _)| *kind == look.background && name == image) {
            return at;
        }
        let made = match look.background {
            Background::Sunset => paint(sunset),
            Background::Hills => paint(hills),
            Background::Image => directory().and_then(|dir| load(&dir, image)).unwrap_or_else(|| {
                // Something has to hide the room.
                log(format_args!("the camera's background picture is missing"));
                paint(studio)
            }),
            _ => paint(studio),
        };
        self.rooms.insert(0, (look.background, image.to_owned(), made));
        self.rooms.truncate(2);
        0
    }
}

fn model() -> Result<Finder, String> {
    let steps = rten::op_registry!(Add, Conv, ConvTranspose, GlobalAveragePool, HardSwish, Mul, Relu, Resize, Sigmoid);
    let model = ModelOptions::with_ops(steps).load_static_slice(MODEL).map_err(|e| e.to_string())?;
    // More threads gain little here, and take from the call and the game beside it.
    let threads = Arc::new(ThreadPool::with_num_threads(2));
    Ok(Box::new(move |picture| {
        let picture = NdTensorView::from_data([1, 3, MARK.1, MARK.0], picture);
        let options = RunOptions::default().with_thread_pool(Some(Arc::clone(&threads)));
        let found = model.run_one(picture.into(), Some(options)).map_err(|e| e.to_string())?;
        Ok(NdTensor::<f32, 4>::try_from(found).map_err(|e| e.to_string())?.into_data())
    }))
}

fn average(before: f32, started: Instant) -> f32 {
    let now = started.elapsed().as_secs_f32() * 1000.0;
    if before == 0.0 { now } else { before * 0.9 + now * 0.1 }
}

fn planes(frame: &[u8]) -> [&[u8]; 3] {
    let (luma, colors) = frame.split_at(WIDTH * HEIGHT);
    let (blue, red) = colors.split_at(WIDTH * HEIGHT / 4);
    [luma, blue, red]
}

/// Averages blocks of pixels and turns them into what the model takes.
fn scale_for_model(frame: &[u8], out: &mut Vec<f32>) {
    let (width, height) = MARK;
    let [luma, blue, red] = planes(frame);
    out.resize(3 * width * height, 0.0);
    let (reds, rest) = out.split_at_mut(width * height);
    let (greens, blues) = rest.split_at_mut(width * height);
    for (row, lines) in luma.chunks_exact(WIDTH * BLOCK).enumerate() {
        let mut sums = [0u32; MARK.0];
        for line in lines.chunks_exact(WIDTH) {
            for (sum, block) in sums.iter_mut().zip(line.chunks_exact(BLOCK)) {
                *sum += block.iter().map(|y| u32::from(*y)).sum::<u32>();
            }
        }
        let colors = (row * BLOCK + BLOCK / 2) / 2 * (WIDTH / 2);
        for (column, sum) in sums.into_iter().enumerate() {
            let at = colors + (column * BLOCK + BLOCK / 2) / 2;
            let y = (sum as f32 / (BLOCK * BLOCK) as f32 - 16.0) / 219.0;
            let (b, r) = ((f32::from(blue[at]) - 128.0) / 224.0, (f32::from(red[at]) - 128.0) / 224.0);
            let to = row * width + column;
            reds[to] = (y + 1.5748 * r).clamp(0.0, 1.0);
            greens[to] = (y - 0.1873 * b - 0.4681 * r).clamp(0.0, 1.0);
            blues[to] = (y + 1.8556 * b).clamp(0.0, 1.0);
        }
    }
}

/// Smooths the outline and lets it fade over a few pixels.
fn soften(person: &[f32], mask: &mut Vec<u8>) {
    let (width, height) = MARK;
    let across: Vec<f32> = (0..width * height)
        .map(|i| {
            let (left, right) = (if i % width == 0 { i } else { i - 1 }, if i % width == width - 1 { i } else { i + 1 });
            (person[left] + 2.0 * person[i] + person[right]) / 4.0
        })
        .collect();
    mask.clear();
    mask.extend((0..width * height).map(|i| {
        let (above, below) = (if i < width { i } else { i - width }, if i + width >= width * height { i } else { i + width });
        let sure = (across[above] + 2.0 * across[i] + across[below]) / 4.0;
        let t = ((sure - 0.35) / 0.5).clamp(0.0, 1.0);
        (t * t * (3.0 - 2.0 * t) * 255.0 + 0.5) as u8
    }));
}

/// Puts the person of `frame` in front of what `behind` writes for a plane and row.
fn mix(frame: &[u8], mask: &[u8], out: &mut [u8], mut behind: impl FnMut(usize, usize, &mut [u8])) {
    let (mut share, mut room) = ([0u8; WIDTH], [0u8; WIDTH]);
    let mut at = 0;
    for (plane, (width, height)) in PLANES.into_iter().enumerate() {
        let mut person = Stretch::new(mask, MARK, (width, height));
        let (share, room) = (&mut share[..width], &mut room[..width]);
        for y in 0..height {
            person.row(y, share);
            behind(plane, y, room);
            let pixels = frame[at..at + width].iter().zip(&*share).zip(&*room);
            for (out, ((own, share), room)) in out[at..at + width].iter_mut().zip(pixels) {
                // 0 to 256, so that both ends are exact.
                let share = u16::from(*share) + u16::from(*share >> 7);
                *out = ((u16::from(*own) * share + u16::from(*room) * (256 - share) + 128) >> 8) as u8;
            }
            at += width;
        }
    }
}

/// Bilinear scaling of one plane, a row at a time.
struct Stretch<'a> {
    from: &'a [u8],
    width: usize,
    height: usize,
    to_height: usize,
    /// For each column of the result, the one it starts from and how much of the next to add.
    columns: Vec<(usize, u32)>,
    /// A row between two rows, with its last pixel twice.
    line: Vec<u16>,
}

impl<'a> Stretch<'a> {
    fn new(from: &'a [u8], (width, height): (usize, usize), (to_width, to_height): (usize, usize)) -> Self {
        let columns = (0..to_width).map(|x| Self::place(x, width, to_width)).collect();
        Self { from, width, height, to_height, columns, line: vec![0; width + 1] }
    }

    /// Where pixel `i` of `to` lies among `from`: an index, and 256ths of the way to the next.
    fn place(i: usize, from: usize, to: usize) -> (usize, u32) {
        let at = ((2 * i + 1) * from * 128 / to).saturating_sub(128).min((from - 1) * 256);
        (at / 256, (at % 256) as u32)
    }

    fn row(&mut self, y: usize, out: &mut [u8]) {
        let (top, part) = Self::place(y, self.height, self.to_height);
        let part = part as u16;
        let above = &self.from[top * self.width..][..self.width];
        let below = &self.from[(top + 1).min(self.height - 1) * self.width..][..self.width];
        for ((line, above), below) in self.line.iter_mut().zip(above).zip(below) {
            *line = u16::from(*above) * (256 - part) + u16::from(*below) * part;
        }
        self.line[self.width] = self.line[self.width - 1];
        for (out, (x, part)) in out.iter_mut().zip(&self.columns) {
            let (left, right) = (u32::from(self.line[*x]), u32::from(self.line[x + 1]));
            *out = ((left * (256 - part) + right * part + (1 << 15)) >> 16) as u8;
        }
    }
}

/// Averages a plane down to [`SMALL`].
fn shrink(plane: &[u8], wide: usize, out: &mut Vec<f32>) {
    let (width, height) = SMALL;
    let by = wide / width;
    let share = 1.0 / (by * by) as f32;
    out.clear();
    out.resize(width * height, 0.0);
    for (out, lines) in out.chunks_exact_mut(width).zip(plane.chunks_exact(wide * by)) {
        for line in lines.chunks_exact(wide) {
            for (out, block) in out.iter_mut().zip(line.chunks_exact(by)) {
                *out += block.iter().map(|v| u32::from(*v)).sum::<u32>() as f32 * share;
            }
        }
    }
}

/// Averages each point with those up to `reach` away in both directions. Takes as long for any reach.
fn box_blur(plane: &mut [f32], spare: &mut [f32], width: usize, reach: usize) {
    let (reach, height) = (reach as isize, (plane.len() / width) as isize);
    let share = 1.0 / (2 * reach + 1) as f32;
    for (from, to) in plane.chunks_exact(width).zip(spare.chunks_exact_mut(width)) {
        let at = |x: isize| from[x.clamp(0, width as isize - 1) as usize];
        let mut sum: f32 = (-reach..=reach).map(at).sum();
        for (x, to) in (0isize..).zip(to) {
            *to = sum * share;
            sum += at(x + reach + 1) - at(x - reach);
        }
    }
    let row = |y: isize| &spare[y.clamp(0, height - 1) as usize * width..][..width];
    let mut sums = vec![0f32; width];
    for y in -reach..=reach {
        for (sum, value) in sums.iter_mut().zip(row(y)) {
            *sum += value;
        }
    }
    for (y, to) in (0isize..).zip(plane.chunks_exact_mut(width)) {
        let change = row(y + reach + 1).iter().zip(row(y - reach));
        for ((to, sum), (new, old)) in to.iter_mut().zip(&mut sums).zip(change) {
            *to = *sum * share;
            *sum += new - old;
        }
    }
}

fn tint(tint: Tint, out: &mut [u8]) {
    let curve = |plane: usize, v: f32| match (tint, plane) {
        (Tint::Grey, 1 | 2) => 128.0,
        (Tint::Sepia, 1) => 112.0,
        (Tint::Sepia, 2) => 140.0,
        (Tint::Warm, 1) | (Tint::Cool, 2) => v - 8.0,
        (Tint::Warm, 2) | (Tint::Cool, 1) => v + 8.0,
        (Tint::Bright, 0) => 16.0 + 219.0 * ((v - 16.0) / 219.0).clamp(0.0, 1.0).powf(0.75),
        _ => v,
    };
    let mut rest = out;
    for (plane, (width, height)) in PLANES.into_iter().enumerate() {
        let (pixels, after) = rest.split_at_mut(width * height);
        rest = after;
        let table: [u8; 256] = std::array::from_fn(|v| (curve(plane, v as f32) + 0.5) as u8);
        if (0..=255u8).any(|v| table[usize::from(v)] != v) {
            for v in pixels {
                *v = table[usize::from(*v)];
            }
        }
    }
}

fn yuv([r, g, b]: [f32; 3]) -> [u8; 3] {
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [16.0 + 219.0 * y, 128.0 + 224.0 * (b - y) / 1.8556, 128.0 + 224.0 * (r - y) / 1.5748].map(|v| (v + 0.5) as u8)
}

/// A picture from the colour at each place, both from 0 to 1.
fn paint(color: impl Fn(f32, f32) -> [f32; 3]) -> Vec<u8> {
    let mut frame = vec![0; FRAME];
    let (luma, colors) = frame.split_at_mut(WIDTH * HEIGHT);
    let (blue, red) = colors.split_at_mut(WIDTH * HEIGHT / 4);
    for (i, luma) in luma.iter_mut().enumerate() {
        let (x, y) = (i % WIDTH, i / WIDTH);
        let [l, b, r] = yuv(color(x as f32 / WIDTH as f32, y as f32 / HEIGHT as f32));
        *luma = l;
        if x % 2 == 0 && y % 2 == 0 {
            let at = y / 2 * (WIDTH / 2) + x / 2;
            (blue[at], red[at]) = (b, r);
        }
    }
    frame
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

/// A wall with a soft light on it.
fn studio(x: f32, y: f32) -> [f32; 3] {
    let away = ((x - 0.5) * 1.6).hypot(y - 0.35);
    blend([0.46, 0.45, 0.43], [0.13, 0.13, 0.14], away)
}

fn sunset(_: f32, y: f32) -> [f32; 3] {
    let middle = [0.85, 0.45, 0.42];
    if y < 0.6 { blend([0.18, 0.16, 0.38], middle, y / 0.6) } else { blend(middle, [1.0, 0.75, 0.45], (y - 0.6) / 0.4) }
}

fn hills(x: f32, y: f32) -> [f32; 3] {
    let mut color = blend([0.55, 0.74, 0.91], [0.93, 0.95, 0.92], y * 1.6);
    for (i, green) in [[0.56, 0.70, 0.66], [0.36, 0.55, 0.45], [0.20, 0.38, 0.28]].into_iter().enumerate() {
        let i = i as f32;
        let ridge = 0.5 + 0.14 * i + 0.06 * (x * (5.0 + 2.0 * i) + 2.0 * i).sin() + 0.015 * (x * 17.0 + i).sin();
        if y > ridge {
            color = green;
        }
    }
    color
}

/// Largest picture file taken as a background.
const MAX_FILE: u64 = 20 * 1024 * 1024;
const IMAGE_LIMITS: ImageLimits = ImageLimits::new().with_first_frame_only(true).with_max_source_pixels(50_000_000);

/// Why a picture wasn't taken as a background.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// Not a picture, or too large.
    Picture,
    Disk(String),
}

/// Where the user's backgrounds are kept.
pub fn directory() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    Some(base.join("runecord/camera-backgrounds"))
}

/// Copies a picture into `dir`, no larger than the camera's and without what else the file says,
/// like where a photo was taken. Gives its name there.
pub fn import(file: &Path, dir: &Path) -> Result<String, Refused> {
    let disk = |e: std::io::Error| Refused::Disk(e.to_string());
    if !std::fs::metadata(file).map_err(disk)?.is_file() {
        return Err(Refused::Picture);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file).and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes)).map_err(disk)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(Refused::Picture);
    }
    let (width, height, rgba) = fitted(&bytes).ok_or(Refused::Picture)?;
    let png = rune::encode_png_rgba8(width, height, &rgba).map_err(|e| Refused::Disk(e.0))?;
    let name = format!("{:x}.png", Sha256::digest(&png));
    let temp = dir.join(format!("{name}.tmp"));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .and_then(|()| std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp))
        .and_then(|mut f| f.write_all(&png))
        .and_then(|()| std::fs::rename(&temp, dir.join(&name)))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            disk(e)
        })?;
    Ok(name)
}

/// Deletes the backgrounds that were only tried.
pub fn keep_only(dir: &Path, name: &str) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name() != name {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn load(dir: &Path, name: &str) -> Option<Vec<u8>> {
    // The name comes from the config file, and only ever names a file here.
    let name = Path::new(name).file_name().filter(|n| *n == name)?;
    let (width, height, rgba) = fitted(&std::fs::read(dir.join(name)).ok()?)?;
    let (width, height) = (width as usize, height as usize);
    let mut full = [(); 3].map(|()| Vec::with_capacity(width * height));
    for pixel in rgba.chunks_exact(4) {
        for (plane, v) in full.iter_mut().zip(yuv([pixel[0], pixel[1], pixel[2]].map(|v| f32::from(v) / 255.0))) {
            plane.push(v);
        }
    }
    let mut frame = vec![0; FRAME];
    let mut rest = &mut frame[..];
    for (plane, size) in full.iter().zip(PLANES) {
        let (out, after) = rest.split_at_mut(size.0 * size.1);
        rest = after;
        let mut scaled = Stretch::new(plane, (width, height), size);
        for (y, line) in out.chunks_exact_mut(size.0).enumerate() {
            scaled.row(y, line);
        }
    }
    Some(frame)
}

/// The middle of a picture in the camera's shape and no larger than it, opaque.
fn fitted(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (wide, high) = (WIDTH as u32, HEIGHT as u32);
    let (width, height, rgba) = rune::raster_rgba_contain(bytes, 2 * wide, 2 * wide, IMAGE_LIMITS).ok()?;
    let (w, h) = (width.min(height * wide / high).max(1), height.min(width * high / wide).max(1));
    let (left, top) = ((width - w) as usize / 2, (height - h) as usize / 2);
    let mut cut = Vec::with_capacity(w as usize * h as usize * 4);
    for line in rgba.chunks_exact(width as usize * 4).skip(top).take(h as usize) {
        for pixel in line[left * 4..].chunks_exact(4).take(w as usize) {
            let solid = |v: u8| (u16::from(v) * u16::from(pixel[3]) / 255) as u8;
            cut.extend([solid(pixel[0]), solid(pixel[1]), solid(pixel[2]), 255]);
        }
    }
    if w > wide && h > high {
        return Some((wide, high, rune::downsample_rgba(w, h, &cut, wide, high).ok()?));
    }
    Some((w, h, cut))
}

/// Someone drawn in front of a striped wall, close enough to a person for the model.
pub(super) fn someone() -> Vec<u8> {
    paint(|x, y| {
        let (x, y) = (x * WIDTH as f32, y * HEIGHT as f32);
        let round = |cx: f32, cy: f32, rx: f32, ry: f32| ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0;
        let color: [u8; 3] = if round(600.0, 250.0, 16.0, 8.0) || round(680.0, 250.0, 16.0, 8.0) {
            [30, 30, 30]
        } else if round(640.0, 335.0, 36.0, 8.0) {
            [150, 60, 60]
        } else if round(640.0, 290.0, 8.0, 20.0) {
            [185, 130, 110]
        } else if round(640.0, 270.0, 105.0, 140.0) {
            [215, 165, 140]
        } else if round(640.0, 230.0, 135.0, 165.0) {
            [50, 35, 25]
        } else if (x - 640.0).abs() < 60.0 && y > 350.0 && y < 520.0 {
            [190, 140, 115]
        } else if round(640.0, 800.0, 330.0, 330.0) {
            [40, 60, 110]
        } else if (x / 80.0) as u32 % 2 == 0 {
            [150, 160, 150]
        } else {
            [120, 130, 125]
        };
        color.map(|v| f32::from(v) / 255.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person over the right half of the picture.
    fn right_half(_: &[f32]) -> Result<Vec<f32>, String> {
        Ok((0..MARK.0 * MARK.1).map(|i| if i % MARK.0 >= MARK.0 / 2 { 1.0 } else { 0.0 }).collect())
    }

    fn effects(finder: impl FnMut(&[f32]) -> Result<Vec<f32>, String> + Send + 'static) -> Effects {
        Effects { finder: Some(Box::new(finder)), ..Default::default() }
    }

    fn look(background: Background) -> Look {
        Look { background, ..Default::default() }
    }

    fn drawn(effects: &mut Effects, look: &Look, frame: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        effects.next_frame();
        effects.draw(look, frame, &mut out);
        out
    }

    /// Stripes 8 pixels wide, which any blur takes the contrast from.
    fn stripes() -> Vec<u8> {
        paint(|x, _| if (x * WIDTH as f32) as u32 / 8 % 2 == 0 { [0.1, 0.2, 0.3] } else { [0.9, 0.6, 0.5] })
    }

    /// The same columns of every row, in all three planes.
    fn columns(frame: &[u8], from: usize, to: usize) -> Vec<u8> {
        let sides = planes(frame).into_iter().zip(PLANES);
        sides.flat_map(|(plane, (width, _))| {
            let by = WIDTH / width;
            plane.chunks_exact(width).flat_map(move |line| line[from / by..to / by].to_vec())
        }).collect()
    }

    /// Brightest minus darkest in the middle row, between two columns.
    fn contrast(frame: &[u8], from: usize, to: usize) -> u8 {
        let line = &frame[HEIGHT / 2 * WIDTH..][from..to];
        line.iter().max().unwrap() - line.iter().min().unwrap()
    }

    #[test]
    fn effects_are_off_at_first_and_remembered_once_chosen() {
        assert_eq!(Look::of(&crate::config::parse(crate::config::DEFAULT_FILE).unwrap()), Look::default());
        let look = Look { background: Background::LightBlur, image: "mine.png".into(), tint: Tint::Cool };
        let mut cfg = Config::default();
        look.clone().store(&mut cfg);
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("camera_background = \"light-blur\""));
        assert_eq!(Look::of(&crate::config::parse(&text).unwrap()), look);
    }

    #[test]
    fn no_effect_changes_nothing_and_looks_for_nobody() {
        let frame = stripes();
        let mut effects = effects(|_| panic!("nobody has to be found"));
        assert!(Look::default().is_plain() && !look(Background::LightBlur).is_plain());
        assert_eq!(drawn(&mut effects, &Look::default(), &frame), frame);
        let grey = Look { tint: Tint::Grey, ..Default::default() };
        let out = drawn(&mut effects, &grey, &frame);
        assert!(!grey.is_plain() && planes(&out)[0] == planes(&frame)[0]);
        assert!(out[WIDTH * HEIGHT..].iter().all(|v| *v == 128));
    }

    #[test]
    fn blur_leaves_the_person_and_hides_the_room() {
        let frame = stripes();
        let mut effects = effects(right_half);
        let light = drawn(&mut effects, &look(Background::LightBlur), &frame);
        let strong = drawn(&mut effects, &look(Background::StrongBlur), &frame);
        for out in [&light, &strong] {
            assert_eq!(columns(out, 680, WIDTH), columns(&frame, 680, WIDTH), "the person");
        }
        assert!(contrast(&frame, 100, 500) > 80);
        assert!(contrast(&light, 100, 500) < 20 && contrast(&strong, 100, 500) < 8);
        // A strong blur also hides what is larger.
        let wide = paint(|x, _| if (x * WIDTH as f32) as u32 / 40 % 2 == 0 { [0.1; 3] } else { [0.9; 3] });
        let of = |effects: &mut Effects, kind| contrast(&drawn(effects, &look(kind), &wide), 100, 500);
        assert!(of(&mut effects, Background::StrongBlur) * 2 < of(&mut effects, Background::LightBlur));
    }

    #[test]
    fn the_person_does_not_glow_into_a_blurred_room() {
        // Bright person, dark room.
        let frame = paint(|x, _| if x >= 0.5 { [1.0; 3] } else { [0.0; 3] });
        let out = drawn(&mut effects(right_half), &look(Background::StrongBlur), &frame);
        let line = &out[HEIGHT / 2 * WIDTH..][..WIDTH];
        assert!(line[..600].iter().all(|y| *y < 30), "{:?}", &line[560..600]);
    }

    #[test]
    fn a_replacement_fills_the_room_only() {
        let frame = stripes();
        for (kind, room) in [(Background::Studio, paint(studio)), (Background::Sunset, paint(sunset)), (Background::Hills, paint(hills))] {
            let out = drawn(&mut effects(right_half), &look(kind), &frame);
            assert_eq!(columns(&out, 0, 600), columns(&room, 0, 600), "{kind:?}");
            assert_eq!(columns(&out, 680, WIDTH), columns(&frame, 680, WIDTH), "{kind:?}");
            assert_eq!(room.len(), FRAME);
        }
    }

    #[test]
    fn a_fault_or_a_missing_picture_never_shows_the_room() {
        let frame = stripes();
        let out = drawn(&mut effects(|_| Err("broken".into())), &look(Background::Sunset), &frame);
        assert_eq!(out, paint(sunset));
        let own = Look { background: Background::Image, image: "gone.png".into(), ..Default::default() };
        let out = drawn(&mut effects(|_| Ok(vec![0.0; MARK.0 * MARK.1])), &own, &frame);
        assert_eq!(out, paint(studio));
    }

    #[test]
    fn a_fault_is_told_once_until_it_passes() {
        let mut answers = [false, false, true, false].into_iter();
        let mut effects = effects(move |picture| if answers.next().unwrap() { right_half(picture) } else { Err("broken".into()) });
        let told = [(); 4].map(|()| effects.find(&stripes()).is_some());
        assert_eq!(told, [true, false, false, true]);
    }

    #[test]
    fn every_change_shows_on_the_next_picture() {
        let frame = stripes();
        let mut effects = effects(right_half);
        let sepia = Look { tint: Tint::Sepia, ..look(Background::Hills) };
        let looks = [look(Background::StrongBlur), sepia, Look::default(), look(Background::Studio), Look::default()];
        let mut before = Vec::new();
        for look in &looks {
            let out = drawn(&mut effects, look, &frame);
            assert_ne!(out, before);
            assert_eq!(out == frame, look.is_plain());
            before = out;
        }
    }

    #[test]
    fn the_outline_is_steady_but_follows_movement() {
        let mut answers = [0.5, 0.6, 1.0].into_iter();
        let mut effects = effects(move |_| Ok(vec![answers.next().unwrap(); MARK.0 * MARK.1]));
        let mut seen = Vec::new();
        for _ in 0..3 {
            effects.next_frame();
            effects.find(&stripes());
            seen.push(effects.person[0]);
        }
        assert_eq!(seen[0], 0.5);
        assert!(seen[1] > 0.5 && seen[1] < 0.56, "flicker is damped: {seen:?}");
        assert!(seen[2] > 0.8, "movement isn't: {seen:?}");
    }

    #[test]
    fn a_slow_computer_looks_for_the_person_less_often() {
        let (count, counted) = std::sync::mpsc::channel();
        let mut effects = effects(move |picture| {
            let _ = count.send(());
            std::thread::sleep(std::time::Duration::from_millis(60));
            right_half(picture)
        });
        let frame = stripes();
        for _ in 0..8 {
            let out = drawn(&mut effects, &look(Background::Studio), &frame);
            assert_eq!(columns(&out, 680, WIDTH), columns(&frame, 680, WIDTH), "no picture goes without");
        }
        assert!((2..=3).contains(&counted.try_iter().count()));
    }

    #[test]
    fn two_looks_of_one_picture_find_the_person_once() {
        let (count, counted) = std::sync::mpsc::channel();
        let mut effects = effects(move |picture| {
            let _ = count.send(());
            right_half(picture)
        });
        let (frame, mut out) = (stripes(), Vec::new());
        effects.next_frame();
        effects.draw(&look(Background::Studio), &frame, &mut out);
        effects.draw(&look(Background::LightBlur), &frame, &mut out);
        assert_eq!(counted.try_iter().count(), 1);
    }

    #[test]
    fn the_bundled_model_finds_a_person_and_no_one_in_an_empty_room() {
        let mut picture = Vec::new();
        let mut finder = model().unwrap();
        scale_for_model(&someone(), &mut picture);
        let found = finder(&picture).unwrap();
        let at = |x: usize, y: usize| found[y / BLOCK * MARK.0 + x / BLOCK];
        assert!(at(640, 270) > 0.9 && at(640, 650) > 0.9, "face and chest");
        assert!(at(50, 50) < 0.1 && at(1200, 50) < 0.1 && at(150, 350) < 0.1, "the wall");
        scale_for_model(&paint(|_, _| [0.5; 3]), &mut picture);
        assert!(finder(&picture).unwrap().iter().all(|sure| *sure < 0.5));
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("runecord-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn picture(dir: &Path, name: &str, width: u32, height: u32, rgba: [u8; 4]) -> PathBuf {
        let pixels: Vec<u8> = rgba.into_iter().cycle().take((width * height * 4) as usize).collect();
        std::fs::write(dir.join(name), rune::encode_png_rgba8(width, height, &pixels).unwrap()).unwrap();
        dir.join(name)
    }

    #[test]
    fn a_users_picture_is_copied_in_and_fills_the_frame() {
        use std::os::unix::fs::PermissionsExt;
        let (from, home) = (folder("from"), folder("to"));
        let to = home.join("runecord/camera-backgrounds");
        // Tall, wide, tiny and larger than the camera's.
        for (width, height) in [(300, 900), (900, 300), (1, 1), (3000, 2000)] {
            let name = import(&picture(&from, "mine.png", width, height, [200, 30, 30, 255]), &to).unwrap();
            let size = rune::probe_raster(&std::fs::read(to.join(&name)).unwrap(), ImageLimits::new()).unwrap().encoded_size;
            assert!(size[0] <= WIDTH as u32 && size[1] <= HEIGHT as u32);
            let frame = load(&to, &name).unwrap();
            let want = yuv([200.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0]);
            for (plane, want) in planes(&frame).into_iter().zip(want) {
                assert!(plane.iter().all(|v| v.abs_diff(want) <= 2), "{width}x{height}");
            }
        }
        let last = import(&picture(&from, "other.png", 64, 36, [1, 2, 3, 255]), &to).unwrap();
        keep_only(&to, &last);
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1);
        assert!(load(&to, &last).is_some() && from.join("mine.png").exists());
        assert!(load(&to, "../from/mine.png").is_none() && load(&to, "").is_none());
        for made in [&to, &home.join("runecord")] {
            assert_eq!(std::fs::metadata(made).unwrap().permissions().mode() & 0o777, 0o700, "nobody else may look");
        }
        let _ = (std::fs::remove_dir_all(from), std::fs::remove_dir_all(home));
    }

    #[test]
    fn wrong_and_huge_files_are_refused() {
        let (from, to) = (folder("bad"), folder("none"));
        let write = |name: &str, bytes: &[u8]| {
            std::fs::write(from.join(name), bytes).unwrap();
            from.join(name)
        };
        let refused = |file: &Path| import(file, &to).unwrap_err();
        assert_eq!(refused(&write("a.png", b"not a picture")), Refused::Picture);
        assert_eq!(refused(&write("empty.png", b"")), Refused::Picture);
        assert_eq!(refused(&write("a.svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>")), Refused::Picture);
        let whole = std::fs::read(picture(&from, "whole.png", 640, 360, [9, 9, 9, 255])).unwrap();
        assert_eq!(refused(&write("cut.png", &whole[..whole.len() / 2])), Refused::Picture);
        // A header may promise far more pixels than the file is long.
        let mut bomb = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bomb.extend([0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 8, 6, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(refused(&write("bomb.png", &bomb)), Refused::Picture);
        let large = write("large.png", &whole);
        std::fs::File::options().write(true).open(&large).unwrap().set_len(MAX_FILE + 1).unwrap();
        assert_eq!(refused(&large), Refused::Picture);
        assert_eq!(refused(&from), Refused::Picture, "a folder");
        assert!(matches!(refused(&from.join("missing.png")), Refused::Disk(_)));
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0, "nothing is left behind");
        let _ = (std::fs::remove_dir_all(from), std::fs::remove_dir_all(to));
    }

    /// `cargo test --release milliseconds_per_frame -- --ignored --nocapture`
    #[test]
    #[ignore = "measures; only means something in a release build"]
    fn milliseconds_per_frame() {
        let (frame, mut out) = (someone(), Vec::new());
        for background in [Background::None, Background::LightBlur, Background::StrongBlur, Background::Studio] {
            let look = Look { background, tint: Tint::Warm, ..Default::default() };
            let mut effects = Effects::default();
            // Loads the model and paints the background.
            effects.draw(&look, &frame, &mut out);
            let started = Instant::now();
            for _ in 0..100 {
                // Every picture looks for the person, as on a fast computer.
                effects.age = MAX_AGE;
                effects.draw(&look, &frame, &mut out);
            }
            let whole = started.elapsed().as_secs_f32() * 10.0;
            println!("{background:?} with a tint: {whole:.2} ms per {WIDTH}x{HEIGHT} picture ({:.2} finding the person, {:.2} mixing)", effects.find_ms, effects.mix_ms);
        }
    }
}
