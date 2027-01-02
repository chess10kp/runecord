use super::*;

fn msg(channel: &str, author: &str) -> Message {
    Message {
        id: "1".into(),
        channel_id: channel.into(),
        content: "x".into(),
        author: demo_user(author, "X"),
        timestamp: "2026-12-20T05:59:03.000000+00:00".into(),
        attachments: vec![],
        mentions: vec![],
        ..Default::default()
    }
}

#[test]
fn gif_preflight_accepts_small_animations_and_caps_frames() {
    assert_eq!(gif_frame_count(&demo_gif(2)), Some(2));
    assert_eq!(
        gif_frame_count(&demo_gif(MAX_ANIMATED_GIF_FRAMES + 1)),
        Some(MAX_ANIMATED_GIF_FRAMES + 1)
    );
    assert_eq!(gif_frame_count(b"GIF89a"), None);
    assert!(!is_gif_media_url(
        "https://cdn.discordapp.com/a.png?format=png"
    ));
    assert!(is_gif_media_url(
        "https://cdn.discordapp.com/a.webp?format=gif"
    ));
}

#[test]
fn voice_state_reducer_tracks_self_leave_and_clears_sessions_on_disconnect() {
    let mut s = State {
        session: SessionState { me: Some(demo_user("1", "Ann")), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.apply(
        Event::VoiceState {
            guild: Some("100".into()),
            channel: Some("12".into()),
            user: "1".into(),
            session: "self-session".into(),
            self_mute: true,
            self_deaf: false,
            self_stream: true,
            local: true,
        },
        &mut tx,
    );
    s.apply(
        Event::VoiceState {
            guild: Some("100".into()),
            channel: Some("12".into()),
            user: "9".into(),
            session: "remote-session".into(),
            self_mute: true,
            self_deaf: false,
            self_stream: false,
            local: false,
        },
        &mut tx,
    );
    assert_eq!(s.voice_call.channel(), Some("12"));
    assert_eq!(s.voice_call.guild(), Some("100"));
    assert!(s.voice_call.muted());
    assert!(s.voice_call.sharing());
    assert_eq!(
        s.voice_call.participant("9"),
        Some(&voice_call::Participant { channel: "12".into(), session: "remote-session".into(), muted: true, deafened: false })
    );
    s.apply(
        Event::VoiceState {
            guild: Some("100".into()),
            channel: None,
            user: "9".into(),
            session: "remote-session".into(),
            self_mute: false,
            self_deaf: false,
            self_stream: false,
            local: false,
        },
        &mut tx,
    );
    assert!(!s.voice_call.in_voice("9"));
    s.apply(
        Event::VoiceState {
            guild: Some("100".into()),
            channel: None,
            user: "1".into(),
            session: "self-session".into(),
            self_mute: false,
            self_deaf: false,
            self_stream: false,
            local: true,
        },
        &mut tx,
    );
    assert_eq!(s.voice_call.channel(), None);
    assert!(!s.voice_call.muted());
    assert!(!s.voice_call.deafened());
    assert!(!s.voice_call.sharing());
    s.apply(
        Event::VoiceState {
            guild: Some("100".into()),
            channel: Some("12".into()),
            user: "8".into(),
            session: "late-session".into(),
            self_mute: false,
            self_deaf: false,
            self_stream: false,
            local: false,
        },
        &mut tx,
    );
    s.end_call();
    assert!(!s.voice_call.in_voice("1") && !s.voice_call.in_voice("8"));
    assert_eq!(s.voice_call.guild(), None);
}

#[test]
fn voice_on_another_device_does_not_look_connected_here() {
    let mut s = State {
        session: SessionState { me: Some(demo_user("1", "Ann")), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.apply(
        Event::VoiceState {
            guild: Some("100".into()),
            channel: Some("12".into()),
            user: "1".into(),
            session: "phone".into(),
            self_mute: false,
            self_deaf: false,
            self_stream: false,
            local: false,
        },
        &mut tx,
    );
    // The mute button would otherwise pull the call onto this client.
    assert_eq!(s.voice_call.channel(), None);
    assert!(s.voice_call.in_voice("1"));
}
#[test]
fn a_participant_going_live_is_offered_until_they_stop() {
    let mut s = State::default();
    let mut tx = Tx::default();
    let state = |self_stream| Event::VoiceState {
        guild: Some("1".into()),
        channel: Some("voice".into()),
        user: "3".into(),
        session: "friend".into(),
        self_mute: false,
        self_deaf: false,
        self_stream,
        local: false,
    };
    s.apply(state(true), &mut tx);
    assert!(s.voice_call.is_live("3"));
    s.apply(state(false), &mut tx);
    assert!(!s.voice_call.is_live("3"));
}

#[test]
fn watch_failure_clears_the_selection() {
    let mut s = State::default();
    s.voice_call.watch(Some("guild:1:voice:owner".into()));
    let mut tx = Tx::default();
    s.apply(Event::StreamWatchEnded {
        stream_key: "guild:1:voice:owner".into(),
        error: Some("connection refused".into()),
    }, &mut tx);
    assert_eq!(s.voice_call.watching(), None);
    assert_eq!(s.overlays.notice.as_deref(), Some("Screen-share watch failed: connection refused"));
}

#[test]
fn gif_image_event_keeps_a_first_frame_fallback_and_animation_control() {
    let url = "https://media.discordapp.net/attachments/1/2/loop.gif?format=gif";
    let mut s = State {
        assets: AssetsState { cache: Some(ImageCache::new(Arc::new(|| {}))), ..Default::default() },
        ..State::default()
    };
    s.apply(
        Event::Image {
            url: url.into(),
            bytes: Some(demo_gif(2).into()),
        },
        &mut Tx::default(),
    );
    assert!(s.assets.images.get(url).is_some());
    assert!(s.assets.images.has_fallback(url));
    assert!(s.assets.images.has_control(url));
    let image = s.assets.images.get(url).unwrap();
    assert_eq!(image.wait(), Ok([1, 1]));
    assert!(image.is_animated());
    assert_eq!(image.frame_count(), 2);
    let fallback = s.assets.images.fallback(url).unwrap();
    assert_eq!(fallback.wait(), Ok([1, 1]));
    assert!(!fallback.is_animated());
    assert!(s.assets.images.pixels(url).is_some());
}

#[test]
fn gif_headless_scene_uses_only_synthetic_media() {
    let mut s = State::default();
    scene_gif(&mut s);
    let list = &s.timeline.messages["20"];
    assert!(list[4].attachments.iter().any(|a| a.is_animated_gif()));
    assert!(list[2].embeds[0].image_preview_url().is_some());
    assert_eq!(s.assets.images.len(), 4); // screenshot, avatar, emoji, and synthetic GIF
    assert_eq!(s.assets.images.animations(), 1);
}

#[test]
fn non_own_message_can_show_pin_action_without_own_message_actions() {
    let mut s = State::default();
    scene_main(&mut s);
    let other = s.timeline.messages["20"].iter().find(|m| m.id == "11").unwrap();
    assert!(!s.is_mine(other));
    assert!(pin_action_available(&s, other));
    let mut stale = other.clone();
    stale.channel_id = "21".into();
    assert!(!pin_action_available(&s, &stale));
}

#[test]
fn successful_unpin_removes_list_item_but_error_preserves_it() {
    let mut s = State {
        location: LocationState {
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            ..Default::default()
        },
        ..State::default()
    };
    let request = s.pins.start_load();
    s.pins.accept(
        "20",
        request,
        vec![Message {
            id: "12".into(),
            channel_id: "20".into(),
            ..Default::default()
        }],
    );
    let mut tx = Tx::default();
    s.apply(
        Event::Error("Unpin failed: Missing permissions".into()),
        &mut tx,
    );
    assert_eq!(s.pins.list().len(), 1);
    assert!(s.pins.is_pinned("20", "12"));

    s.apply(
        Event::PinUpdated {
            channel: "20".into(),
            message: "12".into(),
            pinned: false,
        },
        &mut tx,
    );
    assert!(s.pins.list().is_empty());
    assert!(!s.pins.is_pinned("20", "12"));
    assert_eq!(s.overlays.notice.as_deref(), Some("Message unpinned"));
}

#[test]
fn pin_status_from_history_updates_and_refreshes_the_open_pin_list() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState {
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            ..Default::default()
        },
        ..State::default()
    };
    let mut tx = Tx::default();
    let pinned: Message = serde_json::from_value(serde_json::json!({
        "id": "12",
        "channel_id": "20",
        "author": {"id": "2", "username": "bob"},
        "pinned": true
    }))
    .unwrap();
    s.apply(Event::Message(pinned), &mut tx);
    assert!(s.pins.is_pinned("20", "12"));
    assert_eq!(s.timeline.messages["20"][0].pinned, Some(true));

    s.apply(
        Event::MessageUpdate {
            channel: "20".into(),
            id: "12".into(),
            content: None,
            edited: None,
            pinned: Some(false),
            embeds: None,
            flags: None,
            attachments: None,
        },
        &mut tx,
    );
    assert!(!s.pins.is_pinned("20", "12"));
    assert_eq!(s.timeline.messages["20"][0].pinned, Some(false));

    s.apply(
        Event::PinUpdated {
            channel: "20".into(),
            message: "12".into(),
            pinned: true,
        },
        &mut tx,
    );
    assert!(s.pins.loading());
    assert!(matches!(rx.try_recv(), Ok(Cmd::Pins { channel, request }) if channel == "20" && request == 1));
    assert!(s.pins.is_pinned("20", "12"));

    s.apply(Event::PinsChanged("20".into()), &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Pins { channel, request }) if channel == "20" && request == 2));
}

#[test]
fn background_pin_refresh_reconciles_cached_flags_and_discards_stale_pages() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut message = msg("20", "2");
    message.id = "12".into();
    message.pinned = Some(false);
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        timeline: TimelineState {
            messages: [("20", vec![message])].into_iter().collect(),
            ..Default::default()
        },
        ..State::default()
    };
    let first = s.pins.start_refresh();
    let mut tx = Tx::default();
    s.apply(
        Event::Pins {
            channel: "20".into(),
            request: first,
            messages: vec![Message {
                id: "12".into(),
                channel_id: "20".into(),
                ..Default::default()
            }],
        },
        &mut tx,
    );
    assert_eq!(s.timeline.messages["20"][0].pinned, Some(true));
    assert!(s.pins.is_pinned("20", "12"));

    s.apply(
        Event::PinUpdated {
            channel: "20".into(),
            message: "12".into(),
            pinned: true,
        },
        &mut tx,
    );
    assert!(matches!(rx.try_recv(), Ok(Cmd::Pins { channel, request }) if channel == "20" && request == first + 1));
    s.apply(
        Event::Pins {
            channel: "20".into(),
            request: first,
            messages: Vec::new(),
        },
        &mut tx,
    );
    assert_eq!(s.timeline.messages["20"][0].pinned, Some(true));
    assert!(s.pins.is_pinned("20", "12"));

    s.apply(
        Event::Pins {
            channel: "20".into(),
            request: first + 1,
            messages: Vec::new(),
        },
        &mut tx,
    );
    assert_eq!(s.timeline.messages["20"][0].pinned, Some(false));
    assert!(!s.pins.is_pinned("20", "12"));
}

#[test]
fn closing_pin_panel_keeps_current_channel_refresh() {
    let mut s = State {
        location: LocationState {
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            ..Default::default()
        },
        ..State::default()
    };
    let request = s.pins.start_load();
    s.close_panel();
    assert_eq!(s.pins.request(), request);
    s.apply(
        Event::Pins {
            channel: "20".into(),
            request,
            messages: vec![Message {
                id: "12".into(),
                channel_id: "20".into(),
                ..Default::default()
            }],
        },
        &mut Tx::default(),
    );
    assert!(s.pins.is_pinned("20", "12"));
}

#[test]
fn thread_headless_scenes_cover_archives_and_post_creation() {
    let mut archived = State::default();
    threads::archive::scene_archived_threads(&mut archived);
    assert_eq!(archived.location.panel, Some(ChannelPanel::ArchivedThreads));
    assert!(archived.thread_tools.archive("30").is_some());
    assert_eq!(
        archived.thread_tools.archived("30")[0].title(),
        "How should I cache textures?"
    );
    assert!(
        archived.thread_tools.archived("30")[0]
            .thread_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.archived)
    );

    let mut create = State::default();
    scene_forum_create(&mut create);
    assert!(create.thread_tools.writing_post());
    assert!(create.current_channel().is_some_and(Channel::is_forum));
    assert!(!create.thread_tools.post_title().text.is_empty() && !create.thread_tools.post_body().text.is_empty());
}

#[test]
fn responsive_layout_compacts_navigation_before_chat_collapses() {
    let cfg = Config::default();
    assert_eq!(
        responsive_layout(1040.0, &cfg),
        ResponsiveLayout {
            rail_width: 72.0,
            sidebar_width: 240.0,
            members_available: true,
            members_visible: true,
        }
    );
    assert_eq!(
        responsive_layout(800.0, &cfg),
        ResponsiveLayout {
            rail_width: 72.0,
            sidebar_width: 200.0,
            members_available: false,
            members_visible: false,
        }
    );
    assert_eq!(
        responsive_layout(640.0, &cfg),
        ResponsiveLayout {
            rail_width: 64.0,
            sidebar_width: 160.0,
            members_available: false,
            members_visible: false,
        }
    );
    let no_members = Config {
        show_members: false,
        ..cfg
    };
    let wide_without_members = responsive_layout(1040.0, &no_members);
    assert!(wide_without_members.members_available && !wide_without_members.members_visible);
}

/// Pages make everything outside them inert.
#[test]
fn menus_and_calls_over_a_page_take_clicks() {
    let mut s = State::default();
    calls::scene_incoming(&mut s);
    s.open_page("Page", |_, _| el());
    s.open_menu(rune::PointerPress { x: 40.0, y: 300.0 }, vec![menu::MenuItem::new("Run", |s, _| s.toast("ran"))]);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.click("menu-0");
    settle(&mut rt);
    assert_eq!(rt.state.overlays.toast.as_ref().map(|t| t.0.as_str()), Some("ran"));
    assert!(rt.state.overlays.menu.is_none());
    rt.click("call-decline");
    settle(&mut rt);
    assert!(rt.elements().iter().all(|e| e.key.as_deref() != Some("incoming-call")));
}

