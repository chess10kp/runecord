//! UI state, event reduction and the Rune view.

use crate::auth;
use crate::model::{Channel, Guild, Message, User, snowflake_cmp};
use crate::worker::{self, Cmd, Event, Handle};
use rune::tok::{self, type_};
use rune::{AppSpec, Color, Cx, El, ScrollSpec, SecretInput, TextEdit, Tx, col, el, row, secret_input, text, text_input};
use std::collections::HashMap;

pub const DMS: &str = "@dms";
const KEEP: usize = 300;

#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum Screen {
    #[default]
    Login,
    Main,
}

#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum LoginMode {
    #[default]
    Email,
    Token,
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
    pub guild: Option<String>,
    pub channel: Option<String>,
    pub messages: HashMap<String, Vec<Message>>,
    pub draft: TextEdit,
    pub online: bool,
    pub notice: Option<String>,
    pub persist_token: bool,
    pub next_nonce: u64,
    pub worker: Option<Handle>,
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

    pub fn open_channel(&mut self, id: &str, tx: &mut Tx) {
        self.channel = Some(id.to_owned());
        self.cmd(Cmd::OpenChannel(id.to_owned()));
        tx.scroll_to_bottom("messages");
    }

    pub fn send_draft(&mut self, tx: &mut Tx) {
        let content = self.draft.text.trim().to_owned();
        let Some(channel) = self.channel.clone() else { return };
        if content.is_empty() {
            return;
        }
        self.next_nonce += 1;
        let nonce = format!("{}", 1_000_000_000_000_000_000u64 + self.next_nonce);
        self.cmd(Cmd::Send { channel, content, nonce });
        self.draft.clear();
        tx.scroll_to_bottom("messages");
    }

    pub fn logout(&mut self) {
        auth::clear();
        *self = State { worker: self.worker.take(), ..State::default() };
    }

    pub fn current_channel(&self) -> Option<&Channel> {
        let id = self.channel.as_deref()?;
        self.dms
            .iter()
            .chain(self.channels.values().flatten())
            .find(|c| c.id == id)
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
            Event::History { channel, messages } => {
                let list = self.messages.entry(channel.clone()).or_default();
                let known: Vec<Message> = std::mem::take(list);
                for m in messages.into_iter().chain(known) {
                    self.insert_message(m);
                }
                if self.channel.as_deref() == Some(channel.as_str()) {
                    tx.scroll_to_bottom("messages");
                }
            }
            Event::Message(m) | Event::Sent { message: m, .. } => {
                let here = self.channel.as_deref() == Some(m.channel_id.as_str());
                self.insert_message(m);
                if here {
                    tx.scroll_to_bottom("messages");
                }
            }
            Event::SendFailed { error, .. } => self.notice = Some(format!("Send failed: {error}")),
            Event::Online(on) => self.online = on,
            Event::Error(e) => self.notice = Some(e),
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
        any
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

/// A round avatar with initials, coloured by the user's id.
fn avatar(name: &str, id: &str, size: f32, dark: bool) -> El {
    let t = tok::theme(dark);
    el().size(size, size).center().radius(size / 2.0).fill(tok::accent(name_hash(id) % 5, dark))
        .child(text(initials(name)).font(type_::LABEL).color(t.knob))
}

fn divider(c: Color) -> El {
    el().w_full().h(1.0).fill(c)
}

fn boxed(e: El, bg: Color, edge: Color) -> El {
    e.w_full().h(44.0).padding(12.0).radius(10.0).fill(bg).border(1.0, edge)
}

fn labelled(label: &str, c: Color, e: El) -> El {
    col().w_full().gap(6.0).child(text(label.to_owned()).font(type_::LABEL).color(c)).child(e)
}

fn primary_button(key: &str, label: &str, disabled: bool, dark: bool, on: impl Fn(&mut State) + 'static) -> El {
    let t = tok::theme(dark);
    let fill = if disabled { tok::accent(0, dark).alpha(0.4) } else { tok::accent(0, dark) };
    el().key(key.to_owned()).role("button").disabled(disabled).w_full().h(44.0).center().radius(10.0).fill(fill)
        .hover(tok::accent(0, dark).alpha(0.85))
        .child(text(label.to_owned()).font(type_::LABEL).color(t.knob))
        .on_press(on)
}

fn link_button(key: &str, label: &str, dark: bool, on: impl Fn(&mut State) + 'static) -> El {
    let t = tok::theme(dark);
    el().key(key.to_owned()).role("button").h(32.0).px(10.0).center().radius(8.0).hover(t.control_off)
        .child(text(label.to_owned()).font(type_::LABEL).color(tok::accent(0, dark)))
        .on_press(on)
}

fn tab(key: &str, label: &str, selected: bool, dark: bool, on: impl Fn(&mut State) + 'static) -> El {
    let t = tok::theme(dark);
    el().key(key.to_owned()).role("button").grow(1.0).h(34.0).center().radius(8.0)
        .fill(if selected { t.card } else { Color::TRANSPARENT })
        .child(text(label.to_owned()).font(type_::LABEL).color(if selected { t.text } else { t.text_secondary }))
        .on_press(on)
}

fn login_view(s: &State, dark: bool) -> El {
    let t = tok::theme(dark);
    let submit = |s: &mut State| s.submit_login();
    let can = s.can_submit_login();
    let busy = s.logging_in;
    let mut form = col().w_full().gap(16.0);

    if let Some(m) = &s.mfa {
        let (what, hint) = if m.use_sms {
            ("SMS code", if m.sms_sent { "We texted you a code." } else { "Request a code to your phone." })
        } else {
            ("Authenticator code", "Enter the 6-digit code from your authenticator app.")
        };
        form = form
            .child(text("Two-factor authentication").font(type_::TITLE).color(t.text))
            .child(text(hint).font(type_::BODY).color(t.text_secondary).w_full().wrap())
            .child(labelled(what, t.text_secondary, boxed(
                text_input(&s.mfa_code, type_::BODY).key("mfa-code").label(what)
                    .placeholder("123456", t.text_secondary).color(t.text)
                    .on_edit(|s: &mut State| &mut s.mfa_code).on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                t.bg, t.edge)))
            .child(primary_button("verify", if busy { "Verifying…" } else { "Verify" }, !can, dark, submit));
        let mut links = row().w_full().gap(4.0);
        if m.sms && !m.use_sms {
            links = links.child(link_button("use-sms", "Use SMS instead", dark, |s: &mut State| {
                if let Some(m) = &mut s.mfa {
                    m.use_sms = true;
                    s.mfa_code.clear();
                    let ticket = m.ticket.clone();
                    m.sms_sent = false;
                    s.cmd(Cmd::SendSms { ticket });
                }
            }));
        }
        if m.use_sms && !m.sms_sent {
            links = links.child(link_button("send-sms", "Text me a code", dark, |s: &mut State| {
                if let Some(m) = &s.mfa {
                    let ticket = m.ticket.clone();
                    s.cmd(Cmd::SendSms { ticket });
                }
            }));
        }
        if m.use_sms && m.totp {
            links = links.child(link_button("use-totp", "Use authenticator app", dark, |s: &mut State| {
                if let Some(m) = &mut s.mfa {
                    m.use_sms = false;
                    s.mfa_code.clear();
                }
            }));
        }
        links = links.child(el().grow(1.0)).child(link_button("mfa-back", "Back", dark, |s: &mut State| {
            s.mfa = None;
            s.mfa_code.clear();
            s.login_error = None;
        }));
        form = form.child(links);
    } else {
        let tabs = row().w_full().padding(3.0).gap(3.0).radius(10.0).fill(t.control_off)
            .child(tab("tab-email", "Email", s.login_mode == LoginMode::Email, dark, |s: &mut State| {
                s.login_mode = LoginMode::Email;
                s.login_error = None;
            }))
            .child(tab("tab-token", "Token", s.login_mode == LoginMode::Token, dark, |s: &mut State| {
                s.login_mode = LoginMode::Token;
                s.login_error = None;
            }));
        form = form.child(tabs);
        match s.login_mode {
            LoginMode::Email => {
                form = form
                    .child(labelled("Email or phone", t.text_secondary, boxed(
                        text_input(&s.email, type_::BODY).key("email").label("Email")
                            .placeholder("you@example.com", t.text_secondary).color(t.text)
                            .on_edit(|s: &mut State| &mut s.email).on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                        t.bg, t.edge)))
                    .child(labelled("Password", t.text_secondary, boxed(
                        secret_input(&s.password, type_::BODY).key("password").label("Password").color(t.text)
                            .on_secret_edit(|s: &mut State| &mut s.password)
                            .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                        t.bg, t.edge)));
            }
            LoginMode::Token => {
                form = form
                    .child(labelled("Discord token", t.text_secondary, boxed(
                        text_input(&s.token_input, type_::BODY).key("token").label("Discord token")
                            .placeholder("Paste your token", t.text_secondary).color(t.text)
                            .on_edit(|s: &mut State| &mut s.token_input).on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                        t.bg, t.edge)))
                    .child(text("Use this if Discord asks for a captcha when you log in with email.")
                        .font(type_::LABEL).color(t.text_secondary).w_full().wrap());
            }
        }
        form = form.child(primary_button("login", if busy { "Logging in…" } else { "Log in" }, !can, dark, submit));
    }
    if let Some(e) = &s.login_error {
        form = form.child(
            el().w_full().padding(10.0).radius(8.0).fill(tok::accent(1, dark).alpha(0.14))
                .child(text(e.clone()).font(type_::LABEL).color(tok::accent(1, dark)).w_full().wrap()),
        );
    }
    form = form.child(text("Your login is kept in the OS keyring.").font(type_::LABEL).color(t.text_secondary));

    let card = col().w(400.0).padding(28.0).gap(20.0).radius(18.0).fill(t.card).border(1.0, t.edge)
        .shadow(8.0, 28.0, t.knob_shadow)
        .child(row().gap(12.0).center_y()
            .child(avatar("runecord", "rc", 40.0, dark))
            .child(col().gap(2.0)
                .child(text("runecord").font(type_::TITLE).color(t.text))
                .child(text("A Discord client on Rune").font(type_::LABEL).color(t.text_secondary))))
        .child(form);
    col().w_full().h_full().center().fill(t.bg).child(card)
}

fn nav_item(key: String, label: String, selected: bool, dark: bool, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let t = tok::theme(dark);
    el().key(key).role("button").label(label.clone()).w_full().h(34.0).px(10.0).center_y().radius(8.0)
        .fill(if selected { tok::accent(0, dark).alpha(0.2) } else { Color::TRANSPARENT })
        .hover(if selected { tok::accent(0, dark).alpha(0.26) } else { t.control_off })
        .child(text(label).font(type_::BODY).color(if selected { t.text } else { t.text_secondary }))
        .on_press(on)
}

fn status_pill(online: bool, dark: bool) -> El {
    let t = tok::theme(dark);
    row().gap(6.0).center_y()
        .child(el().size(8.0, 8.0).radius(4.0).fill(if online { tok::accent(4, dark) } else { t.control_off }))
        .child(text(if online { "online" } else { "offline" }).font(type_::LABEL).color(t.text_secondary))
}

fn rail_view(s: &State, dark: bool) -> El {
    let t = tok::theme(dark);
    let btn = |id: String, label: &str, selected: bool| {
        let key = format!("guild-{id}");
        let initial = if id == DMS { "DM".to_owned() } else { initials(label) };
        let picked = id.clone();
        let mark = el().w(4.0).h(if selected { 28.0 } else { 0.0 }).radius(2.0).fill(t.text);
        row().w_full().center_y().gap(4.0)
            .child(mark)
            .child(el().key(key).role("button").label(label.to_owned()).size(44.0, 44.0).center()
                .radius(if selected { 14.0 } else { 22.0 })
                .fill(if selected { tok::accent(0, dark) } else { t.control_off })
                .hover(if selected { tok::accent(0, dark) } else { tok::accent(0, dark).alpha(0.5) })
                .child(text(initial).font(type_::LABEL).color(if selected { t.knob } else { t.text }))
                .on_press(move |s: &mut State| s.open_guild(&picked)))
    };
    let mut rail = col().w(72.0).h_full().py(12.0).gap(8.0).fill(t.card).scroll(ScrollSpec::default());
    rail = rail.child(btn(DMS.into(), "Direct Messages", s.guild.as_deref() == Some(DMS)));
    rail = rail.child(row().w_full().center().child(el().w(32.0).h(2.0).radius(1.0).fill(t.edge)));
    for g in &s.guilds {
        rail = rail.child(btn(g.id.clone(), &g.name, s.guild.as_deref() == Some(g.id.as_str())));
    }
    rail
}

fn sidebar_view(s: &State, dark: bool) -> El {
    let t = tok::theme(dark);
    let (heading, chans): (String, &[Channel]) = match s.guild.as_deref() {
        Some(DMS) | None => ("Direct Messages".into(), &s.dms[..]),
        Some(id) => (
            s.guilds.iter().find(|g| g.id == id).map(|g| g.name.clone()).unwrap_or_default(),
            s.channels.get(id).map(Vec::as_slice).unwrap_or(&[]),
        ),
    };
    let mut list = col().w_full().gap(2.0).padding(8.0);
    if chans.is_empty() {
        list = list.child(text("Nothing here yet.").font(type_::LABEL).color(t.text_secondary).padding(8.0));
    }
    for c in chans {
        let id = c.id.clone();
        let label = if c.is_dm() { c.title() } else { format!("#  {}", c.title()) };
        list = list.child(nav_item(format!("chan-{}", c.id), label, s.channel.as_deref() == Some(c.id.as_str()), dark,
            move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)));
    }
    let (me, me_id) = s.me.as_ref().map(|u| (u.display().to_owned(), u.id.clone())).unwrap_or_default();
    let panel = row().w_full().h(56.0).px(10.0).gap(10.0).center_y().fill(t.card)
        .child(avatar(&me, &me_id, 32.0, dark))
        .child(col().grow(1.0).gap(1.0)
            .child(text(me).font(type_::LABEL).color(t.text))
            .child(status_pill(s.online, dark)))
        .child(el().key("logout").role("button").label("Log out").h(30.0).px(10.0).center().radius(8.0).hover(t.control_off)
            .child(text("Log out").font(type_::LABEL).color(t.text_secondary)).on_press(|s: &mut State| s.logout()));
    col().w(248.0).h_full().fill(t.bg)
        .child(row().w_full().h(52.0).px(14.0).center_y().child(text(heading).font(type_::TITLE).color(t.text)))
        .child(divider(t.edge))
        .child(col().w_full().grow(1.0).shrink().scroll(ScrollSpec::default()).child(list))
        .child(divider(t.edge))
        .child(panel)
}

