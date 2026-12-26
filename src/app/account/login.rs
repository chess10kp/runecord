//! Logging in with a phone, a backup code or a security key.

use super::*;
use crate::qr::Step;

/// The code login on screen.
#[derive(Default)]
pub(in crate::app) struct Qr {
    step: Option<Step>,
    error: Option<String>,
}

/// A login waiting for Discord's answer, with what went wrong in the last attempt.
#[derive(Default)]
pub(in crate::app) struct Connecting {
    error: Option<String>,
}

impl Connecting {
    pub(in crate::app) fn words(&self) -> (&'static str, &'static str) {
        match self.error {
            None => (tr("Connecting to Discord…"), tr("Logging you in.")),
            Some(_) => (tr("Can't reach Discord"), tr("You don't need to log in again. Runecord keeps trying.")),
        }
    }
}

impl State {
    /// Keeps the login and says why it is taking long. A reload stays where the user is.
    pub(in crate::app) fn login_unreachable(&mut self, why: String) {
        if self.me.is_none() {
            self.account.qr = None;
            self.account.connecting = Some(Connecting { error: Some(why) });
        }
    }

    pub(in crate::app) fn start_qr(&mut self) {
        self.account.qr = Some(Qr::default());
        self.login_error = None;
        self.cmd(Cmd::QrLogin);
    }

    pub(in crate::app) fn stop_qr(&mut self) {
        if self.account.qr.take().is_some() {
            self.cmd(Cmd::QrStop);
        }
    }

    pub(in crate::app) fn note_qr(&mut self, result: Result<Step, String>) {
        if let Some(qr) = &mut self.account.qr {
            match result {
                Ok(step) => qr.step = Some(step),
                Err(e) => qr.error = Some(e),
            }
        }
    }

    /// Has the security key answer Discord's request, for a login or a held change.
    pub(in crate::app) fn use_security_key(&mut self, challenge: &str, ticket: &str, pin: &str) {
        self.toast(tr("Touch your security key"));
        self.cmd(Cmd::SecurityKey { challenge: challenge.to_owned(), ticket: ticket.to_owned(), pin: pin.to_owned() });
    }

    pub(in crate::app) fn security_key_answered(&mut self, ticket: String, result: Result<String, String>) {
        let login = self.mfa.as_ref().is_some_and(|m| m.ticket == ticket);
        match result {
            Ok(proof) if login => {
                self.logging_in = true;
                self.cmd(Cmd::Mfa { kind: "webauthn".into(), ticket, code: proof });
            }
            Ok(proof) => self.finish_mfa(&ticket, "webauthn", &proof),
            Err(e) if login => {
                self.logging_in = false;
                self.login_error = Some(e);
            }
            Err(e) => self.dialog_error(e),
        }
    }
}

/// Shown instead of the login form while a login has no answer.
pub(in crate::app) fn connecting_view(link: &Connecting, p: &Pal) -> El {
    let mut out = col().w_full().gap(sc(14.0)).items_center();
    if let Some(e) = &link.error {
        out = out
            .child(text(e.clone()).font(style(14.0, 400.0)).color(p.muted).w_full().wrap())
            .child(button("login-retry", tr("Try now"), Tone::Primary, p, |s, _| {
                s.account.connecting = Some(Connecting::default());
                s.cmd(Cmd::Reload);
            }));
    }
    out.child(link_button("login-other", tr("Log in to another account"), p, |s: &mut State| s.add_account(&mut Tx::default())))
}

pub(in crate::app) fn scene_offline(s: &mut State) {
    s.screen = Screen::Login;
    s.account.connecting = Some(Connecting { error: Some("network error: error sending request for url (https://discord.com/api/v9/users/@me)".into()) });
}

/// The code to scan and what comes after.
pub(in crate::app) fn qr_view(qr: &Qr, p: &Pal) -> El {
    let words = |t: String| text(t).font(style(14.0, 400.0)).color(p.muted).w_full().wrap();
    let mut out = col().w_full().gap(sc(14.0)).items_center();
    if let Some(e) = &qr.error {
        return out.child(words(e.clone())).child(button("qr-again", tr("Get a new code"), Tone::Primary, p, |s, _| s.start_qr()));
    }
    match &qr.step {
        None => out = out.child(words(tr("Getting a code…").into())),
        Some(Step::Code(link)) => {
            out = out
                .child(code_view(link))
                .child(words(tr("On your phone, open Discord, go to your profile, then Settings and Scan QR code.").into()));
        }
        Some(Step::Scanned(name)) => out = out.child(words(tf!("Hi {name}! Confirm the login on your phone.", name = name))),
        Some(Step::Ticket(_)) => out = out.child(words(tr("Logging in…").into())),
    }
    out
}

/// Black on white whatever the theme, with the quiet border scanners need.
fn code_view(link: &str) -> El {
    const DOT: f32 = 5.0;
    let (dots, width) = crate::qr::squares(link);
    let rows = dots.chunks(width.max(1)).map(|line| {
        let mut out = row().h(sc(DOT));
        let mut at = 0;
        while at < line.len() {
            let run = line[at..].iter().take_while(|d| **d == line[at]).count();
            let bar = el().w(sc(DOT * run as f32)).h_full();
            out = out.child(if line[at] { bar.fill(Color::BLACK) } else { bar });
            at += run;
        }
        out
    });
    col().key("qr-code").role("img").label(tr("Login code to scan")).padding(sc(DOT * 4.0)).radius(sc(8.0)).fill(Color::WHITE).children(rows)
}

pub(in crate::app) fn scene_qr(s: &mut State) {
    s.account.qr = Some(Qr { step: Some(Step::Code("https://discord.com/ra/UZ0-kOVzXDZTFVV5_QlpURSO2BQHrtkKWHNpIGoDI0k".into())), error: None });
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn a_key_answers_the_login_or_the_change_that_asked() {
        let (mut s, mut rx) = testing::state();
        s.mfa = Some(MfaPrompt { ticket: "L".into(), webauthn: Some("{}".into()), ..Default::default() });
        s.security_key_answered("L".into(), Ok("proof".into()));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Mfa { kind, ticket, code }) if kind == "webauthn" && ticket == "L" && code == "proof"));
        s.mfa = None;
        s.security_key_answered("H".into(), Ok("proof".into()));
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.body.unwrap(), json!({"ticket": "H", "mfa_type": "webauthn", "data": "proof"}));
    }

    #[test]
    fn a_code_login_shows_each_step_and_stops_when_left() {
        let (mut s, mut rx) = testing::state();
        s.start_qr();
        assert!(matches!(rx.try_recv(), Ok(Cmd::QrLogin)));
        s.note_qr(Ok(Step::Scanned("ann".into())));
        assert_eq!(s.account.qr.as_ref().unwrap().step, Some(Step::Scanned("ann".into())));
        s.stop_qr();
        assert!(matches!(rx.try_recv(), Ok(Cmd::QrStop)));
        s.note_qr(Err("late".into()));
        assert!(s.account.qr.is_none());
    }
}
