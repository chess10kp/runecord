//! Discord's local socket, where games and players on this computer say what they're doing.
//!
//! A frame is an opcode and a length, both little-endian `u32`, then JSON.
//!
//! Games also give the secrets that let others join them, and are told when someone joins or asks
//! to. A [`Secret`] only leaves through the fields Discord and the game take it in.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;
/// More than any activity needs; a frame that claims to be larger ends the connection.
const MAX_FRAME: u32 = 64 * 1024;
const MAX_APPS: usize = 16;
/// Frames waiting for an app that reads slowly.
const QUEUE: usize = 32;
/// People whose requests to join one app wait at once.
const MAX_ASKING: usize = 64;

/// The app's player joins someone.
pub const JOIN: &str = "ACTIVITY_JOIN";
/// The app's player watches someone.
pub const SPECTATE: &str = "ACTIVITY_SPECTATE";
/// Someone asks to join the app's player.
pub const JOIN_REQUEST: &str = "ACTIVITY_JOIN_REQUEST";
const EVENTS: [&str; 3] = [JOIN, SPECTATE, JOIN_REQUEST];

/// What lets someone into a game. It never prints.
#[derive(Clone, PartialEq)]
pub struct Secret(String);

impl Secret {
    /// Discord takes at most 128 characters, and a shortened secret would open nothing.
    pub fn new(v: &Value) -> Option<Self> {
        v.as_str().filter(|s| !s.is_empty() && s.chars().count() <= 128).map(|s| Self(s.to_owned()))
    }

    /// For the field of a request that carries it, and nothing else.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Secrets {
    pub join: Option<Secret>,
    pub spectate: Option<Secret>,
}

impl Secrets {
    /// Moves an activity's secrets out of it.
    fn take(activity: &mut Value) -> Self {
        let all = activity.as_object_mut().and_then(|a| a.remove("secrets")).unwrap_or_default();
        Self { join: Secret::new(&all["join"]), spectate: Secret::new(&all["spectate"]) }
    }
}

/// An app connected here, and what it told us.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reported {
    pub app: String,
    /// As it sent it, without the secrets; `null` without one.
    pub activity: Value,
    pub secrets: Secrets,
    /// What it wants to hear of.
    pub events: Vec<&'static str>,
}

/// What an app answers to someone who asked to join its player.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub app: String,
    pub user: String,
    pub accept: bool,
}

struct App {
    /// To close the connection when sharing ends.
    stream: UnixStream,
    /// Frames for the thread that writes to it.
    out: SyncSender<(u32, Value)>,
    /// Without an app id until it said who it is.
    told: Reported,
    /// People who asked to join and have no answer yet.
    asking: Vec<String>,
}

impl App {
    /// An app that has stopped reading misses the event rather than holding us up.
    fn hears(&self, event: &str, data: &Value) -> bool {
        self.out.try_send((FRAME, json!({"cmd": "DISPATCH", "evt": event, "nonce": null, "data": data}))).is_ok()
    }
}

