//! Line icons from Lucide (ISC licence), drawn in the button's colour.

use super::*;
use rune::{Icon, icon};

/// A 24-unit line icon.
macro_rules! line_icon {
    ($name:ident = $path:literal) => {
        pub(super) static $name: Icon = Icon {
            name: stringify!($name),
            view: 24.0,
            body: concat!(
                r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#,
                $path,
                r#""/>"#
            ),
        };
    };
}

line_icon!(REACT = "M22 11v1a10 10 0 1 1-9-10M8 14s1.5 2 4 2 4-2 4-2M9 9h.01M15 9h.01M16 5h6M19 2v6");
line_icon!(REPLY = "M9 17l-5-5 5-5M20 18v-2a4 4 0 0 0-4-4H4");
line_icon!(EDIT = "M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5zM15 5l4 4");
line_icon!(PIN = "M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z");
line_icon!(UNPIN = "M12 17v5M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89M2 2l20 20M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11");
line_icon!(COPY = "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2");
line_icon!(LINK = "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71");
line_icon!(UNREAD = "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM22 7l-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 7");
line_icon!(DELETE = "M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M10 11v6M14 11v6");
line_icon!(EMOJI = "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20M8 14s1.5 2 4 2 4-2 4-2M9 9h.01M15 9h.01");
line_icon!(STICKER = "M15.5 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V8.5zM14 3v4a2 2 0 0 0 2 2h4M8 13h.01M16 13h.01M10 16s.8 1 2 1 2-1 2-1");
line_icon!(PEOPLE = "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M9 3a4 4 0 1 0 0 8 4 4 0 0 0 0-8M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75");
line_icon!(INVITE = "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M9 3a4 4 0 1 0 0 8 4 4 0 0 0 0-8M19 8v6M22 11h-6");
line_icon!(SETTINGS = "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6");
line_icon!(LOCK = "M5 11h14a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2zM7 11V7a5 5 0 0 1 10 0v4");
line_icon!(GLOBE = "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20");
line_icon!(SEARCH = "M11 3a8 8 0 1 0 0 16 8 8 0 0 0 0-16M21 21l-4.35-4.35");
line_icon!(THREADS = "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2zM8 8h8M8 12h5");
line_icon!(MORE = "M12 12h.01M19 12h.01M5 12h.01");
line_icon!(PLUS = "M5 12h14M12 5v14");
line_icon!(PLAY = "M6 3l14 9-14 9z");
line_icon!(SIGN_OUT = "M10 3H4v18h6M9 12h12m-5-5 5 5-5 5");

line_icon!(MESSAGE = "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z");
line_icon!(CHECK = "M20 6L9 17l-5-5");
line_icon!(CLOSE = "M18 6L6 18M6 6l12 12");
line_icon!(BACK = "M15 18l-6-6 6-6");
line_icon!(INBOX = "M22 12h-6l-2 3h-4l-2-3H2M5.45 5.11L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z");
line_icon!(SORT = "M21 16l-4 4-4-4M17 20V4M3 8l4-4 4 4M7 4v16");
line_icon!(FILTER = "M3 6h18M7 12h10M10 18h4");
line_icon!(PERSON = "M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2M12 3a4 4 0 1 0 0 8 4 4 0 0 0 0-8");
line_icon!(HASH = "M4 9h16M4 15h16M10 3L8 21M16 3l-2 18");
line_icon!(AT = "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8");
line_icon!(FILE = "M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48");
line_icon!(CALENDAR = "M8 2v4M16 2v4M3 10h18M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z");
line_icon!(CHECK_ALL = "M18 6L7 17l-5-5M22 10l-7.5 7.5L13 16");

/// A square button showing only an icon, named by its tooltip.
pub(super) fn icon_button(
    key: impl Into<String>,
    label: &str,
    glyph: &'static Icon,
    on: bool,
    p: &Pal,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .size(sc(32.0), sc(32.0))
        .center()
        .radius(sc(4.0))
        .fill(if on { p.selected } else { Color::TRANSPARENT })
        .hover(p.hover)
        .child(icon(glyph, sc(20.0)).color(if on { p.link } else { p.muted }))
        .on_press(press)
}

/// A compact button with an icon before its words.
pub(super) fn tool_button(
    key: &str,
    label: &str,
    glyph: &'static Icon,
    on: bool,
    p: &Pal,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .h(sc(32.0))
        .px(sc(10.0))
        .gap(sc(6.0))
        .center_y()
        .radius(control_radius())
        .fill(if on { p.selected } else { p.composer })
        .hover(p.hover)
        .child(icon(glyph, sc(16.0)).color(p.muted))
        .child(text(label.to_owned()).font(style(13.0, 600.0)).color(p.text).max_lines(1))
        .on_press(press)
}
