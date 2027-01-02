//! Screen capture through the ScreenCast portal or X11, encoded to H.264 by the same process, and
//! the GStreamer pipelines that `camera` reads raw pictures from and has them encoded by.
use std::{
    os::fd::AsRawFd,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{io::AsyncReadExt, time::{Duration, timeout}};
use ashpd::desktop::{PersistMode, Session, screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType}};
use tokio::process::{Child, ChildStdout, Command};
use crate::i18n::tr;

/// How a video is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    pub height: u32,
    pub fps: u32,
}

pub(super) const CAMERA: Quality = Quality { height: 720, fps: 30 };

impl Quality {
    pub const fn width(self) -> u32 {
        self.height * 16 / 9
    }

    /// Kilobits per second that look decent for screen content.
    pub fn kbps(self) -> u32 {
        let base = match self.height {
            0..=720 => 2_500,
            721..=1080 => 4_500,
            1081..=1440 => 7_000,
            _ => 12_000,
        };
        if self.fps > 30 { base * 3 / 2 } else if self.fps < 30 { base * 2 / 3 } else { base }
    }
}

/// Whether an account (Nitro kind) may share at this quality in a server with this boost level.
pub fn may_share(quality: Quality, premium_type: u8, premium_tier: u8) -> bool {
    let (height, fps) = match (premium_type, premium_tier) {
        (2, _) => (2160, 60),
        (1, _) | (_, 2..) => (1080, 60),
        (_, 1) => (720, 60),
        _ => (720, 30),
    };
    quality.height <= height && quality.fps <= fps
}

/// GStreamer elements that turn `source` into I420 at a size and rate.
fn scaled(source: &[String], quality: Quality) -> Vec<String> {
    let mut out = source.to_vec();
    let rate = format!("video/x-raw,framerate={}/1", quality.fps);
    let size = format!("video/x-raw,format=I420,width={},height={},pixel-aspect-ratio=1/1", quality.width(), quality.height);
    // videorate not in drop-only mode, which demands a fixed input rate.
    add(&mut out, &["!", "queue", "!", "videorate", "!", &rate, "!", "videoconvert", "!", "videoscale", "add-borders=true", "!", &size, "!"]);
    out
}

fn add(out: &mut Vec<String>, words: &[&str]) {
    out.extend(words.iter().map(|w| (*w).to_owned()));
}

/// Encodes what comes to H.264 on stdout.
fn encoded(out: &mut Vec<String>, quality: Quality) {
    let (bitrate, interval) = (format!("bitrate={}", quality.kbps()), format!("key-int-max={}", quality.fps * 2));
    add(out, &["x264enc", "tune=zerolatency", "speed-preset=ultrafast", &bitrate, &interval, "aud=true", "byte-stream=true"]);
    add(out, &["!", "h264parse", "config-interval=-1", "!", "video/x-h264,stream-format=byte-stream,alignment=au", "!", "fdsink", "fd=1", "sync=false"]);
}

/// Encodes `source` to H.264 on stdout, and a small picture now and then.
fn pipeline(source: &[String], quality: Quality, preview: Option<&Path>) -> Vec<String> {
    let mut out = scaled(source, quality);
    add(&mut out, &["tee", "name=t", "t.", "!", "queue", "!"]);
    encoded(&mut out, quality);
    if let Some(file) = preview {
        add(&mut out, &["t.", "!", "queue", "leaky=downstream", "max-size-buffers=1", "!", "videorate", "!", "video/x-raw,framerate=1/60"]);
        add(&mut out, &["!", "videoscale", "add-borders=true", "!", "video/x-raw,width=640,height=360,pixel-aspect-ratio=1/1", "!", "videoconvert"]);
        add(&mut out, &["!", "jpegenc", "quality=80", "!", "multifilesink", &format!("location={}", file.display())]);
    }
    out
}

/// Writes the pictures of `source` to stdout as they are, one after another.
pub(super) fn raw_pictures(source: &[String], quality: Quality) -> std::process::Command {
    let mut out = scaled(source, quality);
    add(&mut out, &["fdsink", "fd=1", "sync=false"]);
    gst(&out)
}

/// Encodes such pictures from stdin.
fn from_pictures(quality: Quality) -> Vec<String> {
    let (width, height) = (quality.width(), quality.height);
    let (block, rate) = (format!("blocksize={}", width * height * 3 / 2), format!("framerate={}/1", quality.fps));
    let mut out = Vec::new();
    add(&mut out, &["fdsrc", "fd=0", &block, "!", "rawvideoparse", "format=i420", &format!("width={width}"), &format!("height={height}"), &rate]);
    add(&mut out, &["!", "queue", "max-size-buffers=1", "!"]);
    encoded(&mut out, quality);
    out
}