#[test]
fn a_narrow_window_keeps_everything_inside() {
    const WIDTH: f32 = 500.0;
    let open = |scene: fn(&mut State)| {
        let mut s = State::default();
        scene(&mut s);
        let mut rt = rune::Runtime::new(s, view, (WIDTH, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt
    };
    let inside = |rt: &rune::Runtime<State>, keys: &[&str]| {
        for key in keys {
            let [x, _, w, _] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(*key)).unwrap_or_else(|| panic!("no {key}")).rect;
            assert!(w > 0.0 && x >= 0.0 && x + w <= WIDTH, "{key}: {x} + {w}");
        }
    };
    let mut rt = open(scene_main);
    inside(&rt, &["back-to-channels", "search-open", "pins-open", "archived-open", "channel-more", "composer"]);
    rt.click("back-to-channels");
    settle(&mut rt);
    inside(&rt, &["chan-20", "settings"]);
    let rect = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect;
    let (rail, tile) = (rect("rail"), rect("guild-@dms"));
    assert!(tile[0] + tile[2] <= rail[0] + rail[2], "{tile:?} in {rail:?}");
    inside(&open(scene_settings), &["page-close", "settings-pages", "theme-preview-auto", "accent-0"]);
    inside(&open(scene_switcher), &["switcher-input", "sw-0"]);
    let mut rt = open(people::listen::scene_bar);
    rt.click("back-to-channels");
    settle(&mut rt);
    inside(&rt, &["listening-bar", "listening-stop"]);

    // The server settings show their pages and the open one in turn.
    let mut rt = open(admin::settings::scene_roles);
    inside(&rt, &["page-close", "role-new"]);
    rt.click("settings-pages");
    settle(&mut rt);
    inside(&rt, &["server-tab-Members", "page-close"]);
    rt.click("server-tab-Members");
    settle(&mut rt);
    inside(&rt, &["settings-pages", "settings-find"]);
}

/// Runs enough frames for queued input and follow-up layout to apply.
pub(super) fn settle(rt: &mut rune::Runtime<State>) {
    for _ in 0..3 {
        rt.settle_all();
        rt.frame(1.0 / 60.0);
    }
}

fn shows(rt: &rune::Runtime<State>, key: &str) -> bool {
    rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn press(rt: &mut rune::Runtime<State>, key: Key) {
    rt.update(|s, tx| {
        s.on_key(&KeyEvent { key, mods: Default::default() }, tx);
    });
    settle(rt);
}

#[test]
fn settings_fit_a_narrow_window() {
    const WIDTH: f32 = 360.0;
    let wanted = |name: &str| {
        // The themes scene changes the configuration other tests read.
        (name.starts_with("settings") && name != "settings-themes") || name.starts_with("server-") || ["account", "voice-settings", "onboarding", "automod", "audit-log"].contains(&name)
    };
    for (name, scene) in SCENES.iter().filter(|s| wanted(s.0)) {
        let mut s = State { assets: AssetsState { cache: Some(ImageCache::new(Arc::new(|| {}))), ..Default::default() }, ..State::default() };
        scene(&mut s);
        // Some of the server scenes are of the main window or a dialog.
        if s.overlays.pages.last().is_none_or(|page| page.kind.titled()) {
            continue;
        }
        let mut rt = rune::Runtime::new(s, view, (WIDTH, 700.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        let page: Vec<_> = rt.elements().into_iter().filter(|e| (e.path.contains("settings-body-") || e.path.contains("settings-nav") || e.path.contains("unsaved-bar")) && e.rect[2] > 0.0).collect();
        assert!(!page.is_empty(), "{name}");
        for e in page {
            let [x, _, w, _] = e.rect;
            assert!(x >= -0.5 && x + w <= WIDTH + 0.5, "{name}: {} {:?} at {:?}", e.path, e.text, e.rect);
        }
        assert!(shows(&rt, "page-close"), "{name}");
    }
}

#[test]
fn settings_open_their_list_first_in_a_narrow_window() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (360.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.update(|s, _| s.open_user_settings());
    settle(&mut rt);
    assert!(shows(&rt, "settings-search") && shows(&rt, "settings-nav") && !shows(&rt, "settings-pages"));
    rt.click("settings-page-privacy");
    settle(&mut rt);
    assert_eq!(rt.state.settings_page(), Some(SettingsPage::Privacy));
    assert!(shows(&rt, "rich-presence") && !shows(&rt, "settings-nav"));
    rt.click("settings-pages");
    settle(&mut rt);
    assert!(shows(&rt, "settings-page-account") && !shows(&rt, "rich-presence"));
    // Asked for by name, a section opens at once.
    rt.update(|s, _| s.open_settings_page(SettingsPage::Voice));
    settle(&mut rt);
    assert!(shows(&rt, "mic-test") && shows(&rt, "settings-pages"));
}

#[test]
fn settings_sections_open_at_their_top_and_closing_returns_to_the_channel() {
    let mut s = State::default();
    scene_settings(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let (guild, channel) = (rt.state.location.guild.clone(), rt.state.location.channel.clone());
    let top = rect_of(&rt, "theme-preview-auto");
    rt.update(|_, tx| tx.scroll_to_y("settings-body-Appearance", 200.0));
    settle(&mut rt);
    assert!(rect_of(&rt, "theme-preview-auto")[1] < top[1] - 100.0);
    rt.click("settings-page-accessibility");
    settle(&mut rt);
    assert!(rt.state.settings_page() == Some(SettingsPage::Accessibility) && !shows(&rt, "theme-preview-auto"));
    rt.click("settings-page-appearance");
    settle(&mut rt);
    assert_eq!(rect_of(&rt, "theme-preview-auto"), top);

    rt.update(|s, tx| s.open_dialog(dialog::Dialog::confirm("Sure?", "", "Yes", |_, _, _| {}), tx));
    settle(&mut rt);
    press(&mut rt, Key::Escape);
    assert!(rt.state.overlays.dialog.is_none() && rt.state.settings_page() == Some(SettingsPage::Appearance));
    press(&mut rt, Key::Escape);
    assert!(rt.state.settings_page().is_none());
    assert_eq!((&rt.state.location.guild, &rt.state.location.channel), (&guild, &channel));
    assert!(shows(&rt, "composer"));
}

#[test]
fn searching_the_settings_finds_sections_by_what_is_in_them() {
    let mut s = State::default();
    scene_settings(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let sections = |rt: &rune::Runtime<State>| -> Vec<String> {
        let all = rt.elements().into_iter().filter_map(|e| e.key);
        all.filter(|k| k.starts_with("settings-page-")).collect()
    };
    assert_eq!(sections(&rt).len(), 18);
    assert!(shows(&rt, "settings-logout"));
    rt.update(|s, _| s.settings.find = TextEdit::new(" Noise "));
    settle(&mut rt);
    assert_eq!(sections(&rt), ["settings-page-voice"]);
    rt.click("settings-page-voice");
    settle(&mut rt);
    assert!(shows(&rt, "noise-suppression"));
    rt.update(|s, _| s.settings.find = TextEdit::new("zzz"));
    settle(&mut rt);
    assert!(sections(&rt).is_empty() && shows(&rt, "noise-suppression"), "the open section stays");
}

#[test]
fn logging_out_from_the_settings_asks_first() {
    let mut s = State::default();
    scene_settings(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 900.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.click("settings-logout");
    settle(&mut rt);
    assert!(rt.state.session.me.is_some());
    rt.click("dialog-submit");
    assert!(rt.state.session.me.is_none() && rt.state.location.screen == Screen::Login && rt.state.overlays.pages.is_empty());
}

#[test]
fn a_message_in_the_open_channel_is_unread_behind_the_settings() {
    let mut s = State::default();
    scene_main(&mut s);
    assert!(!s.mark_unread(&msg("20", "9")));
    s.open_settings_page(SettingsPage::Account);
    assert!(s.mark_unread(&msg("20", "9")));
}

fn rect_of(rt: &rune::Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element keyed {key}"))
        .rect
}

/// A scene whose commands are taken, as those of a logged-in account.
fn call_window(scene: fn(&mut State), size: (f32, f32)) -> (rune::Runtime<State>, tokio::sync::mpsc::UnboundedReceiver<Cmd>) {
    let (mut s, rx) = rest::testing::state();
    scene(&mut s);
    let mut rt = rune::Runtime::new(s, view, size, rune::Env::new(true, 1.0));
    settle(&mut rt);
    (rt, rx)
}

fn label_of(rt: &rune::Runtime<State>, key: &str) -> String {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.label).unwrap_or_else(|| panic!("no label on {key}"))
}

#[test]
fn calls_fit_every_window_and_nothing_in_them_overlaps() {
    let scenes: [(&str, fn(&mut State)); 9] = [
        ("video", video::scene_call),
        ("alone", video::scene_alone),
        ("crowd", video::scene_crowd),
        ("deafened", video::scene_deafened),
        ("focus", video::scene_focus),
        ("full", video::scene_full),
        ("reconnecting", video::scene_reconnecting),
        ("stage", video::scene_stage_call),
        ("invited", video::scene_stage_invited),
    ];
    for (name, scene) in scenes {
        for (width, height) in [(360.0, 700.0), (560.0, 700.0), (1280.0, 800.0)] {
            let (rt, _rx) = call_window(scene, (width, height));
            let at = format!("{name} at {width}x{height}");
            let full = name == "full";
            for key in if full { &["call-controls", "call-full", "call-leave"][..] } else { &["call-chat", "call-full-open", "call-stage", "call-controls", "call-deafen", "call-leave"] } {
                let [x, y, w, h] = rect_of(&rt, key);
                assert!(w > 0.0 && h > 0.0 && x >= 0.0 && y >= 0.0 && x + w <= width + 0.5 && y + h <= height + 0.5, "{key} in {at}: {:?}", [x, y, w, h]);
            }
            assert!(!shows(&rt, "nav-column") || width > 544.0, "{at}");
            let tiles: Vec<(String, [f32; 4])> = rt
                .elements()
                .into_iter()
                .filter_map(|e| Some((e.key?, e.rect)))
                .filter(|(key, _)| key.starts_with("tile-camera:") || key.starts_with("tile-stream:") || key.starts_with("audience-"))
                .collect();
            assert!(!tiles.is_empty(), "{at}");
            for (i, (a, [ax, ay, aw, ah])) in tiles.iter().enumerate() {
                for (b, [bx, by, bw, bh]) in &tiles[i + 1..] {
                    let apart = ax + aw <= bx + 0.5 || bx + bw <= ax + 0.5 || ay + ah <= by + 0.5 || by + bh <= ay + 0.5;
                    assert!(apart, "{a} over {b} in {at}");
                }
            }
            if !full {
                let (stage, controls) = (rect_of(&rt, "call-stage"), rect_of(&rt, "call-controls"));
                assert!(stage[1] + stage[3] <= controls[1] + 0.5, "{at}: {stage:?} {controls:?}");
            }
        }
    }
}

#[test]
fn muting_shows_everywhere_the_call_does() {
    let (mut rt, _rx) = call_window(video::scene_call, (1280.0, 800.0));
    assert_eq!(label_of(&rt, "tile-camera:1"), "Ann");
    rt.click("call-mute");
    settle(&mut rt);
    assert!(rt.state.voice_call.muted());
    assert_eq!(label_of(&rt, "call-mute"), "Unmute microphone");
    assert_eq!(label_of(&rt, "voice-mute"), "Unmute microphone");
    assert_eq!(label_of(&rt, "tile-camera:1"), "Ann · muted");
    assert_eq!(label_of(&rt, "voice-participant-12-1"), "Voice participant Ann · muted");
    rt.click("voice-deafen");
    settle(&mut rt);
    assert_eq!(label_of(&rt, "call-deafen"), "Undeafen");
    assert_eq!(label_of(&rt, "tile-camera:1"), "Ann · deafened");
    assert_eq!(label_of(&rt, "tile-camera:9"), "Bob · speaking");
    assert_eq!(label_of(&rt, "voice-participant-12-8"), "Voice participant Cleo · muted · live");
}

#[test]
fn a_tile_grows_when_pressed_and_escape_goes_back_step_by_step() {
    let (mut rt, _rx) = call_window(video::scene_call, (1280.0, 800.0));
    let small = rect_of(&rt, "tile-camera:9")[2];
    rt.click("tile-camera:9");
    settle(&mut rt);
    assert!(rect_of(&rt, "tile-camera:9")[2] > small && shows(&rt, "call-strip"));
    rt.click("tile-camera:9");
    settle(&mut rt);
    assert!(rect_of(&rt, "tile-camera:9")[2] <= small + 0.5 && !shows(&rt, "call-strip"));
    // Everyone together fills the screen as well.
    rt.click("call-full-open");
    settle(&mut rt);
    assert!(shows(&rt, "full-picture") && shows(&rt, "tile-camera:1"));
    press(&mut rt, Key::Escape);
    assert!(!shows(&rt, "full-picture") && shows(&rt, "call-view"));
    rt.click("tile-watch-8");
    settle(&mut rt);
    assert_eq!(rt.state.voice_call.watching(), Some("guild:100:12:8"));
    assert!(shows(&rt, "call-strip"), "a stream we start to watch is large");
    rt.click("call-full-open");
    settle(&mut rt);
    assert!(shows(&rt, "full-picture") && !shows(&rt, "tile-camera:1"));
    press(&mut rt, Key::Escape);
    assert!(!shows(&rt, "full-picture") && shows(&rt, "call-strip"));
    press(&mut rt, Key::Escape);
    assert!(!shows(&rt, "call-strip") && shows(&rt, "call-view"));
    rt.click("call-chat");
    settle(&mut rt);
    assert!(shows(&rt, "composer") && !shows(&rt, "call-view"));
    rt.click("call-show");
    settle(&mut rt);
    assert!(shows(&rt, "call-view"));
}

#[test]
fn settings_opened_from_a_full_screen_call_end_the_full_screen() {
    let (mut rt, _rx) = call_window(video::scene_full, (1280.0, 800.0));
    assert!(shows(&rt, "full-picture"));
    rt.update(|s, tx| {
        let mods = rune::Mods { cmd: true, ctrl: true, ..Default::default() };
        s.on_key(&KeyEvent { key: Key::Command(','), mods }, tx);
    });
    settle(&mut rt);
    assert!(!shows(&rt, "full-picture"), "nothing covers the settings");
    rt.update(|s, tx| {
        s.tick(1.0, tx);
    });
    press(&mut rt, Key::Escape);
    assert!(shows(&rt, "call-view") && shows(&rt, "call-strip") && !shows(&rt, "full-picture"));
}

#[test]
fn a_private_call_sits_above_its_conversation() {
    let (mut rt, _rx) = call_window(video::scene_dm_call, (1280.0, 800.0));
    let (dock, composer) = (rect_of(&rt, "call-dock"), rect_of(&rt, "composer"));
    assert!(dock[1] + dock[3] < composer[1], "{dock:?} {composer:?}");
    assert!(!shows(&rt, "call-share"), "private calls can't share a screen");
    let small = rect_of(&rt, "tile-camera:9")[2];
    rt.click("tile-camera:9");
    settle(&mut rt);
    assert!(rect_of(&rt, "tile-camera:9")[2] > small);
    press(&mut rt, Key::Escape);
    assert!(rect_of(&rt, "tile-camera:9")[2] <= small + 0.5);
    rt.click("call-expand");
    settle(&mut rt);
    assert!(shows(&rt, "call-view") && !shows(&rt, "call-dock") && !shows(&rt, "composer"));
    rt.click("call-chat");
    settle(&mut rt);
    assert!(shows(&rt, "call-dock") && shows(&rt, "composer"));

    // There is no room for both here, so the call gets the whole window instead.
    let (mut rt, _rx) = call_window(video::scene_dm_call, (360.0, 700.0));
    assert!(!shows(&rt, "call-dock"));
    rt.click("back-to-channels");
    settle(&mut rt);
    rt.click("call-show");
    settle(&mut rt);
    assert!(shows(&rt, "call-view") && !shows(&rt, "nav-column"));
    rt.click("call-chat");
    settle(&mut rt);
    assert!(shows(&rt, "composer") && !shows(&rt, "nav-column"));
}

#[test]
fn a_stage_separates_its_audience_and_answers_an_invitation() {
    let (rt, _rx) = call_window(video::scene_stage_call, (1280.0, 800.0));
    let (speaker, listener) = (rect_of(&rt, "tile-camera:9"), rect_of(&rt, "audience-8"));
    assert!(speaker[1] + speaker[3] <= listener[1], "{speaker:?} {listener:?}");
    assert_eq!(label_of(&rt, "audience-8"), "Cleo · raised hand");
    assert!(!shows(&rt, "call-mute") && !shows(&rt, "call-camera"), "the audience isn't heard or seen");

    let (mut rt, mut rx) = call_window(video::scene_stage_invited, (360.0, 700.0));
    rt.click("call-stage-accept");
    settle(&mut rt);
    let (_, request) = rest::testing::next_call(&mut rx).expect("an answer");
    assert_eq!(request.path, "/guilds/100/voice-states/@me");
    assert_eq!(request.body.unwrap()["suppress"], false);
}

#[test]
fn voice_controls_stay_inside_a_narrow_sidebar() {
    let (mut rt, _rx) = call_window(scene_voice, (360.0, 700.0));
    rt.click("back-to-channels");
    settle(&mut rt);
    let nav = rect_of(&rt, "nav-column");
    for key in ["call-show", "voice-leave", "voice-mute", "voice-deafen", "voice-camera", "voice-share", "voice-participant-12-9", "stream-preview-9", "stream-watch-9", "soundboard-12"] {
        let [x, _, w, h] = rect_of(&rt, key);
        assert!(w > 0.0 && h > 0.0 && x >= nav[0] && x + w <= nav[0] + nav[2] + 0.5, "{key}: {x} + {w} in {nav:?}");
    }
    assert!(label_of(&rt, "call-show").ends_with("Lounge / Rune Club"));
}

#[test]
fn ringing_and_sharing_fit_a_narrow_window() {
    let inside = |rt: &rune::Runtime<State>, key: &str| {
        let [x, y, w, h] = rect_of(rt, key);
        assert!(w > 0.0 && x >= 0.0 && y >= 0.0 && x + w <= 360.0 && y + h <= 700.0, "{key}: {:?}", [x, y, w, h]);
        [x, y, w, h]
    };
    let (mut rt, _rx) = call_window(calls::scene_incoming_group, (360.0, 700.0));
    inside(&rt, "incoming-call");
    let (decline, accept) = (inside(&rt, "call-decline"), inside(&rt, "call-accept"));
    assert!(decline[0] + decline[2] < accept[0]);
    rt.click("call-decline");
    settle(&mut rt);
    assert!(!shows(&rt, "incoming-call"));

    let (mut rt, _rx) = call_window(video::scene_share, (360.0, 700.0));
    let (slow, fast) = (inside(&rt, "dialog-1-0"), inside(&rt, "dialog-1-1"));
    assert_eq!(slow[1], fast[1], "choices stand side by side");
    inside(&rt, "dialog-submit");
    rt.click("dialog-1-0");
    settle(&mut rt);
    let chosen = |rt: &rune::Runtime<State>| match rt.state.overlays.dialog.as_ref().unwrap().fields[1].kind {
        dialog::FieldKind::Segments(_, at) => at,
        _ => panic!("not side by side"),
    };
    assert_eq!(chosen(&rt), 0);
    rt.click("dialog-1-1");
    settle(&mut rt);
    assert_eq!(chosen(&rt), 1);
}

#[test]
fn composer_grows_with_the_draft_up_to_a_cap_and_keeps_controls_visible() {
    const SIZE: (f32, f32) = (1040.0, 700.0);
    fn rect(rt: &rune::Runtime<State>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element keyed {key}"))
            .rect
    }
    let mut s = State::default();
    scene_main(&mut s);
    s.composing.draft_mut().clear();
    s.composing.draft_mut().focused = true;
    let mut rt = rune::Runtime::new(s, view, SIZE, rune::Env::new(true, 1.0));

    let line = body_style().line_px();
    let cap = COMPOSER_MAX_LINES as f32 * line + sc(24.0);
    let set = |rt: &mut rune::Runtime<State>, text: &str| {
        rt.state.composing.draft_mut().text = text.to_owned();
        rt.state.composing.draft_mut().set_caret(text.len());
        settle(rt);
        assert_eq!(rt.state.composing.draft().text, text);
        assert_eq!(rt.state.composing.draft().focus, text.len());
        assert!(rt.state.composing.draft().focused);
        let bar = rect(rt, "composer-bar");
        for key in ["attach", "send"] {
            if key == "send" && text.is_empty() {
                continue;
            }
            let r = rect(rt, key);
            assert!(r[2] > 0.0 && r[1] >= bar[1] && r[1] + r[3] <= bar[1] + bar[3]);
            assert!(
                r[0] >= bar[0] && r[0] + r[2] <= bar[0] + bar[2] + 0.5,
                "{key} {r:?}"
            );
        }
        assert!(bar[1] + bar[3] <= SIZE.1, "bar leaves the window: {bar:?}");
        (bar, rect(rt, "composer"))
    };

    let height = |rt: &mut rune::Runtime<State>, text: &str| set(rt, text).0[3];

    let empty = height(&mut rt, "");
    let short = height(&mut rt, "hello");
    assert!((short - empty).abs() < 1.0);
    let multiline = height(&mut rt, "one\ntwo\nthree\nfour");
    assert!(multiline >= 4.0 * line + sc(24.0) - 0.5, "{multiline}");
    let wrapped = height(&mut rt, &"wrapping words ".repeat(5));
    assert!(wrapped > short + line - 0.5 && wrapped < cap, "{wrapped}");

    // Past the cap the field overflows its viewport, which follows the caret.
    set(&mut rt, "");
    rt.paste("pasted line\n".repeat(40));
    settle(&mut rt);
    assert_eq!(rt.state.composing.draft().text, "pasted line\n".repeat(40));
    let (bar, field) = (rect(&rt, "composer-bar"), rect(&rt, "composer"));
    assert!((bar[3] - cap).abs() < 0.5, "{} != {cap}", bar[3]);
    assert!(field[3] > bar[3], "overflow scrolls inside the viewport");
    // The last line ends one padding above the field's bottom edge.
    let below = field[1] + field[3] - (bar[1] + bar[3]);
    assert!(
        below > -0.5 && below < sc(12.0) + 0.5,
        "caret at end: {field:?}"
    );
    rt.key(KeyEvent {
        key: Key::Home,
        mods: rune::Mods {
            ctrl: true,
            ..Default::default()
        },
    });
    settle(&mut rt);
    assert_eq!(rt.state.composing.draft().focus, 0);
    let field = rect(&rt, "composer");
    assert!(
        (field[1] - bar[1]).abs() < sc(12.0) + 0.5,
        "caret at start: {field:?}"
    );

    let shrunk = height(&mut rt, "hello");
    assert!((shrunk - short).abs() < 0.5);

    // Shift+Return adds a line to the draft instead of sending it.
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    settle(&mut rt);
    assert_eq!(rt.state.composing.draft().text, "hello\n");
    assert!(rect(&rt, "composer-bar")[3] >= 2.0 * line + sc(24.0) - 0.5);
}

#[test]
fn pasted_and_dropped_files_are_attached_while_text_still_pastes() {
    use rune::ClipboardImage;
    const SIZE: (f32, f32) = (1040.0, 700.0);
    let runtime = |focused: bool| {
        let mut s = State::default();
        scene_main(&mut s);
        s.composing.draft_mut().clear();
        s.composing.draft_mut().focused = focused;
        let mut rt = rune::Runtime::new(s, view, SIZE, rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt
    };
    let png = demo_png(4, 4, [1, 2, 3]);
    let image = ClipboardImage::from_png(png.clone()).expect("png");

    let mut rt = runtime(true);
    // A file manager puts the paths on the clipboard as text too.
    rt.paste_content(ClipboardContent::new("/tmp/a.txt").with_files(["/tmp/a.txt".into()]));
    settle(&mut rt);
    assert_eq!(rt.state.composing.draft().text, "");
    assert_eq!(rt.state.composing.attachments().len(), 1);

    rt.paste_content(ClipboardContent::default().with_image(image.clone()));
    settle(&mut rt);
    assert_eq!(rt.state.composing.attachments().len(), 2);
    assert_eq!(rt.state.composing.attachments()[1].name, "image.png");
    assert_eq!(
        rt.state.composing.attachments()[1].source,
        FileSource::Memory(png.into())
    );

    // Copied text that also carries a rendering of itself pastes as text.
    rt.paste_content(ClipboardContent::new("two cells").with_image(image));
    settle(&mut rt);
    assert_eq!(rt.state.composing.draft().text, "two cells");
    assert_eq!(rt.state.composing.attachments().len(), 2);

    let mut rt = runtime(false);
    rt.paste_content(ClipboardContent::default().with_files(["/tmp/b.txt".into()]));
    rt.drop_files(
        vec!["/tmp/c.txt".into()],
        Some((SIZE.0 / 2.0, SIZE.1 / 2.0)),
    );
    settle(&mut rt);
    assert!(!rt.state.composing.draft().focused);
    assert_eq!(rt.state.composing.attachments().len(), 2);

    // What covers the chat keeps a paste from reaching the draft out of sight.
    rt.update(|s, _| s.palette.shortcuts_open = true);
    settle(&mut rt);
    rt.paste_content(ClipboardContent::default().with_files(["/tmp/d.txt".into()]));
    settle(&mut rt);
    assert_eq!(rt.state.composing.attachments().len(), 2);
}

#[test]
fn switcher_filters_ranks_and_picks() {
    let mut s = State::default();
    scene_switcher(&mut s);
    let labels = |s: &State| {
        s.switcher_entries()
            .iter()
            .map(|e| e.label.clone())
            .collect::<Vec<_>>()
    };
    let all = labels(&s);
    assert!(all.contains(&"random".to_owned()) && all.contains(&"Rune Club".to_owned()));
    // Prefix matches rank first.
    assert!(all[0].to_lowercase().starts_with('r'));
    s.palette.switcher.as_mut().unwrap().query.text = "#gen".into();
    assert_eq!(labels(&s), ["general"]);
    s.palette.switcher.as_mut().unwrap().query.text = "general".into();
    // The mute toggle for the open channel also matches by name; the channel itself ranks first.
    assert_eq!(labels(&s), ["general", "Mute channel #general"]);
    s.palette.switcher.as_mut().unwrap().query.text = "bob".into();
    assert_eq!(labels(&s), ["Bob"]);
    s.palette.switcher.as_mut().unwrap().query.text = "zzz".into();
    assert!(labels(&s).is_empty());
}

#[test]
fn mute_all_palette_actions_are_searchable_and_headless_scene_visible() {
    let mut s = State::default();
    scene_mute_all(&mut s);
    let visible = s
        .switcher_entries()
        .iter()
        .map(|e| e.label.clone())
        .collect::<Vec<_>>();
    assert_eq!(visible, ["Mute all servers", "Unmute all servers"]);

    s.palette.switcher.as_mut().unwrap().query.text = "unmute all servers".into();
    let visible = s
        .switcher_entries()
        .iter()
        .map(|e| e.label.clone())
        .collect::<Vec<_>>();
    assert_eq!(visible, ["Unmute all servers"]);
}

#[test]
fn relationship_state_tracks_friend_add_update_remove() {
    let mut s = State::default();
    let mut tx = Tx::default();
    let friend = |id: &str, name: &str, kind| Relationship {
        id: id.into(),
        kind,
        user: Some(demo_user(id, name)),
        nickname: None,
    };
    s.apply(
        Event::Friends(None, vec![friend("2", "Bob", 1), friend("3", "Cleo", 2)]),
        &mut tx,
    );
    assert!(s.people.friends_loaded() && !s.people.friends_loading());
    assert_eq!(
        s.people.friends()
            .iter()
            .map(Relationship::friend_id)
            .collect::<Vec<_>>(),
        ["2"]
    );
    s.apply(Event::RelationshipAdd(friend("3", "Cleo", 1)), &mut tx);
    s.apply(Event::RelationshipAdd(friend("3", "Cleo", 1)), &mut tx);
    assert_eq!(s.people.friends().len(), 2, "duplicate adds are idempotent");
    s.apply(Event::RelationshipUpdate(friend("2", "Bob", 2)), &mut tx);
    assert_eq!(
        s.people.friends()
            .iter()
            .map(Relationship::friend_id)
            .collect::<Vec<_>>(),
        ["3"]
    );
    s.apply(Event::RelationshipRemove("3".into()), &mut tx);
    assert!(s.people.friends().is_empty());
}

#[test]
fn friend_requests_are_actionable_and_group_dm_selection_creates_channel() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    let request = Relationship {
        id: "4".into(),
        kind: 3,
        user: Some(demo_user("4", "Dee")),
        nickname: None,
    };
    s.apply(Event::Friends(None, vec![request]), &mut tx);
    assert_eq!(s.people.friend_requests().len(), 1);
    s.respond_friend_request("4", true);
    s.respond_friend_request("4", true);
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::AcceptFriendRequest { user_id }) if user_id == "4")
    );
    assert!(
        rx.try_recv().is_err(),
        "duplicate clicks must not enqueue another action"
    );
    assert!(s.people.friend_update_pending("4"));
    s.apply(Event::FriendRequestAccepted("4".into()), &mut tx);
    assert!(s.people.friend_requests().is_empty());
    assert!(!s.people.friend_update_pending("4"));
    assert_eq!(
        s.people.friends()
            .iter()
            .map(Relationship::friend_id)
            .collect::<Vec<_>>(),
        ["4"]
    );

    s.apply(
        Event::Friends(None, vec![Relationship {
            id: "5".into(),
            kind: 3,
            user: Some(demo_user("5", "Eve")),
            nickname: None,
        }]),
        &mut tx,
    );
    s.respond_friend_request("5", false);
    s.respond_friend_request("5", false);
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::DeclineFriendRequest { user_id }) if user_id == "5")
    );
    assert!(
        rx.try_recv().is_err(),
        "duplicate clicks must not enqueue another action"
    );
    s.apply(Event::FriendRequestDeclined("5".into()), &mut tx);
    assert!(s.people.friend_requests().is_empty());

    let bob = demo_user("2", "Bob");
    let dee = demo_user("4", "Dee");
    s.toggle_group_dm_member(&bob);
    s.toggle_group_dm_member(&dee);
    s.create_group_dm();
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::CreateGroupDm { user_ids }) if user_ids == ["2", "4"])
    );
    s.apply(
        Event::GroupDmCreated(Channel {
            id: "71".into(),
            kind: 3,
            recipients: vec![bob, dee],
            ..Default::default()
        }),
        &mut tx,
    );
    assert_eq!(s.people.group_dm_count(), 0);
    assert!(!s.people.group_dm_creating());
    assert_eq!(s.location.guild.as_deref(), Some(DMS));
    assert_eq!(s.location.channel.as_deref(), Some("71"));
}

