//! Cameras, and the one way their pictures go: read raw from GStreamer, drawn with the chosen
//! effects, then encoded for the call or shown as the preview.
//!
//! A camera can be opened once only, so the call and a preview beside it share a [`Feed`], each
//! with its own look. Screen shares are captured and encoded elsewhere (`capture`) and never pass
//! through here.

use std::{
    collections::HashMap,
    io::{Read, Write},
    process::Child,
    sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak},
};

use openh264::formats::YUVSlices;

use super::{
    capture::{self, CAMERA, CaptureSession},
    effects::{self, Effects, FRAME, HEIGHT, Look, WIDTH},
    picture::Canvas,
};
use crate::i18n::{tf, tr};

/// Takes each drawn picture, or why there are no more.
type Sink = Box<dyn FnMut(Result<&[u8], &str>) + Send>;

struct Viewer {
    wanted: Weak<()>,
    look: Box<dyn Fn() -> Look + Send>,
    sink: Sink,
}

/// Pictures on their way from the thread that reads to the one that draws.
#[derive(Default)]
struct Waiting {
    /// Only the newest: one that can't be drawn in time is left out.
    fresh: Option<Vec<u8>>,
    /// A buffer to read the next one into.
    spare: Option<Vec<u8>>,
    ended: Option<String>,
}

#[derive(Default)]
struct Running {
    stopped: bool,
    child: Option<Child>,
}

#[derive(Default)]
struct Shared {
    waiting: Mutex<Waiting>,
    arrived: Condvar,
    joining: Mutex<Vec<Viewer>>,
    running: Mutex<Running>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn arrive(&self, picture: Vec<u8>) {
        let mut waiting = lock(&self.waiting);
        if let Some(late) = waiting.fresh.replace(picture) {
            waiting.spare = Some(late);
        }
        self.arrived.notify_one();
    }

    fn end(&self, why: String) {
        lock(&self.waiting).ended = Some(why);
        self.arrived.notify_one();
    }

