//! The Ctrl+K palette: unread mentions, places to go, and commands.

use super::*;

/// The open palette.
#[derive(Default)]
pub struct Switcher {
    pub query: TextEdit,
    /// The highlighted entry, kept as entries come and go around it.
    on: Option<Target>,
    /// The query `on` was chosen for; an edit starts over at the first entry.
    seen: String,
    results: std::cell::RefCell<Option<(String, Rc<[Entry]>)>>,
}

impl Switcher {
    pub(in crate::app) fn invalidate(&mut self) {
        self.results.get_mut().take();
    }

    fn selection(&self, entries: &[Entry]) -> usize {
        let on = self.on.as_ref().filter(|_| self.seen == self.query.text);
        on.and_then(|on| entries.iter().position(|e| e.target == *on)).unwrap_or(0)
    }

    fn select(&mut self, target: Option<Target>) {
        self.on = target;
        self.seen.clone_from(&self.query.text);
    }
}

/// What picking an entry does.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Guild(String),
    Channel { guild: String, id: String },
    Message { guild: String, channel: String, id: String },
    MuteAllServers,
    UnmuteAllServers,
    /// Flip the muted state of one channel, DM or server id.
    ToggleMute(String),
    /// Run one of [`COMMANDS`].
    Command(usize),
}

/// In the order shown before anything is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Mentions,
    Places,
    Commands,
}

#[derive(Clone)]
pub struct Entry {
    pub label: String,
    pub hint: String,
    pub glyph: &'static str,
    pub section: Section,
    pub target: Target,
}

struct Command {
    name: &'static str,
    /// Other words that find it.
    words: &'static str,
    keys: &'static str,
    offered: fn(&State) -> bool,
    run: fn(&mut State, &mut Tx),
}

const fn command(
    name: &'static str,
    words: &'static str,
    keys: &'static str,
    offered: fn(&State) -> bool,
    run: fn(&mut State, &mut Tx),
) -> Command {
    Command { name, words, keys, offered, run }
}

fn always(_: &State) -> bool {
    true
}

fn in_channel(s: &State) -> bool {
    s.location.channel.is_some()
}

fn in_server(s: &State) -> bool {
    s.location.guild.as_deref().is_some_and(|g| g != DMS && g != FRIENDS)
}

fn in_voice(s: &State) -> bool {
    s.voice_call.is_connected()
}