#[test]
fn profile_request_success_and_failure_update_only_the_open_profile() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { guild: Some("100".into()), ..Default::default() },
        guilds: vec![Guild {
            id: "100".into(),
            name: "Rune Club".into(),
            icon: None,
        }].into(),
        ..State::default()
    };
    let mut tx = Tx::default();
    let bob = demo_user("2", "Bob");
    s.show_profile(bob.clone());
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Profile { user_id, guild_id, request }) if user_id == "2" && guild_id.as_deref() == Some("100") && request == 1
    ));
    s.show_profile(bob.clone());
    assert!(matches!(rx.try_recv(), Ok(Cmd::Profile { request: 2, .. })));
    let mut full = bob.clone();
    full.bio = Some("hello".into());
    s.apply(
        Event::Profile {
            user_id: "2".into(),
            request: 1,
            user: full,
        },
        &mut tx,
    );
    assert!(s.people.profile_loading() && s.people.profile().is_some_and(|user| user.bio.is_none()));
    let mut latest = bob.clone();
    latest.bio = Some("current profile".into());
    s.apply(
        Event::Profile {
            user_id: "2".into(),
            request: 2,
            user: latest,
        },
        &mut tx,
    );
    assert_eq!(
        s.people.profile().and_then(|u| u.bio.as_deref()),
        Some("current profile")
    );
    assert!(!s.people.profile_loading() && s.people.profile_error().is_none());
    s.show_profile(bob);
    s.apply(
        Event::ProfileFailed {
            user_id: "2".into(),
            request: 3,
            error: "forbidden".into(),
        },
        &mut tx,
    );
    assert_eq!(s.people.profile_error(), Some("forbidden"));
    s.show_profile(demo_user("3", "Cleo"));
    s.apply(
        Event::ProfileFailed {
            user_id: "2".into(),
            request: 3,
            error: "stale".into(),
        },
        &mut tx,
    );
    assert!(s.people.profile_loading() && s.people.profile_error().is_none());
}

#[test]
fn profiles_fit_every_window_with_their_actions_in_reach() {
    for scene in [people::card::scene_profile_full, people::card::scene_profile_popout] {
        for (width, height) in [(1280.0, 800.0), (360.0, 700.0), (360.0, 300.0)] {
            let mut s = State::default();
            scene(&mut s);
            let mut rt = rune::Runtime::new(s, view, (width, height), rune::Env::new(true, 1.0));
            settle(&mut rt);
            for key in ["profile-card", "profile-close", "profile-more"] {
                let [x, y, w, h] = rect_of(&rt, key);
                assert!(w > 0.0 && x >= 0.0 && y >= 0.0 && x + w <= width && y + h <= height, "{key} at {width}x{height}: {:?}", [x, y, w, h]);
            }
        }
    }
}

#[test]
fn a_profile_opened_by_key_takes_the_focus() {
    let mut s = State::default();
    people::friends_page::scene_friends_all(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.update(|s, tx| s.show_profile_at(demo_user("9", "Bob"), tx));
    settle(&mut rt);
    assert!(rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some("profile-close")));
}

#[test]
fn a_pressed_name_opens_a_popout_that_expands_to_the_full_card() {
    let mut s = State::default();
    people::friends_page::scene_friends_all(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.click("active-9");
    settle(&mut rt);
    let popout = rect_of(&rt, "profile-card")[2];
    rt.click("profile-expand");
    settle(&mut rt);
    assert!(rect_of(&rt, "profile-card")[2] > popout);
    rt.click("profile-close");
    settle(&mut rt);
    assert!(rt.state.people.profile().is_none());
}

#[test]
fn the_friends_page_keeps_dms_beside_it_and_fills_a_narrow_window() {
    let mut s = State::default();
    people::friends_page::scene_friends_all(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let keys = |rt: &rune::Runtime<State>| rt.elements().into_iter().filter_map(|e| e.key).collect::<Vec<_>>();
    let wide = keys(&rt);
    for key in ["open-friends", "dm-rows", "active-now", "friends-page", "friends-tab-All"] {
        assert!(wide.iter().any(|k| k == key), "{key}");
    }
    assert!(!wide.iter().any(|k| k == "composer"), "there is no one to write to here");

    let mut s = State::default();
    people::friends_page::scene_friends_all(&mut s);
    let mut rt = rune::Runtime::new(s, view, (360.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    for key in ["friends-tab-Blocked", "add-friend", "friends-search", "friend-30", "friend-more-30"] {
        let [x, _, w, _] = rect_of(&rt, key);
        assert!(w > 0.0 && x >= 0.0 && x + w <= 360.0, "{key}");
    }
    rt.click("back-to-dms");
    settle(&mut rt);
    assert_eq!(rt.state.location.guild.as_deref(), Some(DMS));
    assert!(keys(&rt).iter().any(|k| k == "rail"));
}

fn window(scene: fn(&mut State), width: f32, height: f32) -> rune::Runtime<State> {
    let mut s = State::default();
    scene(&mut s);
    let mut rt = rune::Runtime::new(s, view, (width, height), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt
}

#[test]
fn search_opens_beside_the_chat_and_stays_while_results_are_opened() {
    let mut rt = window(search::scene_search_long, 1280.0, 800.0);
    let (panel, composer) = (rect_of(&rt, "side-panel"), rect_of(&rt, "composer"));
    assert!(composer[0] + composer[2] <= panel[0] && panel[0] + panel[2] <= 1280.0, "{composer:?} {panel:?}");
    assert!(!shows(&rt, "member-rows"), "the panel takes the members' place");
    rt.click("search-result-903");
    settle(&mut rt);
    assert_eq!(rt.state.location.channel.as_deref(), Some("22"));
    assert!(shows(&rt, "search-result-903") && !shows(&rt, "panel-back"));
    rt.click("search-close");
    settle(&mut rt);
    assert!(!shows(&rt, "side-panel") && shows(&rt, "member-rows"));
}

#[test]
fn a_narrow_window_goes_between_results_and_the_chat() {
    let mut rt = window(search::scene_search_long, 360.0, 700.0);
    assert!(!shows(&rt, "nav-column") && !shows(&rt, "composer"));
    for key in ["search-input", "search-submit", "search-filters", "search-sort", "search-close", "search-result-901"] {
        let [x, _, w, _] = rect_of(&rt, key);
        assert!(w > 0.0 && x >= 0.0 && x + w <= 360.0, "{key}: {x} + {w}");
    }
    rt.click("search-result-902");
    settle(&mut rt);
    assert!(shows(&rt, "composer") && !shows(&rt, "side-panel"));
    rt.click("panel-back");
    settle(&mut rt);
    assert!(shows(&rt, "search-result-902") && !shows(&rt, "composer"));
    rt.click("search-close");
    settle(&mut rt);
    assert!(shows(&rt, "composer") && rt.state.location.panel.is_none());
}

#[test]
fn pins_open_their_message_and_stay() {
    let mut rt = window(scene_pins_populated, 1280.0, 800.0);
    rt.click("pinned-14");
    settle(&mut rt);
    assert!(shows(&rt, "pinned-14") && shows(&rt, "msg-14"));
    assert!(rt.state.is_flashing("14"));
}

#[test]
fn a_forum_fits_a_narrow_window_and_leads_back_to_the_channels() {
    let mut rt = window(threads::forum::scene_forum_long, 360.0, 700.0);
    for key in ["back-to-channels", "channel-more", "forum-view", "forum-new-post", "filter-tag-q", "filter-tag-3", "forum-post-34", "forum-post-32"] {
        let [x, _, w, _] = rect_of(&rt, key);
        assert!(w > 0.0 && x >= 0.0 && x + w <= 360.0, "{key}: {x} + {w}");
    }
    let (pinned, next) = (rect_of(&rt, "forum-post-34"), rect_of(&rt, "forum-post-32"));
    assert!(pinned[1] + pinned[3] <= next[1], "the pinned post comes first: {pinned:?} {next:?}");
    rt.click("back-to-channels");
    settle(&mut rt);
    assert!(shows(&rt, "nav-column") && !shows(&rt, "forum-post-34"));
    rt.click("chan-30");
    settle(&mut rt);
    assert!(shows(&rt, "forum-post-34") && !shows(&rt, "nav-column"));

    let mut rt = window(scene_thread, 360.0, 700.0);
    assert!(!shows(&rt, "nav-column"));
    for key in ["thread-back", "pins-open", "channel-more", "composer"] {
        let [x, _, w, _] = rect_of(&rt, key);
        assert!(w > 0.0 && x >= 0.0 && x + w <= 360.0, "{key}: {x} + {w}");
    }
    rt.click("thread-back");
    settle(&mut rt);
    assert!(shows(&rt, "forum-post-31"));
}

#[test]
fn forum_posts_become_a_gallery_and_filters_that_match_nothing_can_be_cleared() {
    let mut rt = window(threads::forum::scene_forum_long, 1280.0, 800.0);
    let wide = rect_of(&rt, "forum-post-34")[2];
    rt.click("forum-view");
    settle(&mut rt);
    rt.click("menu-4");
    settle(&mut rt);
    let (first, second) = (rect_of(&rt, "forum-post-34"), rect_of(&rt, "forum-post-32"));
    assert!(first[2] < wide && first[1] == second[1] && first[0] + first[2] <= second[0], "{first:?} {second:?}");

    let mut rt = window(threads::forum::scene_forum_filtered, 1280.0, 800.0);
    assert!(!shows(&rt, "forum-post-31"));
    rt.click("forum-clear-tags");
    settle(&mut rt);
    assert!(shows(&rt, "forum-post-31") && !shows(&rt, "forum-clear-tags"));
}

#[test]
fn a_post_being_written_keeps_its_text_clear_of_the_tags() {
    let rt = window(scene_forum_create, 360.0, 700.0);
    let (title, body, tag) = (rect_of(&rt, "forum-post-title"), rect_of(&rt, "forum-post-body"), rect_of(&rt, "post-tag-tag-q"));
    assert!(title[1] + title[3] <= body[1], "{title:?} {body:?}");
    assert!(body[1] + body[3] <= tag[1], "{body:?} {tag:?}");
}

#[test]
fn messages_behind_a_full_width_panel_stay_unread_until_the_chat_shows() {
    let opens: [fn(&mut State, &mut Tx); 2] = [State::open_pins, State::open_search];
    for open in opens {
        let (mut s, mut rx) = reading();
        let mut tx = Tx::default();
        s.admin.width.set(360.0);
        s.apply(Event::Message(numbered(140)), &mut tx);
        open(&mut s, &mut tx);
        s.tick(s.now, &mut tx);
        assert_eq!(acks(&mut rx), ["140"], "seen before the panel opened");
        s.apply(Event::Acked { channel: "20".into(), message: "140".into() }, &mut tx);

        let me = s.session.me.clone().unwrap();
        s.apply(Event::Message(Message { mentions: vec![me], ..numbered(141) }), &mut tx);
        assert!(s.channel_unread("20") && s.badge("20") == 1);
        assert_eq!(s.notify.current.as_ref().map(|n| n.message_id.as_str()), Some("141"));
        s.tick(s.now + 2.0, &mut tx);
        s.window_focus(true);
        assert!(acks(&mut rx).is_empty());

        s.close_panel();
        s.tick(s.now, &mut tx);
        assert_eq!(acks(&mut rx), ["141"]);
        assert!(!s.channel_unread("20") && s.badge("20") == 0 && s.notify.current.is_none());
        s.apply(Event::Acked { channel: "20".into(), message: "141".into() }, &mut tx);
        assert!(!s.unread.is_unread("20") && !s.unread.is_mentioned("20"));
    }
}

#[test]
fn a_chat_beside_its_panel_or_opened_from_it_is_read() {
    let (mut s, mut rx) = reading();
    let mut tx = Tx::default();
    s.admin.width.set(1280.0);
    s.open_pins(&mut tx);
    s.apply(Event::Message(numbered(140)), &mut tx);
    s.tick(s.now + 2.0, &mut tx);
    assert_eq!(acks(&mut rx), ["140"]);
    s.apply(Event::Acked { channel: "20".into(), message: "140".into() }, &mut tx);

    s.admin.width.set(360.0);
    s.tick(s.now, &mut tx);
    s.apply(Event::Message(numbered(141)), &mut tx);
    s.jump_from_panel("20", "120", &mut tx);
    s.tick(s.now, &mut tx);
    assert_eq!(acks(&mut rx), ["141"]);
}

#[test]
fn a_narrow_window_shows_the_channels_or_the_open_chat() {
    let (s, mut rx) = reading();
    let mut rt = rune::Runtime::new(s, view, (360.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    assert!(shows(&rt, "composer") && !shows(&rt, "nav-column"));
    rt.update(|s, tx| {
        *s.composing.draft_mut() = TextEdit::new("half a thought");
        tx.scroll_to_instant("messages-20", 0.0, 50.0);
    });
    // Settling would follow the newest message again, and `click` settles first.
    run(&mut rt, 0.2);
    let below_top = |rt: &rune::Runtime<State>, key: &str| rect_of(rt, key)[1] - rect_of(rt, "messages-20")[1];
    let seen = rt.elements().into_iter().filter(|e| e.visible[3] > 0.0 && e.visible[3] == e.rect[3]);
    let row = seen.filter_map(|e| e.key).find(|k| k.starts_with("msg-")).expect("a message in view");
    let before = below_top(&rt, &row);
    assert!(!rt.state.timeline.visible_messages.contains("139"), "the newest message is further down");

    rt.update(|s, tx| s.show_navigation(tx));
    settle(&mut rt);
    assert!(!shows(&rt, "composer") && rect_of(&rt, "nav-column")[2] == 360.0);
    // As every frame does: the chat is noticed going out of view.
    rt.update(|s, tx| _ = s.tick(s.now, tx));
    rt.update(|s, tx| s.apply(Event::Message(numbered(140)), tx));
    settle(&mut rt);
    assert!(rt.state.channel_unread("20") && acks(&mut rx).is_empty(), "nobody saw it");

    rt.click("chan-20");
    run(&mut rt, 0.2);
    assert!(shows(&rt, "composer") && !shows(&rt, "nav-column"));
    assert_eq!(rt.state.composing.draft().text, "half a thought");
    assert!((below_top(&rt, &row) - before).abs() < 1.0, "{row} was at {before}, is at {}", below_top(&rt, &row));
    rt.update(|s, tx| _ = s.tick(s.now + 2.0, tx));
    assert_eq!(acks(&mut rx), ["140"], "an open chat is read wherever it is scrolled to");

    // Everything that leads to a channel shows its chat.
    let ways: [fn(&mut State, &mut Tx); 4] = [
        |s, tx| s.visit_guild("100", tx),
        |s, _| s.jump_to_message("20", "120", Some("100")),
        |s, tx| s.open_channel("22", tx),
        |s, tx| _ = s.on_key(&KeyEvent { key: Key::Escape, mods: Default::default() }, tx),
    ];
    for (i, way) in ways.into_iter().enumerate() {
        rt.update(|s, tx| s.show_navigation(tx));
        settle(&mut rt);
        assert!(shows(&rt, "nav-column"), "{i}");
        rt.update(way);
        settle(&mut rt);
        assert!(shows(&rt, "chat") && !shows(&rt, "nav-column"), "{i}");
    }

    // Another server shows what it has before anything in it is opened.
    rt.update(|s, tx| s.show_navigation(tx));
    settle(&mut rt);
    rt.click("guild-101");
    settle(&mut rt);
    assert!(shows(&rt, "nav-column") && rt.state.location.guild.as_deref() == Some("101") && rt.state.location.channel.is_none());
}

#[test]
fn an_age_restricted_channel_is_unread_until_it_is_confirmed() {
    let (mut s, mut rx) = reading();
    let mut tx = Tx::default();
    let mut channel = s.channel("20").unwrap().clone();
    channel.nsfw = true;
    s.channels.upsert("100", channel);
    s.tick(s.now, &mut tx);
    s.apply(Event::Message(numbered(140)), &mut tx);
    s.tick(s.now + 2.0, &mut tx);
    assert!(acks(&mut rx).is_empty() && s.channel_unread("20"));
    s.local.adult.insert("20".into());
    s.tick(s.now, &mut tx);
    assert_eq!(acks(&mut rx), ["140"]);
}

#[test]
fn friend_dm_opens_existing_or_creates_and_selects_a_channel() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let bob = demo_user("2", "Bob");
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.open_dm_for(&bob, &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::CreateDm { user_id }) if user_id == "2"));
    s.apply(
        Event::DmCreated {
            user_id: "2".into(),
            channel: Channel {
                id: "70".into(),
                kind: 1,
                recipients: vec![bob.clone()],
                ..Default::default()
            },
        },
        &mut tx,
    );
    assert_eq!(s.location.guild.as_deref(), Some(DMS));
    assert_eq!(s.location.channel.as_deref(), Some("70"));
    assert_eq!(s.location.dms[0].title(), "Bob");
    assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "70"));
    s.open_dm_for(&bob, &mut tx);
    assert!(rx.try_recv().is_err(), "its history is on its way already");
    assert!(!s.people.dm_pending());
}

#[test]
fn friend_dm_lookup_ignores_group_channels() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let bob = demo_user("2", "Bob");
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState {
            dms: vec![Channel {
                id: "71".into(),
                kind: 3,
                recipients: vec![bob.clone(), demo_user("4", "Dee")],
                ..Default::default()
            }],
            ..Default::default()
        },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.open_dm_for(&bob, &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::CreateDm { user_id }) if user_id == "2"));
    s.apply(
        Event::DmCreated {
            user_id: "2".into(),
            channel: Channel {
                id: "72".into(),
                kind: 3,
                recipients: vec![bob, demo_user("4", "Dee")],
                ..Default::default()
            },
        },
        &mut tx,
    );
    assert!(s.location.channel.is_none());
    assert!(!s.people.dm_pending());
    assert!(s.location.dms.iter().all(|channel| channel.id != "72"));
}

#[test]
fn group_dm_selection_is_bounded_and_cleared_when_friend_is_removed() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState {
            worker: Some(Handle { cmds, events }),
            me: Some(demo_user("1", "Ann")),
            ..Default::default()
        },
        ..State::default()
    };
    for id in 2..=12 {
        s.toggle_group_dm_member(&demo_user(&id.to_string(), &format!("User {id}")));
    }
    s.toggle_group_dm_member(&demo_user("1", "Ann"));
    assert_eq!(s.people.group_dm_count(), MAX_GROUP_DM_RECIPIENTS);
    s.create_group_dm();
    assert!(s.people.group_dm_creating());
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::CreateGroupDm { user_ids }) if user_ids.len() == MAX_GROUP_DM_RECIPIENTS)
    );
    s.create_group_dm();
    assert!(rx.try_recv().is_err());
    s.toggle_group_dm_member(&demo_user("13", "User 13"));
    assert_eq!(s.people.group_dm_count(), MAX_GROUP_DM_RECIPIENTS);

    s.apply(Event::GroupDmFailed("try again".into()), &mut Tx::default());
    assert!(!s.people.group_dm_creating());
    s.apply(Event::RelationshipRemove("2".into()), &mut Tx::default());
    assert!(!s.people.in_group_dm("2"));
}

#[test]
fn live_dm_channels_are_sorted_updated_and_removed() {
    let mut s = State {
        location: LocationState { guild: Some(DMS.into()), channel: Some("7".into()), ..Default::default() },
        ..State::default()
    };
    s.composing.reply_to("15".into());
    let mut tx = Tx::default();
    s.apply(
        Event::Dms(vec![
            Channel {
                id: "7".into(),
                kind: 1,
                last_message_id: Some("15".into()),
                recipients: vec![demo_user("2", "Bob")],
                ..Default::default()
            },
            Channel {
                id: "8".into(),
                kind: 3,
                last_message_id: Some("20".into()),
                recipients: vec![demo_user("3", "Cleo"), demo_user("4", "Dan")],
                ..Default::default()
            },
        ]),
        &mut tx,
    );
    assert_eq!(
        s.location.dms.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["8", "7"]
    );

    let mut direct = msg("7", "9");
    direct.id = "22".into();
    direct.guild_id = None;
    s.apply(Event::Message(direct), &mut tx);
    assert_eq!(s.location.dms[0].id, "7");
    assert_eq!(s.location.dms[0].last_message_id.as_deref(), Some("22"));

    let mut old = msg("7", "9");
    old.id = "16".into();
    old.guild_id = None;
    s.apply(Event::Message(old), &mut tx);
    assert_eq!(s.location.dms[0].last_message_id.as_deref(), Some("22"));

    s.apply(
        Event::DmChannelUpsert(Channel {
            id: "9".into(),
            kind: 3,
            last_message_id: Some("21".into()),
            recipients: vec![demo_user("5", "Eve"), demo_user("6", "Finn")],
            ..Default::default()
        }),
        &mut tx,
    );
    assert_eq!(s.location.dms[0].id, "7");
    s.apply(
        Event::DmChannelUpsert(Channel {
            id: "9".into(),
            kind: 3,
            last_message_id: Some("19".into()),
            ..Default::default()
        }),
        &mut tx,
    );
    assert_eq!(s.location.dms.iter().filter(|c| c.id == "9").count(), 1);
    assert_eq!(
        s.location.dms
            .iter()
            .find(|c| c.id == "9")
            .unwrap()
            .last_message_id
            .as_deref(),
        Some("21")
    );
    assert_eq!(
        s.location.dms.iter().find(|c| c.id == "9").unwrap().recipients.len(),
        2
    );

    s.apply(Event::DmChannelDelete { id: "7".into() }, &mut tx);
    assert!(!s.location.dms.iter().any(|c| c.id == "7"));
    assert_eq!(s.location.channel, None);
    assert_eq!(s.composing.replying(), None);
}

#[test]
fn live_update_and_delete_change_the_list() {
    let mut s = State::default();
    let mut tx = Tx::default();
    s.apply(Event::Message(msg("20", "9")), &mut tx);
    s.apply(
        Event::MessageUpdate {
            channel: "20".into(),
            id: "1".into(),
            content: Some("changed".into()),
            edited: Some("t".into()),
            pinned: Some(true),
            embeds: None,
            flags: None,
            attachments: None,
        },
        &mut tx,
    );
    let m = &s.timeline.messages["20"][0];
    assert_eq!(
        (m.content.as_str(), m.edited_timestamp.as_deref()),
        ("changed", Some("t"))
    );
    s.apply(
        Event::MessageDelete {
            channel: "20".into(),
            id: "1".into(),
        },
        &mut tx,
    );
    assert!(s.timeline.messages["20"].is_empty());
}

