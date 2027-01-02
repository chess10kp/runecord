//! Slash commands in the message box: the suggestion list and its keys, running a command,
//! `/gif`'s search, and what Discord reports back.

use super::*;
use crate::gif::Gif;
use crate::model::GuildRole;
use crate::slash::{
    self, Builtin, Choice, Command, CommandOption, Entity, IndexSource, InteractionUpdate, Picked,
    Place, SlashCommand,
};
use serde_json::{Value, json};
use std::ops::Range;
use std::time::Duration;

/// Suggestions listed at once.
const MAX_SUGGESTIONS: usize = 50;
/// Typing pause before an app is asked to autocomplete, or GIFs are searched, in seconds.
const TYPING_PAUSE: f64 = 0.3;
/// Discord reports failures within seconds; a command unheard of this long is given up on.
const COMMAND_TIMEOUT: f64 = 30.0;
const GIF_COLUMNS: usize = 4;
const GIF_TILE_HEIGHT: f32 = 90.0;

#[derive(Default)]
pub struct Slash {
    /// The gateway session interactions are sent from and reported back to.
    pub(super) session: Option<String>,
    indexes: HashMap<IndexSource, Index>,
    /// Servers whose roles were fetched for role options.
    roles_requested: HashSet<String>,
    /// The command picked from the list, as (id, path): settles same-named commands.
    chosen: Option<(String, String)>,
    picked: Vec<Picked>,
    /// The draft that `selected`, `moved` and `dismissed` belong to; an edit resets them.
    seen: String,
    selected: usize,
    moved: bool,
    dismissed: bool,
    autocomplete: Option<Autocomplete>,
    /// What `/gif` is showing.
    gifs: Option<GifSearch>,
    pending: Vec<Pending>,
    sequence: u64,
}

enum Index {
    Loading,
    Loaded(Vec<Arc<SlashCommand>>),
    Failed(String),
}

struct Autocomplete {
    command: Arc<SlashCommand>,
    option: usize,
    typed: String,
    /// When to ask, unless the text changes first.
    due: f64,
    /// Set once asked.
    nonce: Option<String>,
    loading: bool,
    choices: Vec<Choice>,
}

/// `/gif`'s search and its results.
#[derive(Default)]
struct GifSearch {
    /// The search the box asks for.
    query: String,
    /// When to search, unless the text changes first; None once asked.
    due: Option<f64>,
    /// The latest results and the search they answer, shown until newer ones arrive.
    found: Option<(String, Result<Vec<Gif>, String>)>,
    /// Decoded previews by URL, released along with the search.
    previews: HashMap<String, Image>,
}

impl GifSearch {
    fn results(&self) -> &[Gif] {
        match &self.found {
            Some((_, Ok(gifs))) => gifs,
            _ => &[],
        }
    }
}

/// A command sent but not yet confirmed, with what to put back if it fails.
struct Pending {
    nonce: String,
    id: Option<String>,
    channel: String,
    path: String,
    draft: String,
    chosen: Option<(String, String)>,
    picked: Vec<Picked>,
    files: Vec<PendingAttachment>,
    expires: f64,
}

pub struct Popup {
    /// The command whose arguments are being filled in.
    pub command: Option<Command>,
    /// The option under the caret.
    pub active: Option<usize>,
    pub items: Vec<Suggestion>,
    pub status: Option<String>,
}

/// What Enter does with a highlighted suggestion the user hasn't moved to.
#[derive(Clone, Copy)]
enum OnEnter {
    /// Takes it: a command, an application's suggestion, a value for an option just named or
    /// the next required option.
    Take,
    /// Takes it only when the command can't run as typed.
    Complete,
    /// Runs the command; Tab takes the suggestion.
    Run,
    /// Opens the favourite GIFs; Tab writes `/gif` for a search.
    OpenGifs,
}

#[derive(Clone)]
pub struct Suggestion {
    pub label: String,
    detail: String,
    /// The application, for commands.
    tag: String,
    replace: Range<usize>,
    insert: String,
    choose: Option<(String, String)>,
    pick: Option<Picked>,
    on_enter: OnEnter,
}

/// 0 for the exact command, 1 for a prefix of it, 2 for a match inside the name.
fn command_rank(query: &str, path: &str) -> Option<u8> {
    if starts_with_lower(path, query) {
        Some(u8::from(path.len() != query.len()))
    } else {
        contains_lower(path, query).then_some(2)
    }
}

/// Whether `draft` starts like a command: "/" and a command name.
fn names_command(draft: &str) -> bool {
    draft.strip_prefix('/').is_some_and(|rest| {
        let name = rest.split(char::is_whitespace).next().unwrap_or("");
        !name.is_empty()
            && name.chars().count() <= 32
            && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '\''))
    })
}

impl State {
    /// The server whose commands, members and channels apply to the open channel.
    fn command_guild(&self) -> Option<&str> {
        self.location.guild.as_deref().filter(|g| *g != DMS && *g != FRIENDS)
    }

    /// The indexes listing the open channel's commands, most specific first, and what kind of
    /// place it is.
    fn command_place(&self) -> Option<(Vec<IndexSource>, Place<'_>)> {
        let channel = self.current_channel()?;
        if channel.is_dm() {
            let recipient = channel.recipients.first().filter(|_| channel.kind == 1);
            let place = Place::Direct {
                recipient: recipient.map(|u| u.id.as_str()),
            };
            // A DM with a person has no commands of its own, only the account's apps.
            let mut sources = vec![IndexSource::User];
            if recipient.is_none_or(|u| u.bot) {
                sources.insert(0, IndexSource::Channel(channel.id.clone()));
            }
            Some((sources, place))
        } else {
            let guild = self.command_guild()?.to_owned();
            Some((
                vec![IndexSource::Guild(guild), IndexSource::User],
                Place::Server,
            ))
        }
    }

    fn app_commands(&self) -> Vec<&Arc<SlashCommand>> {
        self.context_commands(slash::TYPED)
    }

    /// The application commands of a kind we may use here, the server's (or conversation's)
    /// own first.
    pub(super) fn context_commands(&self, kind: u8) -> Vec<&Arc<SlashCommand>> {
        let Some((sources, place)) = self.command_place() else {
            return Vec::new();
        };
        let guild = self.command_guild();
        let channel = self.location.channel.as_deref().unwrap_or_default();
        let caller = guild.map(|guild| slash::Caller {
            guild,
            channel,
            roles: self.guilds.info(guild).map_or(&[], |i| i.my_roles.as_slice()),
            permissions: self.permissions(channel),
            adult_channel: self.current_channel().is_some_and(|c| c.nsfw),
        });
        let mut seen = HashSet::new();
        sources
            .iter()
            .filter_map(|source| match self.slash.indexes.get(source) {
                Some(Index::Loaded(commands)) => Some(commands),
                _ => None,
            })
            .flatten()
            .filter(|c| c.kind == kind && caller.as_ref().is_none_or(|by| c.allowed(by)))
            .filter(|c| c.usable_in(place) && seen.insert((c.id.as_str(), c.path.as_str())))
            .collect()
    }

    fn commands_loading(&self) -> bool {
        self.command_place().is_some_and(|(sources, _)| {
            sources
                .iter()
                .any(|s| matches!(self.slash.indexes.get(s), Some(Index::Loading)))
        })
    }

    /// Why the command list may be incomplete.
    fn index_status(&self) -> Option<String> {
        let (sources, _) = self.command_place()?;
        let mut status = None;
        for source in &sources {
            match self.slash.indexes.get(source) {
                Some(Index::Failed(e)) => return Some(tf!("Couldn't load commands: {e}", e = e)),
                None | Some(Index::Loading) => status = Some(tr("Loading commands…").to_owned()),
                Some(Index::Loaded(_)) => {}
            }
        }
        status
    }

