//! Modal forms, full-window pages, and the buttons they share.

use super::rest::Request;
use super::*;
use serde_json::Value;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    Primary,
    Danger,
}

/// A compact labelled button.
pub(super) fn button(
    key: impl Into<String>,
    label: &str,
    tone: Tone,
    p: &Pal,
    on: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let (fill, hover, color) = match tone {
        Tone::Plain => (p.hover, p.selected, p.text),
        Tone::Primary => (p.blurple, p.blurple_hover, Color::WHITE),
        Tone::Danger => (c("#da373c"), c("#a12d2f"), Color::WHITE),
    };
    let frame = outlined(el(), p)
        .key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .min_h(sc(32.0))
        .max_w_full()
        .px(sc(12.0))
        .center()
        .radius(control_radius())
        .fill(fill)
        .child(text(label.to_owned()).font(style(13.0, 500.0)).color(color).wrap().shrink())
        .on_press(on);
    if tone == Tone::Plain { frame.reacts(hover) } else { frame.reacts_deep(hover) }
}

pub enum FieldKind {
    Text(TextEdit),
    /// Several lines; Enter adds one.
    Area(TextEdit),
    Secret(SecretInput),
    Toggle(bool),
    /// One of `(value, label)`.
    Choice(Vec<(String, String)>, usize),
    /// The same, side by side.
    Segments(Vec<(String, String)>, usize),
    /// Any of `(value, label, checked)`.
    Checks(Vec<(String, String, bool)>),
    /// Files, at most so many.
    Files(Vec<std::path::PathBuf>, usize),
    /// A line of explanation; it has no value.
    Note,
}

pub struct Field {
    pub key: &'static str,
    pub label: String,
    pub kind: FieldKind,
}

impl Field {
    fn new(key: &'static str, label: impl Into<String>, kind: FieldKind) -> Self {
        Self {
            key,
            label: label.into(),
            kind,
        }
    }

    pub fn text(key: &'static str, label: impl Into<String>, value: &str) -> Self {
        Self::new(key, label, FieldKind::Text(TextEdit::new(value)))
    }

    pub fn area(key: &'static str, label: impl Into<String>, value: &str) -> Self {
        Self::new(key, label, FieldKind::Area(TextEdit::new(value)))
    }

    pub fn secret(key: &'static str, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Secret(SecretInput::default()))
    }

    pub fn toggle(key: &'static str, label: impl Into<String>, on: bool) -> Self {
        Self::new(key, label, FieldKind::Toggle(on))
    }

    /// `selected` is a value; an unknown one selects the first option.
    pub fn choice<V: Into<String>, L: Into<String>>(
        key: &'static str,
        label: impl Into<String>,
        options: impl IntoIterator<Item = (V, L)>,
        selected: &str,
    ) -> Self {
        let options: Vec<(String, String)> = options
            .into_iter()
            .map(|(v, l)| (v.into(), l.into()))
            .collect();
        let at = options.iter().position(|o| o.0 == selected).unwrap_or(0);
        Self::new(key, label, FieldKind::Choice(options, at))
    }

    /// [`Self::choice`] side by side, for a few short options.
    pub fn segments<V: Into<String>, L: Into<String>>(
        key: &'static str,
        label: impl Into<String>,
        options: impl IntoIterator<Item = (V, L)>,
        selected: &str,
    ) -> Self {
        let mut field = Self::choice(key, label, options, selected);
        if let FieldKind::Choice(options, at) = field.kind {
            field.kind = FieldKind::Segments(options, at);
        }
        field
    }

    pub fn checks(
        key: &'static str,
        label: impl Into<String>,
        options: Vec<(String, String, bool)>,
    ) -> Self {
        Self::new(key, label, FieldKind::Checks(options))
    }

    pub fn files(key: &'static str, label: impl Into<String>, most: usize) -> Self {
        Self::new(key, label, FieldKind::Files(Vec::new(), most))
    }

    pub fn note(label: impl Into<String>) -> Self {
        Self::new("", label, FieldKind::Note)
    }
}