#[test]
fn replying_sends_the_reference_once() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.start_reply("7", &mut tx);
    s.composing.draft_mut().text = "hi".into();
    s.send_draft(&mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Send { reply_to: Some(r), .. }) if r == "7"));
    s.composing.draft_mut().text = "again".into();
    s.send_draft(&mut tx);
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Send { reply_to: None, .. })
    ));
}

#[test]
fn attachment_only_send_is_available_and_success_clears_files() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let file = PendingAttachment {
        id: 1,
        source: FileSource::Path("/tmp/only.png".into()),
        name: "only.png".into(),
        size: Some(4),
        content_type: "image/png".into(),
        loading: false,
        error: None,
        preview: None,
    };
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    s.composing.attach(|_| file);
    let mut tx = Tx::default();
    assert!(s.can_send());
    s.send_draft(&mut tx);
    let Ok(Cmd::Send {
        content,
        nonce,
        files,
        ..
    }) = rx.try_recv()
    else {
        panic!("attachment send command")
    };
    assert!(content.is_empty() && files.len() == 1);
    assert_eq!(s.composing.attachments().len(), 1, "files remain until success");
    s.apply(
        Event::Sent {
            nonce,
            message: msg("20", "1"),
        },
        &mut tx,
    );
    assert!(s.composing.attachments().is_empty());
}

#[test]
fn failed_upload_keeps_files_text_and_reply_for_retry() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let file = PendingAttachment {
        id: 1,
        source: FileSource::Path("/tmp/reply.png".into()),
        name: "reply.png".into(),
        size: Some(4),
        content_type: "image/png".into(),
        loading: false,
        error: None,
        preview: None,
    };
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    s.composing.attach(|_| file);
    s.composing.reply_to("7".into());
    s.composing.draft_mut().text = "caption".into();
    let mut tx = Tx::default();
    s.send_draft(&mut tx);
    let Ok(Cmd::Send {
        nonce,
        reply_to: Some(reply),
        ..
    }) = rx.try_recv()
    else {
        panic!("reply upload command")
    };
    assert_eq!(reply, "7");
    s.apply(
        Event::SendFailed {
            nonce,
            error: "mock rejection".into(),
        },
        &mut tx,
    );
    assert_eq!(&s.composing.draft().text, "caption");
    assert_eq!(s.composing.replying(), Some("7"));
    assert_eq!(s.composing.attachments().len(), 1);
    assert!(s.can_send());
}

#[test]
fn the_upload_limit_follows_the_account_and_the_boosts_of_the_server() {
    let (mut s, _rx) = rest::testing::state();
    s.location.channel = Some("20".into());
    s.channels.replace("100", vec![Channel { id: "20".into(), ..Default::default() }]);
    let file = PendingAttachment {
        id: 1,
        source: FileSource::Path("/tmp/a.bin".into()),
        name: "a.bin".into(),
        size: Some(120 << 20),
        content_type: String::new(),
        loading: false,
        error: None,
        preview: None,
    };
    let says = |s: &State, words: &str| s.attachment_error(&file).is_some_and(|e| e.contains(words));
    assert!(says(&s, "10 MiB your account"));
    s.guilds.info_entry("100".into()).premium_tier = 3;
    assert!(says(&s, "100 MiB this server"));
    s.session.me.as_mut().unwrap().premium_type = 2;
    assert_eq!(s.attachment_error(&file), None);
    let waiting = PendingAttachment { size: None, loading: true, ..file };
    i18n::in_language("de", || {
        assert!(s.attachment_error(&waiting).is_some(), "it can't be sent yet");
        assert_eq!(s.attachment_fault(&waiting), None, "but nothing is wrong with it");
    });
}

#[test]
fn removing_a_file_clears_combined_size_error() {
    let files: Vec<_> = (1..=4)
        .map(|id| PendingAttachment {
            id,
            source: FileSource::Path(format!("/tmp/file-{id}.bin").into()),
            name: format!("file-{id}.bin"),
            size: Some(140 * 1024 * 1024),
            content_type: "application/octet-stream".into(),
            loading: false,
            error: None,
            preview: None,
        })
        .collect();
    let mut s = State {
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        session: SessionState {
            me: Some(User { premium_type: 2, ..demo_user("1", "Ann") }),
            ..Default::default()
        },
        ..State::default()
    };
    for file in files {
        s.composing.attach(|_| file);
    }
    assert!(!s.can_send());
    assert!(s.composing.attachments().iter().any(|file| {
        s.attachment_error(file)
            .is_some_and(|e| e.contains("Combined"))
    }));
    s.remove_attachment(1);
    assert!(s.can_send());
    assert_eq!(s.composing.attachments().len(), 3);
}

#[test]
fn file_selection_inspects_in_worker_and_remove_cancels_it() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.add_attachment_paths(vec!["/tmp/selected.png".into()]);
    let Ok(Cmd::InspectFiles {
        files,
        max_file_bytes,
    }) = rx.try_recv()
    else {
        panic!("file inspection command")
    };
    assert_eq!(files[0].path, PathBuf::from("/tmp/selected.png"));
    assert_eq!(max_file_bytes, 10 * 1024 * 1024);
    assert!(!s.can_send());
    let id = files[0].id;
    s.apply(
        Event::FilesInspected(vec![crate::worker::InspectedFile {
            id,
            name: "selected.png".into(),
            size: Some(8),
            content_type: "image/png".into(),
            preview: None,
            error: None,
        }]),
        &mut tx,
    );
    assert!(s.can_send());
    s.remove_attachment(id);
    assert!(s.composing.attachments().is_empty());
    assert!(!s.can_send());
}

#[test]
fn reactions_track_counts_and_mine() {
    let mut s = State {
        session: SessionState { me: Some(demo_user("1", "Ann")), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.apply(Event::Message(msg("20", "9")), &mut tx);
    let up = Emoji {
        id: None,
        name: Some("👍".into()),
        animated: false,
    };
    let ev = |user: &str, add: bool| Event::Reaction {
        channel: "20".into(),
        message: "1".into(),
        emoji: up.clone(),
        user: user.into(),
        add,
        burst: None,
    };
    s.apply(ev("9", true), &mut tx);
    s.apply(ev("1", true), &mut tx);
    let r = &s.timeline.messages["20"][0].reactions;
    assert_eq!((r[0].count, r[0].me), (2, true));
    s.apply(ev("1", false), &mut tx);
    assert_eq!(
        (
            s.timeline.messages["20"][0].reactions[0].count,
            s.timeline.messages["20"][0].reactions[0].me
        ),
        (1, false)
    );
    s.apply(ev("9", false), &mut tx);
    assert!(s.timeline.messages["20"][0].reactions.is_empty());
    s.apply(ev("9", false), &mut tx); // Unknown/repeated removals cannot underflow.
    assert!(s.timeline.messages["20"][0].reactions.is_empty());
}

#[test]
fn picker_reacts_on_its_message_and_uses_unicode_api_key() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let first = msg("20", "9");
    let mut target = msg("20", "8");
    target.id = "2".into();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState {
            channel: Some("20".into()),
            guild: Some("100".into()),
            ..Default::default()
        },
        timeline: TimelineState {
            messages: [("20", vec![first, target])].into_iter().collect(),
            ..Default::default()
        },
        ..State::default()
    };
    s.guilds.set_emojis(
        "100".into(),
            vec![Emoji {
                id: Some("5".into()),
                name: Some("wave".into()),
                animated: false,
            }],
    );
    let mut tx = Tx::default();
    s.toggle_emoji_picker("2", &mut tx);
    assert_eq!(
        s.composing.emoji_picker.as_ref().and_then(|p| p.message.as_deref()),
        Some("2")
    );
    while rx.try_recv().is_ok() {}
    let wave = Emoji {
        id: Some("5".into()),
        name: Some("wave".into()),
        animated: false,
    };
    s.select_picker_emoji(&wave, &mut tx);
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::React { channel, message, emoji_key, add: true, burst: false }) if channel == "20" && message == "2" && emoji_key == "wave:5")
    );
    assert!(s.composing.emoji_picker.is_none());

    s.toggle_emoji_picker("2", &mut tx);
    let up = Emoji {
        id: None,
        name: Some("👍".into()),
        animated: false,
    };
    s.select_picker_emoji(&up, &mut tx);
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::React { message, emoji_key, add: true, .. }) if message == "2" && emoji_key == "%F0%9F%91%8D")
    );
    s.toggle_emoji_picker("2", &mut tx);
    let escape = KeyEvent {
        key: Key::Escape,
        mods: Default::default(),
    };
    assert!(s.on_key(&escape, &mut tx));
    assert!(s.composing.emoji_picker.is_none());
}

#[test]
fn toggling_a_reaction_adds_then_removes() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState {
            worker: Some(Handle { cmds, events }),
            me: Some(demo_user("1", "Ann")),
            ..Default::default()
        },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.apply(Event::Message(msg("20", "9")), &mut tx);
    let up = Emoji {
        id: None,
        name: Some("👍".into()),
        animated: false,
    };
    s.toggle_reaction("1", &up);
    assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: true, .. })));
    s.apply(
        Event::Reaction {
            channel: "20".into(),
            message: "1".into(),
            emoji: up.clone(),
            user: "1".into(),
            add: true,
            burst: None,
        },
        &mut tx,
    );
    s.toggle_reaction("1", &up);
    assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: false, burst: false, .. })));

    // A super reaction counts apart, and pressing it takes that one back.
    let ours = |add: bool, burst: Option<Vec<String>>| Event::Reaction {
        channel: "20".into(),
        message: "1".into(),
        emoji: up.clone(),
        user: "1".into(),
        add,
        burst,
    };
    s.apply(ours(false, None), &mut tx);
    s.react("1", &up, true);
    assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: true, burst: true, .. })));
    s.apply(ours(true, Some(vec!["#ff0000".into()])), &mut tx);
    let r = s.current_messages()[0].reactions[0].clone();
    assert_eq!((r.count, r.count_details.burst, r.me, r.me_burst), (1, 1, false, true));
    s.toggle_reaction("1", &up);
    assert!(matches!(rx.try_recv(), Ok(Cmd::React { add: false, burst: true, .. })));
    s.apply(ours(false, Some(Vec::new())), &mut tx);
    assert!(s.current_messages()[0].reactions.is_empty());
}

#[test]
fn typing_indicator_names_expire_and_clear_on_message() {
    let mut s = State {
        session: SessionState { me: Some(demo_user("1", "Ann")), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.now = 100.0;
    let typing = |u: &str, n: &str| Event::Typing {
        channel: "20".into(),
        user: u.into(),
        name: Some(n.into()),
    };
    s.apply(typing("1", "Ann"), &mut tx); // our own typing is ignored
    assert_eq!(s.typing_line(), "");
    s.apply(typing("9", "Bob"), &mut tx);
    assert_eq!(s.typing_line(), "Bob is typing…");
    s.apply(typing("8", "Cleo"), &mut tx);
    assert_eq!(s.typing_line(), "Bob and Cleo are typing…");
    s.apply(typing("7", "Dee"), &mut tx);
    assert_eq!(s.typing_line(), "Several people are typing…");
    // Bob posts: his indicator goes away.
    s.apply(Event::Message(msg("20", "9")), &mut tx);
    assert_eq!(s.typing_line(), "Cleo and Dee are typing…");
    s.tick(120.0, &mut tx);
    assert_eq!(s.typing_line(), "");
}

#[test]
fn our_typing_is_announced_at_most_every_eight_seconds() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.composing.draft_mut().text = "h".into();
    s.tick(10.0, &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Typing { .. })));
    s.composing.draft_mut().text = "he".into();
    s.tick(12.0, &mut tx);
    assert!(rx.try_recv().is_err());

    s.composing.draft_mut().text = "hel".into();
    s.tick(19.0, &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Typing { .. })));
}

#[test]
fn delete_needs_a_second_click() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    s.delete_message("5");
    assert!(rx.try_recv().is_err());
    s.delete_message("5");
    assert!(matches!(rx.try_recv(), Ok(Cmd::DeleteMessage { id, .. }) if id == "5"));
}

#[test]
fn unread_tracks_other_channels_but_not_open_or_own_messages() {
    let mut s = State {
        location: LocationState { screen: Screen::Main, channel: Some("20".into()), ..Default::default() },
        session: SessionState { me: Some(demo_user("1", "Ann")), ..Default::default() },
        ..State::default()
    };
    s.mark_unread(&msg("20", "9"));
    s.mark_unread(&msg("22", "1"));
    assert!(s.unread.none_unread());
    s.mark_unread(&msg("22", "9"));
    assert!(s.unread.is_unread("22"));
}

#[test]
fn incoming_messages_mark_unread_and_prioritize_mentions_and_dms_once() {
    let mut s = State {
        location: LocationState {
            screen: Screen::Main,
            channel: Some("20".into()),
            dms: vec![Channel {
                id: "7".into(),
                kind: 1,
                recipients: vec![demo_user("9", "Bob")],
                ..Default::default()
            }],
            ..Default::default()
        },
        session: SessionState { me: Some(demo_user("1", "Ann")), ..Default::default() },
        notify: notify::Notify::new(NotificationMode::Priority, false),
        now: 10.0,
        ..State::default()
    };
    let mut tx = Tx::default();

    let mut ordinary = msg("22", "9");
    ordinary.id = "2".into();
    ordinary.guild_id = Some("100".into());
    s.apply(Event::Message(ordinary), &mut tx);
    assert!(s.unread.is_unread("22"));
    assert!(!s.unread.is_mentioned("22"));
    assert!(
        s.notify.current.is_none(),
        "priority mode filters ordinary guild messages"
    );

    let mut mention = msg("22", "9");
    mention.id = "3".into();
    mention.guild_id = Some("100".into());
    mention.content = "Ann, can you take a look?".into();
    mention.mentions = vec![demo_user("1", "Ann")];
    s.apply(Event::Message(mention.clone()), &mut tx);
    assert!(s.unread.is_mentioned("22"));
    let first_alert = s.notify.current.clone().expect("mention alert");
    assert!(first_alert.is_mention && !first_alert.is_dm);
    assert_eq!(first_alert.author, "X");
    assert_eq!(first_alert.expires_at, 15.0);

    mention.content = "replayed with changed payload".into();
    s.apply(Event::Message(mention), &mut tx);
    assert_eq!(
        s.timeline.messages["22"].len(),
        2,
        "the replayed id is not inserted twice"
    );
    assert_eq!(
        s.notify.current,
        Some(first_alert),
        "the replay does not make a second alert"
    );

    s.timeline.history_loaded.insert("22".into());
    s.open_channel("22", &mut tx);
    assert!(
        s.unread.is_unread("22") && s.unread.is_mentioned("22"),
        "opening waits for read acknowledgement"
    );
    assert!(s.notify.current.is_none());
    s.apply(
        Event::Acked {
            channel: "22".into(),
            message: "3".into(),
        },
        &mut tx,
    );
    assert!(!s.unread.is_unread("22") && !s.unread.is_mentioned("22"));

    let mut dm = msg("7", "9");
    dm.id = "4".into();
    dm.guild_id = None;
    s.apply(Event::Message(dm), &mut tx);
    assert!(s.unread.is_unread("7"));
    let dm_alert = s.notify.current.as_ref().expect("priority DM alert");
    assert!(dm_alert.is_dm && !dm_alert.is_mention);
}

#[test]
fn open_and_own_messages_do_not_alert_and_notification_expires() {
    let mut s = State {
        location: LocationState { screen: Screen::Main, channel: Some("20".into()), ..Default::default() },
        session: SessionState { me: Some(demo_user("1", "Ann")), ..Default::default() },
        now: 20.0,
        ..State::default()
    };
    let mut tx = Tx::default();
    s.apply(Event::Message(msg("20", "9")), &mut tx);
    s.apply(Event::Message(msg("22", "1")), &mut tx);
    assert!(s.unread.none_unread());
    assert!(s.notify.current.is_none());

    let mut other = msg("22", "9");
    other.id = "2".into();
    s.apply(Event::Message(other), &mut tx);
    assert!(s.notify.current.is_some());
    s.tick(24.9, &mut tx);
    assert!(s.notify.current.is_some());
    assert!(s.tick(25.0, &mut tx));
    assert!(s.notify.current.is_none());
}

#[test]
fn notification_activation_opens_the_target_channel() {
    let mut s = State {
        location: LocationState {
            screen: Screen::Main,
            dms: vec![Channel {
                id: "7".into(),
                kind: 1,
                recipients: vec![demo_user("9", "Bob")],
                ..Default::default()
            }],
            ..Default::default()
        },
        guilds: vec![Guild {
            id: "100".into(),
            name: "Rune Club".into(),
            icon: None,
        }].into(),
        channels: HashMap::from([(
            "100".into(),
            vec![Channel {
                id: "22".into(),
                kind: 0,
                name: Some("random".into()),
                ..Default::default()
            }],
        )]).into(),
        ..State::default()
    };
    s.unread.set_unread("22");
    s.unread.set_mentioned("22");
    let mut tx = Tx::default();
    s.open_settings_page(SettingsPage::Notifications);
    s.open_notification("22", Some("100"), &mut tx);
    assert!(s.settings_page().is_none(), "the settings would cover the channel");
    assert_eq!(s.location.screen, Screen::Main);
    assert_eq!(s.location.guild.as_deref(), Some("100"));
    assert_eq!(s.location.channel.as_deref(), Some("22"));
    assert!(
        s.unread.is_unread("22") && s.unread.is_mentioned("22"),
        "read state waits for history and ack"
    );

    s.open_notification("7", None, &mut tx);
    assert_eq!(s.location.guild.as_deref(), Some(DMS));
    assert_eq!(s.location.channel.as_deref(), Some("7"));
}

#[test]
fn ready_seeds_unread_from_latest_ids_and_mentions() {
    let channel = |id: &str, latest: &str| Channel {
        id: id.into(),
        kind: 0,
        name: Some(id.into()),
        last_message_id: Some(latest.into()),
        ..Default::default()
    };
    let dm = Channel {
        id: "7".into(),
        kind: 1,
        last_message_id: Some("205".into()),
        ..Default::default()
    };
    let mut s = State {
        location: LocationState { channel: Some("20".into()), dms: vec![dm.clone()], ..Default::default() },
        channels: HashMap::from([(
            "100".into(),
            vec![
                channel("20", "15"),
                channel("22", "25"),
                channel("23", "27"),
            ],
        )]).into(),
        ..State::default()
    };
    let mut tx = Tx::default();
    s.apply(
        Event::Ready {
            private_channels: vec![dm],
            guild_channels: vec![],
            read_states: vec![
                ReadState {
                    channel_id: "20".into(),
                    last_message_id: Some("15".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
                ReadState {
                    channel_id: "22".into(),
                    last_message_id: Some("24".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
                ReadState {
                    channel_id: "23".into(),
                    last_message_id: Some("27".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
                ReadState {
                    channel_id: "7".into(),
                    last_message_id: Some("200".into()),
                    mention_count: Some(0),
                    ..Default::default()
                },
                ReadState {
                    channel_id: "24".into(),
                    mention_count: Some(2),
                    ..Default::default()
                },
            ],
        },
        &mut tx,
    );
    assert!(!s.channel_unread("20"));
    assert!(s.channel_unread("22"));
    assert!(!s.channel_unread("23"));
    assert!(s.dms_unread());
    assert!(s.channel_unread("24"));
    assert_eq!(s.unread.read_marker("22"), Some("24"));
}

#[test]
fn opened_channel_waits_for_history_then_acks_only_that_channel() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { guild: Some(DMS.into()), ..Default::default() },
        ..State::default()
    };
    s.unread.set_read("20", "1");
    s.unread.set_count("20", 1);
    s.unread.set_unread("20");
    s.unread.set_unread("22");
    let mut tx = Tx::default();
    s.open_channel("20", &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "20"));
    assert!(
        rx.try_recv().is_err(),
        "channel selection alone must not ack"
    );
    assert!(s.unread.is_unread("20"), "unread remains until ack succeeds");
    s.apply(
        Event::History {
            channel: "20".into(),
            messages: vec![msg("20", "9")],
        },
        &mut tx,
    );
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::Ack { channel, message }) if channel == "20" && message == "1")
    );
    s.apply(
        Event::Acked {
            channel: "20".into(),
            message: "1".into(),
        },
        &mut tx,
    );
    assert!(!s.unread.is_unread("20"));
    assert!(
        s.unread.is_unread("22"),
        "ack must not clear another channel"
    );
    assert_eq!(s.unread.read_marker("20"), Some("1"));
    assert!(s.unread.has_count("20") && s.unread.mention_count("20") == 0);
}

#[test]
fn live_message_newer_than_marker_marks_unread_and_failed_ack_keeps_it() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState {
            worker: Some(Handle { cmds, events }),
            me: Some(demo_user("1", "Ann")),
            ..Default::default()
        },
        location: LocationState { channel: Some("20".into()), ..Default::default() },
        ..State::default()
    };
    s.unread.set_read("22", "10");
    let mut tx = Tx::default();
    s.apply(
        Event::Message(Message {
            id: "9".into(),
            channel_id: "22".into(),
            author: demo_user("9", "Bob"),
            ..Default::default()
        }),
        &mut tx,
    );
    assert!(!s.unread.is_unread("22"));
    s.apply(
        Event::Message(Message {
            id: "11".into(),
            channel_id: "22".into(),
            author: demo_user("9", "Bob"),
            ..Default::default()
        }),
        &mut tx,
    );
    assert!(s.unread.is_unread("22"));
    s.open_channel("22", &mut tx);
    let _ = rx.try_recv();
    s.apply(
        Event::History {
            channel: "22".into(),
            messages: vec![Message {
                id: "11".into(),
                channel_id: "22".into(),
                author: demo_user("9", "Bob"),
                ..Default::default()
            }],
        },
        &mut tx,
    );
    let Ok(Cmd::Ack { message, .. }) = rx.try_recv() else {
        panic!("expected ack")
    };
    s.apply(
        Event::AckFailed {
            channel: "22".into(),
            message,
            error: "mock failure".into(),
        },
        &mut tx,
    );
    assert!(s.unread.is_unread("22"));
}

