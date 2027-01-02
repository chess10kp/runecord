use super::*;

pub(super) fn tweak(s: &mut State, f: impl FnOnce(&mut Config)) {
    if let Err(e) = crate::config::update(f) {
        s.overlays.notice = Some(e);
    }
}

pub(super) fn set_notification_mode(s: &mut State, mode: NotificationMode) {
    match crate::config::update(|c| c.notification_mode = mode) {
        Ok(()) => s.notify.mode = mode,
        Err(e) => s.overlays.notice = Some(e),
    }
}

pub(super) fn darken(hex: &str) -> String {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x5865f2);
    let f = |v: u32| (v as f32 * 0.8) as u32;
    format!(
        "#{:02x}{:02x}{:02x}",
        f((n >> 16) & 255),
        f((n >> 8) & 255),
        f(n & 255)
    )
}

pub(super) fn segment(key: &str, label: &str, on: bool, p: &Pal, press: impl Fn(&mut State) + 'static) -> El {
    el().key(key.to_owned())
        .role("button")
        .h(sc(32.0))
        .px(sc(14.0))
        .center()
        .radius(sc(4.0))
        .fill(if on { p.blurple } else { p.input })
        .hover(if on { p.blurple_hover } else { p.hover })
        .child(
            text(label.to_owned())
                .font(style(14.0, 600.0))
                .color(if on { Color::WHITE } else { p.muted }),
        )
        .on_press(press)
}

pub(super) fn stepper(
    key: &str,
    value: String,
    p: &Pal,
    minus: impl Fn(&mut State) + 'static,
    plus: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .gap(sc(8.0))
        .center_y()
        .child(segment(&format!("{key}-minus"), "−", false, p, minus))
        .child(
            el().w(sc(56.0))
                .center()
                .child(text(value).font(style(15.0, 600.0)).color(p.text)),
        )
        .child(segment(&format!("{key}-plus"), "+", false, p, plus))
}

fn set_language(s: &mut State, code: &'static str) {
    tweak(s, move |c| c.language = code.to_owned());
    i18n::choose(code);
}

pub(super) fn setting_row(label: &str, hint: &str, p: &Pal, control: El) -> El {
    row()
        .w_full()
        .py(sc(12.0))
        .gap(sc(16.0))
        .center_y()
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(2.0))
                .child(
                    text(label.to_owned())
                        .font(style(16.0, 600.0))
                        .color(p.text)
                        .w_full()
                        .wrap(),
                )
                .child(
                    text(hint.to_owned())
                        .font(style(13.0, 400.0))
                        .color(p.muted)
                        .w_full()
                        .wrap(),
                ),
        )
        .child(control)
}

