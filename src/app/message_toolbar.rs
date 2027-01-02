//! The toolbar floating over the message under the pointer, or the one selected with the
//! keyboard.

use super::*;
use super::icons::*;
use rune::{Align, Icon, Side, icon};

/// The frame of a button, named by a tooltip.
fn button(key: String, label: &'static str, p: &Pal) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .focus_ring(sc(2.0), -sc(2.0), p.link)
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
    if m.is_ephemeral() || s.composing.editing().is_some_and(|e| e.id == m.id) {
        return None;
    }
    let writable = !s.is_read_only_channel();
    let mine = s.is_mine(m);
    let armed = s.composing.armed_delete() == Some(m.id.as_str());
    let selected = s.timeline.selected_message.as_deref() == Some(m.id.as_str());

    let mut bar = row()
        .gap(sc(1.0))
        .padding(sc(2.0))
        .center_y()
        .radius(sc(6.0))
        .fill(p.side)
        .border(1.0, p.edge);
    if s.can_react() {
        let id = m.id.clone();
        bar = bar.child(
            icon_button(format!("reaction-picker-{id}"), tr("Add reaction"), &REACT, p)
                .on_press(move |s: &mut State, tx: &mut Tx| s.toggle_emoji_picker(&id, tx)),
        );
    }
    if writable {
        let id = m.id.clone();
        bar = bar.child(
            icon_button(format!("reply-{id}"), tr("Reply"), &REPLY, p)
                .on_press(move |s: &mut State, tx: &mut Tx| s.start_reply(&id, tx)),
        );
        if mine {
            let id = m.id.clone();
            bar = bar.child(
                icon_button(format!("edit-{id}"), tr("Edit message"), &EDIT, p)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.start_edit(&id, tx)),
            );
        }
    }
    if pin_action_available(s, m) {
        let pinned = s.is_pinned(m);
        let (label, glyph) = if pinned {
            (tr("Unpin message"), &UNPIN)
        } else {
            (tr("Pin message"), &PIN)
        };
        let (channel, id) = (m.channel_id.clone(), m.id.clone());
        bar = bar.child(
            icon_button(format!("pin-{id}"), label, glyph, p)
                .on_press(move |s: &mut State| s.set_message_pin(&channel, &id, !pinned)),
        );
    }
    if !m.content.is_empty() {
        let id = m.id.clone();
        bar = bar.child(
            icon_button(format!("copy-{id}"), tr("Copy text"), &COPY, p).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.copy_message_text(&id, tx);
                },
            ),
        );
    }
    let id = m.id.clone();
    bar = bar.child(
        icon_button(format!("link-{id}"), tr("Copy message link"), &LINK, p)
            .on_press(move |s: &mut State, tx: &mut Tx| s.copy_message_link(&id, tx)),
    );
    let id = m.id.clone();
    bar = bar.child(
        icon_button(format!("unread-{id}"), tr("Mark unread"), &UNREAD, p)
            .on_press(move |s: &mut State| s.mark_unread_from(&id)),
    );
    if !s.is_closed_channel() && (mine || s.can_moderate()) {
        let id = m.id.clone();
        let key = format!("del-{id}");
        let delete = if armed {
            button(key, tr("Delete message"), p)
                .help(tr("Press again to delete"))
                .px(sc(8.0))
                .fill(p.danger.alpha(0.2))
                .child(text(tr("Sure?")).font(style(12.0, 600.0)).color(p.danger))
        } else {
            button(key, tr("Delete message"), p)
                .help(tr("Delete message"))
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
    // The row's hover_group also reveals the bar while a button has keyboard focus.
    Some(
        el().pr(sc(16.0))
            .group_opacity(if armed || selected { 1.0 } else { 0.0 }, 1.0)
            .child(bar)
            .anchored(format!("msg-{}", m.id), Side::Top, Align::End, -sc(8.0))
            .anchored_in(s.list_key())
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
        s.composing.take_reply();
        setup(&mut s);
        let (cmds, sent) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, events) = std::sync::mpsc::channel();
        s.session.worker = Some(Handle { cmds, events });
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
        assert_eq!(copied.content().text(), rt.state.timeline.messages["20"][4].content);
        press(&mut rt, "15", "link-15");
        let copied = rt.take_copy_request().expect("copied");
        assert_eq!(copied.content().text(), "https://discord.com/channels/100/20/15");
        press(&mut rt, "15", "unread-15");
        assert_eq!(rt.state.unread.read_marker("20"), Some("14"));

        // The part of a button above its own message still belongs to that message.
        press_from(&mut rt, "15", button[0] + button[2] / 2.0, button[1] + 3.0);
        assert_eq!(rt.state.composing.armed_delete(), Some("15"));
        press(&mut rt, "15", "del-15");
        assert!(std::iter::from_fn(|| sent.try_recv().ok())
            .any(|c| matches!(c, Cmd::DeleteMessage { id, .. } if id == "15")));

        press(&mut rt, "15", "edit-15");
        assert_eq!(rt.state.composing.editing().map(|e| e.id.as_str()), Some("15"));
    }

    #[test]
    fn editing_shows_attachments_and_can_take_them_off_or_delete_the_message() {
        let (mut rt, mut sent) = window(|_| {});
        let mut edits = || {
            std::iter::from_fn(|| sent.try_recv().ok())
                .filter_map(|c| match c {
                    Cmd::EditMessage { content, keep, .. } => Some((content, keep)),
                    Cmd::DeleteMessage { id, .. } => Some((format!("deleted {id}"), None)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut tx = Tx::default();
        let edit = |rt: &mut rune::Runtime<State>| {
            rt.state.start_edit("15", &mut Tx::default());
            settle(rt);
        };
        let click = |rt: &mut rune::Runtime<State>, key: &str| {
            let [x, y, w, h] = rect(rt, key).unwrap_or_else(|| panic!("no {key}"));
            rt.pointer_move(x + w / 2.0, y + h / 2.0);
            settle(rt);
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            settle(rt);
        };

        // Nothing changed: nothing sent.
        edit(&mut rt);
        assert!(rect(&rt, "edit-file-1").is_some() && rect(&rt, "edit-file-2").is_some());
        rt.state.commit_edit(&mut tx);
        assert!(edits().is_empty() && rt.state.composing.editing().is_none());

        // Text may go while files stay.
        edit(&mut rt);
        rt.state.composing.edit_box().clear();
        rt.state.commit_edit(&mut tx);
        assert_eq!(edits(), [(String::new(), None)]);

        // One file off; its picture leaves the box, the other stays.
        edit(&mut rt);
        click(&mut rt, "edit-remove-1");
        assert!(rect(&rt, "edit-file-1").is_none() && rect(&rt, "edit-file-2").is_some());
        let text = rt.state.timeline.messages["20"][4].content.clone();
        rt.state.commit_edit(&mut tx);
        assert_eq!(edits(), [(text, Some(vec!["2".to_owned()]))]);

        // Leaving nothing asks to delete, and declining keeps the edit.
        edit(&mut rt);
        click(&mut rt, "edit-remove-1");
        click(&mut rt, "edit-remove-2");
        rt.state.composing.edit_box().clear();
        rt.state.commit_edit(&mut tx);
        assert!(rt.state.overlays.dialog.is_some() && edits().is_empty());
        rt.state.dismiss_dialog(&mut tx);
        assert!(rt.state.composing.editing().is_some());
        settle(&mut rt);
        click(&mut rt, "edit-delete");
        assert!(rt.state.overlays.dialog.is_some() && edits().is_empty());
        rt.state.submit_dialog(&mut tx);
        assert_eq!(edits(), [("deleted 15".to_owned(), None)]);
        assert!(rt.state.composing.editing().is_none() && rt.state.overlays.dialog.is_none());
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
        assert_eq!(rt.state.composing.armed_delete(), None);
    }

    #[test]
    fn a_message_cut_off_at_the_top_keeps_its_toolbar_in_view() {
        let (mut rt, _sent) = window(|s| {
            let template = s.timeline.messages["20"][4].clone();
            let long = (0..30)
                .map(|i| Message {
                    id: (100 + i).to_string(),
                    content: format!("{i}\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12"),
                    attachments: Vec::new(),
                    ..template.clone()
                })
                .collect();
            s.timeline.messages.replace("20".into(), long);
        });
        let list = rect(&rt, "messages-20").expect("list");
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
            let mut channel = s.channel("20").unwrap().clone();
            channel.kind = 11;
            channel.thread_metadata = Some(crate::model::ThreadMetadata {
                archived: true,
                ..Default::default()
            });
            s.channels.upsert("100", channel);
        });
        for key in ["copy-15", "link-15", "unread-15"] {
            assert!(rect(&rt, key).is_some(), "{key}");
        }
        for key in ["reply-15", "edit-15", "del-15", "reaction-picker-15", "pin-15"] {
            assert!(rect(&rt, key).is_none(), "{key}");
        }
    }
}