/// #general open with messages "100" to "139" loaded, as after its history arrived.
fn reading() -> (State, tokio::sync::mpsc::UnboundedReceiver<Cmd>) {
    let (mut s, mut rx) = rest::testing::state();
    s.composing.take_reply();
    s.timeline.messages.clear();
    s.location.channel = None;
    s.location.guild = Some("100".into());
    let mut tx = Tx::default();
    s.open_channel("20", &mut tx);
    s.apply(Event::Ready { private_channels: vec![], read_states: vec![], guild_channels: vec![] }, &mut tx);
    s.apply(Event::Members { guild: "100".into(), items: vec![] }, &mut tx);
    s.apply(Event::History { channel: "20".into(), messages: (100..140).map(numbered).collect() }, &mut tx);
    s.apply(Event::Acked { channel: "20".into(), message: "139".into() }, &mut tx);
    while rx.try_recv().is_ok() {}
    (s, rx)
}

#[test]
fn a_server_never_visited_opens_its_first_channel_and_asks_for_members() {
    let (mut s, mut rx) = rest::testing::state();
    let mut tx = Tx::default();
    s.navigation.clear_recents();
    s.guilds.clear_members();
    s.channels.remove("100");
    s.open_guild(DMS);
    s.visit_guild("100", &mut tx);
    assert_eq!(s.location.channel, None, "its channels haven't arrived");
    while rx.try_recv().is_ok() {}
    let channel = |id: &str, kind, position| Channel { id: id.into(), kind, position, ..Default::default() };
    let channels = vec![channel("41", 2, 0), channel("42", 0, 3), channel("43", 15, 1), channel("44", 0, 2)];
    s.apply(Event::GuildChannels { guild: "100".into(), channels }, &mut tx);
    assert_eq!(s.location.channel.as_deref(), Some("44"), "the first text channel, not voice or a forum");
    let asked = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>| {
        std::iter::from_fn(|| rx.try_recv().ok()).any(|c| matches!(c, Cmd::Members { channel, .. } if channel == "44"))
    };
    assert!(asked(&mut rx));
    s.open_guild(DMS);
    s.visit_guild("100", &mut tx);
    assert_eq!(s.location.channel.as_deref(), Some("44"));
    assert!(asked(&mut rx), "members never came, so they are asked for again");
}

#[test]
fn history_cache_protects_open_and_recent_channels_and_reloads_evicted_ones() {
    let (mut s, mut rx) = reading();
    let mut tx = Tx::default();
    s.open_channel("empty", &mut tx);
    s.apply(Event::History { channel: "empty".into(), messages: vec![] }, &mut tx);
    s.open_channel("20", &mut tx);
    for i in 0..HISTORY_CHANNELS * 2 {
        let channel = format!("other-{i}");
        s.apply(Event::History { channel, messages: vec![] }, &mut tx);
    }
    assert_eq!(s.timeline.messages.len(), HISTORY_CHANNELS);
    assert_eq!(s.timeline.messages["20"].len(), 40);
    let evicted = (0..HISTORY_CHANNELS * 2).map(|i| format!("other-{i}"))
        .find(|id| !s.timeline.messages.contains(id)).unwrap();
    while rx.try_recv().is_ok() {}
    s.open_channel("empty", &mut tx);
    s.open_channel(&evicted, &mut tx);
    let requests: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|cmd| {
        if let Cmd::OpenChannel(id) = cmd { Some(id) } else { None }
    }).collect();
    assert_eq!(requests, [evicted]);
}

#[test]
fn leaving_long_history_keeps_the_tail_and_allows_paging_again() {
    let (mut s, mut rx) = reading();
    let mut tx = Tx::default();
    for i in 140..301 { s.insert_message(numbered(i)); }
    s.timeline.exhausted.insert("20".into());
    s.open_channel("22", &mut tx);
    assert_eq!(s.timeline.messages["20"].len(), BACKGROUND_KEEP);
    s.insert_message(numbered(301));
    assert_eq!(s.timeline.messages["20"].last().unwrap().id, "301");
    while rx.try_recv().is_ok() {}
    s.open_channel("20", &mut tx);
    assert_eq!(fetches(&mut rx).0, 0);
    s.load_older();
    assert!(matches!(rx.try_recv(), Ok(Cmd::LoadOlder { before, .. }) if before == "202"));
}

#[test]
fn eviction_keeps_visible_images_and_allows_gifs_to_reload() {
    let (mut s, mut rx) = reading();
    s.assets.cache = Some(ImageCache::new(Arc::new(|| {})));
    let gif = "https://media.discordapp.net/attachments/1/2/loop.gif";
    let mut tx = Tx::default();
    assert!(s.assets.images.request(gif));
    s.apply(Event::Image { url: gif.into(), bytes: Some(demo_gif(2).into()) }, &mut tx);
    // 1 MiB each: the previews alone fill the 12 MiB media budget, so one more must go.
    let pixels: Arc<[u8]> = demo_png(512, 512, [0, 0, 0]).into();
    for i in 0..13 {
        let url = format!("preview-{i}");
        s.apply(Event::Image { url: url.clone(), bytes: Some(pixels.clone()) }, &mut tx);
        s.assets.images.get(&url).unwrap().wait().unwrap();
    }
    assert!(s.assets.images.over_budget());
    s.assets.images.trim(&["preview-0".into()]);
    assert!(!s.assets.images.over_budget());
    assert!(s.assets.images.get("preview-0").is_some());
    assert!(s.assets.images.get(gif).is_none());
    assert!(!s.assets.images.has_fallback(gif));
    assert!(!s.assets.images.has_control(gif));
    s.want_image(gif.into());
    assert!(matches!(rx.try_recv(), Ok(Cmd::FetchImage { url }) if url == gif));
}

#[test]
fn eviction_spares_the_channel_just_left_and_small_art() {
    let (mut s, _rx) = reading();
    s.assets.cache = Some(ImageCache::new(Arc::new(|| {})));
    let mut tx = Tx::default();
    let small: Arc<[u8]> = demo_png(1, 1, [0, 0, 0]).into();
    let pixels: Arc<[u8]> = demo_png(512, 512, [0, 0, 0]).into();
    let avatar = "https://cdn.discordapp.com/avatars/1/a.png";
    let left = "https://media.discordapp.net/attachments/1/2/left.png";
    let mut load = |s: &mut State, url: &str, bytes: &Arc<[u8]>| {
        s.apply(Event::Image { url: url.into(), bytes: Some(bytes.clone()) }, &mut tx);
        s.assets.images.get(url).unwrap().wait().unwrap();
    };
    load(&mut s, avatar, &small);
    load(&mut s, left, &pixels);
    // Downloaded first, but shown last before switching away: 11 of the 12 MiB media budget.
    for i in 0..10 {
        load(&mut s, &format!("old-{i}"), &pixels);
    }
    s.assets.images.trim(&[left.into()]);
    assert!(!s.assets.images.over_budget());
    for i in 0..4 {
        load(&mut s, &format!("new-{i}"), &pixels);
    }
    s.assets.images.trim(&["new-0".into()]);
    assert!(!s.assets.images.over_budget());
    assert!(s.assets.images.get(left).is_some());
    assert!(s.assets.images.get(avatar).is_some());
    assert!(s.assets.images.get("old-0").is_none());
    assert!(s.assets.images.get("new-3").is_some());
}

#[test]
fn windows_do_not_stay_on_the_software_renderer() {
    assert_ne!(RENDERER, rune::CpuFirst::Only, "every frame would be painted on the CPU");
}

#[test]
fn revisiting_a_recent_channel_fetches_neither_history_nor_images() {
    let (mut s, mut rx) = reading();
    s.assets.cache = Some(ImageCache::new(Arc::new(|| {})));
    let mut tx = Tx::default();
    // 1 MiB decoded each.
    let pixels: Arc<[u8]> = demo_png(512, 512, [0, 0, 0]).into();
    let pictured = |channel: &str, id: u32| Message {
        id: id.to_string(),
        attachments: vec![crate::model::Attachment {
            id: id.to_string(),
            filename: "shot.png".into(),
            url: format!("https://cdn.discordapp.com/attachments/{channel}/{id}/shot.png"),
            content_type: Some("image/png".into()),
            width: Some(400),
            height: Some(300),
            ..Default::default()
        }],
        ..msg(channel, "9")
    };
    // Opens a channel, shows all of it and answers every download.
    let mut show = |s: &mut State, channel: &str, page: Option<Vec<Message>>| {
        s.open_channel(channel, &mut tx);
        if let Some(messages) = page {
            s.apply(Event::History { channel: channel.into(), messages }, &mut tx);
        }
        let ids = s.current_messages().iter().map(|m| m.id.clone()).collect();
        s.note_visible(ids, false);
        let cmds: Vec<Cmd> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        for cmd in &cmds {
            if let Cmd::FetchImage { url } = cmd {
                s.apply(Event::Image { url: url.clone(), bytes: Some(pixels.clone()) }, &mut tx);
                s.assets.images.get(url).unwrap().wait().unwrap();
            }
        }
        cmds
    };
    show(&mut s, "20", Some((100..104).map(|i| pictured("20", i)).collect()));
    // Enough other channels' pictures to pass the 12 MiB media budget, only once all arrive.
    for c in 0..3u32 {
        let channel = format!("other-{c}");
        let page = (0..4).map(|i| pictured(&channel, 1000 + c * 100 + i)).collect();
        show(&mut s, &channel, Some(page));
    }
    assert!(s.assets.images.over_budget(), "the image budget was never passed");
    let cmds = show(&mut s, "20", None);
    let history = cmds.iter().filter(|c| matches!(c, Cmd::OpenChannel(_))).count();
    let images = cmds.iter().filter(|c| matches!(c, Cmd::FetchImage { .. })).count();
    assert_eq!((history, images), (0, 0), "switching back fetched history or images again");
}

fn numbered(id: u32) -> Message {
    Message { id: id.to_string(), ..msg("20", "9") }
}

fn acks(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|c| match c {
            Cmd::Ack { message, .. } => Some(message),
            _ => None,
        })
        .collect()
}

fn fetches(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> (usize, usize) {
    let cmds: Vec<Cmd> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    (
        cmds.iter().filter(|c| matches!(c, Cmd::OpenChannel(id) if id == "20")).count(),
        cmds.iter().filter(|c| matches!(c, Cmd::Members { .. })).count(),
    )
}

#[test]
fn a_channel_is_fetched_again_only_when_messages_may_be_missing() {
    let (mut s, mut rx) = reading();
    let mut tx = Tx::default();
    s.open_channel("20", &mut tx);
    assert_eq!(fetches(&mut rx), (0, 0), "the open channel again");
    s.open_channel("22", &mut tx);
    while rx.try_recv().is_ok() {}
    s.apply(Event::Message(numbered(140)), &mut tx);
    s.open_channel("20", &mut tx);
    assert_eq!(fetches(&mut rx), (0, 1), "live messages kept it current");

    s.open_channel("22", &mut tx);
    s.unread.note_latest("20", "150");
    while rx.try_recv().is_ok() {}
    s.open_channel("20", &mut tx);
    assert_eq!(fetches(&mut rx).0, 1, "a newer message is known only by its id");

    let (mut s, mut rx) = reading();
    s.jump_to_message("20", "50", Some("100"));
    let request = s.timeline.jump_request;
    s.apply(Event::Around { channel: "20".into(), message: "50".into(), request, messages: vec![numbered(50)] }, &mut tx);
    s.open_channel("22", &mut tx);
    s.apply(Event::Message(numbered(141)), &mut tx);
    while rx.try_recv().is_ok() {}
    s.open_channel("20", &mut tx);
    assert_eq!(fetches(&mut rx).0, 1, "a page around an old message is not the history");
    assert!(s.timeline.messages["20"].iter().all(|m| m.id != "50"));
}

#[test]
fn a_new_gateway_session_refetches_the_open_channel_without_hiding_a_gap() {
    let ready = || Event::Ready { private_channels: vec![], read_states: vec![], guild_channels: vec![] };
    let ids = |s: &State| (s.timeline.messages["20"][0].id.clone(), s.timeline.messages["20"].len());
    let mut tx = Tx::default();

    let (mut s, mut rx) = reading();
    // A resumed session replays what was missed.
    s.apply(Event::Online(false), &mut tx);
    s.apply(Event::Online(true), &mut tx);
    assert_eq!(fetches(&mut rx).0, 0);
    s.timeline.messages.replace("22".into(), vec![msg("22", "9")]);
    s.timeline.history_loaded.insert("22".into());
    s.apply(ready(), &mut tx);
    assert_eq!(fetches(&mut rx).0, 1);
    assert!(!s.timeline.history_loaded.contains("22") && !s.timeline.messages.contains("22"));
    s.apply(Event::History { channel: "20".into(), messages: (130..180).map(numbered).collect() }, &mut tx);
    assert_eq!(ids(&s), ("100".into(), 80), "the page reaches the loaded messages");

    s.apply(ready(), &mut tx);
    s.apply(Event::Message(numbered(260)), &mut tx);
    s.apply(Event::History { channel: "20".into(), messages: (200..250).map(numbered).collect() }, &mut tx);
    assert_eq!(ids(&s), ("200".into(), 51), "messages before a gap are dropped, live ones kept");
}

#[test]
fn a_burst_of_messages_is_acknowledged_once_and_again_after_the_answer() {
    let (mut s, mut rx) = reading();
    let mut tx = Tx::default();
    for id in 140..150 {
        s.apply(Event::Message(numbered(id)), &mut tx);
    }
    s.now += 0.5;
    s.ack_tick(&mut tx);
    assert!(acks(&mut rx).is_empty(), "still collecting");
    s.now += 1.0;
    s.ack_tick(&mut tx);
    assert_eq!(acks(&mut rx), ["149"]);
    for id in 150..160 {
        s.apply(Event::Message(numbered(id)), &mut tx);
        s.now += 2.0;
        s.ack_tick(&mut tx);
    }
    assert!(acks(&mut rx).is_empty(), "one at a time");
    s.apply(Event::Acked { channel: "20".into(), message: "149".into() }, &mut tx);
    assert_eq!(acks(&mut rx), ["159"]);

    s.apply(Event::AckFailed { channel: "20".into(), message: "159".into(), error: "no".into() }, &mut tx);
    s.now += 5.0;
    s.ack_tick(&mut tx);
    assert!(acks(&mut rx).is_empty(), "a failure isn't repeated by itself");
    s.apply(Event::Message(numbered(160)), &mut tx);
    s.open_channel("22", &mut tx);
    assert_eq!(acks(&mut rx), ["160"], "leaving reports what was seen");
}

#[test]
fn messages_stay_unread_while_the_window_is_in_the_background() {
    let (mut s, mut rx) = reading();
    let mut tx = Tx::default();
    s.window_focus(false);
    s.apply(Event::Message(numbered(140)), &mut tx);
    s.apply(Event::Message(numbered(141)), &mut tx);
    s.now += 5.0;
    s.ack_tick(&mut tx);
    assert!(acks(&mut rx).is_empty());
    s.window_focus(true);
    s.window_focus(true);
    assert_eq!(acks(&mut rx), ["141"]);
    s.apply(Event::Acked { channel: "20".into(), message: "141".into() }, &mut tx);

    // Marked unread by hand, with a receipt still waiting: neither may read it again.
    s.apply(Event::Message(numbered(142)), &mut tx);
    s.unread.set_manual("20");
    s.window_focus(false);
    s.window_focus(true);
    s.open_channel("22", &mut tx);
    assert!(acks(&mut rx).is_empty());
}

#[test]
fn a_forum_opened_again_soon_keeps_its_posts() {
    let (mut s, mut rx) = rest::testing::state();
    threads::forum::scene_forum(&mut s);
    s.set_channel(Some("20".into()));
    s.thread_tools.forget_forum_loads();
    let mut tx = Tx::default();
    let mut open = |s: &mut State| {
        s.open_channel("30", &mut tx);
        std::iter::from_fn(|| rx.try_recv().ok()).filter(|c| matches!(c, Cmd::OpenForum(_))).count()
    };
    assert_eq!(open(&mut s), 1);
    assert_eq!(open(&mut s), 0, "still on its way");
    s.apply(Event::ForumThreads { forum: "30".into(), threads: vec![] }, &mut Tx::default());
    assert_eq!(open(&mut s), 0);
    s.now += FORUM_KEEP;
    assert_eq!(open(&mut s), 1);
}

#[test]
fn only_pictures_on_screen_are_fetched() {
    let (mut s, mut rx) = reading();
    let picture = |id: &str| {
        serde_json::from_value::<crate::model::Attachment>(serde_json::json!({
            "id": id, "filename": "a.png", "content_type": "image/png", "width": 300, "height": 300,
            "url": format!("https://cdn.discordapp.com/attachments/{id}/a.png"),
            "proxy_url": format!("https://media.discordapp.net/attachments/{id}/a.png"),
        }))
        .unwrap()
    };
    s.timeline.messages.update_each("20", |m| m.attachments = vec![picture(&m.id)]);
    let asked = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>, part: &str| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|c| matches!(c, Cmd::FetchImage { url } if url.contains(part)))
            .count()
    };
    s.request_images();
    assert_eq!(asked(&mut rx, "/attachments/"), 0);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let shown = asked(&mut rx, "/attachments/");
    assert!((1..10).contains(&shown), "{shown} of 40");
    assert!(rt.state.timeline.visible_messages.contains("139") && !rt.state.timeline.visible_messages.contains("100"));

    // A visible message gaining a picture doesn't come into view again.
    rt.state.timeline.messages.edit("20", |list| list.last_mut().unwrap().attachments.push(picture("new")));
    rt.state.request_images();
    rt.state.request_images();
    assert_eq!(asked(&mut rx, "/attachments/new/"), 1);
}

#[test]
fn a_changed_avatar_on_screen_is_fetched() {
    let (mut s, mut rx) = reading();
    s.session.me.as_mut().unwrap().avatar = Some("one".into());
    let mut asked = |part: &str| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|c| matches!(c, Cmd::FetchImage { url } if url.contains(part)))
            .count()
    };
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    assert_eq!(asked("/one.png"), 1);
    rt.update(|s, _| s.session.me.as_mut().unwrap().avatar = Some("two".into()));
    settle(&mut rt);
    assert_eq!(asked("/two.png"), 1);
}

#[test]
fn the_window_reports_its_focus() {
    let (s, _rx) = reading();
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.window_focus(false);
    settle(&mut rt);
    assert!(rt.state.unread.window_unfocused);
    rt.window_focus(true);
    settle(&mut rt);
    assert!(!rt.state.unread.window_unfocused);
}

#[test]
fn unread_headless_scene_is_ready_seeded() {
    let mut s = State::default();
    scene_unread(&mut s);
    assert!(s.channel_unread("22") && s.channel_unread("7"));
    assert!(!s.channel_unread("23"));
    assert!(s.dms_unread());
}

#[test]
fn search_state_ignores_stale_and_out_of_scope_results() {
    let mut s = State {
        location: LocationState {
            guild: Some("100".into()),
            panel: Some(ChannelPanel::Search),
            ..Default::default()
        },
        ..State::default()
    };
    s.search.query_mut().text = "notes".into();
    s.search();
    let mut tx = Tx::default();
    s.apply(
        Event::SearchResults {
            target: worker::SearchTarget::Guild("100".into()),
            request: 0,
            messages: vec![msg("22", "9")],
            total: 1,
        },
        &mut tx,
    );
    assert!(s.search.results().is_none() && s.search.loading());
    s.apply(
        Event::SearchResults {
            target: worker::SearchTarget::Guild("101".into()),
            request: 1,
            messages: vec![msg("22", "9")],
            total: 1,
        },
        &mut tx,
    );
    assert!(s.search.results().is_none() && s.search.loading());
    s.apply(
        Event::SearchResults {
            target: worker::SearchTarget::Guild("100".into()),
            request: 1,
            messages: Vec::new(),
            total: 1,
        },
        &mut tx,
    );
    assert!(s.search.results().is_some_and(<[Message]>::is_empty));
    assert!(!s.search.loading());
    s.location.panel = None;
    s.search.cancel();
    s.apply(
        Event::SearchFailed {
            target: worker::SearchTarget::Guild("100".into()),
            request: 1,
            error: "old failure".into(),
        },
        &mut tx,
    );
    assert!(s.search.error().is_none());
}

#[test]
fn dm_search_is_scoped_to_current_conversation_and_ignores_stale_results() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState {
            guild: Some(DMS.into()),
            channel: Some("7".into()),
            dms: vec![
                Channel {
                    id: "7".into(),
                    kind: 1,
                    recipients: vec![demo_user("2", "Bob")],
                    ..Default::default()
                },
                Channel {
                    id: "8".into(),
                    kind: 3,
                    recipients: vec![demo_user("2", "Bob"), demo_user("3", "Cleo")],
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.open_search(&mut tx);
    assert_eq!(s.location.panel, Some(ChannelPanel::Search));
    assert_eq!(channel_label(&s, "7"), "@Bob");
    s.search.query_mut().text = "release notes".into();
    s.search();
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Search {
            target: worker::SearchTarget::Channel(channel),
            params,
            request: 2,
        }) if channel == "7" && params == "content=release%20notes"
    ));

    s.apply(
        Event::SearchResults {
            target: worker::SearchTarget::Channel("8".into()),
            request: 2,
            messages: vec![msg("8", "3")],
            total: 1,
        },
        &mut tx,
    );
    assert!(s.search.results().is_none() && s.search.loading());
    s.apply(
        Event::SearchResults {
            target: worker::SearchTarget::Channel("7".into()),
            request: 1,
            messages: vec![msg("7", "2")],
            total: 1,
        },
        &mut tx,
    );
    assert!(s.search.results().is_none() && s.search.loading());
    let hit = Message {
        id: "71".into(),
        channel_id: "7".into(),
        author: demo_user("2", "Bob"),
        content: "DM result".into(),
        ..Default::default()
    };
    s.apply(
        Event::SearchResults {
            target: worker::SearchTarget::Channel("7".into()),
            request: 2,
            messages: vec![hit],
            total: 1,
        },
        &mut tx,
    );
    assert_eq!(s.search.results().unwrap()[0].channel_id, "7");
    assert!(!s.search.loading());

    s.location.channel = Some("8".into());
    s.apply(
        Event::SearchFailed {
            target: worker::SearchTarget::Channel("7".into()),
            request: 2,
            error: "stale DM error".into(),
        },
        &mut tx,
    );
    assert!(s.search.results().is_some() && s.search.error().is_none());

    s.location.channel = Some("7".into());
    s.apply(
        Event::SearchFailed {
            target: worker::SearchTarget::Channel("7".into()),
            request: 2,
            error: "mock denied".into(),
        },
        &mut tx,
    );
    assert!(!s.search.loading() && s.search.error() == Some("mock denied"));
    s.jump_to_message("7", "71", Some(DMS));
    assert_eq!(s.location.guild.as_deref(), Some(DMS));
    assert_eq!(s.location.channel.as_deref(), Some("7"));
    assert_eq!(s.location.panel, None);
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::OpenAround { channel, message, .. }) if channel == "7" && message == "71"
    ));

    s.location.channel = Some("8".into());
    s.open_search(&mut tx);
    s.search.query_mut().text = "group context".into();
    s.search();
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Search {
            target: worker::SearchTarget::Channel(channel),
            params,
            ..
        }) if channel == "8" && params == "content=group%20context"
    ));
}

