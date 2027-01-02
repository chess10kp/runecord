use super::*;
use crate::config::Follow;

/// That many days from now, as Discord writes times.
pub(super) fn in_days(days: i64) -> String {
    (crate::clock::now() + chrono::Duration::days(days)).to_rfc3339()
}

pub(super) fn demo_user(id: &str, n: &str) -> User {
    User {
        id: id.into(),
        username: n.to_lowercase(),
        global_name: Some(n.into()),
        avatar: None,
        ..Default::default()
    }
}

/// A solid-colour PNG for scenes.
pub(super) fn demo_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let k = (x * 255 / w) as u8 / 2;
            px.extend_from_slice(&[
                rgb[0].saturating_add(k),
                rgb[1].saturating_add((y * 120 / h) as u8),
                rgb[2],
                255,
            ]);
        }
    }
    rune::encode_png_rgba8(w, h, &px).expect("png")
}

pub(super) fn scene_main(s: &mut State) {
    let chan = |id: &str, name: &str| Channel {
        id: id.into(),
        kind: 0,
        name: Some(name.into()),
        ..Default::default()
    };
    let msg = |id: &str, uid: &str, who: &str, at: &str, body: &str| Message {
        id: id.into(),
        channel_id: "20".into(),
        content: body.into(),
        author: demo_user(uid, who),
        timestamp: format!("2026-12-20T{at}:03.000000+00:00"),
        attachments: vec![],
        mentions: vec![],
        ..Default::default()
    };
    s.location.screen = Screen::Main;
    s.session.online = true;
    s.session.me = Some(demo_user("1", "Ann"));
    s.guilds.set_list(vec![
        Guild {
            id: "100".into(),
            name: "Rune Club".into(),
            icon: None,
        },
        Guild {
            id: "101".into(),
            name: "Rust Lang".into(),
            icon: None,
        },
        Guild {
            id: "102".into(),
            name: "Game Night".into(),
            icon: None,
        },
    ]);
    let mut cat = chan("10", "Text Channels");
    cat.kind = 4;
    let mut voice = chan("12", "Lounge");
    voice.kind = 2;
    voice.parent_id = Some("11".into());
    let mut cat2 = chan("11", "Voice");
    cat2.kind = 4;
    cat2.position = 1;
    let mut general = chan("20", "general");
    general.parent_id = Some("10".into());
    general.topic = Some("Talk about anything. Be nice.".into());
    general.last_message_id = Some("15".into());
    let mut random = chan("22", "random");
    random.parent_id = Some("10".into());
    random.position = 1;
    random.last_message_id = Some("25".into());
    let mut tell = chan("23", "show-and-tell");
    tell.parent_id = Some("10".into());
    tell.position = 2;
    tell.last_message_id = Some("27".into());
    s.channels
        .replace("100", vec![cat, general, random, tell, cat2, voice]);
    s.unread.set_unread("22");
    s.guilds.set_members(
        "100".into(),
        vec![
            MemberItem::Group {
                id: "online".into(),
                count: 3,
            },
            MemberItem::Member {
                user: demo_user("1", "Ann"),
                status: "online".into(),
            },
            MemberItem::Member {
                user: demo_user("9", "Bob"),
                status: "idle".into(),
            },
            MemberItem::Member {
                user: demo_user("8", "Cleo"),
                status: "dnd".into(),
            },
            MemberItem::Group {
                id: "offline".into(),
                count: 12,
            },
        ],
    );
    s.location.guild = Some("100".into());
    s.location.channel = Some("20".into());
    s.timeline.messages.replace("20".into(), vec![
        msg("11", "9", "Bob", "05:57", "Has anyone tried the new GPU renderer?"),
        msg("12", "9", "Bob", "05:58", "It draws the whole window in one pass."),
        msg("13", "8", "Cleo", "05:59", "Yes, it is smooth. A much longer message follows so that wrapping is visible in the message column of the window."),
        msg("14", "1", "Ann", "06:01", "Nice. I am building a Discord client with it."),
        msg("15", "1", "Ann", "06:01", "Login, servers, history and live messages already work."),
    ]);
    // Markdown, a mention, an avatar and an image attachment.
    let cache = ImageCache::new(std::sync::Arc::new(|| {}));
    let mut bob = demo_user("9", "Bob");
    bob.avatar = Some("bobhash".into());
    let mut list = s.timeline.messages.take("20");
    list[0].author = bob.clone();
    list[1].author = bob.clone();
    list[2].content = "**Yes**, it is *smooth*, __underlined__ and ~~slow~~. Try `cargo run` or see https://example.com/docs. Hi <@1>!".into();
    list[2].mentions = vec![demo_user("1", "Ann")];
    list[4].attachments = vec![
        crate::model::Attachment {
            id: "1".into(),
            filename: "shot.png".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/shot.png".into(),
            content_type: Some("image/png".into()),
            width: Some(1200),
            height: Some(700),
            ..Default::default()
        },
        crate::model::Attachment {
            id: "2".into(),
            filename: "notes.txt".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/notes.txt".into(),
            content_type: Some("text/plain".into()),
            width: None,
            height: None,
            ..Default::default()
        },
    ];
    let thumb = list[4].attachments[0].thumb_url();
    list[3].content = "Here is the loop:\n```rust\nfn main() {\n    for i in 0..3 {\n        println!(\"hello {i}\");\n    }\n}\n```\nand `inline` too.".into();
    list[2].embeds = vec![Embed {
        title: Some("Rune: a native UI framework".into()),
        description: Some(
            "GPU-drawn, **hot-reloadable** and small. See https://example.com for more.".into(),
        ),
        url: Some("https://example.com".into()),
        color: Some(0x5865f2),
        provider: Some(crate::model::EmbedText {
            name: Some("Example".into()),
            text: None,
        }),
        fields: vec![crate::model::EmbedField {
            name: "Stars".into(),
            value: "1.2k".into(),
            inline: true,
        }],
        footer: Some(crate::model::EmbedText {
            name: None,
            text: Some("Posted today".into()),
        }),
        ..Default::default()
    }];
    let up = crate::model::Emoji {
        id: None,
        name: Some("+1".into()),
        animated: false,
    };
    let wave = crate::model::Emoji {
        id: Some("5".into()),
        name: Some("wave".into()),
        animated: false,
    };
    list[4].reactions = vec![
        Reaction {
            emoji: up,
            count: 3,
            me: true,
            count_details: crate::model::ReactionCounts { burst: 1 },
            burst_colors: vec!["#ffcc4d".into()],
            ..Default::default()
        },
        Reaction {
            emoji: wave.clone(),
            count: 1,
            ..Default::default()
        },
    ];
    let parent = list[0].clone();
    list[1].referenced_message = Some(Box::new(parent));
    s.timeline.messages.replace("20", list);
    s.composing.reply_to("12".into());
    s.assets.images
        .insert(thumb, cache.load(demo_png(480, 280, [40, 60, 200])));
    s.assets.images.insert(
        bob.avatar_url().expect("avatar"),
        cache.load(demo_png(64, 64, [200, 80, 60])),
    );
    s.assets.images.insert(
        wave.image_url().expect("emoji url"),
        cache.load(demo_png(32, 32, [240, 190, 40])),
    );
    s.assets.cache = Some(cache);
    people::status::scene_presences(s);
}

