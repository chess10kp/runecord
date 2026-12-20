//! UI state, event reduction and the Rune view.

use crate::auth;
use crate::config::{Config, Mode};
use crate::markdown;
use crate::model::{sidebar_order, Embed, Emoji, Reaction, Channel, ForumTag, Guild, MemberItem, Message, ThreadMetadata, User, snowflake_cmp};
use crate::worker::{self, Cmd, Event, Handle};
use rune::TextStyle;
use rune::{Link, Key, KeyEvent, AppSpec, Color, Image, ImageCache, Span, SurfaceFit, rich, Cx, El, ScrollSpec, SecretInput, TextEdit, Tx, col, el, row, secret_input, text, text_input};
use std::collections::{HashMap, HashSet};

pub const DMS: &str = "@dms";
const KEEP: usize = 2000;
/// Messages from one author this close together share a header.
const GROUP_MINUTES: i64 = 7;

#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum Screen {
    #[default]
    Login,
    Main,
    Settings,
}

#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum LoginMode {
    #[default]
    Email,
    Token,
}

/// An in-progress edit of one of our own messages.
#[derive(Default)]
pub struct Editing {
    pub id: String,
    pub edit: TextEdit,
}

/// Ctrl+K quick switcher.
#[derive(Default)]
pub struct Switcher {
    pub query: TextEdit,
    pub sel: usize,
}

/// Where a switcher entry leads.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Guild(String),
    Channel { guild: String, id: String },
}

pub struct Entry {
    pub label: String,
    pub hint: String,
    pub glyph: &'static str,
    pub target: Target,
}

/// The second-factor step after a correct email and password.
#[derive(Debug, Clone, PartialEq)]
pub struct MfaPrompt {
    pub ticket: String,
    pub totp: bool,
    pub sms: bool,
    pub use_sms: bool,
    pub sms_sent: bool,
}

#[derive(Default)]
pub struct State {
    pub screen: Screen,
    pub login_mode: LoginMode,
    pub email: TextEdit,
    pub password: SecretInput,
    pub mfa: Option<MfaPrompt>,
    pub mfa_code: TextEdit,
    pub token_input: TextEdit,
    pub login_error: Option<String>,
    pub logging_in: bool,
    pub me: Option<User>,
    pub guilds: Vec<Guild>,
    pub dms: Vec<Channel>,
    pub channels: HashMap<String, Vec<Channel>>,
    /// Active posts keyed by their parent forum channel ID.
    pub threads: HashMap<String, Vec<Channel>>,
    pub forum_loaded: HashSet<String>,
    pub forum_loading: HashSet<String>,
    pub guild: Option<String>,
    pub channel: Option<String>,
    pub messages: HashMap<String, Vec<Message>>,
    pub draft: TextEdit,
    /// Channels that got a live message while not open.
    pub unread: HashSet<String>,
    pub members: HashMap<String, Vec<MemberItem>>,
    /// Channels whose full history is loaded.
    pub exhausted: HashSet<String>,
    pub loading_older: bool,
    pub online: bool,
    pub notice: Option<String>,
    pub persist_token: bool,
    pub next_nonce: u64,
    pub worker: Option<Handle>,
    pub switcher: Option<Switcher>,
    pub editing: Option<Editing>,
    /// Category ids collapsed in the sidebar.
    pub collapsed: HashSet<String>,
    /// Clock from `poll` (seconds), used to expire typing indicators.
    pub now: f64,
    /// channel -> (user id, display name, expires at)
    pub typing: HashMap<String, Vec<(String, String, f64)>>,
    pub typing_sent_at: f64,
    pub typing_sent_len: usize,
    /// Message id the next send replies to.
    pub replying: Option<String>,
    /// A delete waiting for its second click.
    pub confirm_delete: Option<String>,
    pub cache: Option<ImageCache>,
    /// Decoded avatars and attachment thumbnails by URL.
    pub images: HashMap<String, Image>,
    /// URLs already asked for (also covers failures, so they are not retried every frame).
    pub requested: HashSet<String>,
}

impl State {
    pub fn cmd(&self, cmd: Cmd) {
        if let Some(w) = &self.worker {
            let _ = w.cmds.send(cmd);
        }
    }

    pub fn login(&mut self, token: String) {
        let token = token.trim().to_owned();
        if token.is_empty() {
            return;
        }
        self.logging_in = true;
        self.login_error = None;
        self.cmd(Cmd::Login(token));
    }

    /// Submits whichever login form is showing.
    pub fn submit_login(&mut self) {
        if self.logging_in {
            return;
        }
        if let Some(m) = &self.mfa {
            let code = self.mfa_code.text.trim().to_owned();
            if code.is_empty() {
                return;
            }
            let kind = if m.use_sms { "sms" } else { "totp" }.to_owned();
            let ticket = m.ticket.clone();
            self.logging_in = true;
            self.login_error = None;
            self.cmd(Cmd::Mfa { kind, ticket, code });
            return;
        }
        match self.login_mode {
            LoginMode::Token => self.login(self.token_input.text.clone()),
            LoginMode::Email => {
                let email = self.email.text.trim().to_owned();
                let password = self.password.expose_secret(|p| p.to_owned());
                if email.is_empty() || password.is_empty() {
                    return;
                }
                self.logging_in = true;
                self.login_error = None;
                self.cmd(Cmd::PasswordLogin { email, password });
            }
        }
    }

    pub fn can_submit_login(&self) -> bool {
        if self.logging_in {
            return false;
        }
        if self.mfa.is_some() {
            return !self.mfa_code.text.trim().is_empty();
        }
        match self.login_mode {
            LoginMode::Token => !self.token_input.text.trim().is_empty(),
            LoginMode::Email => !self.email.text.trim().is_empty() && !self.password.is_empty(),
        }
    }

    pub fn open_guild(&mut self, id: &str) {
        self.guild = Some(id.to_owned());
        self.channel = None;
        if id != DMS && !self.channels.contains_key(id) {
            self.cmd(Cmd::OpenGuild(id.to_owned()));
        }
    }

    /// Notes a live message in a channel that isn't open, unless it is our own.
    pub fn mark_unread(&mut self, m: &Message) {
        let mine = self.me.as_ref().is_some_and(|u| u.id == m.author.id);
        if !mine && self.channel.as_deref() != Some(m.channel_id.as_str()) {
            self.unread.insert(m.channel_id.clone());
        }
    }

    fn is_read_only_channel(&self) -> bool {
        self.current_channel().is_some_and(|c| c.is_thread() || c.is_forum())
    }

    fn channel(&self, id: &str) -> Option<&Channel> {
        self.dms.iter().chain(self.channels.values().flatten()).chain(self.threads.values().flatten()).find(|c| c.id == id)
    }

    fn forum_has_unread(&self, forum: &str) -> bool {
        self.unread.contains(forum) || self.threads.get(forum).is_some_and(|ts| ts.iter().any(|t| self.unread.contains(&t.id)))
    }

    fn ordered_threads(mut threads: Vec<Channel>) -> Vec<Channel> {
        threads.sort_by(|a, b| {
            snowflake_cmp(b.last_message_id.as_deref().unwrap_or(&b.id), a.last_message_id.as_deref().unwrap_or(&a.id))
                .then_with(|| snowflake_cmp(&b.id, &a.id))
        });
        threads
    }

    fn upsert_thread(&mut self, mut thread: Channel) {
        let old = self.threads.values().flatten().find(|t| t.id == thread.id).cloned();
        if let Some(old) = old {
            if thread.parent_id.is_none() { thread.parent_id = old.parent_id.clone(); }
            if thread.name.is_none() { thread.name = old.name.clone(); }
            if thread.owner_id.is_none() { thread.owner_id = old.owner_id.clone(); }
            if thread.last_message_id.is_none() { thread.last_message_id = old.last_message_id.clone(); }
            if thread.message_count.is_none() { thread.message_count = old.message_count; }
            if thread.member_count.is_none() { thread.member_count = old.member_count; }
            if thread.thread_metadata.is_none() { thread.thread_metadata = old.thread_metadata.clone(); }
            if thread.starter_author.is_none() { thread.starter_author = old.starter_author; }
        }
        let Some(parent) = thread.parent_id.clone() else { return };
        let list = self.threads.entry(parent).or_default();
        if let Some(at) = list.iter().position(|t| t.id == thread.id) { list[at] = thread; } else { list.push(thread); }
        *list = Self::ordered_threads(std::mem::take(list));
    }

    fn remove_thread(&mut self, id: &str, parent: Option<&str>) {
        let parent = parent.map(str::to_owned).or_else(|| self.threads.iter().find_map(|(parent, list)| list.iter().any(|t| t.id == id).then(|| parent.clone())));
        if let Some(parent) = parent.as_deref() {
            if let Some(list) = self.threads.get_mut(parent) { list.retain(|t| t.id != id); }
        } else {
            for list in self.threads.values_mut() { list.retain(|t| t.id != id); }
        }
        if self.channel.as_deref() == Some(id) {
            self.channel = parent;
            self.replying = None;
            self.editing = None;
        }
        self.unread.remove(id);
    }

    fn note_thread_message(&mut self, message: &Message, increment: bool) {
        let parent = if let Some(thread) = self.threads.values_mut().flatten().find(|t| t.id == message.channel_id) {
            if thread.last_message_id.as_deref().is_none_or(|id| snowflake_cmp(id, &message.id).is_lt()) {
                thread.last_message_id = Some(message.id.clone());
            }
            if increment { thread.message_count = Some(thread.message_count.unwrap_or(0).saturating_add(1)); }
            if message.id == thread.id {
                thread.starter_author = Some(message.author.clone());
                thread.owner_id = Some(message.author.id.clone());
            }
            thread.parent_id.clone()
        } else {
            None
        };
        if let Some(parent) = parent
            && let Some(list) = self.threads.get_mut(&parent)
        {
            *list = Self::ordered_threads(std::mem::take(list));
        }
    }

    fn apply_thread_list_sync(&mut self, guild: &str, channel_ids: Option<Vec<String>>, threads: Vec<Channel>) {
        let parents: HashSet<String> = if let Some(ids) = channel_ids { ids.into_iter().collect() } else {
            let mut ids: HashSet<String> = self.channels.get(guild).into_iter().flatten().filter(|c| c.is_forum()).map(|c| c.id.clone()).collect();
            ids.extend(self.threads.keys().filter(|parent| self.channel(parent).is_some_and(Channel::is_forum)).cloned());
            ids.extend(threads.iter().filter_map(|t| t.parent_id.clone()));
            ids
        };
        for parent in &parents {
            let mut next: Vec<Channel> = threads.iter().filter(|t| t.parent_id.as_deref() == Some(parent.as_str())).cloned().collect();
            let old = self.threads.get(parent).cloned().unwrap_or_default();
            for thread in &mut next {
                if thread.starter_author.is_none() { thread.starter_author = old.iter().find(|t| t.id == thread.id).and_then(|t| t.starter_author.clone()); }
            }
            self.threads.insert(parent.clone(), Self::ordered_threads(next));
            self.forum_loaded.insert(parent.clone());
            self.forum_loading.remove(parent);
        }
    }

    pub fn load_older(&mut self) {
        let Some(channel) = self.channel.clone() else { return };
        let Some(before) = self.messages.get(&channel).and_then(|l| l.first()).map(|m| m.id.clone()) else { return };
        if self.loading_older || self.exhausted.contains(&channel) {
            return;
        }
        self.loading_older = true;
        self.cmd(Cmd::LoadOlder { channel, before });
    }

    pub fn dms_unread(&self) -> bool {
        self.dms.iter().any(|c| self.unread.contains(&c.id))
    }

    pub fn open_channel(&mut self, id: &str, tx: &mut Tx) {
        self.unread.remove(id);
        self.replying = None;
        self.channel = Some(id.to_owned());
        if self.channel(id).is_some_and(Channel::is_forum) {
            self.forum_loading.insert(id.to_owned());
            self.cmd(Cmd::OpenForum(id.to_owned()));
            return;
        }
        if let Some(g) = self.guild.clone()
            && g != DMS
        {
            let member_channel = self.channel(id).filter(|c| c.is_thread()).and_then(|c| c.parent_id.as_deref()).unwrap_or(id);
            self.cmd(Cmd::Members { guild: g, channel: member_channel.to_owned() });
        }
        self.cmd(Cmd::OpenChannel(id.to_owned()));
        tx.scroll_to_bottom("messages");
    }

    pub fn send_draft(&mut self, tx: &mut Tx) {
        if self.is_read_only_channel() { return; }
        let content = self.draft.text.trim().to_owned();
        let Some(channel) = self.channel.clone() else { return };
        if content.is_empty() {
            return;
        }
        self.next_nonce += 1;
        let nonce = format!("{}", 1_000_000_000_000_000_000u64 + self.next_nonce);
        let reply_to = self.replying.take();
        self.cmd(Cmd::Send { channel, content, nonce, reply_to });
        self.draft.clear();
        tx.scroll_to_bottom("messages");
    }

