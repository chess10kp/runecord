//! Games running on this computer, for those that don't report themselves over the local socket
//! (see [`crate::presence`]). Found by their processes and Discord's public list of games; what
//! else runs here is neither kept nor sent.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

const LIST: &str = "https://discord.com/api/v9/applications/detectable";
/// The list is some 14 MB and changes slowly.
const LIST_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_LIST: usize = 64 << 20;
const LOOK_EVERY: Duration = Duration::from_secs(15);
const RETRY_LIST: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub id: String,
    pub name: String,
    /// When it started, in milliseconds since 1970.
    pub since: u64,
}

/// A game in Discord's list, with only what finding it takes.
#[derive(Serialize, Deserialize)]
struct Listed {
    id: String,
    name: String,
    #[serde(default)]
    executables: Vec<Executable>,
    #[serde(default, rename = "third_party_skus")]
    stores: Vec<Store>,
}

#[derive(Serialize, Deserialize)]
struct Executable {
    name: String,
    os: String,
    #[serde(default)]
    is_launcher: bool,
    /// Text the command line has to have, for games that run in something shared, like Java.
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Store {
    distributor: String,
    #[serde(default)]
    id: Option<String>,
}

struct Program {
    /// Lowercase, with the folders it has to be in.
    path: String,
    arguments: Option<String>,
    game: usize,
}

#[derive(Default)]
struct Catalog {
    /// Ids and names.
    games: Vec<(String, String)>,
    /// By Steam's number for it.
    steam: HashMap<u32, usize>,
    /// By file name.
    programs: HashMap<String, Vec<Program>>,
}

impl Catalog {
    fn new(list: Vec<Listed>) -> Self {
        let mut all = Catalog::default();
        for listed in list {
            let game = all.games.len();
            let steam = listed.stores.iter().filter(|s| s.distributor == "steam").filter_map(|s| s.id.as_deref()?.trim().parse().ok());
            for id in steam {
                all.steam.entry(id).or_insert(game);
            }
            // A leading `>` marks names too common to go by alone.
            for e in listed.executables.into_iter().filter(|e| !e.is_launcher && e.os != "darwin" && !e.name.starts_with('>')) {
                let path = e.name.to_lowercase();
                // A Linux program called like a Windows one is not the same thing.
                if e.os == "linux" && path.ends_with(".exe") || e.os == "win32" && !path.ends_with(".exe") {
                    continue;
                }
                let file = path.rsplit('/').next().unwrap_or_default().to_owned();
                all.programs.entry(file).or_default().push(Program { path, arguments: e.arguments, game });
            }
            all.games.push((listed.id, listed.name));
        }
        all
    }

    /// The game a program at `path` is, unless several share the name.
    fn program(&self, path: &str, command: &str) -> Option<usize> {
        let path = path.replace('\\', "/").to_lowercase();
        let fits = |p: &&Program| {
            let folders = path.strip_suffix(&p.path).is_some_and(|before| before.is_empty() || before.ends_with('/'));
            folders && p.arguments.as_ref().is_none_or(|a| command.contains(a.as_str()))
        };
        let found: Vec<&Program> = self.programs.get(path.rsplit('/').next()?)?.iter().filter(fits).collect();
        let exact = |p: &Program| (p.path.len(), p.arguments.is_some());
        let best = found.iter().map(|p| exact(p)).max()?;
        let mut games = found.iter().filter(|p| exact(p) == best).map(|p| p.game);
        let game = games.next()?;
        games.all(|g| g == game).then_some(game)
    }

    fn of_process(&self, dir: &Path) -> Option<usize> {
        let raw = std::fs::read(dir.join("cmdline")).ok()?;
        let args: Vec<_> = raw.split(|b| *b == 0).map(String::from_utf8_lossy).collect();
        // Steam keeps this one running for as long as the game does.
        if let [_, launch, app, ..] = &args[..]
            && launch == "SteamLaunch"
        {
            return self.steam.get(&app.strip_prefix("AppId=")?.parse().ok()?).copied();
        }
        // Under Wine the program is a Windows path, after the loader or in its place.
        if let Some(exe) = args.iter().take(3).find(|a| a.to_lowercase().ends_with(".exe")) {
            return self.program(exe, &args.join(" "));
        }
        let exe = std::fs::read_link(dir.join("exe")).ok()?;
        self.program(&exe.to_string_lossy(), &args.join(" "))
    }

