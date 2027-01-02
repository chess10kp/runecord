use crate::app::*;

impl State {
    pub fn login(&mut self, token: String) {
        let token = token.trim().to_owned();
        if token.is_empty() {
            return;
        }
        self.login.begin();
        self.cmd(Cmd::Login(token));
    }

    /// Submits whichever login form is showing.
    pub fn submit_login(&mut self) {
        if let Some(cmd) = self.login.submit() {
            self.cmd(cmd);
        }
    }

    pub fn can_submit_login(&self) -> bool {
        self.login.can_submit()
    }

    pub fn logout(&mut self) {
        self.stop_listening();
        self.leave_camera_page();
        let id = self.session.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
        if self.session.persist_token {
            auth::clear(&id);
        }
        let persist_token = self.session.persist_token;
        let cache = self.assets.cache.take();
        let (others, spawn) = self.take_accounts();
        // A new worker: ending the old one closes this account's connection, and nothing still on
        // its way from it can reach the next login.
        let worker = match &spawn {
            Some(spawn) => Some(spawn()),
            None => self.session.worker.take(),
        };
        let navigation = self.navigation.fresh();
        let notification_mode = crate::config::get().notification_mode;
        let system_notifications = self.notify.system_enabled;
        let people = self.people.for_next_login();
        let players = self.assets.players.for_next_login();
        let mut video = video::Video::default();
        video.take_window(&mut self.video);
        *self = State {
            session: SessionState { worker, persist_token, ..Default::default() },
            navigation,
            notify: notify::Notify::new(notification_mode, system_notifications),
            people,
            assets: AssetsState { players, cache, ..Default::default() },
            video,
            ..State::default()
        };
        if let Err(e) = self.navigation.forget_saved() {
            self.overlays.notice = Some(tf!("Could not clear history: {e}", e = e));
        }
        self.fall_back(others, spawn);
    }

    pub(in crate::app) fn logged_in(&mut self, user: User, token: String) {
        if self.session.persist_token
            && let Err(e) = auth::save(&user.id, &token)
        {
            self.overlays.notice = Some(tf!("Could not save token: {e}", e = e));
        }
        let first = self.session.me.as_ref().is_none_or(|m| m.id != user.id);
        self.session.me = Some(user);
        self.account.qr = None;
        self.account.renewing = false;
        self.account.ended = false;
        self.account.connecting = None;
        self.drop_duplicates();
        self.save_accounts();
        if first {
            self.load_history();
        }
        self.location.screen = Screen::Main;
        self.login.succeeded();
        // A reload logs in again; stay where the user is.
        self.location.guild.get_or_insert_with(|| DMS.into());
        self.people.expect_friends();
        self.load_local();
    }
}