    /// Switcher results for the current query: DMs, servers and every loaded channel.
    pub fn switcher_entries(&self) -> Vec<Entry> {
        let Some(sw) = &self.switcher else { return vec![] };
        let q = sw.query.text.trim().trim_start_matches(['#', '@']).to_lowercase();
        let mut all: Vec<Entry> = Vec::new();
        for c in &self.dms {
            all.push(Entry { label: c.title(), hint: "Direct Message".into(), glyph: "@", target: Target::Channel { guild: DMS.into(), id: c.id.clone() } });
        }
        for g in &self.guilds {
            all.push(Entry { label: g.name.clone(), hint: "Server".into(), glyph: "▣", target: Target::Guild(g.id.clone()) });
            for c in self.channels.get(&g.id).into_iter().flatten().filter(|c| c.is_textual()) {
                all.push(Entry { label: c.title(), hint: g.name.clone(), glyph: "#", target: Target::Channel { guild: g.id.clone(), id: c.id.clone() } });
                if c.is_forum() {
                    for t in self.threads.get(&c.id).into_iter().flatten() {
                        all.push(Entry { label: t.title(), hint: format!("{} · {}", g.name, c.title()), glyph: "↳", target: Target::Channel { guild: g.id.clone(), id: t.id.clone() } });
                    }
                }
            }
        }
        let mut scored: Vec<(u8, Entry)> = all
            .into_iter()
            .filter_map(|e| {
                let l = e.label.to_lowercase();
                let rank = if q.is_empty() || l.starts_with(&q) { 0 } else if l.contains(&q) { 1 } else if e.hint.to_lowercase().contains(&q) { 2 } else { return None };
                Some((rank, e))
            })
            .collect();
        scored.sort_by_key(|(r, _)| *r);
        scored.into_iter().map(|(_, e)| e).take(8).collect()
    }

    pub fn open_switcher(&mut self, tx: &mut Tx) {
        if self.screen == Screen::Main {
            self.switcher = Some(Switcher::default());
            tx.focus_when_shown("switcher-input", false);
        }
    }

    pub fn pick(&mut self, target: Target, tx: &mut Tx) {
        self.switcher = None;
        match target {
            Target::Guild(id) => self.open_guild(&id),
            Target::Channel { guild, id } => {
                if self.guild.as_deref() != Some(guild.as_str()) {
                    self.open_guild(&guild);
                }
                self.open_channel(&id, tx);
            }
        }
        tx.focus("composer", false);
    }

    /// Window-wide keys: Ctrl+K toggles the switcher; while open, arrows, Return and Escape drive it.
    pub fn on_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.is_command('k') {
            if self.switcher.is_some() {
                self.switcher = None;
            } else {
                self.open_switcher(tx);
            }
            return true;
        }
        if ev.key == Key::Escape && self.switcher.is_none() && self.editing.is_none() && self.replying.is_some() {
            self.replying = None;
            return true;
        }
        if ev.key == Key::Escape && self.switcher.is_none() && self.editing.is_some() {
            self.editing = None;
            tx.focus("composer", false);
            return true;
        }
        if self.switcher.is_none() {
            return false;
        }
        let entries = self.switcher_entries();
        let sel = self.switcher.as_ref().map_or(0, |s| s.sel).min(entries.len().saturating_sub(1));
        match &ev.key {
            Key::Escape => self.switcher = None,
            Key::Down | Key::Up => {
                if let Some(sw) = &mut self.switcher {
                    let n = entries.len().max(1);
                    sw.sel = if ev.key == Key::Down { (sel + 1) % n } else { (sel + n - 1) % n };
                }
            }
            Key::Enter => match entries.into_iter().nth(sel) {
                Some(e) => self.pick(e.target, tx),
                None => self.switcher = None,
            },
            _ => return false,
        }
        true
    }

    pub fn start_reply(&mut self, id: &str, tx: &mut Tx) {
        if self.is_read_only_channel() { return; }
        self.replying = Some(id.to_owned());
        tx.focus("composer", false);
    }

    fn reply_target(&self) -> Option<&Message> {
        let id = self.replying.as_deref()?;
        self.channel.as_ref().and_then(|c| self.messages.get(c))?.iter().find(|m| m.id == id)
    }

    fn is_mine(&self, m: &Message) -> bool {
        self.me.as_ref().is_some_and(|u| u.id == m.author.id)
    }

    pub fn start_edit(&mut self, id: &str, tx: &mut Tx) {
        if self.is_read_only_channel() { return; }
        let Some(m) = self.channel.as_ref().and_then(|c| self.messages.get(c)).and_then(|l| l.iter().find(|m| m.id == id)) else { return };
        if !self.is_mine(m) {
            return;
        }
        let mut edit = TextEdit::default();
        edit.text = m.content.clone();
        self.editing = Some(Editing { id: id.to_owned(), edit });
        self.confirm_delete = None;
        tx.focus_when_shown("edit-input", false);
    }

    pub fn commit_edit(&mut self, tx: &mut Tx) {
        let Some(e) = self.editing.take() else { return };
        let content = e.edit.text.trim().to_owned();
        let Some(channel) = self.channel.clone() else { return };
        let unchanged = self.messages.get(&channel).and_then(|l| l.iter().find(|m| m.id == e.id)).is_none_or(|m| m.content == content);
        if !content.is_empty() && !unchanged {
            self.cmd(Cmd::EditMessage { channel, id: e.id, content });
        }
        tx.focus("composer", false);
    }

    /// First click arms the delete, the second sends it.
    pub fn delete_message(&mut self, id: &str) {
        if self.is_read_only_channel() { return; }
        if self.confirm_delete.as_deref() != Some(id) {
            self.confirm_delete = Some(id.to_owned());
            return;
        }
        self.confirm_delete = None;
        if let Some(channel) = self.channel.clone() {
            self.cmd(Cmd::DeleteMessage { channel, id: id.to_owned() });
        }
    }

    fn apply_reaction(&mut self, channel: &str, message: &str, emoji: Emoji, user: &str, add: bool) {
        let mine = self.me.as_ref().is_some_and(|u| u.id == user);
        let Some(m) = self.messages.get_mut(channel).and_then(|l| l.iter_mut().find(|m| m.id == message)) else { return };
        let same = |e: &Emoji| e.id == emoji.id && e.name == emoji.name;
        match (m.reactions.iter().position(|r| same(&r.emoji)), add) {
            (Some(i), true) => {
                m.reactions[i].count += 1;
                m.reactions[i].me |= mine;
            }
            (None, true) => m.reactions.push(Reaction { emoji, count: 1, me: mine }),
            (Some(i), false) => {
                m.reactions[i].count = m.reactions[i].count.saturating_sub(1);
                if mine {
                    m.reactions[i].me = false;
                }
                if m.reactions[i].count == 0 {
                    m.reactions.remove(i);
                }
            }
            (None, false) => {}
        }
    }

    /// Adds our reaction, or removes it when we already reacted. The gateway echo updates the list.
    pub fn toggle_reaction(&mut self, message: &str, emoji: &Emoji) {
        if self.is_read_only_channel() { return; }
        let Some(channel) = self.channel.clone() else { return };
        let had = self.messages.get(&channel).and_then(|l| l.iter().find(|m| m.id == message))
            .is_some_and(|m| m.reactions.iter().any(|r| r.me && r.emoji.id == emoji.id && r.emoji.name == emoji.name));
        self.cmd(Cmd::React { channel, message: message.to_owned(), emoji_key: emoji.api_key(), add: !had });
    }

    fn apply_update(&mut self, channel: &str, id: &str, content: Option<String>, edited: Option<String>) {
        if let Some(m) = self.messages.get_mut(channel).and_then(|l| l.iter_mut().find(|m| m.id == id)) {
            if let Some(c) = content {
                m.content = c;
            }
            if edited.is_some() {
                m.edited_timestamp = edited;
            }
        }
    }

    pub fn logout(&mut self) {
        auth::clear();
        *self = State { worker: self.worker.take(), ..State::default() };
    }

    pub fn current_channel(&self) -> Option<&Channel> {
        let id = self.channel.as_deref()?;
        self.channel(id)
    }

    fn insert_message(&mut self, m: Message) {
        let list = self.messages.entry(m.channel_id.clone()).or_default();
        if list.iter().any(|x| x.id == m.id) {
            return;
        }
        let at = list.partition_point(|x| snowflake_cmp(&x.id, &m.id).is_lt());
        list.insert(at, m);
        if list.len() > KEEP {
            list.drain(..list.len() - KEEP);
        }
    }

    /// Reduces one worker event into state. Returns true when the screen needs a redraw.
    pub fn apply(&mut self, ev: Event, tx: &mut Tx) {
        match ev {
            Event::LoggedIn { user, token } => {
                if self.persist_token
                    && let Err(e) = auth::save(&token) {
                        self.notice = Some(format!("Could not save token: {e}"));
                    }
                self.me = Some(user);
                self.screen = Screen::Main;
                self.logging_in = false;
                self.token_input.clear();
                self.email.clear();
                self.password.clear();
                self.mfa = None;
                self.mfa_code.clear();
                self.guild = Some(DMS.into());
            }
            Event::LoginFailed(msg) => {
                self.logging_in = false;
                self.login_error = Some(msg);
                self.screen = Screen::Login;
            }
            Event::LoggedOut => {
                self.logout();
                self.login_error = Some("Your session ended. Log in again.".into());
            }
            Event::MfaRequired { ticket, totp, sms } => {
                self.logging_in = false;
                self.login_error = None;
                self.password.clear();
                self.mfa_code.clear();
                self.mfa = Some(MfaPrompt { ticket, totp, sms, use_sms: !totp && sms, sms_sent: false });
            }
            Event::SmsSent => {
                if let Some(m) = &mut self.mfa {
                    m.sms_sent = true;
                }
            }
            Event::Guilds(g) => self.guilds = g,
            Event::Dms(c) => self.dms = c,
            Event::GuildChannels { guild, channels } => {
                self.channels.insert(guild, channels);
            }
            Event::ForumThreads { forum, threads } => {
                let old = self.threads.get(&forum).cloned().unwrap_or_default();
                let mut threads = threads;
                for thread in &mut threads {
                    if thread.starter_author.is_none() {
                        thread.starter_author = old.iter().find(|t| t.id == thread.id).and_then(|t| t.starter_author.clone());
                    }
                }
                self.threads.insert(forum.clone(), Self::ordered_threads(threads));
                self.forum_loaded.insert(forum.clone());
                self.forum_loading.remove(&forum);
            }
            Event::ForumThreadsFailed { forum, error } => {
                self.forum_loading.remove(&forum);
                self.notice = Some(format!("Could not load forum posts: {error}"));
            }
            Event::ThreadCreate(thread) | Event::ThreadUpdate(thread) => self.upsert_thread(thread),
            Event::ThreadDelete { id, parent } => self.remove_thread(&id, parent.as_deref()),
            Event::ThreadListSync { guild, channel_ids, threads } => self.apply_thread_list_sync(&guild, channel_ids, threads),
            Event::History { channel, messages } => {
                if let Some(starter) = messages.iter().find(|m| m.id == channel) { self.note_thread_message(starter, false); }
                let list = self.messages.entry(channel.clone()).or_default();
                let known: Vec<Message> = std::mem::take(list);
                for m in messages.into_iter().chain(known) {
                    self.insert_message(m);
                }
                if self.channel.as_deref() == Some(channel.as_str()) {
                    tx.scroll_to_bottom("messages");
                }
            }
            Event::Older { channel, messages, done } => {
                self.loading_older = false;
                if done {
                    self.exhausted.insert(channel.clone());
                }
                for m in messages {
                    self.insert_message(m);
                }
            }
            Event::Members { guild, items } => {
                self.members.insert(guild, items);
            }
            Event::Message(m) => {
                if let Some(l) = self.typing.get_mut(&m.channel_id) {
                    l.retain(|t| t.0 != m.author.id);
                }
                self.mark_unread(&m);
                let here = self.channel.as_deref() == Some(m.channel_id.as_str());
                let is_new = !self.messages.get(&m.channel_id).is_some_and(|list| list.iter().any(|x| x.id == m.id));
                self.note_thread_message(&m, is_new);
                self.insert_message(m);
                if here {
                    tx.scroll_to_bottom("messages");
                }
            }
            Event::Sent { message: m, .. } => {
                let here = self.channel.as_deref() == Some(m.channel_id.as_str());
                self.insert_message(m);
                if here {
                    tx.scroll_to_bottom("messages");
                }
            }
            Event::SendFailed { error, .. } => self.notice = Some(format!("Send failed: {error}")),
            Event::MessageUpdate { channel, id, content, edited } => self.apply_update(&channel, &id, content, edited),
            Event::MessageDelete { channel, id } => {
                if let Some(l) = self.messages.get_mut(&channel) {
                    l.retain(|m| m.id != id);
                }
                if self.editing.as_ref().is_some_and(|e| e.id == id) {
                    self.editing = None;
                }
            }
            Event::Reaction { channel, message, emoji, user, add } => self.apply_reaction(&channel, &message, emoji, &user, add),
            Event::Typing { channel, user, name } => {
                if self.me.as_ref().is_some_and(|u| u.id == user) {
                    return;
                }
                let name = name
                    .or_else(|| self.dms.iter().flat_map(|c| c.recipients.iter()).find(|u| u.id == user).map(|u| u.display().to_owned()))
                    .unwrap_or_else(|| "Someone".into());
                let until = self.now + 8.0;
                let list = self.typing.entry(channel).or_default();
                match list.iter_mut().find(|t| t.0 == user) {
                    Some(t) => t.2 = until,
                    None => list.push((user, name, until)),
                }
            }
            Event::Online(on) => self.online = on,
            Event::Image { url, bytes } => {
                if let (Some(bytes), Some(cache)) = (bytes, &self.cache) {
                    let img = if url.contains("/avatars/") { cache.load_scaled(bytes, 64.0, 2.0) } else if url.contains("/emojis/") { cache.load_scaled(bytes, 32.0, 2.0) } else { cache.load_scaled(bytes, 400.0, 2.0) };
                    self.images.insert(url, img);
                }
            }
            Event::Error(e) => self.notice = Some(e),
            Event::ConfigChanged => match crate::config::reload() {
                Ok(()) => self.notice = None,
                Err(e) => self.notice = Some(e),
            },
        }
    }

    /// Per-frame work: events, typing expiry, and announcing our own typing.
    pub fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.now = now;
        let mut changed = self.drain(tx);
        for list in self.typing.values_mut() {
            let before = list.len();
            list.retain(|t| t.2 > now);
            changed |= list.len() != before;
        }
        if self.typing.values().any(|l| !l.is_empty()) {
            tx.wake_after(std::time::Duration::from_secs(1));
        }
        // Tell Discord we're typing (at most every 8 s) while the draft is growing.
        let len = self.draft.text.len();
        if !self.is_read_only_channel()
            && let Some(channel) = self.channel.clone()
            && len > self.typing_sent_len.min(len)
            && now - self.typing_sent_at >= 8.0
            && !self.draft.text.starts_with('/')
        {
            self.typing_sent_at = now;
            self.cmd(Cmd::Typing { channel });
        }
        self.typing_sent_len = len;
        changed
    }

    /// "Bob is typing…" for the open channel.
    pub fn typing_line(&self) -> String {
        let names: Vec<&str> = self.channel.as_ref().and_then(|c| self.typing.get(c)).into_iter().flatten()
            .filter(|t| t.2 > self.now).map(|t| t.1.as_str()).collect();
        match names.as_slice() {
            [] => String::new(),
            [a] => format!("{a} is typing…"),
            [a, b] => format!("{a} and {b} are typing…"),
            _ => "Several people are typing…".into(),
        }
    }

    pub fn drain(&mut self, tx: &mut Tx) -> bool {
        let mut events = Vec::new();
        if let Some(w) = &self.worker {
            while let Ok(ev) = w.events.try_recv() {
                events.push(ev);
            }
        }
        let any = !events.is_empty();
        for ev in events {
            self.apply(ev, tx);
        }
        if any {
            self.request_images();
        }
        any
    }

    /// Asks the worker for every avatar and attachment image on screen that is not yet known.
    pub fn request_images(&mut self) {
        let mut urls: Vec<String> = Vec::new();
        urls.extend(self.me.iter().filter_map(User::avatar_url));
        for c in &self.dms {
            if c.recipients.len() == 1 {
                urls.extend(c.recipients[0].avatar_url());
            }
        }
        if let Some(list) = self.channel.as_ref().and_then(|c| self.messages.get(c)) {
            for m in list {
                urls.extend(m.author.avatar_url());
                urls.extend(m.attachments.iter().filter(|a| a.is_image()).map(|a| a.thumb_url()));
                urls.extend(m.reactions.iter().filter_map(|r| r.emoji.image_url()));
                for e in &m.embeds {
                    urls.extend(e.image_proxy().map(|i| i.0.to_owned()));
                    urls.extend(e.thumb_proxy().map(str::to_owned));
                }
            }
        }
        if let Some(items) = self.guild.as_ref().and_then(|g| self.members.get(g)) {
            for it in items {
                if let MemberItem::Member { user, .. } = it {
                    urls.extend(user.avatar_url());
                }
            }
        }
        for url in urls {
            if self.requested.insert(url.clone()) {
                self.cmd(Cmd::FetchImage { url });
            }
        }
    }

    fn avatar_image(&self, u: &User) -> Option<&Image> {
        u.avatar_url().and_then(|url| self.images.get(&url))
    }
}

fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

fn name_hash(id: &str) -> usize {
    id.bytes().fold(7usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize))
}

/// Discord's own palette (dark and light).
struct Pal {
    rail: Color,
    side: Color,
    chat: Color,
    panel: Color,
    input: Color,
    composer: Color,
    hover: Color,
    selected: Color,
    text: Color,
    body: Color,
    muted: Color,
    edge: Color,
    blurple: Color,
    blurple_hover: Color,
    green: Color,
    danger: Color,
    link: Color,
    avatars: [Color; 6],
}

fn c(h: &str) -> Color {
    rune::hex(h).unwrap_or(Color::TRANSPARENT)
}

fn pal(dark: bool) -> Pal {
    let cfg = crate::config::get();
    let shared = |mut p: Pal| {
        let o = if dark { &cfg.dark } else { &cfg.light };
        let set = |slot: &mut Color, v: &Option<String>| {
            if let Some(col) = v.as_deref().and_then(rune::hex) {
                *slot = col;
            }
        };
        set(&mut p.rail, &o.rail);
        set(&mut p.side, &o.sidebar);
        set(&mut p.chat, &o.chat);
        set(&mut p.panel, &o.panel);
        set(&mut p.input, &o.input);
        set(&mut p.composer, &o.composer);
        set(&mut p.hover, &o.hover);
        set(&mut p.selected, &o.selected);
        set(&mut p.text, &o.text);
        set(&mut p.body, &o.body);
        set(&mut p.muted, &o.muted);
        set(&mut p.edge, &o.edge);
        set(&mut p.blurple, &o.accent);
        set(&mut p.blurple_hover, &o.accent_hover);
        set(&mut p.green, &o.online);
        set(&mut p.danger, &o.danger);
        set(&mut p.link, &o.link);
        p
    };
    let avatars = [c("#5865f2"), c("#747f8d"), c("#3ba55d"), c("#faa61a"), c("#ed4245"), c("#eb459e")];
    if dark {
        shared(Pal {
            rail: c("#1e1f22"), side: c("#2b2d31"), chat: c("#313338"), panel: c("#232428"),
            input: c("#1e1f22"), composer: c("#383a40"), hover: c("#35373c"), selected: c("#404249"),
            text: c("#f2f3f5"), body: c("#dbdee1"), muted: c("#949ba4"), edge: c("#1f2023"),
            blurple: c("#5865f2"), blurple_hover: c("#4752c4"), green: c("#23a55a"),
            danger: c("#fa777c"), link: c("#00a8fc"), avatars,
        })
    } else {
        shared(Pal {
            rail: c("#e3e5e8"), side: c("#f2f3f5"), chat: c("#ffffff"), panel: c("#ebedef"),
            input: c("#e3e5e8"), composer: c("#ebedef"), hover: c("#e3e5e8"), selected: c("#d7d9dc"),
            text: c("#060607"), body: c("#313338"), muted: c("#5c5e66"), edge: c("#e1e2e4"),
            blurple: c("#5865f2"), blurple_hover: c("#4752c4"), green: c("#23a55a"),
            danger: c("#d83c3e"), link: c("#006ce7"), avatars,
        })
    }
}

/// Scales a pixel size by the configured `scale`.
fn sc(x: f32) -> f32 {
    x * crate::config::get().scale
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(sc(size), weight)
}

fn body_style() -> TextStyle {
    let cfg = crate::config::get();
    let size = cfg.font_size * cfg.scale;
    let mut s = TextStyle::new(size, 400.0);
    s.line_height = size * 1.375;
    s
}

/// A round avatar with initials, coloured by the user's id.
fn avatar(name: &str, id: &str, size: f32, img: Option<&Image>, p: &Pal) -> El {
    let size = sc(size);
    if let Some(img) = img {
        return el().size(size, size).radius(size / 2.0).fill(p.hover).pixels_fit(img.pixels(), SurfaceFit::Fill);
    }
    el().size(size, size).center().radius(size / 2.0).fill(p.avatars[name_hash(id) % 6])
        .child(text(initials(name)).font(style(size * 0.4, 600.0)).color(Color::WHITE))
}

fn divider(c: Color) -> El {
    el().w_full().h(sc(1.0)).fill(c)
}

fn divider_v(c: Color) -> El {
    el().w(sc(1.0)).h_full().fill(c)
}

fn field_label(label: &str, p: &Pal) -> El {
    text(label.to_uppercase()).font(style(12.0, 700.0)).color(p.muted)
}

fn boxed(e: El, p: &Pal) -> El {
    e.w_full().h(sc(42.0)).padding(sc(12.0)).radius(sc(crate::config::get().radius)).fill(p.input)
}

fn labelled(label: &str, p: &Pal, e: El) -> El {
    col().w_full().gap(sc(8.0)).child(field_label(label, p)).child(e)
}

fn primary_button(key: &str, label: &str, disabled: bool, p: &Pal, on: impl Fn(&mut State) + 'static) -> El {
    let fill = if disabled { p.blurple.alpha(0.5) } else { p.blurple };
    el().key(key.to_owned()).role("button").disabled(disabled).w_full().h(sc(44.0)).center().radius(sc(crate::config::get().radius)).fill(fill)
        .hover(if disabled { fill } else { p.blurple_hover })
        .child(text(label.to_owned()).font(style(16.0, 600.0)).color(Color::WHITE))
        .on_press(on)
}

fn link_button(key: &str, label: &str, p: &Pal, on: impl Fn(&mut State) + 'static) -> El {
    el().key(key.to_owned()).role("button").h(sc(28.0)).center().radius(sc(4.0))
        .child(text(label.to_owned()).font(style(14.0, 500.0)).color(p.link))
        .on_press(on)
}

fn login_view(s: &State, dark: bool) -> El {
    let p = pal(dark);
    let submit = |s: &mut State| s.submit_login();
    let can = s.can_submit_login();
    let busy = s.logging_in;
    let mut form = col().w_full().gap(sc(20.0));
    let (title, sub);

    if let Some(m) = &s.mfa {
        title = "Two-factor authentication";
        let (what, hint) = if m.use_sms {
            ("SMS code", if m.sms_sent { "We texted you a code." } else { "Request a code to your phone." })
        } else {
            ("Authenticator code", "Enter the 6-digit code from your authenticator app.")
        };
        sub = hint;
        form = form
            .child(labelled(what, &p, boxed(
                text_input(&s.mfa_code, body_style()).key("mfa-code").label(what)
                    .placeholder("6-digit code", p.muted).color(p.text)
                    .on_edit(|s: &mut State| &mut s.mfa_code).on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                &p)))
            .child(primary_button("verify", if busy { "Verifying…" } else { "Verify" }, !can, &p, submit));
        let mut links = col().w_full().gap(sc(2.0));
        if m.sms && !m.use_sms {
            links = links.child(link_button("use-sms", "Use SMS instead", &p, |s: &mut State| {
                if let Some(m) = &mut s.mfa {
                    m.use_sms = true;
                    m.sms_sent = false;
                    let ticket = m.ticket.clone();
                    s.mfa_code.clear();
                    s.cmd(Cmd::SendSms { ticket });
                }
            }));
        }
        if m.use_sms && !m.sms_sent {
            links = links.child(link_button("send-sms", "Text me a code", &p, |s: &mut State| {
                if let Some(m) = &s.mfa {
                    let ticket = m.ticket.clone();
                    s.cmd(Cmd::SendSms { ticket });
                }
            }));
        }
        if m.use_sms && m.totp {
            links = links.child(link_button("use-totp", "Use authenticator app", &p, |s: &mut State| {
                if let Some(m) = &mut s.mfa {
                    m.use_sms = false;
                    s.mfa_code.clear();
                }
            }));
        }
        links = links.child(link_button("mfa-back", "Back to login", &p, |s: &mut State| {
            s.mfa = None;
            s.mfa_code.clear();
            s.login_error = None;
        }));
        form = form.child(links);
    } else {
        title = "Welcome back!";
        sub = match s.login_mode {
            LoginMode::Email => "We're so excited to see you again!",
            LoginMode::Token => "Paste a token to continue.",
        };
        match s.login_mode {
            LoginMode::Email => {
                form = form
                    .child(labelled("Email or phone number", &p, boxed(
                        text_input(&s.email, body_style()).key("email").label("Email")
                            .placeholder("you@example.com", p.muted).color(p.text)
                            .on_edit(|s: &mut State| &mut s.email).on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                        &p)))
                    .child(labelled("Password", &p, boxed(
                        secret_input(&s.password, body_style()).key("password").label("Password").color(p.text)
                            .on_secret_edit(|s: &mut State| &mut s.password)
                            .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                        &p)));
            }
            LoginMode::Token => {
                form = form.child(labelled("Discord token", &p, boxed(
                    text_input(&s.token_input, body_style()).key("token").label("Discord token")
                        .placeholder("Paste your token", p.muted).color(p.text)
                        .on_edit(|s: &mut State| &mut s.token_input).on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                    &p)));
            }
        }
        form = form.child(primary_button("login", if busy { "Logging in…" } else { "Log in" }, !can, &p, submit));
        let (label, next) = match s.login_mode {
            LoginMode::Email => ("Have a token? Paste it instead", LoginMode::Token),
            LoginMode::Token => ("Log in with email instead", LoginMode::Email),
        };
        form = form.child(link_button("switch-mode", label, &p, move |s: &mut State| {
            s.login_mode = next;
            s.login_error = None;
        }));
    }
    if let Some(e) = &s.login_error {
        form = form.child(
            el().w_full().padding(sc(12.0)).radius(sc(4.0)).fill(p.danger.alpha(0.14))
                .child(text(e.clone()).font(style(14.0, 500.0)).color(p.danger).w_full().wrap()),
        );
    }

    let card = col().w(sc(480.0)).padding(sc(32.0)).gap(sc(22.0)).radius(sc(8.0)).fill(p.chat).shadow(sc(8.0), sc(40.0), Color::BLACK.alpha(0.35))
        .child(col().w_full().gap(sc(8.0)).items_center()
            .child(text(title).font(style(24.0, 700.0)).color(p.text))
            .child(text(sub).font(style(16.0, 400.0)).color(p.muted)))
        .child(form);
    col().w_full().h_full().center().fill(p.blurple).child(card)
}

