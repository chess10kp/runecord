//! The settings screen, for the account and for servers: its sections, the open one, and the way out.

use super::*;

/// How wide the list of sections is, before scale.
const LIST: f32 = 218.0;
/// Windows narrower than this, before scale, show the list and the open section in turn.
const ALONE: f32 = 760.0;

pub(in crate::app) struct Parts {
    pub title: &'static str,
    /// What the open section is called.
    pub page: &'static str,
    /// Names the open section. Each one scrolls by itself and opens at its top.
    pub section: String,
    pub search: Option<El>,
    pub list: Vec<El>,
    pub body: El,
    /// What to do about unsaved changes.
    pub bar: Option<El>,
}

impl State {
    pub(in crate::app) fn show_settings_list(&mut self) {
        if !self.keeps_draft() {
            self.settings.list_open = true;
            self.drop_family();
        }
    }
}

/// The sections at the left, the open one beside them, as wide as Discord's.
pub(in crate::app) fn frame(s: &State, parts: Parts, p: &Pal) -> El {
    let Parts { title: name, page, section, search, list, body, bar } = parts;
    // The page covers the place these show otherwise.
    let alerts = alerts_view(s, p);
    let alerts = (!alerts.is_empty()).then(|| col().w_full().gap(sc(8.0)).pt(sc(12.0)).children(alerts));
    let cross = el()
        .key("page-close")
        .role("button")
        .label(tr("Close"))
        .focusable(true)
        .size(sc(36.0), sc(36.0))
        .center()
        .radius(sc(18.0))
        .border(sc(2.0), p.muted)
        .reacts(p.hover)
        .child(text("✕").font(style(14.0, 700.0)).color(p.muted))
        .on_press(|s: &mut State| s.leave_page());
    if narrow(s) {
        let open = s.settings.list_open;
        let top = if open { title(name, p) } else { link("settings-pages", tr("‹ All settings"), p.link, |s, _| s.show_settings_list()).px(0.0) };
        let (key, shown) = if open {
            ("settings-nav".to_owned(), arrow_list(col()).no_focus_follows().w_full().px(sc(16.0)).pb(sc(40.0)).gap(sc(2.0)).children(list))
        } else {
            (format!("settings-body-{section}"), col().w_full().px(sc(16.0)).pb(sc(140.0)).child(body))
        };
        return col()
            .w_full()
            .h_full()
            .fill(if open { p.side } else { p.chat })
            .child(row().w_full().px(sc(16.0)).py(sc(12.0)).center_y().child(top).child(el().grow(1.0)).child(cross))
            .children(search.filter(|_| open).map(|e| col().w_full().px(sc(16.0)).pb(sc(12.0)).child(e)))
            .children(alerts.map(|e| e.px(sc(16.0)).pt(0.0).pb(sc(12.0))))
            .child(col().key(key).role(if open { "navigation" } else { "main" }).label(if open { name } else { page }).w_full().h(0.0).grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(shown).wide_bar(p))
            .children(bar.filter(|_| !open));
    }
    let top = if search.is_some() { 12.0 } else { 60.0 };
    let nav = col()
        .w(sc(LIST))
        .h_full()
        .fill(p.side)
        .children(search.map(|e| col().w_full().pt(sc(60.0)).pl(sc(20.0)).pr(sc(6.0)).child(e)))
        .child(
            col()
                .key("settings-nav")
                .role("navigation")
                .label(name)
                .w_full()
                .h(0.0)
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(arrow_list(col()).no_focus_follows().w_full().pt(sc(top)).pb(sc(40.0)).pl(sc(20.0)).pr(sc(6.0)).gap(sc(2.0)).children(list))
                .slim_bar(p),
        );
    let close = col()
        .items_center()
        .gap(sc(8.0))
        .pt(sc(60.0))
        .pr(sc(20.0))
        .child(cross)
        .child(text("ESC").font(style(13.0, 600.0)).color(p.muted));
    let main = row()
        .w(0.0)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .fill(p.chat)
        .child(
            col().w(sc(740.0)).shrink().min_w(0.0).h_full().children(alerts.map(|e| e.px(sc(40.0)))).child(
                col()
                    .key(format!("settings-body-{section}"))
                    .role("main")
                    .label(page)
                    .w_full()
                    .h(0.0)
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(col().w_full().pt(sc(60.0)).pb(sc(100.0)).px(sc(40.0)).child(body))
                    .wide_bar(p),
            ),
        )
        .child(close)
        .children(bar);
    row().w_full().h_full().child(nav).child(main)
}