    /// The command the box names, and where its arguments start. The one picked from the list
    /// wins; otherwise the longest path ("/a b" over "/a"), built-ins first.
    fn invoked(&self) -> Option<(Command, usize)> {
        let draft = &self.composing.draft().text;
        if !draft.starts_with('/') {
            return None;
        }
        let commands = self.app_commands();
        if let Some((id, path)) = &self.slash.chosen
            && let Some(start) = slash::arguments_start(draft, path)
            && let Some(c) = commands.iter().find(|c| c.id == *id && c.path == *path)
        {
            return Some((Command::App((*c).clone()), start));
        }
        let mut best: Option<(Command, usize)> = None;
        for builtin in Builtin::ALL {
            if let Some(start) = slash::arguments_start(draft, builtin.name()) {
                best = Some((Command::Builtin(builtin), start));
            }
        }
        for c in commands {
            if best.as_ref().is_none_or(|(b, _)| c.path.len() > b.path().len())
                && let Some(start) = slash::arguments_start(draft, &c.path)
            {
                best = Some((Command::App(c.clone()), start));
            }
        }
        best
    }

    /// The message box's suggestion list, while there is something to show and Escape hasn't
    /// closed it for this text.
    pub fn slash_popup(&self) -> Option<Popup> {
        let draft = &self.composing.draft().text;
        if !draft.starts_with('/')
            || (self.slash.dismissed && self.slash.seen == *draft)
            || !self.composer_available()
        {
            return None;
        }
        let popup = match self.invoked() {
            // Arguments start once the command is followed by a space.
            Some((command, start)) if start > 1 + command.path().len() => {
                self.argument_popup(command, start)
            }
            _ => self.command_popup()?,
        };
        (popup.command.is_some() || !popup.items.is_empty() || popup.status.is_some())
            .then_some(popup)
    }

    /// Commands matching what follows "/".
    fn command_popup(&self) -> Option<Popup> {
        let draft = &self.composing.draft().text;
        let query = &draft[1..];
        if query.starts_with(char::is_whitespace) || query.contains('\n') {
            return None;
        }
        let query = query.to_lowercase();
        let mut ranked: Vec<(u8, bool, Command)> = self
            .app_commands()
            .into_iter()
            .filter_map(|c| Some((command_rank(&query, &c.path)?, false, Command::App(c.clone()))))
            .chain(Builtin::ALL.into_iter().filter_map(|b| {
                Some((command_rank(&query, b.name())?, true, Command::Builtin(b)))
            }))
            .collect();
        ranked.sort_by(|a, b| (a.0, a.1, a.2.path()).cmp(&(b.0, b.1, b.2.path())));
        ranked.truncate(MAX_SUGGESTIONS);
        let items = ranked
            .into_iter()
            .map(|(_, _, command)| {
                let (detail, tag, insert, choose) = match &command {
                    Command::Builtin(b) => (
                        b.description(),
                        tr("Built-in").to_owned(),
                        format!("/{} ", b.name()),
                        None,
                    ),
                    Command::App(c) => (
                        c.description.clone(),
                        c.app_name.clone(),
                        // Go straight to the first value the command needs.
                        match c.options.first().filter(|o| o.required) {
                            Some(o) => format!("/{} {}:", c.path, o.name),
                            None => format!("/{} ", c.path),
                        },
                        Some((c.id.clone(), c.path.clone())),
                    ),
                };
                Suggestion {
                    label: format!("/{}", command.path()),
                    detail,
                    tag,
                    replace: 0..draft.len(),
                    insert,
                    choose,
                    pick: None,
                    on_enter: match command {
                        Command::Builtin(Builtin::Gif) => OnEnter::OpenGifs,
                        _ => OnEnter::Take,
                    },
                }
            })
            .collect();
        Some(Popup {
            command: None,
            active: None,
            items,
            status: self.index_status(),
        })
    }

    /// The caret, kept inside the arguments that start at `start`.
    fn caret(&self, start: usize) -> usize {
        let text = &self.composing.draft().text;
        text.floor_char_boundary(self.composing.draft().focus.clamp(start, text.len()))
    }

    /// Values or option names for the command being filled in.
    fn argument_popup(&self, command: Command, start: usize) -> Popup {
        let mut popup = Popup {
            command: None,
            active: None,
            items: Vec::new(),
            status: None,
        };
        let Command::App(c) = &command else {
            if matches!(command, Command::Builtin(Builtin::Gif)) {
                popup.status = self.gif_status(start);
            }
            popup.command = Some(command);
            return popup;
        };
        let draft = &self.composing.draft().text;
        let caret = self.caret(start);
        let args = slash::arguments(draft, start, &c.options);
        let word_start = draft[start..caret]
            .char_indices()
            .rev()
            .find(|(_, ch)| ch.is_whitespace())
            .map_or(start, |(i, ch)| start + i + ch.len_utf8());
        let mut offer_names = true;
        if let Some(arg) = args
            .iter()
            .find(|a| a.value.start <= caret && caret <= a.value.end)
        {
            popup.active = Some(arg.option);
            let option = &c.options[arg.option];
            let typed = draft[arg.value.start..caret].trim();
            let spaced = draft[..caret].ends_with(char::is_whitespace);
            if !(spaced && !typed.is_empty() && self.value_complete(option, typed)) {
                self.value_suggestions(&mut popup, c, arg.option, typed, arg.value.clone());
            }
            offer_names = popup.items.is_empty() && popup.status.is_none() && !typed.is_empty();
        }
        if offer_names {
            let word = draft[word_start..caret].to_lowercase();
            // A word inside a free-text value may well be text, not the start of a name.
            let in_text = !word.is_empty()
                && popup.active.is_some_and(|i| {
                    c.options[i].kind == slash::STRING && c.options[i].choices.is_empty()
                });
            for (i, option) in c.options.iter().enumerate() {
                // The word being typed doesn't count as filling the option it falls to.
                let taken = args.iter().any(|a| {
                    a.option == i && !(a.at == word_start && a.value.start == word_start)
                });
                if taken || !starts_with_lower(&option.name, &word) {
                    continue;
                }
                popup.items.push(Suggestion {
                    label: format!("{}:", option.name),
                    detail: if option.required {
                        tf!("{description} (required)", description = option.description)
                    } else {
                        option.description.clone()
                    },
                    tag: String::new(),
                    replace: word_start..caret,
                    insert: format!("{}:", option.name),
                    choose: None,
                    pick: None,
                    on_enter: if option.required && !in_text {
                        OnEnter::Take
                    } else {
                        OnEnter::Run
                    },
                });
            }
        }
        popup.command = Some(command);
        popup
    }

    /// Whether `typed` already stands for a value of `option`, ending its suggestions.
    fn value_complete(&self, option: &CommandOption, typed: &str) -> bool {
        if self
            .slash
            .picked
            .iter()
            .any(|p| p.option == option.name && p.shown == typed)
        {
            return true;
        }
        if option.autocomplete {
            return self
                .slash
                .autocomplete
                .as_ref()
                .is_some_and(|a| a.choices.iter().any(|c| c.name == typed));
        }
        match option.kind {
            slash::ATTACHMENT => self.composing.attachments().iter().any(|f| f.name == typed),
            _ => slash::option_value(option, typed, &[], || self.entities(option)).is_ok(),
        }
    }

