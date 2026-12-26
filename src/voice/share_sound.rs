//! The sound of other programs, for sharing: recorded from each one through PipeWire, so that the
//! call itself, which this program plays, is never sent back.

use std::{
    collections::{HashMap, VecDeque},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::mpsc,
};

use super::{audio::{CHANNELS, SILENCE, SILENT_FRAMES}, opus::VoiceOpusEncoder, transport::log};

/// Samples of both channels in 20 ms.
const FRAME: usize = 960 * CHANNELS;
/// Without these a program that is gone would be replaced by the default microphone.
const ONLY_THIS: &str = "{ node.dont-fallback=true node.dont-reconnect=true node.dont-move=true }";

/// Serial numbers of what other programs are playing.
fn playing(dump: &Value, own_pid: u32) -> Vec<u64> {
    let objects = dump.as_array().map_or(&[][..], Vec::as_slice);
    let props = |o: &Value| o["info"]["props"].clone();
    let pid = |v: &Value| v["application.process.id"].as_u64().or_else(|| v["application.process.id"].as_str()?.parse().ok());
    let clients: HashMap<u64, u64> = objects.iter().filter(|o| o["type"] == "PipeWire:Interface:Client").filter_map(|o| Some((o["id"].as_u64()?, pid(&props(o))?))).collect();
    objects.iter().filter(|o| o["type"] == "PipeWire:Interface:Node").map(props).filter(|p| p["media.class"] == "Stream/Output/Audio").filter_map(|p| {
        let owner = pid(&p).or_else(|| clients.get(&p["client.id"].as_u64()?).copied());
        // Who can't be told apart from us isn't recorded.
        (owner? != u64::from(own_pid)).then(|| p["object.serial"].as_u64())?
    }).collect()
}

type Queue = Arc<Mutex<VecDeque<f32>>>;

/// Records one program into `queue` until dropped.
fn record(serial: u64, queue: Queue) -> std::io::Result<Child> {
    let mut child = Command::new("pw-record")
        .args(["--target", &serial.to_string(), "-P", ONLY_THIS, "--raw", "--format", "f32", "--rate", "48000", "--channels", "2", "--latency", "20ms", "-"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn()?;
    let mut out = child.stdout.take().expect("piped");
    tokio::spawn(async move {
        let mut bytes = [0u8; FRAME * 4];
        while out.read_exact(&mut bytes).await.is_ok() {
            let Ok(mut queue) = queue.lock() else { return };
            queue.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            // Late sound is dropped rather than heard later and later.
            if queue.len() > FRAME * 10 {
                let extra = queue.len() - FRAME * 3;
                queue.drain(..extra);
            }
        }
    });
    Ok(child)
}

fn mix<'a>(queues: impl Iterator<Item = &'a Queue>) -> Option<Vec<f32>> {
    let mut sum: Option<Vec<f32>> = None;
    for queue in queues {
        let Ok(mut queue) = queue.lock() else { continue };
        if queue.len() < FRAME {
            continue;
        }
        let sum = sum.get_or_insert_with(|| vec![0.0; FRAME]);
        for (s, q) in sum.iter_mut().zip(queue.drain(..FRAME)) {
            *s = (*s + q).clamp(-1.0, 1.0);
        }
    }
    sum.filter(|s| s.iter().any(|s| *s != 0.0))
}

/// Sends encoded sound to `out` every 20 ms while any program is audible.
pub(crate) async fn run(out: mpsc::Sender<Vec<u8>>) -> Result<(), String> {
    let mut encoder = VoiceOpusEncoder::new()?;
    let mut programs: HashMap<u64, (Child, Queue)> = HashMap::new();
    let mut look = tokio::time::interval(Duration::from_secs(2));
    let mut frame = tokio::time::interval(Duration::from_millis(20));
    let mut trailing = 0;
    loop {
        tokio::select! {
            _ = look.tick() => {
                let dump = Command::new("pw-dump").stdin(Stdio::null()).kill_on_drop(true).output().await
                    .map_err(|e| format!("sharing sound needs PipeWire's pw-dump and pw-record: {e}"))?;
                let dump: Value = serde_json::from_slice(&dump.stdout).map_err(|e| format!("could not list programs playing sound: {e}"))?;
                let now = playing(&dump, std::process::id());
                programs.retain(|serial, _| now.contains(serial));
                for serial in now {
                    if let std::collections::hash_map::Entry::Vacant(entry) = programs.entry(serial) {
                        let queue = Queue::default();
                        let child = record(serial, queue.clone()).map_err(|e| format!("start pw-record: {e}"))?;
                        log(format_args!("sharing the sound of program {serial}"));
                        entry.insert((child, queue));
                    }
                }
            }
            _ = frame.tick() => {
                let packet = match mix(programs.values().map(|(_, queue)| queue)) {
                    Some(pcm) => {
                        trailing = SILENT_FRAMES;
                        encoder.encode(&pcm)?
                    }
                    None if trailing > 0 => {
                        trailing -= 1;
                        SILENCE.to_vec()
                    }
                    None => continue,
                };
                if out.send(packet).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_program_but_ours_is_shared() {
        let node = |serial: u64, client: u64, class: &str, pid: Value| json!({"type": "PipeWire:Interface:Node", "info": {"props": {
            "object.serial": serial, "client.id": client, "media.class": class, "application.process.id": pid}}});
        let dump = json!([
            {"id": 7, "type": "PipeWire:Interface:Client", "info": {"props": {"application.process.id": 500}}},
            {"id": 8, "type": "PipeWire:Interface:Client", "info": {"props": {"application.process.id": 42}}},
            node(1, 7, "Stream/Output/Audio", Value::Null),
            node(2, 8, "Stream/Output/Audio", Value::Null),
            node(3, 7, "Stream/Output/Audio", json!("42")),
            node(4, 7, "Audio/Source", Value::Null),
            node(5, 99, "Stream/Output/Audio", Value::Null),
            node(6, 99, "Stream/Output/Audio", json!(501)),
        ]);
        assert_eq!(playing(&dump, 42), [1, 6], "not ours, not a microphone, and nothing of unknown origin");
        assert!(playing(&Value::Null, 42).is_empty());
    }

    #[test]
    fn programs_are_mixed_and_silence_isnt_sent() {
        let queue = |level: f32, n: usize| Arc::new(Mutex::new(VecDeque::from(vec![level; n])));
        let queues = [queue(0.25, FRAME * 2), queue(0.5, FRAME), queue(1.0, 10)];
        assert_eq!(mix(queues.iter()).unwrap(), vec![0.75; FRAME]);
        assert_eq!(mix(queues.iter()).unwrap(), vec![0.25; FRAME]);
        assert!(mix(queues.iter()).is_none());
        assert!(mix([queue(0.0, FRAME)].iter()).is_none());
    }
}
