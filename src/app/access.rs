//! What keyboards and screen readers need across the window.

use super::*;
use rune::LiveRegion;

#[derive(Default)]
pub(super) struct Access {
    /// The list row the keyboard is in, by key.
    row: Option<String>,
    /// The errors last read out, so that each is said once: the notice, the dialog's, the login's.
    said: [Option<String>; 3],
    /// The channel whose call was last read out.
    rang: Option<String>,
}

impl Access {
    pub(super) fn in_row(&self, key: &str) -> bool {
        self.row.as_deref() == Some(key)
    }

    /// The keyboard came to a row, or anything left it.
    pub(super) fn note_row(&mut self, key: &str, on: bool, tx: &Tx) {
        if on && tx.focus_visible() {
            self.row = Some(key.to_owned());
        } else if !on && self.in_row(key) {
            self.row = None;
        }
    }
}

/// Sets how the window treats the keyboard, contrast and motion. Every drawing has to.
pub(super) fn prepare(s: &State, cx: &mut Cx<State>, dark: bool) {
    theme::note_contrast(cx.system_increased_contrast());
    let still = note_motion(cx.system_reduced_motion());
    cx.reduced_motion(still);
    s.content.hold_still(still);
    cx.press_on_return();
    cx.tab_into_view();
    // Inside the control, where no scrolled list cuts it off.
    cx.focus_ring(sc(2.0), -sc(2.0), pal(crate::config::get().theme, dark).text);
}

/// A row of a list the arrow keys go through. Tab stops at what is inside only while the keyboard
/// is in the row, so a long list isn't a stop for every button.
pub(super) fn list_row(s: &State, row: El, key: &str) -> El {
    let row = if s.access.in_row(key) { row } else { skip_inside(row) };
    let id = key.to_owned();
    row.on_focus_within_change(move |s: &mut State, on, tx: &mut Tx| s.access.note_row(&id, on, tx))
}