    /// The values `typed` may be completed to.
    fn value_suggestions(
        &self,
        popup: &mut Popup,
        command: &SlashCommand,
        index: usize,
        typed: &str,
        value: Range<usize>,
    ) {
        let option = &command.options[index];
        let query = typed.to_lowercase();
        let wanted = query.strip_prefix(['@', '#']).unwrap_or(&query);
        // (text to write, detail, what it sends when the text alone wouldn't say)
        let mut found: Vec<(String, String, Option<Value>)> = Vec::new();
        let on_enter = if option.autocomplete || typed.is_empty() {
            OnEnter::Take
        } else {
            OnEnter::Complete
        };
        if option.autocomplete {
            if let Some(a) = self.slash.autocomplete.as_ref().filter(|a| {
                a.command.id == command.id && a.command.path == command.path && a.option == index
            }) {
                found.extend(
                    a.choices
                        .iter()
                        .map(|c| (c.name.clone(), String::new(), Some(c.value.clone()))),
                );
                if a.loading {
                    popup.status = Some(tr("Loading suggestions…").into());
                }
            }
        } else if !option.choices.is_empty() {
            found.extend(
                option
                    .choices
                    .iter()
                    .filter(|c| contains_lower(&c.name, &query))
                    .map(|c| (c.name.clone(), String::new(), Some(c.value.clone()))),
            );
        } else {
            match option.kind {
                slash::BOOLEAN => found.extend(
                    [(tr("True"), true), (tr("False"), false)]
                        .into_iter()
                        .filter(|(name, _)| starts_with_lower(name, &query))
                        .map(|(name, v)| (name.into(), String::new(), Some(v.into()))),
                ),
                slash::USER | slash::CHANNEL | slash::ROLE | slash::MENTIONABLE => found.extend(
                    self.entities(option)
                        .into_iter()
                        .filter(|e| e.names().any(|n| contains_lower(n, wanted)))
                        .map(|e| (e.shown, e.alias.unwrap_or_default(), Some(e.id.into()))),
                ),
                slash::ATTACHMENT => {
                    if self.composing.attachments().is_empty() {
                        popup.status = Some(tf!("Attach a file to fill in {name}", name = option.name));
                    }
                    found.extend(
                        self.composing
                            .attachments()
                            .iter()
                            .filter(|f| contains_lower(&f.name, &query))
                            .map(|f| (f.name.clone(), attachment_size(f.size), None)),
                    );
                }
                _ => {}
            }
        }
        // Prefix matches first, otherwise in their own order.
        found.sort_by_key(|(label, ..)| !starts_with_lower(label.trim_start_matches(['@', '#']), wanted));
        popup.items = found
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .map(|(label, detail, sends)| {
                let shown = label.trim().to_owned();
                Suggestion {
                    insert: format!("{shown} "),
                    pick: sends.map(|value| Picked {
                        option: option.name.clone(),
                        shown,
                        value,
                    }),
                    label,
                    detail,
                    tag: String::new(),
                    replace: value.clone(),
                    choose: None,
                    on_enter,
                }
            })
            .collect();
    }

    /// What a user, channel, role or mentionable option can name here.
    fn entities(&self, option: &CommandOption) -> Vec<Entity> {
        let mut out = Vec::new();
        if matches!(option.kind, slash::USER | slash::MENTIONABLE) {
            self.user_entities(&mut out);
        }
        if matches!(option.kind, slash::ROLE | slash::MENTIONABLE)
            && let Some(info) = self.command_guild().and_then(|g| self.guilds.info(g))
        {
            out.extend(info.roles.iter().map(|r| Entity {
                id: r.id.clone(),
                shown: if r.name.starts_with('@') {
                    r.name.clone()
                } else {
                    format!("@{}", r.name)
                },
                alias: None,
            }));
        }
        if option.kind == slash::CHANNEL {
            self.channel_entities(&option.channel_types, &mut out);
        }
        out
    }

    /// People known here: this DM's members, the server's member list, authors of loaded
    /// messages, friends (in DMs) and this account.
    fn user_entities(&self, out: &mut Vec<Entity>) {
        let direct = self.current_channel().filter(|c| c.is_dm());
        let members = self
            .command_guild()
            .and_then(|g| self.guilds.members(g))
            .into_iter()
            .flatten()
            .filter_map(|item| match item {
                MemberItem::Member { user, .. } => Some(user),
                MemberItem::Group { .. } => None,
            });
        let friends = direct
            .into_iter()
            .flat_map(|_| self.people.friend_users());
        let users = direct
            .into_iter()
            .flat_map(|c| &c.recipients)
            .chain(members)
            .chain(self.command_guild().and_then(|g| self.search.members.get(g)).into_iter().flat_map(|m| m.values()))
            .chain(self.current_messages().iter().map(|m| &m.author))
            .chain(friends)
            .chain(&self.session.me);
        let mut seen = HashSet::new();
        for user in users {
            if !user.username.is_empty() && seen.insert(user.id.as_str()) {
                out.push(Entity {
                    id: user.id.clone(),
                    shown: format!("@{}", user.username),
                    alias: Some(user.display())
                        .filter(|d| *d != user.username)
                        .map(str::to_owned),
                });
            }
        }
    }

    /// The server's channels (and loaded threads) of the types the option allows.
    fn channel_entities(&self, types: &[u8], out: &mut Vec<Entity>) {
        let Some(channels) = self.command_guild().and_then(|g| self.channels.get(g)) else {
            return;
        };
        let threads = channels.iter().flat_map(|c| self.thread_tools.active(&c.id));
        out.extend(
            channels
                .iter()
                .chain(threads)
                .filter(|c| types.is_empty() || types.contains(&c.kind))
                .map(|c| Entity {
                    id: c.id.clone(),
                    shown: format!("#{}", c.title_ref()),
                    alias: None,
                }),
        );
    }

    fn fill(&self, command: &SlashCommand, start: usize) -> Result<slash::Filled, String> {
        let names: Vec<&str> = self.composing.attachments().iter().map(|f| f.name.as_str()).collect();
        slash::read_options(
            command,
            &self.composing.draft().text,
            start,
            &self.slash.picked,
            |o| self.entities(o),
            &names,
        )
    }

    /// Writes a suggestion into the box.
    pub fn accept_suggestion(&mut self, suggestion: Suggestion, tx: &mut Tx) {
        self.composing
            .draft_mut()
            .set_selection(suggestion.replace.start, suggestion.replace.end);
        self.composing.draft_mut().insert(&suggestion.insert);
        if let Some(chosen) = suggestion.choose {
            self.slash.chosen = Some(chosen);
            self.slash.picked.clear();
        }
        if let Some(pick) = suggestion.pick {
            self.slash.picked.retain(|p| p.option != pick.option);
            self.slash.picked.push(pick);
        }
        tx.focus("composer", false);
        self.sync_commands(tx);
    }

    /// Enter or a click on a suggestion.
    fn choose_suggestion(&mut self, suggestion: Suggestion, tx: &mut Tx) {
        match suggestion.on_enter {
            OnEnter::OpenGifs => self.open_favorite_gifs(tx),
            _ => self.accept_suggestion(suggestion, tx),
        }
    }

    /// The highlighted row or tile among `count`; an edit starts over at the first.
    fn selection(&self, count: usize) -> usize {
        if self.slash.seen == self.composing.draft().text {
            self.slash.selected.min(count.saturating_sub(1))
        } else {
            0
        }
    }

    /// Highlights row or tile `next` of the list on screen.
    fn select(&mut self, next: usize, tx: &mut Tx) {
        self.slash.seen.clone_from(&self.composing.draft().text);
        self.slash.selected = next;
        self.slash.moved = true;
        self.slash.dismissed = false;
        tx.scroll_into_view(format!("slash-{next}"));
    }