#[allow(clippy::too_many_arguments)]
fn nav_item(key: String, label: String, glyph: Option<&str>, selected: bool, unread: bool, p: &Pal, lead: Option<El>, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let hover = if selected { p.selected } else { p.hover };
    let mut r = el().key(key).role("button").label(label.clone()).w_full().h(sc(34.0)).px(sc(8.0)).gap(sc(8.0)).center_y().radius(sc(4.0))
        .fill(if selected { p.selected } else { Color::TRANSPARENT })
        .hover(hover);
    if let Some(l) = lead {
        r = r.child(l);
    } else if let Some(glyph) = glyph {
        r = r.child(text(glyph.to_owned()).font(style(if glyph == "#" { 22.0 } else { 18.0 }, 500.0)).color(p.muted));
    }
    let strong = selected || unread;
    r = r.child(text(label).font(style(16.0, if unread { 700.0 } else { 500.0 })).color(if strong { p.text } else { p.muted }).grow(1.0));
    if unread && !selected {
        r = r.child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(p.text));
    }
    r.on_press(on)
}

fn status_dot(online: bool, p: &Pal) -> El {
    el().size(sc(10.0), sc(10.0)).radius(sc(5.0)).fill(if online { p.green } else { p.muted })
}

fn rail_view(s: &State, p: &Pal) -> El {
    let btn = |id: String, label: &str, selected: bool, _unread: bool| {
        let key = format!("guild-{id}");
        let initial = if id == DMS { "DM".to_owned() } else { initials(label) };
        let picked = id.clone();
        let is_dm = id == DMS;
        let idle = p.chat;
        let mark = el().w(sc(4.0)).h(if selected { 40.0 } else { 0.0 }).radius(sc(2.0)).fill(p.text);
        row().w_full().center_y().gap(sc(8.0))
            .child(mark)
            .child(el().key(key).role("button").label(label.to_owned()).size(sc(48.0), sc(48.0)).center()
                .radius(if selected { 16.0 } else { 24.0 })
                .fill(if selected || is_dm && selected { p.blurple } else { idle })
                .hover(p.blurple)
                .child(text(initial).font(style(if is_dm { 16.0 } else { 18.0 }, 600.0)).color(if selected { Color::WHITE } else { p.text }))
                .on_press(move |s: &mut State| s.open_guild(&picked)))
    };
    let mut rail = col().w(sc(crate::config::get().rail_width)).h_full().py(sc(12.0)).gap(sc(8.0)).fill(p.rail).scroll(ScrollSpec::default());
    rail = rail.child(btn(DMS.into(), "Direct Messages", s.guild.as_deref() == Some(DMS), s.dms_unread()));
    rail = rail.child(row().w_full().center().child(el().w(sc(32.0)).h(sc(2.0)).radius(sc(1.0)).fill(p.hover)));
    for g in &s.guilds {
        let unread = s.channels.get(&g.id).is_some_and(|cs| cs.iter().any(|c| {
            if c.is_forum() { s.forum_has_unread(&c.id) } else { s.unread.contains(&c.id) }
        }));
        rail = rail.child(btn(g.id.clone(), &g.name, s.guild.as_deref() == Some(g.id.as_str()), unread));
    }
    rail
}

fn sidebar_view(s: &State, p: &Pal) -> El {
    let (heading, chans): (String, &[Channel]) = match s.guild.as_deref() {
        Some(DMS) | None => ("Direct Messages".into(), &s.dms[..]),
        Some(id) => (
            s.guilds.iter().find(|g| g.id == id).map(|g| g.name.clone()).unwrap_or_default(),
            s.channels.get(id).map(Vec::as_slice).unwrap_or(&[]),
        ),
    };
    let mut list = col().w_full().gap(sc(2.0)).padding(sc(8.0));
    if chans.is_empty() {
        list = list.child(text("Nothing here yet.").font(style(14.0, 400.0)).color(p.muted).padding(sc(8.0)));
    }
    let ordered: Vec<&Channel> = if s.guild.as_deref().is_some_and(|g| g != DMS) { sidebar_order(chans, &s.collapsed) } else { chans.iter().collect() };
    for ch in ordered {
        let id = ch.id.clone();
        if ch.is_category() {
            let shut = s.collapsed.contains(&ch.id);
            list = list.child(
                row().key(format!("cat-{}", ch.id)).role("button").label(ch.title()).w_full().h(sc(28.0)).px(sc(6.0)).gap(sc(4.0)).center_y().hover(p.hover).radius(sc(4.0))
                    .child(text(if shut { "▸" } else { "▾" }).font(style(11.0, 600.0)).color(p.muted))
                    .child(text(ch.title().to_uppercase()).font(style(12.0, 700.0)).color(p.muted).grow(1.0))
                    .on_press(move |s: &mut State| {
                        if !s.collapsed.remove(&id) {
                            s.collapsed.insert(id.clone());
                        }
                    }),
            );
            continue;
        }
        if ch.is_voice() {
            list = list.child(
                row().key(format!("voice-{}", ch.id)).label(format!("{} (voice, unsupported)", ch.title())).w_full().h(sc(34.0)).px(sc(8.0)).gap(sc(8.0)).center_y()
                    .child(text("♪").font(style(18.0, 500.0)).color(p.muted.alpha(0.6)).w(sc(22.0)))
                    .child(text(ch.title()).font(style(16.0, 500.0)).color(p.muted.alpha(0.6)).grow(1.0)),
            );
            continue;
        }
        let lead = ch.is_dm().then(|| avatar(&ch.title(), &ch.id, 28.0, (ch.recipients.len() == 1).then(|| s.avatar_image(&ch.recipients[0])).flatten(), p));
        let glyph = if ch.is_forum() { Some("▤") } else if ch.is_dm() { None } else { Some("#") };
        let unread = if ch.is_forum() { s.forum_has_unread(&ch.id) } else { s.unread.contains(&ch.id) };
        list = list.child(nav_item(format!("chan-{}", ch.id), ch.title(), glyph, s.channel.as_deref() == Some(ch.id.as_str()), unread, p, lead,
            move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)));
    }
    let (me, me_id) = s.me.as_ref().map(|u| (u.display().to_owned(), u.id.clone())).unwrap_or_default();
    let panel = row().w_full().h(sc(54.0)).px(sc(8.0)).gap(sc(8.0)).center_y().fill(p.panel)
        .child(avatar(&me, &me_id, 34.0, s.me.as_ref().and_then(|u| s.avatar_image(u)), p))
        .child(col().grow(1.0).gap(sc(1.0))
            .child(text(me).font(style(14.0, 600.0)).color(p.text))
            .child(row().gap(sc(6.0)).center_y().child(status_dot(s.online, p))
                .child(text(if s.online { "Online" } else { "Connecting…" }).font(style(12.0, 400.0)).color(p.muted))))
        .child(el().key("settings").role("button").label("Settings").h(sc(30.0)).px(sc(10.0)).center().radius(sc(4.0)).hover(p.hover)
            .child(text("Settings").font(style(13.0, 500.0)).color(p.muted)).on_press(|s: &mut State| s.screen = Screen::Settings));
    col().w(sc(crate::config::get().sidebar_width)).h_full().fill(p.side)
        .child(row().w_full().h(sc(48.0)).px(sc(16.0)).center_y().child(text(heading).font(style(16.0, 700.0)).color(p.text)))
        .child(divider(p.edge))
        .child(col().w_full().grow(1.0).shrink().scroll(ScrollSpec::default()).child(list))
        .child(panel)
}

fn cfg_code_size() -> f32 {
    let cfg = crate::config::get();
    (cfg.font_size - 1.0).max(10.0) * cfg.scale
}

/// Discord markdown as styled, link-aware text.
fn markdown_el(src: &str, mentions: &[User], p: &Pal) -> El {
    let resolve = |kind: char, id: &str| match kind {
        '@' => mentions.iter().find(|u| u.id == id).map(|u| u.display().to_owned()),
        _ => None,
    };
    let (shown, runs) = markdown::parse(src, &resolve);
    let mut spans = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    for r in &runs {
        let f = r.flags;
        let mut sp = Span::new(r.start, r.end);
        if f.bold {
            sp = sp.bold();
        }
        if f.italic {
            sp = sp.italic();
        }
        if f.underline {
            sp = sp.underline(p.body);
        }
        if f.code {
            sp = sp.mono().bg(p.rail, 3.0);
        }
        if f.link {
            sp = sp.color(p.link).underline(p.link);
            let url = r.href.clone().unwrap_or_else(|| shown[r.start..r.end].to_owned());
            links.push(Link::new(r.start..r.end, url.clone()).href(url));
        }
        if f.mention {
            sp = sp.color(p.link).bg(p.link.alpha(0.18), 1.0).weight(500.0);
        }
        if f.strike {
            strikes.push((r.start, r.end, None));
        }
        spans.push(sp);
    }
    let mut t = rich(shown, spans).font(body_style()).color(p.body).w_full();
    for l in links {
        t = t.link(l);
    }
    t = t.on_link(|_: &mut State, url: &str, tx: &mut Tx| {
        let _ = tx.open_url(url);
    });
    if !strikes.is_empty() {
        t = t.strikes(strikes);
    }
    t
}

fn embed_color(e: &Embed, p: &Pal) -> Color {
    e.color.map(|c| Color::srgb_u8(((c >> 16) & 0xff) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8)).unwrap_or(p.hover)
}

/// A rich embed: colour bar, author/provider, title link, description, fields, picture.
fn embed_view(s: &State, e: &Embed, p: &Pal) -> El {
    let mut inner = col().grow(1.0).shrink().gap(sc(6.0)).padding(sc(12.0));
    if let Some(n) = e.provider.as_ref().and_then(|x| x.name.as_deref()).filter(|_| e.author.is_none()) {
        inner = inner.child(text(n.to_owned()).font(style(12.0, 500.0)).color(p.muted));
    }
    if let Some(n) = e.author.as_ref().and_then(|x| x.name.as_deref()) {
        inner = inner.child(text(n.to_owned()).font(style(13.0, 600.0)).color(p.text));
    }
    if let Some(t) = &e.title {
        let mut title = text(t.clone()).font(style(16.0, 700.0)).color(if e.url.is_some() { p.link } else { p.text }).w_full().wrap();
        if let Some(url) = e.url.clone().filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
            title = title.link(Link::new(0..t.len(), url.clone()).href(url)).on_link(|_: &mut State, u: &str, tx: &mut Tx| {
                let _ = tx.open_url(u);
            });
        }
        inner = inner.child(title);
    }
    if let Some(d) = e.description.as_deref().filter(|d| !d.is_empty()) {
        inner = inner.child(markdown_el(d, &[], p));
    }
    for f in &e.fields {
        inner = inner.child(col().w_full().gap(sc(2.0))
            .child(text(f.name.clone()).font(style(13.0, 700.0)).color(p.text).w_full().wrap())
            .child(markdown_el(&f.value, &[], p)));
    }
    if let Some((url, w, h)) = e.image_proxy() {
        let (w, h) = (w.unwrap_or(400).max(1) as f32, h.unwrap_or(225).max(1) as f32);
        let k = (400.0 / w).min(300.0 / h).min(1.0);
        let frame = el().w(sc((w * k).round())).h(sc((h * k).round())).radius(sc(4.0)).fill(p.hover);
        inner = inner.child(match s.images.get(url) {
            Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => frame,
        });
    }
    if let Some(t) = e.footer.as_ref().and_then(|f| f.text.as_deref()) {
        inner = inner.child(text(t.to_owned()).font(style(12.0, 500.0)).color(p.muted));
    }
    let mut card = row().w_full().radius(sc(4.0)).fill(p.rail)
        .child(el().w(sc(4.0)).h_full().fill(embed_color(e, p)))
        .child(inner);
    if let Some(img) = e.thumb_proxy().and_then(|u| s.images.get(u)) {
        card = card.child(col().padding(sc(12.0)).child(el().size(sc(72.0), sc(72.0)).radius(sc(4.0)).pixels_fit(img.pixels(), SurfaceFit::Fit)));
    }
    el().w_full().max_w(sc(520.0)).child(card)
}