#[derive(Default)]
struct Board {
    /// By connection.
    apps: BTreeMap<u64, App>,
    /// Answers the account hasn't acted on yet.
    answers: Vec<Answer>,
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

/// Called whenever an app comes, goes or says something new.
pub fn on_change(wake: rune::Waker) {
    let _ = WAKE.set(wake);
}

/// Goes up with every change of [`current`] and every new answer.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// The apps connected now, the latest last.
pub fn current() -> Vec<Reported> {
    board().apps.values().filter(|a| !a.told.app.is_empty()).map(|a| a.told.clone()).collect()
}

/// The answers given since the last call.
pub fn answers() -> Vec<Answer> {
    std::mem::take(&mut board().answers)
}

/// Lets `app`'s player join or watch someone. False when no such app is listening. A game still
/// in its menus has no activity, so every connection that listens is told.
pub fn let_in(app: &str, event: &'static str, secret: &Secret) -> bool {
    let data = json!({"secret": secret.expose()});
    let b = board();
    let listening = b.apps.values().filter(|a| a.told.app == app && a.told.events.contains(&event));
    listening.filter(|a| a.hears(event, &data)).count() > 0
}

/// Tells `app` that `user` asks to join, and takes its answer from then on. Only connections
/// that can answer are told: those that gave a join secret and have room for one more.
pub fn ask(app: &str, user: &str, request: &Value) {
    let mut b = board();
    let can_answer = |a: &&mut App| a.told.app == app && a.told.secrets.join.is_some() && a.told.events.contains(&JOIN_REQUEST);
    for a in b.apps.values_mut().filter(can_answer) {
        let waits = a.asking.iter().any(|u| u == user);
        if (waits || a.asking.len() < MAX_ASKING) && a.hears(JOIN_REQUEST, request) && !waits {
            a.asking.push(user.to_owned());
        }
    }
}

/// Another account plays now: requests and answers meant for the last one are void.
pub fn forget_asking() {
    let mut b = board();
    b.answers.clear();
    b.apps.values_mut().for_each(|a| a.asking.clear());
}

/// `user`'s request to join `app` is over.
pub fn settle(app: &str, user: &str) {
    for a in board().apps.values_mut().filter(|a| a.told.app == app) {
        a.asking.retain(|u| u != user);
    }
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
        for app in std::mem::take(&mut b.apps).into_values() {
            let _ = app.stream.shutdown(std::net::Shutdown::Both);
        }
        b.answers.clear();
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
        let (Ok(copy), Ok(mut to)) = (stream.try_clone(), stream.try_clone()) else { continue };
        if b.apps.len() >= MAX_APPS {
            continue;
        }
        let (out, frames) = sync_channel(QUEUE);
        // Replies and events come from two threads, and a frame must not land inside another.
        let writer = std::thread::Builder::new().name("presence out".into()).spawn(move || {
            for (op, body) in frames {
                if write_frame(&mut to, op, &body).is_none() {
                    return;
                }
            }
        });
        if writer.is_err() {
            continue;
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        b.apps.insert(id, App { stream: copy, out: out.clone(), told: Reported::default(), asking: Vec::new() });
        drop(b);
        let _ = std::thread::Builder::new().name("presence app".into()).spawn(move || {
            serve(stream, &out, id);
            let mut b = board();
            // One turned away at the handshake still gets to read why.
            let Some(gone) = b.apps.remove(&id).filter(|a| !a.told.app.is_empty()) else { return };
            // Frees the writer if the app left without reading.
            let _ = gone.stream.shutdown(std::net::Shutdown::Both);
            drop(b);
            changed();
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
fn serve(mut stream: UnixStream, out: &SyncSender<(u32, Value)>, id: u64) -> Option<()> {
    let send = |op: u32, body: Value| out.send((op, body)).ok();
    let (HANDSHAKE, hello) = read_frame(&mut stream)? else { return None };
    let app = hello["client_id"].as_str().filter(|a| a.len() >= 15 && a.bytes().all(|b| b.is_ascii_digit()));
    let Some(app) = app.map(str::to_owned) else {
        return send(CLOSE, json!({"code": 4000, "message": "Invalid Client ID"}));
    };
    let user = board().user.clone();
    send(FRAME, json!({"cmd": "DISPATCH", "evt": "READY", "nonce": null, "data": {
        "v": 1,
        "config": {"cdn_host": "cdn.discordapp.com", "api_endpoint": "//discord.com/api", "environment": "production"},
        "user": user,
    }}))?;
    board().apps.get_mut(&id)?.told.app = app;
    changed();
    loop {
        let (op, body) = read_frame(&mut stream)?;
        match op {
            PING => send(PONG, body)?,
            FRAME => send(FRAME, answer(&body, id))?,
            _ => return None,
        }
    }
}

fn answer(body: &Value, id: u64) -> Value {
    let cmd = &body["cmd"];
    let reply = |evt: Value, data: Value| json!({"cmd": cmd, "evt": evt, "data": data, "nonce": body["nonce"]});
    let refuse = |code: u32, why: &str| reply("ERROR".into(), json!({"code": code, "message": why}));
    let mut b = board();
    let Some(app) = b.apps.get_mut(&id) else {
        // Sharing has just ended.
        return refuse(1001, "Service unavailable");
    };
    let (new, data) = match cmd.as_str() {
        Some("SET_ACTIVITY") => {
            let mut activity = body["args"]["activity"].clone();
            let secrets = Secrets::take(&mut activity);
            if !activity.is_object() {
                activity = Value::Null;
            }
            let new = app.told.activity != activity || app.told.secrets != secrets;
            app.told.activity.clone_from(&activity);
            app.told.secrets = secrets;
            (new, activity)
        }
        Some(how @ ("SUBSCRIBE" | "UNSUBSCRIBE")) => {
            let event = EVENTS.into_iter().find(|e| body["evt"] == *e);
            let events = &mut app.told.events;
            let before = events.len();
            events.retain(|e| Some(*e) != event);
            if how == "SUBSCRIBE" {
                events.extend(event);
            }
            (events.len() != before, json!({"evt": body["evt"]}))
        }
        // A refusal goes by two names.
        Some(how @ ("SEND_ACTIVITY_JOIN_INVITE" | "CLOSE_ACTIVITY_REQUEST" | "CLOSE_ACTIVITY_JOIN_REQUEST")) => {
            let accept = how == "SEND_ACTIVITY_JOIN_INVITE";
            if accept && app.told.secrets.join.is_none() {
                return refuse(5006, "No activity others can join");
            }
            // An app only answers people who asked; it can't write to anyone it likes.
            let user = body["args"]["user_id"].as_str();
            let Some(at) = app.asking.iter().position(|u| Some(u.as_str()) == user) else {
                return refuse(4012, "No such request to join");
            };
            let answer = Answer { app: app.told.app.clone(), user: app.asking.remove(at), accept };
            b.answers.push(answer);
            (true, Value::Null)
        }
        _ => return refuse(4002, "Unknown command"),
    };
    drop(b);
    if new {
        changed();
    }
    reply(Value::Null, data)
}

/// The socket for tests. It is one for the whole program, so tests that use it take turns.
#[cfg(test)]
pub mod testing {
    use super::*;

    static TURN: Mutex<()> = Mutex::new(());

    pub fn turn() -> MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn reported(app: &str, mut activity: Value, events: &[&'static str]) -> Reported {
        let secrets = Secrets::take(&mut activity);
        Reported { app: app.into(), activity, secrets, events: events.to_vec() }
    }

    pub struct Socket {
        path: PathBuf,
        server: Option<std::thread::JoinHandle<()>>,
        _turn: MutexGuard<'static, ()>,
    }

    /// Listens in a directory of its own until dropped.
    pub fn open() -> Socket {
        let turn = turn();
        let dir = std::env::temp_dir().join(format!("runecord-ipc-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (listener, path) = listen(&dir).unwrap();
        board().socket = Some(path.clone());
        let at = path.clone();
        let server = std::thread::spawn(move || accept(&listener, &at));
        Socket { path, server: Some(server), _turn: turn }
    }

    impl Socket {
        pub fn connect(&self, app: &str) -> Client {
            let stream = UnixStream::connect(&self.path).unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            let mut client = Client(stream);
            write_frame(&mut client.0, HANDSHAKE, &json!({"v": 1, "client_id": app})).unwrap();
            assert_eq!(client.hear()["evt"], "READY");
            // Once this is answered the app is listed.
            write_frame(&mut client.0, PING, &Value::Null).unwrap();
            assert_eq!(read_frame(&mut client.0).unwrap().0, PONG);
            client
        }
    }

    impl Drop for Socket {
        fn drop(&mut self) {
            share(false);
            let _ = self.server.take().map(std::thread::JoinHandle::join);
            let _ = self.path.parent().map(std::fs::remove_dir_all);
        }
    }

    /// A game on the other end.
    pub struct Client(pub(super) UnixStream);

    impl Client {
        /// The next frame for the app.
        pub fn hear(&mut self) -> Value {
            let (op, body) = read_frame(&mut self.0).expect("a frame");
            assert_eq!(op, FRAME);
            body
        }

        /// Sends a command and returns its reply.
        pub fn command(&mut self, cmd: &str, args: Value) -> Value {
            write_frame(&mut self.0, FRAME, &json!({"cmd": cmd, "nonce": "n", "args": args})).unwrap();
            self.hear()
        }

        pub fn subscribe(&mut self, how: &str, event: &str) -> Value {
            write_frame(&mut self.0, FRAME, &json!({"cmd": how, "nonce": "n", "evt": event})).unwrap();
            self.hear()
        }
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
        let _turn = testing::turn();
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
        assert_eq!(current(), [testing::reported("383226320970055681", json!({"details": "Editing"}), &[])]);
        assert!(revision() > before);
        talk(&mut app, FRAME, set(Value::Null));
        assert_eq!(current()[0].activity, Value::Null);

        // Turning sharing off ends the connections and the socket.
        talk(&mut app, FRAME, set(json!({"details": "Again"})));
        share(false);
        server.join().unwrap();
        assert!(current().is_empty() && !path.exists());
        assert!(read_frame(&mut app).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    const GAME: &str = "383226320970055681";

    #[test]
    fn a_game_hears_what_it_subscribed_to_and_its_secret_stays_out_of_sight() {
        let socket = testing::open();
        let (mut game, mut other) = (socket.connect(GAME), socket.connect("400000000000000001"));
        let activity = json!({"party": {"id": "p1", "size": [1, 4]}, "secrets": {"join": "let-me-in", "spectate": "x".repeat(129)}, "instance": true});
        let reply = game.command("SET_ACTIVITY", json!({"pid": 1, "activity": activity}));
        assert!(reply["data"]["secrets"].is_null() && reply["data"]["party"]["id"] == "p1");
        let told = current().remove(0);
        assert_eq!(told.activity["instance"], true);
        assert!(told.secrets.spectate.is_none(), "one Discord would refuse is as good as none");
        assert!(!format!("{told:?}").contains("let-me-in"), "{told:?}");

        let secret = told.secrets.join.unwrap();
        assert_eq!(secret.expose(), "let-me-in");
        assert!(!let_in(GAME, JOIN, &secret), "it isn't listening yet");
        assert_eq!(game.subscribe("SUBSCRIBE", JOIN)["data"]["evt"], JOIN);
        game.subscribe("SUBSCRIBE", JOIN);
        other.subscribe("SUBSCRIBE", JOIN);
        assert_eq!(current()[0].events, [JOIN], "asking twice is asking once");
        assert!(!let_in(GAME, SPECTATE, &secret));
        assert!(let_in(GAME, JOIN, &secret));
        assert_eq!(game.hear(), json!({"cmd": "DISPATCH", "evt": JOIN, "nonce": null, "data": {"secret": "let-me-in"}}));
        // The next thing the other app hears is its own reply.
        assert_eq!(other.subscribe("UNSUBSCRIBE", JOIN)["cmd"], "UNSUBSCRIBE");
        game.subscribe("UNSUBSCRIBE", JOIN);
        assert!(!let_in(GAME, JOIN, &secret));
    }

    #[test]
    fn a_game_answers_only_people_who_asked_it() {
        let socket = testing::open();
        let mut game = socket.connect(GAME);
        let code = |reply: Value| (reply["evt"].clone(), reply["data"]["code"].clone());
        let (error, fine) = (|n: u32| (json!("ERROR"), json!(n)), (Value::Null, Value::Null));
        assert_eq!(code(game.command("SEND_ACTIVITY_JOIN_INVITE", json!({"user_id": "9"}))), error(5006));
        game.command("SET_ACTIVITY", json!({"activity": {"party": {"id": "p"}, "secrets": {"join": "s"}}}));
        assert_eq!(code(game.command("SEND_ACTIVITY_JOIN_INVITE", json!({"user_id": "9"}))), error(4012));
        game.subscribe("SUBSCRIBE", JOIN_REQUEST);
        for user in ["7", "8", "9"] {
            ask(GAME, user, &json!({"user": {"id": user}}));
            assert_eq!(game.hear()["data"]["user"]["id"], user);
        }
        settle(GAME, "7");
        assert_eq!(code(game.command("CLOSE_ACTIVITY_REQUEST", json!({"user_id": "7"}))), error(4012), "answered elsewhere");
        assert_eq!(code(game.command("SEND_ACTIVITY_JOIN_INVITE", json!({"user_id": "9", "pid": 1}))), fine.clone());
        assert_eq!(code(game.command("CLOSE_ACTIVITY_JOIN_REQUEST", json!({"user_id": "8"}))), fine);
        let answer = |user: &str, accept| Answer { app: GAME.into(), user: user.into(), accept };
        assert_eq!(answers(), [answer("9", true), answer("8", false)]);
        assert!(answers().is_empty(), "each is acted on once");
    }

    #[test]
    fn a_request_goes_only_to_a_connection_that_can_answer_it() {
        let socket = testing::open();
        let (mut game, mut helper) = (socket.connect(GAME), socket.connect(GAME));
        game.command("SET_ACTIVITY", json!({"activity": {"party": {"id": "p"}, "secrets": {"join": "s"}}}));
        game.subscribe("SUBSCRIBE", JOIN_REQUEST);
        helper.subscribe("SUBSCRIBE", JOIN_REQUEST);
        let request = |user: &str| ask(GAME, user, &json!({"user": {"id": user}}));
        for n in 0..MAX_ASKING {
            request(&n.to_string());
            assert_eq!(game.hear()["data"]["user"]["id"], n.to_string());
        }
        // The next thing each hears is the reply to its own command.
        assert_eq!(helper.command("CLOSE_ACTIVITY_REQUEST", json!({"user_id": "0"}))["data"]["code"], 4012, "it has no party");
        request("late");
        assert_eq!(game.command("CLOSE_ACTIVITY_REQUEST", json!({"user_id": "late"}))["data"]["code"], 4012, "too many wait");
        settle(GAME, "0");
        request("late");
        assert_eq!(game.hear()["data"]["user"]["id"], "late");
        assert!(game.command("CLOSE_ACTIVITY_REQUEST", json!({"user_id": "late"}))["evt"].is_null());
    }

    #[test]
    fn an_app_that_leaves_without_reading_is_cut_off() {
        let socket = testing::open();
        let mut game = socket.connect(GAME);
        // More than the socket holds, and fewer frames than may wait.
        const SENT: usize = 30;
        for _ in 0..SENT {
            write_frame(&mut game.0, PING, &json!("x".repeat(60_000))).unwrap();
        }
        game.0.shutdown(std::net::Shutdown::Write).unwrap();
        for _ in 0..1000 {
            if current().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(current().is_empty());
        let heard = std::iter::from_fn(|| read_frame(&mut game.0)).count();
        assert!(heard < SENT, "the writer waited for a reader that had left");
    }
}
