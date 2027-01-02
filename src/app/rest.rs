//! REST requests answered by a closure, for features that need no worker state of their own,
//! and gateway events and commands passed through as JSON.

use super::*;
use crate::api::ApiError;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

type Answer = Box<dyn FnOnce(&mut State, Result<Value, Failure>, &mut Tx)>;

/// A request that came to nothing. `why` is for people; what to do about it goes by the rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Failure {
    pub why: String,
    /// Discord read what was sent and won't have it, so asking again needs other values.
    pub invalid: bool,
    /// Discord's number for why it refused, when it gave one.
    pub code: Option<u64>,
    /// The HTTP status, when Discord answered.
    pub status: Option<u16>,
    /// Discord wants a captcha first.
    pub captcha: bool,
}

impl From<ApiError> for Failure {
    fn from(e: ApiError) -> Self {
        let captcha = e.wants_captcha();
        // Wanting a captcha has the same status, but is not about what was sent.
        let invalid = !captcha && matches!(&e, ApiError::Http(400, body) if serde_json::from_str::<Value>(body).is_ok());
        Self { why: e.to_string(), invalid, code: e.code(), status: e.status(), captcha }
    }
}

/// Requests waiting for their answer. Logging out drops them.
#[derive(Default)]
pub struct Calls(HashMap<u64, (bool, Answer)>);

/// Whether taking this request may replace our token, ending the current session.
fn renews(r: &Request) -> bool {
    r.method != "GET" && (r.path == "/users/@me" || r.path.starts_with("/users/@me/mfa/"))
}

impl Calls {
    /// Whether a request that may replace our token is on its way.
    pub(super) fn renewing(&self) -> bool {
        self.0.values().any(|c| c.0)
    }
}

/// One REST request. `path` starts with `/` and holds already encoded segments and query.
#[derive(Clone, PartialEq)]
pub struct Request {
    pub method: &'static str,
    pub path: String,
    pub body: Option<Value>,
    /// Shown in the server's audit log.
    pub reason: Option<String>,
    /// Sent as `files[n]` beside `payload_json`.
    pub files: Vec<UploadFile>,
    /// The files' body is plain form fields beside `file`, as stickers need.
    pub form: bool,
    /// Proof of who we are, for changes Discord asks it for.
    pub mfa: Option<String>,
}

/// Bodies hold passwords and some paths hold gift codes, so neither shows.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.method, crate::gift::path_without_code(&self.path))
    }
}

impl Request {
    pub fn new(method: &'static str, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
            reason: None,
            files: Vec::new(),
            form: false,
            mfa: None,
        }
    }

    pub fn get(path: impl Into<String>) -> Self {
        Self::new("GET", path)
    }

    pub fn post(path: impl Into<String>, body: Value) -> Self {
        Self::new("POST", path).body(body)
    }

    pub fn patch(path: impl Into<String>, body: Value) -> Self {
        Self::new("PATCH", path).body(body)
    }

    pub fn put(path: impl Into<String>, body: Value) -> Self {
        Self::new("PUT", path).body(body)
    }

    pub fn delete(path: impl Into<String>) -> Self {
        Self::new("DELETE", path)
    }

    pub fn body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    pub fn reason(mut self, reason: &str) -> Self {
        self.reason = Some(reason.trim().to_owned()).filter(|r| !r.is_empty());
        self
    }
}

impl State {
    /// Sends a request; `then` runs on the UI thread with the decoded answer (`Null` when the
    /// body is empty).
    pub fn call(
        &mut self,
        request: Request,
        then: impl FnOnce(&mut State, Result<Value, String>, &mut Tx) + 'static,
    ) {
        self.call_typed(request, move |s, result, tx| then(s, result.map_err(|f| f.why), tx));
    }

    /// [`State::call`] for callers that treat refused values apart from other failures.
    pub(super) fn call_typed(&mut self, mut request: Request, then: impl FnOnce(&mut State, Result<Value, Failure>, &mut Tx) + 'static) {
        request.mfa = self.mfa_token();
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.calls.0.insert(id, (renews(&request), Box::new(then)));
        self.cmd(Cmd::Call { id, request });
    }

    /// [`State::call`] for actions whose effect arrives over the gateway: only a failure shows,
    /// as "`what` failed: …".
    pub fn call_or_notice(&mut self, what: &'static str, request: Request) {
        self.call(request, move |s, result, _| {
            if let Err(e) = result {
                s.overlays.notice = Some(tf!("{what} failed: {e}", what = what, e = e));
            }
        });
    }

    pub(super) fn answer_call(&mut self, id: u64, result: Result<Value, String>, tx: &mut Tx) {
        self.finish_call(id, result.map_err(|why| Failure { why, ..Default::default() }), tx);
    }

    pub(super) fn finish_call(&mut self, id: u64, result: Result<Value, Failure>, tx: &mut Tx) {
        if let Some((_, then)) = self.calls.0.remove(&id) {
            then(self, result, tx);
            self.settle_session();
        }
    }

    /// Sends a raw gateway payload; dropped while disconnected.
    pub fn gateway_send(&self, payload: Value) {
        self.cmd(Cmd::Gateway(payload));
    }