    /// Keys the suggestion list takes before the message box does.
    pub(super) fn slash_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.composing.draft().focused
            || self.people.profile().is_some()
            || ev.mods.cmd
            || ev.mods.alt
            || (ev.mods.shift && ev.key != Key::Tab)
            || !matches!(
                ev.key,
                Key::Up | Key::Down | Key::Left | Key::Right | Key::Tab | Key::Enter | Key::Escape
            )
        {
            return false;
        }
        let Some(mut popup) = self.slash_popup() else {
            return false;
        };
        // Enter in the GIF grid sends the box, which posts the highlighted GIF.
        if matches!(popup.command, Some(Command::Builtin(Builtin::Gif)))
            && !matches!(ev.key, Key::Enter | Key::Escape)
        {
            return self.gif_key(ev, tx);
        }
        if ev.mods.shift {
            return false;
        }
        let count = popup.items.len();
        let selected = self.selection(count);
        let moved = self.slash.seen == self.composing.draft().text && self.slash.moved;
        match ev.key {
            Key::Escape => {
                self.slash.seen.clone_from(&self.composing.draft().text);
                self.slash.dismissed = true;
            }
            Key::Up | Key::Down if count > 0 => {
                let next = if ev.key == Key::Down {
                    (selected + 1) % count
                } else {
                    (selected + count - 1) % count
                };
                self.select(next, tx);
            }
            Key::Tab if count > 0 => {
                self.accept_suggestion(popup.items.swap_remove(selected), tx)
            }
            Key::Enter
                if count > 0
                    && (moved
                        || match popup.items[selected].on_enter {
                            OnEnter::Take | OnEnter::OpenGifs => true,
                            OnEnter::Complete => matches!(
                                self.invoked(),
                                Some((Command::App(c), start)) if self.fill(&c, start).is_err()
                            ),
                            OnEnter::Run => false,
                        }) =>
            {
                self.choose_suggestion(popup.items.swap_remove(selected), tx)
            }
            _ => return false,
        }
        true
    }

    /// Arrow and Tab keys over the GIF grid. Left and Right still edit the search until another
    /// key has picked a tile.
    fn gif_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let count = self.slash.gifs.as_ref().map_or(0, |g| g.results().len());
        if count == 0 {
            return false;
        }
        let selected = self.selection(count);
        let moved = self.slash.seen == self.composing.draft().text && self.slash.moved;
        let next = match ev.key {
            Key::Tab if ev.mods.shift => (selected + count - 1) % count,
            Key::Tab => (selected + 1) % count,
            Key::Left if moved => selected.saturating_sub(1),
            Key::Right if moved => (selected + 1).min(count - 1),
            Key::Up => selected.checked_sub(GIF_COLUMNS).unwrap_or(selected),
            Key::Down if selected + GIF_COLUMNS < count => selected + GIF_COLUMNS,
            Key::Down => selected,
            _ => return false,
        };
        self.select(next, tx);
        true
    }

    /// Why `/gif` has no result to send yet, or the grid is behind the text.
    fn gif_status(&self, start: usize) -> Option<String> {
        let query = &self.composing.draft().text[start..].trim();
        if query.is_empty() {
            return Some(tr("Press Enter for your favorites, or type a search.").into());
        }
        match self.slash.gifs.as_ref().and_then(|g| g.found.as_ref()) {
            Some((answered, found)) if answered == query => match found {
                Ok(gifs) if gifs.is_empty() => Some(tr("No GIFs found.").into()),
                Ok(_) => None,
                Err(e) => Some(tf!("GIF search failed: {e}", e = e)),
            },
            _ => Some(tr("Searching…").into()),
        }
    }

    /// Searches for what `/gif` names once typing pauses.
    fn sync_gifs(&mut self, tx: &mut Tx) {
        let start = match self.invoked() {
            Some((Command::Builtin(Builtin::Gif), start)) => start,
            _ => {
                self.slash.gifs = None;
                return;
            }
        };
        let query = self.composing.draft().text[start..].trim();
        if query.is_empty() {
            self.slash.gifs = None;
            return;
        }
        let gifs = self.slash.gifs.get_or_insert_with(GifSearch::default);
        if gifs.query != query {
            query.clone_into(&mut gifs.query);
            let answered = matches!(&gifs.found, Some((q, Ok(_))) if q == query);
            gifs.due = (!answered).then_some(self.now + TYPING_PAUSE);
        }
        let Some(due) = gifs.due else {
            return;
        };
        if self.now < due {
            tx.wake_after(Duration::from_secs_f64(due - self.now));
            return;
        }
        gifs.due = None;
        let query = gifs.query.clone();
        self.cmd(Cmd::GifSearch(query));
    }

    pub(super) fn apply_gifs(&mut self, query: String, result: Result<Vec<Gif>, String>) {
        let Some(gifs) = &mut self.slash.gifs else {
            return;
        };
        if gifs.query != query {
            return;
        }
        let listed = result.as_deref().unwrap_or_default();
        gifs.previews
            .retain(|url, _| listed.iter().any(|g| g.preview == *url));
        let missing: Vec<String> = listed
            .iter()
            .filter(|g| !gifs.previews.contains_key(&g.preview))
            .map(|g| g.preview.clone())
            .collect();
        gifs.due = None;
        gifs.found = Some((query, result));
        // The highlight starts over on new results.
        self.slash.selected = 0;
        self.slash.moved = false;
        for url in missing {
            self.cmd(Cmd::GifPreview(url));
        }
    }

    pub(super) fn apply_gif_preview(&mut self, url: String, bytes: Option<Arc<[u8]>>) {
        let (Some(bytes), Some(cache), Some(gifs)) = (bytes, &self.assets.cache, &mut self.slash.gifs)
        else {
            return;
        };
        if gifs.results().iter().any(|g| g.preview == url) {
            let image = cache.load_scaled_with_limits(bytes, 200.0, 2.0, GIF_DECODE_LIMITS);
            gifs.previews.insert(url, image);
        }
    }

    pub(super) fn gif_previews(&self) -> impl Iterator<Item = &Image> {
        self.slash.gifs.iter().flat_map(|g| g.previews.values())
    }

    /// Posts the highlighted `/gif` result, or says why there's none to post yet. Without a
    /// search, opens the favourites.
    fn send_picked_gif(&mut self, start: usize, tx: &mut Tx) {
        if self.composing.draft().text[start..].trim().is_empty() {
            self.open_favorite_gifs(tx);
            return;
        }
        // Enter on a closed grid brings it back rather than sending something unseen.
        if self.slash.dismissed && self.slash.seen == self.composing.draft().text {
            self.slash.dismissed = false;
            return;
        }
        if let Some(status) = self.gif_status(start) {
            self.overlays.notice = Some(status);
            return;
        }
        let Some(gifs) = &self.slash.gifs else {
            return;
        };
        let results = gifs.results();
        if let Some(gif) = results.get(self.selection(results.len())) {
            let url = gif.url.clone();
            self.send_gif(url, tx);
        }
    }

    /// Posts a GIF's link on its own; attached files stay in the box.
    pub fn send_gif(&mut self, url: String, tx: &mut Tx) {
        if !self.can_send() || self.is_read_only_channel() {
            return;
        }
        self.overlays.notice = None;
        self.slash.gifs = None;
        self.post_message(url, Vec::new(), tx);
    }

    /// The application command being filled in, the option under the caret and its text so far.
    fn caret_argument(&self) -> Option<(Arc<SlashCommand>, usize, String)> {
        let (Command::App(c), start) = self.invoked()? else {
            return None;
        };
        if start <= 1 + c.path.len() {
            return None;
        }
        let caret = self.caret(start);
        let arg = slash::arguments(&self.composing.draft().text, start, &c.options)
            .into_iter()
            .find(|a| a.value.start <= caret && caret <= a.value.end)?;
        let typed = self.composing.draft().text[arg.value.start..caret].trim().to_owned();
        Some((c, arg.option, typed))
    }

    /// Fetches what the command in the box needs and keeps autocomplete and GIF search up to
    /// date. Cheap when the box holds no command.
    pub fn sync_commands(&mut self, tx: &mut Tx) {
        if !self.composing.draft().text.starts_with('/') {
            self.slash.chosen = None;
            self.slash.picked.clear();
            self.slash.autocomplete = None;
            self.slash.gifs = None;
            // A failed list is fetched again the next time "/" is typed.
            self.slash
                .indexes
                .retain(|_, index| !matches!(index, Index::Failed(_)));
            return;
        }
        if !self.composer_available() {
            return;
        }
        self.load_commands();
        self.sync_gifs(tx);
        let Some((command, option, typed)) = self.caret_argument() else {
            self.slash.autocomplete = None;
            return;
        };
        let spec = &command.options[option];
        if matches!(spec.kind, slash::USER | slash::MENTIONABLE) {
            // Members who aren't loaded yet are found by name.
            self.look_up_members(&typed.trim_start_matches('@').to_lowercase());
        }
        if matches!(spec.kind, slash::ROLE | slash::MENTIONABLE)
            && let Some(guild) = self.command_guild().map(str::to_owned)
            && self.guilds.info(&guild).is_none_or(|g| g.roles.is_empty())
            && self.slash.roles_requested.insert(guild.clone())
        {
            self.cmd(Cmd::GuildRoles(guild));
        }
        if !spec.autocomplete
            || self
                .slash
                .picked
                .iter()
                .any(|p| p.option == spec.name && p.shown == typed)
        {
            self.slash.autocomplete = None;
            return;
        }
        let same = |a: &Autocomplete| {
            a.command.id == command.id && a.command.path == command.path && a.option == option
        };
        if !self
            .slash
            .autocomplete
            .as_ref()
            .is_some_and(|a| same(a) && a.typed == typed)
        {
            // Keep showing the last choices while the new ones load.
            let choices = self
                .slash
                .autocomplete
                .take()
                .filter(same)
                .map_or_else(Vec::new, |a| a.choices);
            self.slash.autocomplete = Some(Autocomplete {
                command: command.clone(),
                option,
                typed,
                due: self.now + TYPING_PAUSE,
                nonce: None,
                loading: true,
                choices,
            });
        }
        let Some(a) = &self.slash.autocomplete else {
            return;
        };
        if a.nonce.is_some() {
            return;
        }
        if self.now < a.due {
            tx.wake_after(Duration::from_secs_f64(a.due - self.now));
            return;
        }
        self.send_autocomplete();
    }

    fn send_autocomplete(&mut self) {
        let Some(a) = &self.slash.autocomplete else {
            return;
        };
        let (command, option, typed) = (a.command.clone(), a.option, a.typed.clone());
        let (Some(channel), Some(session), Some((_, start))) = (
            self.location.channel.clone(),
            self.slash.session.clone(),
            self.invoked(),
        ) else {
            return;
        };
        let options = slash::autocomplete_options(
            &command,
            &self.composing.draft().text,
            start,
            &self.slash.picked,
            |o| self.entities(o),
            option,
            &typed,
        );
        let data = command.data(options, &[]);
        let nonce = self.send_interaction(
            slash::AUTOCOMPLETE,
            &command,
            data,
            Vec::new(),
            channel,
            session,
        );
        if let Some(a) = &mut self.slash.autocomplete {
            a.nonce = Some(nonce);
        }
    }

    /// Fetches the command lists used here, once each.
    pub(super) fn load_commands(&mut self) {
        for source in self.command_place().map_or(Vec::new(), |(sources, _)| sources) {
            if !self.slash.indexes.contains_key(&source) {
                self.cmd(Cmd::CommandIndex(source.clone()));
                self.slash.indexes.insert(source, Index::Loading);
            }
        }
    }

    /// Whether a command list used here hasn't arrived.
    pub(super) fn commands_unknown(&self) -> bool {
        self.command_place().is_some_and(|(sources, _)| {
            sources.iter().any(|s| matches!(self.slash.indexes.get(s), None | Some(Index::Loading)))
        })
    }

    pub(super) fn next_interaction_nonce(&mut self) -> String {
        self.slash.sequence += 1;
        slash::nonce(chrono::Utc::now().timestamp_millis(), self.slash.sequence)
    }

    /// Sends an interaction with `command` from `channel`, returning its nonce.
    fn send_interaction(
        &mut self,
        kind: u8,
        command: &SlashCommand,
        data: Value,
        files: Vec<UploadFile>,
        channel: String,
        session: String,
    ) -> String {
        let nonce = self.next_interaction_nonce();
        let mut payload = json!({
            "type": kind,
            "application_id": command.application_id,
            "channel_id": channel,
            "session_id": session,
            "data": data,
            "nonce": nonce,
            "analytics_location": "slash_ui",
        });
        if let Some(guild) = self.command_guild() {
            payload["guild_id"] = guild.into();
        }
        let caps = self.upload_limits();
        let (max_file_bytes, max_total_bytes) = (caps.file_bytes(), caps.total_bytes());
        self.cmd(Cmd::Interaction {
            payload,
            files,
            nonce: nonce.clone(),
            max_file_bytes,
            max_total_bytes,
        });
        nonce
    }

    /// What sending the box posts as a message: its text, rewritten by a built-in command. None
    /// when it was handled here: an application command ran, or a notice says why not.
    pub(super) fn message_or_command(&mut self, tx: &mut Tx) -> Option<String> {
        self.sync_commands(tx);
        match self.invoked() {
            // Posts on its own, without the box's files.
            Some((Command::Builtin(Builtin::Gif), start)) => {
                self.send_picked_gif(start, tx);
                None
            }
            Some((Command::Builtin(builtin), start)) => {
                // Nothing before `start` can be a mention, so it is the same place in both.
                let content = builtin.apply(&composing::written(self.composing.draft())[start..]);
                if content.is_none() {
                    self.overlays.notice = Some(tf!("/{command} needs some text", command = builtin.name()));
                }
                content
            }
            Some((Command::App(command), start)) => {
                self.run_command(command, start, tx);
                None
            }
            // Don't post a command as text just because its list hasn't arrived.
            None if self.commands_loading() && names_command(&self.composing.draft().text) => {
                self.overlays.notice = Some(tr("Commands are still loading; send again in a moment.").into());
                None
            }
            None => Some(composing::written(self.composing.draft()).trim().to_owned()),
        }
    }

    /// Runs the application command in the box. Problems leave it there with a notice.
    fn run_command(&mut self, command: Arc<SlashCommand>, start: usize, tx: &mut Tx) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        let filled = match self.fill(&command, start) {
            Ok(filled) => filled,
            Err(problem) => {
                self.overlays.notice = Some(format!("/{}: {problem}", command.path));
                return;
            }
        };
        let Some(session) = self.slash.session.clone() else {
            self.overlays.notice = Some(tr("Still connecting to Discord; send again in a moment.").into());
            return;
        };
        // Only the files the command names leave the box.
        let files = self.composing.take_attachments(&filled.files);
        let uploads = files
            .iter()
            .map(|f| UploadFile {
                source: f.source.clone(),
                filename: f.name.clone(),
                content_type: f.content_type.clone(),
            })
            .collect();
        let names: Vec<String> = files.iter().map(|f| f.name.clone()).collect();
        let data = command.data(filled.options, &names);
        let nonce = self.send_interaction(
            slash::RUN,
            &command,
            data,
            uploads,
            channel.clone(),
            session,
        );
        self.overlays.notice = None;
        self.slash.autocomplete = None;
        self.slash.pending.push(Pending {
            nonce,
            id: None,
            channel,
            path: command.path.clone(),
            draft: self.composing.draft().text.clone(),
            chosen: self.slash.chosen.take(),
            picked: std::mem::take(&mut self.slash.picked),
            files,
            expires: self.now + COMMAND_TIMEOUT,
        });
        self.composing.draft_mut().clear();
        tx.wake_after(Duration::from_secs_f64(COMMAND_TIMEOUT));
        self.scroll_to_newest(tx);
    }

    /// "Running /ping…" while a command sent from the open channel is unconfirmed.
    pub(super) fn command_status(&self) -> Option<String> {
        let p = self
            .slash
            .pending
            .iter()
            .find(|p| Some(&p.channel) == self.location.channel.as_ref())?;
        Some(tf!("Running /{path}…", path = p.path))
    }

    fn take_pending(&mut self, id: &Option<String>, nonce: &Option<String>) -> Option<Pending> {
        let at = self.slash.pending.iter().position(|p| {
            nonce.as_ref() == Some(&p.nonce) || (id.is_some() && p.id == *id)
        })?;
        Some(self.slash.pending.remove(at))
    }

    pub(super) fn apply_interaction(&mut self, update: InteractionUpdate) {
        match update {
            InteractionUpdate::Created { id, nonce } => {
                if let Some(p) = self.slash.pending.iter_mut().find(|p| p.nonce == nonce) {
                    p.id = Some(id);
                }
            }
            InteractionUpdate::Succeeded { id, nonce } => {
                self.take_pending(&id, &nonce);
            }
            InteractionUpdate::Failed { id, nonce, reason } => {
                if let Some(a) = &mut self.slash.autocomplete
                    && a.nonce.is_some()
                    && a.nonce == nonce
                {
                    a.loading = false;
                } else if let Some(p) = self.take_pending(&id, &nonce) {
                    self.overlays.notice = Some(tf!("/{command} failed: {reason}", command = p.path, reason = reason));
                    // Back into the box to try again, unless something else is there now.
                    if self.composing.draft().text.is_empty() && self.location.channel.as_ref() == Some(&p.channel) {
                        self.composing.draft_mut().insert(&p.draft);
                        self.slash.chosen = p.chosen;
                        self.slash.picked = p.picked;
                        self.composing.restore_attachments(p.files);
                    }
                }
            }
            InteractionUpdate::Form { id, nonce } => {
                // The form itself opens from its dispatch.
                self.take_pending(&id, &nonce);
            }
            InteractionUpdate::Choices { nonce, choices } => {
                if let Some(a) = &mut self.slash.autocomplete
                    && a.nonce.as_ref() == Some(&nonce)
                {
                    a.choices = choices;
                    a.loading = false;
                }
            }
        }
    }

    /// Gives up on commands Discord never reported back on. Returns whether one was dropped.
    pub(super) fn expire_commands(&mut self, tx: &mut Tx) -> bool {
        let now = self.now;
        let before = self.slash.pending.len();
        if let Some(p) = self.slash.pending.iter().find(|p| p.expires <= now) {
            self.overlays.notice = Some(tf!("/{command}: Discord never said whether it ran", command = p.path));
        }
        self.slash.pending.retain(|p| p.expires > now);
        if let Some(next) = self.slash.pending.iter().map(|p| p.expires).reduce(f64::min) {
            tx.wake_after(Duration::from_secs_f64(next - now));
        }
        before != self.slash.pending.len()
    }

    pub(super) fn apply_command_index(
        &mut self,
        source: IndexSource,
        result: Result<Vec<Arc<SlashCommand>>, String>,
    ) {
        let index = match result {
            Ok(commands) => Index::Loaded(commands),
            Err(e) => Index::Failed(e),
        };
        self.slash.indexes.insert(source, index);
    }

    pub(super) fn drop_command_index(&mut self, guild: &str) {
        self.slash
            .indexes
            .remove(&IndexSource::Guild(guild.to_owned()));
    }

    pub(super) fn apply_roles(&mut self, guild: String, result: Result<Vec<GuildRole>, String>) {
        match result {
            Ok(roles) => self.guilds.info_entry(guild).roles = roles,
            Err(e) => self.overlays.notice = Some(tf!("Couldn't load roles: {e}", e = e)),
        }
    }

    /// Fetches command lists and roles again when next needed.
    pub(super) fn forget_commands(&mut self) {
        self.slash.indexes.clear();
        self.slash.roles_requested.clear();
    }
}

