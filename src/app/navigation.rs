mod channels;
mod dms;
pub(super) mod rail;
pub(super) mod sidebar;

use super::*;
use std::io;
use std::path::Path;

/// Where the user has been: the remembered recent channels and this session's back/forward trail.
#[derive(Default)]
pub struct Navigation {
    /// Visited channels, most recent first, one entry per channel, at most
    /// [`history::MAX_RECENT`].
    recents: Vec<Visit>,
    /// Where `recents` persists; `None` in tests, headless scenes and mock runs.
    path: Option<PathBuf>,
    trail: Trail,
}

impl Navigation {
    /// Remembering to `path`, as the running app does.
    pub fn saved_to(path: Option<PathBuf>) -> Self {
        Self { path, ..Self::default() }
    }

    /// Visited channels, most recent first.
    pub fn recents(&self) -> &[Visit] {
        &self.recents
    }

    /// Where visits persist; other per-account files live beside it.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The same storage, with nothing visited yet, for another account or the next login.
    pub fn fresh(&self) -> Self {
        Self::saved_to(self.path.clone())
    }

    /// Records arriving at a channel, saving the recents when they changed.
    pub fn visit(&mut self, visit: Visit) -> io::Result<()> {
        self.trail.visit(&visit);
        if history::remember(&mut self.recents, visit) {
            self.save()?;
        }
        Ok(())
    }

    pub fn back(&mut self) -> Option<Visit> {
        self.trail.back()
    }

    pub fn forward(&mut self) -> Option<Visit> {
        self.trail.forward()
    }

    /// Switches to the account's own file, loading what it remembers. Visits are remembered for
    /// each account apart; the file of versions with one account goes to the first that logs in.
    pub fn load_account(&mut self, me: &str) {
        let Some(path) = &self.path else { return };
        let own = path.with_file_name(format!("recent-{me}.json"));
        let single = path.with_file_name("recent.json");
        if !own.exists() && single.exists() {
            let _ = std::fs::rename(&single, &own);
        }
        self.recents = history::load(&own);
        self.path = Some(own);
    }

    /// Removes the saved visits, as on logout.
    pub fn forget_saved(&self) -> io::Result<()> {
        match &self.path {
            Some(path) => history::forget(path),
            None => Ok(()),
        }
    }

    /// A deleted channel leaves the recents and the trail.
    pub fn forget_channel(&mut self, id: &str) -> io::Result<()> {
        self.forget(|v| v.channel == id)
    }

    /// A server left behind takes all its visits with it, loaded channels or not.
    pub fn forget_guild(&mut self, id: &str) -> io::Result<()> {
        self.forget(|v| v.guild == id)
    }

    fn forget(&mut self, gone: impl Fn(&Visit) -> bool) -> io::Result<()> {
        self.trail.forget(&gone);
        let before = self.recents.len();
        self.recents.retain(|v| !gone(v));
        if self.recents.len() != before {
            self.save()?;
        }
        Ok(())
    }

    fn save(&self) -> io::Result<()> {
        match &self.path {
            Some(path) => history::save(path, &self.recents),
            None => Ok(()),
        }
    }

    #[cfg(test)]
    pub fn clear_recents(&mut self) {
        self.recents.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(guild: &str, channel: &str) -> Visit {
        Visit { guild: guild.into(), channel: channel.into() }
    }

    #[test]
    fn visits_are_deduplicated_most_recent_first_and_capped() {
        let mut n = Navigation::default();
        for i in 0..history::MAX_RECENT + 5 {
            n.visit(v("1", &i.to_string())).unwrap();
        }
        n.visit(v("1", "7")).unwrap();
        assert_eq!(n.recents().len(), history::MAX_RECENT);
        assert_eq!(n.recents()[0], v("1", "7"));
        assert_eq!(n.recents().iter().filter(|r| r.channel == "7").count(), 1);
    }

    #[test]
    fn visits_persist_only_with_a_path_and_per_account() {
        let dir = std::env::temp_dir().join(format!("runecord-nav-{}", std::process::id()));
        let mut n = Navigation::default();
        n.visit(v("1", "a")).unwrap();
        assert!(n.forget_saved().is_ok());
        assert!(!dir.exists());

        let mut n = Navigation::saved_to(Some(dir.join("recent.json")));
        n.load_account("9");
        n.visit(v("1", "a")).unwrap();
        n.visit(v("2", "b")).unwrap();
        let mut again = n.fresh();
        assert!(again.recents().is_empty());
        again.load_account("9");
        assert_eq!(again.recents(), [v("2", "b"), v("1", "a")]);
        again.forget_saved().unwrap();
        let mut other = Navigation::saved_to(Some(dir.join("recent.json")));
        other.load_account("9");
        assert!(other.recents().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn forgetting_a_channel_or_server_clears_it_from_recents_and_trail() {
        let mut n = Navigation::default();
        for (g, c) in [("1", "a"), ("2", "b"), ("1", "c"), ("3", "d")] {
            n.visit(v(g, c)).unwrap();
        }
        n.back();
        n.forget_channel("c").unwrap();
        assert_eq!(n.recents(), [v("3", "d"), v("2", "b"), v("1", "a")]);
        assert_eq!(n.forward(), Some(v("3", "d")));
        assert_eq!(n.back(), Some(v("2", "b")));
        n.forget_guild("1").unwrap();
        assert_eq!(n.recents(), [v("3", "d"), v("2", "b")]);
        assert_eq!(n.back(), None);
        assert_eq!(n.forward(), Some(v("3", "d")));
    }
}