/// Whether the list of sections takes turns with the open one instead of standing beside it.
pub(in crate::app) fn narrow(s: &State) -> bool {
    s.admin.width.get() < ALONE
}

/// How wide the open section is, inside its margins.
pub(in crate::app) fn room(s: &State) -> f32 {
    if narrow(s) {
        return s.admin.width.get() - 32.0;
    }
    (s.admin.width.get() - LIST - 56.0).min(740.0) - 80.0
}

// The list

pub(in crate::app) fn heading(words: &str, p: &Pal) -> El {
    text(words.to_uppercase()).font(style(12.0, 700.0)).color(p.muted).px(sc(10.0)).py(sc(6.0))
}

pub(in crate::app) fn line(p: &Pal) -> El {
    el().w_full().px(sc(10.0)).py(sc(8.0)).child(divider(p.selected))
}

/// One line of the list. What pressing it does and its role are the caller's.
pub(in crate::app) fn item(key: impl Into<String>, label: &str, on: bool, color: Color, p: &Pal) -> El {
    row()
        .key(key.into())
        .label(label.to_owned())
        .focusable(true)
        .w_full()
        .h(sc(32.0))
        .px(sc(10.0))
        .center_y()
        .radius(control_radius())
        .chosen(on, p)
        .child(text(label.to_owned()).font(style(16.0, 500.0)).color(color).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
}

pub(in crate::app) fn section(key: impl Into<String>, label: &str, on: bool, p: &Pal, open: impl Fn(&mut State) + 'static) -> El {
    item(key, label, on, if on { p.text } else { p.muted }, p).role("tab").a11y_selected(on).focus_selected(on).on_press(open)
}

// What the sections are made of

pub(in crate::app) fn title(t: &str, p: &Pal) -> El {
    text(t.to_owned()).font(style(20.0, 600.0)).color(p.text)
}

pub(in crate::app) fn strong(t: &str, p: &Pal) -> El {
    text(t.to_owned()).font(style(16.0, 600.0)).color(p.text)
}

pub(in crate::app) fn para(t: impl Into<String>, p: &Pal) -> El {
    text(t.into()).font(style(14.0, 400.0)).color(p.muted).w_full().wrap()
}

pub(in crate::app) fn sheet() -> El {
    col().w_full().gap(sc(20.0))
}

pub(in crate::app) fn rule(p: &Pal) -> El {
    el().w_full().py(sc(8.0)).child(divider(p.selected))
}

pub(in crate::app) fn card(p: &Pal) -> El {
    col().w_full().radius(sc(8.0)).fill(p.side).border(1.0, p.edge)
}

pub(in crate::app) fn link(key: impl Into<String>, label: &str, color: Color, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .h(sc(36.0))
        .px(sc(12.0))
        .center()
        // It has no surface of its own and stands on light and dark alike, so its words answer.
        .hover_group()
        .press_scale(0.97)
        .child(text(label.to_owned()).font(style(14.0, 500.0)).color(color).group_opacity(1.0, 0.8))
        .on_press(on)
}

/// Its colours are Discord's in every theme: some themes' green is too pale for the white knob.
pub(in crate::app) fn switch(key: impl Into<String>, label: &str, on: bool, p: &Pal, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let knob = el()
        .size(sc(18.0), sc(18.0))
        .center()
        .radius(sc(9.0))
        .fill(Color::WHITE)
        .child(text(if on { "✓" } else { "✕" }).font(style(10.0, 800.0)).color(if on { c("#23a55a") } else { c("#80848e") }));
    // Its greys and green don't always stand out from a surface in high contrast.
    let track = outlined(row(), p)
        .key(key.into())
        .role("switch")
        .label(label.to_owned())
        .checked(on)
        .focusable(true)
        .size(sc(40.0), sc(24.0))
        .px(sc(3.0))
        .center_y()
        .radius(sc(12.0))
        .fill(if on { c("#23a55a") } else { c("#80848e") })
        .reacts_deep(if on { c("#1f9350") } else { c("#72767f") })
        .on_press(press);
    if on { track.justify_end().child(knob) } else { track.child(knob) }
}
