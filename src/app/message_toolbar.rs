//! The toolbar floating over the message under the pointer, or the one selected with the
//! keyboard.

use super::*;
use rune::{Align, Icon, Side, icon};

/// A 24-unit line icon from Lucide (ISC licence), drawn in the button's colour.
macro_rules! line_icon {
    ($name:ident = $path:literal) => {
        static $name: Icon = Icon {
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

/// The frame of a button, named by a tooltip.
fn button(key: String, label: &'static str, p: &Pal) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(sc(28.0))
        .center()
        .radius(sc(4.0))
        .hover(p.hover)
}

fn icon_button(key: String, label: &'static str, glyph: &'static Icon, p: &Pal) -> El {
    button(key, label, p)
        .help(label)
        .w(sc(28.0))
        .child(icon(glyph, sc(18.0)).color(p.muted))
}

/// What can be done with `m`. Read-only channels keep copying and marking unread.
pub(super) fn view(s: &State, m: &Message, p: &Pal) -> Option<El> {
    if m.is_ephemeral() || s.editing.as_ref().is_some_and(|e| e.id == m.id) {
        return None;
    }
    let writable = !s.is_read_only_channel();
    let mine = s.is_mine(m);
    let armed = s.confirm_delete.as_deref() == Some(m.id.as_str());
    let selected = s.selected_message.as_deref() == Some(m.id.as_str());

    let mut bar = row()
        .gap(sc(1.0))
        .padding(sc(2.0))
        .center_y()
        .radius(sc(6.0))
        .fill(p.side)
        .border(1.0, p.edge);
    if writable {
        let id = m.id.clone();
        bar = bar.child(
            icon_button(format!("reaction-picker-{id}"), "Add reaction", &REACT, p)
                .on_press(move |s: &mut State, tx: &mut Tx| s.toggle_emoji_picker(&id, tx)),
        );
        let id = m.id.clone();
        bar = bar.child(
            icon_button(format!("reply-{id}"), "Reply", &REPLY, p)
                .on_press(move |s: &mut State, tx: &mut Tx| s.start_reply(&id, tx)),
        );
        if mine {
            let id = m.id.clone();
            bar = bar.child(
                icon_button(format!("edit-{id}"), "Edit message", &EDIT, p)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.start_edit(&id, tx)),
            );
        }
        if pin_action_available(s, m) {
            let pinned = s.is_pinned(m);
            let (label, glyph) = if pinned {
                ("Unpin message", &UNPIN)
            } else {
                ("Pin message", &PIN)
            };
            let (channel, id) = (m.channel_id.clone(), m.id.clone());
            bar = bar.child(
                icon_button(format!("pin-{id}"), label, glyph, p)
                    .on_press(move |s: &mut State| s.set_message_pin(&channel, &id, !pinned)),
            );
        }
    }
    if !m.content.is_empty() {
        let id = m.id.clone();
        bar = bar.child(
            icon_button(format!("copy-{id}"), "Copy text", &COPY, p).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.copy_message_text(&id, tx);
                },
            ),
        );
    }
    let id = m.id.clone();
    bar = bar.child(
        icon_button(format!("link-{id}"), "Copy message link", &LINK, p)
            .on_press(move |s: &mut State, tx: &mut Tx| s.copy_message_link(&id, tx)),
    );
    let id = m.id.clone();
    bar = bar.child(
        icon_button(format!("unread-{id}"), "Mark unread", &UNREAD, p)
            .on_press(move |s: &mut State| s.mark_unread_from(&id)),
    );
    if writable && mine {
        let id = m.id.clone();
        let key = format!("del-{id}");
        let delete = if armed {
            button(key, "Delete message", p)
                .help("Press again to delete")
                .px(sc(8.0))
                .fill(p.danger.alpha(0.2))
                .child(text("Sure?").font(style(12.0, 600.0)).color(p.danger))
        } else {
            button(key, "Delete message", p)
                .help("Delete message")
                .w(sc(28.0))
                .child(icon(&DELETE, sc(18.0)).color(p.danger))
        };
        bar = bar.child(
            delete
                .hover(p.danger.alpha(0.2))
                .on_press(move |s: &mut State| s.delete_message(&id)),
        );
    }

    // It floats over the message's top-right corner, out of flow so the text keeps the width,
    // and stays inside the list when the top of the message is scrolled away.
    Some(
        el().pr(sc(16.0))
            .group_opacity(if armed || selected { 1.0 } else { 0.0 }, 1.0)
            .child(bar)
            .anchored(format!("msg-{}", m.id), Side::Top, Align::End, -sc(8.0))
            .anchored_in("messages")
            .anchored_flip(false)
            .anchored_margin(0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{scene_main, view as app_view};
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// #general in a window, where Ann's messages are 14 and 15.
    fn window(setup: impl FnOnce(&mut State)) -> (rune::Runtime<State>, UnboundedReceiver<Cmd>) {
        let mut s = State::default();
        scene_main(&mut s);
        s.replying = None;
        setup(&mut s);
        let (cmds, sent) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        s.worker = Some(Handle { cmds, events });
        let mut rt = rune::Runtime::new(s, app_view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        (rt, sent)
    }

    fn settle(rt: &mut rune::Runtime<State>) {
        for _ in 0..3 {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
    }

    fn rect(rt: &rune::Runtime<State>, key: &str) -> Option<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    }

    /// Moves the pointer onto message `id`, then presses at `(x, y)` as a user would.
    fn press_from(rt: &mut rune::Runtime<State>, id: &str, x: f32, y: f32) {
        let [left, top, _, height] = rect(rt, &format!("msg-{id}")).expect("message row");
        rt.pointer_move(left + 200.0, top + height / 2.0);
        settle(rt);
        rt.pointer_move(x, y);
        settle(rt);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    /// Presses the button keyed `key` on the toolbar of message `id`.
    fn press(rt: &mut rune::Runtime<State>, id: &str, key: &str) {
        let [x, y, w, h] = rect(rt, key).unwrap_or_else(|| panic!("no button {key}"));
        press_from(rt, id, x + w / 2.0, y + h / 2.0);
    }

    #[test]
    fn the_toolbar_floats_over_the_message_corner_and_acts_on_that_message() {
        let (mut rt, mut sent) = window(|_| {});
        let row = rect(&rt, "msg-15").expect("row");
        let button = rect(&rt, "del-15").expect("delete button");
        assert!(button[1] < row[1], "straddles the top: {button:?} {row:?}");
        assert!(button[0] + button[2] <= row[0] + row[2]);

        press(&mut rt, "15", "copy-15");
        let copied = rt.take_copy_request().expect("copied");
        assert_eq!(copied.content().text(), rt.state.messages["20"][4].content);
        press(&mut rt, "15", "link-15");
        let copied = rt.take_copy_request().expect("copied");
        assert_eq!(copied.content().text(), "https://discord.com/channels/100/20/15");
        press(&mut rt, "15", "unread-15");
        assert_eq!(rt.state.read_markers["20"], "14");

        // The part of a button above its own message still belongs to that message.
        press_from(&mut rt, "15", button[0] + button[2] / 2.0, button[1] + 3.0);
        assert_eq!(rt.state.confirm_delete.as_deref(), Some("15"));
        press(&mut rt, "15", "del-15");
        assert!(std::iter::from_fn(|| sent.try_recv().ok())
            .any(|c| matches!(c, Cmd::DeleteMessage { id, .. } if id == "15")));

        press(&mut rt, "15", "edit-15");
        assert_eq!(rt.state.editing.as_ref().map(|e| e.id.as_str()), Some("15"));
    }

    #[test]
    fn a_hidden_toolbar_takes_no_press_from_the_message_above() {
        let (mut rt, _sent) = window(|_| {});
        let below = rect(&rt, "del-15").expect("delete button");
        let above = rect(&rt, "msg-14").expect("row");
        // Where 15's hidden toolbar overhangs 14, under 14's own toolbar.
        let (x, y) = (below[0] + below[2] / 2.0, above[1] + above[3] - 4.0);
        assert!(y > below[1] && y > rect(&rt, "del-14").map_or(0.0, |r| r[1] + r[3]));
        press_from(&mut rt, "14", x, y);
        assert_eq!(rt.state.confirm_delete, None);
    }

    #[test]
    fn a_message_cut_off_at_the_top_keeps_its_toolbar_in_view() {
        let (mut rt, _sent) = window(|s| {
            let template = s.messages["20"][4].clone();
            let long = (0..30)
                .map(|i| Message {
                    id: (100 + i).to_string(),
                    content: format!("{i}\n2\n3\n4\n5\n6\n7\n8"),
                    ..template.clone()
                })
                .collect();
            s.messages.insert("20".into(), long);
        });
        let list = rect(&rt, "messages").expect("list");
        // The row the top edge of the list runs through, with room left to point at.
        let id = (100..130)
            .map(|i| i.to_string())
            .find(|id| {
                rect(&rt, &format!("msg-{id}"))
                    .is_some_and(|r| r[1] < list[1] - 8.0 && r[1] + r[3] > list[1] + 60.0)
            })
            .expect("a row cut off at the top");
        rt.pointer_move(list[0] + 200.0, list[1] + 40.0);
        settle(&mut rt);
        let [x, y, w, h] = rect(&rt, &format!("copy-{id}")).expect("button");
        assert!(y >= list[1], "inside the list: {y} {list:?}");
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        settle(&mut rt);
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        settle(&mut rt);
        let copied = rt.take_copy_request().expect("copied");
        assert!(copied.content().text().starts_with(&format!("{}\n", id.parse::<u32>().unwrap() - 100)));
    }

    #[test]
    fn read_only_channels_keep_copy_link_and_unread() {
        let (rt, _sent) = window(|s| {
            for channel in s.channels.values_mut().flatten() {
                if channel.id == "20" {
                    channel.kind = 11;
                    channel.thread_metadata = Some(crate::model::ThreadMetadata {
                        archived: true,
                        ..Default::default()
                    });
                }
            }
        });
        for key in ["copy-15", "link-15", "unread-15"] {
            assert!(rect(&rt, key).is_some(), "{key}");
        }
        for key in ["reply-15", "edit-15", "del-15", "reaction-picker-15", "pin-15"] {
            assert!(rect(&rt, key).is_none(), "{key}");
        }
    }
}