    /// Every gateway dispatch as Discord sent it, after its typed event if it has one. Returns
    /// whether anything visible changed.
    pub(super) fn apply_dispatch(&mut self, kind: &str, data: &Value, tx: &mut Tx) -> bool {
        let mut changed = false;
        changed |= self.content_dispatch(kind, data, tx);
        changed |= self.synced_dispatch(kind, data);
        changed |= self.search_dispatch(kind, data);
        changed |= self.reactions_dispatch(kind, data);
        changed |= self.components_dispatch(kind, data, tx);
        changed |= self.reading_dispatch(kind, data, tx);
        changed |= self.composing_dispatch(kind, data, tx);
        changed |= self.media_dispatch(kind, data, tx);
        changed |= self.notify_dispatch(kind, data, tx);
        changed |= self.people_dispatch(kind, data, tx);
        changed |= self.servers_dispatch(kind, data, tx);
        changed |= self.threads_dispatch(kind, data, tx);
        changed |= self.admin_dispatch(kind, data, tx);
        changed |= self.account_dispatch(kind, data, tx);
        changed |= self.calls_dispatch(kind, data, tx);
        changed |= self.gifts_dispatch(kind, data);
        changed |= self.quests_dispatch(kind, data);
        if changed && let Some(sw) = &mut self.palette.switcher {
            sw.invalidate();
        }
        changed
    }

    pub(super) fn feature_tick(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        changed |= self.content_tick(tx);
        changed |= self.components_tick(tx);
        changed |= self.reading_tick(tx);
        changed |= self.composing_tick(tx);
        changed |= self.media_tick(tx);
        changed |= self.notify_tick(tx);
        changed |= self.people_tick(tx);
        changed |= self.servers_tick(tx);
        changed |= self.threads_tick(tx);
        changed |= self.admin_tick(tx);
        changed |= self.account_tick(tx);
        changed |= self.voice_tick(tx);
        changed |= self.overlay_tick();
        changed
    }

    /// A short confirmation at the bottom of the window.
    pub fn toast(&mut self, message: impl Into<String>) {
        self.overlays.toast = Some((message.into(), self.now + 4.0));
    }
}

pub(super) fn toast_view(message: &str, p: &Pal) -> El {
    layer(col())
        .key("toast-area")
        .pin(Some(0.0), None, Some(0.0), Some(sc(72.0)))
        .items_center()
        .child(
            el().key("toast")
                .role("status")
                .label(message.to_owned())
                .px(sc(14.0))
                .py(sc(9.0))
                .radius(sc(8.0))
                .fill(p.panel)
                .border(1.0, p.edge)
                .child(text(message.to_owned()).font(style(14.0, 500.0)).color(p.text)),
        )
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// A logged-in state whose worker commands land in the receiver.
    pub fn state() -> (State, UnboundedReceiver<Cmd>) {
        let (cmds, rx) = tokio::sync::mpsc::unbounded_channel();
        let (_, events) = std::sync::mpsc::channel();
        let mut s = State {
            session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
            ..State::default()
        };
        scene_main(&mut s);
        (s, rx)
    }

    /// The next REST call sent, with its id for `answer_call`; other commands are skipped.
    pub fn next_call(rx: &mut UnboundedReceiver<Cmd>) -> Option<(u64, Request)> {
        while let Ok(cmd) = rx.try_recv() {
            if let Cmd::Call { id, request } = cmd {
                return Some((id, request));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_refused_values_count_as_invalid() {
        let of = |e: ApiError| Failure::from(e).invalid;
        let taken = r#"{"code": 50020, "message": "That link is taken"}"#;
        let refused = Failure { why: "That link is taken".into(), invalid: true, code: Some(50020), status: Some(400), captcha: false };
        assert_eq!(Failure::from(ApiError::Http(400, taken.into())), refused);
        assert!(!of(ApiError::Http(400, r#"{"captcha_key": ["captcha-required"]}"#.into())));
        assert!(!of(ApiError::Http(403, taken.into())) && !of(ApiError::Http(429, taken.into())));
        assert!(!of(ApiError::Captcha) && !of(ApiError::MfaNeeded(Value::Null)) && !of(ApiError::Unsent("big".into())));
        assert!(!of(ApiError::Net("timed out".into())) && !of(ApiError::Unauthorized));
    }

    #[test]
    fn a_failure_keeps_its_kind_in_every_language() {
        for l in &i18n::LANGUAGES {
            i18n::in_language(l.code, || {
                let of = |e: ApiError| Failure::from(e);
                let captcha = of(ApiError::Http(400, r#"{"captcha_key": ["captcha-required"]}"#.into()));
                assert!(captcha.captcha && captcha.status == Some(400) && of(ApiError::Captcha).captcha);
                let gone = of(ApiError::Http(404, r#"{"message": "captcha"}"#.into()));
                assert!(!gone.captcha && gone.status == Some(404));
                assert_eq!(of(ApiError::Net("HTTP 404".into())).status, None);
            });
        }
    }

    #[test]
    fn answers_reach_their_own_call_once_and_logout_drops_them() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.call(Request::get("/a"), |s, r, _| s.toast(format!("a {}", r.unwrap())));
        s.call_or_notice("Kick", Request::delete("/b").reason("  spam "));
        let (a, _) = testing::next_call(&mut rx).unwrap();
        let (b, request) = testing::next_call(&mut rx).unwrap();
        assert_eq!(request.reason.as_deref(), Some("spam"));

        s.answer_call(b, Err("missing permission".into()), &mut tx);
        assert_eq!(s.overlays.notice.as_deref(), Some("Kick failed: missing permission"));
        s.answer_call(a, Ok(json!(1)), &mut tx);
        assert_eq!(s.overlays.toast.as_ref().unwrap().0, "a 1");
        s.overlays.toast = None;
        s.answer_call(a, Ok(json!(2)), &mut tx);
        assert!(s.overlays.toast.is_none());
    }
}