pub(super) fn scene_voice(s: &mut State) {
    scene_main(s);
    s.voice_call.note_own_state(Some("100".into()), Some("12".into()), false, false, false, true);
    s.voice_call.set_status(VoiceStatus::Connected);
    s.voice_call.note_participant("1".into(), Some("12".into()), "local-session".into(), false, false, false);
    s.voice_call.note_participant("9".into(), Some("12".into()), "remote-session".into(), true, false, true);
    s.voice_call.note_participant("8".into(), Some("12".into()), "deafened-session".into(), false, true, false);
    // Bob is sharing, with a thumbnail.
    let image = s.assets.cache.as_ref().expect("scene image cache").load(demo_png(320, 180, [60, 140, 210]));
    s.voice_call.set_preview("9", Some(image));
}
fn scene_voice_error(s: &mut State) {
    scene_voice(s);
    s.voice_call.set_status(VoiceStatus::Retrying("voice heartbeat was not acknowledged".into()));
}
fn scene_voice_dm(s: &mut State) {
    scene_main(s);
    s.location.dms = vec![Channel {
        id: "7".into(),
        kind: 3,
        name: Some("Game Night".into()),
        recipients: vec![demo_user("9", "Bob"), demo_user("8", "Cleo")],
        ..Default::default()
    }];
    s.location.guild = Some(DMS.into());
    s.location.channel = Some("7".into());
    s.voice_call.note_participant("9".into(), Some("7".into()), "remote-call".into(), false, false, false);
}


fn scene_login_error(s: &mut State) {
    s.login.failed("Login or password is invalid.".into());
    *s.login.email_mut() = TextEdit::new("ann@example.com");
}

fn scene_login_mfa(s: &mut State) {
    s.login.mfa_required(MfaPrompt {
        ticket: "t".into(),
        totp: true,
        sms: true,
        use_sms: false,
        sms_sent: false,
        backup: true,
        webauthn: Some("{}".into()),
        ..Default::default()
    });
    *s.login.mfa_code_mut() = TextEdit::new("123");
}

fn scene_embed(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.timeline.messages.edit("20", |list| {
        list.drain(3..);
        list.drain(..2);
    }).expect("scene messages");
}

pub(super) fn demo_gif(frames: usize) -> Vec<u8> {
    let mut bytes = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
    for _ in 0..frames {
        bytes.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00, 0x02, 0x00, 0x00, 0x00]);
        bytes.extend_from_slice(&[
            0x2c, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x05,
            0x00,
        ]);
    }
    bytes.push(0x3b);
    bytes
}

pub(super) fn scene_gif(s: &mut State) {
    scene_main(s);
    let url =
        "https://media.discordapp.net/attachments/1/2/loop.gif?format=gif&width=320&height=180";
    let cache = s.assets.cache.as_ref().expect("scene image cache");
    let data = demo_gif(2);
    let animated = cache.load_scaled_with_limits(data.clone(), 400.0, 2.0, GIF_DECODE_LIMITS);
    let fallback = cache.load_scaled_with_limits(
        data,
        400.0,
        2.0,
        GIF_DECODE_LIMITS.with_first_frame_only(true),
    );
    s.assets.images.insert_animated(url.into(), animated, fallback);
    let mut list = s.timeline.messages.take("20");
    list[4].attachments.push(crate::model::Attachment {
        filename: "loop.gif".into(),
        url: url.into(),
        content_type: Some("image/gif".into()),
        width: Some(320),
        height: Some(180),
        ..Default::default()
    });
    if let Some(embed) = list[2].embeds.first_mut() {
        embed.image = Some(crate::model::EmbedMedia {
            url: Some(url.into()),
            proxy_url: Some(url.into()),
            width: Some(320),
            height: Some(180),
        });
    }
    s.timeline.messages.replace("20", list);
}

fn scene_emoji(s: &mut State) {
    let mut target = scene_emoji_target(s);
    let wave = Emoji {
        id: Some("500".into()),
        name: Some("wave".into()),
        animated: false,
    };
    let party = Emoji {
        id: Some("501".into()),
        name: Some("party".into()),
        animated: true,
    };
    target.content =
        "Inline image <:wave:500>, text fallback <a:party:501>, and ordinary :wave:.".into();
    s.timeline.messages.replace("20".into(), vec![target]);
    s.guilds
        .set_emojis("100".into(), vec![wave.clone(), party]);
    let cache = s.assets.cache.as_ref().expect("scene image cache");
    s.assets.images.insert(
        wave.image_url().expect("wave URL"),
        cache.load(demo_png(32, 32, [80, 210, 160])),
    );
    s.composing.emoji_picker = Some(EmojiPicker {
        message: Some("13".into()),
        ..EmojiPicker::default()
    });
}

fn scene_emoji_empty(s: &mut State) {
    scene_emoji_target(s);
    s.guilds.set_emojis("100".into(), Vec::new());
    s.composing.emoji_picker = Some(EmojiPicker {
        message: Some("13".into()),
        ..EmojiPicker::default()
    });
    s.composing.emoji_picker.as_mut().expect("picker").query.text = "not an emoji".into();
}

fn scene_emoji_error(s: &mut State) {
    scene_emoji_target(s);
    s.guilds
        .answer_emojis("100".into(), Err("mock request failed".into()));
    s.composing.emoji_picker = Some(EmojiPicker {
        message: Some("13".into()),
        ..EmojiPicker::default()
    });
}

fn scene_emoji_target(s: &mut State) -> Message {
    scene_main(s);
    s.composing.take_reply();
    let mut messages = s.timeline.messages.take("20");
    let mut target = messages.remove(2);
    target.embeds.clear();
    target.attachments.clear();
    target.reactions.clear();
    s.timeline.messages.replace("20", vec![target.clone()]);
    target
}