    /// The games among our processes in `proc`, each with its earliest start.
    fn running(&self, proc: &Path) -> Vec<Game> {
        // SAFETY: both only read values of this process and the system.
        let (me, ticks) = unsafe { (libc::geteuid(), libc::sysconf(libc::_SC_CLK_TCK).max(1) as u64) };
        let Some(boot) = boot_time(proc) else { return Vec::new() };
        let mut found: HashMap<usize, u64> = HashMap::new();
        for entry in std::fs::read_dir(proc).into_iter().flatten().flatten() {
            let dir = entry.path();
            let ours = entry.file_name().as_encoded_bytes().iter().all(u8::is_ascii_digit) && entry.metadata().is_ok_and(|m| m.uid() == me);
            // One that ends while it's being looked at has no start any more.
            if let Some((game, start)) = ours.then(|| Some((self.of_process(&dir)?, started(&dir)?))).flatten() {
                let since = boot + start * 1000 / ticks;
                found.entry(game).and_modify(|at| *at = since.min(*at)).or_insert(since);
            }
        }
        let mut list: Vec<Game> = found
            .into_iter()
            .map(|(at, since)| Game { id: self.games[at].0.clone(), name: self.games[at].1.clone(), since })
            .collect();
        list.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
        list
    }
}

/// When the system started, in milliseconds since 1970.
fn boot_time(proc: &Path) -> Option<u64> {
    let stat = std::fs::read_to_string(proc.join("stat")).ok()?;
    Some(stat.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse::<u64>().ok())? * 1000)
}

