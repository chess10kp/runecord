//! Linux screen capture via the XDG ScreenCast portal/PipeWire or X11.
use std::{
    os::fd::AsRawFd,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::Stdio,
};
use tokio::{io::AsyncReadExt, time::{Duration, timeout}};
use ashpd::desktop::{PersistMode, Session, screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType}};
use tokio::process::{Child, ChildStdout, Command};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 30;
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct CaptureSession {
    child: Child,
    stdout: ChildStdout,
    portal: Option<Session<Screencast>>,
    buffered: Vec<u8>,
    preview_file: PathBuf,
}

impl CaptureSession {
    pub(crate) async fn start() -> Result<Self, String> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            Self::start_portal().await
        } else if std::env::var_os("DISPLAY").is_some() {
            Self::start_x11()
        } else {
            Err("screen sharing requires a Wayland portal or X11 display".into())
        }
    }

    async fn start_portal() -> Result<Self, String> {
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
        let preview_sink = format!("location={}", preview_file.display());
        let child = Command::new("gst-launch-1.0")
            // wlroots offers a variable frame rate and only produces frames on damage: resend the
            // last buffer, and let videorate (not drop-only, which demands a fixed input) pace it.
            .args(["-q", "pipewiresrc", &format!("fd={fd}"), &format!("path={}", stream.pipe_wire_node_id()), "do-timestamp=true", "keepalive-time=33", "!", "video/x-raw", "!", "queue", "!", "videorate", "!", &format!("video/x-raw,framerate={FPS}/1"), "!", "videoconvert", "!", "videoscale", "!", &format!("video/x-raw,format=I420,width={WIDTH},height={HEIGHT}"), "!", "tee", "name=t", "t.", "!", "queue", "!", "x264enc", "tune=zerolatency", "speed-preset=ultrafast", "bitrate=1800", "key-int-max=60", "aud=true", "byte-stream=true", "!", "h264parse", "config-interval=-1", "!", "video/x-h264,stream-format=byte-stream,alignment=au", "!", "fdsink", "fd=1", "sync=false", "t.", "!", "queue", "leaky=downstream", "max-size-buffers=1", "!", "videorate", "!", "video/x-raw,framerate=1/60", "!", "videoscale", "add-borders=true", "!", "video/x-raw,width=640,height=360,pixel-aspect-ratio=1/1", "!", "videoconvert", "!", "jpegenc", "quality=80", "!", "multifilesink", &preview_sink])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true).spawn();
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags); }
        drop(remote);
        let mut child = match child {
            Ok(child) => child,
            Err(e) => {
                let _ = std::fs::remove_file(&preview_file);
                let _ = portal.close().await;
                return Err(format!("start PipeWire H.264 pipeline: {e}"));
            }
        };
        let stdout = child.stdout.take().ok_or("PipeWire pipeline stdout unavailable")?;
        Ok(Self { child, stdout, portal: Some(portal), buffered: Vec::new(), preview_file })
    }

    fn start_x11() -> Result<Self, String> {
        let display = std::env::var("DISPLAY").map_err(|e| format!("read X11 DISPLAY: {e}"))?;
        let preview_file = create_preview_file()?;
        let preview_sink = format!("location={}", preview_file.display());
        let mut child = Command::new("gst-launch-1.0")
            .args(["-q", "ximagesrc", &format!("display-name={display}"), "use-damage=false", "show-pointer=true", "!", "queue", "!", "videoconvert", "!", "videoscale", "!", &format!("video/x-raw,format=I420,width={WIDTH},height={HEIGHT},framerate={FPS}/1"), "!", "tee", "name=t", "t.", "!", "queue", "!", "x264enc", "tune=zerolatency", "speed-preset=ultrafast", "bitrate=1800", "key-int-max=60", "aud=true", "byte-stream=true", "!", "h264parse", "config-interval=-1", "!", "video/x-h264,stream-format=byte-stream,alignment=au", "!", "fdsink", "fd=1", "sync=false", "t.", "!", "queue", "leaky=downstream", "max-size-buffers=1", "!", "videorate", "!", "video/x-raw,framerate=1/60", "!", "videoscale", "add-borders=true", "!", "video/x-raw,width=640,height=360,pixel-aspect-ratio=1/1", "!", "videoconvert", "!", "jpegenc", "quality=80", "!", "multifilesink", &preview_sink])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn()
            .map_err(|e| {
                let _ = std::fs::remove_file(&preview_file);
                format!("start X11 H.264 pipeline (install GStreamer ximagesrc/x264enc): {e}")
            })?;
        let stdout = child.stdout.take().ok_or("X11 pipeline stdout unavailable")?;
        Ok(Self { child, stdout, portal: None, buffered: Vec::new(), preview_file })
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
                return Err(format!("screen capture pipeline ended before another frame ({status:?})"));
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
}