impl State {
    /// The command suggestion the arrow keys are on while the message box keeps the keyboard.
    pub(super) fn active_command(&self) -> Option<String> {
        let popup = self.slash_popup()?;
        let gifs = self.slash.gifs.as_ref().filter(|_| matches!(popup.command, Some(Command::Builtin(Builtin::Gif))));
        let count = gifs.map_or(popup.items.len(), |g| g.results().len());
        (count > 0).then(|| format!("slash-{}", self.selection(count)))
    }
}

/// The suggestion list above the message box, at most `max_h` tall.
pub(super) fn popup_view(s: &State, p: &Pal, max_h: f32) -> Option<El> {
    let popup = s.slash_popup()?;
    let grid = match (&popup.command, &s.slash.gifs) {
        (Some(Command::Builtin(Builtin::Gif)), Some(gifs)) if !gifs.results().is_empty() => {
            Some(gifs)
        }
        _ => None,
    };
    let selected = s.selection(popup.items.len());
    let mut list = col().w_full().padding(sc(6.0)).gap(sc(2.0));
    list = list.child(match &popup.command {
        Some(command) => signature(command, popup.active, p),
        None => col().w_full().px(sc(8.0)).py(sc(4.0)).child(
            text(tr("Commands"))
                .font(style(12.0, 700.0))
                .color(p.muted),
        ),
    });
    for (i, item) in popup.items.into_iter().enumerate() {
        let accept = item.clone();
        list = list.child(
            row()
                .key(format!("slash-{i}"))
                .role("option")
                .label(if item.detail.is_empty() { item.label.clone() } else { format!("{}, {}", item.label, item.detail) })
                .a11y_selected(i == selected)
                .w_full()
                .h(sc(32.0))
                .px(sc(8.0))
                .gap(sc(10.0))
                .center_y()
                .radius(sc(4.0))
                .chosen(i == selected, p)
                .child(text(item.label).font(style(14.0, 600.0)).color(p.text))
                .child(
                    text(item.detail)
                        .font(style(13.0, 400.0))
                        .color(p.muted)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .max_lines(1),
                )
                .child(text(item.tag).font(style(12.0, 500.0)).color(p.muted))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.choose_suggestion(accept.clone(), tx)
                }),
        );
    }
    if let Some(status) = popup.status {
        list = list.child(
            text(status)
                .font(style(13.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0))
                .w_full()
                .wrap(),
        );
    }
    if let Some(gifs) = grid {
        list = list.child(gif_grid(gifs, s.selection(gifs.results().len()), p));
    }
    Some(
        col()
            .key("slash-popup")
            .role("listbox")
            .label(tr("Suggestions"))
            .w_full()
            .max_h(sc(if grid.is_some() { 380.0 } else { 300.0 }).min(max_h))
            .radius(sc(8.0))
            .fill(p.side)
            .border(1.0, p.hover)
            .scroll(ScrollSpec::default())
            .child(list)
            .slim_bar(p),
    )
}

