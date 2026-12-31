use super::*;

/// What we know of a server's custom emoji: asked for, answered, or failed — never two at once.
enum Emojis {
    Asked,
    Have(Vec<Emoji>),
    Failed(String),
}

/// The servers we are in, everything known about each, and how the rail and sidebar show them.
/// Whatever is kept per server goes when the server does.
#[derive(Default)]
pub struct Guilds {
    /// In rail order: arranged by `folders` whenever either changes.
    list: Vec<Guild>,
    /// The server list layout from the account's settings.
    folders: Vec<GuildFolder>,
    /// Folders expanded here.
    open_folders: HashSet<u64>,
    /// Roles, our membership and ownership of each server.
    info: HashMap<String, GuildInfo>,
    /// The member list of each server, as the gateway sent it.
    members: HashMap<String, Vec<MemberItem>>,
    emojis: HashMap<String, Emojis>,
    /// Category ids collapsed in the sidebar.
    collapsed: HashSet<String>,
    /// Servers whose tile is on screen. A tile that left without saying so may linger; its icon
    /// was asked for already.
    visible: HashSet<String>,
}

impl Guilds {
    /// The servers, in rail order.
    pub fn list(&self) -> &[Guild] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&Guild> {
        self.list.iter().find(|g| g.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Guild> {
        self.list.iter_mut().find(|g| g.id == id)
    }

    pub fn set_list(&mut self, mut list: Vec<Guild>) {
        folders::arrange(&mut list, &self.folders);
        self.list = list;
    }

    /// Adds a server, or replaces the one with its id.
    pub fn upsert(&mut self, guild: Guild) {
        match self.get_mut(&guild.id) {
            Some(known) => *known = guild,
            None => self.list.push(guild),
        }
        folders::arrange(&mut self.list, &self.folders);
    }

    /// Forgets a server and everything kept about it; returns it if it was known.
    pub fn remove(&mut self, id: &str) -> Option<Guild> {
        let at = self.list.iter().position(|g| g.id == id)?;
        self.info.remove(id);
        self.members.remove(id);
        self.emojis.remove(id);
        self.visible.remove(id);
        for f in &mut self.folders {
            f.guild_ids.retain(|g| g != id);
        }
        Some(self.list.remove(at))
    }

    pub fn folders(&self) -> &[GuildFolder] {
        &self.folders
    }

    pub fn set_folders(&mut self, folders: Vec<GuildFolder>) {
        folders::arrange(&mut self.list, &folders);
        self.folders = folders;
    }

    pub fn open_folders(&self) -> &HashSet<u64> {
        &self.open_folders
    }

    pub fn toggle_folder(&mut self, id: u64) {
        if !self.open_folders.remove(&id) {
            self.open_folders.insert(id);
        }
    }

    pub fn info(&self, guild: &str) -> Option<&GuildInfo> {
        self.info.get(guild)
    }

    pub fn infos(&self) -> impl Iterator<Item = &GuildInfo> {
        self.info.values()
    }

    pub fn info_mut(&mut self, guild: &str) -> Option<&mut GuildInfo> {
        self.info.get_mut(guild)
    }

    /// A server's info, started empty if none came yet.
    pub fn info_entry(&mut self, guild: String) -> &mut GuildInfo {
        self.info.entry(guild).or_default()
    }

    pub fn set_info(&mut self, guild: String, info: GuildInfo) {
        self.info.insert(guild, info);
    }

    /// Replaces every server's info, as a new session tells it.
    pub fn replace_infos(&mut self, infos: impl IntoIterator<Item = (String, GuildInfo)>) {
        self.info = infos.into_iter().collect();
    }

    pub fn clear_infos(&mut self) {
        self.info.clear();
    }

    pub fn members(&self, guild: &str) -> Option<&Vec<MemberItem>> {
        self.members.get(guild)
    }

    pub fn members_mut(&mut self, guild: &str) -> Option<&mut Vec<MemberItem>> {
        self.members.get_mut(guild)
    }

    pub fn has_members(&self, guild: &str) -> bool {
        self.members.contains_key(guild)
    }

    /// Everyone in every member list.
    pub fn all_members(&self) -> impl Iterator<Item = &MemberItem> {
        self.members.values().flatten()
    }

    pub fn all_members_mut(&mut self) -> impl Iterator<Item = &mut MemberItem> {
        self.members.values_mut().flatten()
    }

    pub fn set_members(&mut self, guild: String, items: Vec<MemberItem>) {
        self.members.insert(guild, items);
    }

    /// Forgets every member list, to be sent again.
    pub fn clear_members(&mut self) {
        self.members.clear();
    }

    pub fn emojis(&self, guild: &str) -> Option<&Vec<Emoji>> {
        match self.emojis.get(guild)? {
            Emojis::Have(list) => Some(list),
            Emojis::Asked | Emojis::Failed(_) => None,
        }
    }

    /// Every known custom emoji.
    pub fn all_emojis(&self) -> impl Iterator<Item = &Emoji> {
        self.emojis.values().flat_map(|e| match e {
            Emojis::Have(list) => &list[..],
            Emojis::Asked | Emojis::Failed(_) => &[],
        })
    }

    pub fn emoji_error(&self, guild: &str) -> Option<&String> {
        match self.emojis.get(guild)? {
            Emojis::Failed(error) => Some(error),
            Emojis::Asked | Emojis::Have(_) => None,
        }
    }

    /// Marks a server's emoji asked for, unless they are known or on their way already;
    /// returns whether to fetch them.
    pub fn ask_emojis(&mut self, guild: &str) -> bool {
        if matches!(self.emojis.get(guild), Some(Emojis::Have(_) | Emojis::Asked)) {
            return false;
        }
        self.emojis.insert(guild.to_owned(), Emojis::Asked);
        true
    }

    /// Lets the next [`Self::ask_emojis`] fetch again, if a request is still outstanding.
    pub fn forget_ask(&mut self, guild: &str) {
        if matches!(self.emojis.get(guild), Some(Emojis::Asked)) {
            self.emojis.remove(guild);
        }
    }

    /// Takes a server's emoji as the gateway or a fetch tells them.
    pub fn set_emojis(&mut self, guild: String, list: Vec<Emoji>) {
        self.emojis.insert(guild, Emojis::Have(list));
    }

    /// Takes the answer to a fetch. A failure does not hide emoji already known.
    pub fn answer_emojis(&mut self, guild: String, result: Result<Vec<Emoji>, String>) {
        match result {
            Ok(list) => self.set_emojis(guild, list),
            Err(_) if matches!(self.emojis.get(&guild), Some(Emojis::Have(_))) => {}
            Err(error) => {
                self.emojis.insert(guild, Emojis::Failed(error));
            }
        }
    }

    /// Forgets every server's emoji and requests, to be fetched again.
    pub fn clear_emojis(&mut self) {
        self.emojis.clear();
    }

    pub fn collapsed(&self) -> &HashSet<String> {
        &self.collapsed
    }

    pub fn toggle_collapsed(&mut self, category: &str) {
        if !self.collapsed.remove(category) {
            self.collapsed.insert(category.to_owned());
        }
    }

    pub fn collapse(&mut self, categories: impl IntoIterator<Item = String>) {
        self.collapsed.extend(categories);
    }

    pub fn expand<'a>(&mut self, categories: impl IntoIterator<Item = &'a String>) {
        for c in categories {
            self.collapsed.remove(c);
        }
    }

    /// Takes back the expanded folders and collapsed categories remembered for an account.
    pub fn restore_view(&mut self, open_folders: &HashSet<u64>, collapsed: &HashSet<String>) {
        self.open_folders.clone_from(open_folders);
        self.collapsed.clone_from(collapsed);
    }

    pub fn set_visible(&mut self, guild: &str, on: bool) {
        if on {
            self.visible.insert(guild.to_owned());
        } else {
            self.visible.remove(guild);
        }
    }

    /// Servers whose tile is on screen, in rail order.
    pub fn visible(&self) -> impl Iterator<Item = &Guild> {
        self.list.iter().filter(|g| self.visible.contains(&g.id))
    }
}

#[cfg(test)]
impl From<Vec<Guild>> for Guilds {
    fn from(list: Vec<Guild>) -> Self {
        let mut guilds = Self::default();
        guilds.set_list(list);
        guilds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guild(id: &str) -> Guild {
        Guild { id: id.into(), name: id.into(), icon: None }
    }

    fn emoji(id: &str) -> Emoji {
        Emoji { id: Some(id.into()), name: Some(id.into()), animated: false }
    }

    #[test]
    fn removing_a_server_forgets_everything_kept_about_it() {
        let mut g = Guilds::from(vec![guild("1"), guild("2")]);
        g.set_folders(vec![GuildFolder { id: Some(7), guild_ids: vec!["1".into(), "2".into()], ..Default::default() }]);
        g.set_info("1".into(), GuildInfo::default());
        g.set_members("1".into(), Vec::new());
        g.set_emojis("1".into(), vec![emoji("5")]);
        g.set_visible("1", true);
        assert_eq!(g.remove("1").map(|x| x.id), Some("1".into()));
        assert!(g.get("1").is_none() && g.info("1").is_none() && !g.has_members("1"));
        assert!(g.emojis("1").is_none() && g.all_emojis().next().is_none() && g.visible().next().is_none());
        assert_eq!(g.folders()[0].guild_ids, ["2"]);
        assert!(g.remove("1").is_none());
    }

    #[test]
    fn the_list_follows_the_folder_layout() {
        let mut g = Guilds::default();
        g.set_folders(vec![GuildFolder { guild_ids: vec!["2".into(), "1".into()], ..Default::default() }]);
        g.set_list(vec![guild("1"), guild("2")]);
        g.upsert(guild("3"));
        g.upsert(guild("1"));
        let ids: Vec<&str> = g.list().iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["3", "2", "1"]);
    }

    #[test]
    fn emoji_are_asked_for_once_and_answered_exclusively() {
        let mut g = Guilds::default();
        assert!(g.ask_emojis("1") && !g.ask_emojis("1"));
        g.answer_emojis("1".into(), Err("down".into()));
        assert_eq!(g.emoji_error("1").map(String::as_str), Some("down"));
        assert!(g.ask_emojis("1") && g.emoji_error("1").is_none());
        g.forget_ask("1");
        assert!(g.ask_emojis("1"));
        g.answer_emojis("1".into(), Ok(vec![emoji("5")]));
        assert!(!g.ask_emojis("1") && g.emojis("1").is_some_and(|e| e.len() == 1));
        g.forget_ask("1");
        g.answer_emojis("1".into(), Err("late".into()));
        assert!(g.emoji_error("1").is_none() && g.emojis("1").is_some());
    }
}