/// What was entered, by field key.
pub struct Values(Vec<(&'static str, Vec<String>)>);

impl Values {
    pub fn many(&self, key: &str) -> &[String] {
        self.0.iter().find(|v| v.0 == key).map_or(&[], |v| &v.1)
    }

    /// The trimmed text, secret or chosen value; empty when there is no such field.
    pub fn text(&self, key: &str) -> &str {
        self.many(key).first().map_or("", |v| v.trim())
    }

    pub fn on(&self, key: &str) -> bool {
        !self.many(key).is_empty()
    }
}

type Submit = Rc<dyn Fn(&mut State, &Values, &mut Tx)>;

/// A form over the window. `submit` runs on its button (or Enter in a one-line field) and
/// either calls [`State::submit_call`] or closes the dialog itself.
pub struct Dialog {
    id: u64,
    title: String,
    pub(super) fields: Vec<Field>,
    action: String,
    tone: Tone,
    /// What the button that gives up says, where "Cancel" could be misread.
    way_out: Option<&'static str>,
    other_way: Option<OtherWay>,
    submit: Submit,
    pub error: Option<String>,
    pub busy: bool,
}

/// Another way to get it done, or to somewhere else, under what is asked.
struct OtherWay {
    label: &'static str,
    on: Submit,
    /// It is offered only once the request failed.
    after_failure: bool,
}

impl Dialog {
    pub fn new(
        title: impl Into<String>,
        action: impl Into<String>,
        fields: Vec<Field>,
        submit: impl Fn(&mut State, &Values, &mut Tx) + 'static,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            title: title.into(),
            fields,
            action: action.into(),
            tone: Tone::Primary,
            way_out: None,
            other_way: None,
            submit: Rc::new(submit),
            error: None,
            busy: false,
        }
    }

    /// A yes/no question about something that can't be undone.
    pub fn confirm(
        title: impl Into<String>,
        question: impl Into<String>,
        action: impl Into<String>,
        submit: impl Fn(&mut State, &Values, &mut Tx) + 'static,
    ) -> Self {
        let mut d = Self::new(title, action, vec![Field::note(question)], submit);
        d.tone = Tone::Danger;
        d
    }

    pub fn danger(mut self) -> Self {
        self.tone = Tone::Danger;
        self
    }

    pub fn way_out(mut self, label: &'static str) -> Self {
        self.way_out = Some(label);
        self
    }

    /// What to offer once the request failed.
    pub fn other_way(mut self, label: &'static str, on: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        self.other_way = Some(OtherWay { label, on: Rc::new(move |s: &mut State, _: &Values, tx: &mut Tx| on(s, tx)), after_failure: true });
        self
    }

    /// What to offer from the start; it is told what was entered so far.
    pub fn side_way(mut self, label: &'static str, on: impl Fn(&mut State, &Values, &mut Tx) + 'static) -> Self {
        self.other_way = Some(OtherWay { label, on: Rc::new(on), after_failure: false });
        self
    }

    fn values(&self) -> Values {
        Values(
            self.fields
                .iter()
                .map(|f| {
                    let v = match &f.kind {
                        FieldKind::Text(e) | FieldKind::Area(e) => vec![e.text.clone()],
                        FieldKind::Secret(e) => vec![e.expose_secret(|p| p.to_owned())],
                        FieldKind::Toggle(on) => on.then(|| "true".to_owned()).into_iter().collect(),
                        FieldKind::Choice(options, at) | FieldKind::Segments(options, at) => {
                            options.get(*at).map(|o| o.0.clone()).into_iter().collect()
                        }
                        FieldKind::Checks(options) => {
                            options.iter().filter(|o| o.2).map(|o| o.0.clone()).collect()
                        }
                        FieldKind::Files(paths, _) => {
                            paths.iter().map(|p| p.to_string_lossy().into_owned()).collect()
                        }
                        FieldKind::Note => Vec::new(),
                    };
                    (f.key, v)
                })
                .collect(),
        )
    }
}

/// How wide a bare page is before it gets margins.
pub(super) const BARE_WIDTH: f32 = 1018.0;

/// What a page is, as far as leaving it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageKind {
    /// Has the plain title bar.
    Titled,
    /// The start of the shop, titled too; told apart to load it again while it is open.
    Shop,
    /// The quests, titled too; told apart to load it again while it is open.
    Quests,
    /// These draw their own title and way out.
    UserSettings,
    ServerSettings,
}