#[test]
fn dm_search_is_unavailable_without_an_open_dm_channel() {
    let mut s = State {
        location: LocationState { guild: Some(DMS.into()), ..Default::default() },
        ..State::default()
    };
    let mut tx = Tx::default();
    s.open_search(&mut tx);
    assert_eq!(s.location.panel, None);
    s.search.query_mut().text = "query".into();
    s.search();
    assert!(s.search.results().is_none() && s.search.error().is_none());
}

#[test]
fn pins_state_is_channel_scoped_and_empty_is_distinct_from_loading() {
    let mut s = State {
        location: LocationState {
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Pins),
            ..Default::default()
        },
        ..State::default()
    };
    let stale = s.pins.start_load();
    let request = s.pins.start_load();
    let mut tx = Tx::default();
    s.apply(
        Event::Pins {
            channel: "21".into(),
            request,
            messages: Vec::new(),
        },
        &mut tx,
    );
    assert!(s.pins.loading() && !s.pins.loaded());
    s.apply(
        Event::Pins {
            channel: "20".into(),
            request: stale,
            messages: Vec::new(),
        },
        &mut tx,
    );
    assert!(s.pins.loading() && !s.pins.loaded());
    s.apply(
        Event::Pins {
            channel: "20".into(),
            request,
            messages: Vec::new(),
        },
        &mut tx,
    );
    assert!(!s.pins.loading() && s.pins.loaded() && s.pins.list().is_empty());
}

#[test]
fn jumping_to_a_result_loads_around_the_target_and_rejects_stale_pages() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState {
            guild: Some("100".into()),
            channel: Some("20".into()),
            panel: Some(ChannelPanel::Search),
            ..Default::default()
        },
        channels: HashMap::from([(
            "100".into(),
            vec![Channel {
                id: "22".into(),
                kind: 0,
                ..Default::default()
            }],
        )]).into(),
        ..State::default()
    };
    s.jump_to_message("22", "13", Some("100"));
    assert_eq!(s.location.panel, None);
    assert_eq!(s.location.channel.as_deref(), Some("22"));
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::Members { guild, channel }) if guild == "100" && channel == "22")
    );
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::OpenAround { channel, message, .. }) if channel == "22" && message == "13")
    );
    let page = vec![
        Message {
            id: "12".into(),
            channel_id: "22".into(),
            ..msg("22", "9")
        },
        Message {
            id: "13".into(),
            channel_id: "22".into(),
            ..msg("22", "9")
        },
        Message {
            id: "14".into(),
            channel_id: "22".into(),
            ..msg("22", "9")
        },
    ];
    let current = s.timeline.jump_request;
    let mut tx = Tx::default();
    s.open_channel("22", &mut tx); // switching away invalidates even a same-channel late response
    s.apply(
        Event::Around {
            channel: "22".into(),
            message: "13".into(),
            request: current - 1,
            messages: page.clone(),
        },
        &mut tx,
    );
    s.apply(
        Event::Around {
            channel: "22".into(),
            message: "13".into(),
            request: current,
            messages: page.clone(),
        },
        &mut tx,
    );
    assert!(!s.timeline.messages.contains("22"));
    s.jump_to_message("22", "13", Some("100"));
    let current = s.timeline.jump_request;
    s.apply(
        Event::Around {
            channel: "22".into(),
            message: "13".into(),
            request: current,
            messages: page,
        },
        &mut tx,
    );
    assert_eq!(
        s.timeline.messages["22"]
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["12", "13", "14"]
    );
}

#[test]
fn forum_navigation_loads_threads_and_opens_read_only_history() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let forum = Channel {
        id: "30".into(),
        kind: 15,
        name: Some("help".into()),
        ..Default::default()
    };
    let thread = Channel {
        id: "31".into(),
        kind: 11,
        name: Some("Shader question".into()),
        parent_id: Some("30".into()),
        owner_id: Some("9".into()),
        message_count: Some(2),
        last_message_id: Some("32".into()),
        thread_metadata: Some(ThreadMetadata {
            locked: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState { guild: Some("100".into()), ..Default::default() },
        channels: HashMap::from([("100".into(), vec![forum])]).into(),
        ..State::default()
    };
    let mut tx = Tx::default();
    s.open_channel("30", &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::OpenForum(id)) if id == "30"));
    s.composing.draft_mut().text = "not sent".into();
    s.send_draft(&mut tx);
    assert!(rx.try_recv().is_err(), "forum channels are read-only");
    assert!(s.thread_tools.forum_loading("30"));
    s.apply(
        Event::ForumThreads {
            forum: "30".into(),
            threads: vec![thread.clone()],
        },
        &mut tx,
    );
    assert!(s.thread_tools.forum_loaded("30") && !s.thread_tools.forum_loading("30"));
    assert_eq!(s.thread_tools.active("30")[0].id, "31");

    s.apply(Event::Message(msg("31", "9")), &mut tx);
    assert!(s.unread.is_unread("31") && s.forum_has_unread("30"));
    s.open_channel("31", &mut tx);
    assert!(
        s.unread.is_unread("31"),
        "opening alone must not clear pending unread state"
    );
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::Members { guild, channel }) if guild == "100" && channel == "30")
    );
    assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "31"));
    let starter = Message {
        id: "31".into(),
        channel_id: "31".into(),
        author: demo_user("8", "Cleo"),
        ..Default::default()
    };
    s.apply(
        Event::History {
            channel: "31".into(),
            messages: vec![starter],
        },
        &mut tx,
    );
    assert!(
        s.unread.is_unread("31"),
        "unread remains until the read acknowledgement succeeds"
    );
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::Ack { channel, message }) if channel == "31" && message == "31")
    );
    assert_eq!(
        s.thread_tools.active("30")[0]
            .starter_author
            .as_ref()
            .map(User::display),
        Some("Cleo")
    );
    let mut owned = s.thread_tools.active("30")[0].clone();
    owned.owner_id = Some("9".into());
    s.thread_tools.upsert(owned);
    assert_eq!(thread_author(&s, &s.thread_tools.active("30")[0]), "Cleo");
    s.composing.draft_mut().text = "still not sent".into();
    s.send_draft(&mut tx);
    assert!(rx.try_recv().is_err(), "thread conversations are read-only");
    s.apply(
        Event::Acked {
            channel: "31".into(),
            message: "31".into(),
        },
        &mut tx,
    );
    assert!(!s.unread.is_unread("31"));

    s.apply(
        Event::ThreadDelete {
            id: "31".into(),
            parent: Some("30".into()),
        },
        &mut tx,
    );
    assert!(s.thread_tools.active("30").is_empty());
    assert_eq!(s.location.channel.as_deref(), Some("30"));
}

#[test]
fn thread_lifecycle_and_list_sync_replace_the_parent_list() {
    let mut s = State::default();
    let mut tx = Tx::default();
    let mk = |id: &str, title: &str| Channel {
        id: id.into(),
        kind: 11,
        name: Some(title.into()),
        parent_id: Some("30".into()),
        ..Default::default()
    };
    s.apply(Event::ThreadCreate(mk("31", "first")), &mut tx);
    s.apply(Event::ThreadCreate(mk("32", "second")), &mut tx);
    s.apply(
        Event::ThreadUpdate(Channel {
            thread_metadata: Some(ThreadMetadata {
                archived: true,
                ..Default::default()
            }),
            ..mk("32", "renamed")
        }),
        &mut tx,
    );
    assert_eq!(s.thread_tools.active("30").len(), 1);
    assert!(
        s.thread_tools.archived("30")
            .iter()
            .any(|t| t.title() == "renamed"
                && t.thread_metadata.as_ref().is_some_and(|m| m.archived))
    );
    s.apply(Event::ThreadUpdate(mk("32", "metadata retained")), &mut tx);
    assert!(
        s.thread_tools.archived("30")
            .iter()
            .any(|t| t.title() == "metadata retained"
                && t.thread_metadata.as_ref().is_some_and(|m| m.archived))
    );
    s.apply(
        Event::ThreadListSync {
            guild: "100".into(),
            channel_ids: Some(vec!["30".into()]),
            threads: vec![mk("33", "synced")],
        },
        &mut tx,
    );
    assert_eq!(
        s.thread_tools.active("30")
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        ["33"]
    );
    s.location.channel = Some("33".into());
    s.apply(
        Event::ThreadDelete {
            id: "33".into(),
            parent: None,
        },
        &mut tx,
    );
    assert!(s.thread_tools.active("30").is_empty());
    assert_eq!(s.location.channel.as_deref(), Some("30"));
}

#[test]
fn archived_threads_load_open_read_only_and_resolve_starter_author_first() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState { worker: Some(Handle { cmds, events }), ..Default::default() },
        location: LocationState {
            guild: Some("100".into()),
            channel: Some("30".into()),
            ..Default::default()
        },
        channels: HashMap::from([(
            "100".into(),
            vec![Channel {
                id: "30".into(),
                kind: 15,
                name: Some("help".into()),
                ..Default::default()
            }],
        )]).into(),
        ..State::default()
    };
    s.guilds.set_members(
        "100".into(),
            vec![MemberItem::Member {
                user: demo_user("9", "Owner fallback"),
                status: "online".into(),
            }],
    );
    let mut tx = Tx::default();
    s.open_archived_threads(&mut tx);
    assert_eq!(s.location.panel, Some(ChannelPanel::ArchivedThreads));
    let (call, request) = rest::testing::next_call(&mut rx).unwrap();
    assert_eq!(request.path, "/channels/30/threads/archived/public?limit=50");
    let old = serde_json::json!({"id": "33", "type": 11, "name": "Old shader question", "parent_id": "30", "owner_id": "9"});
    s.answer_call(call, Ok(serde_json::json!({"threads": [old], "has_more": false})), &mut tx);
    assert!(
        s.thread_tools.archived("30")[0]
            .thread_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.archived)
    );
    assert_eq!(
        thread_author(&s, &s.thread_tools.archived("30")[0]),
        "Owner fallback"
    );

    let mut resolved = s.thread_tools.archived("30")[0].clone();
    resolved.starter_author = Some(demo_user("10", "Starter author"));
    assert_eq!(thread_author(&s, &resolved), "Starter author");

    s.open_channel("33", &mut tx);
    assert_eq!(s.location.panel, None);
    assert!(s.is_read_only_channel());
    assert!(matches!(rx.try_recv(), Ok(Cmd::Members { channel, .. }) if channel == "30"));
    assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "33"));
    s.start_reply("33", &mut tx);
    s.composing.draft_mut().text = "cannot reply to archived thread".into();
    s.send_draft(&mut tx);
    assert!(rx.try_recv().is_err());

    s.location.channel = Some("20".into());
    s.channels.upsert("100", Channel {
        id: "20".into(),
        kind: 0,
        name: Some("general".into()),
        ..Default::default()
    });
}

#[test]
fn active_thread_replies_and_forum_post_creation_use_worker_commands() {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_ev_tx, events) = std::sync::mpsc::channel();
    let mut s = State {
        session: SessionState {
            worker: Some(Handle { cmds, events }),
            me: Some(demo_user("1", "Ann")),
            ..Default::default()
        },
        location: LocationState {
            guild: Some("100".into()),
            channel: Some("30".into()),
            ..Default::default()
        },
        channels: HashMap::from([(
            "100".into(),
            vec![Channel {
                id: "30".into(),
                kind: 15,
                name: Some("help".into()),
                ..Default::default()
            }],
        )]).into(),
        ..State::default()
    };
    let mut tx = Tx::default();
    s.start_forum_post();
    s.thread_tools.post_title_mut().text = "Shader question".into();
    s.thread_tools.post_body_mut().text = "How should I set up this shader?".into();
    s.submit_forum_post();
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::CreateForumPost { forum, title, content, .. })
            if forum == "30" && title == "Shader question" && content == "How should I set up this shader?"
    ));
    s.apply(
        Event::ForumPostCreated {
            forum: "30".into(),
            thread: Channel {
                id: "40".into(),
                kind: 11,
                name: Some("Shader question".into()),
                ..Default::default()
            },
        },
        &mut tx,
    );
    assert_eq!(s.location.channel.as_deref(), Some("40"));
    assert_eq!(
        s.thread_tools.active("30")[0]
            .starter_author
            .as_ref()
            .unwrap()
            .display(),
        "Ann"
    );
    assert!(matches!(rx.try_recv(), Ok(Cmd::Members { channel, .. }) if channel == "30"));
    assert!(matches!(rx.try_recv(), Ok(Cmd::OpenChannel(id)) if id == "40"));

    s.open_channel("30", &mut tx);
    assert!(matches!(rx.try_recv(), Ok(Cmd::OpenForum(id)) if id == "30"));
    s.start_forum_post();
    s.thread_tools.post_title_mut().text = "Another post".into();
    s.thread_tools.post_body_mut().text = "Keep this text on failure".into();
    s.submit_forum_post();
    assert!(matches!(rx.try_recv(), Ok(Cmd::CreateForumPost { .. })));
    s.apply(
        Event::ForumPostFailed {
            forum: "30".into(),
            error: "mock denied".into(),
        },
        &mut tx,
    );
    assert!(!s.thread_tools.post_sending() && s.thread_tools.writing_post());
    assert_eq!(s.thread_tools.post_body().text, "Keep this text on failure");
    assert!(
        s.thread_tools
            .post_error()
            .is_some_and(|error| error.contains("mock denied"))
    );

    let mut active = Channel {
        id: "41".into(),
        kind: 11,
        name: Some("Open discussion".into()),
        parent_id: Some("30".into()),
        ..Default::default()
    };
    s.thread_tools.upsert(active.clone());
    s.location.channel = Some("41".into());
    s.timeline.messages.replace(
        "41".into(),
        vec![Message {
            id: "42".into(),
            channel_id: "41".into(),
            author: demo_user("9", "Bob"),
            ..Default::default()
        }],
    );
    s.start_reply("42", &mut tx);
    s.composing.draft_mut().text = "A reply in the thread".into();
    s.send_draft(&mut tx);
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Send { channel, content, reply_to: Some(reply), .. })
            if channel == "41" && content == "A reply in the thread" && reply == "42"
    ));

    active.thread_metadata = Some(ThreadMetadata {
        locked: true,
        ..Default::default()
    });
    s.thread_tools.upsert(active);
    s.composing.draft_mut().text = "blocked".into();
    s.send_draft(&mut tx);
    assert!(rx.try_recv().is_err());
}

/// Discord's media proxy address for a linked file.
fn proxied(file: &str) -> String {
    format!("https://images-ext-1.discordapp.net/external/sig/https/example.com/{file}")
}

/// A pasted link as Discord delivers it: the bare message, then an unfurl update carrying
/// only `embeds`.
fn unfurled(url: &str, embeds: serde_json::Value) -> (State, Vec<String>) {
    let (cmds, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_, events) = std::sync::mpsc::channel();
    let mut s = State::default();
    scene_main(&mut s);
    s.composing.take_reply();
    s.timeline.messages.replace("20".into(), Vec::new());
    let mut tx = Tx::default();
    let mut m = msg("20", "9");
    m.content = url.into();
    s.apply(Event::Message(m), &mut tx);
    s.apply(
        Event::MessageUpdate {
            channel: "20".into(),
            id: "1".into(),
            content: None,
            edited: None,
            pinned: None,
            embeds: Some(serde_json::from_value(embeds).expect("embed payload")),
            flags: None,
            attachments: None,
        },
        &mut tx,
    );
    s.session.worker = Some(Handle { cmds, events });
    s.timeline.visible_messages.insert("1".into());
    s.request_images();
    let fetched = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|c| match c {
            Cmd::FetchImage { url } if url.contains("/external/") => Some(url),
            _ => None,
        })
        .collect();
    (s, fetched)
}

#[test]
fn link_previews_render_every_file_format() {
    use serde_json::json;
    const CONTROLS: [(&str, &str); 4] = [
        ("link", "Open image"),
        ("button", "Play GIF"),
        ("link", "Open video"),
        ("button", "Play video"),
    ];
    let still = |file: &str, format: &str, w: u32, h: u32| {
        format!("{}?format={format}&width={w}&height={h}", proxied(file))
    };
    // (link, embeds Discord sends for it, what is drawn, the picture fetched for it)
    let mut cases = Vec::new();
    for (file, format) in [
        ("a.png", "png"),
        ("a.jpg", "png"),
        ("a.jpeg", "png"),
        ("a.webp", "png"),
        ("a.avif", "png"),
        ("a.gif", "gif"),
    ] {
        let url = format!("https://example.com/{file}");
        let embeds = json!([{"type": "image", "url": url, "thumbnail":
            {"url": url, "proxy_url": proxied(file), "width": 640, "height": 480}}]);
        cases.push((
            url,
            embeds,
            Some(("link", "Open image".to_owned())),
            Some(still(file, format, 640, 480)),
        ));
    }
    for file in ["a.mp4", "a.webm", "a.mov"] {
        let url = format!("https://example.com/{file}");
        let embeds = json!([{"type": "video", "url": url, "video":
            {"url": url, "proxy_url": proxied(file), "width": 1280, "height": 720}}]);
        // Without a thumbnail the still is a frame rendered by the media proxy.
        cases.push((
            url,
            embeds,
            Some(("button", "Play video".to_owned())),
            Some(still(file, "jpg", 800, 450)),
        ));
    }
    for file in ["a.mp3", "a.ogg", "a.wav", "a.flac", "a.m4a"] {
        let url = format!("https://example.com/{file}");
        let embeds = json!([{"type": "audio", "url": url, "audio":
            {"url": url, "proxy_url": proxied(file)}}]);
        cases.push((url, embeds, Some(("button", format!("Play {file}"))), None));
    }
    // A Tenor GIF: a still thumbnail and an mp4 that loops.
    let tenor = "https://tenor.com/view/cat-gif-1".to_owned();
    cases.push((
        tenor.clone(),
        json!([{"type": "gifv", "url": tenor, "provider": {"name": "Tenor"},
            "thumbnail": {"url": "https://media.tenor.com/c.png", "proxy_url": proxied("c.png"), "width": 498, "height": 280},
            "video": {"url": "https://media.tenor.com/c.mp4", "proxy_url": proxied("c.mp4"), "width": 498, "height": 280}}]),
        Some(("button", "Play GIF".to_owned())),
        Some(still("c.png", "png", 498, 280)),
    ));
    // A page with its own video file.
    cases.push((
        "https://example.com/post".to_owned(),
        json!([{"type": "video", "url": "https://example.com/post", "title": "A post",
            "thumbnail": {"url": "https://example.com/p.jpg", "proxy_url": proxied("p.jpg"), "width": 1280, "height": 720},
            "video": {"url": "https://example.com/p.mp4", "proxy_url": proxied("p.mp4"), "width": 1280, "height": 720}}]),
        Some(("button", "Play video".to_owned())),
        Some(still("p.jpg", "png", 800, 450)),
    ));
    // YouTube: the video is a player page, not a file.
    cases.push((
        "https://www.youtube.com/watch?v=x".to_owned(),
        json!([{"type": "video", "url": "https://www.youtube.com/watch?v=x", "title": "Clip",
            "provider": {"name": "YouTube"}, "author": {"name": "Ann"},
            "thumbnail": {"url": "https://i.ytimg.com/x.jpg", "proxy_url": proxied("x.jpg"), "width": 1280, "height": 720},
            "video": {"url": "https://www.youtube.com/embed/x", "width": 1280, "height": 720}}]),
        Some(("link", "Open video".to_owned())),
        Some(still("x.jpg", "png", 800, 450)),
    ));
    // A web page: a card with a side thumbnail and no media controls.
    cases.push((
        "https://example.com/article".to_owned(),
        json!([{"type": "article", "url": "https://example.com/article", "title": "Article",
            "description": "Words", "thumbnail": {"url": "https://example.com/t.png", "proxy_url": proxied("t.png"), "width": 100, "height": 100}}]),
        Some(("link", "Article".to_owned())),
        Some(still("t.png", "png", 100, 100)),
    ));
    // Discord makes no preview for these; the link itself stays clickable.
    for file in ["a.pdf", "a.txt", "a.zip", "a.svg", "a.mkv"] {
        cases.push((format!("https://example.com/{file}"), json!([]), None, None));
    }

    for (url, embeds, drawn, fetched) in cases {
        let (s, stills) = unfurled(&url, embeds);
        assert_eq!(stills, fetched.into_iter().collect::<Vec<_>>(), "{url}");
        let mut rt = rune::Runtime::new(s, view, (1040.0, 900.0), rune::Env::new(true, 1.0));
        settle(&mut rt);
        assert!(
            rt.find_by_role("link", &url).is_ok(),
            "{url}: the message link"
        );
        if let Some((role, name)) = &drawn {
            assert!(
                rt.find_by_role(role, name).is_ok(),
                "{url}: no {role} {name:?}"
            );
        }
        for (role, name) in CONTROLS {
            if drawn
                .as_ref()
                .is_none_or(|d| (d.0, d.1.as_str()) != (role, name))
            {
                assert!(
                    rt.find_all_by_role(role, name).is_empty(),
                    "{url}: stray {name}"
                );
            }
        }
    }
}

#[test]
fn embedded_media_plays_in_place_and_stops_on_leaving() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut tx = Tx::default();
    let (video, audio, gif) = (proxied("a.mp4"), proxied("a.mp3"), proxied("c.mp4"));
    s.toggle_playback(&video, false);
    s.toggle_playback(&audio, true);
    assert!(s.assets.players.get(&video).unwrap().is_playing() && !s.assets.players.get(&video).unwrap().muted());
    assert!(s.assets.players.get(&audio).unwrap().is_playing());
    s.toggle_playback(&video, false);
    assert!(!s.assets.players.get(&video).unwrap().is_playing());

    s.toggle_gif("1", &gif);
    let player = &s.assets.players.get(&gif).unwrap();
    assert!(player.is_playing() && player.looping() && player.muted());
    s.toggle_gif("1", &gif);
    assert!(!s.assets.players.get(&gif).is_some(), "a second press puts the still back");
    s.toggle_gif("1", &gif);
    s.note_visible(HashSet::from(["1".into()]), false);
    assert!(s.assets.players.get(&gif).is_some());
    s.note_visible(HashSet::from(["2".into()]), false);
    assert!(!s.assets.players.get(&gif).is_some(), "scrolled away");
    assert!(s.assets.players.get(&audio).is_some(), "sound goes on");

    s.open_channel("22", &mut tx);
    assert!([&video, &audio].iter().all(|u| s.assets.players.get(u).is_none()));
}

