//! UI state, event reduction and the Rune view.

use crate::auth;
use crate::model::{Channel, Guild, Message, User, snowflake_cmp};
use crate::worker::{self, Cmd, Event, Handle};
use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};
use std::collections::HashMap;

pub const DMS: &str = "@dms";
const KEEP: usize = 300;

#[derive(Default, PartialEq, Debug, Clone, Copy)]
pub enum Screen {
    #[default]
    Login,
    Main,
}

#[derive(Default)]
pub struct State {
    pub screen: Screen,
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
                if self.persist_token {
                    if let Err(e) = auth::save(&token) {
                        self.notice = Some(format!("Could not save token: {e}"));
                    }
                }
                self.me = Some(user);
                self.screen = Screen::Main;
                self.logging_in = false;
                self.token_input.clear();
                self.guild = Some(DMS.into());
            }
            Event::LoginFailed(msg) => {
                self.logging_in = false;
                self.login_error = Some(msg);
                self.screen = Screen::Login;
            }
            Event::LoggedOut => {
                self.logout();
                self.login_error = Some("Your session ended. Paste a token to log in again.".into());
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

fn login_view(s: &State, dark: bool) -> El {
    let t = tok::theme(dark);
    let busy = s.logging_in;
    let submit = |s: &mut State| {
        let tok = s.token_input.text.clone();
        s.login(tok);
    };
    let input = text_input(&s.token_input, type_::BODY).key("token").label("Discord token")
        .placeholder("Paste your Discord token", t.text_secondary).color(t.text)
        .w(420.0).h(44.0).padding(12.0).radius(10.0).fill(t.card)
        .on_edit(|s: &mut State| &mut s.token_input).on_submit(move |s: &mut State, _: &mut Tx| submit(s));
    let button = el().key("login").role("button").disabled(busy || s.token_input.text.trim().is_empty())
        .h(44.0).px(20.0).center().radius(10.0).fill(tok::accent(0, dark))
        .child(text(if busy { "Logging in…" } else { "Log in" }).font(type_::LABEL).color(t.knob))
        .on_press(move |s: &mut State| submit(s));
    let mut c = col().gap(14.0).items_center()
        .child(text("runecord").font(type_::TITLE).color(t.text))
        .child(text("Paste a Discord token. It is stored in your OS keyring.").font(type_::BODY).color(t.text_secondary))
        .child(row().gap(8.0).child(input).child(button));
    if let Some(e) = &s.login_error {
        c = c.child(text(e.clone()).font(type_::BODY).color(tok::accent(1, dark)));
    }
    col().w_full().h_full().center().fill(t.bg).child(c)
}

fn nav_item(key: String, label: String, selected: bool, dark: bool, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let t = tok::theme(dark);
    el().key(key).role("button").label(label.clone()).w_full().h(32.0).px(10.0).center_y().radius(6.0)
        .fill(if selected { tok::accent(0, dark).alpha(0.22) } else { rune::Color::TRANSPARENT })
        .child(text(label).font(type_::BODY).color(if selected { t.text } else { t.text_secondary }))
        .on_press(on)
}

fn main_view(s: &State, dark: bool) -> El {
    let t = tok::theme(dark);

    // Guild rail.
    let mut rail = col().w(64.0).h_full().py(12.0).gap(8.0).items_center().fill(t.card).scroll(ScrollSpec::default());
    let rail_btn = |id: String, label: &str, selected: bool| {
        let key = format!("guild-{id}");
        el().key(key).role("button").label(label.to_owned()).size(44.0, 44.0).center()
            .radius(if selected { 14.0 } else { 22.0 })
            .fill(if selected { tok::accent(0, dark) } else { t.control_off })
            .child(text(initials(label)).font(type_::LABEL).color(if selected { t.knob } else { t.text }))
            .on_press(move |s: &mut State| s.open_guild(&id))
    };
    rail = rail.child(rail_btn(DMS.into(), "Direct Messages", s.guild.as_deref() == Some(DMS)));
    for g in &s.guilds {
        rail = rail.child(rail_btn(g.id.clone(), &g.name, s.guild.as_deref() == Some(g.id.as_str())));
    }

    // Channel list.
    let (heading, chans): (String, &[Channel]) = match s.guild.as_deref() {
        Some(DMS) | None => ("Direct Messages".into(), &s.dms[..]),
        Some(id) => (
            s.guilds.iter().find(|g| g.id == id).map(|g| g.name.clone()).unwrap_or_default(),
            s.channels.get(id).map(Vec::as_slice).unwrap_or(&[]),
        ),
    };
    let mut list = col().w_full().gap(2.0);
    for c in chans {
        let id = c.id.clone();
        let label = if c.is_dm() { c.title() } else { format!("# {}", c.title()) };
        list = list.child(nav_item(format!("chan-{}", c.id), label, s.channel.as_deref() == Some(c.id.as_str()), dark,
            move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)));
    }
    let me = s.me.as_ref().map(|u| u.display().to_owned()).unwrap_or_default();
    let logout = el().key("logout").role("button").h(28.0).px(8.0).center().radius(6.0)
        .child(text("Log out").font(type_::LABEL).color(t.text_secondary)).on_press(|s: &mut State| s.logout());
    let sidebar = col().w(240.0).h_full().padding(10.0).gap(8.0).fill(t.bg)
        .child(text(heading).font(type_::TITLE).color(t.text))
        .child(col().w_full().grow(1.0).shrink().scroll(ScrollSpec::default()).child(list))
        .child(row().w_full().center_y().gap(6.0)
            .child(text(me).font(type_::LABEL).color(t.text_secondary).grow(1.0)).child(logout));

    // Messages.
    let title = s.current_channel().map(|c| c.title()).unwrap_or_else(|| "Select a channel".into());
    let status = if s.online { "online" } else { "offline" };
    let mut msgs = col().w_full().gap(10.0).py(12.0);
    if let Some(list) = s.channel.as_ref().and_then(|c| s.messages.get(c)) {
        for m in list {
            msgs = msgs.child(
                col().key(format!("msg-{}", m.id)).w_full().gap(2.0)
                    .child(row().gap(8.0)
                        .child(text(m.author.display().to_owned()).font(type_::LABEL).color(tok::accent(0, dark)))
                        .child(text(m.clock().to_owned()).font(type_::LABEL).color(t.text_secondary)))
                    .child(text(m.body()).font(type_::BODY).color(t.text).w_full().wrap()),
            );
        }
    }
    let composer = text_input(&s.draft, type_::BODY).key("composer").label("Message")
        .placeholder("Message", t.text_secondary).color(t.text)
        .grow(1.0).h(44.0).padding(12.0).radius(10.0).fill(t.card)
        .on_edit(|s: &mut State| &mut s.draft).on_submit(|s: &mut State, tx: &mut Tx| s.send_draft(tx));
    let send = el().key("send").role("button").disabled(s.channel.is_none() || s.draft.text.trim().is_empty())
        .h(44.0).px(16.0).center().radius(10.0).fill(t.control_off)
        .child(text("Send").font(type_::LABEL).color(t.text)).on_press(|s: &mut State, tx: &mut Tx| s.send_draft(tx));
    let mut main = col().grow(1.0).h_full().padding(12.0).gap(8.0).fill(t.bg)
        .child(row().w_full().center_y()
            .child(text(title).font(type_::TITLE).color(t.text).grow(1.0))
            .child(text(status).font(type_::LABEL).color(t.text_secondary)))
        .child(col().key("messages").w_full().grow(1.0).shrink()
            .scroll(ScrollSpec { stick_bottom: true }).scroll_edge_fade(16.0).child(msgs));
    if let Some(n) = &s.notice {
        main = main.child(text(n.clone()).font(type_::LABEL).color(tok::accent(1, dark)));
    }
    main = main.child(row().w_full().gap(8.0).child(composer).child(send));

    row().w_full().h_full().fill(t.bg).child(rail).child(sidebar).child(main)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    match s.screen {
        Screen::Login => login_view(s, dark),
        Screen::Main => main_view(s, dark),
    }
}