const COMMANDS: &[Command] = &[
    command("Upload a file", "attach image picture photo send", "Ctrl+O", State::can_attach, State::pick_attachments),
    command("Inbox", "mentions unread pings", "Ctrl+I", always, State::open_inbox),
    command("Recent mentions", "pings", "!", always, |s, tx| {
        s.open_switcher(tx);
        if let Some(sw) = &mut s.palette.switcher {
            sw.query.insert("!");
        }
    }),
    command("Search this channel", "find messages", "Ctrl+F", in_channel, State::search_channel),
    command("Search the server", "find messages", "Ctrl+Shift+F", in_server, State::open_search),
    command("Pinned messages", "pins", "Ctrl+P", in_channel, State::toggle_pins),
    command("Jump to present", "newest latest bottom", "Shift+PgDn", in_channel, State::jump_to_present),
    command("Mark channel read", "", "Esc", in_channel, |s, tx| _ = s.mark_channel_read(tx)),
    command("Mark server read", "", "Shift+Esc", in_server, |s, _| _ = s.mark_server_read()),
    command("Copy channel link", "url", "Ctrl+Shift+L", in_channel, State::copy_channel_link),
    command("Emoji picker", "", "Ctrl+E", State::composer_available, State::toggle_composer_emoji_picker),
    command("GIF picker", "", "Ctrl+G", State::composer_available, State::toggle_gif_picker),
    command("Sticker picker", "", "", State::composer_available, State::toggle_sticker_picker),
    command("Create a poll", "vote", "", State::can_attach, State::create_poll),
    command("Record a voice message", "audio microphone", "", State::can_record, State::start_recording),
    command("New forum post", "thread", "Ctrl+Alt+Shift+N", |s| s.current_channel().is_some_and(Channel::is_forum), State::new_forum_post),
    command("Friends", "people", "", always, |s, tx| s.visit_guild(FRIENDS, tx)),
    command("Shop", "decorations nameplates profile effects buy", "", always, |s, _| s.open_shop()),
    command("Quests", "rewards orbs claim", "", always, |s, _| s.open_quests()),
    command("Add a friend", "request", "", always, State::ask_add_friend),
    command("New group DM", "message", "Ctrl+Shift+T", always, State::new_group_dm),
    command("Join with an invite", "server", "", always, State::ask_join_server),
    command("Create a server", "new", "", always, State::ask_create_server),
    command("Create a server from a template", "new", "", always, State::ask_template),
    command("Discover servers", "public explore find join", "", always, |s, _| s.open_discovery()),
    command("Member list", "show hide people", "Ctrl+U", in_channel, |s, _| s.toggle_members()),
    command("Toggle streamer mode", "hide email private", "", always, |s, _| tweak(s, |c| c.streamer_mode = !c.streamer_mode)),
    command("Collapse / expand categories", "sidebar", "Ctrl+Shift+A", in_server, |s, _| s.toggle_all_categories()),
    command("Toggle mute", "voice microphone", "Ctrl+Shift+M", in_voice, |s, _| s.toggle_voice_mute()),
    command("Toggle deafen", "voice", "Ctrl+Shift+D", in_voice, |s, _| s.toggle_voice_deafen()),
    command("Disconnect from voice", "leave hang up call", "Ctrl+Shift+E", in_voice, |s, _| s.disconnect_voice()),
    command("Set status to online", "presence", "", always, |s, _| s.set_status("online")),
    command("Set status to idle", "presence away", "", always, |s, _| s.set_status("idle")),
    command("Set status to do not disturb", "presence dnd busy", "", always, |s, _| s.set_status("dnd")),
    command("Set status to invisible", "presence offline", "", always, |s, _| s.set_status("invisible")),
    command("Set a custom status", "presence", "", always, State::edit_custom_status),
    command("Choose a theme", "colour color scheme catppuccin dracula nord gruvbox tokyo night solarized", "", always, |s, _| s.choose_theme()),
    command("Settings", "preferences options", "Ctrl+,", always, |s, _| s.open_user_settings()),
    command("My account", "password email", "", always, |s, _| s.open_settings_page(SettingsPage::Account)),
    command("Keyboard shortcuts", "keys keybindings", "Ctrl+/", always, |s, _| s.palette.shortcuts_open = true),
    command("Reload", "refresh reconnect", "Ctrl+R", always, State::reload),
    command("Help", "github", "F1", always, State::open_help),
];

impl State {
    /// What the palette lists. Before anything is typed: unread mentions, recent places, then
    /// every command. Typing searches them all, the best matching section first. A leading `>`,
    /// `!`, `@`, `#` or `*` narrows to commands, recent mentions, DMs, channels or servers.
    pub fn switcher_entries(&self) -> Rc<[Entry]> {
        let Some(sw) = &self.palette.switcher else {
            return Rc::default();
        };
        let raw = sw.query.text.trim();
        if let Some((query, entries)) = &*sw.results.borrow()
            && query == raw
        {
            return entries.clone();
        }
        let entries = self.rank_entries(raw);
        sw.results.replace(Some((raw.to_owned(), entries.clone())));
        entries
    }