fn gst(pipeline: &[String]) -> std::process::Command {
    let mut command = std::process::Command::new("gst-launch-1.0");
    command.arg("-q").args(pipeline).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    command
}

pub(super) fn not_started(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        tr("GStreamer is needed for this: install gst-launch-1.0 with the good and ugly plugins").to_owned()
    } else {
        format!("start GStreamer: {e}")
    }
}

fn launch(pipeline: &[String]) -> Result<Child, String> {
    Command::from(gst(pipeline)).kill_on_drop(true).spawn().map_err(not_started)
}

const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct CaptureSession {
    child: Child,
    stdout: ChildStdout,
    portal: Option<Session<Screencast>>,
    buffered: Vec<u8>,
    preview_file: PathBuf,
}

impl CaptureSession {
    pub(crate) async fn start(quality: Quality) -> Result<Self, String> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            Self::start_portal(quality).await
        } else if std::env::var_os("DISPLAY").is_some() {
            Self::start_x11(quality)
        } else {
            Err(tr("screen sharing requires a Wayland portal or X11 display").into())
        }
    }

    /// Encodes the raw pictures of `quality`'s size that are written to the file.
    pub(super) fn encoder(quality: Quality) -> Result<(Self, std::fs::File), String> {
        let mut command = gst(&from_pictures(quality));
        command.stdin(Stdio::piped());
        let mut child = Command::from(command).kill_on_drop(true).spawn().map_err(not_started)?;
        let input = child.stdin.take().ok_or("encoder stdin unavailable")?;
        let input = input.into_owned_fd().map_err(|e| format!("open the encoder's input: {e}"))?;
        Ok((Self::reading(child, None, PathBuf::new())?, input.into()))
    }

    /// What a screen share does, with another picture than the screen. With several threads x264
    /// spends its bits by which of them is ahead, so no two runs are alike; with one they are.
    #[cfg(test)]
    pub(super) fn share_of(source: &[&str], quality: Quality) -> Self {
        let source: Vec<String> = source.iter().map(|w| (*w).to_owned()).collect();
        let mut words = pipeline(&source, quality, None);
        let encoder = words.iter().position(|w| w == "x264enc").unwrap();
        words.insert(encoder + 1, "threads=1".into());
        Self::reading(launch(&words).unwrap(), None, PathBuf::new()).unwrap()
    }

    fn reading(mut child: Child, portal: Option<Session<Screencast>>, preview_file: PathBuf) -> Result<Self, String> {
        let stdout = child.stdout.take().ok_or("capture pipeline stdout unavailable")?;
        Ok(Self { child, stdout, portal, buffered: Vec::new(), preview_file })
    }

    async fn start_portal(quality: Quality) -> Result<Self, String> {
        let proxy = Screencast::new().await.map_err(|e| format!("connect to screen-cast portal: {e}"))?;
        let portal = proxy.create_session(Default::default()).await.map_err(|e| format!("create screen-cast session: {e}"))?;
        let selected = timeout(Duration::from_secs(120), proxy.select_sources(&portal, SelectSourcesOptions::default()
            .set_cursor_mode(CursorMode::EMBEDDED)
            .set_sources(SourceType::MONITOR | SourceType::WINDOW)
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot))).await
            .map_err(|_| "timed out waiting for the screen-cast source picker")?
            .map_err(|e| format!("request screen-cast source: {e}"))?
            .response().map_err(|e| format!("select screen-cast source: {e}"))?;
        let _ = selected;
        let response = timeout(Duration::from_secs(120), proxy.start(&portal, None, Default::default())).await
            .map_err(|_| "timed out waiting for screen-cast portal confirmation")?
            .map_err(|e| format!("start screen-cast portal: {e}"))?
            .response().map_err(|e| format!("screen-cast source selection failed: {e}"))?;
        let stream = response.streams().first().cloned().ok_or("screen-cast portal returned no streams")?;
        let remote = proxy.open_pipe_wire_remote(&portal, Default::default()).await
            .map_err(|e| format!("open PipeWire portal remote: {e}"))?;
        let fd = remote.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
            let _ = portal.close().await;
            return Err("make PipeWire portal descriptor inheritable".into());
        }
        let preview_file = create_preview_file()?;
        // wlroots only produces frames on damage: resend the last buffer.
        let source = ["pipewiresrc".into(), format!("fd={fd}"), format!("path={}", stream.pipe_wire_node_id()), "do-timestamp=true".into(), "keepalive-time=33".into()];
        let child = launch(&pipeline(&source, quality, Some(&preview_file)));
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags); }
        drop(remote);
        match child {
            Ok(child) => Self::reading(child, Some(portal), preview_file),
            Err(e) => {
                let _ = std::fs::remove_file(&preview_file);
                let _ = portal.close().await;
                Err(e)
            }
        }
    }

    fn start_x11(quality: Quality) -> Result<Self, String> {
        let display = std::env::var("DISPLAY").map_err(|e| format!("read X11 DISPLAY: {e}"))?;
        let preview_file = create_preview_file()?;
        let source = ["ximagesrc".into(), format!("display-name={display}"), "use-damage=false".into(), "show-pointer=true".into()];
        let child = launch(&pipeline(&source, quality, Some(&preview_file))).inspect_err(|_| _ = std::fs::remove_file(&preview_file))?;
        Self::reading(child, None, preview_file)
    }

    pub(crate) async fn next_access_unit(&mut self) -> Result<Vec<u8>, String> {
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let boundaries = aud_boundaries(&self.buffered);
            if boundaries.len() >= 2 {
                let split = boundaries[1];
                let frame = self.buffered[..split].to_vec();
                self.buffered.drain(..split);
                return Ok(frame);
            }
            if let Some(&first) = boundaries.first() {
                if first > 0 { self.buffered.drain(..first); }
            }
            if self.buffered.len() > MAX_FRAME_BYTES {
                return Err("H.264 capture access unit exceeded size limit".into());
            }
            let count = self.stdout.read(&mut chunk).await.map_err(|e| format!("read H.264 capture: {e}"))?;
            if count == 0 {
                let status = self.child.try_wait().map_err(|e| e.to_string())?;
                return Err(format!("the capture ended ({})", status.map_or_else(|| "no picture".to_owned(), |s| s.to_string())));
            }
            self.buffered.extend_from_slice(&chunk[..count]);
        }
    }
    pub(crate) fn preview_file(&self) -> PathBuf {
        self.preview_file.clone()
    }
}
impl CaptureSession {
    fn stop(&mut self) {
        let _ = self.child.start_kill();
        if let Some(session) = self.portal.take() {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move { let _ = session.close().await; });
            }
        }
        let _ = std::fs::remove_file(&self.preview_file);
    }
}
impl Drop for CaptureSession {
    fn drop(&mut self) { self.stop(); }
}