/// Adds (or removes) the given server ids in `muted`, leaving every other entry alone. Returns how many changed.
fn scene_code(s: &mut State) {
    scene_main(s);
    s.timeline.messages.edit("20", |list| {
        list.retain(|m| m.id == "14");
        let code = list.first_mut().expect("code scene message");
        let long = "x".repeat(120);
        code.content = format!(
            "Syntax samples:\n```rust\nfn main() {{ let answer: i32 = 42; println!(\"answer={{answer}}\"); }}\nlet payload = \"{long}\";\n```\n```python\ndef greet(name): return f\"hello, {{name}}\"\n```\n```unknown\nplain fallback: no lexer is selected\n```\nA long unbroken token: {long}"
        );
    }).expect("scene messages");
    s.composing.take_reply();
}

fn scene_quote(s: &mut State) {
    scene_code(s);
    s.timeline.messages.edit("20", |list| {
        list.first_mut().expect("quote scene message").content =
            "Before the quote\n> first **bold** line\n> second [link](https://example.com)\n1 > 0 stays ordinary\n\
             > ```\n> quoted > code\n> ```"
                .into();
    }).expect("scene messages");
}

fn scene_narrow(s: &mut State) {
    scene_code(s);
    crate::config::set(Config {
        show_members: true,
        ..Config::default()
    });
}

fn scene_normal(s: &mut State) {
    scene_main(s);
    crate::config::set(Config::default());
}

/// A channel just opened: neither its messages nor the members are here yet.
fn scene_chat_loading(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.forget_history("20");
    s.guilds.clear_members();
}

fn scene_chat_empty(s: &mut State) {
    scene_chat_loading(s);
    s.timeline.history_loaded.insert("20".into());
}

fn scene_chat_error(s: &mut State) {
    scene_chat_loading(s);
    s.history_failed(crate::api::ApiError::Net("connection refused".into()).to_string());
}

fn scene_profile_loading(s: &mut State) {
    scene_main(s);
    s.people.open_profile(demo_user("9", "Bob"));
}

fn scene_profile_error(s: &mut State) {
    scene_main(s);
    let request = s.people.open_profile(demo_user("9", "Bob"));
    s.people.profile_failed("9", request, "HTTP 503".into());
}

/// A form sent off: its button waits for the answer.
pub(super) fn scene_dialog_busy(s: &mut State) {
    scene_dialog(s);
    if let Some(dialog) = &mut s.overlays.dialog {
        dialog.busy = true;
    }
}

/// Lists longer than the window, with the pointer over the members.
pub(super) fn scene_scroll_bars(s: &mut State) {
    scene_bench(s);
    rune::scene_hover("member-list");
}

fn scene_hover_channel(s: &mut State) {
    scene_main(s);
    rune::scene_hover("chan-22");
}

fn scene_hover_actions(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.timeline.messages.update("20", "15", |message| message.attachments.clear());
    rune::scene_hover("msg-15");
}

pub(super) fn scene_composer_stack(s: &mut State) {
    scene_upload(s);
    s.composing.reply_to("12".into());
    let draft = s.composing.draft_mut();
    *draft = TextEdit::new("Review checklist:\n- Grouped messages\n- Reply previews\n- Attachments\n- Keyboard navigation\n\nCould you check these, @");
    draft.set_caret(draft.text.len());
    draft.focused = true;
}

fn scene_search_populated(s: &mut State) {
    scene_main(s);
    s.location.panel = Some(ChannelPanel::Search);
    s.search.query_mut().text = "renderer".into();
    let mut result = s.timeline.messages["20"][2].clone();
    result.channel_id = "22".into();
    result.content = "The GPU renderer keeps the entire window smooth.".into();
    s.search.show_results(vec![s.timeline.messages["20"][0].clone(), result]);
}

fn scene_search_empty(s: &mut State) {
    scene_search_populated(s);
    s.search.query_mut().text = "not found".into();
    s.search.show_results(Vec::new());
}

fn scene_search_error(s: &mut State) {
    scene_search_populated(s);
    s.search.show_error("HTTP 403: Search is unavailable for this server.".into());
}

/// "Jump" under the pointer.
fn scene_search_hover(s: &mut State) {
    search::scene_search_long(s);
    rune::scene_hover("search-result-901");
}

fn scene_search_dm(s: &mut State) {
    scene_main(s);
    let channel = Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        last_message_id: Some("71".into()),
        ..Default::default()
    };
    s.location.guild = Some(DMS.into());
    s.location.dms = vec![channel];
    s.location.channel = Some("7".into());
    s.timeline.messages.replace(
        "7".into(),
        vec![Message {
            id: "71".into(),
            channel_id: "7".into(),
            author: demo_user("9", "Bob"),
            content: "The private conversation search returns this older message.".into(),
            timestamp: "2026-12-20T06:02:00+00:00".into(),
            ..Default::default()
        }],
    );
    s.location.panel = Some(ChannelPanel::Search);
    s.search.query_mut().text = "private conversation".into();
    s.search.show_results(s.timeline.messages["7"].to_vec());
}

pub(super) fn scene_pins_populated(s: &mut State) {
    scene_main(s);
    s.location.panel = Some(ChannelPanel::Pins);
    s.pins.show(vec![s.timeline.messages["20"][0].clone(), s.timeline.messages["20"][3].clone()]);
}

fn scene_pins_empty(s: &mut State) {
    scene_pins_populated(s);
    s.pins.show(Vec::new());
}

pub(super) fn scene_thread(s: &mut State) {
    threads::forum::scene_forum(s);
    s.location.channel = Some("31".into());
    let starter = Message {
        id: "31".into(),
        channel_id: "31".into(),
        content: "What's the expected URL shape for textures?".into(),
        author: demo_user("9", "Bob"),
        timestamp: "2026-12-20T05:58:03.000000+00:00".into(),
        ..Default::default()
    };
    let reply = Message {
        id: "32".into(),
        channel_id: "31".into(),
        content: "Put them under `assets/` and use a relative path.".into(),
        author: demo_user("8", "Cleo"),
        timestamp: "2026-12-20T06:01:03.000000+00:00".into(),
        ..Default::default()
    };
    s.timeline.messages.replace("31".into(), vec![starter, reply]);
}

fn scene_forum_empty(s: &mut State) {
    threads::forum::scene_forum(s);
    s.thread_tools.load_forum("30", vec![]);
}

pub(super) fn scene_forum_create(s: &mut State) {
    threads::forum::scene_forum(s);
    s.thread_tools.open_post();
    s.thread_tools.post_title_mut().text = "How do I load a texture?".into();
    s.thread_tools.post_body_mut().text = "What path should I use for an image under assets/?".into();
}