pub(super) fn settings_view(s: &State, dark: bool) -> El {
    let cfg = crate::config::get();
    let p = pal(cfg.theme, dark);
    let toggle = |key: &str, on: bool, f: fn(&mut Config)| {
        segment(
            key,
            if on { tr("On") } else { tr("Off") },
            on,
            &p,
            move |s: &mut State| tweak(s, f),
        )
    };
    let notification_mode = |key: &str, label: &str, mode: NotificationMode| {
        segment(
            key,
            label,
            s.notify.mode == mode,
            &p,
            move |s: &mut State| set_notification_mode(s, mode),
        )
        .px(sc(8.0))
    };
    let me =
        s.session.me.as_ref()
            .map(|u| u.display().to_owned())
            .unwrap_or_default();
    let body = col()
        .w_full()
        .gap(sc(4.0))
        .child(
            text(tr("Appearance"))
                .font(style(12.0, 700.0))
                .color(p.muted)
                .padding(sc(4.0)),
        )
        .child(theme::settings(&p, dark))
        .child(divider(p.edge))
        .child(setting_row(tr("Language"), tr("Of runecord's own text."), &p, {
            let now = crate::config::get().language.clone();
            let system = segment("language-system", tr("System"), now.is_empty(), &p, |s| set_language(s, ""));
            row().gap(sc(6.0)).child(system).children(i18n::LANGUAGES.iter().map(|l| {
                segment(&format!("language-{}", l.code), l.name, now == l.code, &p, |s| set_language(s, l.code))
            }))
        }))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Text size"),
            tr("Message text, in points."),
            &p,
            stepper(
                "font",
                format!("{:.0}", cfg.font_size),
                &p,
                |s: &mut State| tweak(s, |c| c.font_size -= 1.0),
                |s: &mut State| tweak(s, |c| c.font_size += 1.0),
            ),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Interface scale"),
            tr("Scales everything, text and spacing."),
            &p,
            stepper(
                "scale",
                format!("{:.1}×", cfg.scale),
                &p,
                |s: &mut State| tweak(s, |c| c.scale = ((c.scale - 0.1) * 10.0).round() / 10.0),
                |s: &mut State| tweak(s, |c| c.scale = ((c.scale + 0.1) * 10.0).round() / 10.0),
            ),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Channel list width"),
            tr("Pixels, before scale."),
            &p,
            stepper(
                "sidebar",
                format!("{:.0}", cfg.sidebar_width),
                &p,
                |s: &mut State| tweak(s, |c| c.sidebar_width -= 20.0),
                |s: &mut State| tweak(s, |c| c.sidebar_width += 20.0),
            ),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Compact messages"),
            tr("Hide avatars and tighten spacing."),
            &p,
            toggle("compact", cfg.compact, |c| c.compact = !c.compact),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Navigation density"),
            tr("Spacing of the server, channel and DM lists."),
            &p,
            {
                use crate::config::NavDensity;
                let density = |key: &str, label: &str, d: NavDensity| {
                    segment(key, label, cfg.nav_density == d, &p, move |s: &mut State| {
                        tweak(s, move |c| c.nav_density = d)
                    })
                    .px(sc(8.0))
                };
                row()
                    .gap(sc(6.0))
                    .min_w(0.0)
                    .shrink()
                    .flex_wrap()
                    .child(density("nav-density-compact", tr("Compact"), NavDensity::Compact))
                    .child(density("nav-density-default", tr("Default"), NavDensity::Default))
                    .child(density("nav-density-spacious", tr("Spacious"), NavDensity::Spacious))
            },
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Members panel"),
            tr("Show online members of the current server."),
            &p,
            toggle("members", cfg.show_members, |c| {
                c.show_members = !c.show_members
            }),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Decorations"),
            tr("Show people's avatar decorations, nameplates and server tags."),
            &p,
            toggle("decorations", cfg.decorations, |c| c.decorations = !c.decorations),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Animated stickers"),
            tr("Play them while they're on screen."),
            &p,
            toggle("animate-stickers", cfg.animate_stickers, |c| c.animate_stickers = !c.animate_stickers),
        ))
        .child(divider(p.edge))
        .child(composing::spelling::setting(&p))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Activity from local apps"),
            tr("Shows on your account what games and players on this computer report."),
            &p,
            toggle("rich-presence", cfg.rich_presence, |c| c.rich_presence = !c.rich_presence),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Streamer mode"),
            tr("Hides your email, connections, invite links and what notifications say."),
            &p,
            row()
                .gap(sc(6.0))
                .child(segment("streamer-off", tr("Off"), !cfg.streamer_mode && !cfg.streamer_auto, &p, |s| {
                    tweak(s, |c| (c.streamer_mode, c.streamer_auto) = (false, false))
                }))
                .child(segment("streamer-auto", tr("While sharing"), !cfg.streamer_mode && cfg.streamer_auto, &p, |s| {
                    tweak(s, |c| (c.streamer_mode, c.streamer_auto) = (false, true))
                }))
                .child(segment("streamer-on", tr("On"), cfg.streamer_mode, &p, |s| tweak(s, |c| c.streamer_mode = true))),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("Incoming alerts"),
            tr("DMs and mentions only; unread badges stay on."),
            &p,
            row()
                .gap(sc(6.0))
                .child(notification_mode(
                    "notify-all",
                    tr("All"),
                    NotificationMode::All,
                ))
                .child(notification_mode(
                    "notify-priority",
                    tr("Priority"),
                    NotificationMode::Priority,
                ))
                .child(notification_mode(
                    "notify-off",
                    tr("Off"),
                    NotificationMode::Off,
                )),
        ))
        .child(el().h(sc(16.0)))
        .child(
            text(tr("Account"))
                .font(style(12.0, 700.0))
                .color(p.muted)
                .padding(sc(4.0)),
        )
        .children(notify::tray::settings_rows(&p))
        .child(setting_row(
            tr("Voice and audio"),
            tr("Microphone, speaker, push to talk and sounds."),
            &p,
            dialog::button("settings-voice", tr("Open"), dialog::Tone::Plain, &p, |s, _| {
                s.location.screen = Screen::Main;
                s.open_voice_settings()
            }),
        ))
        .child(setting_row(
            tr("My account"),
            tr("Password, two-factor login, devices, connections and privacy."),
            &p,
            dialog::button("settings-account", tr("Open"), dialog::Tone::Plain, &p, |s, _| {
                s.location.screen = Screen::Main;
                s.open_account()
            }),
        ))
        .child(setting_row(
            &tf!("Logged in as {me}", me = me),
            tr("Removes the saved login from the OS keyring."),
            &p,
            el().key("settings-logout")
                .role("button")
                .h(sc(32.0))
                .px(sc(14.0))
                .center()
                .radius(sc(4.0))
                .fill(p.danger.alpha(0.18))
                .hover(p.danger.alpha(0.3))
                .child(text(tr("Log out")).font(style(14.0, 600.0)).color(p.danger))
                .on_press(|s: &mut State| s.logout()),
        ))
        .child(el().h(sc(8.0)))
        .child(
            text(tf!("Config file: {display}", display = crate::config::path().display()))
                .font(style(12.0, 400.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    let mut page = col().w_full().gap(sc(16.0)).padding(sc(if s.is_narrow() { 16.0 } else { 32.0 }));
    if let Some(banner) = notification_banner(s, &p) {
        page = page.child(banner);
    }
    page = page
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(tr("Settings"))
                        .font(style(24.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("settings-done")
                        .role("button")
                        .h(sc(36.0))
                        .px(sc(18.0))
                        .center()
                        .radius(sc(4.0))
                        .fill(p.blurple)
                        .hover(p.blurple_hover)
                        .child(text(tr("Done")).font(style(14.0, 600.0)).color(Color::WHITE))
                        .on_press(|s: &mut State| s.location.screen = Screen::Main),
                ),
        )
        .child(body);
    row()
        .w_full()
        .h_full()
        .fill(p.chat)
        .justify_center()
        .child(col().w_full().max_w(sc(620.0)).h_full().scroll(ScrollSpec::default()).child(page))
}
