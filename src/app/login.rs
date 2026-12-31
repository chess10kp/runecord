use super::*;

/// The login form: what the user typed, the two-factor step, and the answer to the last attempt.
#[derive(Default)]
pub struct Login {
    mode: LoginMode,
    email: TextEdit,
    password: SecretInput,
    token: TextEdit,
    /// The two-factor step Discord asked for; its code box is reset with it.
    mfa: Option<MfaPrompt>,
    mfa_code: TextEdit,
    /// Why the last attempt failed; cleared whenever a new one starts.
    error: Option<String>,
    /// An attempt is on its way; nothing more is sent until it is answered.
    busy: bool,
}

impl Login {
    pub fn mode(&self) -> LoginMode {
        self.mode
    }

    pub fn email(&self) -> &TextEdit {
        &self.email
    }

    pub fn email_mut(&mut self) -> &mut TextEdit {
        &mut self.email
    }

    pub fn password(&self) -> &SecretInput {
        &self.password
    }

    pub fn password_mut(&mut self) -> &mut SecretInput {
        &mut self.password
    }

    pub fn token(&self) -> &TextEdit {
        &self.token
    }

    pub fn token_mut(&mut self) -> &mut TextEdit {
        &mut self.token
    }

    pub fn mfa(&self) -> Option<&MfaPrompt> {
        self.mfa.as_ref()
    }

    pub fn mfa_code(&self) -> &TextEdit {
        &self.mfa_code
    }

    pub fn mfa_code_mut(&mut self) -> &mut TextEdit {
        &mut self.mfa_code
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Shows the other form; an error about the old one no longer applies.
    pub fn set_mode(&mut self, mode: LoginMode) {
        self.mode = mode;
        self.error = None;
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    /// Marks an attempt as sent.
    pub fn begin(&mut self) {
        self.busy = true;
        self.error = None;
    }

    pub fn can_submit(&self) -> bool {
        if self.busy {
            return false;
        }
        if self.mfa.is_some() {
            return !self.mfa_code.text.trim().is_empty();
        }
        match self.mode {
            LoginMode::Token => !self.token.text.trim().is_empty(),
            LoginMode::Email => !self.email.text.trim().is_empty() && !self.password.is_empty(),
        }
    }

    /// The command for whichever form is showing, marking it sent; `None` if it can't be sent.
    pub fn submit(&mut self) -> Option<Cmd> {
        if !self.can_submit() {
            return None;
        }
        let cmd = if let Some(m) = &self.mfa {
            let kind = if m.use_backup { "backup" } else if m.use_sms { "sms" } else { "totp" }.to_owned();
            Cmd::Mfa { kind, ticket: m.ticket.clone(), code: self.mfa_code.text.trim().to_owned() }
        } else {
            match self.mode {
                LoginMode::Token => Cmd::Login(self.token.text.trim().to_owned()),
                LoginMode::Email => Cmd::PasswordLogin {
                    email: self.email.text.trim().to_owned(),
                    password: self.password.expose_secret(|p| p.to_owned()),
                },
            }
        };
        self.begin();
        Some(cmd)
    }

    /// Logged in: the form and every secret typed into it are dropped.
    pub fn succeeded(&mut self) {
        self.busy = false;
        self.token.clear();
        self.email.clear();
        self.password.clear();
        self.leave_mfa_step();
    }

    pub fn failed(&mut self, why: String) {
        self.busy = false;
        self.error = Some(why);
    }

    /// Discord wants a second factor; the password has done its job.
    pub fn mfa_required(&mut self, prompt: MfaPrompt) {
        self.busy = false;
        self.error = None;
        self.password.clear();
        self.mfa_code.clear();
        self.mfa = Some(prompt);
    }

    pub fn sms_sent(&mut self) {
        if let Some(m) = &mut self.mfa {
            m.sms_sent = true;
        }
    }

    /// Changes how the code is given; a code typed for the old way is dropped. Returns the ticket.
    pub fn change_mfa(&mut self, f: impl FnOnce(&mut MfaPrompt)) -> Option<String> {
        let m = self.mfa.as_mut()?;
        f(m);
        self.mfa_code.clear();
        Some(m.ticket.clone())
    }

    /// Takes `(challenge, ticket, pin)` to have a security key answer, the PIN coming from the code box.
    pub fn take_security_key(&mut self) -> Option<(String, String, String)> {
        let m = self.mfa.as_ref()?;
        let challenge = m.webauthn.clone()?;
        let found = (challenge, m.ticket.clone(), self.mfa_code.text.trim().to_owned());
        self.mfa_code.clear();
        self.error = None;
        Some(found)
    }

    /// Whether this ticket is the login's two-factor step.
    pub fn is_mfa_ticket(&self, ticket: &str) -> bool {
        self.mfa.as_ref().is_some_and(|m| m.ticket == ticket)
    }

    /// Back to the first form.
    pub fn leave_mfa(&mut self) {
        self.leave_mfa_step();
        self.error = None;
    }

    fn leave_mfa_step(&mut self) {
        self.mfa = None;
        self.mfa_code.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> MfaPrompt {
        MfaPrompt { ticket: "t".into(), totp: true, sms: true, ..Default::default() }
    }

    #[test]
    fn nothing_is_sent_twice_or_empty() {
        let mut l = Login::default();
        assert!(l.submit().is_none());
        l.set_mode(LoginMode::Token);
        *l.token_mut() = TextEdit::new("  tok ");
        assert!(matches!(l.submit(), Some(Cmd::Login(t)) if t == "tok"));
        assert!(l.busy() && !l.can_submit());
        assert!(l.submit().is_none());
    }

    #[test]
    fn an_answer_settles_busy_and_error_together() {
        let mut l = Login::default();
        l.begin();
        l.failed("bad".into());
        assert!(!l.busy() && l.error() == Some("bad"));
        l.begin();
        assert!(l.busy() && l.error().is_none());
        l.failed("bad".into());
        l.set_mode(LoginMode::Token);
        assert!(l.error().is_none());
    }

    #[test]
    fn the_mfa_code_goes_with_its_step_and_secrets_go_on_success() {
        let mut l = Login::default();
        *l.email_mut() = TextEdit::new("a@b");
        *l.password_mut() = SecretInput::new("pw");
        l.begin();
        l.mfa_required(prompt());
        assert!(!l.busy() && l.password().is_empty());
        *l.mfa_code_mut() = TextEdit::new("123");
        assert!(matches!(l.submit(), Some(Cmd::Mfa { kind, code, .. }) if kind == "totp" && code == "123"));
        assert_eq!(l.change_mfa(|m| m.use_sms = true).as_deref(), Some("t"));
        assert!(l.mfa_code().text.is_empty());
        *l.mfa_code_mut() = TextEdit::new("9");
        l.leave_mfa();
        assert!(l.mfa().is_none() && l.mfa_code().text.is_empty());
        l.mfa_required(prompt());
        *l.mfa_code_mut() = TextEdit::new("9");
        l.succeeded();
        assert!(l.mfa().is_none() && l.mfa_code().text.is_empty() && l.email().text.is_empty() && !l.busy());
    }
}