/// Clock ticks from the system's start to the process's.
fn started(dir: &Path) -> Option<u64> {
    let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
    // The name comes second, in parentheses, and can hold anything.
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

fn cache() -> Option<PathBuf> {
    Some(crate::image_cache::directory()?.with_file_name("games.json"))
}

fn cached(path: &Path, any_age: bool) -> Option<Vec<Listed>> {
    let age = std::fs::metadata(path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
    if !any_age && age > LIST_AGE {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Discord's list: a recent copy on disk, else a new one, else an old copy.
fn catalog() -> Option<Catalog> {
    let path = cache();
    let kept = |any_age| cached(path.as_deref()?, any_age);
    let list = kept(false).or_else(|| {
        let list = download()?;
        if let Some(path) = &path {
            let temp = path.with_extension(format!("{}.tmp", std::process::id()));
            let written = path.parent().map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&temp, serde_json::to_vec(&list).unwrap_or_default()))
                .and_then(|()| std::fs::rename(&temp, path));
            if written.is_err() {
                let _ = std::fs::remove_file(&temp);
            }
        }
        Some(list)
    });
    list.or_else(|| kept(true)).map(Catalog::new)
}

fn download() -> Option<Vec<Listed>> {
    let bytes = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?.block_on(async {
        // Asked for without the account: the list is public.
        let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().ok()?;
        let mut answer = http.get(LIST).send().await.ok()?.error_for_status().ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = answer.chunk().await.ok()? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_LIST {
                return None;
            }
        }
        Some(bytes)
    })?;
    serde_json::from_slice(&bytes).ok()
}

#[derive(Default)]
struct Watch {
    on: bool,
    /// Goes up with every start and stop.
    run: u64,
    found: Vec<Game>,
}

static WATCH: LazyLock<Mutex<Watch>> = LazyLock::new(Default::default);
static STOP: Condvar = Condvar::new();

fn watching() -> MutexGuard<'static, Watch> {
    WATCH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The games running now, the latest last. Changes count in [`crate::presence::revision`].
pub fn current() -> Vec<Game> {
    watching().found.clone()
}

/// Starts or stops looking for games; asking again for what it does already changes nothing.
pub fn watch(on: bool) {
    let mut w = watching();
    if w.on == on {
        return;
    }
    w.on = on;
    w.run += 1;
    if on {
        let run = w.run;
        w.on = std::thread::Builder::new().name("games".into()).spawn(move || look(run)).is_ok();
        return;
    }
    STOP.notify_all();
    if !std::mem::take(&mut w.found).is_empty() {
        drop(w);
        crate::presence::changed();
    }
}

/// Looks for games until `run` ends: a stop followed at once by a start is a new run.
fn look(run: u64) {
    let going = |w: &Watch| w.on && w.run == run;
    let mut list: Option<(Catalog, SystemTime)> = None;
    loop {
        if list.as_ref().is_none_or(|l| l.1.elapsed().is_ok_and(|age| age > LIST_AGE)) {
            list = catalog().map(|c| (c, SystemTime::now())).or(list);
        }
        let found = list.as_ref().map(|l| l.0.running(Path::new("/proc"))).unwrap_or_default();
        let mut w = watching();
        if going(&w) && w.found != found {
            w.found = found;
            drop(w);
            crate::presence::changed();
            w = watching();
        }
        let pause = if list.is_some() { LOOK_EVERY } else { RETRY_LIST };
        w = STOP.wait_timeout_while(w, pause, |w| going(w)).unwrap_or_else(PoisonError::into_inner).0;
        if !going(&w) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Catalog {
        Catalog::new(
            serde_json::from_value(serde_json::json!([
                {"id": "1", "name": "Overwatch", "executables": [{"is_launcher": false, "name": "overwatch.exe", "os": "win32"}], "third_party_skus": [{"distributor": "steam", "id": "2357570"}]},
                {"id": "2", "name": "Factorio", "executables": [{"name": "factorio", "os": "linux"}]},
                {"id": "3", "name": "Left", "executables": [{"name": "game.exe", "os": "win32"}, {"name": "left/game.exe", "os": "win32"}]},
                {"id": "4", "name": "Right", "executables": [{"name": "game.exe", "os": "win32"}]},
                {"id": "5", "name": "Blocks", "executables": [{"name": "javaw.exe", "os": "win32", "arguments": "net.minecraft"}]},
                {"id": "6", "name": "Store", "executables": [{"is_launcher": true, "name": "store.exe", "os": "win32"}]},
                {"id": "7", "name": "Engine", "executables": [{"name": ">hl2.exe", "os": "win32"}], "third_party_skus": [{"distributor": "gog", "id": null}]}
            ]))
            .unwrap(),
        )
    }

    #[test]
    fn programs_are_found_by_name_and_folder_unless_ambiguous() {
        let all = list();
        let name = |path: &str, command: &str| all.program(path, command).map(|g| all.games[g].1.as_str());
        assert_eq!(name(r"Z:\Games\Overwatch\Overwatch.exe", ""), Some("Overwatch"));
        assert_eq!(name("/opt/factorio/bin/factorio", ""), Some("Factorio"));
        assert_eq!(name(r"C:\Left\Game.exe", ""), Some("Left"), "its folder tells them apart");
        assert_eq!(name(r"C:\Other\game.exe", ""), None, "two games are called that");
        assert_eq!(name(r"C:\java\javaw.exe", "javaw.exe -cp x net.minecraft.Main"), Some("Blocks"));
        for (path, command) in [(r"C:\java\javaw.exe", "javaw.exe -jar tax.jar"), (r"C:\store.exe", ""), (r"C:\hl2.exe", ""), (r"C:\notoverwatch.exe", "")] {
            assert_eq!(name(path, command), None, "{path}");
        }
    }

    #[test]
    fn running_games_have_their_start_and_go_when_their_process_does() {
        let proc = std::env::temp_dir().join(format!("runecord-proc-{}", std::process::id()));
        let process = |pid: &str, cmdline: &str, start: u64| {
            let dir = proc.join(pid);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("cmdline"), cmdline.replace(' ', "\0")).unwrap();
            let rest = "0 ".repeat(18);
            std::fs::write(dir.join("stat"), format!("{pid} (a ) b) S {rest}{start} 0")).unwrap();
        };
        std::fs::create_dir_all(&proc).unwrap();
        std::fs::write(proc.join("stat"), "cpu 1 2\nbtime 1700000000\n").unwrap();
        // SAFETY: reads a constant of the system.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as u64;
        process("10", "/steam/reaper SteamLaunch AppId=2357570 -- proton", 20 * ticks);
        process("11", r"Z:\Overwatch\Overwatch.exe", 30 * ticks);
        process("12", "/steam/reaper SteamLaunch AppId=999 -- x", 5 * ticks);
        process("13", r"/usr/bin/wine C:\Left\Game.exe -windowed", 40 * ticks);
        process("self", r"C:\overwatch.exe", 0);
        let all = list();
        let game = |id: &str, name: &str, at: u64| Game { id: id.into(), name: name.into(), since: (1_700_000_000 + at) * 1000 };
        assert_eq!(all.running(&proc), [game("1", "Overwatch", 20), game("3", "Left", 40)]);
        std::fs::remove_dir_all(proc.join("10")).unwrap();
        std::fs::remove_dir_all(proc.join("11")).unwrap();
        assert_eq!(all.running(&proc), [game("3", "Left", 40)]);
        std::fs::remove_dir_all(proc).unwrap();
    }
}
