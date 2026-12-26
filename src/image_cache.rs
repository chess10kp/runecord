//! Avatars, icons, emoji and stickers kept on disk between launches. Their addresses change with
//! their contents, so a file never goes stale. Pictures from messages are never written.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Writes between looks at the directory's size.
const TRIM_EVERY: u64 = 64;

pub fn cacheable(url: &str) -> bool {
    let path = url
        .strip_prefix("https://cdn.discordapp.com/")
        .or_else(|| url.strip_prefix("https://media.discordapp.net/"));
    let kind = path.and_then(|p| p.split('/').next());
    matches!(kind, Some("avatars" | "banners" | "icons" | "channel-icons" | "guilds" | "emojis" | "stickers" | "soundboard-sounds"))
}

pub fn directory() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    let set = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = set("XDG_CACHE_HOME").or_else(|| Some(set("HOME")?.join(".cache")))?;
    Some(base.join("runecord").join("images"))
}

fn file(dir: &Path, url: &str) -> PathBuf {
    dir.join(format!("{:x}", Sha256::digest(url.as_bytes())))
}

pub fn read(dir: &Path, url: &str) -> Option<Vec<u8>> {
    let path = file(dir, url);
    let bytes = std::fs::read(&path).ok()?;
    // The oldest files go first, so a used one counts as new.
    if let Ok(f) = std::fs::File::options().append(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(bytes)
}

/// Best effort: without the file the picture is downloaded again next time.
pub fn write(dir: &Path, url: &str, bytes: &[u8]) {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let n = WRITES.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!("{}-{n}.tmp", std::process::id()));
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&temp, bytes))
        .and_then(|()| std::fs::rename(&temp, file(dir, url)));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    if n % TRIM_EVERY == 0 {
        trim(dir, MAX_BYTES);
    }
}

fn trim(dir: &Path, max: u64) {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let meta = entry.metadata().ok().filter(|m| m.is_file())?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= max {
        return;
    }
    files.sort_unstable();
    for (_, size, path) in files {
        if total <= max {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_public_artwork_is_kept() {
        assert!(cacheable("https://cdn.discordapp.com/avatars/1/a.png?size=64"));
        assert!(cacheable("https://cdn.discordapp.com/guilds/1/users/2/avatars/a.png?size=64"));
        assert!(!cacheable("https://cdn.discordapp.com/attachments/1/2/icons/a.png?ex=1"));
        assert!(!cacheable("https://images-ext-1.discordapp.net/external/x/https/e.com/avatars/a.png"));
        assert!(!cacheable("https://evil.example/avatars/1/a.png"));
    }

    #[test]
    fn files_come_back_and_the_least_recently_used_goes_first() {
        let dir = std::env::temp_dir().join(format!("runecord-images-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read(&dir, "a"), None);
        for url in ["a", "b", "c"] {
            write(&dir, url, &[0; 10]);
        }
        for (url, age) in [("a", 30), ("b", 20), ("c", 10)] {
            let f = std::fs::File::options().append(true).open(file(&dir, url)).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }
        assert_eq!(read(&dir, "a").unwrap(), [0; 10]);
        trim(&dir, 20);
        let left: Vec<bool> = ["a", "b", "c"].iter().map(|u| file(&dir, u).exists()).collect();
        assert_eq!(left, [true, false, true]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