fn scene_main(s: &mut State) {
    let user = |id: &str, n: &str| User { id: id.into(), username: n.to_lowercase(), global_name: Some(n.into()) };
    let chan = |id: &str, name: &str| Channel { id: id.into(), kind: 0, name: Some(name.into()), position: 0, recipients: vec![] };
    let msg = |id: &str, who: &str, body: &str| Message {
        id: id.into(), channel_id: "20".into(), content: body.into(), author: user("9", who),
        timestamp: "2026-12-20T05:59:03.000000+00:00".into(), attachments: vec![],
    };
    s.screen = Screen::Main;
    s.online = true;
    s.me = Some(user("1", "Ann"));
    s.guilds = vec![Guild { id: "100".into(), name: "Rune Club".into() }, Guild { id: "101".into(), name: "Rust Lang".into() }];
    s.channels.insert("100".into(), vec![chan("20", "general"), chan("22", "random")]);
    s.guild = Some("100".into());
    s.channel = Some("20".into());
    s.messages.insert("20".into(), vec![
        msg("11", "Bob", "Has anyone tried the new GPU renderer?"),
        msg("12", "Cleo", "Yes, it is smooth. A much longer message follows so that wrapping is visible in the message column of the window."),
    ]);
}

fn scene_login_error(s: &mut State) {
    s.login_error = Some("Discord rejected that token.".into());
}

pub fn spec() -> AppSpec<State> {
    AppSpec {
        scenes: &[("main", scene_main), ("login-error", scene_login_error)],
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