    fn rank_entries(&self, raw: &str) -> Rc<[Entry]> {
        let (scope, rest) = match raw.chars().next() {
            Some(c @ ('>' | '!' | '@' | '#' | '*')) => (Some(c), &raw[1..]),
            _ => (None, raw),
        };
        let q = rest.trim().to_lowercase();
        let untouched = q.is_empty() && scope.is_none();
        let wanted = |kind: char| scope.is_none_or(|s| s == kind);

        let mentions = if wanted('!') { self.mention_entries(scope.is_some()) } else { vec![] };
        // Before anything is typed, neither the open channel nor one listed above is offered again.
        let mut skipped: HashSet<&str> = HashSet::new();
        if untouched {
            skipped.extend(self.location.channel.as_deref());
            skipped.extend(mentions.iter().filter_map(|e| match &e.target {
                Target::Channel { id, .. } | Target::Message { channel: id, .. } => Some(id.as_str()),
                _ => None,
            }));
        }

        let mut found: Vec<((u8, usize), Entry)> = Vec::new();
        for (i, e) in mentions.iter().enumerate() {
            if let Some(rank) = match_rank(&q, &e.label, &e.hint) {
                found.push(((rank, i), e.clone()));
            }
        }
        self.offer_places(&q, &wanted, &skipped, &mut found);
        if wanted('>') {
            self.offer_commands(&q, &mut found);
        }

        let best = |section: Section, found: &[((u8, usize), Entry)]| {
            found.iter().filter(|(_, e)| e.section == section).map(|(key, _)| key.0).min()
        };
        let mut sections = if untouched {
            [Section::Mentions, Section::Places, Section::Commands]
        } else {
            // On a tie, a place named as typed goes before a message that contains it.
            [Section::Places, Section::Commands, Section::Mentions]
        };
        if !untouched {
            sections.sort_by_key(|s| best(*s, &found).unwrap_or(u8::MAX));
        }
        let limit = |section| match section {
            Section::Mentions if scope.is_none() => 5,
            Section::Places => if untouched { 6 } else { 8 },
            Section::Commands if scope.is_none() && !untouched => 8,
            _ => usize::MAX,
        };
        found.sort_by_key(|(key, e)| (sections.iter().position(|s| *s == e.section), *key));
        let mut taken = [0usize; 3];
        found
            .into_iter()
            .map(|(_, e)| e)
            .filter(|e| {
                let n = &mut taken[e.section as usize];
                *n += 1;
                *n <= limit(e.section)
            })
            .collect()
    }

    /// Mentions, newest first: unread ones, or every recent one with `all`.
    pub(in crate::app) fn mention_entries(&self, all: bool) -> Vec<Entry> {
        let unread = |m: &Message| {
            self.unread.is_mentioned(&m.channel_id)
                && self.unread.read_marker(&m.channel_id).is_none_or(|read| snowflake_cmp(&m.id, read).is_gt())
        };
        let place = |guild: &str, channel: &str| {
            let name = self.channel(channel).map(|c| c.title_ref().into_owned()).unwrap_or_default();
            match self.guilds.list().iter().find(|g| g.id == guild) {
                Some(g) if name.is_empty() => g.name.clone(),
                Some(g) => format!("#{name} · {}", g.name),
                None => tr("Direct Message").to_owned(),
            }
        };
        let mut listed: Vec<(&str, Entry)> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for m in self.palette.mentions.iter().filter(|m| !self.is_hidden(&m.author.id) && (all || unread(m))) {
            let Some(guild) = m.guild_id.clone().or_else(|| self.home_of(&m.channel_id)) else {
                continue;
            };
            seen.insert(&m.channel_id);
            listed.push((&m.id, Entry {
                label: format!("{}: {}", m.author.display(), notification_preview(self, m)),
                hint: place(&guild, &m.channel_id),
                glyph: "@",
                section: Section::Mentions,
                target: Target::Message { guild, channel: m.channel_id.clone(), id: m.id.clone() },
            }));
        }
        // Unread mentions whose message isn't known, such as those older than what was fetched.
        for id in self.unread.mentioned().filter(|id| !seen.contains(id)) {
            let (Some(channel), Some(guild)) = (self.channel(id), self.home_of(id)) else {
                continue;
            };
            let newest = self.unread.latest(id).unwrap_or("");
            listed.push((newest, Entry {
                label: channel.title_ref().into_owned(),
                hint: place(&guild, id),
                glyph: "@",
                section: Section::Mentions,
                target: Target::Channel { guild, id: id.to_owned() },
            }));
        }
        listed.sort_by(|a, b| snowflake_cmp(b.0, a.0));
        listed.into_iter().map(|(_, e)| e).collect()
    }

    /// The server a channel or thread is in, or [`DMS`].
    pub(in crate::app) fn home_of(&self, id: &str) -> Option<String> {
        if self.location.dms.iter().any(|c| c.id == id) {
            return Some(DMS.to_owned());
        }
        self.channel_guild(id).map(str::to_owned)
    }