/// A name with what its badge and weight show.
pub(super) fn state_label(name: &str, unread: bool, mentions: u64, muted: bool) -> String {
    let mentions = match mentions {
        0 => None,
        1 => Some(tr("1 mention").to_owned()),
        count => Some(tf!("{count} mentions", count = count)),
    };
    let parts = [Some(name.to_owned()), unread.then(|| tr("unread").to_owned()), mentions, muted.then(|| tr("muted").to_owned())];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

impl State {
    /// Has a screen reader say errors and calls as they come up.
    pub(super) fn announce_tick(&mut self, tx: &mut Tx) {
        // Nothing an account behind says is heard, so it says it once it is shown.
        if self.is_behind() {
            return;
        }
        let errors = [
            self.overlays.notice.as_deref(),
            self.overlays.dialog.as_ref().and_then(|d| d.error.as_deref()),
            self.login.error(),
        ];
        for (said, now) in self.access.said.iter_mut().zip(errors) {
            if said.as_deref() != now {
                if let Some(error) = now {
                    tx.announce(error, LiveRegion::Assertive);
                }
                *said = now.map(str::to_owned);
            }
        }
        let ringing = self.incoming_call().filter(|c| !self.rings_silently(c));
        if ringing != self.access.rang.as_deref() {
            let ringing = ringing.map(str::to_owned);
            if let Some(channel) = &ringing {
                let name = self.channel(channel).filter(|_| !self.hides_personal()).map_or_else(|| tr("Someone").to_owned(), Channel::title);
                tx.announce(tf!("{name} is calling", name = name), LiveRegion::Assertive);
            }
            self.access.rang = ringing;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::settle;
    use super::super::view as app_view;
    use super::*;
    use crate::config::Follow;
    use rune::ElementInfo;

    type Window = rune::Runtime<State>;

    fn window(scene: fn(&mut State), width: f32, height: f32) -> Window {
        let (mut s, _rx) = rest::testing::state();
        scene(&mut s);
        let mut rt = rune::Runtime::new(s, app_view, (width, height), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt
    }

    fn event(key: Key, mods: &str) -> KeyEvent {
        let mut ev = KeyEvent { key, mods: Default::default() };
        ev.mods.shift = mods.contains('s');
        ev.mods.cmd = mods.contains('c');
        ev.mods.ctrl = ev.mods.cmd;
        ev
    }

    /// A key as the running app gets it: the window's own keys first, then the focused control.
    fn press(rt: &mut Window, key: Key, mods: &str) {
        let mut taken = false;
        rt.update(|s, tx| taken = s.on_key(&event(key.clone(), mods), tx));
        if !taken {
            rt.key(event(key, mods));
        }
        settle(rt);
    }

    fn focus(rt: &mut Window, key: &'static str) {
        rt.update(move |_, tx| tx.focus(key, true));
        settle(rt);
        assert_eq!(focused(rt).key.as_deref(), Some(key));
    }

    fn focused(rt: &Window) -> ElementInfo {
        rt.elements().into_iter().find(|e| e.focused && !e.exiting).expect("something has the keyboard")
    }

    fn inside(e: &ElementInfo, key: &str) -> bool {
        e.path.split('/').any(|part| part == key)
    }

    fn element(rt: &Window, key: &str) -> Option<ElementInfo> {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    #[test]
    fn tab_crosses_the_window_in_its_order_with_one_stop_for_each_list() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        let mut stops = Vec::new();
        for _ in 0..80 {
            rt.key(event(Key::Tab, ""));
            settle(&mut rt);
            let at = focused(&rt);
            assert!(at.focus_visible, "{}", at.path);
            if stops.first().is_some_and(|first: &ElementInfo| first.path == at.path) {
                break;
            }
            stops.push(at);
        }
        let within = |key: &str| stops.iter().filter(|e| inside(e, key)).count();
        for list in ["rail", "member-rows"] {
            assert_eq!(within(list), 1, "{list}: {:?}", stops.iter().map(|e| &e.path).collect::<Vec<_>>());
        }
        // Of the messages Tab stops at one, and at what is in that one.
        let other = stops.iter().find(|e| inside(e, "rows") && !inside(e, "msg-15"));
        assert!(other.is_none(), "{:?}", other.map(|e| &e.path));
        let order = ["guild-100", "chan-20", "settings", "search-open", "msg-15", "composer"];
        let at: Vec<usize> = order.iter().map(|key| stops.iter().position(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} isn't reached"))).collect();
        assert!(at.is_sorted(), "{order:?} {at:?}");
        let members = stops.iter().position(|e| inside(e, "member-rows")).unwrap();
        assert!(members > at[5], "members come after the message box");
    }

    #[test]
    fn arrows_go_through_the_lists_and_enter_opens() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        focus(&mut rt, "guild-100");
        press(&mut rt, Key::Down, "");
        assert_eq!(focused(&rt).key.as_deref(), Some("guild-101"));
        focus(&mut rt, "chan-20");
        press(&mut rt, Key::Down, "");
        assert_eq!(focused(&rt).key.as_deref(), Some("chan-22"));
        press(&mut rt, Key::Enter, "");
        assert_eq!(rt.state.location.channel.as_deref(), Some("22"));
    }

    #[test]
    fn a_selected_message_has_the_keyboard_and_tab_goes_into_it() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        rt.state.composing.take_reply();
        focus(&mut rt, "composer");
        press(&mut rt, Key::Tab, "s");
        assert_eq!(rt.state.timeline.selected_message.as_deref(), Some("15"));
        let row = focused(&rt);
        assert_eq!(row.key.as_deref(), Some("msg-15"));
        assert!(row.label.unwrap().contains("history and live messages"));
        press(&mut rt, Key::Up, "");
        assert_eq!(focused(&rt).key.as_deref(), Some("msg-14"));
        press(&mut rt, Key::Tab, "");
        let button = focused(&rt);
        assert!(inside(&button, "msg-14") && button.key.as_deref() != Some("msg-14"), "{}", button.path);
        assert_eq!(rt.state.timeline.selected_message.as_deref(), Some("14"));
        press(&mut rt, Key::Escape, "");
        assert_eq!(rt.state.timeline.selected_message, None);
        assert_eq!(focused(&rt).key.as_deref(), Some("composer"));
    }

    fn open_over(rt: &mut Window, what: &str) {
        let user = demo_user("9", "Bob");
        let what = what.to_owned();
        rt.update(move |s, tx| match what.as_str() {
            "switcher" => s.open_switcher(tx),
            "shortcuts" => s.palette.shortcuts_open = true,
            "profile-overlay" => s.show_profile(user),
            "inbox" => s.open_inbox(tx),
            "page" => s.open_user_settings(),
            "dialog" => s.open_dialog(dialog::Dialog::confirm("Leave", "Really?", "Leave", |s, _, _| s.close_dialog()), tx),
            what => panic!("{what}"),
        });
        settle(rt);
    }

    #[test]
    fn what_covers_the_window_keeps_the_keyboard_and_gives_it_back() {
        for over in ["switcher", "shortcuts", "profile-overlay", "inbox", "page", "dialog"] {
            let mut rt = window(scene_main, 1280.0, 800.0);
            rt.state.composing.take_reply();
            focus(&mut rt, "search-open");
            open_over(&mut rt, over);
            let first = focused(&rt).path;
            for _ in 0..40 {
                let at = focused(&rt);
                assert!(inside(&at, over), "{over}: {}", at.path);
                rt.key(event(Key::Tab, ""));
                rt.frame(1.0 / 60.0);
                if focused(&rt).path == first {
                    break;
                }
            }
            press(&mut rt, Key::Escape, "");
            assert!(element(&rt, over).is_none(), "{over} closes");
            assert_eq!(focused(&rt).key.as_deref(), Some("search-open"), "after {over}");
        }
    }

    #[test]
    fn the_picture_viewer_is_worked_from_the_keyboard() {
        let mut rt = window(media::scene_image_viewer, 1280.0, 800.0);
        for _ in 0..12 {
            press(&mut rt, Key::Tab, "");
            assert!(inside(&focused(&rt), "viewer"), "{}", focused(&rt).path);
        }
        focus(&mut rt, "viewer-close");
        press(&mut rt, Key::Enter, "");
        assert!(element(&rt, "viewer").is_none());
    }

    #[test]
    fn escape_closes_the_topmost_thing_and_nothing_else() {
        let mut rt = window(calls::scene_incoming, 1280.0, 800.0);
        rt.state.composing.take_reply();
        for over in ["profile-overlay", "page", "dialog"] {
            open_over(&mut rt, over);
        }
        rt.update(|s, _| {
            s.open_menu(rune::PointerPress { x: 300.0, y: 300.0 }, vec![menu::MenuItem::new("Copy", |_, _| {})]);
        });
        settle(&mut rt);
        let mut shown = vec!["incoming-call", "profile-overlay", "page", "dialog", "menu"];
        while let Some(top) = shown.pop() {
            assert!(element(&rt, top).is_some(), "{top} is open");
            press(&mut rt, Key::Escape, "");
            assert!(element(&rt, top).is_none(), "{top} closes");
            for under in &shown {
                assert!(element(&rt, under).is_some(), "{under} stays when {top} closes");
            }
        }
    }

    #[test]
    fn a_panel_gives_the_keyboard_back_to_its_button() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        rt.state.composing.take_reply();
        for (button, field) in [("search-open", "search-input"), ("pins-open", "pins-close")] {
            focus(&mut rt, button);
            press(&mut rt, Key::Enter, "");
            assert_eq!(focused(&rt).key.as_deref(), Some(field));
            press(&mut rt, Key::Escape, "");
            assert_eq!(focused(&rt).key.as_deref(), Some(button));
        }
    }

    #[test]
    fn a_menu_opened_by_key_hangs_from_its_button() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        focus(&mut rt, "channel-more");
        press(&mut rt, Key::Enter, "");
        let (button, list) = (element(&rt, "channel-more").unwrap().rect, element(&rt, "menu-list").expect("the menu").rect);
        assert!(list[1] >= button[1] + button[3] - 1.0 && list[1] < button[1] + button[3] + 20.0, "{button:?} {list:?}");
        press(&mut rt, Key::Escape, "");
        assert_eq!(focused(&rt).key.as_deref(), Some("channel-more"));
    }

    #[test]
    fn a_call_is_read_out_and_answered_from_the_keyboard() {
        let mut rt = window(calls::scene_incoming, 1280.0, 800.0);
        rt.update(|s, tx| _ = s.tick(1.0, tx));
        rt.update(|s, tx| _ = s.tick(2.0, tx));
        let said: Vec<String> = rt.take_announcements().into_iter().map(|a| a.0).collect();
        assert_eq!(said, ["Bob is calling"], "once");
        press(&mut rt, Key::Enter, "c");
        assert!(rt.state.incoming_call().is_none());
    }

    #[test]
    fn a_call_leaves_the_keys_to_what_is_being_written() {
        let mut rt = window(calls::scene_incoming, 1280.0, 800.0);
        rt.state.composing.take_reply();
        let both = |rt: &mut Window, when: &str| {
            press(rt, Key::Enter, "c");
            assert!(rt.state.incoming_call().is_some(), "answered {when}");
            press(rt, Key::Escape, "");
            assert!(rt.state.incoming_call().is_some(), "declined {when}");
        };
        rt.update(|s, _| *s.composing.draft_mut() = TextEdit::new("half a thought"));
        both(&mut rt, "with a draft");
        rt.update(|s, _| *s.composing.draft_mut() = TextEdit::default());
        focus(&mut rt, "search-open");
        press(&mut rt, Key::Enter, "");
        both(&mut rt, "from the search field");

        // On its card they are its own, whatever else there is.
        rt.update(|s, _| *s.composing.draft_mut() = TextEdit::new("half a thought"));
        focus(&mut rt, "call-decline");
        press(&mut rt, Key::Escape, "");
        assert!(rt.state.incoming_call().is_none());
    }

    #[test]
    fn a_call_that_rings_silently_is_not_read_out() {
        fn quiet(s: &mut State) {
            calls::scene_incoming(s);
            people::status::scene_status(s);
            s.session.me = Some(demo_user("1", "Ann"));
        }
        let mut rt = window(quiet, 1280.0, 800.0);
        assert!(rt.state.do_not_disturb() && rt.state.incoming_call().is_some());
        rt.take_announcements();
        rt.update(|s, tx| _ = s.tick(1.0, tx));
        assert!(rt.take_announcements().is_empty());
    }

    #[test]
    fn streamer_mode_reads_no_messages_out() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        crate::config::set(Config { streamer_mode: true, ..Config::default() });
        rt.take_announcements();
        let message = Message { id: "900".into(), channel_id: "20".into(), content: "My address is".into(), author: demo_user("9", "Bob"), ..Default::default() };
        rt.update(|s, tx| s.apply(Event::Message(message), tx));
        assert!(rt.take_announcements().is_empty());
    }

    #[test]
    fn a_message_is_named_with_the_spoilers_that_were_opened() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        let content = "Lunch ||secret|| and ||surprise||";
        let message = Message { id: "900".into(), channel_id: "20".into(), content: content.into(), author: demo_user("9", "Bob"), ..Default::default() };
        rt.update(|s, tx| s.apply(Event::Message(message), tx));
        settle(&mut rt);
        let name = |rt: &Window| element(rt, "msg-900").expect("the newest message").label.unwrap();
        assert!(!name(&rt).contains("secret") && !name(&rt).contains("surprise"), "{}", name(&rt));
        rt.update(move |s, _| s.uncover(reading::spoiler_key("900", content, 1)));
        settle(&mut rt);
        assert!(name(&rt).contains("secret") && !name(&rt).contains("surprise"), "{}", name(&rt));
    }

    #[test]
    fn a_menu_over_the_viewer_has_the_keys() {
        let mut rt = window(media::scene_image_viewer, 1280.0, 800.0);
        rt.update(|s, _| {
            s.open_menu(rune::PointerPress { x: 300.0, y: 300.0 }, vec![menu::MenuItem::new("Copy", |_, _| {})]);
        });
        settle(&mut rt);
        press(&mut rt, Key::Escape, "");
        assert!(element(&rt, "menu").is_none() && element(&rt, "viewer").is_some());
    }

    #[test]
    fn a_deleted_message_is_no_longer_selected_or_pointed_at() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        for id in ["15", "14"] {
            rt.update(move |s, tx| {
                s.timeline.selected_message = Some("15".into());
                s.content.pointed = Some("15".into());
                s.apply(Event::MessageDelete { channel: "20".into(), id: id.into() }, tx);
                let gone = id == "15";
                assert_eq!((s.timeline.selected_message.is_none(), s.content.pointed.is_none()), (gone, gone), "{id} deleted");
            });
        }
    }

    #[test]
    fn a_menu_whose_button_is_gone_opens_in_the_middle() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        rt.update(|s, tx| s.open_menu_from("not-there", vec![menu::MenuItem::choice("Newest", false, |_, _| {})], tx));
        settle(&mut rt);
        let [x, y, ..] = element(&rt, "menu-list").expect("the menu").rect;
        assert!(x > 300.0 && y > 100.0, "{x} {y}");
    }

    #[test]
    fn the_open_settings_section_names_the_main_part() {
        let rt = window(|s| scenes::scene_settings_at(s, SettingsPage::Accessibility), 1280.0, 800.0);
        let main = rt.elements().into_iter().find(|e| e.role == "main" && e.key.as_deref().is_some_and(|k| k.starts_with("settings-body")));
        assert_eq!(main.expect("the open section").label.as_deref(), Some("Accessibility"));
    }

    #[test]
    fn new_messages_and_errors_are_read_out_once() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        rt.take_announcements();
        let message = |id: &str, channel: &str, author: User| Message {
            id: id.into(),
            channel_id: channel.into(),
            content: "Lunch ||secret||?".into(),
            author,
            ..Default::default()
        };
        let (bob, me) = (demo_user("9", "Bob"), rt.state.session.me.clone().expect("logged in"));
        rt.update(|s, tx| {
            s.apply(Event::Message(message("900", "20", bob.clone())), tx);
            s.apply(Event::Message(message("901", "20", me.clone())), tx);
            s.window_focus(false);
            s.apply(Event::Message(message("902", "20", bob.clone())), tx);
            s.overlays.notice = Some("Send failed".into());
            s.tick(1.0, tx);
            s.tick(2.0, tx);
        });
        let said = rt.take_announcements();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said.iter().any(|(text, how)| text.starts_with("Bob: Lunch") && !text.contains("secret") && *how == LiveRegion::Polite), "{said:?}");
        assert!(said.iter().any(|(text, how)| text == "Send failed" && *how == LiveRegion::Assertive), "{said:?}");
    }

    #[test]
    fn contrast_and_motion_follow_the_system_unless_set() {
        let mut rt = window(scene_main, 1280.0, 800.0);
        let fill = |rt: &Window| element(rt, "app-root").unwrap().fill;
        let usual = fill(&rt);
        rt.set_system_increased_contrast(true);
        rt.set_system_reduced_motion(true);
        settle(&mut rt);
        assert_ne!(fill(&rt), usual);
        assert!(still() && motion(0.3) == 0.0);
        crate::config::set(Config { high_contrast: Follow::Off, reduce_motion: Follow::Off, ..Config::default() });
        rt.update(|s, _| s.now += 1.0);
        settle(&mut rt);
        assert_eq!(fill(&rt), usual);
        assert!(!still() && motion(0.3) == 0.3);
    }

    #[test]
    fn states_are_part_of_the_names() {
        assert_eq!(state_label("general", false, 0, false), "general");
        assert_eq!(state_label("general", true, 3, true), "general, unread, 3 mentions, muted");
    }

    #[test]
    fn a_zoomed_narrow_window_goes_between_channels_and_chat_by_keyboard() {
        let mut rt = window(scenes::scene_zoomed, 1100.0, 760.0);
        assert!(element(&rt, "nav-column").is_none());
        focus(&mut rt, "back-to-channels");
        press(&mut rt, Key::Enter, "");
        assert!(element(&rt, "composer").is_none());
        assert_eq!(focused(&rt).key.as_deref(), Some("chan-20"));
        press(&mut rt, Key::Enter, "");
        assert_eq!(focused(&rt).key.as_deref(), Some("composer"));
    }

    #[test]
    fn initials_stay_inside_their_circle_at_every_scale() {
        fn face(s: &State, _: &mut Cx<State>) -> El {
            el().child(avatar(s, "Ann", "1", 40.0, None, &pal(Mode::Dark, true)).key("face"))
        }
        for scale in [1.0, 3.0] {
            crate::config::set(Config { scale, ..Config::default() });
            let mut rt = rune::Runtime::new(State::default(), face, (400.0, 400.0), rune::Env::new(true, 1.0));
            settle(&mut rt);
            let all = rt.elements();
            let size = |e: Option<&ElementInfo>| e.unwrap().rect[3];
            let face = size(all.iter().find(|e| e.key.as_deref() == Some("face")));
            let text = size(all.iter().find(|e| e.text.as_deref() == Some("A")));
            assert!(text < face * 0.75, "{text} in {face} at {scale}");
        }
    }

    #[test]
    fn at_the_largest_scale_nothing_runs_out_of_the_window() {
        let login: fn(&mut State) = |s| {
            scenes::scene_zoomed(s);
            s.location.screen = Screen::Login;
        };
        let asking: fn(&mut State) = |s| {
            scenes::scene_zoomed(s);
            let fields = vec![
                dialog::Field::text("name", tr("Name"), ""),
                dialog::Field::segments("kind", tr("Type"), [("0", tr("Text")), ("2", tr("Voice"))], "0"),
                dialog::Field::toggle("private", tr("Private: hidden from everyone but roles you allow"), false),
            ];
            s.open_dialog(dialog::Dialog::new(tr("Create channel"), tr("Create"), fields, |_, _, _| {}), &mut Tx::default());
        };
        let shortcuts: fn(&mut State) = |s| {
            scenes::scene_zoomed(s);
            s.palette.shortcuts_open = true;
        };
        let all: [(&str, fn(&mut State)); 5] = [
            ("main", scenes::scene_zoomed),
            ("settings", scenes::scene_zoomed_settings),
            ("login", login),
            ("dialog", asking),
            ("shortcuts", shortcuts),
        ];
        let mut out = Vec::new();
        for (name, scene) in all {
            for (width, height) in [(360.0, 700.0), (1100.0, 760.0), (1920.0, 1080.0)] {
                let rt = window(scene, width, height);
                for e in rt.elements().into_iter().filter(|e| e.focusable && e.visible[2] > 0.0 && e.visible[3] > 0.0 && !e.inert && !e.exiting) {
                    let [x, _, w, _] = e.rect;
                    if x < -1.0 || x + w > width + 1.0 || w < 1.0 {
                        out.push(format!("{name} at {width}: {} {:?}", e.path, e.rect));
                    }
                }
            }
        }
        assert!(out.is_empty(), "{out:#?}");
    }
}