    fn next(&self) -> Result<Vec<u8>, String> {
        let mut waiting = lock(&self.waiting);
        loop {
            if let Some(picture) = waiting.fresh.take() {
                return Ok(picture);
            }
            if let Some(why) = &waiting.ended {
                return Err(why.clone());
            }
            waiting = self.arrived.wait(waiting).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Reads the camera until it ends or [`Running::stopped`].
    fn read(&self, source: &[String]) -> String {
        let mut pictures = {
            let mut running = lock(&self.running);
            if running.stopped {
                return String::new();
            }
            let mut child = match capture::raw_pictures(source, CAMERA).spawn() {
                Ok(child) => child,
                Err(error) => return capture::not_started(error),
            };
            let pictures = child.stdout.take();
            running.child = Some(child);
            pictures.expect("stdout is piped")
        };
        loop {
            let spare = lock(&self.waiting).spare.take();
            let mut picture = spare.unwrap_or_else(|| vec![0; FRAME]);
            if pictures.read_exact(&mut picture).is_err() {
                break;
            }
            self.arrive(picture);
        }
        drop(pictures);
        let child = lock(&self.running).child.take();
        match child.map(|mut child| child.wait()) {
            Some(Ok(status)) => tf!("the camera stopped ({status})", status = status),
            _ => tr("the camera stopped").into(),
        }
    }

    fn draw(&self) {
        let (mut effects, mut viewers, mut drawn) = (Effects::default(), Vec::<Viewer>::new(), Vec::new());
        loop {
            let next = self.next();
            viewers.append(&mut lock(&self.joining));
            viewers.retain(|viewer| viewer.wanted.strong_count() > 0);
            let picture = match next {
                Ok(picture) => picture,
                Err(why) => return viewers.iter_mut().for_each(|viewer| (viewer.sink)(Err(&why))),
            };
            effects.next_frame();
            let mut last: Option<Look> = None;
            for viewer in &mut viewers {
                let look = (viewer.look)();
                if look.is_plain() {
                    (viewer.sink)(Ok(&picture));
                    continue;
                }
                if last.as_ref() != Some(&look) {
                    effects.draw(&look, &picture, &mut drawn);
                    last = Some(look);
                }
                (viewer.sink)(Ok(&drawn));
            }
            lock(&self.waiting).spare.get_or_insert(picture);
        }
    }
}

/// An open camera, closed when nobody watches it any more.
struct Feed(Arc<Shared>);

impl Feed {
    /// The camera `device`, like `/dev/video0`, which may be open already.
    fn open(device: &str) -> Arc<Self> {
        /// Open cameras, and a lock that each holds until its device is free again.
        static OPEN: LazyLock<Mutex<HashMap<String, (Weak<Feed>, Arc<Mutex<()>>)>>> = LazyLock::new(Default::default);
        let mut open = lock(&OPEN);
        let (feed, device_lock) = open.entry(device.to_owned()).or_default();
        if let Some(feed) = feed.upgrade().filter(|feed| feed.ended().is_none()) {
            return feed;
        }
        let source = ["v4l2src".to_owned(), format!("device={device}"), "do-timestamp=true".into(), "!".into(), "decodebin".into()];
        let new = Self::of(source.into(), Arc::clone(device_lock));
        *feed = Arc::downgrade(&new);
        new
    }

    fn of(source: Vec<String>, device_lock: Arc<Mutex<()>>) -> Arc<Self> {
        let feed = Self::unfed();
        let shared = Arc::clone(&feed.0);
        std::thread::spawn(move || {
            let _device = lock(&device_lock);
            let why = shared.read(&source);
            shared.end(why);
        });
        feed
    }

    /// A feed that draws what is given to [`Shared::arrive`].
    fn unfed() -> Arc<Self> {
        let shared = Arc::<Shared>::default();
        let drawing = Arc::clone(&shared);
        std::thread::spawn(move || drawing.draw());
        Arc::new(Self(shared))
    }

    fn ended(&self) -> Option<String> {
        lock(&self.0.waiting).ended.clone()
    }

    /// Gives `sink` every picture, drawn as `look` says at that moment, until the result is dropped.
    fn watch(self: Arc<Self>, look: impl Fn() -> Look + Send + 'static, mut sink: Sink) -> Watching {
        let wanted = Arc::new(());
        // Held so that the end is either seen here or told to the new viewer.
        let waiting = lock(&self.0.waiting);
        match &waiting.ended {
            Some(why) => sink(Err(why)),
            None => lock(&self.0.joining).push(Viewer { wanted: Arc::downgrade(&wanted), look: Box::new(look), sink }),
        }
        drop(waiting);
        Watching { _wanted: wanted, feed: self }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let mut running = lock(&self.0.running);
        running.stopped = true;
        match &mut running.child {
            // The reading thread sees the end and waits for it.
            Some(child) => _ = child.kill(),
            // Not started, or ended already.
            None => self.0.end(tr("the camera stopped").into()),
        }
    }
}

struct Watching {
    _wanted: Arc<()>,
    feed: Arc<Feed>,
}

/// Our camera for the others in a call, encoded to H.264.
pub(super) struct Outgoing {
    encoded: CaptureSession,
    watching: Watching,
}

impl Outgoing {
    /// `look` is asked for every picture.
    pub(super) fn start(device: &str, look: impl Fn() -> Look + Send + 'static) -> Result<Self, String> {
        Self::of(|| Feed::open(device), look)
    }

    fn of(feed: impl FnOnce() -> Arc<Feed>, look: impl Fn() -> Look + Send + 'static) -> Result<Self, String> {
        let (encoded, input) = CaptureSession::encoder(CAMERA)?;
        let mut input = Some(input);
        let watching = feed().watch(look, Box::new(move |picture| {
            // Closing the input ends the encoder, and with it `next_access_unit`.
            let written = picture.is_ok_and(|picture| input.as_mut().is_some_and(|input| input.write_all(picture).is_ok()));
            if !written {
                input = None;
            }
        }));
        Ok(Self { encoded, watching })
    }

    pub(super) async fn next_access_unit(&mut self) -> Result<Vec<u8>, String> {
        self.encoded.next_access_unit().await.map_err(|error| self.watching.feed.ended().unwrap_or(error))
    }
}

fn slices(picture: &[u8]) -> YUVSlices<'_> {
    let (luma, colors) = picture.split_at(WIDTH * HEIGHT);
    let (blue, red) = colors.split_at(WIDTH * HEIGHT / 4);
    YUVSlices::new((luma, blue, red), (WIDTH, HEIGHT), (WIDTH, WIDTH / 2, WIDTH / 2))
}

/// Shows the camera as the picture `preview` until dropped. Nobody else sees it.
pub struct CameraTest {
    _watching: Option<Watching>,
    _canvas: Option<Canvas>,
    look: Arc<Mutex<Look>>,
}

impl CameraTest {
    /// `failed` is called from another thread.
    pub fn start(device: &str, look: Look, failed: impl FnOnce(String) + Send + 'static) -> Self {
        let look = Arc::new(Mutex::new(look));
        let (tried, mut canvas, mut failed) = (Arc::clone(&look), Canvas::new("preview".into()), Some(failed));
        let watching = Feed::open(device).watch(move || lock(&tried).clone(), Box::new(move |picture| match picture {
            Ok(picture) => canvas.show(&slices(picture)),
            Err(why) => {
                if let Some(failed) = failed.take() {
                    failed(why.to_owned());
                }
            }
        }));
        Self { _watching: Some(watching), _canvas: None, look }
    }