    /// DMs, servers, and the channels and threads of every server; recently visited ones first.
    fn offer_places(
        &self,
        q: &str,
        wanted: &dyn Fn(char) -> bool,
        skipped: &HashSet<&str>,
        found: &mut Vec<((u8, usize), Entry)>,
    ) {
        let recency: HashMap<&str, usize> = self
            .navigation
            .recents()
            .iter()
            .enumerate()
            .map(|(i, v)| (v.channel.as_str(), i))
            .collect();
        let visited = |id: &str| recency.get(id).copied().unwrap_or(usize::MAX);
        let mut offer = |label: Cow<'_, str>,
                         hint: &str,
                         glyph: &'static str,
                         recency: usize,
                         target: &dyn Fn() -> Target| {
            if let Some(rank) = match_rank(q, &label, hint) {
                let entry = Entry {
                    label: label.into_owned(),
                    hint: hint.to_owned(),
                    glyph,
                    section: Section::Places,
                    target: target(),
                };
                found.push(((rank, recency), entry));
            }
        };
        if wanted('@') {
            for c in self.location.dms.iter().filter(|c| !skipped.contains(c.id.as_str())) {
                offer(c.title_ref(), tr("Direct Message"), "@", visited(&c.id), &|| {
                    Target::Channel {
                        guild: DMS.into(),
                        id: c.id.clone(),
                    }
                });
            }
        }
        for g in self.guilds.list() {
            if wanted('*') {
                offer(Cow::Borrowed(&g.name), tr("Server"), "▣", usize::MAX, &|| {
                    Target::Guild(g.id.clone())
                });
            }
            if !wanted('#') {
                continue;
            }
            let channels = self.channels.get(&g.id).into_iter().flatten();
            for c in channels.filter(|c| (c.is_textual() || c.is_voice()) && self.visible(c)) {
                let target = |id: &str| Target::Channel {
                    guild: g.id.clone(),
                    id: id.to_owned(),
                };
                if !skipped.contains(c.id.as_str()) {
                    offer(c.title_ref(), &g.name, if c.is_voice() { "♪" } else { "#" }, visited(&c.id), &|| target(&c.id));
                }
                let threads = if c.is_forum() { self.thread_tools.active(&c.id) } else { &[][..] };
                if !threads.is_empty() {
                    let hint = format!("{} · {}", g.name, c.title_ref());
                    for t in threads.iter().filter(|t| !skipped.contains(t.id.as_str())) {
                        offer(t.title_ref(), &hint, "↳", visited(&t.id), &|| target(&t.id));
                    }
                }
            }
        }
    }

