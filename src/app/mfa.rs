//! Confirming who we are when Discord asks before a sensitive change.

use super::dialog::{Dialog, Field};
use super::*;
use serde_json::{Value, json};

/// How long Discord takes a confirmation for, a little under its five minutes.
const VALID: f64 = 280.0;

#[derive(Default)]
pub struct Mfa {
    /// The request waiting for a confirmation, its call and the dialog it came from.
    held: Option<(u64, Request, Option<Dialog>)>,
    token: Option<(String, f64)>,
}

fn method_name(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "totp" => tr("Authenticator app code"),
        "sms" => tr("Text message code"),
        "backup" => tr("Backup code"),
        "password" => tr("Password"),
        "webauthn" => tr("Security key"),
        _ => return None,
    })
}

impl State {
    /// The latest confirmation, while Discord still takes it.
    pub(super) fn mfa_token(&self) -> Option<String> {
        self.mfa_confirm.token.as_ref().filter(|t| t.1 > self.now).map(|t| t.0.clone())
    }

    /// A request was refused until we confirm: asks, then sends it again.
    pub(super) fn confirm_identity(&mut self, call: u64, request: Request, mfa: &Value, tx: &mut Tx) {
        let ticket = mfa["ticket"].as_str().unwrap_or_default().to_owned();
        let listed = mfa["methods"].as_array().into_iter().flatten();
        let methods: Vec<(String, Value)> =
            listed.filter_map(|m| Some((m["type"].as_str()?.to_owned(), m["challenge"].clone()))).collect();
        let choices: Vec<(String, &str)> =
            methods.iter().filter_map(|(m, _)| Some((m.clone(), method_name(m)?))).collect();
        if ticket.is_empty() || choices.is_empty() {
            let e = tr("Discord wants a confirmation runecord can't give.").to_owned();
            return self.answer_call(call, Err(e), tx);
        }
        let under = self.overlays.dialog.take();
        self.mfa_confirm.token = None;
        self.mfa_confirm.held = Some((call, request, under));
        let mut fields = vec![Field::note(tr("Discord wants to be sure it's you before making this change."))];
        let first = choices[0].0.clone();
        fields.push(Field::choice("kind", tr("Confirm with"), choices.clone(), &first));
        fields.push(Field::secret("code", tr("Code, password, or your security key's PIN if it has one")));
        if choices.iter().any(|c| c.0 == "sms") {
            fields.push(Field::note(tr("For a text message, continue with the code left empty to have one sent.")));
        }
        let dialog = Dialog::new(tr("Confirm it's you"), tr("Continue"), fields, move |s, v, _| {
            let kind = v.text("kind").to_owned();
            let code = v.text("code").trim().to_owned();
            if kind == "webauthn" {
                let challenge = methods.iter().find(|m| m.0 == kind).and_then(|m| m.1.as_str());
                return s.use_security_key(challenge.unwrap_or_default(), &ticket, &code);
            }
            if kind == "sms" && code.is_empty() {
                let request = Request::post("/auth/mfa/sms/send", json!({"ticket": ticket}));
                return s.call(request, |s, result, _| match result {
                    Ok(v) => s.dialog_error(tf!("Sent to {unwrap_or}. Enter the code.", unwrap_or = v["phone"].as_str().filter(|_| !s.hides_personal()).unwrap_or(tr("your phone")))),
                    Err(e) => s.dialog_error(e),
                });
            }
            if code.is_empty() {
                return s.dialog_error(tr("Enter the code or password."));
            }
            s.finish_mfa(&ticket, &kind, &code);
        });
        self.open_dialog(dialog, tx);
    }

    /// Sends the proof; the held request follows on success.
    pub(super) fn finish_mfa(&mut self, ticket: &str, kind: &str, data: &str) {
        let body = json!({"ticket": ticket, "mfa_type": kind, "data": data});
        self.call(Request::post("/mfa/finish", body), |s, result, _| {
            let token = result.and_then(|v| v["token"].as_str().map(str::to_owned).ok_or_else(|| tr("Discord didn't confirm it.").into()));
            match token {
                Ok(token) => {
                    s.mfa_confirm.token = Some((token.clone(), s.now + VALID));
                    let Some((id, mut request, under)) = s.mfa_confirm.held.take() else { return };
                    s.overlays.dialog = under;
                    request.mfa = Some(token);
                    s.cmd(Cmd::Call { id, request });
                }
                Err(e) => s.dialog_error(e),
            }
        });
    }

    /// The confirmation was closed: the request it held fails, back in its own dialog.
    pub(super) fn drop_confirmation(&mut self, tx: &mut Tx) -> bool {
        let Some((id, _, under)) = self.mfa_confirm.held.take() else { return false };
        self.overlays.dialog = under;
        self.answer_call(id, Err(tr("Cancelled: Discord needs you to confirm this.").into()), tx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    #[test]
    fn a_confirmed_request_is_sent_again_and_answers_its_own_form() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_dialog(Dialog::confirm("Delete", "Sure?", "Delete", |s, _, _| {
            s.submit_call(Request::delete("/guilds/1"), |s, _, _| s.toast("gone"));
        }), &mut tx);
        s.submit_dialog(&mut tx);
        let (id, request) = testing::next_call(&mut rx).unwrap();
        let mfa = json!({"ticket": "T", "methods": [{"type": "totp"}, {"type": "sms"}]});
        s.apply(Event::MfaNeeded { id, request: request.clone(), mfa: mfa.clone() }, &mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "a code is needed");
        s.finish_mfa("T", "totp", "123456");
        let (finish, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body.unwrap()), ("/mfa/finish", json!({"ticket": "T", "mfa_type": "totp", "data": "123456"})));
        s.answer_call(finish, Ok(json!({"token": "JWT"})), &mut tx);
        let (again, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((again, r.path.as_str(), r.mfa.as_deref()), (id, "/guilds/1", Some("JWT")));
        assert!(s.overlays.dialog.is_some(), "the form is back until the answer");
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert!(s.overlays.dialog.is_none());
        // The confirmation carries over to the next change, and closing one fails its request.
        s.call(Request::delete("/guilds/2"), |s, r, _| s.overlays.notice = r.err());
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.mfa.as_deref(), Some("JWT"));
        s.apply(Event::MfaNeeded { id, request: r, mfa }, &mut tx);
        s.dismiss_dialog(&mut tx);
        assert!(s.overlays.dialog.is_none() && s.overlays.notice.as_deref().unwrap().contains("Cancelled"));
    }
}