pub(super) fn scene_switcher(s: &mut State) {
    scene_main(s);
    s.location.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        ..Default::default()
    }];
    s.guilds.set_list(s.guilds.list()[..2].to_vec());
    let mut sw = Switcher::default();
    sw.query.text = "r".into();
    s.palette.switcher = Some(sw);
}

fn scene_palette(s: &mut State) {
    scene_switcher(s);
    s.palette.switcher = Some(Switcher::default());
    let mut m = s.timeline.messages["20"][0].clone();
    (m.id, m.channel_id, m.guild_id) = ("900".into(), "22".into(), Some("100".into()));
    m.content = "Ann, can you take a look?".into();
    s.unread.set_mentioned("22");
    s.palette.mentions = vec![m];
}

pub(super) fn scene_mute_all(s: &mut State) {
    scene_switcher(s);
    s.palette.switcher.as_mut().expect("scene switcher").query.text = "mute all servers".into();
}

pub(super) fn scene_settings_at(s: &mut State, page: SettingsPage) {
    scene_main(s);
    s.notify.mode = NotificationMode::Priority;
    s.open_settings_page(page);
}

pub(super) fn scene_settings(s: &mut State) {
    scene_settings_at(s, SettingsPage::Appearance);
}

pub(super) fn scene_settings_notifications(s: &mut State) {
    scene_notifications(s);
    s.open_settings_page(SettingsPage::Notifications);
    s.overlays.notice = Some("Could not write the configuration: No space left on device (os error 28)".into());
}

/// The list as a narrow window opens it.
pub(super) fn scene_settings_list(s: &mut State) {
    account::settings::scene_account(s);
    s.settings.list_open = true;
}

fn scene_amoled(s: &mut State) {
    scene_main(s);
    let mut cfg = (*crate::config::get()).clone();
    cfg.theme = Mode::Amoled;
    crate::config::set(cfg);
}

/// The light theme, whose outlines and greys change the most.
fn scene_high_contrast(s: &mut State) {
    scene_main(s);
    crate::config::set(Config { theme: Mode::Light, high_contrast: Follow::On, ..Config::default() });
}

fn scene_high_contrast_settings(s: &mut State) {
    scene_settings_at(s, SettingsPage::Accessibility);
    crate::config::set(Config { theme: Mode::Nord, high_contrast: Follow::On, ..Config::default() });
}

/// As large as it gets, in the longer language and with names too long for their lines.
pub(super) fn scene_zoomed(s: &mut State) {
    scene_main(s);
    zoom();
    let long = "Maximiliana Featherstonehaugh-Cholmondeley of the Northern Reaches";
    s.guilds.get_mut("100").expect("scene server").name = "The Northern Reaches Weekend Board Game and Hiking Society".into();
    let mut channel = s.channel("20").expect("scene channel").clone();
    channel.name = Some("help-with-lifetimes-and-borrowing-for-absolute-beginners".into());
    s.channels.upsert("100", channel);
    s.timeline.messages.edit("20", |list| list[0].author.global_name = Some(long.into())).expect("scene channel");
}

pub(super) fn scene_zoomed_settings(s: &mut State) {
    scene_settings_at(s, SettingsPage::Accessibility);
    zoom();
}

fn zoom() {
    crate::config::set(Config { scale: 3.0, language: "es".into(), ..Config::default() });
    i18n::choose("es");
}

fn scene_settings_themes(s: &mut State) {
    scene_settings(s);
    let mut cfg = (*crate::config::get()).clone();
    cfg.theme = Mode::TokyoNight;
    crate::config::set(cfg);
}

pub(super) fn scene_notifications(s: &mut State) {
    scene_main(s);
    s.location.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        ..Default::default()
    }];
    s.location.guild = Some(DMS.into());
    s.location.channel = None;
    s.unread.set_unread("7");
    s.unread.set_unread("22");
    s.unread.set_mentioned("22");
    s.notify.mode = NotificationMode::Priority;
    s.notify.current = Some(IncomingNotification {
        channel_id: "22".into(),
        guild_id: Some("100".into()),
        message_id: "90".into(),
        channel_name: "random".into(),
        author: "Cleo".into(),
        preview: "@Ann, could you review the new notification flow?".into(),
        is_dm: false,
        is_mention: true,
        expires_at: 5.0,
        account: None,
    });
}

fn scene_upload(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let cache = s.assets.cache.as_ref().expect("scene image cache");
    let preview = cache.load(demo_png(120, 80, [60, 140, 210]));
    s.composing.attach(|id| PendingAttachment {
        id,
        source: FileSource::Path("/scene/preview.png".into()),
        name: "preview.png".into(),
        size: Some(182_440),
        content_type: "image/png".into(),
        loading: false,
        error: None,
        preview: Some(preview),
    });
    s.composing.attach(|id| PendingAttachment {
        id,
        source: FileSource::Path("/scene/notes.txt".into()),
        name: "notes.txt".into(),
        size: Some(932),
        content_type: "text/plain".into(),
        loading: false,
        error: None,
        preview: None,
    });
    s.composing.draft_mut().text = "Two files, one message.".into();
}

fn scene_uploading(s: &mut State) {
    scene_upload(s);
    s.composing.sending("1".into(), true);
}

fn scene_edit_files(s: &mut State) {
    scene_main(s);
    s.start_edit("15", &mut Tx::default());
}

fn scene_upload_limit(s: &mut State) {
    scene_upload(s);
    s.composing.draft_mut().clear();
    for _ in 3..=6 {
        s.composing.attach(|id| PendingAttachment {
            id,
            source: FileSource::Path(format!("/scene/file-{id}.bin").into()),
            name: format!("file-{id}.bin"),
            size: Some(7 * 1024 * 1024),
            content_type: "application/octet-stream".into(),
            loading: false,
            error: None,
            preview: None,
        });
    }
}

fn scene_login_token(s: &mut State) {
    s.login.set_mode(LoginMode::Token);
}

/// READY-seeded unread state: one unread guild channel and one unread DM, plus read channels.
pub(super) fn scene_unread(s: &mut State) {
    scene_main(s);
    s.unread.clear_unread();
    s.location.dms = vec![Channel {
        id: "7".into(),
        kind: 1,
        recipients: vec![demo_user("9", "Bob")],
        last_message_id: Some("205".into()),
        ..Default::default()
    }];
    let private_channels = s.location.dms.clone();
    let mut tx = Tx::default();
    s.apply(
        Event::Ready {
            private_channels,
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
            ],
        },
        &mut tx,
    );
}