    fn offer_commands(&self, q: &str, found: &mut Vec<((u8, usize), Entry)>) {
        let mut offer = |label: String, words: &str, hint: &str, glyph: &'static str, target: Target| {
            if let Some(rank) = match_rank(q, &label, words) {
                let at = found.len();
                let section = Section::Commands;
                found.push(((rank, at), Entry { label, hint: hint.to_owned(), glyph, section, target }));
            }
        };
        for (i, c) in COMMANDS.iter().enumerate().filter(|(_, c)| (c.offered)(self)) {
            offer(tr(c.name).to_owned(), c.words, c.keys, "›", Target::Command(i));
        }
        if let Some(ch) = self.current_channel() {
            let muted = self.is_muted(&ch.id);
            let label = if ch.is_dm() {
                let name = format!("@{}", ch.title_ref());
                if muted { tf!("Unmute conversation {name}", name = name) } else { tf!("Mute conversation {name}", name = name) }
            } else {
                let name = format!("#{}", ch.title_ref());
                if muted { tf!("Unmute channel {name}", name = name) } else { tf!("Mute channel {name}", name = name) }
            };
            let hint = tr("Toggle notifications for the open conversation");
            offer(label, hint, hint, "⌀", Target::ToggleMute(ch.id.clone()));
        }
        if let Some(g) = self.location.guild.as_deref().and_then(|id| self.guilds.list().iter().find(|g| g.id == id)) {
            let label = if self.is_muted(&g.id) { tf!("Unmute server {name}", name = g.name) } else { tf!("Mute server {name}", name = g.name) };
            let hint = tr("Toggle notifications for this server");
            offer(label, hint, hint, "⌀", Target::ToggleMute(g.id.clone()));
        }
        let hint = tr("Block notifications from every server");
        offer(tr("Mute all servers").to_owned(), hint, hint, "⌀", Target::MuteAllServers);
        let hint = tr("Allow notifications from every server");
        offer(tr("Unmute all servers").to_owned(), hint, hint, "♪", Target::UnmuteAllServers);
    }

    pub fn open_switcher(&mut self, tx: &mut Tx) {
        if self.location.screen != Screen::Main {
            return;
        }
        self.palette.switcher = Some(Switcher::default());
        let first = self.switcher_entries().first().map(|e| e.target.clone());
        if let Some(sw) = &mut self.palette.switcher {
            sw.select(first);
        }
        tx.focus_when_shown("switcher-input", false);
        self.load_mentions();
    }

    /// Asks for the recent messages that mention us.
    pub(in crate::app) fn load_mentions(&mut self) {
        self.palette.mentions_loading = true;
        let request = Request::get("/users/@me/mentions?limit=25&roles=true&everyone=true");
        self.call(request, |s, result, _| s.show_mentions(result));
    }

    fn show_mentions(&mut self, result: Result<serde_json::Value, String>) {
        self.palette.mentions_loading = false;
        match result {
            Ok(list) => {
                self.palette.mentions_error = None;
                let list = list.as_array().into_iter().flatten();
                self.palette.mentions = list.filter_map(|m| <Message as serde::Deserialize>::deserialize(m).ok()).collect();
            }
            Err(e) => self.palette.mentions_error = Some(tf!("Could not load mentions: {e}", e = e)),
        }
        // A highlighted unread channel is now listed as its newest unread mention.
        if let Some(sw) = &mut self.palette.switcher {
            sw.invalidate();
        }
        let entries = self.switcher_entries();
        if let Some(sw) = &mut self.palette.switcher
            && let Some(Target::Channel { id, .. }) = &sw.on
            && !entries.iter().any(|e| Some(&e.target) == sw.on.as_ref())
            && let Some(e) = entries.iter().find(|e| matches!(&e.target, Target::Message { channel, .. } if channel == id))
        {
            sw.on = Some(e.target.clone());
        }
    }

    pub fn pick(&mut self, target: Target, tx: &mut Tx) {
        self.palette.switcher = None;
        self.palette.inbox = None;
        match target {
            Target::Command(i) => return (COMMANDS[i].run)(self, tx),
            Target::MuteAllServers => return self.set_all_servers_muted(true),
            Target::UnmuteAllServers => return self.set_all_servers_muted(false),
            Target::ToggleMute(id) => {
                let mute = !self.is_muted(&id);
                self.set_muted(&id, mute, None);
                return self.toast(if mute { tr("Muted") } else { tr("Unmuted") });
            }
            Target::Guild(id) => self.visit_guild(&id, tx),
            Target::Message { guild, channel, id } => {
                if self.location.guild.as_deref() != Some(guild.as_str()) {
                    self.open_guild(&guild);
                }
                self.jump_to_message(&channel, &id, Some(&guild));
            }
            Target::Channel { guild, id } => {
                let voice = self.channels.locate(&id)
                    .is_some_and(|(owner, c)| owner == guild && c.is_voice());
                if voice {
                    self.visit_guild(&guild, tx);
                    // Picking the call you are already in must not hang up, as a sidebar click would.
                    if !self.voice_call.is_in(&id) {
                        self.join_voice_channel(Some(guild), id);
                    }
                } else {
                    if self.location.guild.as_deref() != Some(guild.as_str()) {
                        self.open_guild(&guild);
                    }
                    self.open_channel(&id, tx);
                }
            }
        }
        tx.focus("composer", false);
    }

    pub(super) fn switcher_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.is_command('k') || (ev.is_command('t') && !ev.mods.shift) {
            self.palette.switcher = None;
            return true;
        }
        if !matches!(ev.key, Key::Escape | Key::Down | Key::Up | Key::Enter) {
            return false;
        }
        let entries = self.switcher_entries();
        let sel = self.palette.switcher.as_ref().map_or(0, |s| s.selection(&entries));
        match &ev.key {
            Key::Escape => self.palette.switcher = None,
            Key::Down | Key::Up => {
                if let Some(sw) = &mut self.palette.switcher {
                    let n = entries.len().max(1);
                    let next = if ev.key == Key::Down { (sel + 1) % n } else { (sel + n - 1) % n };
                    sw.select(entries.get(next).map(|e| e.target.clone()));
                    tx.scroll_into_view(format!("sw-{next}"));
                }
            }
            Key::Enter => match entries.get(sel) {
                Some(e) => self.pick(e.target.clone(), tx),
                None => self.palette.switcher = None,
            },
            _ => return false,
        }
        true
    }
}