fn messages_view(s: &State, dark: bool) -> El {
    let t = tok::theme(dark);
    let mut msgs = col().w_full().padding(12.0).gap(2.0);
    let list = s.channel.as_ref().and_then(|c| s.messages.get(c));
    if list.is_none_or(|l| l.is_empty()) {
        msgs = msgs.child(text("No messages yet. Say hi!").font(type_::BODY).color(t.text_secondary).padding(8.0));
    }
    let mut prev: Option<&str> = None;
    for m in list.into_iter().flatten() {
        let first = prev != Some(m.author.id.as_str());
        prev = Some(m.author.id.as_str());
        let body = text(m.body()).font(type_::BODY).color(t.text).w_full().wrap();
        let line = if first {
            msgs = msgs.child(el().h(10.0));
            row().key(format!("msg-{}", m.id)).w_full().gap(12.0).px(6.0).py(2.0).radius(8.0).hover(t.card.alpha(0.6))
                .child(avatar(m.author.display(), &m.author.id, 38.0, dark))
                .child(col().grow(1.0).gap(2.0)
                    .child(row().gap(8.0).center_y()
                        .child(text(m.author.display().to_owned()).font(type_::LABEL)
                            .color(tok::accent(name_hash(&m.author.id) % 5, dark)))
                        .child(text(m.clock().to_owned()).font(type_::LABEL).color(t.text_secondary)))
                    .child(body))
        } else {
            row().key(format!("msg-{}", m.id)).w_full().gap(12.0).px(6.0).py(1.0).radius(8.0).hover(t.card.alpha(0.6))
                .child(el().w(38.0))
                .child(col().grow(1.0).child(body))
        };
        msgs = msgs.child(line);
    }
    col().key("messages").w_full().grow(1.0).shrink()
        .scroll(ScrollSpec { stick_bottom: true }).scroll_edge_fade(16.0).child(msgs)
}