pub(super) fn scene_friends(s: &mut State) {
    scene_main(s);
    s.location.guild = Some(FRIENDS.into());
    s.location.channel = None;
    let mut bob = demo_user("9", "Bob");
    bob.avatar = Some("bobhash".into());
    let mut cleo = demo_user("8", "Cleo");
    cleo.bio = Some("Building little things with Rust and GPUs.".into());
    s.people.replace_friends(None, vec![
        Relationship {
            id: bob.id.clone(),
            kind: 1,
            user: Some(bob),
            nickname: None,
        },
        Relationship {
            id: cleo.id.clone(),
            kind: 1,
            user: Some(cleo),
            nickname: None,
        },
    ]);
}

fn scene_friends_empty(s: &mut State) {
    scene_friends(s);
    s.people.replace_friends(None, Vec::new());
}

fn scene_friends_loading(s: &mut State) {
    scene_main(s);
    s.location.guild = Some(FRIENDS.into());
    s.location.channel = None;
    s.people.expect_friends();
}

pub(super) fn scene_profile(s: &mut State) {
    scene_main(s);
    let mut user = demo_user("9", "Bob");
    user.username = "bob_builds".into();
    user.avatar = Some("bobhash".into());
    user.banner = Some("bannerhash".into());
    user.bio = Some("I like graphics, tiny tools, and making the terminal look nice.".into());
    user.accent_color = Some(0x5865f2);
    let img = s
        .assets.cache
        .as_ref()
        .expect("scene image cache")
        .load(demo_png(64, 64, [200, 80, 60]));
    s.assets.images.insert(user.avatar_url().unwrap(), img);
    scene_show_profile(s, user);
}

/// Shows a profile card with its details loaded.
fn scene_show_profile(s: &mut State, user: User) {
    let id = user.id.clone();
    let request = s.people.open_profile(user.clone());
    s.people.profile_loaded(&id, request, user);
}

fn scene_profile_minimal(s: &mut State) {
    scene_profile(s);
    let mut user = s.people.profile().expect("scene profile").clone();
    user.avatar = None;
    user.banner = None;
    user.bio = None;
    user.accent_color = None;
    scene_show_profile(s, user);
}

fn scene_server_icons(s: &mut State) {
    scene_main(s);
    s.guilds.get_mut("100").expect("scene server").icon = Some("abc".into());
    let img = s
        .assets.cache
        .as_ref()
        .expect("scene image cache")
        .load(demo_png(128, 128, [80, 160, 90]));
    s.assets.images.insert(s.guilds.list()[0].icon_url().expect("icon"), img);
}

fn scene_shortcuts(s: &mut State) {
    scene_main(s);
    s.palette.shortcuts_open = true;
}

/// A server's command index as Discord sends it, for the slash command scenes.
pub(super) fn demo_commands() -> serde_json::Value {
    serde_json::json!({
        "applications": [
            {"id": "500", "name": "ModBot", "bot_id": "500"},
            {"id": "600", "name": "Tools", "bot_id": "600"}
        ],
        "application_commands": [
            {"id": "501", "application_id": "500", "version": "1", "name": "ban", "description": "Ban a member from the server",
             "options": [
                {"type": 6, "name": "user", "description": "Who to ban", "required": true},
                {"type": 3, "name": "reason", "description": "Why, for the audit log"}]},
            {"id": "601", "application_id": "600", "version": "1", "name": "ping", "description": "Check the bot is awake"},
            {"id": "602", "application_id": "600", "version": "1", "name": "roll", "description": "Roll dice",
             "options": [{"type": 4, "name": "sides", "description": "Sides per die", "min_value": 2, "max_value": 100}]}
        ]
    })
}

pub(super) fn scene_slash(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let mut tx = Tx::default();
    for (source, index) in [
        (IndexSource::Guild("100".into()), demo_commands()),
        (IndexSource::User, serde_json::json!({})),
    ] {
        let result = Ok(parse_index(index));
        s.apply(Event::CommandIndex { source, result }, &mut tx);
    }
    s.composing.draft_mut().insert("/");
}

fn scene_slash_args(s: &mut State) {
    scene_slash(s);
    s.composing.draft_mut().clear();
    s.composing.draft_mut().insert("/ban user:");
}

fn scene_gif_search(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let mut tx = Tx::default();
    s.composing.draft_mut().insert("/gif cats");
    s.sync_commands(&mut tx);
    let colors = [
        [200, 80, 80],
        [80, 150, 200],
        [110, 170, 90],
        [170, 110, 200],
        [210, 160, 70],
        [90, 90, 180],
    ];
    let gifs: Vec<crate::gif::Gif> = (0..colors.len())
        .map(|i| crate::gif::Gif {
            url: format!("https://klipy.com/gifs/cat-{i}"),
            preview: format!("https://static.klipy.com/cat-{i}.png"),
        })
        .collect();
    s.apply(
        Event::Gifs {
            query: "cats".into(),
            result: Ok(gifs.clone()),
        },
        &mut tx,
    );
    for (gif, color) in gifs.into_iter().zip(colors) {
        let bytes = Some(demo_png(220, 160, color).into());
        let url = gif.preview;
        s.apply(Event::GifPreview { url, bytes }, &mut tx);
    }
}

fn scene_menu(s: &mut State) {
    scene_main(s);
    let id = s.current_messages().last().map(|m| m.id.clone());
    let items = s.message_menu(&id.unwrap_or_default());
    s.open_menu(rune::PointerPress { x: 520.0, y: 220.0 }, items);
}

fn scene_dialog(s: &mut State) {
    use dialog::{Dialog, Field};
    scene_main(s);
    s.overlays.dialog = Some(Dialog::new(
        tr("Edit channel"),
        tr("Save"),
        vec![
            Field::text("name", tr("Name"), "general"),
            Field::area("topic", tr("Topic"), "Anything goes"),
            Field::toggle("nsfw", tr("Age-restricted"), true),
            Field::choice("slow", tr("Slowmode"), [("0", tr("Off")), ("5", tr("5 seconds"))], "5"),
        ],
        |s, _, _| s.close_dialog(),
    ));
}

/// A busy server for `benches/view_instructions.rs`: 2000 messages and 300 online members.
fn scene_bench(s: &mut State) {
    scene_main(s);
    let body = [
        "plain words that wrap across the message column of a wide window, twice over",
        "**bold**, *italic*, `code` and a link https://example.com/docs",
        "> a quote\nand a reply under it with <@1>",
        "```rust\nfn main() { println!(\"hi\"); }\n```",
    ];
    let template = s.timeline.messages["20"][0].clone();
    let list = (0..2000u32)
        .map(|i| Message {
            id: (1_000_000 + i).to_string(),
            content: body[i as usize % body.len()].into(),
            author: demo_user(&(1000 + i / 3 % 20).to_string(), "Member"),
            ..template.clone()
        })
        .collect();
    s.timeline.messages.replace("20", list);
    let mut members = vec![MemberItem::Group { id: "online".into(), count: 300 }];
    members.extend((0..300).map(|i| MemberItem::Member {
        user: demo_user(&(2000 + i).to_string(), &format!("Member {i}")),
        status: ["online", "idle", "dnd"][i % 3].into(),
    }));
    s.guilds.set_members("100".into(), members);
}