/// `/gif`'s results. Click one, or pick it with the keys and press Enter.
fn gif_grid(search: &GifSearch, selected: usize, p: &Pal) -> El {
    let mut grid = col().w_full().gap(sc(6.0));
    // Zero width plus equal growth gives every tile the same share of the row.
    let cell = || el().w(sc(0.0)).grow(1.0).min_w(0.0);
    for (row_index, tiles) in search.results().chunks(GIF_COLUMNS).enumerate() {
        let mut line = row().w_full().gap(sc(6.0));
        for (column, gif) in tiles.iter().enumerate() {
            let i = row_index * GIF_COLUMNS + column;
            // A picture paints over its own border, so the highlight is a frame around it.
            let mut picture = el().w_full().h(sc(GIF_TILE_HEIGHT)).radius(sc(4.0)).fill(p.input);
            if let Some(image) = search.previews.get(&gif.preview) {
                picture = picture.pixels_fit(image.pixels(), SurfaceFit::Fill);
            }
            let url = gif.url.clone();
            line = line.child(
                cell()
                    .key(format!("slash-{i}"))
                    .role("option")
                    .label(tf!("GIF {i1}", i1 = i + 1))
                    .a11y_selected(i == selected)
                    .padding(sc(3.0))
                    .radius(sc(6.0))
                    .fill(if i == selected {
                        p.link
                    } else {
                        Color::TRANSPARENT
                    })
                    .reacts(if i == selected { p.link } else { p.hover })
                    .child(picture)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.send_gif(url.clone(), tx)),
            );
        }
        // A short last row keeps the tile width.
        for _ in tiles.len()..GIF_COLUMNS {
            line = line.child(cell());
        }
        grid = grid.child(line);
    }
    grid
}