fn main_view(s: &State, dark: bool) -> El {
    let t = tok::theme(dark);
    let title = s.current_channel().map(|c| {
        if c.is_dm() { c.title() } else { format!("#  {}", c.title()) }
    });
    let header = row().w_full().h(52.0).px(16.0).center_y()
        .child(text(title.clone().unwrap_or_else(|| "runecord".into())).font(type_::TITLE).color(t.text).grow(1.0))
        .child(status_pill(s.online, dark));

    let mut main = col().grow(1.0).h_full().fill(t.bg).child(header).child(divider(t.edge));
    if title.is_none() {
        main = main.child(col().w_full().grow(1.0).center().gap(6.0)
            .child(text("Pick a conversation").font(type_::TITLE).color(t.text))
            .child(text("Choose a server and channel, or open a direct message.").font(type_::BODY).color(t.text_secondary)));
    } else {
        main = main.child(messages_view(s, dark));
    }
    let mut footer = col().w_full().padding(12.0).gap(8.0);
    if let Some(n) = &s.notice {
        footer = footer.child(
            el().key("notice").role("button").label("Dismiss").w_full().padding(10.0).radius(8.0)
                .fill(tok::accent(1, dark).alpha(0.14)).hover(tok::accent(1, dark).alpha(0.22))
                .child(text(format!("{n}  (click to dismiss)")).font(type_::LABEL).color(tok::accent(1, dark)).w_full().wrap())
                .on_press(|s: &mut State| s.notice = None),
        );
    }
    let can_send = s.channel.is_some() && !s.draft.text.trim().is_empty();
    let placeholder = if s.channel.is_some() { "Message" } else { "Select a channel to chat" };
    let composer = text_input(&s.draft, type_::BODY).key("composer").label("Message")
        .placeholder(placeholder, t.text_secondary).color(t.text).grow(1.0).h(40.0).padding(10.0)
        .on_edit(|s: &mut State| &mut s.draft).on_submit(|s: &mut State, tx: &mut Tx| s.send_draft(tx));
    let send = el().key("send").role("button").label("Send").disabled(!can_send)
        .h(36.0).px(16.0).center().radius(9.0)
        .fill(if can_send { tok::accent(0, dark) } else { t.control_off })
        .child(text("Send").font(type_::LABEL).color(if can_send { t.knob } else { t.text_secondary }))
        .on_press(|s: &mut State, tx: &mut Tx| s.send_draft(tx));
    footer = footer.child(row().w_full().h(48.0).px(6.0).gap(6.0).center_y().radius(12.0).fill(t.card).border(1.0, t.edge)
        .child(composer).child(send));
    main = main.child(footer);

    row().w_full().h_full().fill(t.bg)
        .child(rail_view(s, dark)).child(divider_v(t.edge)).child(sidebar_view(s, dark)).child(divider_v(t.edge)).child(main)
}