#[test]
fn link_previews_survive_edits_and_the_send_race() {
    let mut s = State::default();
    let mut tx = Tx::default();
    let embed: Embed =
        serde_json::from_value(serde_json::json!({"type": "link", "title": "T"})).unwrap();
    // The send response lands first, then the gateway copy that already has the preview.
    let mut m = msg("20", "9");
    s.apply(Event::Message(m.clone()), &mut tx);
    m.embeds = vec![embed.clone()];
    s.apply(Event::Message(m), &mut tx);
    assert_eq!(s.timeline.messages["20"][0].embeds, std::slice::from_ref(&embed));
    let mut update = |s: &mut State, content: Option<&str>, embeds: Option<Vec<Embed>>| {
        s.apply(
            Event::MessageUpdate {
                channel: "20".into(),
                id: "1".into(),
                content: content.map(str::to_owned),
                edited: None,
                pinned: None,
                embeds,
                flags: None,
                attachments: None,
            },
            &mut tx,
        );
    };
    update(&mut s, Some("edited"), None);
    assert_eq!(s.timeline.messages["20"][0].embeds, std::slice::from_ref(&embed));
    // Suppressing previews sends an empty list.
    update(&mut s, None, Some(vec![]));
    assert!(s.timeline.messages["20"][0].embeds.is_empty());
}

#[test]
fn previews_from_icon_like_paths_keep_their_resolution() {
    let url = proxied("assets/icons/og.png?format=png&width=800&height=600");
    let mut s = State {
        assets: AssetsState { cache: Some(ImageCache::new(Arc::new(|| {}))), ..Default::default() },
        ..State::default()
    };
    s.apply(
        Event::Image {
            url: url.clone(),
            bytes: Some(demo_png(300, 300, [1, 2, 3]).into()),
        },
        &mut Tx::default(),
    );
    assert_eq!(s.assets.images.get(&url).unwrap().wait(), Ok([300, 300]));
}

#[test]
fn server_folders_group_the_rail_and_open_on_press() {
    let mut s = State::default();
    scene_main(&mut s);
    let guilds = s.guilds.list().to_vec();
    let mut tx = Tx::default();
    s.apply(
        Event::GuildFolders(vec![GuildFolder {
            id: Some(9),
            name: Some("Games".into()),
            color: Some(0x5865f2),
            guild_ids: vec!["102".into(), "101".into()],
        }]),
        &mut tx,
    );
    // The REST list arriving after the settings is arranged too.
    s.apply(Event::Guilds(guilds), &mut tx);
    let ids: Vec<&str> = s.guilds.list().iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["100", "102", "101"]);

    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    assert!(rt.find_by_role("button", "Rune Club, unread").is_ok());
    assert!(rt.find_by_role("button", "Folder Games").is_ok());
    assert!(
        rt.find_all_by_role("button", "Rust Lang").is_empty(),
        "closed"
    );
    rt.click("folder-9");
    settle(&mut rt);
    assert!(rt.find_by_role("button", "Game Night").is_ok());
    rt.click("guild-101");
    settle(&mut rt);
    assert_eq!(rt.state.location.guild.as_deref(), Some("101"));
    rt.click("folder-9");
    settle(&mut rt);
    assert!(
        rt.find_all_by_role("button", "Rust Lang").is_empty(),
        "closed again"
    );
}

#[test]
fn dialog_fits_a_narrow_window_and_returns_focus_after_dismissal() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (400.0, 380.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    for backdrop in [false, true] {
        rt.update(|_, tx| tx.focus("channel-more", true));
        settle(&mut rt);
        rt.update(|s, tx| {
            let field = dialog::Field::text("name", "Name", "general");
            s.open_dialog(dialog::Dialog::new("Edit channel", "Save", vec![field], |s, _, _| s.close_dialog()), tx);
        });
        settle(&mut rt);
        let [x, y, w, h] = rect_of(&rt, "dialog-card");
        assert!(x > 0.0 && y > 0.0 && x + w < 400.0 && y + h < 380.0, "{x} {y} {w} {h}");
        assert!(rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some("dialog-0")));
        if backdrop {
            rt.pointer_down(3.0, 3.0);
            rt.pointer_up(3.0, 3.0);
        } else {
            rt.update(|s, tx| assert!(s.on_key(&KeyEvent { key: Key::Escape, mods: Default::default() }, tx)));
        }
        settle(&mut rt);
        assert!(rt.state.overlays.dialog.is_none());
        assert!(rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some("channel-more")));
    }
}

#[test]
fn picker_switches_without_stacking_and_outside_press_reaches_the_draft() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    for (trigger, search) in [
        ("composer-gif", "gif-search-input"),
        ("composer-sticker", "sticker-search"),
        ("composer-emoji", "emoji-picker-search"),
    ] {
        rt.click(trigger);
        settle(&mut rt);
        let panels = usize::from(rt.state.composing.gifs.is_some())
            + usize::from(rt.state.sticker_picker_open())
            + usize::from(rt.state.composing.emoji_picker.is_some());
        assert_eq!(panels, 1, "{trigger}");
        assert!(rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some(search)), "{search}");
    }
    let [x, y, w, h] = rect_of(&rt, "composer");
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut rt);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(&mut rt);
    assert!(rt.state.composing.emoji_picker.is_none());
    assert!(rt.state.composing.draft().focused);
}

#[test]
fn narrow_window_gif_picker_keeps_search_and_all_tabs_visible() {
    let mut s = State::default();
    composing::gifs::scene_gif_picker(&mut s);
    let mut rt = rune::Runtime::new(s, view, (360.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let [left, top, width, height] = rect_of(&rt, "composer-picker");
    assert!(left >= 0.0 && left + width <= 360.0 && top >= 0.0 && top + height <= 700.0);
    for key in ["picker-gifs", "picker-stickers", "picker-emoji", "gif-search-input"] {
        let [x, y, w, h] = rect_of(&rt, key);
        assert!(w >= 44.0 && x >= left && x + w <= left + width && y >= top && y + h <= top + height, "{key}");
    }
    rt.update(|s, tx| assert!(s.on_key(&KeyEvent { key: Key::Escape, mods: Default::default() }, tx)));
    settle(&mut rt);
    assert!(!rt.state.composer_picker_open());
    assert!(rect_of(&rt, "composer")[2] > 0.0, "the message box returns on dismissal");
}

#[test]
fn picker_tooltip_waits_for_hover_and_dismisses_on_leave() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let [x, y, w, h] = rect_of(&rt, "composer-gif");
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.frame(0.01);
    assert!(rt.help_tooltip().is_none());
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.help_tooltip().map(|(text, _)| text), Some("GIFs"));
    rt.pointer_move(1.0, 1.0);
    settle(&mut rt);
    assert!(rt.help_tooltip().is_none());
}

#[test]
fn enter_in_sticker_search_focuses_a_choice_without_sending() {
    let mut s = State::default();
    content::scene_stickers(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| tx.focus("sticker-search", true));
    settle(&mut rt);
    rt.key(KeyEvent { key: Key::Enter, mods: Default::default() });
    settle(&mut rt);
    assert!(rt.state.sticker_picker_open());
    assert!(rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some("sticker-Wave")));
}

#[test]
fn menu_flyouts_flip_at_the_window_edges_and_preserve_keyboard_focus() {
    use menu::MenuItem;
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (900.0, 600.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| tx.focus("composer", false));
    settle(&mut rt);
    for (x, y) in [(1.0, 1.0), (899.0, 599.0)] {
        rt.update(|s, _| {
            let sub = MenuItem::sub("More", vec![MenuItem::new("Copy", |s, _| s.toast("Copied"))]);
            s.open_menu(rune::PointerPress { x, y }, vec![sub]);
        });
        settle(&mut rt);
        rt.click("menu-0");
        settle(&mut rt);
        let parent = rect_of(&rt, "menu-list");
        let child = rect_of(&rt, "menu-list-1");
        for [left, top, w, h] in [parent, child] {
            assert!(left >= 0.0 && top >= 0.0 && left + w <= 900.5 && top + h <= 600.5);
        }
        assert!(child[0] >= parent[0] + parent[2] || child[0] + child[2] <= parent[0], "{parent:?} {child:?}");
        rt.click("menu-1-0");
        settle(&mut rt);
        assert!(rt.state.overlays.menu.is_none());
        assert!(rt.state.composing.draft().focused);
    }
}

#[test]
fn picker_escape_returns_to_the_button_shortcut_or_reaction_opener() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    for opener in ["composer-gif", "composer-sticker", "composer-emoji", "composer", "reaction-picker-15"] {
        match opener {
            "composer" => rt.update(|s, tx| s.toggle_gif_picker(tx)),
            "reaction-picker-15" => rt.update(|s, tx| s.toggle_emoji_picker("15", tx)),
            _ => rt.click(opener),
        }
        settle(&mut rt);
        rt.update(|s, tx| assert!(s.on_key(&KeyEvent { key: Key::Escape, mods: Default::default() }, tx)));
        settle(&mut rt);
        let focused = rt.elements().into_iter().find(|e| e.focused).and_then(|e| e.key);
        assert_eq!(focused.as_deref(), Some(opener));
    }
}

#[test]
fn picker_tab_switches_keep_the_control_that_first_opened_it() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let escape = |rt: &mut rune::Runtime<State>| {
        rt.update(|s, tx| assert!(s.on_key(&KeyEvent { key: Key::Escape, mods: Default::default() }, tx)));
        settle(rt);
        rt.elements().into_iter().find(|e| e.focused).and_then(|e| e.key)
    };
    // Opened by its button, then moved through tabs, shortcuts and the other buttons.
    rt.click("composer-emoji");
    settle(&mut rt);
    for step in ["picker-gifs", "picker-stickers", "shortcut-emoji", "composer-gif", "shortcut-sticker"] {
        match step {
            "shortcut-emoji" => rt.update(|s, tx| s.show_emoji_picker(None, tx)),
            "shortcut-sticker" => rt.update(|s, tx| s.toggle_sticker_picker(tx)),
            _ => rt.click(step),
        }
        settle(&mut rt);
        assert!(rt.state.composer_picker_open(), "{step}");
    }
    assert!(rt.state.sticker_picker_open());
    assert_eq!(escape(&mut rt).as_deref(), Some("composer-emoji"));
    // Opened from the keyboard, it still goes back to the message box after a tab switch.
    rt.update(|s, tx| s.toggle_gif_picker(tx));
    settle(&mut rt);
    rt.click("picker-stickers");
    settle(&mut rt);
    rt.click("picker-emoji");
    settle(&mut rt);
    assert_eq!(escape(&mut rt).as_deref(), Some("composer"));
}

#[test]
fn the_footer_budget_shrinks_the_draft_before_the_timeline() {
    let line = body_style().line_px();
    let cap = COMPOSER_MAX_LINES as f32 * line + sc(24.0);
    let tall = shell::footer_budget(900.0, line);
    assert_eq!(tall.lines, COMPOSER_MAX_LINES);
    assert!((tall.composer - cap).abs() < 0.5, "{tall:?}");
    let short = shell::footer_budget(420.0, line);
    assert!(short.lines >= 1 && short.lines < COMPOSER_MAX_LINES, "{short:?}");
    assert!((short.composer - (short.lines as f32 * line + sc(24.0)).max(sc(44.0))).abs() < 0.5);
    assert!(short.extras < tall.extras);
    // Past the point where nothing fits, one line and two suggestions still show.
    let tiny = shell::footer_budget(100.0, line);
    assert_eq!(tiny.lines, 1);
    assert!(tiny.composer >= sc(44.0) && tiny.extras >= sc(80.0) - 0.01, "{tiny:?}");
}

#[test]
fn a_short_window_keeps_the_timeline_the_box_and_the_chosen_suggestion_in_view() {
    const SIZE: (f32, f32) = (1040.0, 520.0);
    let mut s = State::default();
    scenes::scene_composer_stack(&mut s);
    let mut rt = rune::Runtime::new(s, view, SIZE, rune::Env::new(true, 1.0));
    settle(&mut rt);

    let bar = rect_of(&rt, "composer-bar");
    assert!(bar[1] + bar[3] <= SIZE.1 + 0.5, "the box leaves the window: {bar:?}");
    // What opens above the box starts below the least of the timeline.
    let top = ["reply-cancel", "upload-files", "hints"]
        .iter()
        .map(|key| rect_of(&rt, key)[1])
        .fold(f32::MAX, f32::min);
    assert!(top >= sc(48.0 + 1.0 + 96.0) - sc(4.0) - 0.5, "the footer covers the timeline from {top}");
    let hints = rect_of(&rt, "hints");
    assert!(hints[1] + hints[3] <= bar[1] + 0.5, "{hints:?} over {bar:?}");

    // Walking the suggestions scrolls the chosen one into the list.
    let count = rt.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("hint-"))).count();
    assert!(count > 1);
    for _ in 1..count {
        rt.update(|s, tx| {
            assert!(s.on_key(&KeyEvent { key: Key::Down, mods: Default::default() }, tx));
        });
        settle(&mut rt);
    }
    let hints = rect_of(&rt, "hints");
    let last = rect_of(&rt, &format!("hint-{}", count - 1));
    assert!(
        last[1] >= hints[1] - 0.5 && last[1] + last[3] <= hints[1] + hints[3] + 0.5,
        "hint-{} at {last:?} outside {hints:?}",
        count - 1
    );
    let bar = rect_of(&rt, "composer-bar");
    assert!(bar[1] + bar[3] <= SIZE.1 + 0.5);
}

#[test]
fn dragged_files_say_whether_they_can_be_attached_under_the_box() {
    let mut s = State::default();
    scene_main(&mut s);
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let before = rect_of(&rt, "composer-bar");
    let paths: Vec<std::path::PathBuf> = vec!["/scene/a.png".into(), "/scene/b.txt".into()];

    rt.drag_files(paths.clone(), Some((600.0, 300.0)));
    settle(&mut rt);
    assert_eq!(rt.state.composing.file_drag, Some(composing::FileDrag::Accepted { files: 2 }));
    // The feedback takes the status line's place: the box and the timeline above it stay put.
    let (bar, note) = (rect_of(&rt, "composer-bar"), rect_of(&rt, "drop-feedback"));
    assert!((bar[1] - before[1]).abs() < 0.5 && (bar[3] - before[3]).abs() < 0.5, "{bar:?} moved from {before:?}");
    assert!(note[1] >= bar[1] + bar[3] - 0.5, "{note:?} over {bar:?}");
    rt.drag_files_leave();
    settle(&mut rt);
    assert_eq!(rt.state.composing.file_drag, None);
    assert!(rt.elements().iter().all(|e| e.key.as_deref() != Some("drop-feedback")));

    // A panel beside the chat leaves the box usable; one in its place doesn't.
    for (width, drag) in [(1040.0, composing::FileDrag::Accepted { files: 2 }), (800.0, composing::FileDrag::Rejected)] {
        let mut rt = window(scene_main, width, 700.0);
        rt.update(|s, _| s.show_panel(ChannelPanel::Pins));
        settle(&mut rt);
        rt.drag_files(paths.clone(), Some((600.0, 300.0)));
        settle(&mut rt);
        assert_eq!(rt.state.composing.file_drag, Some(drag), "{width}");
        let note = rect_of(&rt, "drop-feedback");
        assert!(note[3] > 0.0 && note[1] + note[3] <= 700.5);
        if drag == composing::FileDrag::Rejected {
            rt.drop_files(paths.clone(), Some((600.0, 300.0)));
            settle(&mut rt);
            assert!(rt.state.composing.attachments().is_empty());
        }
    }

    // While files upload nothing more can be attached: the drag is refused, and so is the drop.
    let files = rt.state.composing.attachments().len();
    rt.state.composing.attach(|id| PendingAttachment {
        id,
        source: FileSource::Path("/scene/c.bin".into()),
        name: "c.bin".into(),
        size: Some(1),
        content_type: "application/octet-stream".into(),
        loading: false,
        error: None,
        preview: None,
    });
    rt.state.composing.sending("1".into(), true);
    assert!(!rt.state.can_attach());
    rt.drag_files(paths.clone(), Some((600.0, 300.0)));
    settle(&mut rt);
    assert_eq!(rt.state.composing.file_drag, Some(composing::FileDrag::Rejected));
    assert!(rect_of(&rt, "drop-feedback")[3] > 0.0);
    rt.drop_files(paths, Some((600.0, 300.0)));
    settle(&mut rt);
    assert_eq!(rt.state.composing.file_drag, None);
    assert_eq!(rt.state.composing.attachments().len(), files + 1);
}

/// Every way the window can look, and whether the open channel's messages show in it.
#[test]
fn alerts_show_once_on_every_screen_and_only_a_visible_chat_is_in_view() {
    fn titled(s: &mut State) {
        scene_main(s);
        s.open_page("Page", |_, _| el());
    }
    fn pins(s: &mut State) {
        scene_main(s);
        s.show_panel(ChannelPanel::Pins);
    }
    let screens: [(&str, fn(&mut State), f32, bool); 10] = [
        ("chat", scene_main, 1040.0, true),
        ("panel beside the chat", pins, 1280.0, true),
        ("panel in its place", pins, 800.0, false),
        ("friends", scene_friends, 1040.0, false),
        ("call", video::scene_call, 1280.0, false),
        ("full screen call", video::scene_full, 1280.0, false),
        ("private call above the chat", video::scene_dm_call, 1280.0, true),
        ("settings", scene_settings, 1040.0, false),
        ("titled page", titled, 1040.0, false),
        ("age question", servers::access::scene_age_gate, 1040.0, false),
    ];
    let mut alerts = State::default();
    scene_notifications(&mut alerts);
    for (name, scene, width, seen) in screens {
        let (mut rt, _rx) = call_window(scene, (width, 800.0));
        rt.state.notify.current = alerts.notify.current.clone();
        rt.state.overlays.notice = Some("Something failed".into());
        settle(&mut rt);
        for key in ["notice", "incoming-notification"] {
            let found: Vec<_> = rt.elements().into_iter().filter(|e| !e.exiting && e.key.as_deref() == Some(key)).map(|e| e.rect).collect();
            assert!(matches!(found[..], [[_, y, w, h]] if w > 0.0 && h > 0.0 && y >= 0.0 && y + h <= 800.5), "{key} on {name}: {found:?}");
        }
        let in_view = rt.state.location.channel.clone().is_some_and(|c| rt.state.in_view(&c));
        assert_eq!(in_view, seen, "{name}");
    }
}

/// Frames for `seconds`, without finishing what moves.
fn run(rt: &mut rune::Runtime<State>, seconds: f64) {
    for _ in 0..(seconds * 60.0).ceil() as usize {
        rt.frame(1.0 / 60.0);
    }
}

fn type_in(rt: &mut rune::Runtime<State>, letter: &str) {
    rt.key(KeyEvent { key: Key::Text(letter.into()), mods: Default::default() });
    rt.frame(1.0 / 60.0);
}

/// Escape as the window hears it, and the one frame after.
fn escape(rt: &mut rune::Runtime<State>) {
    rt.update(|s, tx| {
        s.on_key(&KeyEvent { key: Key::Escape, mods: Default::default() }, tx);
    });
    rt.frame(1.0 / 60.0);
}

fn closing(rt: &rune::Runtime<State>, key: &str) -> bool {
    rt.elements().iter().any(|e| e.exiting && e.key.as_deref() == Some(key))
}

fn middle(rt: &rune::Runtime<State>, key: &str) -> (f32, f32) {
    let [x, y, w, h] = rect_of(rt, key);
    (x + w / 2.0, y + h / 2.0)
}

/// A click where `key` is now, with whatever is moving left as it is.
fn click_now(rt: &mut rune::Runtime<State>, key: &str) {
    let (x, y) = middle(rt, key);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn rename_dialog(s: &mut State, tx: &mut Tx) {
    s.open_dialog(dialog::Dialog::new("Edit channel", "Save", vec![dialog::Field::text("name", "Name", "")], |_, _, _| {}), tx);
}

#[test]
fn a_dialog_takes_what_is_typed_while_it_opens_and_the_draft_what_is_typed_while_it_closes() {
    let mut rt = window(scene_main, 1040.0, 700.0);
    rt.update(|_, tx| tx.focus("composer", false));
    settle(&mut rt);
    let draft = rt.state.composing.draft().text.clone();
    rt.update(rename_dialog);
    rt.frame(1.0 / 60.0);
    type_in(&mut rt, "a");
    type_in(&mut rt, "b");
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("dialog") && e.opacity < 1.0), "it is still fading in");
    let dialog::FieldKind::Text(name) = &rt.state.overlays.dialog.as_ref().unwrap().fields[0].kind else { panic!() };
    assert_eq!(name.text, "ab");
    assert_eq!(rt.state.composing.draft().text, draft);
    escape(&mut rt);
    assert!(rt.state.overlays.dialog.is_none() && closing(&rt, "dialog"));
    type_in(&mut rt, "z");
    assert_eq!(rt.state.composing.draft().text.len(), draft.len() + 1, "{}", rt.state.composing.draft().text);
}

#[test]
fn escape_twice_closes_the_dialog_and_then_the_page_under_it() {
    let mut rt = window(scene_settings, 1040.0, 700.0);
    rt.update(rename_dialog);
    settle(&mut rt);
    escape(&mut rt);
    assert!(rt.state.overlays.dialog.is_none() && rt.state.settings_page().is_some());
    escape(&mut rt);
    assert!(rt.state.settings_page().is_none() && closing(&rt, "page"));
    // Opened again before it is gone, it is there to be used.
    rt.update(|s, _| s.open_user_settings());
    run(&mut rt, 0.5);
    assert!(shows(&rt, "page") && !closing(&rt, "page"));
    click_now(&mut rt, "settings-page-accessibility");
    assert_eq!(rt.state.settings_page(), Some(SettingsPage::Accessibility));
}

#[test]
fn a_click_during_a_closing_dialog_reaches_what_is_under_it() {
    let mut rt = window(scene_main, 1040.0, 700.0);
    rt.update(rename_dialog);
    settle(&mut rt);
    escape(&mut rt);
    assert!(closing(&rt, "dialog"));
    click_now(&mut rt, "chan-22");
    assert_eq!(rt.state.location.channel.as_deref(), Some("22"));
}