/// The DM page of a long-time user for `benches/view_instructions.rs`: 400 conversations,
/// one open with 200 messages.
fn scene_bench_dms(s: &mut State) {
    scene_bench(s);
    s.location.dms = (0..400u32)
        .map(|i| Channel {
            id: (50_000 + i).to_string(),
            kind: if i % 10 == 9 { 3 } else { 1 },
            name: (i % 10 == 9).then(|| format!("Group {i}")),
            recipients: vec![demo_user(&(3000 + i).to_string(), &format!("Friend {i}"))],
            last_message_id: Some((2_000_000 + 400 - i).to_string()),
            ..Default::default()
        })
        .collect();
    let open = s.location.dms[0].id.clone();
    let mut list = s.timeline.messages.take("20");
    s.timeline.messages.remove("20");
    list.truncate(200);
    for m in &mut list {
        m.channel_id = open.clone();
    }
    s.timeline.messages.replace(&open, list);
    s.location.guild = Some(DMS.into());
    s.location.channel = Some(open);
}

/// Decodes a scene's pictures before its first frame, which then shows them all however slow the
/// computer is, and starts the moving ones.
pub(super) fn wait_for_pictures(s: &State) {
    let files = s.composing.attachments().iter().filter_map(|a| a.preview.as_ref());
    let gifs = s.composing.gifs.iter().flat_map(|p| p.pictures()).chain(s.gif_previews());
    for picture in s.assets.images.all().chain(files).chain(gifs).chain(s.voice_call.previews()) {
        // One that can't be decoded is drawn as such.
        let _ = picture.wait();
    }
}