fn divider_v(c: Color) -> El {
    el().w(1.0).h_full().fill(c)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    match s.screen {
        Screen::Login => login_view(s, dark),
        Screen::Main => main_view(s, dark),
    }
}

fn demo_user(id: &str, n: &str) -> User {
    User { id: id.into(), username: n.to_lowercase(), global_name: Some(n.into()) }
}

fn scene_main(s: &mut State) {
    let chan = |id: &str, name: &str| Channel { id: id.into(), kind: 0, name: Some(name.into()), position: 0, recipients: vec![] };
    let msg = |id: &str, uid: &str, who: &str, at: &str, body: &str| Message {
        id: id.into(), channel_id: "20".into(), content: body.into(), author: demo_user(uid, who),
        timestamp: format!("2026-12-20T{at}:03.000000+00:00"), attachments: vec![],
    };
    s.screen = Screen::Main;
    s.online = true;
    s.me = Some(demo_user("1", "Ann"));
    s.guilds = vec![
        Guild { id: "100".into(), name: "Rune Club".into() },
        Guild { id: "101".into(), name: "Rust Lang".into() },
        Guild { id: "102".into(), name: "Game Night".into() },
    ];
    s.channels.insert("100".into(), vec![chan("20", "general"), chan("22", "random"), chan("23", "show-and-tell")]);
    s.guild = Some("100".into());
    s.channel = Some("20".into());
    s.messages.insert("20".into(), vec![
        msg("11", "9", "Bob", "05:57", "Has anyone tried the new GPU renderer?"),
        msg("12", "9", "Bob", "05:58", "It draws the whole window in one pass."),
        msg("13", "8", "Cleo", "05:59", "Yes, it is smooth. A much longer message follows so that wrapping is visible in the message column of the window."),
        msg("14", "1", "Ann", "06:01", "Nice. I am building a Discord client with it."),
        msg("15", "1", "Ann", "06:01", "Login, servers, history and live messages already work."),
    ]);
}

fn scene_login_error(s: &mut State) {
    s.login_error = Some("Login or password is invalid.".into());
    s.email = TextEdit::new("ann@example.com");
}

fn scene_login_mfa(s: &mut State) {
    s.mfa = Some(MfaPrompt { ticket: "t".into(), totp: true, sms: true, use_sms: false, sms_sent: false });
    s.mfa_code = TextEdit::new("123");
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
        ],
        setup: Some(|s: &mut State, waker| {
            s.persist_token = true;
            s.worker = Some(worker::start(
                waker,
                crate::api::DEFAULT_BASE.into(),
                crate::gateway::DEFAULT_URL.into(),
            ));
            if let Some(token) = auth::load() {
                s.login(token);
            }
        }),
        poll: Some(|s: &mut State, _now, tx: &mut Tx| s.drain(tx)),
        ..AppSpec::new("runecord", (1040.0, 680.0), State::default, view)
    }
}