/// Message text (Discord markdown) followed by its attachments.
fn message_body(s: &State, m: &Message, p: &Pal) -> El {
    if let Some(e) = s.editing.as_ref().filter(|e| e.id == m.id) {
        let input = text_input(&e.edit, body_style()).key("edit-input").label("Edit message")
            .color(p.text).w_full().padding(sc(10.0)).radius(sc(6.0)).fill(p.composer)
            .on_edit(|s: &mut State| &mut s.editing.get_or_insert_with(Editing::default).edit)
            .on_submit(|s: &mut State, tx: &mut Tx| s.commit_edit(tx));
        return col().w_full().gap(sc(4.0)).child(input)
            .child(text("Enter to save · Esc to cancel").font(style(12.0, 400.0)).color(p.muted));
    }
    let mut body = col().w_full().gap(sc(4.0));
    for block in markdown::blocks(&m.content) {
        let src = match block {
            markdown::Block::Code { lang, body: code } => {
                let mut card = col().w_full().gap(sc(4.0)).padding(sc(10.0)).radius(sc(6.0)).fill(p.rail).border(1.0, p.hover);
                if let Some(l) = lang {
                    card = card.child(text(l).font(style(11.0, 600.0)).color(p.muted));
                }
                let mut code_style = style(cfg_code_size(), 400.0);
                code_style.line_height = code_style.size * 1.4;
                let len = code.len();
                body = body.child(card.child(rich(code, vec![Span::new(0, len).mono()]).font(code_style).color(p.body).w_full()));
                continue;
            }
            markdown::Block::Text(t) if t.is_empty() => continue,
            markdown::Block::Text(t) => t,
        };
        body = body.child(markdown_el(&src, &m.mentions, p));
    }
    for e in m.embeds.iter().filter(|e| !e.is_empty()) {
        body = body.child(embed_view(s, e, p));
    }
    if !m.reactions.is_empty() {
        let mut chips = row().gap(sc(6.0));
        for r in &m.reactions {
            let (id, emoji) = (m.id.clone(), r.emoji.clone());
            let glyph = match r.emoji.image_url().and_then(|u| s.images.get(&u)) {
                Some(img) => el().size(sc(18.0), sc(18.0)).pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => text(r.emoji.label()).font(style(15.0, 500.0)).color(p.text),
            };
            let mut chip = row().key(format!("react-{}-{}", m.id, r.emoji.api_key())).role("button").label(format!("React {}", r.emoji.label()))
                    .h(sc(26.0)).px(sc(8.0)).gap(sc(6.0)).center_y().radius(sc(6.0))
                    .fill(if r.me { p.blurple.alpha(0.25) } else { p.hover }).border(1.0, if r.me { p.blurple } else { Color::TRANSPARENT })
                    .hover(p.selected)
                    .child(glyph)
                    .child(text(r.count.to_string()).font(style(13.0, 600.0)).color(if r.me { p.link } else { p.muted }));
            if !s.is_read_only_channel() { chip = chip.on_press(move |s: &mut State| s.toggle_reaction(&id, &emoji)); }
            chips = chips.child(chip);
        }
        body = body.child(chips);
    }
    if m.edited_timestamp.is_some() {
        body = body.child(text("(edited)").font(style(11.0, 400.0)).color(p.muted));
    }
    for a in &m.attachments {
        if a.is_image() {
            let [w, h] = a.fit(400.0, 300.0);
            let frame = el().w(sc(w)).h(sc(h)).radius(sc(8.0)).fill(p.hover);
            body = body.child(match s.images.get(&a.thumb_url()) {
                Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => frame,
            });
        } else {
            body = body.child(
                row().px(sc(10.0)).py(sc(6.0)).radius(sc(4.0)).fill(p.hover)
                    .child(text(a.filename.clone()).font(style(14.0, 500.0)).color(p.link)),
            );
        }
    }
    body
}

/// Reply for every message; edit and delete for our own.
fn actions(s: &State, m: &Message, p: &Pal) -> Option<El> {
    if s.editing.as_ref().is_some_and(|e| e.id == m.id) {
        return None;
    }
    let id_r = m.id.clone();
    let mut r = row().gap(sc(4.0)).center_y().child(
        el().key(format!("reply-{}", m.id)).role("button").label("Reply").h(sc(24.0)).px(sc(6.0)).center().radius(sc(4.0)).hover(p.selected)
            .child(text("↩").font(style(15.0, 500.0)).color(p.muted))
            .on_press(move |s: &mut State, tx: &mut Tx| s.start_reply(&id_r, tx)),
    );
    if s.is_mine(m) {
        let (id_e, id_d) = (m.id.clone(), m.id.clone());
        let armed = s.confirm_delete.as_deref() == Some(m.id.as_str());
        r = r
            .child(el().key(format!("edit-{}", m.id)).role("button").label("Edit message").h(sc(24.0)).px(sc(6.0)).center().radius(sc(4.0)).hover(p.selected)
                .child(text("✎").font(style(15.0, 500.0)).color(p.muted))
                .on_press(move |s: &mut State, tx: &mut Tx| s.start_edit(&id_e, tx)))
            .child(el().key(format!("del-{}", m.id)).role("button").label("Delete message").h(sc(24.0)).px(sc(6.0)).center().radius(sc(4.0))
                .fill(if armed { p.danger.alpha(0.2) } else { Color::TRANSPARENT }).hover(p.danger.alpha(0.2))
                .child(text(if armed { "Sure?" } else { "✕" }).font(style(if armed { 12.0 } else { 14.0 }, 600.0)).color(p.danger))
                .on_press(move |s: &mut State| s.delete_message(&id_d)));
    }
    Some(r)
}

/// The "replying to" line above a reply.
fn reply_preview(m: &Message, p: &Pal) -> Option<El> {
    let r = m.referenced_message.as_deref()?;
    let snippet: String = r.content.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(90).collect();
    let snippet = if snippet.is_empty() && !r.attachments.is_empty() { "Click to see attachment".to_owned() } else { snippet };
    Some(row().gap(sc(6.0)).center_y()
        .child(text("↳").font(style(13.0, 500.0)).color(p.muted))
        .child(text(format!("@{}", r.author.display())).font(style(13.0, 600.0)).color(p.muted))
        .child(text(snippet).font(style(13.0, 400.0)).color(p.muted)))
}

fn date_separator(label: &str, p: &Pal) -> El {
    row().w_full().px(sc(16.0)).py(sc(10.0)).gap(sc(10.0)).center_y()
        .child(el().grow(1.0).h(sc(1.0)).fill(p.edge))
        .child(text(label.to_owned()).font(style(12.0, 600.0)).color(p.muted))
        .child(el().grow(1.0).h(sc(1.0)).fill(p.edge))
}

fn messages_view(s: &State, p: &Pal) -> El {
    let cfg = crate::config::get();
    let mut msgs = col().w_full().py(sc(16.0)).gap(0.0);
    let list = s.channel.as_ref().and_then(|c| s.messages.get(c));
    if list.is_none_or(|l| l.is_empty()) {
        msgs = msgs.child(text("No messages yet. Say hi!").font(style(16.0, 400.0)).color(p.muted).padding(sc(16.0)));
    }
    if list.is_some_and(|l| !l.is_empty()) {
        let done = s.channel.as_ref().is_some_and(|c| s.exhausted.contains(c));
        msgs = msgs.child(if done {
            row().w_full().center().py(sc(8.0)).child(text("This is the start of the conversation.").font(style(13.0, 500.0)).color(p.muted))
        } else {
            row().w_full().center().py(sc(8.0)).child(
                el().key("load-older").role("button").disabled(s.loading_older).h(sc(32.0)).px(sc(14.0)).center().radius(sc(4.0)).fill(p.hover).hover(p.selected)
                    .child(text(if s.loading_older { "Loading…" } else { "Load older messages" }).font(style(13.0, 600.0)).color(p.link))
                    .on_press(|s: &mut State| s.load_older()),
            )
        });
    }
    let gutter = if cfg.compact { 0.0 } else { cfg.avatar_size };
    let mut prev: Option<&Message> = None;
    for m in list.into_iter().flatten() {
        let new_day = prev.is_none_or(|pm| pm.date_key() != m.date_key());
        if new_day && !m.date_label().is_empty() {
            msgs = msgs.child(date_separator(&m.date_label(), p));
        }
        let first = new_day || m.starts_group_after(prev, GROUP_MINUTES);
        prev = Some(m);
        let body = message_body(s, m, p);
        let name_row = row().gap(sc(8.0)).center_y()
            .child(text(m.author.display().to_owned()).font(style(cfg.font_size, 600.0)).color(p.text))
            .child(text(m.clock().to_owned()).font(style(12.0, 400.0)).color(p.muted));
        let line = if first {
            msgs = msgs.child(el().h(sc(cfg.message_spacing)));
            let mut r = row().key(format!("msg-{}", m.id)).w_full().gap(sc(16.0)).px(sc(16.0)).py(sc(2.0)).hover(p.hover.alpha(0.5));
            if !cfg.compact {
                r = r.child(avatar(m.author.display(), &m.author.id, cfg.avatar_size, s.avatar_image(&m.author), p));
            }
        r.child(col().grow(1.0).shrink().gap(sc(2.0)).children(reply_preview(m, p)).child(name_row).child(body)).children((!s.is_read_only_channel()).then(|| actions(s, m, p)).flatten())
        } else {
            let mut r = row().key(format!("msg-{}", m.id)).w_full().gap(sc(16.0)).px(sc(16.0)).py(sc(1.0)).hover(p.hover.alpha(0.5));
            if !cfg.compact {
                r = r.child(el().w(sc(gutter)));
            }
        r.child(col().grow(1.0).shrink().children(reply_preview(m, p)).child(body)).children((!s.is_read_only_channel()).then(|| actions(s, m, p)).flatten())
        };
        msgs = msgs.child(line);
    }
    col().key("messages").w_full().grow(1.0).shrink()
        .scroll(ScrollSpec { stick_bottom: true }).scroll_edge_fade(16.0).child(msgs)
}

/// First line of the channel topic, shortened.
fn topic_line(c: Option<&Channel>) -> String {
    let t = c.and_then(|c| c.topic.as_deref()).unwrap_or("").lines().next().unwrap_or("").trim();
    if t.chars().count() > 90 { format!("{}…", t.chars().take(90).collect::<String>()) } else { t.to_owned() }
}

fn thread_author(s: &State, thread: &Channel) -> String {
    if let Some(author) = &thread.starter_author { return author.display().to_owned(); }
    if let Some(owner) = thread.owner_id.as_deref() {
        if let Some(name) = s.guild.as_ref().and_then(|g| s.members.get(g)).into_iter().flatten().find_map(|item| {
            match item { MemberItem::Member { user, .. } if user.id == owner => Some(user.display().to_owned()), _ => None }
        }) { return name; }
        return format!("user {owner}");
    }
    "Unknown author".into()
}

fn thread_tags(forum: &Channel, thread: &Channel) -> String {
    thread.applied_tags.iter().filter_map(|id| forum.available_tags.iter().find(|tag| tag.id == *id).map(|tag| tag.name.as_str()))
        .collect::<Vec<_>>().join(" · ")
}

fn forum_view(s: &State, p: &Pal) -> El {
    let Some(forum) = s.current_channel() else { return el() };
    let forum_id = forum.id.clone();
    let mut list = col().w_full().grow(1.0).shrink().scroll(ScrollSpec::default());
    if s.forum_loading.contains(&forum_id) {
        list = list.child(text("Loading active posts…").font(style(15.0, 400.0)).color(p.muted).padding(sc(20.0)));
    } else {
        let threads = s.threads.get(&forum_id).map(Vec::as_slice).unwrap_or(&[]);
        if threads.is_empty() {
            let label = if s.forum_loaded.contains(&forum_id) { "No active posts in this forum." } else { "Posts have not been loaded yet." };
            let refresh = forum_id.clone();
            list = list.child(col().w_full().items_center().gap(sc(8.0)).padding(sc(24.0))
                .child(text(label).font(style(15.0, 400.0)).color(p.muted))
                .child(el().key("forum-refresh").role("button").label("Refresh posts").h(sc(30.0)).px(sc(12.0)).center().radius(sc(4.0)).fill(p.hover).hover(p.selected)
                    .child(text("Refresh").font(style(13.0, 600.0)).color(p.link))
                    .on_press(move |s: &mut State| { s.forum_loading.insert(refresh.clone()); s.cmd(Cmd::OpenForum(refresh.clone())); })));
        } else {
            list = list.child(text("Active posts").font(style(13.0, 700.0)).color(p.muted).padding(sc(16.0)));
            for thread in threads {
                let id = thread.id.clone();
                let mut details = vec![format!("Started by {}", thread_author(s, thread))];
                if let Some(count) = thread.message_count { details.push(format!("{count} messages")); }
                if let Some(meta) = &thread.thread_metadata {
                    if meta.locked { details.push("Locked".into()); }
                    if meta.archived { details.push("Archived".into()); }
                }
                let tags = thread_tags(forum, thread);
                let selected = s.channel.as_deref() == Some(thread.id.as_str());
                let unread = s.unread.contains(&thread.id);
                list = list.child(row().key(format!("forum-post-{}", thread.id)).role("button").label(thread.title()).w_full().px(sc(16.0)).py(sc(12.0)).gap(sc(12.0)).center_y().radius(sc(6.0))
                    .fill(if selected { p.selected } else { Color::TRANSPARENT }).hover(p.hover)
                    .child(text(if unread { "●" } else { "▤" }).font(style(17.0, 600.0)).color(if unread { p.blurple } else { p.muted }))
                    .child(col().grow(1.0).shrink().gap(sc(4.0))
                        .child(text(thread.title()).font(style(16.0, if unread { 700.0 } else { 600.0 })).color(p.text).w_full().wrap())
                        .child(text(details.join(" · ")).font(style(12.0, 400.0)).color(p.muted).w_full().wrap())
                        .children((!tags.is_empty()).then(|| text(format!("Tags: {tags}")).font(style(12.0, 500.0)).color(p.link).w_full().wrap())))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)));
                list = list.child(divider(p.edge));
            }
        }
    }
    col().key("forum-posts").w_full().grow(1.0).shrink().child(list)
}