pub(super) const SCENES: &[(&str, fn(&mut State))] = &[
    ("main", scene_main),
    ("amoled", scene_amoled),
    ("high-contrast", scene_high_contrast),
    ("high-contrast-settings", scene_high_contrast_settings),
    ("zoomed", scene_zoomed),
    ("zoomed-settings", scene_zoomed_settings),
    ("settings-themes", scene_settings_themes),
    ("voice", scene_voice),
    ("voice-dm", scene_voice_dm),
    ("voice-error", scene_voice_error),
    ("unread", scene_unread),
    ("login-error", scene_login_error),
    ("login-offline", account::login::scene_offline),
    ("login-mfa", scene_login_mfa),
    ("login-token", scene_login_token),
    ("settings", scene_settings),
    ("settings-list", scene_settings_list),
    ("settings-search", settings::scene_search),
    ("settings-search-empty", settings::scene_search_empty),
    ("settings-privacy", account::settings::scene_privacy),
    ("settings-devices", account::settings::scene_devices),
    ("settings-devices-loading", account::settings::scene_devices_loading),
    ("settings-devices-error", account::settings::scene_devices_error),
    ("settings-connections", account::settings::scene_connections),
    ("settings-connections-empty", account::settings::scene_connections_empty),
    ("settings-apps", account::apps::scene_apps),
    ("settings-apps-loading", account::apps::scene_loading),
    ("settings-apps-incomplete", account::apps::scene_incomplete),
    ("settings-apps-empty", account::apps::scene_empty),
    ("settings-apps-error", account::apps::scene_error),
    ("settings-apps-deauthorize", account::apps::scene_deauthorize),
    ("settings-apps-refused", account::apps::scene_refused),
    ("settings-subscriptions", account::billing::scene_subscriptions),
    ("settings-subscriptions-cancelled", account::billing::scene_cancelled),
    ("settings-subscriptions-past-due", account::billing::scene_past_due),
    ("settings-subscriptions-paused", account::billing::scene_paused),
    ("settings-subscriptions-trial", account::billing::scene_trial),
    ("settings-subscriptions-store", account::billing::scene_store),
    ("settings-subscriptions-none", account::billing::scene_none),
    ("settings-subscriptions-ended", account::billing::scene_ended),
    ("settings-subscriptions-loading", account::billing::scene_subscriptions_loading),
    ("settings-subscriptions-error", account::billing::scene_subscriptions_error),
    ("settings-subscriptions-hidden", account::billing::scene_subscriptions_hidden),
    ("settings-subscriptions-cancel", account::billing::scene_cancel),
    ("settings-subscriptions-cancel-refused", account::billing::scene_cancel_refused),
    ("settings-subscriptions-resume", account::billing::scene_resume),
    ("settings-billing", account::billing::scene_billing),
    ("settings-billing-empty", account::billing::scene_billing_empty),
    ("settings-billing-loading", account::billing::scene_billing_loading),
    ("settings-billing-error", account::billing::scene_billing_error),
    ("settings-billing-older-error", account::billing::scene_billing_older_error),
    ("settings-billing-hidden", account::billing::scene_billing_hidden),
    ("settings-gifts", gifts::scene_gifts),
    ("settings-gifts-empty", gifts::scene_gifts_empty),
    ("settings-gifts-loading", gifts::scene_gifts_loading),
    ("settings-gifts-error", gifts::scene_gifts_error),
    ("gift-redeem", gifts::scene_redeem),
    ("gift-redeem-unknown", gifts::scene_redeem_unknown),
    ("gift-claim", gifts::scene_claim),
    ("gift-claim-late", gifts::scene_claim_late),
    ("gift-on-discord", gifts::scene_on_discord),
    ("gift-claimed", gifts::scene_claimed),
    ("gift-expired", gifts::scene_expired),
    ("gift-cards", gifts::scene_cards),
    ("settings-family", account::family::scene_parent),
    ("settings-family-teen", account::family::scene_teen),
    ("settings-family-request", account::family::scene_request),
    ("settings-family-waiting", account::family::scene_waiting),
    ("settings-family-unnamed", account::family::scene_unnamed),
    ("settings-family-code", account::family::scene_code),
    ("settings-family-adult", account::family::scene_adult),
    ("settings-family-unknown", account::family::scene_unknown),
    ("settings-family-loading", account::family::scene_loading),
    ("settings-family-error", account::family::scene_error),
    ("settings-family-revoked", account::family::scene_revoked),
    ("settings-family-cleared", account::family::scene_cleared),
    ("settings-accessibility", |s| scene_settings_at(s, SettingsPage::Accessibility)),
    ("settings-notifications", scene_settings_notifications),
    ("settings-keybinds", |s| scene_settings_at(s, SettingsPage::Keybinds)),
    ("settings-language", |s| scene_settings_at(s, SettingsPage::Language)),
    ("settings-streamer", |s| scene_settings_at(s, SettingsPage::Streamer)),
    ("settings-advanced", |s| scene_settings_at(s, SettingsPage::Advanced)),
    ("notifications", scene_notifications),
    ("switcher", scene_switcher),
    ("palette", scene_palette),
    ("mute-all", scene_mute_all),
    ("edit-files", scene_edit_files),
    ("uploading", scene_uploading),
    ("embed", scene_embed),
    ("gif", scene_gif),
    ("friends", scene_friends),
    ("friends-empty", scene_friends_empty),
    ("friends-loading", scene_friends_loading),
    ("profile", scene_profile),
    ("profile-minimal", scene_profile_minimal),
    ("profile-full", people::card::scene_profile_full),
    ("profile-popout", people::card::scene_profile_popout),
    ("friends-all", people::friends_page::scene_friends_all),
    ("upload", scene_upload),
    ("upload-limit", scene_upload_limit),
    ("emoji", scene_emoji),
    ("emoji-empty", scene_emoji_empty),
    ("emoji-error", scene_emoji_error),
    ("code", scene_code),
    ("quote", scene_quote),
    ("bench", scene_bench),
    ("bench-dms", scene_bench_dms),
    ("narrow", scene_narrow),
    ("normal", scene_normal),
    ("chat-loading", scene_chat_loading),
    ("chat-empty", scene_chat_empty),
    ("chat-error", scene_chat_error),
    ("profile-loading", scene_profile_loading),
    ("profile-error", scene_profile_error),
    ("dialog-busy", scene_dialog_busy),
    ("scroll-bars", scene_scroll_bars),
    ("hover-channel", scene_hover_channel),
    ("gif-error", composing::gifs::scene_gif_error),
    ("sticker-error", content::scene_sticker_error),
    ("soundboard-error", calls::scene_soundboard_error),
    ("hover-actions", scene_hover_actions),
    ("composer-stack", scene_composer_stack),
    ("search", scene_search_populated),
    ("search-empty", scene_search_empty),
    ("search-error", scene_search_error),
    ("search-menu", search::scene_search_menu),
    ("search-people", search::scene_search_people),
    ("search-loading", search::scene_search_loading),
    ("search-long", search::scene_search_long),
    ("search-hover", scene_search_hover),
    ("search-jumped", search::scene_search_jumped),
    ("inbox-mentions", inbox::scene_mentions),
    ("inbox-unread", inbox::scene_unread_tab),
    ("inbox-empty", inbox::scene_empty),
    ("inbox-read", inbox::scene_read),
    ("inbox-loading", inbox::scene_loading),
    ("inbox-error", inbox::scene_error),
    ("search-dm", scene_search_dm),
    ("pins", scene_pins_populated),
    ("pins-empty", scene_pins_empty),
    ("forum", threads::forum::scene_forum),
    ("thread", scene_thread),
    ("forum-empty", scene_forum_empty),
    ("forum-long", threads::forum::scene_forum_long),
    ("forum-filtered", threads::forum::scene_forum_filtered),
    ("forum-loading", threads::forum::scene_forum_loading),
    ("archived-threads", threads::archive::scene_archived_threads),
    ("forum-create", scene_forum_create),
    ("server-icons", scene_server_icons),
    ("shortcuts", scene_shortcuts),
    ("slash", scene_slash),
    ("slash-args", scene_slash_args),
    ("gif-search", scene_gif_search),
    ("menu", scene_menu),
    ("badges", notify::scene_badges),
    ("login-qr", account::login::scene_qr),
    ("account", account::settings::scene_account),
    ("server-settings", admin::settings::scene_server_settings),
    ("server-roles", admin::settings::scene_roles),
    ("server-settings-list", admin::settings::scene_list),
    ("server-settings-invalid", admin::settings::scene_invalid),
    ("server-settings-refused", admin::settings::scene_refused),
    ("server-settings-lost", admin::settings::scene_lost),
    ("server-role", admin::settings::scene_role_edit),
    ("server-role-invalid", admin::settings::scene_role_invalid),
    ("server-role-locked", admin::settings::scene_role_locked),
    ("server-role-managed", admin::settings::scene_role_managed),
    ("server-permissions-locked", admin::settings::scene_permissions_locked),
    ("server-emoji-locked", admin::settings::scene_emoji_locked),
    ("server-permissions", admin::settings::scene_role_permissions),
    ("server-engagement", admin::settings::scene_engagement),
    ("server-safety", admin::settings::scene_safety),
    ("server-access", admin::settings::scene_access),
    ("server-template", admin::settings::scene_template),
    ("server-soundboard", admin::settings::scene_soundboard),
    ("server-members", admin::settings::scene_members),
    ("server-apps", admin::apps::scene_list),
    ("server-apps-loading", admin::apps::scene_loading),
    ("server-apps-empty", admin::apps::scene_empty),
    ("server-apps-error", admin::apps::scene_error),
    ("server-apps-details", admin::apps::scene_details),
    ("server-apps-details-loading", admin::apps::scene_details_loading),
    ("server-apps-details-error", admin::apps::scene_details_error),
    ("server-apps-adding", admin::apps::scene_adding),
    ("server-apps-checking", admin::apps::scene_checking),
    ("server-apps-unfinished", admin::apps::scene_unfinished),
    ("server-apps-installed", admin::apps::scene_installed),
    ("server-apps-locked", admin::apps::scene_locked),
    ("server-boosts", admin::boosts::scene_boosts),
    ("server-boosts-none", admin::boosts::scene_none),
    ("server-boosts-highest", admin::boosts::scene_highest),
    ("server-boosts-held", admin::boosts::scene_held),
    ("server-boosts-loading", admin::boosts::scene_loading),
    ("server-boosts-error", admin::boosts::scene_error),
    ("server-boosts-move", admin::boosts::scene_move),
    ("server-boosts-cancel", admin::boosts::scene_cancel),
    ("server-boosts-keep", admin::boosts::scene_keep),
    ("server-subscriptions-subscribed", admin::subscriptions::scene_subscribed),
    ("server-subscriptions-available", admin::subscriptions::scene_available),
    ("server-subscriptions-cancelled", admin::subscriptions::scene_cancelled),
    ("server-subscriptions-unpaid", admin::subscriptions::scene_unpaid),
    ("server-subscriptions-elsewhere", admin::subscriptions::scene_elsewhere),
    ("server-subscriptions-empty", admin::subscriptions::scene_empty),
    ("server-subscriptions-loading", admin::subscriptions::scene_loading),
    ("server-subscriptions-error", admin::subscriptions::scene_error),
    ("server-subscriptions-unknown", admin::subscriptions::scene_unknown),
    ("server-subscriptions-unsure", admin::subscriptions::scene_unsure),
    ("server-subscriptions-no-price", admin::subscriptions::scene_no_price),
    ("server-subscriptions-cancel", admin::subscriptions::scene_cancel),
    ("server-monetization-on", admin::monetization::scene_on),
    ("server-monetization-manager", admin::monetization::scene_manager),
    ("server-monetization-off", admin::monetization::scene_off),
    ("server-monetization-read-only", admin::monetization::scene_read_only),
    ("server-monetization-loading", admin::monetization::scene_loading),
    ("server-monetization-error", admin::monetization::scene_error),
    ("server-monetization-price", admin::monetization::scene_price),
    ("automod", admin::settings::scene_automod),
    ("audit-log", admin::log::scene_audit),
    ("components", components::view::scene_components),
    ("components-v2", components::view::scene_layout),
    ("modal", components::modal::scene_modal),
    ("report", components::report::scene_report),
    ("thread-menu", threads::scene_sidebar_threads),
    ("forum-gallery", threads::forum::scene_gallery),
    ("events", threads::events::scene_events),
    ("age-gate", servers::access::scene_age_gate),
    ("no-permission", servers::access::scene_no_permission),
    ("invite", servers::invites::scene_invite),
    ("server-rules", servers::invites::scene_rules),
    ("status", people::status::scene_status),
    ("friends-pending", people::friends::scene_pending),
    ("blocked", people::friends::scene_blocked),
    ("mention-highlight", notify::scene_mention_highlight),
    ("notification-settings", notify::settings::scene_settings),
    ("voice-settings", voice::scene_voice_settings),
    ("incoming-call", calls::scene_incoming),
    ("incoming-group-call", calls::scene_incoming_group),
    ("stage", calls::scene_stage),
    ("soundboard", calls::scene_soundboard),
    ("call-video", video::scene_call),
    ("call-alone", video::scene_alone),
    ("call-crowd", video::scene_crowd),
    ("call-deafened", video::scene_deafened),
    ("call-focus", video::scene_focus),
    ("call-full", video::scene_full),
    ("call-reconnecting", video::scene_reconnecting),
    ("call-stage", video::scene_stage_call),
    ("call-stage-invited", video::scene_stage_invited),
    ("call-dm", video::scene_dm_call),
    ("flair", people::flair::scene_flair),
    ("song-card", people::listen::scene_song),
    ("listening-bar", people::listen::scene_bar),
    ("listening-bar-waiting", people::listen::scene_bar_waiting),
    ("play-failed", people::listen::scene_play_failed),
    ("listen-not-shared", people::listen::scene_not_shared),
    ("listen-not-a-friend", people::listen::scene_not_a_friend),
    ("listen-not-linked", people::listen::scene_not_linked),
    ("listen-relink", people::listen::scene_relink),
    ("listen-premium", people::listen::scene_premium),
    ("listen-no-device", people::listen::scene_no_device),
    ("listen-busy", people::listen::scene_busy),
    ("listen-refused", people::listen::scene_refused),
    ("listen-unreachable", people::listen::scene_unreachable),
    ("discovery", servers::discovery::scene_discovery),
    ("onboarding", admin::settings::scene_onboarding),
    ("share-options", video::scene_share),
    ("camera-effects", video::scene_effects),
    ("camera-effects-blur", video::scene_effects_blur),
    ("camera-effects-background", video::scene_effects_background),
    ("camera-effects-refused", video::scene_effects_refused),
    ("attachments", media::scene_attachments),
    ("image-viewer", media::scene_image_viewer),
    ("autocomplete", composing::scene_autocomplete),
    ("reply-ping", composing::scene_reply_ping),
    ("emoji-picker", composing::emoji::scene_emoji_picker),
    ("gif-picker", composing::gifs::scene_gif_picker),
    ("markdown", reading::scene_markdown),
    ("mentions", reading::scene_mentions),
    ("new-divider", reading::scene_new_divider),
    ("system-messages", content::scene_system_messages),
    ("stickers", content::scene_stickers),
    ("forward", content::scene_forward),
    ("forward-to", content::scene_forward_to),
    ("poll", content::scene_poll),
    ("search-filters", search::scene_search_filters),
    ("reaction-users", reactions::scene_reaction_users),
    ("overlay", game_overlay::scene_overlay),
    ("overlay-streamer", game_overlay::scene_overlay_streamer),
    ("overlay-settings", game_overlay::scene_overlay_settings),
    ("overlay-unsupported", game_overlay::scene_overlay_unsupported),
    ("dialog", scene_dialog),
    ("game-invite", people::party::scene_invite),
    ("game-invite-not-running", people::party::scene_invite_not_running),
    ("game-invite-full", people::party::scene_invite_full),
    ("game-invite-ended", people::party::scene_invite_ended),
    ("game-invite-expired", people::party::scene_invite_expired),
    ("game-invite-unseen", people::party::scene_invite_unseen),
    ("game-spectate", people::party::scene_spectate),
    ("game-request", people::party::scene_request),
    ("game-request-full", people::party::scene_request_full),
    ("game-request-declined", people::party::scene_request_declined),
    ("game-request-expired", people::party::scene_request_expired),
    ("game-invite-menu", people::party::scene_invite_menu),
    ("game-ask", people::party::scene_ask),
    ("shop", shop::scene_shop),
    ("shop-loading", shop::scene_loading),
    ("shop-empty", shop::scene_empty),
    ("shop-error", shop::scene_error),
    ("shop-category", shop::scene_category),
    ("shop-try-on", shop::scene_try_on),
    ("shop-bundle", shop::scene_bundle),
    ("shop-wearing", shop::scene_wearing),
    ("shop-gone", shop::scene_gone),
    ("shop-tag", shop::scene_tag),
    ("shop-owned", shop::scene_owned),
    ("shop-owned-empty", shop::scene_owned_empty),
    ("quests", quests::scene_quests),
    ("quests-claimed", quests::scene_claimed),
    ("quests-claimed-empty", quests::scene_claimed_empty),
    ("quests-blocked", quests::scene_blocked),
    ("quests-empty", quests::scene_empty),
    ("quests-loading", quests::scene_loading),
    ("quests-error", quests::scene_error),
];