impl PageKind {
    pub(super) fn titled(self) -> bool {
        matches!(self, Self::Titled | Self::Shop | Self::Quests)
    }
}

/// A page covering the main window, under dialogs and menus.
pub struct Page {
    title: String,
    pub(super) kind: PageKind,
    view: Rc<dyn Fn(&State, &Pal) -> El>,
}

impl State {
    pub fn open_dialog(&mut self, dialog: Dialog, tx: &mut Tx) {
        self.overlays.menu = None;
        if let Some(i) = dialog
            .fields
            .iter()
            .position(|f| matches!(f.kind, FieldKind::Text(_) | FieldKind::Area(_) | FieldKind::Secret(_)))
        {
            tx.focus(format!("dialog-{i}"), false);
        }
        self.overlays.dialog = Some(dialog);
    }

    /// Closes the dialog as the user asks, giving up what it was confirming.
    pub fn dismiss_dialog(&mut self, tx: &mut Tx) {
        if !self.drop_confirmation(tx) {
            self.close_dialog();
        }
    }

    pub fn close_dialog(&mut self) {
        self.overlays.dialog = None;
    }

    pub fn submit_dialog(&mut self, tx: &mut Tx) {
        let Some(d) = self.overlays.dialog.as_mut().filter(|d| !d.busy) else {
            return;
        };
        d.error = None;
        let (submit, values) = (d.submit.clone(), d.values());
        submit(self, &values, tx);
    }

    pub(super) fn take_other_way(&mut self, tx: &mut Tx) {
        let Some(d) = self.overlays.dialog.as_ref().filter(|d| !d.busy) else { return };
        if let Some(way) = &d.other_way {
            let (on, values) = (way.on.clone(), d.values());
            on(self, &values, tx);
        }
    }

    /// Shows `error` in the open dialog.
    pub fn dialog_error(&mut self, error: impl Into<String>) {
        if let Some(d) = &mut self.overlays.dialog {
            d.error = Some(error.into());
            d.busy = false;
        }
    }

    /// Sends the open dialog's request: it closes and `then` runs on success, and stays open
    /// with the reason on failure.
    pub fn submit_call(
        &mut self,
        request: Request,
        then: impl FnOnce(&mut State, Value, &mut Tx) + 'static,
    ) {
        self.submit_call_explained(request, |_, e| e.why, then);
    }

    /// [`State::submit_call`], with `explain` putting a refusal in the user's words.
    pub(super) fn submit_call_explained(
        &mut self,
        request: Request,
        explain: impl FnOnce(&mut State, Failure) -> String + 'static,
        then: impl FnOnce(&mut State, Value, &mut Tx) + 'static,
    ) {
        let id = self.overlays.dialog.as_mut().map(|d| {
            d.busy = true;
            d.id
        });
        self.call_typed(request, move |s, result, tx| {
            let open = s.overlays.dialog.as_ref().map(|d| d.id) == id;
            match result {
                Ok(v) => {
                    if open {
                        s.overlays.dialog = None;
                    }
                    then(s, v, tx);
                }
                Err(e) => {
                    let e = explain(s, e);
                    if open && id.is_some() { s.dialog_error(e) } else { s.overlays.notice = Some(e) }
                }
            }
        });
    }

    /// Opens a page over the window; pages stack and Escape closes the top one.
    pub fn open_page(
        &mut self,
        title: impl Into<String>,
        view: impl Fn(&State, &Pal) -> El + 'static,
    ) {
        self.push_page(title.into(), PageKind::Titled, Rc::new(view));
    }

    /// A page that is the whole window, without a title bar.
    pub(super) fn open_bare_page(&mut self, title: impl Into<String>, kind: PageKind, view: impl Fn(&State, &Pal) -> El + 'static) {
        self.push_page(title.into(), kind, Rc::new(view));
    }

    pub(super) fn push_page(&mut self, title: String, kind: PageKind, view: Rc<dyn Fn(&State, &Pal) -> El>) {
        self.overlays.menu = None;
        self.overlays.pages.push(Page { title, kind, view });
    }

    pub fn close_page(&mut self) {
        self.overlays.pages.pop();
        self.left_family();
    }