fn main_view(s: &State, dark: bool) -> El {
    let p = pal(dark);
    let cur = s.current_channel();
    let title = cur.map(|c| c.title());
    let is_dm = cur.is_some_and(|c| c.is_dm());
    let is_forum = cur.is_some_and(Channel::is_forum);
    let is_thread = cur.is_some_and(Channel::is_thread);
    let thread_parent = cur.filter(|c| c.is_thread()).and_then(|c| c.parent_id.as_deref()).and_then(|id| s.channel(id));
    let mut head = row().w_full().h(sc(48.0)).px(sc(16.0)).gap(sc(8.0)).center_y();
    if let Some(parent) = thread_parent {
        let parent_id = parent.id.clone();
        head = head.child(el().key("thread-back").role("button").label(format!("Back to {}", parent.title())).h(sc(30.0)).px(sc(8.0)).center().radius(sc(4.0)).hover(p.hover)
            .child(text(format!("‹ {}", parent.title())).font(style(13.0, 600.0)).color(p.link))
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&parent_id, tx)));
    } else if title.is_some() && !is_dm {
        head = head.child(text(if is_forum { "▤" } else { "#" }).font(style(if is_forum { 18.0 } else { 24.0 }, 500.0)).color(p.muted));
    }
    head = head
        .child(text(title.clone().unwrap_or_else(|| "runecord".into())).font(style(16.0, 700.0)).color(p.text))
        .child(text(topic_line(cur)).font(style(13.0, 400.0)).color(p.muted).grow(1.0))
        .child(el().key("members-toggle").role("button").label("Toggle members").h(sc(28.0)).px(sc(10.0)).center().radius(sc(4.0)).hover(p.hover)
            .child(text("Members").font(style(13.0, 600.0)).color(p.muted))
            .on_press(|s: &mut State| tweak(s, |c| c.show_members = !c.show_members)))
        .child(row().gap(sc(6.0)).center_y().child(status_dot(s.online, &p))
            .child(text(if s.online { "Online" } else { "Offline" }).font(style(13.0, 500.0)).color(p.muted)));

    let mut main = col().grow(1.0).shrink().h_full().fill(p.chat).child(head).child(divider(p.edge));
    if title.is_none() {
        main = main.child(col().w_full().grow(1.0).center().gap(sc(8.0))
            .child(text("Pick a conversation").font(style(24.0, 700.0)).color(p.text))
            .child(text("Choose a server and channel, or open a direct message.").font(style(16.0, 400.0)).color(p.muted)));
    } else if is_forum {
        main = main.child(forum_view(s, &p));
    } else {
        main = main.child(messages_view(s, &p));
    }
    let mut footer = col().w_full().px(sc(16.0)).gap(sc(8.0));
    if let Some(n) = &s.notice {
        footer = footer.child(
            el().key("notice").role("button").label("Dismiss").w_full().padding(sc(12.0)).radius(sc(4.0))
                .fill(p.danger.alpha(0.14)).hover(p.danger.alpha(0.22))
                .child(text(format!("{n}  (click to dismiss)")).font(style(14.0, 500.0)).color(p.danger).w_full().wrap())
                .on_press(|s: &mut State| s.notice = None),
        );
    }
    let can_send = s.channel.is_some() && !is_forum && !is_thread && !s.draft.text.trim().is_empty();
    let placeholder = match (&title, is_dm) {
        (Some(t), true) => format!("Message @{t}"),
        (Some(t), false) => format!("Message #{t}"),
        _ => "Select a channel to chat".into(),
    };
    let bar = if is_forum {
        row().w_full().h(sc(40.0)).px(sc(12.0)).center_y().radius(sc(8.0)).fill(p.composer)
            .child(text("Choose a post to read its conversation.").font(style(13.0, 500.0)).color(p.muted))
    } else if is_thread {
        row().w_full().h(sc(40.0)).px(sc(12.0)).center_y().radius(sc(8.0)).fill(p.composer)
            .child(text("Read-only thread view · replies are not supported yet.").font(style(13.0, 500.0)).color(p.muted))
    } else {
        let composer = text_input(&s.draft, body_style()).key("composer").label("Message")
            .placeholder(placeholder, p.muted).color(p.text).grow(1.0).h(sc(44.0)).padding(sc(12.0))
            .on_edit(|s: &mut State| &mut s.draft).on_submit(|s: &mut State, tx: &mut Tx| s.send_draft(tx));
        let mut bar = row().w_full().h(sc(44.0)).gap(sc(6.0)).center_y().radius(sc(8.0)).fill(p.composer).child(composer);
        if can_send {
            bar = bar.child(el().key("send").role("button").label("Send").h(sc(32.0)).px(sc(14.0)).mr(6.0).center().radius(sc(4.0))
                .fill(p.blurple).hover(p.blurple_hover)
                .child(text("Send").font(style(14.0, 600.0)).color(Color::WHITE))
                .on_press(|s: &mut State, tx: &mut Tx| s.send_draft(tx)));
        }
        bar
    };
    if let Some(t) = s.reply_target() {
        footer = footer.child(
            row().w_full().h(sc(32.0)).px(sc(12.0)).gap(sc(8.0)).center_y().radius(sc(6.0)).fill(p.hover)
                .child(text(format!("Replying to {}", t.author.display())).font(style(13.0, 500.0)).color(p.muted).grow(1.0))
                .child(el().key("reply-cancel").role("button").label("Cancel reply").h(sc(24.0)).px(sc(6.0)).center().radius(sc(4.0)).hover(p.selected)
                    .child(text("✕").font(style(13.0, 600.0)).color(p.muted))
                    .on_press(|s: &mut State| s.replying = None)),
        );
    }
    footer = footer.child(bar);
    if !is_forum && !is_thread {
        footer = footer.child(el().h(sc(20.0)).px(sc(4.0)).center_y().child(text(s.typing_line()).font(style(12.0, 600.0)).color(p.muted)));
    }
    main = main.child(footer);

    row().w_full().h_full().fill(p.chat)
        .child(rail_view(s, &p)).child(sidebar_view(s, &p)).child(divider_v(p.edge)).child(main)
        .children(members_view(s, &p).map(|m| [divider_v(p.edge), m]).into_iter().flatten())
}

fn switcher_view(s: &State, dark: bool) -> El {
    let p = pal(dark);
    let Some(sw) = &s.switcher else { return el() };
    let entries = s.switcher_entries();
    let sel = sw.sel.min(entries.len().saturating_sub(1));
    let mut list = col().w_full().gap(sc(2.0)).padding(sc(8.0));
    if entries.is_empty() {
        list = list.child(text("No matches").font(style(14.0, 400.0)).color(p.muted).padding(sc(8.0)));
    }
    for (i, e) in entries.into_iter().enumerate() {
        let target = e.target.clone();
        list = list.child(
            row().key(format!("sw-{i}")).role("button").label(e.label.clone()).w_full().h(sc(36.0)).px(sc(10.0)).gap(sc(10.0)).center_y().radius(sc(4.0))
                .fill(if i == sel { p.selected } else { Color::TRANSPARENT }).hover(p.hover)
                .child(text(e.glyph).font(style(16.0, 500.0)).color(p.muted).w(sc(18.0)))
                .child(text(e.label).font(style(15.0, 600.0)).color(p.text).grow(1.0))
                .child(text(e.hint).font(style(12.0, 500.0)).color(p.muted))
                .on_press(move |s: &mut State, tx: &mut Tx| s.pick(target.clone(), tx)),
        );
    }
    let input = text_input(&sw.query, body_style()).key("switcher-input").label("Jump to")
        .placeholder("Where would you like to go?", p.muted).color(p.text).w_full().h(sc(48.0)).padding(sc(14.0))
        .on_edit(|s: &mut State| &mut s.switcher.get_or_insert_with(Switcher::default).query);
    let panel = col().w(sc(540.0)).radius(sc(8.0)).fill(p.side).border(1.0, p.hover)
        .child(input).child(divider(p.edge)).child(list);
    col().key("switcher").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(Color::BLACK.alpha(0.55))
        .items_center().pt(sc(110.0)).child(panel)
        .on_press(|s: &mut State| s.switcher = None)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = match crate::config::get().theme {
        crate::config::Mode::Auto => cx.system_dark(),
        crate::config::Mode::Dark => true,
        crate::config::Mode::Light => false,
    };
    match s.screen {
        Screen::Login => login_view(s, dark),
        Screen::Main if s.switcher.is_some() => el().w_full().h_full().child(main_view(s, dark)).child(switcher_view(s, dark)),
        Screen::Main => main_view(s, dark),
        Screen::Settings => settings_view(s, dark),
    }
}


fn status_color(status: &str, p: &Pal) -> Color {
    match status {
        "online" => p.green,
        "idle" => c("#f0b232"),
        "dnd" => c("#f23f42"),
        _ => p.muted,
    }
}

/// The online-members panel: group headers and members, stopping at the offline group.
fn members_view(s: &State, p: &Pal) -> Option<El> {
    let guild = s.guild.as_deref().filter(|g| *g != DMS)?;
    if !crate::config::get().show_members {
        return None;
    }
    let mut list = col().w_full().padding(sc(8.0)).gap(sc(2.0));
    match s.members.get(guild) {
        None => list = list.child(text("Loading members…").font(style(13.0, 500.0)).color(p.muted).padding(sc(8.0))),
        Some(items) => {
            for item in items {
                match item {
                    MemberItem::Group { id, .. } if id == "offline" => break,
                    MemberItem::Group { id, count } => {
                        let name = if id == "online" { "ONLINE".to_owned() } else { "MEMBERS".to_owned() };
                        list = list.child(text(format!("{name} — {count}")).font(style(12.0, 700.0)).color(p.muted).padding(sc(8.0)));
                    }
                    MemberItem::Member { user, status } => {
                        list = list.child(
                            row().key(format!("member-{}", user.id)).w_full().h(sc(42.0)).px(sc(8.0)).gap(sc(10.0)).center_y().radius(sc(4.0)).hover(p.hover)
                                .child(avatar(user.display(), &user.id, 32.0, s.avatar_image(user), p))
                                .child(text(user.display().to_owned()).font(style(15.0, 500.0)).color(p.muted).grow(1.0))
                                .child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(status_color(status, p))),
                        );
                    }
                }
            }
        }
    }
    Some(col().w(sc(240.0)).h_full().fill(p.side)
        .child(row().w_full().h(sc(48.0)).px(sc(16.0)).center_y().child(text("Members").font(style(16.0, 700.0)).color(p.text)))
        .child(divider(p.edge))
        .child(col().w_full().grow(1.0).shrink().scroll(ScrollSpec::default()).child(list)))
}

fn tweak(s: &mut State, f: impl FnOnce(&mut Config)) {
    if let Err(e) = crate::config::update(f) {
        s.notice = Some(e);
    }
}

fn darken(hex: &str) -> String {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x5865f2);
    let f = |v: u32| (v as f32 * 0.8) as u32;
    format!("#{:02x}{:02x}{:02x}", f((n >> 16) & 255), f((n >> 8) & 255), f(n & 255))
}

fn segment(key: &str, label: &str, on: bool, p: &Pal, press: impl Fn(&mut State) + 'static) -> El {
    el().key(key.to_owned()).role("button").h(sc(32.0)).px(sc(14.0)).center().radius(sc(4.0))
        .fill(if on { p.blurple } else { p.input }).hover(if on { p.blurple_hover } else { p.hover })
        .child(text(label.to_owned()).font(style(14.0, 600.0)).color(if on { Color::WHITE } else { p.muted }))
        .on_press(press)
}

fn stepper(key: &str, value: String, p: &Pal, minus: impl Fn(&mut State) + 'static, plus: impl Fn(&mut State) + 'static) -> El {
    row().gap(sc(8.0)).center_y()
        .child(segment(&format!("{key}-minus"), "−", false, p, minus))
        .child(el().w(sc(56.0)).center().child(text(value).font(style(15.0, 600.0)).color(p.text)))
        .child(segment(&format!("{key}-plus"), "+", false, p, plus))
}

