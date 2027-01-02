//! Discord's local socket, where games and players on this computer say what they're doing.
//!
//! A frame is an opcode and a length, both little-endian `u32`, then JSON.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;
/// More than any activity needs; a frame that claims to be larger ends the connection.
const MAX_FRAME: u32 = 64 * 1024;
const MAX_APPS: usize = 16;

#[derive(Default)]
struct Board {
    /// By connection: the app's id and its activity.
    activities: BTreeMap<u64, (String, Value)>,
    /// Open connections, to close them when sharing ends.
    streams: BTreeMap<u64, UnixStream>,
    /// Where we listen, while we do.
    socket: Option<PathBuf>,
    /// Who apps are told is logged in.
    user: Value,
}

static BOARD: LazyLock<Mutex<Board>> = LazyLock::new(Default::default);
static REVISION: AtomicU64 = AtomicU64::new(0);
static WAKE: OnceLock<rune::Waker> = OnceLock::new();

fn board() -> MutexGuard<'static, Board> {
    BOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn changed() {
    REVISION.fetch_add(1, Ordering::Relaxed);
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// Called whenever an activity starts, changes or ends.
pub fn on_change(wake: rune::Waker) {
    let _ = WAKE.set(wake);
}

/// Goes up with every change of [`current`].
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// What the apps are doing: each one's id and activity, as it sent it.
pub fn current() -> Vec<(String, Value)> {
    board().activities.values().cloned().collect()
}

pub fn set_user(user: Value) {
    board().user = user;
}

/// Starts or stops taking activities.
pub fn share(on: bool) {
    let mut b = board();
    if on == b.socket.is_some() {
        return;
    }
    if !on {
        let path = b.socket.take();
        for stream in std::mem::take(&mut b.streams).into_values() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        b.activities.clear();
        drop(b);
        if let Some(path) = path {
            // Wakes the listener, which sees that it's over.
            let _ = UnixStream::connect(&path);
            let _ = std::fs::remove_file(&path);
        }
        return changed();
    }
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else { return };
    let Some((listener, path)) = listen(Path::new(&dir)) else { return };
    b.socket = Some(path.clone());
    let _ = std::thread::Builder::new().name("presence".into()).spawn(move || accept(&listener, &path));
}

/// The first free address. One where something answers belongs to another client.
fn listen(dir: &Path) -> Option<(UnixListener, PathBuf)> {
    (0..10).find_map(|n| {
        let path = dir.join(format!("discord-ipc-{n}"));
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            let dead = meta.file_type().is_socket() && UnixStream::connect(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused);
            if !dead || std::fs::remove_file(&path).is_err() {
                return None;
            }
        }
        Some((UnixListener::bind(&path).ok()?, path))
    })
}

fn accept(listener: &UnixListener, path: &Path) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for stream in listener.incoming() {
        let mut b = board();
        if b.socket.as_deref() != Some(path) {
            return;
        }
        let Ok(stream) = stream else { return };
        let Ok(copy) = stream.try_clone() else { continue };
        if b.streams.len() >= MAX_APPS {
            continue;
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        b.streams.insert(id, copy);
        drop(b);
        let _ = std::thread::Builder::new().name("presence app".into()).spawn(move || {
            serve(stream, id);
            let mut b = board();
            b.streams.remove(&id);
            if b.activities.remove(&id).is_some() {
                drop(b);
                changed();
            }
        });
    }
}

fn read_frame(from: &mut impl Read) -> Option<(u32, Value)> {
    let mut head = [0; 8];
    from.read_exact(&mut head).ok()?;
    let [op, len] = [0, 4].map(|at| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]));
    if len > MAX_FRAME {
        return None;
    }
    let mut body = vec![0; len as usize];
    from.read_exact(&mut body).ok()?;
    Some((op, serde_json::from_slice(&body).unwrap_or_default()))
}

fn write_frame(to: &mut impl Write, op: u32, body: &Value) -> Option<()> {
    let body = body.to_string();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend(op.to_le_bytes());
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body.as_bytes());
    to.write_all(&frame).ok()
}

