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

line_icon!(SHOP = "M6 2L3 6v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V6l-3-4zM3 6h18M16 10a4 4 0 0 1-8 0");
line_icon!(QUEST = "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20M12 6a6 6 0 1 0 0 12 6 6 0 0 0 0-12M12 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4");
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

line_icon!(MIC = "M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3zM19 10v2a7 7 0 0 1-14 0v-2M12 19v3");
line_icon!(MIC_OFF = "M2 2l20 20M18.89 13.23A7.12 7.12 0 0 0 19 12v-2M5 10v2a7 7 0 0 0 12 5M15 9.34V5a3 3 0 0 0-5.68-1.33M9 9v3a3 3 0 0 0 5.12 2.12M12 19v3");
line_icon!(HEADPHONES = "M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3");
line_icon!(HEADPHONES_OFF = "M21 14h-1.343M9.128 3.47A9 9 0 0 1 21 12v3.343M2 2l20 20M20.414 20.414A2 2 0 0 1 19 21h-1a2 2 0 0 1-2-2v-3M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 2.636-6.364");
line_icon!(CAMERA = "M16 13l5.223 3.482a.5.5 0 0 0 .777-.416V7.87a.5.5 0 0 0-.752-.432L16 10.5M4 6h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2z");
line_icon!(CAMERA_OFF = "M10.66 6H14a2 2 0 0 1 2 2v2.5l5.248-3.062A.5.5 0 0 1 22 7.87v8.196M16 16a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h2M2 2l20 20");
line_icon!(SCREEN = "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM8 21h8M12 17v4");
line_icon!(EFFECTS = "M12 3l2.1 5.9L20 11l-5.9 2.1L12 19l-2.1-5.9L4 11l5.9-2.1zM20 2v4M18 4h4M5 18v4M3 20h4");
line_icon!(SHARE = "M13 3H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-3M8 21h8M12 17v4M17 8l5-5M17 3h5v5");
line_icon!(SHARE_OFF = "M13 3H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-3M8 21h8M12 17v4M22 3l-5 5M17 3l5 5");
line_icon!(PHONE = "M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7A2 2 0 0 1 22 16.92z");
line_icon!(HANG_UP = "M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7 2 2 0 0 1 1.72 2v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.42 19.42 0 0 1-3.33-2.67m-2.67-3.34a19.79 19.79 0 0 1-3.07-8.63A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91M22 2L2 22");
line_icon!(MORE_ROOM = "M8 3H5a2 2 0 0 0-2 2v3M21 8V5a2 2 0 0 0-2-2h-3M3 16v3a2 2 0 0 0 2 2h3M16 21h3a2 2 0 0 0 2-2v-3");
line_icon!(LESS = "M8 3v3a2 2 0 0 1-2 2H3M21 8h-3a2 2 0 0 1-2-2V3M3 16h3a2 2 0 0 1 2 2v3M16 21v-3a2 2 0 0 1 2-2h3");
line_icon!(EXPAND = "M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7");
line_icon!(SPEAKER = "M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298zM16 9a5 5 0 0 1 0 6M19.364 18.364a9 9 0 0 0 0-12.728");
line_icon!(STAGE = "M16.85 18.58a9 9 0 1 0-9.7 0M8 14a5 5 0 1 1 8 0M12 10a1 1 0 1 0 0 2 1 1 0 0 0 0-2M13 17a1 1 0 1 0-2 0l.5 4.5a.5.5 0 1 0 1 0z");
line_icon!(HAND = "M18 11V6a2 2 0 0 0-4 0M14 10V4a2 2 0 0 0-4 0v2M10 10.5V6a2 2 0 0 0-4 0v8M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15");
line_icon!(HAND_DOWN = "M12 17V3M6 11l6 6 6-6M19 21H5");
line_icon!(SOUNDBOARD = "M9 18V5l12-2v13M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM21 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z");
line_icon!(SIGNAL = "M2 20h.01M7 20v-4M12 20v-8M17 20V8M22 4v16");

/// Says that a button is pressed in. One that isn't may not be a switch at all.
pub(super) fn pressed(button: El, on: bool) -> El {
    if on { button.checked(true) } else { button }
}

/// A square button showing only an icon, named by its tooltip.
pub(super) fn icon_button(
    key: impl Into<String>,
    label: &str,
    glyph: &'static Icon,
    on: bool,
    p: &Pal,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    pressed(el().key(key.into()).role("button"), on)
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .size(sc(32.0), sc(32.0))
        .center()
        .radius(control_radius())
        .fill(if on { p.selected } else { Color::TRANSPARENT })
        // The message box and some themes' rail are as light as `hover`.
        .reacts(p.selected)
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
    pressed(outlined(row(), p).key(key.to_owned()).role("button"), on)
        .label(label.to_owned())
        .focusable(true)
        .h(sc(32.0))
        .px(sc(10.0))
        .gap(sc(6.0))
        .center_y()
        .radius(control_radius())
        .fill(if on { p.selected } else { p.composer })
        .reacts(p.selected)
        .child(icon(glyph, sc(16.0)).color(p.muted))
        .child(text(label.to_owned()).font(style(13.0, 600.0)).color(p.text).max_lines(1))
        .on_press(press)
}

/// How a round call button looks.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Round {
    Plain,
    /// Something of ours goes out: the camera or the screen.
    On,
    /// Muted or deafened.
    Held,
    Leave,
    Accept,
}

/// A round button of a call, named by its tooltip.
pub(super) fn round_button(
    key: impl Into<String>,
    label: &str,
    glyph: &'static Icon,
    look: Round,
    p: &Pal,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let (fill, hover, color) = match look {
        Round::Plain => (p.hover, p.selected, p.text),
        Round::On => (p.text, p.body, p.rail),
        Round::Held => (p.wash(p.danger, 0.2), p.wash_hover(p.danger, 0.35), p.danger),
        Round::Leave => (c("#da373c"), c("#a12d2f"), Color::WHITE),
        Round::Accept => (c("#248046"), c("#1a6334"), Color::WHITE),
    };
    ring_outside(outlined(el(), p), p)
        .key(key.into())
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .size(sc(44.0), sc(44.0))
        .center()
        .radius(sc(22.0))
        .fill(fill)
        .hover(hover)
        .press(match look {
            Round::Leave | Round::Accept => hover.brightness(0.8),
            // Its colours are turned around, so a step further is towards its icon.
            Round::On => hover.mix(color, 0.2),
            Round::Plain | Round::Held => held(hover),
        })
        .child(icon(glyph, sc(22.0)).color(color))
        .on_press(press)
}
