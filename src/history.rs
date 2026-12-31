//! Visited channels: the quick switcher's recents, "return to where I was" and back/forward.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// Enough to remember the last channel of every server.
pub const MAX_RECENT: usize = 200;
const MAX_TRAIL: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visit {
    /// A server id, or [`crate::app::DMS`].
    pub guild: String,
    pub channel: String,
}

/// Moves `visit` to the front, keeping one entry per channel. False when it was already there.
pub fn remember(recents: &mut Vec<Visit>, visit: Visit) -> bool {
    if recents.first() == Some(&visit) {
        return false;
    }
    recents.retain(|v| v.channel != visit.channel);
    recents.insert(0, visit);
    recents.truncate(MAX_RECENT);
    true
}

/// `runecord/recent.json` under `$XDG_STATE_HOME` or `~/.local/state`.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(base.join("runecord/recent.json"))
}

/// A missing or unreadable file is an empty history.
pub fn load(path: &Path) -> Vec<Visit> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            Vec::new()
        }),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                eprintln!("{}: {e}", path.display());
            }
            Vec::new()
        }
    }
}

pub fn save(path: &Path, recents: &[Visit]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_vec(recents)?)
}

/// Removes the saved history, as on logout.
pub fn forget(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Browser-style back and forward over visited channels, for this session.
#[derive(Default)]
pub struct Trail {
    items: Vec<Visit>,
    at: usize,
}

impl Trail {
    /// Records a navigation, dropping anything ahead. Arriving at the current entry (as after
    /// [`Self::back`]) changes nothing.
    pub fn visit(&mut self, visit: &Visit) {
        if self.items.get(self.at) == Some(visit) {
            return;
        }
        self.items.truncate(self.at + 1);
        self.items.push(visit.clone());
        if self.items.len() > MAX_TRAIL {
            self.items.remove(0);
        }
        self.at = self.items.len() - 1;
    }

    pub fn back(&mut self) -> Option<Visit> {
        self.at = self.at.checked_sub(1)?;
        self.items.get(self.at).cloned()
    }

    pub fn forward(&mut self) -> Option<Visit> {
        let next = self.items.get(self.at + 1)?.clone();
        self.at += 1;
        Some(next)
    }

    /// Drops the visits `gone` matches. When the current entry goes, the one before it becomes
    /// current, so back and forward still step to the neighbours that remain.
    pub fn forget(&mut self, gone: impl Fn(&Visit) -> bool) {
        let current = self.at;
        let mut i = 0;
        let mut at = None;
        self.items.retain(|v| {
            let keep = !gone(v);
            if keep && i <= current {
                at = Some(at.map_or(0, |a| a + 1));
            }
            i += 1;
            keep
        });
        self.at = at.unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(channel: &str) -> Visit {
        Visit {
            guild: "1".into(),
            channel: channel.into(),
        }
    }

    #[test]
    fn recents_move_to_front_without_duplicates_and_survive_a_reload() {
        let mut recents = Vec::new();
        assert!(remember(&mut recents, v("a")));
        assert!(remember(&mut recents, v("b")));
        assert!(remember(&mut recents, v("a")));
        assert!(!remember(&mut recents, v("a")));
        assert_eq!(recents, [v("a"), v("b")]);

        let dir = std::env::temp_dir().join(format!("runecord-history-{}", std::process::id()));
        let file = dir.join("nested/recent.json");
        assert!(load(&file).is_empty());
        save(&file, &recents).unwrap();
        assert_eq!(load(&file), recents);
        forget(&file).unwrap();
        forget(&file).unwrap();
        assert!(load(&file).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trail_goes_back_and_forward_and_a_new_visit_drops_the_forward_branch() {
        let mut t = Trail::default();
        assert_eq!(t.back(), None);
        for c in ["a", "b", "c"] {
            t.visit(&v(c));
        }
        assert_eq!(t.back(), Some(v("b")));
        t.visit(&v("b")); // arriving at the current entry is not a new navigation
        assert_eq!(t.forward(), Some(v("c")));
        assert_eq!(t.forward(), None);
        t.back();
        t.visit(&v("d"));
        assert_eq!(t.forward(), None);
        assert_eq!(t.back(), Some(v("b")));
    }
}
