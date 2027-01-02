//! Received H.264 turned into pictures the interface shows: streams, cameras and our own preview.

use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
};

use openh264::{decoder::Decoder, formats::YUVSource};
use rune::native_surface::{ByteFrame, Format, NativeSurface};

use super::{transport::log, video};

/// Frames that may wait to be decoded. More would only add delay.
const WAITING: usize = 3;

/// What can be shown now: `stream:<key>`, `camera:<user>` or `preview`, and which [`Canvas`] it is.
static SHOWN: LazyLock<Mutex<HashMap<String, (u64, NativeSurface)>>> = LazyLock::new(Default::default);
static WAKE: OnceLock<rune::Waker> = OnceLock::new();

/// Called whenever a picture appears, changes or goes away.
pub fn on_picture(wake: rune::Waker) {
    let _ = WAKE.set(wake);
}

pub fn picture(key: &str) -> Option<NativeSurface> {
    SHOWN.lock().ok()?.get(key).map(|(_, surface)| surface.clone())
}

fn wake() {
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

fn nv12(picture: &impl YUVSource) -> ByteFrame {
    let (width, height) = picture.dimensions();
    let (y_stride, u_stride, v_stride) = picture.strides();
    let mut y = Vec::with_capacity(width * height);
    for row in picture.y().chunks(y_stride).take(height) {
        y.extend_from_slice(&row[..width]);
    }
    let mut uv = Vec::with_capacity(width * height / 2);
    for (u, v) in picture.u().chunks(u_stride).zip(picture.v().chunks(v_stride)).take(height / 2) {
        for (u, v) in u.iter().zip(v).take(width / 2) {
            uv.extend([*u, *v]);
        }
    }
    ByteFrame::new(width as u32, height as u32, Format::Nv12Video, Default::default(), [y, uv])
}

/// Pictures shown under a key until dropped.
pub(super) struct Canvas {
    key: String,
    id: u64,
    surface: NativeSurface,
    count: u64,
}

impl Canvas {
    pub(super) fn new(key: String) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self { key, id: NEXT.fetch_add(1, Ordering::Relaxed), surface: NativeSurface::new(), count: 0 }
    }

    pub(super) fn show(&mut self, picture: &impl YUVSource) {
        self.count += 1;
        if let Err(error) = self.surface.push_bytes(nv12(picture), self.count) {
            log(format_args!("could not show a picture: {error}"));
        }
        if self.count == 1
            && let Ok(mut shown) = SHOWN.lock()
        {
            shown.insert(self.key.clone(), (self.id, self.surface.clone()));
        }
        wake();
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // A newer one may have taken the key already.
        if let Ok(mut shown) = SHOWN.lock()
            && shown.get(&self.key).is_some_and(|(id, _)| *id == self.id)
        {
            shown.remove(&self.key);
        }
        wake();
    }
}

/// Decodes on its own thread and shows the result under a key until dropped.
pub(crate) struct Screen {
    frames: SyncSender<Vec<u8>>,
    broken: Arc<AtomicBool>,
}

impl Screen {
    pub(crate) fn new(key: String) -> Self {
        let (frames, waiting) = sync_channel::<Vec<u8>>(WAITING);
        let broken = Arc::new(AtomicBool::new(false));
        let failed = Arc::clone(&broken);
        std::thread::spawn(move || {
            let mut decoder = match Decoder::new() {
                Ok(decoder) => decoder,
                Err(error) => return log(format_args!("no H.264 decoder: {error}")),
            };
            let mut canvas = Canvas::new(key);
            for frame in waiting {
                match decoder.decode(&frame) {
                    Ok(Some(picture)) => canvas.show(&picture),
                    Ok(None) => {}
                    Err(_) => failed.store(true, Ordering::Relaxed),
                }
            }
        });
        Self { frames, broken }
    }

    /// Whether the frame was taken; when not, those after it can't be decoded either.
    pub(crate) fn push(&self, frame: Vec<u8>) -> bool {
        self.frames.try_send(frame).is_ok() && !self.broken.swap(false, Ordering::Relaxed)
    }
}

/// The parts of an RTP header that put frames together.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Part {
    pub sequence: u16,
    pub timestamp: u32,
    pub last: bool,
}

impl Part {
    /// `None` for anything but RTP.
    pub(crate) fn of(packet: &[u8]) -> Option<Self> {
        if packet.len() < 12 || packet[0] >> 6 != 2 || (192..=223).contains(&packet[1]) {
            return None;
        }
        Some(Self {
            sequence: u16::from_be_bytes([packet[2], packet[3]]),
            timestamp: u32::from_be_bytes(packet[4..8].try_into().ok()?),
            last: packet[1] & 0x80 != 0,
        })
    }
}

/// One sender's video.
pub(crate) struct Receiver {
    screen: Screen,
    frame: Vec<u8>,
    timestamp: Option<u32>,
    next: Option<u16>,
    /// Part of the frame being put together is missing.
    torn: bool,
    /// Nothing can be shown until a whole picture comes, which has to be asked for.
    pub need_keyframe: bool,
}

impl Receiver {
    pub(crate) fn new(key: String) -> Self {
        Self { screen: Screen::new(key), frame: Vec::new(), timestamp: None, next: None, torn: false, need_keyframe: true }
    }