fn setting_row(label: &str, hint: &str, p: &Pal, control: El) -> El {
    row().w_full().py(sc(12.0)).gap(sc(16.0)).center_y()
        .child(col().grow(1.0).gap(sc(2.0))
            .child(text(label.to_owned()).font(style(16.0, 600.0)).color(p.text))
            .child(text(hint.to_owned()).font(style(13.0, 400.0)).color(p.muted)))
        .child(control)
}

fn settings_view(s: &State, dark: bool) -> El {
    let p = pal(dark);
    let cfg = crate::config::get();
    let mode = |key: &str, label: &str, m: Mode| {
        segment(key, label, cfg.theme == m, &p, move |s: &mut State| tweak(s, |c| c.theme = m))
    };
    let swatches = ["#5865f2", "#3ba55d", "#eb459e", "#faa61a", "#ed4245", "#00a8fc"];
    let mut accents = row().gap(sc(8.0)).center_y();
    for (i, hex) in swatches.iter().enumerate() {
        let hex = hex.to_string();
        let chosen = cfg.dark.accent.as_deref().unwrap_or("#5865f2") == hex;
        accents = accents.child(
            el().key(format!("accent-{i}")).role("button").label(format!("Accent {hex}")).size(sc(28.0), sc(28.0)).radius(sc(14.0))
                .fill(c(&hex)).border(if chosen { 3.0 } else { 0.0 }, p.text)
                .on_press(move |s: &mut State| {
                    let h = hex.clone();
                    tweak(s, move |c| {
                        for t in [&mut c.dark, &mut c.light] {
                            t.accent = Some(h.clone());
                            t.accent_hover = Some(darken(&h));
                        }
                    })
                }),
        );
    }
    let toggle = |key: &str, on: bool, f: fn(&mut Config)| {
        segment(key, if on { "On" } else { "Off" }, on, &p, move |s: &mut State| tweak(s, f))
    };
    let me = s.me.as_ref().map(|u| u.display().to_owned()).unwrap_or_default();
    let body = col().w_full().gap(sc(4.0))
        .child(text("Appearance").font(style(12.0, 700.0)).color(p.muted).padding(sc(4.0)))
        .child(setting_row("Theme", "Follow the system or force one.", &p,
            row().gap(sc(6.0)).child(mode("theme-auto", "Auto", Mode::Auto)).child(mode("theme-dark", "Dark", Mode::Dark)).child(mode("theme-light", "Light", Mode::Light))))
        .child(divider(p.edge))
        .child(setting_row("Accent colour", "Buttons, selection and links.", &p, accents))
        .child(divider(p.edge))
        .child(setting_row("Text size", "Message text, in points.", &p, stepper("font", format!("{:.0}", cfg.font_size), &p,
            |s: &mut State| tweak(s, |c| c.font_size -= 1.0), |s: &mut State| tweak(s, |c| c.font_size += 1.0))))
        .child(divider(p.edge))
        .child(setting_row("Interface scale", "Scales everything, text and spacing.", &p, stepper("scale", format!("{:.1}×", cfg.scale), &p,
            |s: &mut State| tweak(s, |c| c.scale = ((c.scale - 0.1) * 10.0).round() / 10.0),
            |s: &mut State| tweak(s, |c| c.scale = ((c.scale + 0.1) * 10.0).round() / 10.0))))
        .child(divider(p.edge))
        .child(setting_row("Channel list width", "Pixels, before scale.", &p, stepper("sidebar", format!("{:.0}", cfg.sidebar_width), &p,
            |s: &mut State| tweak(s, |c| c.sidebar_width -= 20.0), |s: &mut State| tweak(s, |c| c.sidebar_width += 20.0))))
        .child(divider(p.edge))
        .child(setting_row("Compact messages", "Hide avatars and tighten spacing.", &p, toggle("compact", cfg.compact, |c| c.compact = !c.compact)))
        .child(divider(p.edge))
        .child(setting_row("Members panel", "Show online members of the current server.", &p, toggle("members", cfg.show_members, |c| c.show_members = !c.show_members)))
        .child(el().h(sc(16.0)))
        .child(text("Account").font(style(12.0, 700.0)).color(p.muted).padding(sc(4.0)))
        .child(setting_row(&format!("Logged in as {me}"), "Removes the saved login from the OS keyring.", &p,
            el().key("settings-logout").role("button").h(sc(32.0)).px(sc(14.0)).center().radius(sc(4.0)).fill(p.danger.alpha(0.18)).hover(p.danger.alpha(0.3))
                .child(text("Log out").font(style(14.0, 600.0)).color(p.danger)).on_press(|s: &mut State| s.logout())))
        .child(el().h(sc(8.0)))
        .child(text(format!("Config file: {}", crate::config::path().display())).font(style(12.0, 400.0)).color(p.muted).w_full().wrap());
    let page = col().w(sc(620.0)).gap(sc(16.0)).padding(sc(32.0))
        .child(row().w_full().center_y()
            .child(text("Settings").font(style(24.0, 700.0)).color(p.text).grow(1.0))
            .child(el().key("settings-done").role("button").h(sc(36.0)).px(sc(18.0)).center().radius(sc(4.0)).fill(p.blurple).hover(p.blurple_hover)
                .child(text("Done").font(style(14.0, 600.0)).color(Color::WHITE)).on_press(|s: &mut State| s.screen = Screen::Main)))
        .child(body);
    row().w_full().h_full().fill(p.chat).justify_center().child(col().h_full().scroll(ScrollSpec::default()).child(page))
}

fn demo_user(id: &str, n: &str) -> User {
    User { id: id.into(), username: n.to_lowercase(), global_name: Some(n.into()), avatar: None }
}

/// A solid-colour PNG for scenes.
fn demo_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let k = (x * 255 / w) as u8 / 2;
            px.extend_from_slice(&[rgb[0].saturating_add(k), rgb[1].saturating_add((y * 120 / h) as u8), rgb[2], 255]);
        }
    }
    rune::encode_png_rgba8(w, h, &px).expect("png")
}

fn scene_main(s: &mut State) {
    let chan = |id: &str, name: &str| Channel { id: id.into(), kind: 0, name: Some(name.into()), ..Default::default() };
    let msg = |id: &str, uid: &str, who: &str, at: &str, body: &str| Message {
        id: id.into(), channel_id: "20".into(), content: body.into(), author: demo_user(uid, who),
        timestamp: format!("2026-12-20T{at}:03.000000+00:00"), attachments: vec![], mentions: vec![], ..Default::default()
    };
    s.screen = Screen::Main;
    s.online = true;
    s.me = Some(demo_user("1", "Ann"));
    s.guilds = vec![
        Guild { id: "100".into(), name: "Rune Club".into() },
        Guild { id: "101".into(), name: "Rust Lang".into() },
        Guild { id: "102".into(), name: "Game Night".into() },
    ];
    let mut cat = chan("10", "Text Channels");
    cat.kind = 4;
    let mut voice = chan("12", "Lounge");
    voice.kind = 2;
    voice.parent_id = Some("11".into());
    let mut cat2 = chan("11", "Voice");
    cat2.kind = 4;
    cat2.position = 1;
    let mut general = chan("20", "general");
    general.parent_id = Some("10".into());
    general.topic = Some("Talk about anything. Be nice.".into());
    let mut random = chan("22", "random");
    random.parent_id = Some("10".into());
    random.position = 1;
    let mut tell = chan("23", "show-and-tell");
    tell.parent_id = Some("10".into());
    tell.position = 2;
    s.channels.insert("100".into(), vec![cat, general, random, tell, cat2, voice]);
    s.unread.insert("22".into());
    s.members.insert("100".into(), vec![
        MemberItem::Group { id: "online".into(), count: 3 },
        MemberItem::Member { user: demo_user("1", "Ann"), status: "online".into() },
        MemberItem::Member { user: demo_user("9", "Bob"), status: "idle".into() },
        MemberItem::Member { user: demo_user("8", "Cleo"), status: "dnd".into() },
        MemberItem::Group { id: "offline".into(), count: 12 },
    ]);
    s.guild = Some("100".into());
    s.channel = Some("20".into());
    s.messages.insert("20".into(), vec![
        msg("11", "9", "Bob", "05:57", "Has anyone tried the new GPU renderer?"),
        msg("12", "9", "Bob", "05:58", "It draws the whole window in one pass."),
        msg("13", "8", "Cleo", "05:59", "Yes, it is smooth. A much longer message follows so that wrapping is visible in the message column of the window."),
        msg("14", "1", "Ann", "06:01", "Nice. I am building a Discord client with it."),
        msg("15", "1", "Ann", "06:01", "Login, servers, history and live messages already work."),
    ]);
    // Markdown, a mention, an avatar and an image attachment.
    let cache = ImageCache::new(std::sync::Arc::new(|| {}));
    let mut bob = demo_user("9", "Bob");
    bob.avatar = Some("bobhash".into());
    let list = s.messages.get_mut("20").expect("scene messages");
    list[0].author = bob.clone();
    list[1].author = bob.clone();
    list[2].content = "**Yes**, it is *smooth*, __underlined__ and ~~slow~~. Try `cargo run` or see https://example.com/docs. Hi <@1>!".into();
    list[2].mentions = vec![demo_user("1", "Ann")];
    list[4].attachments = vec![crate::model::Attachment {
        filename: "shot.png".into(),
        url: "https://cdn.discordapp.com/attachments/1/2/shot.png".into(),
        content_type: Some("image/png".into()),
        width: Some(1200),
        height: Some(700),
    }];
    let thumb = list[4].attachments[0].thumb_url();
    list[3].content = "Here is the loop:\n```rust\nfn main() {\n    for i in 0..3 {\n        println!(\"hello {i}\");\n    }\n}\n```\nand `inline` too.".into();
    list[2].embeds = vec![Embed {
        title: Some("Rune: a native UI framework".into()),
        description: Some("GPU-drawn, **hot-reloadable** and small. See https://example.com for more.".into()),
        url: Some("https://example.com".into()),
        color: Some(0x5865f2),
        provider: Some(crate::model::EmbedText { name: Some("Example".into()), text: None }),
        fields: vec![crate::model::EmbedField { name: "Stars".into(), value: "1.2k".into(), inline: true }],
        footer: Some(crate::model::EmbedText { name: None, text: Some("Posted today".into()) }),
        ..Default::default()
    }];
    let up = crate::model::Emoji { id: None, name: Some("+1".into()), animated: false };
    let wave = crate::model::Emoji { id: Some("5".into()), name: Some("wave".into()), animated: false };
    list[4].reactions = vec![Reaction { emoji: up, count: 3, me: true }, Reaction { emoji: wave.clone(), count: 1, me: false }];
    let parent = list[0].clone();
    list[1].referenced_message = Some(Box::new(parent));
    s.replying = Some("12".into());
    s.images.insert(thumb, cache.load(demo_png(480, 280, [40, 60, 200])));
    s.images.insert(bob.avatar_url().expect("avatar"), cache.load(demo_png(64, 64, [200, 80, 60])));
    s.images.insert(wave.image_url().expect("emoji url"), cache.load(demo_png(32, 32, [240, 190, 40])));
    s.cache = Some(cache);
}

fn scene_login_error(s: &mut State) {
    s.login_error = Some("Login or password is invalid.".into());
    s.email = TextEdit::new("ann@example.com");
}

fn scene_login_mfa(s: &mut State) {
    s.mfa = Some(MfaPrompt { ticket: "t".into(), totp: true, sms: true, use_sms: false, sms_sent: false });
    s.mfa_code = TextEdit::new("123");
}

fn scene_embed(s: &mut State) {
    scene_main(s);
    s.replying = None;
    let list = s.messages.get_mut("20").expect("scene messages");
    list.drain(3..);
    list.drain(..2);
}

fn scene_forum(s: &mut State) {
    scene_main(s);
    let forum = Channel {
        id: "30".into(), kind: 15, name: Some("help-and-support".into()), parent_id: Some("10".into()),
        topic: Some("Ask questions and share answers.".into()), position: 3,
        available_tags: vec![ForumTag { id: "tag-q".into(), name: "Question".into(), emoji_name: Some("❓".into()), ..Default::default() }],
        ..Default::default()
    };
    s.channels.get_mut("100").expect("scene guild channels").push(forum);
    let thread = |id: &str, name: &str, owner: &str, last: &str, count: u32| Channel {
        id: id.into(), kind: 11, name: Some(name.into()), parent_id: Some("30".into()), owner_id: Some(owner.into()),
        last_message_id: Some(last.into()), message_count: Some(count), member_count: Some(4), applied_tags: vec!["tag-q".into()],
        thread_metadata: Some(ThreadMetadata { locked: id == "32", ..Default::default() }),
        starter_author: Some(demo_user(owner, if owner == "9" { "Bob" } else { "Cleo" })), ..Default::default()
    };
    s.threads.insert("30".into(), vec![
        thread("31", "How do I load a texture?", "9", "9002", 8),
        thread("32", "Renderer crashes on launch", "8", "9004", 3),
    ]);
    s.forum_loaded.insert("30".into());
    s.unread.insert("32".into());
    s.channel = Some("30".into());
    s.replying = None;
}

