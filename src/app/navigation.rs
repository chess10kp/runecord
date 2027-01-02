mod channels;
mod dms;
pub(super) mod rail;
pub(super) mod sidebar;

use super::*;
use std::io;
use std::path::Path;
use crate::config::NavDensity;

/// Vertical sizes of the rail and sidebar rows at a [`NavDensity`], before `scale`. Widths and
/// tile sizes stay the same at every density; only row heights and the gaps between rows change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct NavMetrics {
    /// Channel, thread and DM rows.
    pub row: f32,
    pub category: f32,
    /// Between sidebar rows.
    pub gap: f32,
    /// Between rail tiles and folders.
    pub rail_gap: f32,
    /// Above the first and below the last rail tile.
    pub rail_pad: f32,
    /// Above and below the servers of an open folder.
    pub folder_pad: f32,
}

impl NavMetrics {
    pub fn of(density: NavDensity) -> Self {
        match density {
            NavDensity::Compact => Self { row: 28.0, category: 22.0, gap: 1.0, rail_gap: 4.0, rail_pad: 8.0, folder_pad: 2.0 },
            NavDensity::Default => Self { row: 34.0, category: 28.0, gap: 2.0, rail_gap: 8.0, rail_pad: 12.0, folder_pad: 4.0 },
            NavDensity::Spacious => Self { row: 40.0, category: 32.0, gap: 4.0, rail_gap: 12.0, rail_pad: 16.0, folder_pad: 6.0 },
        }
    }

    /// The configured density in scaled pixels, read once per view.
    pub fn current() -> Self {
        Self::of(crate::config::get().nav_density).scaled()
    }

    /// Every size multiplied by the configured `scale`.
    fn scaled(self) -> Self {
        Self {
            row: sc(self.row),
            category: sc(self.category),
            gap: sc(self.gap),
            rail_gap: sc(self.rail_gap),
            rail_pad: sc(self.rail_pad),
            folder_pad: sc(self.folder_pad),
        }
    }

    /// Distance from one virtualized DM row to the next: a row and its gap.
    pub fn pitch(self) -> f32 {
        self.row + self.gap
    }
}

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

    #[test]
    fn density_keeps_default_sizes_and_orders_row_heights() {
        let [c, d, sp] = [NavDensity::Compact, NavDensity::Default, NavDensity::Spacious].map(NavMetrics::of);
        assert_eq!((d.row, d.category, d.gap, d.pitch()), (34.0, 28.0, 2.0, 36.0));
        assert_eq!((d.rail_gap, d.rail_pad, d.folder_pad), (8.0, 12.0, 4.0));
        assert!(c.pitch() < d.pitch() && d.pitch() < sp.pitch());
        assert!(c.category < d.category && d.category < sp.category);
    }
}