pub(in crate::app) fn login_view(s: &State, dark: bool) -> El {
    let p = pal(crate::config::get().theme, dark);
    let submit = |s: &mut State| s.submit_login();
    let can = s.can_submit_login();
    let busy = s.login.busy();
    let mut form = col().w_full().gap(sc(20.0));
    let (title, sub);

    if let Some(link) = &s.account.connecting {
        (title, sub) = link.words();
        form = form.child(account::login::connecting_view(link, &p));
    } else if let Some(qr) = &s.account.qr {
        title = tr("Log in with your phone");
        sub = tr("Scan this code with Discord's app.");
        form = form.child(account::login::qr_view(qr, &p)).child(link_button("qr-back", tr("Back to login"), &p, |s: &mut State| s.stop_qr()));
    } else if let Some(m) = s.login.mfa() {
        title = tr("Two-factor authentication");
        let (what, hint) = if m.use_backup {
            (tr("Backup code"), tr("Enter one of the 8-character codes you saved."))
        } else if m.use_sms {
            (
                tr("SMS code"),
                if m.sms_sent {
                    tr("We texted you a code.")
                } else {
                    tr("Request a code to your phone.")
                },
            )
        } else {
            (
                tr("Authenticator code"),
                tr("Enter the 6-digit code from your authenticator app."),
            )
        };
        sub = hint;
        form = form
            .child(labelled(
                what,
                &p,
                boxed(
                    text_input(s.login.mfa_code(), body_style())
                        .key("mfa-code")
                        .label(what)
                        .placeholder(if m.use_backup { tr("8-character code") } else { tr("6-digit code") }, p.muted)
                        .color(p.text)
                        .on_edit(|s: &mut State| s.login.mfa_code_mut())
                        .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                    &p,
                ),
            ))
            .child(primary_button(
                "verify",
                if busy { tr("Verifying…") } else { tr("Verify") },
                !can,
                &p,
                submit,
            ));
        let mut links = col().w_full().gap(sc(2.0));
        if m.sms && !m.use_sms {
            links = links.child(link_button(
                "use-sms",
                tr("Use SMS instead"),
                &p,
                |s: &mut State| {
                    if let Some(ticket) = s.login.change_mfa(|m| {
                        m.use_sms = true;
                        m.sms_sent = false;
                    }) {
                        s.cmd(Cmd::SendSms { ticket });
                    }
                },
            ));
        }
        if m.use_sms && !m.sms_sent {
            links = links.child(link_button(
                "send-sms",
                tr("Text me a code"),
                &p,
                |s: &mut State| {
                    if let Some(m) = s.login.mfa() {
                        let ticket = m.ticket.clone();
                        s.cmd(Cmd::SendSms { ticket });
                    }
                },
            ));
        }
        if m.use_sms && m.totp {
            links = links.child(link_button(
                "use-totp",
                tr("Use authenticator app"),
                &p,
                |s: &mut State| {
                    s.login.change_mfa(|m| m.use_sms = false);
                },
            ));
        }
        if m.backup && !m.use_backup {
            links = links.child(link_button("use-backup", tr("Use a backup code"), &p, |s: &mut State| {
                s.login.change_mfa(|m| m.use_backup = true);
            }));
        }
        if m.use_backup && (m.totp || m.sms) {
            links = links.child(link_button("no-backup", tr("Use a code from your phone"), &p, |s: &mut State| {
                s.login.change_mfa(|m| m.use_backup = false);
            }));
        }
        if m.webauthn.is_some() {
            links = links.child(link_button("use-key", tr("Use a security key (type its PIN above if it has one)"), &p, |s: &mut State| {
                if let Some((challenge, ticket, pin)) = s.login.take_security_key() {
                    s.use_security_key(&challenge, &ticket, &pin);
                }
            }));
        }
        links = links.child(link_button(
            "mfa-back",
            tr("Back to login"),
            &p,
            |s: &mut State| s.login.leave_mfa(),
        ));
        form = form.child(links);
    } else {
        title = tr("Welcome back!");
        sub = match s.login.mode() {
            LoginMode::Email => tr("We're so excited to see you again!"),
            LoginMode::Token => tr("Paste a token to continue."),
        };
        match s.login.mode() {
            LoginMode::Email => {
                form = form
                    .child(labelled(
                        tr("Email or phone number"),
                        &p,
                        boxed(
                            text_input(s.login.email(), body_style())
                                .key("email")
                                .label(tr("Email"))
                                .placeholder("you@example.com", p.muted)
                                .color(p.text)
                                .on_edit(|s: &mut State| s.login.email_mut())
                                .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                            &p,
                        ),
                    ))
                    .child(labelled(
                        tr("Password"),
                        &p,
                        boxed(
                            secret_input(s.login.password(), body_style())
                                .key("password")
                                .label(tr("Password"))
                                .color(p.text)
                                .on_secret_edit(|s: &mut State| s.login.password_mut())
                                .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                            &p,
                        ),
                    ));
            }
            LoginMode::Token => {
                form = form.child(labelled(
                    tr("Discord token"),
                    &p,
                    boxed(
                        text_input(s.login.token(), body_style())
                            .key("token")
                            .label(tr("Discord token"))
                            .placeholder(tr("Paste your token"), p.muted)
                            .color(p.text)
                            .on_edit(|s: &mut State| s.login.token_mut())
                            .on_submit(move |s: &mut State, _: &mut Tx| submit(s)),
                        &p,
                    ),
                ));
            }
        }
        form = form.child(primary_button(
            "login",
            if busy { tr("Logging in…") } else { tr("Log in") },
            !can,
            &p,
            submit,
        ));
        let (label, next) = match s.login.mode() {
            LoginMode::Email => (tr("Have a token? Paste it instead"), LoginMode::Token),
            LoginMode::Token => (tr("Log in with email instead"), LoginMode::Email),
        };
        form = form.child(link_button(
            "switch-mode",
            label,
            &p,
            move |s: &mut State| s.login.set_mode(next),
        ))
        .child(link_button("qr-login", tr("Log in with a QR code"), &p, |s: &mut State| s.start_qr()));
        if s.has_other_accounts() {
            form = form.child(link_button("account-back", tr("Back to your account"), &p, |s: &mut State| s.back_to_account(&mut Tx::default())));
        }
    }
    if let Some(e) = s.login.error() {
        form = form.child(
            el().w_full()
                .padding(sc(12.0))
                .radius(sc(4.0))
                .fill(p.wash(p.danger, 0.14))
                .child(
                    text(e.to_owned())
                        .font(style(14.0, 500.0))
                        .color(p.danger)
                        .w_full()
                        .wrap(),
                ),
        );
    }

    let card = col()
        .w_full()
        .max_w(sc(480.0))
        .padding(sc(if s.admin.width.get() < 420.0 { 16.0 } else { 32.0 }))
        .gap(sc(22.0))
        .radius(sc(8.0))
        .fill(p.chat)
        .shadow(sc(8.0), sc(40.0), Color::BLACK.alpha(0.35))
        .child(
            col()
                .w_full()
                .gap(sc(8.0))
                .items_center()
                .child(text(title).font(style(24.0, 700.0)).color(p.text).w_full().wrap().align(rune::Align::Center))
                .child(text(sub).font(style(16.0, 400.0)).color(p.muted).w_full().wrap().align(rune::Align::Center)),
        )
        .child(form);
    // Large text makes the card taller than the window.
    col().key("app-root").w_full().h_full().fill(p.blurple).scroll(ScrollSpec::default()).child(
        col().w_full().min_h_frac(1.0).center().child(card),
    )
}