    fn dialog_field(&mut self, i: usize) -> Option<&mut FieldKind> {
        Some(&mut self.overlays.dialog.as_mut()?.fields.get_mut(i)?.kind)
    }

    pub(super) fn choose_files(&mut self, i: usize, paths: Vec<std::path::PathBuf>) {
        if let Some(FieldKind::Files(chosen, most)) = self.dialog_field(i) {
            for path in paths {
                if chosen.len() < *most && !chosen.contains(&path) {
                    chosen.push(path);
                }
            }
        }
    }

    fn dialog_edit(&mut self, i: usize) -> &mut TextEdit {
        // The fallback only takes keys typed in the frame the dialog closed.
        let OverlaysState { dialog, scratch, .. } = &mut self.overlays;
        match dialog.as_mut().and_then(|d| d.fields.get_mut(i)).map(|f| &mut f.kind) {
            Some(FieldKind::Text(e) | FieldKind::Area(e)) => e,
            _ => scratch,
        }
    }

    fn dialog_secret(&mut self, i: usize) -> &mut SecretInput {
        let OverlaysState { dialog, scratch_secret, .. } = &mut self.overlays;
        match dialog.as_mut().and_then(|d| d.fields.get_mut(i)).map(|f| &mut f.kind) {
            Some(FieldKind::Secret(e)) => e,
            _ => scratch_secret,
        }
    }
}

pub(super) fn option_row(key: String, role: &'static str, label: &str, on: bool, p: &Pal) -> El {
    row()
        .key(key)
        .role(role)
        .label(label.to_owned())
        .checked(on)
        .focusable(true)
        .w_full()
        .min_h(sc(30.0))
        .px(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(4.0))
        .chosen(on, p)
        .child(
            el().size(sc(16.0), sc(16.0))
                .center()
                .radius(sc(if role == "radio" { 8.0 } else { 4.0 }))
                .border(1.0, if on { p.link } else { p.muted })
                .child(text(if on { "✓" } else { "" }).font(style(11.0, 700.0)).color(p.link)),
        )
        .child(
            text(label.to_owned())
                .font(style(14.0, 500.0))
                .color(p.text)
                .grow(1.0),
        )
}

