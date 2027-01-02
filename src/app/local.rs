//! What runecord remembers on this computer for each account.

use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Local {
    /// Times each emoji was used, by glyph or custom emoji markup.
    pub emoji: HashMap<String, u32>,
    /// Preferred skin tone, 1 to 5; 0 for none.
    pub tone: usize,
    pub open_folders: HashSet<u64>,
    pub collapsed: HashSet<String>,
    pub pinned_dms: HashSet<String>,
    /// List offline members in the member panel.
    pub show_offline: bool,
    /// Age-restricted channels confirmed once.
    pub adult: HashSet<String>,
    /// How loud people are in calls, where not 1.0; 0.0 mutes them.
    pub volumes: HashMap<String, f32>,
    /// Requests to join our game that we answered, by message: whether we said yes.
    pub game_requests: HashMap<String, bool>,
}

/// The remembered state's file: beside the visit history, one per account.
#[derive(Default)]
pub struct Store {
    path: Option<PathBuf>,
    saved: Local,
}

impl State {
    fn local_state(&self) -> Local {
        Local {
            open_folders: self.guilds.open_folders().clone(),
            collapsed: self.guilds.collapsed().clone(),
            ..self.local.clone()
        }
    }

    /// Restores what was remembered for the account that just logged in.
    pub(super) fn load_local(&mut self) {
        let (Some(history), Some(me)) = (self.navigation.path(), &self.session.me) else {
            return;
        };
        let path = history.with_file_name(format!("account-{}.json", me.id));
        if self.local_store.path.as_ref() == Some(&path) {
            return;
        }
        let local: Local = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.guilds.restore_view(&local.open_folders, &local.collapsed);
        self.local = local.clone();
        self.share_volumes();
        self.local_store = Store {
            path: Some(path),
            saved: local,
        };
    }

    /// Writes what changed since the last save.
    pub(super) fn save_local(&mut self) {
        let same = self.local_store.saved.open_folders == *self.guilds.open_folders()
            && self.local_store.saved.collapsed == *self.guilds.collapsed()
            && self.local_store.saved.emoji == self.local.emoji
            && self.local_store.saved.tone == self.local.tone
            && self.local_store.saved.pinned_dms == self.local.pinned_dms
            && self.local_store.saved.show_offline == self.local.show_offline
            && self.local_store.saved.adult == self.local.adult
            && self.local_store.saved.volumes == self.local.volumes
            && self.local_store.saved.game_requests == self.local.game_requests;
        if same {
            return;
        }
        let Some(path) = self.local_store.path.clone() else {
            return;
        };
        let local = self.local_state();
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, serde_json::to_vec(&local).unwrap_or_default()));
        if let Err(e) = written {
            self.overlays.notice = Some(tf!("Could not save {display}: {e}", display = path.display(), e = e));
        }
        // Also after a failure, which would otherwise repeat on every frame.
        self.local_store.saved = local;
    }
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    #[test]
    fn layout_and_emoji_come_back_for_the_same_account_only() {
        let dir = std::env::temp_dir().join(format!("runecord-local-{}", std::process::id()));
        let open = |id: &str| {
            let (mut s, _rx) = testing::state();
            s.navigation = super::navigation::Navigation::saved_to(Some(dir.join("recent.json")));
            s.session.me = Some(demo_user(id, "Ann"));
            s.load_local();
            s
        };
        let mut s = open("1");
        s.guilds.toggle_collapsed("c1");
        s.guilds.toggle_folder(9);
        s.local.emoji.insert("👍".into(), 2);
        s.save_local();
        let s = open("1");
        assert!(s.guilds.collapsed().contains("c1") && s.guilds.open_folders().contains(&9));
        assert_eq!(s.local.emoji["👍"], 2);
        assert!(!open("2").guilds.collapsed().contains("c1"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