pub(in crate::app) fn view(s: &State, dark: bool, viewport_height: f32) -> El {
    let p = pal(crate::config::get().theme, dark);
    let Some(sw) = &s.palette.switcher else { return el() };
    let entries = s.switcher_entries();
    let sel = sw.selection(&entries);
    let recent = sw.query.text.trim_start().starts_with('!');
    let note = |words: String| text(words).font(style(14.0, 400.0)).color(p.muted).padding(sc(8.0));
    let mut list = col().role("listbox").label(tr("Results")).w_full().gap(sc(2.0)).padding(sc(8.0));
    if let Some(error) = s.palette.mentions_error.clone().filter(|_| recent) {
        list = list.child(note(error));
    } else if entries.is_empty() {
        list = list.child(note(tr("No matches").to_owned()));
    }
    let mut section = None;
    for (i, e) in entries.iter().enumerate() {
        if section != Some(e.section) {
            section = Some(e.section);
            let title = match e.section {
                Section::Mentions if recent => tr("Recent mentions"),
                Section::Mentions => tr("Unread mentions"),
                Section::Places => tr("Go to"),
                Section::Commands => tr("Commands"),
            };
            list = list.child(
                row().w_full().px(sc(10.0)).pt(sc(6.0)).child(text(title).font(style(12.0, 700.0)).color(p.muted)),
            );
        }
        let target = e.target.clone();
        list = list.child(
            row()
                .key(format!("sw-{i}"))
                .role("option")
                .label(if e.hint.is_empty() { e.label.clone() } else { format!("{}, {}", e.label, e.hint) })
                .a11y_selected(i == sel)
                .w_full()
                .h(sc(36.0))
                .px(sc(10.0))
                .gap(sc(10.0))
                .center_y()
                .radius(sc(4.0))
                .chosen(i == sel, &p)
                .child(text(e.glyph).font(style(16.0, 500.0)).color(p.muted).w(sc(18.0)))
                .child(
                    text(e.label.clone())
                        .font(style(15.0, 600.0))
                        .color(p.text)
                        .max_lines(1)
                        .min_w(0.0)
                        .grow(1.0),
                )
                .child(text(e.hint.clone()).font(style(12.0, 500.0)).color(p.muted).max_lines(1).max_w(sc(220.0)))
                .on_press(move |s: &mut State, tx: &mut Tx| s.pick(target.clone(), tx)),
        );
    }
    let input = text_input(&sw.query, body_style())
        .key("switcher-input")
        .label(tr("Command palette"))
        .active_descendant(if entries.is_empty() { String::new() } else { format!("sw-{sel}") })
        .placeholder(tr("Go somewhere or run a command"), p.muted)
        .color(p.text)
        .w_full()
        .h(sc(48.0))
        .padding(sc(14.0))
        .on_edit(|s: &mut State| &mut s.palette.switcher.get_or_insert_with(Switcher::default).query);
    let panel = col()
        .w_full()
        .max_w(sc(600.0))
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .child(input)
        .child(divider(p.edge))
        .child(
            col()
                .key("switcher-list")
                .w_full()
                .max_h((viewport_height - sc(200.0)).clamp(sc(120.0), sc(480.0)))
                .scroll(ScrollSpec::default())
                .child(list)
                .slim_bar(&p),
        );
    layer(col())
        .key("switcher")
        .role("dialog")
        .label(tr("Command palette"))
        .modal_trap()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.55))
        .items_center()
        .pt(sc(80.0))
        .px(sc(16.0))
        .child(panel.on_background_press(|_: &mut State| {}))
        .on_press(|s: &mut State| s.palette.switcher = None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shortcuts::tests::{at, ctrl, key, sent, state};
    use serde_json::json;

    fn typed(s: &mut State, q: &str) -> Vec<(Section, String)> {
        s.palette.switcher.as_mut().expect("palette open").query.text = q.into();
        s.switcher_entries().iter().map(|e| (e.section, e.label.clone())).collect()
    }

    fn answer(s: &mut State, cmds: Vec<Cmd>, result: Result<serde_json::Value, String>, tx: &mut Tx) {
        let id = cmds.into_iter().find_map(|c| match c {
            Cmd::Call { id, request } if request.path.starts_with("/users/@me/mentions") => Some(id),
            _ => None,
        });
        s.answer_call(id.expect("mentions asked for"), result, tx);
    }

    fn mention(id: &str, channel: &str, guild: &str, content: &str) -> serde_json::Value {
        json!({"id": id, "channel_id": channel, "guild_id": guild, "content": content,
               "author": {"id": "9", "username": "bob"}})
    }

    #[test]
    fn unread_mentions_come_first_and_open_at_the_message() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        s.open_channel("20", &mut tx);
        s.unread.clear_mentioned();
        s.unread.set_mentioned("22");
        s.unread.set_read("22", "500");
        sent(&mut rx);

        s.on_key(&ctrl('k'), &mut tx);
        let first = |s: &State| s.switcher_entries()[0].target.clone();
        assert_eq!(first(&s), Target::Channel { guild: "100".into(), id: "22".into() }, "before Discord answers");
        let list = json!([mention("600", "22", "100", "newer"), mention("400", "22", "100", "already read")]);
        answer(&mut s, sent(&mut rx), Ok(list), &mut tx);

        let entries = s.switcher_entries();
        let mentions: Vec<_> = entries.iter().filter(|e| e.section == Section::Mentions).map(|e| e.label.as_str()).collect();
        assert_eq!(mentions, ["bob: newer"], "read mentions are left out");
        assert!(entries[1..].iter().all(|e| e.section != Section::Mentions));
        assert!(entries.iter().any(|e| e.section == Section::Commands));
        assert_eq!(typed(&mut s, "!").len(), 2, "! lists read ones too");
        typed(&mut s, "");

        s.on_key(&key(Key::Enter, ""), &mut tx);
        assert_eq!(at(&s), ("100", "22"));
        assert!(sent(&mut rx).iter().any(|c| matches!(c, Cmd::OpenAround { channel, message, .. } if channel == "22" && message == "600")));
    }

    #[test]
    fn late_mentions_do_not_move_the_highlight() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        s.on_key(&ctrl('k'), &mut tx);
        s.on_key(&key(Key::Down, ""), &mut tx);
        let on = |s: &State| {
            let entries = s.switcher_entries();
            let i = s.palette.switcher.as_ref().unwrap().selection(&entries);
            entries[i].target.clone()
        };
        let before = on(&s);
        s.unread.set_mentioned("41");
        answer(&mut s, sent(&mut rx), Ok(json!([mention("600", "41", "101", "hi")])), &mut tx);
        assert_eq!(s.switcher_entries()[0].section, Section::Mentions);
        assert_eq!(on(&s), before);
        // Typing starts over at the best match.
        typed(&mut s, "settings");
        assert_eq!(on(&s), s.switcher_entries()[0].target);
    }

    #[test]
    fn commands_are_found_by_name_or_other_words_and_run() {
        let (mut s, mut rx) = state();
        let mut tx = Tx::default();
        s.on_key(&ctrl('k'), &mut tx);
        answer(&mut s, sent(&mut rx), Err("HTTP 404".into()), &mut tx);
        assert_eq!(typed(&mut s, "attach"), [(Section::Commands, "Upload a file".to_owned())]);
        assert!(typed(&mut s, ">").iter().all(|(section, _)| *section == Section::Commands));
        assert!(!typed(&mut s, ">deafen").iter().any(|(_, l)| l == "Toggle deafen"), "not in a call");
        assert_eq!(typed(&mut s, ">settings")[0].1, "Settings");
        s.on_key(&key(Key::Enter, ""), &mut tx);
        assert!(s.palette.switcher.is_none() && s.settings_page() == Some(SettingsPage::Account));
    }
}