fn scene_thread(s: &mut State) {
    scene_forum(s);
    s.channel = Some("31".into());
    let starter = Message { id: "31".into(), channel_id: "31".into(), content: "What's the expected URL shape for textures?".into(),
        author: demo_user("9", "Bob"), timestamp: "2026-12-20T05:58:03.000000+00:00".into(), ..Default::default() };
    let reply = Message { id: "32".into(), channel_id: "31".into(), content: "Put them under `assets/` and use a relative path.".into(),
        author: demo_user("8", "Cleo"), timestamp: "2026-12-20T06:01:03.000000+00:00".into(), ..Default::default() };
    s.messages.insert("31".into(), vec![starter, reply]);
}

fn scene_forum_empty(s: &mut State) {
    scene_forum(s);
    s.threads.insert("30".into(), vec![]);
}

fn scene_switcher(s: &mut State) {
    scene_main(s);
    s.dms = vec![Channel { id: "7".into(), kind: 1, recipients: vec![demo_user("9", "Bob")], ..Default::default() }];
    s.guilds.truncate(2);
    let mut sw = Switcher::default();
    sw.query.text = "r".into();
    s.switcher = Some(sw);
}

fn scene_settings(s: &mut State) {
    scene_main(s);
    s.screen = Screen::Settings;
}

fn scene_login_token(s: &mut State) {
    s.login_mode = LoginMode::Token;
}

pub fn spec() -> AppSpec<State> {
    AppSpec {
        scenes: &[
            ("main", scene_main),
            ("login-error", scene_login_error),
            ("login-mfa", scene_login_mfa),
            ("login-token", scene_login_token),
            ("settings", scene_settings),
            ("switcher", scene_switcher),
            ("embed", scene_embed),
            ("forum", scene_forum),
            ("thread", scene_thread),
            ("forum-empty", scene_forum_empty),
        ],
        setup: Some(|s: &mut State, waker| {
            // RUNECORD_API / RUNECORD_GATEWAY point the app at a test server (see examples/mock_discord.rs);
            // the keyring is left alone then.
            let api = std::env::var("RUNECORD_API").ok();
            let gateway = std::env::var("RUNECORD_GATEWAY").ok();
            // Headless scene snapshots (--scene/--snap) must never log in to a real account.
            let headless = std::env::args().any(|a| a == "--scene" || a == "--snap");
            s.persist_token = api.is_none() && gateway.is_none() && !headless;
            s.cache = Some(ImageCache::new(waker.clone()));
            s.worker = Some(worker::start(
                waker,
                api.unwrap_or_else(|| crate::api::DEFAULT_BASE.into()),
                gateway.unwrap_or_else(|| crate::gateway::DEFAULT_URL.into()),
            ));
            if s.persist_token
                && let Some(token) = auth::load()
            {
                s.login(token);
            }
        }),
        poll: Some(|s: &mut State, now, tx: &mut Tx| s.tick(now, tx)),
        ..AppSpec::new("runecord", (1040.0, 680.0), State::default, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(channel: &str, author: &str) -> Message {
        Message {
            id: "1".into(), channel_id: channel.into(), content: "x".into(), author: demo_user(author, "X"),
            timestamp: "2026-12-20T05:59:03.000000+00:00".into(), attachments: vec![], mentions: vec![], ..Default::default()
        }
    }

    #[test]
    fn switcher_filters_ranks_and_picks() {
        let mut s = State::default();
        scene_switcher(&mut s);
        let labels = |s: &State| s.switcher_entries().into_iter().map(|e| e.label).collect::<Vec<_>>();
        let all = labels(&s);
        assert!(all.contains(&"random".to_owned()) && all.contains(&"Rune Club".to_owned()));
        // Prefix matches rank first.
        assert!(all[0].to_lowercase().starts_with('r'));
        s.switcher.as_mut().unwrap().query.text = "#gen".into();
        assert_eq!(labels(&s), ["general"]);
        s.switcher.as_mut().unwrap().query.text = "bob".into();
        assert_eq!(labels(&s), ["Bob"]);
        s.switcher.as_mut().unwrap().query.text = "zzz".into();
        assert!(labels(&s).is_empty());
    }

    #[test]
    fn live_update_and_delete_change_the_list() {
        let mut s = State::default();
        let mut tx = Tx::default();
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        s.apply(Event::MessageUpdate { channel: "20".into(), id: "1".into(), content: Some("changed".into()), edited: Some("t".into()) }, &mut tx);
        let m = &s.messages["20"][0];
        assert_eq!((m.content.as_str(), m.edited_timestamp.as_deref()), ("changed", Some("t")));
        s.apply(Event::MessageDelete { channel: "20".into(), id: "1".into() }, &mut tx);
        assert!(s.messages["20"].is_empty());
    }

    #[test]
    fn replying_sends_the_reference_once() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State { worker: Some(Handle { cmds, events }), channel: Some("20".into()), ..State::default() };
        let mut tx = Tx::default();
        s.start_reply("7", &mut tx);
        s.draft.text = "hi".into();
        s.send_draft(&mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Send { reply_to: Some(r), .. }) if r == "7"));
        s.draft.text = "again".into();
        s.send_draft(&mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Send { reply_to: None, .. })));
    }

    #[test]
    fn reactions_track_counts_and_mine() {
        let mut s = State { me: Some(demo_user("1", "Ann")), channel: Some("20".into()), ..State::default() };
        let mut tx = Tx::default();
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        let up = Emoji { id: None, name: Some("👍".into()), animated: false };
        let ev = |user: &str, add: bool| Event::Reaction { channel: "20".into(), message: "1".into(), emoji: up.clone(), user: user.into(), add };
        s.apply(ev("9", true), &mut tx);
        s.apply(ev("1", true), &mut tx);
        let r = &s.messages["20"][0].reactions;
        assert_eq!((r[0].count, r[0].me), (2, true));
        s.apply(ev("1", false), &mut tx);
        assert_eq!((s.messages["20"][0].reactions[0].count, s.messages["20"][0].reactions[0].me), (1, false));
        s.apply(ev("9", false), &mut tx);
        assert!(s.messages["20"][0].reactions.is_empty());
    }

    #[test]
    fn toggling_a_reaction_adds_then_removes() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State { worker: Some(Handle { cmds, events }), me: Some(demo_user("1", "Ann")), channel: Some("20".into()), ..State::default() };
        let mut tx = Tx::default();
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        let up = Emoji { id: None, name: Some("👍".into()), animated: false };
        s.toggle_reaction("1", &up);
        assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: true, .. })));
        s.apply(Event::Reaction { channel: "20".into(), message: "1".into(), emoji: up.clone(), user: "1".into(), add: true }, &mut tx);
        s.toggle_reaction("1", &up);
        assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: false, .. })));
    }

    #[test]
    fn typing_indicator_names_expire_and_clear_on_message() {
        let mut s = State { me: Some(demo_user("1", "Ann")), channel: Some("20".into()), ..State::default() };
        let mut tx = Tx::default();
        s.now = 100.0;
        let typing = |u: &str, n: &str| Event::Typing { channel: "20".into(), user: u.into(), name: Some(n.into()) };
        s.apply(typing("1", "Ann"), &mut tx); // our own typing is ignored
        assert_eq!(s.typing_line(), "");
        s.apply(typing("9", "Bob"), &mut tx);
        assert_eq!(s.typing_line(), "Bob is typing…");
        s.apply(typing("8", "Cleo"), &mut tx);
        assert_eq!(s.typing_line(), "Bob and Cleo are typing…");
        s.apply(typing("7", "Dee"), &mut tx);
        assert_eq!(s.typing_line(), "Several people are typing…");
        // Bob posts: his indicator goes away.
        s.apply(Event::Message(msg("20", "9")), &mut tx);
        assert_eq!(s.typing_line(), "Cleo and Dee are typing…");
        s.tick(120.0, &mut tx);
        assert_eq!(s.typing_line(), "");
    }

    #[test]
    fn our_typing_is_announced_at_most_every_eight_seconds() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State { worker: Some(Handle { cmds, events }), channel: Some("20".into()), ..State::default() };
        let mut tx = Tx::default();
        s.draft.text = "h".into();
        s.tick(10.0, &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Typing { .. })));
        s.draft.text = "he".into();
        s.tick(12.0, &mut tx);
        assert!(rx.try_recv().is_err());
        s.draft.text = "hel".into();
        s.tick(19.0, &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Typing { .. })));
    }

    #[test]
    fn delete_needs_a_second_click() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let mut s = State { worker: Some(Handle { cmds, events }), channel: Some("20".into()), ..State::default() };
        s.delete_message("5");
        assert!(rx.try_recv().is_err());
        s.delete_message("5");
        assert!(matches!(rx.try_recv(), Ok(Cmd::DeleteMessage { id, .. }) if id == "5"));
    }

    #[test]
    fn unread_tracks_other_channels_but_not_open_or_own_messages() {
        let mut s = State { me: Some(demo_user("1", "Ann")), channel: Some("20".into()), ..State::default() };
        s.mark_unread(&msg("20", "9"));
        s.mark_unread(&msg("22", "1"));
        assert!(s.unread.is_empty());
        s.mark_unread(&msg("22", "9"));
        assert!(s.unread.contains("22"));
    }

    #[test]
    fn forum_navigation_loads_threads_and_opens_read_only_history() {
        let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        let forum = Channel { id: "30".into(), kind: 15, name: Some("help".into()), ..Default::default() };
        let thread = Channel {
            id: "31".into(), kind: 11, name: Some("Shader question".into()), parent_id: Some("30".into()),
            owner_id: Some("9".into()), message_count: Some(2), last_message_id: Some("32".into()),
            thread_metadata: Some(ThreadMetadata { locked: true, ..Default::default() }), ..Default::default()
        };
        let mut s = State { worker: Some(Handle { cmds, events }), guild: Some("100".into()),
            channels: HashMap::from([("100".into(), vec![forum])]), ..State::default() };
        let mut tx = Tx::default();
        s.open_channel("30", &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenForum(id)) if id == "30"));
        s.draft.text = "not sent".into();
        s.send_draft(&mut tx);
        assert!(rx.try_recv().is_err(), "forum channels are read-only");
        assert!(s.forum_loading.contains("30"));
        s.apply(Event::ForumThreads { forum: "30".into(), threads: vec![thread.clone()] }, &mut tx);
        assert!(s.forum_loaded.contains("30") && !s.forum_loading.contains("30"));
        assert_eq!(s.threads["30"][0].id, "31");

        s.apply(Event::Message(msg("31", "9")), &mut tx);
        assert!(s.unread.contains("31") && s.forum_has_unread("30"));
        s.open_channel("31", &mut tx);
        assert!(!s.unread.contains("31"));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Members { guild, channel }) if guild == "100" && channel == "30"));
        assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "31"));
        let starter = Message { id: "31".into(), channel_id: "31".into(), author: demo_user("9", "Bob"), ..Default::default() };
        s.apply(Event::History { channel: "31".into(), messages: vec![starter] }, &mut tx);
        assert_eq!(s.threads["30"][0].starter_author.as_ref().map(User::display), Some("Bob"));
        s.draft.text = "still not sent".into();
        s.send_draft(&mut tx);
        assert!(rx.try_recv().is_err(), "thread conversations are read-only");

        s.apply(Event::ThreadDelete { id: "31".into(), parent: Some("30".into()) }, &mut tx);
        assert!(s.threads["30"].is_empty());
        assert_eq!(s.channel.as_deref(), Some("30"));
    }

    #[test]
    fn thread_lifecycle_and_list_sync_replace_the_parent_list() {
        let mut s = State::default();
        let mut tx = Tx::default();
        let mk = |id: &str, title: &str| Channel { id: id.into(), kind: 11, name: Some(title.into()), parent_id: Some("30".into()), ..Default::default() };
        s.apply(Event::ThreadCreate(mk("31", "first")), &mut tx);
        s.apply(Event::ThreadCreate(mk("32", "second")), &mut tx);
        s.apply(Event::ThreadUpdate(Channel { thread_metadata: Some(ThreadMetadata { archived: true, ..Default::default() }), ..mk("32", "renamed") }), &mut tx);
        assert_eq!(s.threads["30"].len(), 2);
        assert!(s.threads["30"].iter().any(|t| t.title() == "renamed" && t.thread_metadata.as_ref().is_some_and(|m| m.archived)));
        s.apply(Event::ThreadUpdate(mk("32", "metadata retained")), &mut tx);
        assert!(s.threads["30"].iter().any(|t| t.title() == "metadata retained" && t.thread_metadata.as_ref().is_some_and(|m| m.archived)));
        s.apply(Event::ThreadListSync { guild: "100".into(), channel_ids: Some(vec!["30".into()]), threads: vec![mk("33", "synced")] }, &mut tx);
        assert_eq!(s.threads["30"].iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["33"]);
        s.channel = Some("33".into());
        s.apply(Event::ThreadDelete { id: "33".into(), parent: None }, &mut tx);
        assert!(s.threads["30"].is_empty());
        assert_eq!(s.channel.as_deref(), Some("30"));
    }
}