fn field_view(i: usize, f: &Field, p: &Pal) -> El {
    let key = format!("dialog-{i}");
    let input = |e: El| {
        outlined(e, p)
            .key(key.clone())
            .label(f.label.clone())
            .color(p.text)
            .w_full()
            .padding(sc(10.0))
            .radius(sc(4.0))
            .fill(p.input)
    };
    let control = match &f.kind {
        FieldKind::Note => {
            return text(f.label.clone())
                .font(style(14.0, 400.0))
                .color(p.body)
                .w_full()
                .wrap();
        }
        FieldKind::Toggle(on) => {
            return option_row(key, "checkbox", &f.label, *on, p).on_press(move |s: &mut State| {
                if let Some(FieldKind::Toggle(on)) = s.dialog_field(i) {
                    *on = !*on;
                }
            });
        }
        FieldKind::Text(e) => input(text_input(e, body_style()))
            .on_edit(move |s: &mut State| s.dialog_edit(i))
            .on_submit(|s: &mut State, tx: &mut Tx| s.submit_dialog(tx)),
        FieldKind::Area(e) => auto_grow(
            input(text_input(e, body_style())).on_edit(move |s: &mut State| s.dialog_edit(i)),
            3,
            10,
        )
        .w_full(),
        FieldKind::Secret(e) => input(secret_input(e, body_style()))
            .on_secret_edit(move |s: &mut State| s.dialog_secret(i))
            .on_submit(|s: &mut State, tx: &mut Tx| s.submit_dialog(tx)),
        FieldKind::Choice(options, at) => col()
            .role("radiogroup")
            .label(f.label.clone())
            .focus_group()
            .w_full()
            .max_h(sc(220.0))
            .scroll(ScrollSpec::default())
            .children(options.iter().enumerate().map(|(n, (_, label))| {
                option_row(format!("{key}-{n}"), "radio", label, n == *at, p).focus_selected(n == *at).on_press(
                    move |s: &mut State| {
                        if let Some(FieldKind::Choice(_, at)) = s.dialog_field(i) {
                            *at = n;
                        }
                    },
                )
            }))
            .slim_bar(p),
        FieldKind::Segments(options, at) => row().role("radiogroup").label(f.label.clone()).focus_group().w_full().gap(sc(4.0)).children(options.iter().enumerate().map(|(n, (_, label))| {
            let on = n == *at;
            outlined(el(), p)
                .key(format!("{key}-{n}"))
                .role("radio")
                .label(label.clone())
                .checked(on)
                .focus_selected(on)
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .h(sc(36.0))
                .center()
                .radius(control_radius())
                .chosen_accent(on, p)
                .child(text(label.clone()).font(style(14.0, 600.0)).color(if on { Color::WHITE } else { p.text }))
                .on_press(move |s: &mut State| {
                    if let Some(FieldKind::Segments(_, at)) = s.dialog_field(i) {
                        *at = n;
                    }
                })
        })),
        FieldKind::Files(paths, most) => {
            let full = paths.len() >= *most;
            let listed = paths.iter().enumerate().map(|(n, path)| {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                row()
                    .w_full()
                    .gap(sc(8.0))
                    .center_y()
                    .child(text(name.clone()).font(style(14.0, 500.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                    .child(button(format!("{key}-remove-{n}"), tr("Remove"), Tone::Plain, p, move |s, _| {
                        if let Some(FieldKind::Files(paths, _)) = s.dialog_field(i)
                            && n < paths.len()
                        {
                            paths.remove(n);
                        }
                    }).label(tf!("Remove {name}", name = name)))
            });
            let pick = button(format!("{key}-pick"), tr("Choose files"), Tone::Plain, p, move |s, tx| {
                let Some(dialog) = s.overlays.dialog.as_ref().map(|d| d.id) else { return };
                let options = FileDialogOptions { title: tr("Choose files").into(), ..Default::default() };
                tx.open_files(options, move |s: &mut State, result, _| match result {
                    // Another form may have taken its place meanwhile.
                    Ok(Some(paths)) if s.overlays.dialog.as_ref().is_some_and(|d| d.id == dialog) => s.choose_files(i, paths),
                    Ok(_) => {}
                    Err(e) => s.dialog_error(tf!("File picker failed: {e}", e = e)),
                });
            });
            col().w_full().gap(sc(6.0)).children(listed).child(row().child(pick.usable(!full)))
        }
        FieldKind::Checks(options) => arrow_list(col())
            .role("group")
            .label(f.label.clone())
            .w_full()
            .max_h(sc(260.0))
            .scroll(ScrollSpec::default())
            .children(options.iter().enumerate().map(|(n, (_, label, on))| {
                option_row(format!("{key}-{n}"), "checkbox", label, *on, p).on_press(
                    move |s: &mut State| {
                        if let Some(FieldKind::Checks(options)) = s.dialog_field(i)
                            && let Some(o) = options.get_mut(n)
                        {
                            o.2 = !o.2;
                        }
                    },
                )
            }))
            .slim_bar(p),
    };
    labelled(&f.label, p, control)
}

pub(super) fn dialog_view(d: &Dialog, p: &Pal, viewport_height: f32) -> El {
    let mut body = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(sc(12.0))
        .px(sc(20.0))
        .py(sc(12.0))
        .scroll(ScrollSpec::default());
    for (i, f) in d.fields.iter().enumerate() {
        body = body.child(field_view(i, f, p));
    }
    if let Some(e) = &d.error {
        body = body.child(
            text(e.clone())
                .font(style(13.0, 500.0))
                .color(p.danger)
                .w_full()
                .wrap(),
        );
    }
    if let Some(way) = d.other_way.as_ref().filter(|way| !way.after_failure || d.error.is_some()) {
        body = body.child(row().child(button("dialog-other-way", way.label, Tone::Plain, p, |s, tx| s.take_other_way(tx)).usable(!d.busy)));
    }
    let action = if d.busy { tr("Working…") } else { &d.action };
    let card = col()
        .key("dialog-card")
        .role("group")
        .w_full()
        .max_w(sc(460.0))
        .max_h((viewport_height - sc(32.0)).max(0.0))
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .child(
            text(d.title.clone())
                .font(style(18.0, 700.0))
                .color(p.text)
                .w_full()
                .wrap()
                .px(sc(20.0))
                .pt(sc(18.0)),
        )
        .child(body.slim_bar(p))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .justify_end()
                .gap(sc(8.0))
                .padding(sc(16.0))
                .child(button("dialog-cancel", d.way_out.unwrap_or_else(|| tr("Cancel")), Tone::Plain, p, |s, tx| {
                    s.dismiss_dialog(tx)
                }))
                .child(
                    button("dialog-submit", action, d.tone, p, |s, tx| s.submit_dialog(tx))
                        .usable(!d.busy),
                ),
        )
        // A button would be read as one thing, without what is in it.
        .on_background_press(|_: &mut State| {});
    let dim = col()
        .key("dialog")
        .role(if d.tone == Tone::Danger { "alertdialog" } else { "dialog" })
        .label(d.title.clone())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.58))
        .px(sc(16.0))
        .center()
        .modal_trap()
        .child(dialog_card(card))
        .on_press(|s: &mut State, tx: &mut Tx| s.dismiss_dialog(tx));
    fading(dim)
}