#[test]
fn menus_open_and_close_at_once() {
    let mut rt = window(scene_main, 1040.0, 700.0);
    rt.update(|s, _| s.open_menu(rune::PointerPress { x: 400.0, y: 300.0 }, s.channel_menu("22")));
    rt.frame(1.0 / 60.0);
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("menu") && e.opacity == 1.0));
    escape(&mut rt);
    assert!(!closing(&rt, "menu") && !shows(&rt, "menu"));
}

#[test]
fn switching_channels_quickly_leaves_only_the_last_one() {
    let mut rt = window(scene_main, 1040.0, 700.0);
    for id in ["22", "20", "23"] {
        click_now(&mut rt, &format!("chan-{id}"));
    }
    assert_eq!(rt.state.location.channel.as_deref(), Some("23"));
    let lists: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key)
        .filter(|k| (k.starts_with("messages-") || k.starts_with("no-messages-")) && !k.ends_with("-scroll-area"))
        .collect();
    assert!(matches!(&lists[..], [only] if only.ends_with("-23")), "{lists:?}");
}

#[test]
fn controls_answer_the_pointer_and_the_press_and_letting_go_elsewhere_does_nothing() {
    let mut rt = window(scene_main, 1040.0, 700.0);
    let fill = |rt: &rune::Runtime<State>, key: &str| {
        let e = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)).unwrap();
        e.effective_fill.map(|c| c.hex())
    };
    for key in ["chan-20", "chan-22", "settings", "composer-gif", "composer-emoji", "nav-back", "inbox-open"] {
        rt.pointer_move(1.0, 1.0);
        run(&mut rt, 1.0);
        let rest = fill(&rt, key);
        let (x, y) = middle(&rt, key);
        rt.pointer_move(x, y);
        run(&mut rt, 1.0);
        let pointed = fill(&rt, key);
        if key == "chan-20" {
            assert_eq!(rest, pointed, "the open channel stays filled");
        } else {
            assert_ne!(rest, pointed, "{key} under the pointer");
        }
        rt.pointer_down(x, y);
        run(&mut rt, 0.5);
        assert_ne!(fill(&rt, key), pointed, "{key} held");
        rt.pointer_move(1.0, 1.0);
        rt.pointer_up(1.0, 1.0);
        run(&mut rt, 1.0);
        assert_eq!(fill(&rt, key), rest, "{key} let go");
    }
    assert_eq!(rt.state.location.channel.as_deref(), Some("20"));
    assert!(rt.state.overlays.pages.is_empty() && !rt.state.composer_picker_open());
}

#[test]
fn a_waiting_dialog_dims_its_button() {
    let rt = window(scene_dialog_busy, 1040.0, 700.0);
    let button = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
    assert!(button("dialog-submit").disabled && button("dialog-submit").layer_opacity < 1.0);
    assert!(!button("dialog-cancel").disabled && button("dialog-cancel").layer_opacity == 1.0);
}

#[test]
fn the_chat_keeps_its_scroll_bar_and_side_lists_show_theirs_under_the_pointer() {
    let mut rt = window(scene_scroll_bars, 1280.0, 800.0);
    let part = |rt: &rune::Runtime<State>, area: &str, key: &str| {
        let area = format!("{area}-scroll-area/");
        rt.elements().into_iter().find(|e| e.path.contains(&area) && e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{area} {key}"))
    };
    rt.pointer_move(1.0, 1.0);
    run(&mut rt, 2.0);
    assert_eq!(part(&rt, "messages-20", "scroll-bar").opacity, 1.0);
    assert_eq!(part(&rt, "member-list", "scroll-bar").opacity, 0.0);
    let rows = rect_of(&rt, "member-rows");
    let (x, y) = middle(&rt, "member-list");
    rt.pointer_move(x, y);
    run(&mut rt, 0.5);
    assert!(part(&rt, "member-list", "scroll-bar").opacity > 0.9);
    assert_eq!(rect_of(&rt, "member-rows"), rows, "the rows keep their place");
    rt.pointer_move(1.0, 1.0);
    run(&mut rt, 2.0);
    assert_eq!(part(&rt, "member-list", "scroll-bar").opacity, 0.0);

    let newest = rt.state.current_messages().last().unwrap().id.clone();
    assert!(rt.state.timeline.visible_messages.contains(&newest));
    let [x, y, w, h] = part(&rt, "messages-20", "thumb").rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    run(&mut rt, 0.2);
    rt.pointer_down(x, y);
    for step in 1..=10 {
        rt.pointer_move(x, y - 20.0 * step as f32);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x, y - 200.0);
    run(&mut rt, 0.2);
    assert!(!rt.state.timeline.visible_messages.contains(&newest), "dragging the thumb scrolls back");
    rt.wheel(x, y - 200.0, -100_000.0);
    run(&mut rt, 0.5);
    assert!(rt.state.timeline.visible_messages.contains(&newest), "a wheel over the bar scrolls the chat");
}

#[test]
fn placeholders_keep_the_chat_and_the_members_where_they_will_be() {
    let (mut s, _rx) = rest::testing::state();
    s.composing.take_reply();
    let (messages, members) = (s.timeline.messages.take("20"), s.guilds.members("100").cloned().unwrap());
    s.forget_history("20");
    s.guilds.clear_members();
    let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let before = ["composer", "member-list", "channel-list"].map(|key| rect_of(&rt, key));
    for words in ["Loading messages…", "Loading members…"] {
        assert!(rt.elements().iter().any(|e| e.label.as_deref() == Some(words)), "{words}");
    }
    let first = |rt: &rune::Runtime<State>, part: &str, words: fn(&str) -> bool| {
        let all = rt.elements();
        let e = all.iter().find(|e| e.path.contains(part) && e.label.as_deref().is_some_and(words)).unwrap();
        e.rect[1]
    };
    let waiting = first(&rt, "member-list", |l| l == "Loading members…");
    rt.update(|s, _| {
        s.timeline.messages.replace("20".into(), messages);
        s.guilds.set_members("100".into(), members);
    });
    settle(&mut rt);
    assert_eq!(["composer", "member-list", "channel-list"].map(|key| rect_of(&rt, key)), before);
    assert!(shows(&rt, "msg-15") && shows(&rt, "member-rows"));
    let there = first(&rt, "member-rows", |l| l.starts_with("View "));
    assert!((waiting - there).abs() < 0.5, "the first member moves from {waiting} to {there}");
}

/// How light `path` is drawn, over everything that holds it, and what else of it shows: its place,
/// borders, words and opacity, and the fills of its parts.
fn look(rt: &rune::Runtime<State>, path: &str) -> Option<(f64, Vec<String>)> {
    let parts = |c: Color| {
        let hex = c.hex();
        [1, 3, 5, 7].map(|i| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0)
    };
    let all: Vec<_> = rt.elements().into_iter().filter(|e| !e.exiting).collect();
    all.iter().find(|e| e.path == path)?;
    let inside = |outer: &str, inner: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    let mut holders: Vec<_> = all.iter().filter(|e| inside(&e.path, path)).collect();
    holders.sort_by_key(|e| e.path.len());
    let mut drawn = [0.0; 3];
    for c in holders.iter().filter_map(|e| e.effective_fill) {
        let [r, g, b, a] = parts(c);
        for (under, over) in drawn.iter_mut().zip([r, g, b]) {
            *under += (over - *under) * a;
        }
    }
    let [r, g, b] = drawn.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    // The pill beside a server's picture answers for it.
    let scope = if path.contains("/guild-") { path.rsplitn(3, '/').last().unwrap() } else { path };
    let rest = all.iter().filter(|e| inside(scope, &e.path));
    let rest = rest.map(|e| {
        let fill = e.effective_fill.filter(|_| e.path != path);
        format!("{:.1?} {:?} {:?} {:?} {:.2}", e.rect, fill.map(Color::hex), e.border_color.map(Color::hex), e.text_color.map(Color::hex), e.opacity)
    });
    Some((0.2126 * r + 0.7152 * g + 0.0722 * b, rest.collect()))
}

/// The controls past the window's edges that no scrolling brings in, and what meets that shouldn't:
/// controls over each other, cut off ones, and words that don't fit their control. The latter are
/// by their place in the tree, as some of it is meant: a menu lies over what is under it. What is
/// transparent until pointed at, like a message's toolbar, meets nothing, nor does what scrolls
/// clear of a bar floating over it.
fn misplaced(rt: &rune::Runtime<State>, (width, height): (f32, f32)) -> (Vec<String>, HashMap<String, String>) {
    const CONTROLS: [&str; 11] = ["button", "tab", "menuitem", "option", "switch", "checkbox", "radio", "combobox", "textbox", "searchbox", "slider"];
    let all = rt.elements();
    let what = |i: usize| {
        let e = &all[i];
        format!("{} {:?} at {:?}", e.key.as_deref().unwrap_or(&e.path), e.label.as_deref().or(e.text.as_deref()).unwrap_or_default(), e.rect)
    };
    // Each control with everything that holds it, from the window down to itself.
    let controls: Vec<(usize, Vec<usize>)> = (0..all.len())
        .filter(|&i| CONTROLS.contains(&all[i].role) && !all[i].exiting && all[i].rect[2] >= 1.0 && all[i].rect[3] >= 1.0)
        .map(|i| {
            let mut line: Vec<usize> = std::iter::successors(Some(i), |&i| all[i].parent).collect();
            line.reverse();
            (i, line)
        })
        .collect();
    // Whether what scrolls in `line`, below the first `shared` holders, can leave the place of `over`.
    let clears = |line: &[usize], shared: usize, over: usize| {
        let (one, holders) = line.split_last().unwrap();
        let Some(&port) = holders[shared..].iter().find(|&&i| all[i].scroll_axes[1]) else { return false };
        let span = |i: usize| (all[i].rect[1], all[i].rect[1] + all[i].rect[3]);
        let inside = (0..all.len()).filter(|&i| std::iter::successors(all[i].parent, |&up| all[up].parent).any(|up| up == port));
        let (first, last) = inside.map(span).fold(span(port), |(top, bottom), (y, end)| (top.min(y), bottom.max(end)));
        let ((top, bottom), (y, end), (over_top, over_bottom)) = (span(port), span(*one), span(over));
        let up = end - over_top <= last - bottom + 0.5 && over_top - (end - y) >= top - 0.5;
        let down = over_bottom - y <= top - first + 0.5 && over_bottom + (end - y) <= bottom + 0.5;
        up || down
    };
    let (mut outside, mut meeting) = (Vec::new(), HashMap::new());
    for (n, (a, line)) in controls.iter().enumerate() {
        let (e, holders) = (&all[*a], &line[..line.len() - 1]);
        let [x, y, w, h] = e.rect;
        let scrolls = |axis: usize| holders.iter().any(|&up| all[up].scroll_axes[axis]);
        let (fixed_x, fixed_y) = (!scrolls(0), !scrolls(1));
        if fixed_x && (x < -0.5 || x + w > width + 0.5) || fixed_y && (y < -0.5 || y + h > height + 0.5) {
            outside.push(format!("outside the window: {}", what(*a)));
        } else if fixed_x && fixed_y && (e.visible[2] < w - 1.0 || e.visible[3] < h - 1.0) {
            meeting.insert(format!("cut {}", e.path), format!("cut off: {}", what(*a)));
        }
        if e.inert || e.opacity < 0.01 {
            continue;
        }
        let [ax, ay, aw, ah] = e.visible;
        for (b, other) in &controls[n + 1..] {
            let [bx, by, bw, bh] = all[*b].visible;
            let apart = (ax + aw).min(bx + bw) - ax.max(bx) <= 1.0 || (ay + ah).min(by + bh) - ay.max(by) <= 1.0;
            if apart || all[*b].inert || all[*b].opacity < 0.01 {
                continue;
            }
            let shared = line.iter().zip(other).take_while(|(one, two)| one == two).count();
            // Otherwise one is inside the other.
            if let (Some(&one), Some(&two)) = (line.get(shared), other.get(shared)) {
                if clears(line, shared, *b) || clears(other, shared, *a) {
                    continue;
                }
                meeting.entry(format!("{} over {}", all[one].path, all[two].path)).or_insert_with(|| format!("over each other: {} and {}", what(*a), what(*b)));
            }
        }
    }
    for e in all.iter().filter(|e| e.text.is_some() && !e.exiting && !CONTROLS.contains(&e.role)) {
        let Some(holder) = std::iter::successors(e.parent, |&i| all[i].parent).find(|&i| CONTROLS.contains(&all[i].role)) else { continue };
        let ([x, _, w, _], [hx, _, hw, _]) = (e.rect, all[holder].rect);
        let spills = !e.wrap && !e.truncate && e.text_size.is_some_and(|size| size[0] > w + 1.0);
        if spills || x < hx - 1.0 || x + w > hx + hw + 1.0 {
            meeting.insert(format!("words in {}", all[holder].path), format!("words past their control: {:?} in {}", e.text.as_deref().unwrap_or_default(), what(holder)));
        }
    }
    (outside, meeting)
}

#[test]
fn every_scene_fits_its_window_in_the_longest_language() {
    const SIZES: [(f32, f32); 2] = [(1280.0, 800.0), (360.0, 700.0)];
    let language = i18n::longest();
    assert_ne!(language, "en");
    let look = |scene: fn(&mut State), size: (f32, f32)| {
        crate::config::set(Config::default());
        misplaced(&window(scene, size.0, size.1), size)
    };
    // What meets in the chat does so in most scenes, so these needn't be drawn in English too.
    let chat = SIZES.map(|size| look(scene_main, size).1);
    // Those zoomed in choose a language themselves.
    let scenes: Vec<_> = SCENES.iter().filter(|(name, _)| !name.starts_with("zoomed")).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut faults = Vec::new();
        while let Some((name, scene)) = scenes.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            for (size, chat) in SIZES.into_iter().zip(&chat) {
                let (outside, mut meeting) = i18n::in_language(language, || look(*scene, size));
                meeting.retain(|place, _| !chat.contains_key(place));
                if !meeting.is_empty() {
                    let usual = look(*scene, size).1;
                    meeting.retain(|place, _| !usual.contains_key(place));
                }
                faults.extend(outside.into_iter().chain(meeting.into_values()).map(|what| (format!("{}x{}: {what}", size.0, size.1), *name)));
            }
        }
        faults
    };
    let mut faults = std::collections::BTreeMap::<String, Vec<&str>>::new();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..std::thread::available_parallelism().map_or(1, |n| n.get())).map(|_| scope.spawn(work)).collect();
        for (what, name) in workers.into_iter().flat_map(|w| w.join().unwrap()) {
            faults.entry(what).or_default().push(name);
        }
    });
    let faults: Vec<String> = faults.iter().map(|(what, names)| format!("{what} in {} and {} more", names[0], names.len() - 1)).collect();
    assert!(faults.is_empty(), "{} faults in {language}:\n{}", faults.len(), faults.join("\n"));
}

#[test]
fn the_layout_check_finds_controls_outside_over_each_other_and_too_small() {
    fn boxes(_: &State, _: &mut rune::Cx<State>) -> El {
        let sized = |key: &'static str| el().key(key).role("button").w(50.0).h(20.0);
        let button = |key: &'static str, x: f32, y: f32| sized(key).pin(Some(x), Some(y), None, None);
        // A list with a control at its end, and `room` to scroll that up.
        let list = |key: &'static str, x: f32, room: f32| {
            let lines = col().w_full().child(el().h(80.0)).child(sized(key)).child(el().h(room));
            col().pin(Some(x), Some(300.0), None, None).w(100.0).h(100.0).scroll(rune::ScrollSpec::default()).child(lines)
        };
        el().w_full()
            .h_full()
            .child(button("apart", 200.0, 10.0))
            .child(button("one", 10.0, 10.0))
            .child(button("two", 40.0, 10.0))
            .child(button("small", 10.0, 100.0).child(text("Benachrichtigungseinstellungen")))
            .child(button("past", 340.0, 200.0))
            .child(button("unseen", 210.0, 10.0).opacity(0.0))
            .child(list("free", 10.0, 40.0))
            .child(button("bar", 10.0, 385.0))
            .child(list("stuck", 150.0, 0.0))
            .child(button("lid", 150.0, 385.0))
    }
    let mut rt = rune::Runtime::new(State::default(), boxes, (360.0, 700.0), rune::Env::new(true, 1.0));
    settle(&mut rt);
    let (outside, meeting) = misplaced(&rt, (360.0, 700.0));
    assert!(outside.len() == 1 && outside[0].contains("past"), "{outside:?}");
    let found: Vec<&String> = meeting.values().collect();
    assert!(found.len() == 3, "{found:?}");
    assert!(found.iter().any(|f| f.starts_with("over each other: one") && f.contains("two")), "{found:?}");
    assert!(found.iter().any(|f| f.starts_with("over each other: stuck") && f.contains("lid")), "{found:?}");
    assert!(found.iter().any(|f| f.starts_with("words past their control") && f.contains("small")), "{found:?}");
}

#[test]
fn languages_no_native_speaker_has_checked_say_so_and_where_to_report() {
    let open = |s: &mut State| {
        scene_main(s);
        s.open_settings_page(SettingsPage::Language);
    };
    let rt = window(open, 360.0, 700.0);
    for l in &i18n::LANGUAGES {
        assert!(shows(&rt, &format!("language-{}", l.code)), "{}", l.code);
        assert_eq!(shows(&rt, &format!("language-report-{}", l.code)), !l.reviewed(), "{}", l.code);
    }
}

#[test]
fn every_control_of_every_scene_has_a_name_and_answers_the_pointer_and_the_press() {
    const ROLES: [&str; 8] = ["button", "tab", "menuitem", "option", "switch", "checkbox", "radio", "combobox"];
    // Media in the chat is left as it is under the pointer; its badge says that it plays.
    const MEDIA: [&str; 4] = ["Play video", "Pause video", "Play GIF", "Stop GIF"];
    let land = |rt: &mut rune::Runtime<State>| {
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
    };
    let differ = |a: &(f64, Vec<String>), b: &(f64, Vec<String>)| (a.0.max(b.0) + 0.05) / (a.0.min(b.0) + 0.05) >= 1.04 || a.1 != b.1;
    // One of each kind is enough: the same row comes again and again. Of a kind are controls of a
    // role and a family of keys (`server-tab-…`) that look alike at rest.
    let mut done = HashSet::new();
    let mut silent = Vec::new();
    let mut nameless = Vec::new();
    for (name, scene) in SCENES {
        crate::config::set(Config::default());
        i18n::choose("en");
        let mut rt = window(*scene, 1280.0, 800.0);
        let p = pal(crate::config::get().theme, true);
        let marks = [p.selected, p.blurple, p.link].map(Color::hex);
        let all: Vec<_> = rt.elements().into_iter().filter(|e| !e.exiting).collect();
        let inside = |outer: &str, inner: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'));
        for e in all.iter().filter(|e| e.focusable) {
            let said = |name: Option<&str>| name.is_some_and(|n| !n.trim().is_empty());
            // Elements keep a password field's name to themselves; a screen reader is told it.
            let named = said(e.label.as_deref().or(e.accessible_name.as_deref()))
                || e.key.is_some() && rt.accessibility_tree().nodes.iter().any(|(_, n)| n.author_id() == e.key.as_deref() && said(n.label()));
            if !named || matches!(e.role, "" | "group" | "generic" | "none") {
                nameless.push(format!("{name}: {} ({}) {:?}", e.path, e.role, e.label));
            }
        }
        // What only takes presses, as a card over the window does, has the role of a group or a dialog.
        let controls: Vec<_> = all
            .iter()
            .filter(|e| ROLES.contains(&e.role) && !e.disabled && e.visible[2] >= 8.0 && e.visible[3] >= 8.0)
            .filter(|e| !e.label.as_deref().is_some_and(|l| MEDIA.contains(&l)))
            .collect();
        for e in &controls {
            let what = e.key.as_deref().unwrap_or(&e.path);
            // The open server shows by its pill, and a picture filling the window has nothing beside it.
            let open = rt.state.location.guild.as_deref().is_some_and(|g| what.strip_prefix("guild-") == Some(g));
            let whole = e.rect[2] >= 1279.0 && e.rect[3] >= 799.0;
            let chosen = open || whole || e.item_selected || marks.contains(&e.fill.hex());
            let family = e.key.as_deref().and_then(|k| k.rsplit_once('-')).map_or(what, |(family, _)| family);
            // The colours of its words and icons tell a red button from the plain one beside it.
            let words = all.iter().filter(|c| inside(&e.path, &c.path)).filter_map(|c| c.text_color.map(Color::hex)).collect::<std::collections::BTreeSet<_>>();
            let kind = (e.role, family.replace(|c: char| c.is_ascii_digit(), ""), chosen, e.fill.hex(), e.rect[3].round() as i32, words);
            if done.contains(&kind) {
                continue;
            }
            let [x, y, w, h] = e.visible;
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            // Something may lie over it, or another control in its middle.
            let hit = rt.element_at_with(x, y, rune::Pick::new().interactive(true)).map(|hit| hit.path.to_string()).unwrap_or_default();
            let top = controls.iter().filter(|c| hit == c.path || inside(&c.path, &hit)).max_by_key(|c| c.path.len());
            if top.is_none_or(|top| top.path != e.path) {
                continue;
            }
            rt.pointer_move(1.0, 1.0);
            land(&mut rt);
            let Some(rest) = look(&rt, &e.path) else { continue };
            rt.pointer_move(x, y);
            land(&mut rt);
            let Some(pointed) = look(&rt, &e.path) else { continue };
            rt.pointer_down(x, y);
            land(&mut rt);
            let held = look(&rt, &e.path);
            rt.pointer_move(1.0, 1.0);
            rt.pointer_up(1.0, 1.0);
            rt.frame(1.0 / 60.0);
            let Some(held) = held else { continue };
            if !chosen && !differ(&rest, &pointed) {
                silent.push(format!("{name}: {what} under the pointer"));
            }
            if !differ(&pointed, &held) {
                silent.push(format!("{name}: {what} held"));
            }
            done.insert(kind);
        }
    }
    assert!(done.len() > 50, "only {} kinds of control were tried", done.len());
    assert!(
        nameless.is_empty() && silent.is_empty(),
        "{} without a name or role:\n{}\n{} don't answer:\n{}",
        nameless.len(),
        nameless.join("\n"),
        silent.len(),
        silent.join("\n"),
    );
}