/// Talks to one app until it leaves.
fn serve(mut stream: UnixStream, id: u64) -> Option<()> {
    let (HANDSHAKE, hello) = read_frame(&mut stream)? else { return None };
    let app = hello["client_id"].as_str().filter(|a| a.len() >= 15 && a.bytes().all(|b| b.is_ascii_digit()));
    let Some(app) = app.map(str::to_owned) else {
        return write_frame(&mut stream, CLOSE, &json!({"code": 4000, "message": "Invalid Client ID"}));
    };
    let user = board().user.clone();
    write_frame(&mut stream, FRAME, &json!({"cmd": "DISPATCH", "evt": "READY", "nonce": null, "data": {
        "v": 1,
        "config": {"cdn_host": "cdn.discordapp.com", "api_endpoint": "//discord.com/api", "environment": "production"},
        "user": user,
    }}))?;
    loop {
        let (op, body) = read_frame(&mut stream)?;
        match op {
            PING => write_frame(&mut stream, PONG, &body)?,
            FRAME => {
                let reply = answer(&body, &app, id);
                write_frame(&mut stream, FRAME, &reply)?;
            }
            _ => return None,
        }
    }
}

fn answer(body: &Value, app: &str, id: u64) -> Value {
    let cmd = &body["cmd"];
    let reply = |evt: Value, data: Value| json!({"cmd": cmd, "evt": evt, "data": data, "nonce": body["nonce"]});
    match cmd.as_str() {
        Some("SET_ACTIVITY") => {
            let activity = body["args"]["activity"].clone();
            let mut b = board();
            // Sharing may just have ended.
            if b.streams.contains_key(&id) {
                let before = if activity.is_object() {
                    b.activities.insert(id, (app.to_owned(), activity.clone()))
                } else {
                    b.activities.remove(&id)
                };
                drop(b);
                if before.map(|b| b.1).unwrap_or_default() != activity {
                    changed();
                }
            }
            reply(Value::Null, activity)
        }
        Some("SUBSCRIBE" | "UNSUBSCRIBE") => reply(Value::Null, json!({"evt": body["evt"]})),
        _ => reply("ERROR".into(), json!({"code": 4002, "message": "Unknown command"})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(stream: &mut UnixStream, op: u32, body: Value) -> (u32, Value) {
        write_frame(stream, op, &body).unwrap();
        read_frame(stream).unwrap()
    }

    #[test]
    fn an_app_sets_and_clears_its_activity_next_to_another_client() {
        let dir = std::env::temp_dir().join(format!("runecord-ipc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Another client answers on the first address; the second was left by one that crashed.
        let other = UnixListener::bind(dir.join("discord-ipc-0")).unwrap();
        drop(UnixListener::bind(dir.join("discord-ipc-1")).unwrap());
        let (listener, path) = listen(&dir).unwrap();
        assert_eq!(path, dir.join("discord-ipc-1"));
        assert!(dir.join("discord-ipc-0").exists());
        drop(other);

        {
            let mut b = board();
            b.socket = Some(path.clone());
            b.user = json!({"id": "1", "username": "ann"});
        }
        let at = path.clone();
        let server = std::thread::spawn(move || accept(&listener, &at));

        let mut bad = UnixStream::connect(&path).unwrap();
        assert_eq!(talk(&mut bad, HANDSHAKE, json!({"v": 1, "client_id": "me"})).0, CLOSE);

        let mut app = UnixStream::connect(&path).unwrap();
        let (op, ready) = talk(&mut app, HANDSHAKE, json!({"v": 1, "client_id": "383226320970055681"}));
        assert_eq!((op, &ready["evt"], &ready["data"]["user"]["username"]), (FRAME, &json!("READY"), &json!("ann")));
        assert_eq!(talk(&mut app, PING, json!({"a": 1})), (PONG, json!({"a": 1})));
        let (_, reply) = talk(&mut app, FRAME, json!({"cmd": "GET_GUILDS", "nonce": "n"}));
        assert_eq!((&reply["evt"], &reply["nonce"]), (&json!("ERROR"), &json!("n")));

        let set = |activity: Value| json!({"cmd": "SET_ACTIVITY", "nonce": "x", "args": {"pid": 1, "activity": activity}});
        let before = revision();
        talk(&mut app, FRAME, set(json!({"details": "Editing"})));
        assert_eq!(current(), [("383226320970055681".to_owned(), json!({"details": "Editing"}))]);
        assert!(revision() > before);
        talk(&mut app, FRAME, set(Value::Null));
        assert!(current().is_empty());

        // Turning sharing off ends the connections and the socket.
        talk(&mut app, FRAME, set(json!({"details": "Again"})));
        share(false);
        server.join().unwrap();
        assert!(current().is_empty() && !path.exists());
        assert!(read_frame(&mut app).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