fn create_preview_file() -> Result<PathBuf, String> {
    let directory = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = directory.join(format!("runecord-preview-{}.jpg", uuid::Uuid::new_v4()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("create private screen preview file: {e}"))?;
    Ok(path)
}

fn aud_boundaries(bytes: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 < bytes.len() {
        let prefix = if bytes[i..].starts_with(&[0, 0, 0, 1]) { 4 } else if bytes[i..].starts_with(&[0, 0, 1]) { 3 } else { i += 1; continue };
        if bytes[i + prefix] & 0x1f == 9 { out.push(i); }
        i += prefix + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aud_parser_splits_access_units_across_annex_b_markers() {
        let data = [0,0,0,1,9,0xf0,0,0,1,0x65,1,2,0,0,0,1,9,0xf0,0,0,1,0x41,3];
        assert_eq!(aud_boundaries(&data), [0, 12]);
    }
    #[test]
    fn quality_follows_nitro_and_boosts() {
        let q = |height, fps| Quality { height, fps };
        let best = |premium: u8, tier: u8| [q(2160, 60), q(1440, 30), q(1080, 60), q(720, 60), q(720, 30)].into_iter().find(|q| may_share(*q, premium, tier)).unwrap();
        assert_eq!(best(0, 0), q(720, 30));
        assert_eq!(best(3, 0), q(720, 30), "Nitro Basic");
        assert_eq!(best(0, 1), q(720, 60));
        assert_eq!(best(0, 3), q(1080, 60));
        assert_eq!(best(1, 0), q(1080, 60));
        assert_eq!(best(2, 0), q(2160, 60));
        assert!(q(1080, 60).kbps() > q(1080, 30).kbps() && q(1080, 30).kbps() > q(720, 30).kbps());
    }

    #[test]
    fn a_pipeline_asks_for_the_chosen_quality() {
        let words = pipeline(&["src".into()], Quality { height: 1080, fps: 60 }, None).join(" ");
        assert!(words.contains("width=1920,height=1080") && words.contains("framerate=60/1") && words.contains("key-int-max=120"));
        assert!(!words.contains("jpegenc"));
        assert!(pipeline(&["src".into()], CAMERA, Some(Path::new("/x.jpg"))).join(" ").ends_with("location=/x.jpg"));
    }

    #[test]
    fn a_screen_share_is_encoded_where_it_is_captured() {
        let words = pipeline(&["src".into()], CAMERA, None);
        let at = |word: &str| words.iter().enumerate().filter(|(_, w)| *w == word).map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!((at("x264enc").len(), at("fdsink").len(), at("fdsrc").len()), (1, 1, 0), "its pictures never come to us raw");
        assert!(at("x264enc") < at("fdsink"));
    }

    #[tokio::test]
    async fn stop_kills_capture_process() {
        let mut child = Command::new("sleep").arg("60").stdout(Stdio::piped()).spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut capture = CaptureSession { child, stdout, portal: None, buffered: Vec::new(), preview_file: PathBuf::new() };
        capture.stop();
        let status = capture.child.wait().await.unwrap();
        assert!(!status.success());
    }
    #[tokio::test]
    async fn gstreamer_converts_and_encodes_a_deterministic_h264_test_source() {
        for element in ["videotestsrc", "videoconvert", "x264enc", "h264parse"] {
            if !Command::new("gst-inspect-1.0").arg(element).output().await.is_ok_and(|output| output.status.success()) { return; }
        }
        if !Command::new("gst-launch-1.0").arg("--version").output().await.is_ok_and(|output| output.status.success()) { return; }
        let mut child = Command::new("gst-launch-1.0")
            .args(["-q", "videotestsrc", "num-buffers=4", "pattern=solid-color", "!", "video/x-raw,width=64,height=64,framerate=30/1", "!", "videoconvert", "!", "video/x-raw,format=I420", "!", "x264enc", "tune=zerolatency", "speed-preset=ultrafast", "key-int-max=60", "aud=true", "byte-stream=true", "!", "h264parse", "config-interval=-1", "!", "video/x-h264,stream-format=byte-stream,alignment=au", "!", "fdsink", "fd=1", "sync=false"])
            .stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut capture = CaptureSession { child, stdout, portal: None, buffered: Vec::new(), preview_file: PathBuf::new() };
        let first = capture.next_access_unit().await.unwrap();
        let second = capture.next_access_unit().await.unwrap();
        assert!(!first.is_empty() && !second.is_empty());
        assert!(!crate::worker::voice::video::packetize_h264(&first, 1100).unwrap().is_empty());
    }

    /// `RUNECORD_OWN_X11=1 xvfb-run -a -s '-screen 0 1280x720x24 -noreset' cargo test an_x11_screen -- --ignored`
    #[tokio::test]
    #[ignore = "needs an X server of its own, xsetroot and GStreamer"]
    async fn an_x11_screen_is_shared_as_it_looks() {
        use openh264::formats::YUVSource;
        assert!(std::env::var_os("RUNECORD_OWN_X11").is_some(), "this paints over the background: run it on a server of its own");
        async fn paint(colour: [u8; 3]) {
            let [r, g, b] = colour;
            assert!(Command::new("xsetroot").args(["-solid", &format!("#{r:02x}{g:02x}{b:02x}")]).status().await.unwrap().success());
        }
        let shared = async {
            let [blue, red] = [[0x20, 0x40, 0xc0], [0xc0, 0x30, 0x20]];
            paint(blue).await;
            let mut capture = CaptureSession::start_x11(Quality { height: 720, fps: 30 }).unwrap();
            let mut decoder = openh264::decoder::Decoder::new().unwrap();
            let mut rgb = vec![0; 1280 * 720 * 3];
            // How many pictures in a row show the first colour, and then the second.
            let mut seen = [0, 0];
            while seen[1] < 30 {
                let unit = capture.next_access_unit().await.unwrap();
                let Some(picture) = decoder.decode(&unit).unwrap() else { continue };
                assert_eq!(picture.dimensions(), (1280, 720));
                picture.write_rgb8(&mut rgb);
                // Away from the pointer, which waits in the middle.
                let at = (100 * 1280 + 100) * 3;
                // Loosely: the decoder's helper reads 720p colours by the older standard.
                let shows = |colour: [u8; 3]| rgb[at..at + 3].iter().zip(colour).all(|(a, b)| a.abs_diff(b) <= 24);
                if seen[1] == 0 && shows(blue) {
                    seen[0] += 1;
                    if seen[0] == 30 {
                        paint(red).await;
                    }
                } else {
                    assert!(seen[0] >= 30 && shows(red), "{:?} after {seen:?}", &rgb[at..at + 3]);
                    seen[1] += 1;
                }
            }
            capture
        };
        let capture = timeout(Duration::from_secs(60), shared).await.expect("pictures keep coming and follow the screen");
        let file = capture.preview_file();
        assert!(std::fs::read(&file).unwrap().starts_with(&[0xff, 0xd8]), "a small picture for the others");
        drop(capture);
        assert!(!file.exists());
    }
}