    /// Takes a packet's payload; `open` undoes end-to-end encryption of a whole frame.
    pub(crate) fn packet(&mut self, part: Part, payload: &[u8], open: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>) {
        if self.timestamp != Some(part.timestamp) {
            self.frame.clear();
            self.timestamp = Some(part.timestamp);
            self.torn = false;
        }
        if self.next.replace(part.sequence.wrapping_add(1)).is_some_and(|expected| expected != part.sequence) {
            self.torn = true;
            self.need_keyframe = true;
        }
        video::append_h264_payload(&mut self.frame, payload);
        if !part.last || self.frame.is_empty() || self.torn {
            return;
        }
        let clear = open(&self.frame);
        self.frame.clear();
        let Ok(clear) = clear else {
            self.need_keyframe = true;
            return;
        };
        let whole = video::annex_b_nals(&clear).iter().any(|nal| nal[0] & 0x1f == 5);
        // Pictures that build on a lost one would only smear.
        if self.need_keyframe && !whole {
            return;
        }
        self.need_keyframe = !self.screen.push(clear);
    }
}

/// RTCP compound asking a sender for a whole picture: empty receiver report, CNAME, then PLI.
pub(crate) fn keyframe_request(own_ssrc: u32, video_ssrc: u32) -> Vec<u8> {
    let own = own_ssrc.to_be_bytes();
    [&[0x80, 201, 0, 1][..], &own, &[0x81, 202, 0, 4], &own, b"\x01\x08runecord\0\0", &[0x81, 206, 0, 2], &own, &video_ssrc.to_be_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::{encoder::Encoder, formats::YUVBuffer};

    /// Three frames of a grey that gets brighter.
    fn clip(width: usize, height: usize) -> Vec<Vec<u8>> {
        let mut encoder = Encoder::new().unwrap();
        (0..3).map(|i| {
            let mut yuv = vec![128u8; width * height * 3 / 2];
            yuv[..width * height].fill(60 + 40 * i);
            encoder.encode(&YUVBuffer::from_vec(yuv, width, height)).unwrap().to_vec()
        }).collect()
    }

    fn wait_for(mut done: impl FnMut() -> bool) -> bool {
        (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            done()
        })
    }

    #[test]
    fn frames_arrive_in_pieces_and_are_shown_until_the_sender_stops() {
        let mut receiver = Receiver::new("test-whole".into());
        let mut sequence = 65_534u16;
        for (i, frame) in clip(320, 180).iter().enumerate() {
            let parts = video::packetize_h264(frame, 200).unwrap();
            let n = parts.len();
            assert!(i > 0 || n > 1);
            for (at, payload) in parts.iter().enumerate() {
                receiver.packet(Part { sequence, timestamp: i as u32 * 3_000, last: at + 1 == n }, payload, |f| Ok(f.to_vec()));
                sequence = sequence.wrapping_add(1);
            }
            assert!(!receiver.need_keyframe);
        }
        assert!(wait_for(|| picture("test-whole").is_some()));
        drop(receiver);
        assert!(wait_for(|| picture("test-whole").is_none()));
    }

    #[test]
    fn a_lost_packet_asks_for_a_whole_picture_and_waits_for_it() {
        let mut receiver = Receiver::new("test-lost".into());
        let clip = clip(320, 180);
        let mut sequence = 0u16;
        let mut send = |receiver: &mut Receiver, frame: &[u8], stamp: u32, lose: Option<usize>| {
            let parts = video::packetize_h264(frame, 200).unwrap();
            for (at, payload) in parts.iter().enumerate() {
                if Some(at) != lose {
                    receiver.packet(Part { sequence, timestamp: stamp, last: at + 1 == parts.len() }, payload, |f| Ok(f.to_vec()));
                }
                sequence = sequence.wrapping_add(1);
            }
        };
        send(&mut receiver, &clip[0], 0, Some(1));
        assert!(receiver.need_keyframe);
        send(&mut receiver, &clip[1], 3_000, None);
        assert!(receiver.need_keyframe, "it builds on the lost one");
        send(&mut receiver, &clip[0], 6_000, None);
        assert!(!receiver.need_keyframe);
        receiver.packet(Part { sequence, timestamp: 9_000, last: true }, &[0x65, 1], |_| Err("locked".into()));
        assert!(receiver.need_keyframe, "what can't be decrypted is asked for again");
    }

    #[test]
    fn pictures_keep_their_size_and_colors() {
        let mut decoder = Decoder::new().unwrap();
        let frame = nv12(&decoder.decode(&clip(322, 182)[0]).unwrap().unwrap());
        assert_eq!((frame.width, frame.height), (322, 182));
        assert_eq!((frame.planes[0].len(), frame.planes[1].len()), (322 * 182, 322 * 182 / 2));
        assert!(frame.planes[0].iter().all(|y| y.abs_diff(60) < 8) && frame.planes[1].iter().all(|c| c.abs_diff(128) < 8));
    }

    #[test]
    fn a_full_decoder_drops_frames_instead_of_falling_behind() {
        let screen = Screen::new("test-full".into());
        let frame = clip(1280, 720).remove(0);
        let taken = (0..50).filter(|_| screen.push(frame.clone())).count();
        assert!(taken < 50, "a decoder can't take 50 frames at once");
    }

    #[test]
    fn keyframe_request_is_a_well_formed_rtcp_compound() {
        let packet = keyframe_request(0x0102_0304, 0x0a0b_0c0d);
        let (mut at, mut kinds) = (0, Vec::new());
        while at < packet.len() {
            assert_eq!(packet[at] >> 6, 2);
            kinds.push(packet[at + 1]);
            at += (usize::from(u16::from_be_bytes([packet[at + 2], packet[at + 3]])) + 1) * 4;
        }
        assert_eq!((at, kinds), (packet.len(), vec![201, 202, 206]));
        assert_eq!(packet[packet.len() - 4..], 0x0a0b_0c0du32.to_be_bytes());
    }
}