pub(super) fn page_view(s: &State, page: &Page, p: &Pal, width: f32) -> El {
    let whole = layer(col())
        .key("page")
        .role("dialog")
        .label(page.title.clone())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.chat)
        .modal_trap()
        .on_press(|_: &mut State| {});
    if !page.kind.titled() {
        // The pages keep their widths; what is left over goes to both sides.
        let spare = ((width - sc(BARE_WIDTH)) / 2.0).max(0.0);
        let side = el().w(spare).h_full().fill(p.side);
        return whole.child(row().w_full().h_full().child(side).child((page.view)(s, p).w(0.0).grow(1.0).min_w(0.0)));
    }
    let alerts = alerts_view(s, p);
    whole
        .child(
            row()
                .w_full()
                .h(sc(56.0))
                .px(sc(20.0))
                .gap(sc(12.0))
                .center_y()
                .child(
                    text(page.title.clone())
                        .font(style(18.0, 700.0))
                        .color(p.text)
                        .grow(1.0)
                        .truncate(),
                )
                .child(button("page-close", tr("Close"), Tone::Plain, p, |s, _| s.close_page())),
        )
        .child(divider(p.edge))
        // The page covers the place these show otherwise.
        .children((!alerts.is_empty()).then(|| col().w_full().px(sc(20.0)).pt(sc(12.0)).gap(sc(8.0)).children(alerts)))
        .child(
            col()
                // Each page scrolls by itself.
                .key(format!("page-body-{}", s.overlays.pages.len()))
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .items_center()
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .w_full()
                        .max_w(sc(860.0))
                        .padding(sc(20.0))
                        .gap(sc(12.0))
                        .child((page.view)(s, p)),
                )
                .wide_bar(p),
        )
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failed_submit_keeps_the_form_and_a_late_answer_leaves_the_next_one_open() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let dialog = || {
            Dialog::new(
                "Rename",
                "Save",
                vec![
                    Field::text("name", "Name", " new "),
                    Field::toggle("nsfw", "Age-restricted", true),
                    Field::choice("kind", "Type", [("0", "Text"), ("2", "Voice")], "2"),
                ],
                |s, v, _| {
                    let body = json!({"name": v.text("name"), "nsfw": v.on("nsfw"), "type": v.text("kind")});
                    s.submit_call(Request::patch("/channels/1", body), |s, _, _| s.toast("Saved"));
                },
            )
        };
        s.open_dialog(dialog(), &mut tx);
        s.submit_dialog(&mut tx);
        s.submit_dialog(&mut tx);
        let (id, request) = testing::next_call(&mut rx).unwrap();
        assert_eq!(request.body, Some(json!({"name": "new", "nsfw": true, "type": "2"})));
        assert!(testing::next_call(&mut rx).is_none(), "a busy form submits once");
        s.answer_call(id, Err("Name too long".into()), &mut tx);
        assert_eq!(s.overlays.dialog.as_ref().unwrap().error.as_deref(), Some("Name too long"));

        s.submit_dialog(&mut tx);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.open_dialog(dialog(), &mut tx);
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert!(s.overlays.dialog.is_some());
        assert_eq!(s.overlays.toast.as_ref().unwrap().0, "Saved");
    }
}
