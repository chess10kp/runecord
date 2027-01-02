//! Recording a voice message: microphone to Ogg Opus, with the waveform Discord shows.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use super::audio::{self, CHANNELS, RATE};
use super::opus::VoiceOpusEncoder;
use crate::i18n::tr;

/// 20 ms of stereo samples.
const FRAME: usize = RATE as usize / 50 * CHANNELS;
/// Decoders drop this many samples while the codec settles.
const PRE_SKIP: u16 = 312;
/// Recording stops growing here; Discord's own limit is 20 minutes.
const MAX_SECONDS: usize = 20 * 60;

/// A finished recording, ready to upload.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceMessage {
    pub ogg: Vec<u8>,
    pub seconds: f64,
    /// Loudness over time, up to 256 bytes.
    pub waveform: Vec<u8>,
}

#[derive(Default)]
struct Shared {
    pcm: Mutex<Vec<f32>>,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
}

/// A microphone recording in progress. Dropping it releases the microphone.
pub struct Recording(Arc<Shared>);

impl Recording {
    /// Opens the default microphone on its own thread; a failure shows in [`Recording::error`].
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let ours = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("runecord-recorder".into())
            .spawn(move || {
                let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<f32>>(64);
                // The stream isn't Send: it lives and ends on this thread.
                let stream = match audio::open_microphone(tx) {
                    Ok(stream) => stream,
                    Err(e) => {
                        *ours.error.lock().unwrap() = Some(e);
                        return;
                    }
                };
                while !ours.stop.load(Ordering::Relaxed) {
                    while let Ok(samples) = rx.try_recv() {
                        let mut pcm = ours.pcm.lock().unwrap();
                        if pcm.len() < MAX_SECONDS * RATE as usize * CHANNELS {
                            pcm.extend_from_slice(&samples);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                drop(stream);
            });
        if let Err(e) = spawned {
            *shared.error.lock().unwrap() = Some(e.to_string());
        }
        Self(shared)
    }

    pub fn error(&self) -> Option<String> {
        self.0.error.lock().unwrap().clone()
    }

    pub fn seconds(&self) -> f64 {
        self.0.pcm.lock().unwrap().len() as f64 / (RATE as usize * CHANNELS) as f64
    }

    /// How loud the last moment was, 0 to 1.
    pub fn level(&self) -> f32 {
        let pcm = self.0.pcm.lock().unwrap();
        let recent = &pcm[pcm.len().saturating_sub(FRAME * 5)..];
        recent.iter().fold(0.0f32, |m, s| m.max(s.abs())).min(1.0)
    }

    /// Stops and returns what was recorded, as interleaved stereo.
    pub fn finish(self) -> Vec<f32> {
        std::mem::take(&mut self.0.pcm.lock().unwrap())
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

pub fn encode(pcm: &[f32]) -> Result<VoiceMessage, String> {
    let mut encoder = VoiceOpusEncoder::new()?;
    let mut packets = Vec::with_capacity(pcm.len() / FRAME + 1);
    for frame in pcm.chunks(FRAME) {
        if frame.len() == FRAME {
            packets.push(encoder.encode(frame)?);
        } else {
            let mut last = frame.to_vec();
            last.resize(FRAME, 0.0);
            packets.push(encoder.encode(&last)?);
        }
    }
    if packets.is_empty() {
        return Err(tr("Nothing was recorded.").into());
    }
    Ok(VoiceMessage {
        ogg: ogg(&packets),
        seconds: pcm.len() as f64 / (RATE as usize * CHANNELS) as f64,
        waveform: waveform(pcm),
    })
}

/// Ten points a second, at most 256, scaled so the loudest is full height.
fn waveform(pcm: &[f32]) -> Vec<u8> {
    let tenths = pcm.len().div_ceil(RATE as usize * CHANNELS / 10);
    let points = tenths.clamp(1, 256);
    let size = pcm.len().div_ceil(points).max(1);
    let loud: Vec<f32> = pcm
        .chunks(size)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    // Silence stays flat instead of being blown up to full height.
    let peak = loud.iter().copied().fold(0.02, f32::max);
    loud.iter().map(|v| (v / peak * 255.0).round() as u8).collect()
}

fn crc(page: &[u8]) -> u32 {
    page.iter().fold(0u32, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b) << 24, |crc, _| {
            if crc & 0x8000_0000 != 0 {
                crc << 1 ^ 0x04c1_1db7
            } else {
                crc << 1
            }
        })
    })
}

fn page(out: &mut Vec<u8>, sequence: u32, kind: u8, granule: u64, packets: &[&[u8]]) {
    let mut lacing = Vec::new();
    for p in packets {
        lacing.extend(std::iter::repeat_n(255u8, p.len() / 255));
        lacing.push((p.len() % 255) as u8);
    }
    let start = out.len();
    out.extend_from_slice(b"OggS\0");
    out.push(kind);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(b"rune");
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(lacing.len() as u8);
    out.extend_from_slice(&lacing);
    packets.iter().for_each(|p| out.extend_from_slice(p));
    let sum = crc(&out[start..]).to_le_bytes();
    out[start + 22..start + 26].copy_from_slice(&sum);
}

/// Wraps 20 ms Opus packets in an Ogg stream (RFC 7845).
fn ogg(packets: &[Vec<u8>]) -> Vec<u8> {
    /// Lacing values in a page are at most 255: packets here take a few each.
    const PER_PAGE: usize = 50;
    let mut head = b"OpusHead\x01".to_vec();
    head.push(CHANNELS as u8);
    head.extend_from_slice(&PRE_SKIP.to_le_bytes());
    head.extend_from_slice(&RATE.to_le_bytes());
    head.extend_from_slice(&[0, 0, 0]);
    let mut tags = b"OpusTags\x08\0\0\0runecord".to_vec();
    tags.extend_from_slice(&[0; 4]);
    let mut out = Vec::new();
    page(&mut out, 0, 2, 0, &[&head]);
    page(&mut out, 1, 0, 0, &[&tags]);
    let samples = (FRAME / CHANNELS) as u64;
    let mut sequence = 2;
    let mut at = 0;
    while at < packets.len() {
        let mut end = at;
        let mut laces = 0;
        while end < packets.len() && end - at < PER_PAGE {
            let more = packets[end].len() / 255 + 1;
            if laces + more > 255 {
                break;
            }
            laces += more;
            end += 1;
        }
        // Encoded packets are under 4000 bytes, so at least one always fits.
        let group: Vec<&[u8]> = packets[at..end].iter().map(Vec::as_slice).collect();
        let last = if end == packets.len() { 4 } else { 0 };
        page(&mut out, sequence, last, end as u64 * samples, &group);
        sequence += 1;
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (kind, granule, sequence, packets' total size) of each page, checking its checksum.
    fn pages(mut b: &[u8]) -> Vec<(u8, u64, u32, usize)> {
        let mut pages = Vec::new();
        while !b.is_empty() {
            assert_eq!(&b[..5], b"OggS\0");
            let count = usize::from(b[26]);
            let size: usize = b[27..27 + count].iter().map(|&n| usize::from(n)).sum();
            let end = 27 + count + size;
            let mut whole = b[..end].to_vec();
            whole[22..26].fill(0);
            assert_eq!(crc(&whole).to_le_bytes(), b[22..26]);
            pages.push((
                b[5],
                u64::from_le_bytes(b[6..14].try_into().unwrap()),
                u32::from_le_bytes(b[18..22].try_into().unwrap()),
                size,
            ));
            b = &b[end..];
        }
        pages
    }

    #[test]
    fn the_checksum_matches_the_ogg_reference() {
        assert_eq!(crc(b"123456789"), 0x89a1_897f);
    }

    #[test]
    fn pages_are_ordered_and_count_samples() {
        let packets: Vec<Vec<u8>> = (0..120).map(|i| vec![i as u8; if i == 3 { 510 } else { 80 }]).collect();
        let found = pages(&ogg(&packets));
        let summary: Vec<_> = found.iter().map(|p| (p.0, p.1, p.2)).collect();
        assert_eq!(summary, [(2, 0, 0), (0, 0, 1), (0, 48_000, 2), (0, 96_000, 3), (4, 115_200, 4)]);
        assert_eq!(found[2].3, 49 * 80 + 510);
    }

    #[test]
    fn a_recording_encodes_with_its_length_and_shape() {
        let second = RATE as usize * CHANNELS;
        let tone = |i: usize| (i as f32 * 0.05).sin();
        let pcm: Vec<f32> = (0..second * 2).map(|i| if i < second { tone(i) * 0.05 } else { tone(i) * 0.5 }).collect();
        let v = encode(&pcm).unwrap();
        assert!((v.seconds - 2.0).abs() < 0.001);
        assert_eq!(v.waveform.len(), 20);
        assert!(v.waveform[2] < 60 && v.waveform[15] > 240);
        assert_eq!(pages(&v.ogg).last().unwrap().0, 4);
        assert!(encode(&[]).is_err());
        assert!(waveform(&vec![0.0; second * 60]).iter().all(|&v| v == 0));
        assert!(waveform(&vec![0.1; second * 600]).len() <= 256);
    }
}