/// "/ban user* reason" with the option being filled highlighted, then what it is for.
fn signature(command: &Command, active: Option<usize>, p: &Pal) -> El {
    let mut line = format!("/{}", command.path());
    let mut spans = vec![Span::new(0, line.len()).bold().color(p.text)];
    let about = match command {
        Command::Builtin(b) => b.description(),
        Command::App(c) => {
            for (i, option) in c.options.iter().enumerate() {
                line.push(' ');
                let start = line.len();
                line.push_str(&option.name);
                if option.required {
                    line.push('*');
                }
                if active == Some(i) {
                    spans.push(Span::new(start, line.len()).bold().color(p.link));
                }
            }
            match active.and_then(|i| c.options.get(i)) {
                Some(option) => format!("{}: {}", option.name, option.description),
                None => format!("{} · {}", c.description, c.app_name),
            }
        }
    };
    col()
        .w_full()
        .px(sc(8.0))
        .py(sc(4.0))
        .gap(sc(2.0))
        .child(
            rich(line, spans)
                .font(style(14.0, 500.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        )
        .child(
            text(about)
                .font(style(12.0, 400.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        )
}

#[cfg(test)]
mod tests {
    use super::super::{demo_commands, demo_gif, demo_png, demo_user, scene_main, scene_slash, tests::settle};
    use super::*;
    use crate::slash::parse_index;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// #general with the demo commands listed, a gateway session and a focused, empty box.
    fn ready() -> (State, UnboundedReceiver<Cmd>) {
        let (cmds, rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State::default();
        scene_slash(&mut s);
        s.composing.draft_mut().clear();
        s.composing.draft_mut().focused = true;
        s.slash.session = Some("sess".into());
        s.session.worker = Some(Handle { cmds, events });
        (s, rx)
    }

    fn list(s: &mut State, index: Value) {
        let source = IndexSource::Guild("100".into());
        let result = Ok(parse_index(index));
        s.apply(Event::CommandIndex { source, result }, &mut Tx::default());
    }

    fn type_text(s: &mut State, text: &str) {
        s.composing.draft_mut().insert(text);
        s.sync_commands(&mut Tx::default());
    }

    /// A key as the window routes it: shortcuts first, then the box's own submit.
    fn press(s: &mut State, key: Key) {
        let mut tx = Tx::default();
        let ev = KeyEvent {
            key: key.clone(),
            mods: rune::Mods::default(),
        };
        if !s.on_key(&ev, &mut tx) && key == Key::Enter {
            s.send_draft(&mut tx);
        }
    }

    fn labels(s: &State) -> Vec<String> {
        s.slash_popup()
            .map_or_else(Vec::new, |p| p.items.into_iter().map(|i| i.label).collect())
    }

    fn interaction(sent: &mut UnboundedReceiver<Cmd>) -> (Value, Vec<UploadFile>) {
        loop {
            match sent.try_recv() {
                Ok(Cmd::Interaction { payload, files, .. }) => return (payload, files),
                // A member lookup for what was typed.
                Ok(Cmd::Gateway(_)) => {}
                _ => panic!("no interaction was sent"),
            }
        }
    }

    fn update(s: &mut State, update: InteractionUpdate) {
        s.apply(Event::Interaction(update), &mut Tx::default());
    }

    #[test]
    fn picking_a_command_and_a_member_runs_it_and_a_failure_puts_it_back() {
        let (mut s, mut sent) = ready();
        type_text(&mut s, "/ba");
        assert_eq!(labels(&s), ["/ban"]);
        press(&mut s, Key::Enter);
        assert_eq!(&s.composing.draft().text, "/ban user:");
        assert_eq!(labels(&s), ["@ann", "@bob", "@cleo"]);
        type_text(&mut s, "bo");
        press(&mut s, Key::Enter);
        assert_eq!(&s.composing.draft().text, "/ban user:@bob ");
        assert_eq!(labels(&s), ["reason:"]);
        // Nothing required is missing, so Enter runs it.
        press(&mut s, Key::Enter);

        let (payload, _) = interaction(&mut sent);
        assert_eq!(payload["type"], 2);
        assert_eq!(
            (&payload["guild_id"], &payload["channel_id"], &payload["session_id"]),
            (&json!("100"), &json!("20"), &json!("sess"))
        );
        assert_eq!(payload["application_id"], "500");
        assert_eq!(payload["data"]["id"], "501");
        assert_eq!(payload["data"]["application_command"]["name"], "ban");
        assert_eq!(
            payload["data"]["options"],
            json!([{"type": 6, "name": "user", "value": "9"}])
        );
        assert_eq!(&s.composing.draft().text, "");
        assert_eq!(s.command_status().as_deref(), Some("Running /ban…"));

        let nonce = payload["nonce"].as_str().map(str::to_owned);
        update(&mut s, InteractionUpdate::Failed { id: None, nonce, reason: "nope".into() });
        assert_eq!(&s.composing.draft().text, "/ban user:@bob ");
        assert_eq!(s.overlays.notice.as_deref(), Some("/ban failed: nope"));
        assert_eq!(s.command_status(), None);
        press(&mut s, Key::Enter);
        let (retry, _) = interaction(&mut sent);
        assert_eq!(retry["data"]["options"][0]["value"], "9");
        // Success is matched by the interaction id when Discord omits the nonce.
        let nonce = retry["nonce"].as_str().unwrap_or_default().to_owned();
        update(&mut s, InteractionUpdate::Created { id: "77".into(), nonce });
        update(&mut s, InteractionUpdate::Succeeded { id: Some("77".into()), nonce: None });
        assert_eq!(s.command_status(), None);
    }

    #[test]
    fn only_complete_commands_leave_the_box() {
        let (mut s, mut sent) = ready();
        // "us" looks like the start of "user:", but it is part of the reason.
        type_text(&mut s, "/ban reason:he hurt us");
        assert_eq!(labels(&s), ["user:"]);
        press(&mut s, Key::Enter);
        assert_eq!(&s.composing.draft().text, "/ban reason:he hurt us");
        assert_eq!(s.overlays.notice.as_deref(), Some("/ban: user is required"));
        assert!(sent.try_recv().is_err());

        // Enter reports a bad value rather than adding an optional argument.
        list(
            &mut s,
            json!({"application_commands": [{"id": "1", "application_id": "2", "version": "3", "name": "roll",
                "options": [{"type": 4, "name": "sides", "max_value": 100}, {"type": 4, "name": "times"}]}]}),
        );
        s.composing.draft_mut().clear();
        type_text(&mut s, "/roll sides:500 ");
        assert_eq!(labels(&s), ["times:"]);
        press(&mut s, Key::Enter);
        assert_eq!(&s.composing.draft().text, "/roll sides:500 ");
        assert_eq!(s.overlays.notice.as_deref(), Some("/roll: sides must be at most 100"));

        for (typed, posted) in [("/shrug hi", "hi ¯\\_(ツ)_/¯"), ("/etc/passwd", "/etc/passwd")] {
            s.composing.draft_mut().clear();
            type_text(&mut s, typed);
            press(&mut s, Key::Enter);
            assert!(
                matches!(sent.try_recv(), Ok(Cmd::Send { content, .. }) if content == posted),
                "{typed}"
            );
        }

        // A command typed before its list arrives is kept, not posted as text.
        s.composing.draft_mut().clear();
        s.drop_command_index("100");
        type_text(&mut s, "/kick @bob");
        press(&mut s, Key::Enter);
        assert_eq!(&s.composing.draft().text, "/kick @bob");
        assert!(s.overlays.notice.as_deref().is_some_and(|n| n.contains("still loading")));
        assert!(matches!(sent.try_recv(), Ok(Cmd::CommandIndex(IndexSource::Guild(g))) if g == "100"));
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn autocomplete_asks_after_a_pause_and_sends_the_picked_value() {
        let (mut s, mut sent) = ready();
        list(
            &mut s,
            json!({"application_commands": [{"id": "701", "application_id": "700", "version": "1",
                "name": "weather", "options": [{"type": 3, "name": "city", "required": true, "autocomplete": true}]}]}),
        );
        type_text(&mut s, "/weather city:par");
        assert!(sent.try_recv().is_err(), "waits for a pause in typing");
        s.tick(s.now + 1.0, &mut Tx::default());
        let (ask, _) = interaction(&mut sent);
        assert_eq!(ask["type"], 4);
        assert_eq!(
            ask["data"]["options"],
            json!([{"type": 3, "name": "city", "value": "par", "focused": true}])
        );
        let nonce = ask["nonce"].as_str().unwrap_or_default().to_owned();
        let choices = vec![Choice { name: "Paris, FR".into(), value: json!("fr-par") }];
        update(&mut s, InteractionUpdate::Choices { nonce, choices });
        assert_eq!(labels(&s), ["Paris, FR"]);
        press(&mut s, Key::Enter);
        assert_eq!(&s.composing.draft().text, "/weather city:Paris, FR ");
        press(&mut s, Key::Enter);
        let (run, _) = interaction(&mut sent);
        assert_eq!(run["type"], 2);
        assert_eq!(run["data"]["options"][0]["value"], "fr-par");
    }

    #[test]
    fn a_failed_upload_command_gives_the_file_back() {
        let (mut s, mut sent) = ready();
        list(
            &mut s,
            json!({"application_commands": [{"id": "1", "application_id": "2", "version": "3",
                "name": "up", "options": [{"type": 11, "name": "file", "required": true}]}]}),
        );
        s.add_pasted_image(demo_png(2, 2, [0, 0, 0]).into());
        type_text(&mut s, "/up file:image.png");
        press(&mut s, Key::Enter);
        let (payload, files) = interaction(&mut sent);
        assert_eq!(files.len(), 1);
        assert_eq!(payload["data"]["attachments"], json!([{"id": "0", "filename": "image.png"}]));
        assert_eq!(payload["data"]["options"][0]["value"], 0);
        assert!(s.composing.attachments().is_empty());
        let nonce = payload["nonce"].as_str().map(str::to_owned);
        update(&mut s, InteractionUpdate::Failed { id: None, nonce, reason: "too big".into() });
        assert_eq!(s.composing.attachments().len(), 1);
        assert_eq!(&s.composing.draft().text, "/up file:image.png");
    }

    /// Discord answers the search for `query` with `n` GIFs.
    fn found(s: &mut State, query: &str, n: usize) {
        let gifs = (0..n)
            .map(|i| Gif {
                url: format!("https://klipy.com/gifs/{query}-{i}"),
                preview: format!("https://static.klipy.com/{query}-{i}.gif"),
            })
            .collect();
        let (query, result) = (query.to_owned(), Ok(gifs));
        s.apply(Event::Gifs { query, result }, &mut Tx::default());
    }

    fn commands(sent: &mut UnboundedReceiver<Cmd>) -> Vec<Cmd> {
        std::iter::from_fn(|| sent.try_recv().ok()).collect()
    }

    /// The link a GIF posts, which goes without the box's files.
    fn posted(sent: &mut UnboundedReceiver<Cmd>) -> Option<String> {
        commands(sent).into_iter().find_map(|c| match c {
            Cmd::Send { content, files, .. } if files.is_empty() => Some(content),
            _ => None,
        })
    }

    #[test]
    fn gif_searches_after_a_pause_and_enter_sends_the_highlighted_one() {
        let (mut s, mut sent) = ready();
        s.add_pasted_image(demo_png(2, 2, [0, 0, 0]).into());
        type_text(&mut s, "/gif cat");
        press(&mut s, Key::Enter);
        assert_eq!(s.overlays.notice.as_deref(), Some("Searching…"));
        assert!(commands(&mut sent).is_empty(), "waits for a pause in typing");
        s.tick(s.now + 1.0, &mut Tx::default());
        s.tick(s.now + 1.0, &mut Tx::default());
        let asked: Vec<String> = commands(&mut sent)
            .into_iter()
            .filter_map(|c| match c {
                Cmd::GifSearch(query) => Some(query),
                _ => None,
            })
            .collect();
        assert_eq!(asked, ["cat"]);
        found(&mut s, "cat", 6);
        let previews = commands(&mut sent)
            .iter()
            .filter(|c| matches!(c, Cmd::GifPreview(_)))
            .count();
        assert_eq!(previews, 6);
        // Down a row, then along it.
        press(&mut s, Key::Down);
        press(&mut s, Key::Right);
        press(&mut s, Key::Enter);
        assert_eq!(posted(&mut sent).as_deref(), Some("https://klipy.com/gifs/cat-5"));
        assert!(s.composing.draft().text.is_empty());
        assert_eq!(s.composing.attachments().len(), 1);
        assert!(s.slash.gifs.is_none(), "previews are released");
    }

    #[test]
    fn gif_never_sends_results_of_another_search_or_from_a_closed_grid() {
        let (mut s, mut sent) = ready();
        type_text(&mut s, "/gif ");
        let status = s.slash_popup().and_then(|p| p.status);
        assert_eq!(status.as_deref(), Some("Press Enter for your favorites, or type a search."));
        type_text(&mut s, "cat");
        s.tick(s.now + 1.0, &mut Tx::default());
        found(&mut s, "cat", 2);
        // Until a tile is picked, Left edits the search.
        let left = KeyEvent { key: Key::Left, mods: rune::Mods::default() };
        assert!(!s.on_key(&left, &mut Tx::default()));
        type_text(&mut s, "s");
        commands(&mut sent);
        // The old grid stays up while "cats" is searched, but Enter won't send from it.
        found(&mut s, "cat", 2);
        press(&mut s, Key::Enter);
        assert_eq!(s.overlays.notice.as_deref(), Some("Searching…"));
        assert_eq!(posted(&mut sent), None);
        s.tick(s.now + 1.0, &mut Tx::default());
        found(&mut s, "cats", 2);
        press(&mut s, Key::Escape);
        assert!(s.slash_popup().is_none());
        press(&mut s, Key::Enter);
        assert_eq!(posted(&mut sent), None);
        assert!(s.slash_popup().is_some(), "Enter reopens the grid");
        press(&mut s, Key::Tab);
        press(&mut s, Key::Enter);
        assert_eq!(posted(&mut sent).as_deref(), Some("https://klipy.com/gifs/cats-1"));
    }

    #[test]
    fn a_gif_tile_is_clickable_and_only_listed_previews_are_decoded() {
        let (mut s, mut sent) = ready();
        type_text(&mut s, "/gif cat");
        s.tick(s.now + 1.0, &mut Tx::default());
        found(&mut s, "cat", 3);
        for url in ["https://static.klipy.com/cat-1.gif", "https://static.klipy.com/old.gif"] {
            let bytes = Some(demo_gif(2).into());
            s.apply(Event::GifPreview { url: url.into(), bytes }, &mut Tx::default());
        }
        let previews = &s.slash.gifs.as_ref().expect("searching").previews;
        assert_eq!(previews.len(), 1);
        let preview = &previews["https://static.klipy.com/cat-1.gif"];
        assert!(preview.wait().is_ok() && preview.is_animated());
        commands(&mut sent);
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt.click("slash-2");
        settle(&mut rt);
        assert_eq!(posted(&mut sent).as_deref(), Some("https://klipy.com/gifs/cat-2"));
        assert!(rt.state.composing.draft().text.is_empty());
    }

    #[test]
    fn private_replies_are_never_acked_and_end_thinking_in_place() {
        let (mut s, mut sent) = ready();
        s.timeline.history_loaded.insert("20".into());
        let reply: Message = serde_json::from_value(json!({
            "id": "99", "channel_id": "20", "content": "", "flags": 192,
            "author": {"id": "500", "username": "modbot"},
            "interaction_metadata": {"id": "1", "type": 2, "name": "ban", "user": {"id": "1", "username": "ann"}}
        }))
        .expect("reply payload");
        assert_eq!(reply.invocation().map(|(u, c)| (u.id.as_str(), c)), Some(("1", "ban")));
        s.apply(Event::Message(reply), &mut Tx::default());
        assert_ne!(s.unread.latest("20"), Some("99"));
        s.apply(
            Event::MessageUpdate {
                channel: "20".into(),
                id: "99".into(),
                content: Some("Banned.".into()),
                edited: None,
                pinned: None,
                embeds: None,
                flags: Some(64),
                attachments: None,
            },
            &mut Tx::default(),
        );
        let last = s.timeline.messages["20"].last().expect("reply kept");
        assert!(last.is_ephemeral() && !last.is_loading());
        assert_eq!(last.content, "Banned.");
        // Deleting it only dismisses it.
        s.delete_message("99");
        assert!(s.timeline.messages["20"].iter().all(|m| m.id != "99"));
        assert!(std::iter::from_fn(|| sent.try_recv().ok()).all(|c| match c {
            Cmd::Ack { message, .. } => message != "99",
            Cmd::DeleteMessage { .. } => false,
            _ => true,
        }));
    }

    #[test]
    fn dms_list_the_accounts_apps_and_only_a_bots_own_commands() {
        for (bot, expected) in [
            (false, vec![IndexSource::User]),
            (true, vec![IndexSource::Channel("7".into()), IndexSource::User]),
        ] {
            let (mut s, mut sent) = ready();
            s.slash.indexes.clear();
            s.location.dms = vec![Channel {
                id: "7".into(),
                kind: 1,
                recipients: vec![User { bot, ..demo_user("9", "Bob") }],
                ..Default::default()
            }];
            s.location.guild = Some(DMS.into());
            s.location.channel = Some("7".into());
            type_text(&mut s, "/");
            let asked: Vec<IndexSource> = std::iter::from_fn(|| sent.try_recv().ok())
                .filter_map(|c| match c {
                    Cmd::CommandIndex(source) => Some(source),
                    _ => None,
                })
                .collect();
            assert_eq!(asked, expected, "bot: {bot}");
        }
    }

    #[test]
    fn typing_slash_fetches_commands_and_the_list_is_clickable() {
        let mut s = State::default();
        scene_main(&mut s);
        s.composing.take_reply();
        s.composing.draft_mut().clear();
        s.composing.draft_mut().focused = true;
        let (cmds, mut sent) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        s.session.worker = Some(Handle { cmds, events });
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt.paste("/");
        settle(&mut rt);
        let asked: Vec<IndexSource> = std::iter::from_fn(|| sent.try_recv().ok())
            .filter_map(|c| match c {
                Cmd::CommandIndex(source) => Some(source),
                _ => None,
            })
            .collect();
        assert_eq!(asked, [IndexSource::Guild("100".into()), IndexSource::User]);
        list(&mut rt.state, demo_commands());
        settle(&mut rt);
        rt.click("slash-0");
        settle(&mut rt);
        assert_eq!(rt.state.composing.draft().text, "/ban user:");
    }
}