    /// Shows the next pictures with another look.
    pub fn show(&self, look: Look) {
        *lock(&self.look) = look;
    }

    /// A drawn person instead of a camera, for scenes.
    pub fn drawn(look: Look) -> Self {
        let mut picture = effects::someone();
        if !look.is_plain() {
            let mut out = Vec::new();
            Effects::default().draw(&look, &picture, &mut out);
            picture = out;
        }
        let mut canvas = Canvas::new("preview".into());
        canvas.show(&slices(&picture));
        Self { _watching: None, _canvas: Some(canvas), look: Arc::new(Mutex::new(look)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Background, Tint};
    use openh264::{decoder::Decoder, formats::YUVSource};
    use std::{sync::mpsc, time::Duration};

    fn grey() -> Look {
        Look { tint: Tint::Grey, ..Default::default() }
    }

    /// Mid grey with colour, so that [`grey`] shows.
    fn picture(brightness: u8) -> Vec<u8> {
        let mut picture = vec![60; FRAME];
        picture[..WIDTH * HEIGHT].fill(brightness);
        picture
    }

    type Seen = mpsc::Receiver<Result<Vec<u8>, String>>;

    fn watch(feed: &Arc<Feed>, look: &Arc<Mutex<Look>>) -> (Watching, Seen) {
        let (seen, sees) = mpsc::channel();
        let look = Arc::clone(look);
        let watching = Arc::clone(feed).watch(move || lock(&look).clone(), Box::new(move |p| _ = seen.send(p.map(<[u8]>::to_vec).map_err(str::to_owned))));
        (watching, sees)
    }

    fn next(sees: &Seen) -> Vec<u8> {
        sees.recv_timeout(Duration::from_secs(20)).expect("a picture").unwrap()
    }

    #[test]
    fn a_change_of_look_is_in_the_next_picture_of_the_same_camera() {
        let feed = Feed::unfed();
        let look = Arc::new(Mutex::new(Look::default()));
        let (_watching, sees) = watch(&feed, &look);
        let show = |brightness, now: Look| {
            *lock(&look) = now;
            feed.0.arrive(picture(brightness));
            next(&sees)
        };
        assert_eq!(show(100, Look::default()), picture(100));
        let changed = show(101, grey());
        assert!(changed[..WIDTH * HEIGHT].iter().all(|y| *y == 101) && changed[WIDTH * HEIGHT..].iter().all(|c| *c == 128));
        assert_eq!(show(102, Look::default()), picture(102), "and back, untouched");
    }

    #[test]
    fn a_look_being_tried_is_seen_in_the_preview_only() {
        let feed = Feed::unfed();
        let (sent, tried) = (Arc::new(Mutex::new(Look::default())), Arc::new(Mutex::new(grey())));
        let (_sending, call) = watch(&feed, &sent);
        let (previewing, preview) = watch(&feed, &tried);
        feed.0.arrive(picture(100));
        assert_eq!(next(&call), picture(100));
        assert_ne!(next(&preview), picture(100));
        drop(previewing);
        feed.0.arrive(picture(110));
        assert_eq!(next(&call), picture(110), "the call goes on without the preview");
        assert!(preview.recv_timeout(Duration::from_secs(20)).is_err(), "nothing more is drawn for it");
    }

    #[test]
    fn everyone_is_told_when_the_camera_ends() {
        let feed = Feed::unfed();
        let look = Arc::new(Mutex::new(Look::default()));
        let (_early, sees) = watch(&feed, &look);
        feed.0.end("unplugged".into());
        assert_eq!(sees.recv_timeout(Duration::from_secs(20)).unwrap(), Err("unplugged".into()));
        let (_late, sees) = watch(&feed, &look);
        assert_eq!(sees.recv_timeout(Duration::from_secs(20)).unwrap(), Err("unplugged".into()));
    }

    #[test]
    fn a_slow_look_skips_pictures_instead_of_falling_behind() {
        let feed = Feed::unfed();
        let (seen, sees) = mpsc::channel();
        let _watching = Arc::clone(&feed).watch(Look::default, Box::new(move |p| {
            let _ = seen.send(p.unwrap()[0]);
            std::thread::sleep(Duration::from_millis(400));
        }));
        feed.0.arrive(picture(1));
        assert_eq!(sees.recv_timeout(Duration::from_secs(20)), Ok(1));
        for brightness in 2..=9 {
            feed.0.arrive(picture(brightness));
        }
        assert_eq!(sees.recv_timeout(Duration::from_secs(20)), Ok(9), "the newest one");
    }

    /// Fails rather than skips: a skipped test would count as passed.
    fn need_gstreamer() {
        let missing: Vec<&str> = ["videotestsrc", "videoscale", "rawvideoparse", "x264enc", "h264parse"]
            .into_iter()
            .filter(|element| !std::process::Command::new("gst-inspect-1.0").arg(element).output().is_ok_and(|o| o.status.success()))
            .collect();
        assert!(missing.is_empty(), "this test needs gst-inspect-1.0, gst-launch-1.0 and the base, bad and ugly plugins; not found: {missing:?}");
    }

    fn test_camera() -> Arc<Feed> {
        let source = ["videotestsrc", "is-live=true", "pattern=red", "!", "video/x-raw,width=640,height=360,framerate=30/1"];
        Feed::of(source.map(str::to_owned).into(), Arc::default())
    }

    /// Goes on until dropped. Each picture follows from its number alone, however late it is, so
    /// one left out or repeated shows.
    fn test_share() -> CaptureSession {
        let source = ["videotestsrc", "pattern=ball", "!", "video/x-raw,framerate=30/1", "!", "identity", "sleep-time=20000"];
        CaptureSession::share_of(&source, CAMERA)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn effects_change_mid_call_and_leave_a_running_screen_share_alone() {
        need_gstreamer();
        let mut share = test_share();
        let mut shared = vec![share.next_access_unit().await.unwrap()];
        let (changed, mut all_changed) = tokio::sync::oneshot::channel::<()>();
        let sharing = tokio::spawn(async move {
            while all_changed.try_recv().is_err() {
                shared.push(share.next_access_unit().await.unwrap());
            }
            for _ in 0..30 {
                shared.push(share.next_access_unit().await.unwrap());
            }
            shared
        });

        let look = Arc::new(Mutex::new(Look::default()));
        let shown = Arc::clone(&look);
        let mut outgoing = Outgoing::of(test_camera, move || lock(&shown).clone()).unwrap();
        let pid = |outgoing: &Outgoing| lock(&outgoing.watching.feed.0.running).child.as_ref().map(Child::id);
        let mut decoder = Decoder::new().unwrap();
        let mut camera = None;
        // What the others see: the test picture is red, and grey once the look says so.
        for (now, colorful) in [(Look::default(), true), (grey(), false), (Look { background: Background::Studio, ..grey() }, false), (Look::default(), true)] {
            *lock(&look) = now;
            let mut units = 0;
            loop {
                let unit = outgoing.next_access_unit().await.unwrap();
                units += 1;
                let picture = decoder.decode(&unit).unwrap();
                if picture.is_some_and(|p| (p.v()[p.strides().2 * 90 + 160].abs_diff(128) > 60) == colorful) {
                    break;
                }
                assert!(units < 90, "the change never showed");
            }
            assert_eq!(*camera.get_or_insert(pid(&outgoing)), pid(&outgoing), "the camera isn't opened again");
        }
        assert!(camera.flatten().is_some());
        drop(outgoing);
        changed.send(()).unwrap();
        // It ran from before the first change until after the last. One with no camera beside it:
        let mut alone = test_share();
        for (number, unit) in sharing.await.unwrap().iter().enumerate() {
            assert!(alone.next_access_unit().await.unwrap() == *unit, "picture {number} of the share is another");
        }
    }

    #[tokio::test]
    async fn a_camera_that_cant_be_opened_says_so_and_can_be_tried_again() {
        need_gstreamer();
        for _ in 0..2 {
            let mut outgoing = Outgoing::start("/dev/no-such-camera", Look::default).unwrap();
            let why = loop {
                if let Err(why) = outgoing.next_access_unit().await {
                    break why;
                }
            };
            assert!(why.starts_with("the camera stopped"), "{why}");
        }
    }
}
