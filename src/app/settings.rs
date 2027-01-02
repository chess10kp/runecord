//! The account's settings and the app's own, one section at a time.

pub(super) mod screen;

use super::*;
use super::dialog::{Dialog, PageKind};
use crate::config::{Follow, NavDensity};
use screen::{heading, item, line, narrow, para, section, sheet, strong, switch, title};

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
    outlined(el(), p)
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .checked(on)
        .focusable(true)
        .min_h(sc(32.0))
        .max_w_full()
        .px(sc(14.0))
        .center()
        .radius(control_radius())
        .chosen_accent(on, p)
        .child(
            text(label.to_owned())
                .font(style(14.0, 500.0))
                .color(if on { Color::WHITE } else { p.muted })
                .wrap(),
        )
        .on_press(press)
}

/// A number with buttons on both sides; `name` is the setting's.
pub(super) fn stepper(
    key: &str,
    name: &str,
    value: String,
    p: &Pal,
    minus: impl Fn(&mut State) + 'static,
    plus: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .gap(sc(8.0))
        .center_y()
        .child(step_button(format!("{key}-minus"), "−", tf!("Decrease {name}: {value}", name = name, value = value), p, minus))
        .child(
            el().w(sc(56.0))
                .center()
                .child(text(value.clone()).font(style(15.0, 600.0)).color(p.text)),
        )
        .child(step_button(format!("{key}-plus"), "+", tf!("Increase {name}: {value}", name = name, value = value), p, plus))
}

fn step_button(key: String, sign: &str, label: String, p: &Pal, press: impl Fn(&mut State) + 'static) -> El {
    outlined(el(), p)
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(sc(32.0))
        .px(sc(14.0))
        .center()
        .radius(control_radius())
        .fill(p.input)
        .reacts(p.selected)
        .child(text(sign.to_owned()).font(style(14.0, 500.0)).color(p.muted))
        .on_press(press)
}

/// A section of the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SettingsPage {
    #[default]
    Account,
    Privacy,
    Family,
    Devices,
    Connections,
    Apps,
    Subscriptions,
    Gifts,
    Billing,
    Appearance,
    Accessibility,
    Voice,
    Notifications,
    Overlay,
    Keybinds,
    Language,
    Streamer,
    Advanced,
}

/// The sections with their names, and the settings in them that searching finds too.
static GROUPS: [(&str, &[(SettingsPage, &str, &[&str])]); 3] = [
    ("User settings", &[
        (SettingsPage::Account, "My account", &["Username", "Email", "Password", "Two-factor login", "Backup codes", "Edit profile"]),
        (SettingsPage::Privacy, "Privacy", &[
            "Members of servers you join can message you",
            "Everyone can send you friend requests",
            "Friends of friends can send you friend requests",
            "Server members can send you friend requests",
            "Activity from local apps",
            "Find running games",
        ]),
        (SettingsPage::Family, "Family Center", &["Connect to a teen", "Connect a parent or guardian", "Weekly summary by email"]),
        (SettingsPage::Devices, "Devices", &["Log out everywhere"]),
        (SettingsPage::Connections, "Connections", &["Connect a service"]),
        (SettingsPage::Apps, "Authorized apps", &["Deauthorize"]),
    ]),
    ("Payment settings", &[
        (SettingsPage::Subscriptions, "Subscriptions", &["Nitro", "Cancel subscription", "Remaining credit"]),
        (SettingsPage::Gifts, "Gift inventory", &["Redeem a code", "Gift links you made"]),
        (SettingsPage::Billing, "Billing", &["Payment methods", "Billing history", "Refund invoice"]),
    ]),
    ("App settings", &[
        (SettingsPage::Appearance, "Appearance", &[
            "Theme",
            "Colour schemes",
            "Accent colour",
            "Text size",
            "Interface scale",
            "Channel list width",
            "Compact messages",
            "Navigation density",
            "Members panel",
        ]),
        (SettingsPage::Accessibility, "Accessibility", &["High contrast", "Reduce motion", "Decorations", "Animated stickers"]),
        (SettingsPage::Voice, "Voice and video", &[
            "Microphone",
            "Speaker",
            "Camera",
            "Background",
            "Colours",
            "Microphone volume",
            "Speaker volume",
            "Test microphone",
            "Send my voice",
            "Sensitivity",
            "Noise suppression",
            "Echo cancellation",
            "Automatic gain",
        ]),
        (SettingsPage::Notifications, "Notifications", &["Incoming alerts", "Sounds", "Message sound", "Call sound", "Mute sound", "Deafen sound", "Join and leave sounds"]),
        (SettingsPage::Overlay, "Game overlay", &["Show over games", "Corner", "People in the call", "New messages", "Games"]),
        (SettingsPage::Keybinds, "Keybinds", &["Push-to-talk key", "Keyboard shortcuts"]),
        (SettingsPage::Language, "Language", &["Spellcheck"]),
        (SettingsPage::Streamer, "Streamer mode", &[]),
        (SettingsPage::Advanced, "Advanced", &["Close to tray", "Start at login"]),
    ]),
];

/// Where the settings are open, the account's or a server's.
#[derive(Default)]
pub struct Settings {
    page: SettingsPage,
    /// The search box over the list of sections.
    pub(super) find: TextEdit,
    /// The list shows instead of the open section, in a narrow window.
    pub(super) list_open: bool,
    /// Whether the system wants dark colours, for what follows it.
    pub(super) dark: std::cell::Cell<bool>,
}

fn name_of(page: SettingsPage) -> &'static str {
    GROUPS.iter().flat_map(|g| g.1).find(|e| e.0 == page).map_or("", |e| tr(e.1))
}

/// The sections whose name or settings contain `query`, in lower case.
fn found(query: &str) -> impl Iterator<Item = (&'static str, Vec<(SettingsPage, &'static str)>)> {
    let has = move |words: &'static str| tr(words).to_lowercase().contains(query);
    GROUPS
        .iter()
        .map(move |(group, pages)| (*group, pages.iter().filter(|e| has(e.1) || e.2.iter().any(|&w| has(w))).map(|e| (e.0, tr(e.1))).collect()))
        .filter(|(_, pages): &(_, Vec<_>)| !pages.is_empty())
}

impl State {
    /// The section on screen, while the account's settings are open.
    pub(super) fn settings_page(&self) -> Option<SettingsPage> {
        let open = self.overlays.pages.last().is_some_and(|p| p.kind == PageKind::UserSettings);
        open.then_some(self.settings.page)
    }

    /// The section the account's settings are at, covered or not.
    pub(super) fn settings_section(&self) -> SettingsPage {
        self.settings.page
    }

    /// Opens the settings where they start: the account, or the list in a narrow window.
    pub(super) fn open_user_settings(&mut self) {
        self.open_settings_page(SettingsPage::default());
        self.settings.list_open = narrow(self);
    }

    pub(super) fn open_settings_page(&mut self, page: SettingsPage) {
        if self.settings_page().is_none() {
            self.settings.find = TextEdit::default();
            self.open_bare_page(tr("Settings"), PageKind::UserSettings, view);
        }
        self.settings.page = page;
        self.settings.list_open = false;
        self.left_family();
        match page {
            SettingsPage::Voice => self.list_audio_devices(),
            page => self.load_account_page(page),
        }
    }

    fn ask_logout(&mut self, tx: &mut Tx) {
        let me = self.session.me.as_ref().map_or("", |u| u.display());
        let ask = format!("{}. {}", tf!("Logged in as {me}", me = me), tr("Removes the saved login from the OS keyring."));
        self.open_dialog(Dialog::confirm(tr("Log out"), ask, tr("Log out"), |s, _, _| {
            s.close_dialog();
            s.logout()
        }), tx);
    }
}

fn set_language(s: &mut State, code: &'static str) {
    tweak(s, move |c| c.language = code.to_owned());
    i18n::choose(code);
    s.apps_language(i18n::locale());
}

/// A setting's name and what it does, with its control beside them, or below where that is too wide.
pub(super) fn setting_row(label: &str, hint: &str, p: &Pal, control: El) -> El {
    row()
        .w_full()
        .flex_wrap()
        .py(sc(12.0))
        .gaps(sc(8.0), sc(16.0))
        .center_y()
        .child(
            col()
                .grow(1.0)
                .flex_basis(sc(180.0))
                .min_w(0.0)
                .gap(sc(2.0))
                .child(text(label.to_owned()).font(style(16.0, 500.0)).color(p.text).w_full().wrap())
                .children((!hint.is_empty()).then(|| text(hint.to_owned()).font(style(13.0, 400.0)).color(p.muted).w_full().wrap())),
        )
        .child(control)
}

/// A setting that is on or off in the configuration.
pub(super) fn flag_row(key: &str, label: &str, hint: &str, on: bool, p: &Pal, flip: fn(&mut Config)) -> El {
    setting_row(label, hint, p, switch(key, label, on, p, move |s, _| tweak(s, flip)))
}

/// Answers beside each other, on more lines where they don't fit.
pub(super) fn choices() -> El {
    row().max_w_full().flex_wrap().gap(sc(6.0))
}

/// Settings under each other, with a line between them.
pub(super) fn setting_list(rows: impl IntoIterator<Item = El>, p: &Pal) -> El {
    rows.into_iter().enumerate().fold(col().w_full(), |out, (i, row)| out.children((i > 0).then(|| divider(p.selected))).child(row))
}

fn appearance(s: &State, p: &Pal) -> El {
    let cfg = crate::config::get();
    let density = |key: &str, label: &str, d: NavDensity| segment(key, label, cfg.nav_density == d, p, move |s: &mut State| tweak(s, move |c| c.nav_density = d)).px(sc(8.0));
    let rows = [
        theme::settings(p, s.settings.dark.get()),
        setting_row(
            tr("Text size"),
            tr("Message text, in points."),
            p,
            stepper("font", tr("Text size"), format!("{:.0}", cfg.font_size), p, |s| tweak(s, |c| c.font_size -= 1.0), |s| tweak(s, |c| c.font_size += 1.0)),
        ),
        setting_row(
            tr("Interface scale"),
            tr("Scales everything, text and spacing."),
            p,
            scale_stepper("scale", &cfg, p),
        ),
        setting_row(
            tr("Channel list width"),
            tr("Pixels, before scale."),
            p,
            stepper("sidebar", tr("Channel list width"), format!("{:.0}", cfg.sidebar_width), p, |s| tweak(s, |c| c.sidebar_width -= 20.0), |s| tweak(s, |c| c.sidebar_width += 20.0)),
        ),
        flag_row("compact", tr("Compact messages"), tr("Hide avatars and tighten spacing."), cfg.compact, p, |c| c.compact = !c.compact),
        setting_row(
            tr("Navigation density"),
            tr("Spacing of the server, channel and DM lists."),
            p,
            choices()
                .child(density("nav-density-compact", tr("Compact"), NavDensity::Compact))
                .child(density("nav-density-default", tr("Default"), NavDensity::Default))
                .child(density("nav-density-spacious", tr("Spacious"), NavDensity::Spacious)),
        ),
        flag_row("members", tr("Members panel"), tr("Show online members of the current server."), cfg.show_members, p, |c| c.show_members = !c.show_members),
    ];
    setting_list(rows, p)
}

fn scale_stepper(key: &str, cfg: &Config, p: &Pal) -> El {
    let by = |step: f32| move |s: &mut State| tweak(s, |c| c.scale = ((c.scale + step) * 10.0).round() / 10.0);
    stepper(key, tr("Interface scale"), format!("{:.1}×", cfg.scale), p, by(-0.1), by(0.1))
}

/// Whether a setting follows the system's, or is on or off here.
fn follow_row(key: &str, label: &str, hint: &str, now: Follow, p: &Pal, set: fn(&mut Config, Follow)) -> El {
    let choice = |to: Follow, name: &str| {
        let key = format!("{key}-{to:?}").to_lowercase();
        segment(&key, name, now == to, p, move |s| tweak(s, |c| set(c, to)))
            .role("radio")
            .label(tf!("{label}: {name}", label = label, name = name))
            .focus_selected(now == to)
    };
    let all = choices()
        .role("radiogroup")
        .label(label.to_owned())
        .focus_group()
        .child(choice(Follow::System, tr("System default")))
        .child(choice(Follow::On, tr("On")))
        .child(choice(Follow::Off, tr("Off")));
    setting_row(label, hint, p, all)
}

fn accessibility(p: &Pal) -> El {
    let cfg = crate::config::get();
    let rows = [
        follow_row("high-contrast", tr("High contrast"), tr("Readable text and outlined controls in every theme."), cfg.high_contrast, p, |c, to| c.high_contrast = to),
        follow_row("reduce-motion", tr("Reduce motion"), tr("Nothing slides, and moving pictures play only under the pointer."), cfg.reduce_motion, p, |c, to| c.reduce_motion = to),
        setting_row(tr("Interface scale"), tr("Ctrl and +, − or 0 change it anywhere. A narrow window limits it."), p, scale_stepper("zoom", &cfg, p)),
        flag_row("decorations", tr("Decorations"), tr("Show people's avatar decorations, nameplates and server tags."), cfg.decorations, p, |c| c.decorations = !c.decorations),
        flag_row("animate-stickers", tr("Animated stickers"), tr("Play them while they're on screen."), cfg.animate_stickers, p, |c| c.animate_stickers = !c.animate_stickers),
    ];
    setting_list(rows, p)
}

fn notifications(s: &State, p: &Pal) -> El {
    let mode = |key: &str, label: &str, mode: NotificationMode| segment(key, label, s.notify.mode == mode, p, move |s: &mut State| set_notification_mode(s, mode));
    let alerts = setting_row(
        tr("Incoming alerts"),
        tr("DMs and mentions only; unread badges stay on."),
        p,
        choices()
            .child(mode("notify-all", tr("All"), NotificationMode::All))
            .child(mode("notify-priority", tr("Priority"), NotificationMode::Priority))
            .child(mode("notify-off", tr("Off"), NotificationMode::Off)),
    );
    let cfg = crate::config::get();
    let on = &cfg.sounds;
    let sounds = [
        flag_row("sound-message", tr("Message sound"), tr("With each alert for a new message."), on.message, p, |c| c.sounds.message = !c.sounds.message),
        flag_row("sound-call", tr("Call sound"), tr("While someone calls you, or you call them."), on.call, p, |c| c.sounds.call = !c.sounds.call),
        flag_row("sound-mute", tr("Mute sound"), tr("When you mute or unmute."), on.mute, p, |c| c.sounds.mute = !c.sounds.mute),
        flag_row("sound-deafen", tr("Deafen sound"), tr("When you deafen or undeafen."), on.deafen, p, |c| c.sounds.deafen = !c.sounds.deafen),
        flag_row("sound-people", tr("Join and leave sounds"), tr("When someone enters or leaves your call."), on.people, p, |c| c.sounds.people = !c.sounds.people),
    ];
    sheet().child(alerts).child(part_of(tr("Sounds"), setting_list(sounds, p), p))
}

/// A named half of a section.
fn part_of(name: &str, rows: El, p: &Pal) -> El {
    col().w_full().gap(sc(4.0)).child(strong(name, p)).child(rows)
}

/// Where mistakes in a translation are reported.
const ISSUES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues");

fn language(p: &Pal) -> El {
    let now = i18n::named(&crate::config::get().language).map(|l| l.code);
    let own = i18n::LANGUAGES.iter().map(|l| segment(&format!("language-{}", l.code), l.name, now == Some(l.code), p, |s| set_language(s, l.code)));
    let unread = i18n::LANGUAGES.iter().filter(|l| !l.reviewed()).map(|l| {
        let report = tr("Report a mistake");
        row()
            .w_full()
            .flex_wrap()
            .gaps(0.0, sc(8.0))
            .center_y()
            .child(text(tf!("{language}: no native speaker has checked this yet.", language = l.name)).font(style(13.0, 400.0)).color(p.muted).max_w_full().wrap())
            .child(screen::link(format!("language-report-{}", l.code), report, p.link, |s, tx| s.follow_link(ISSUES, tx)).label(tf!("{label}: {name}", label = report, name = l.name)).h(sc(24.0)).px(0.0))
    });
    let rows = [
        col()
            .w_full()
            .child(setting_row(
                tr("Language"),
                tr("Of runecord's own text."),
                p,
                choices().child(segment("language-system", tr("System"), now.is_none(), p, |s| set_language(s, ""))).children(own),
            ))
            .children(unread),
        composing::spelling::setting(p),
    ];
    setting_list(rows, p)
}

fn streamer(p: &Pal) -> El {
    let cfg = crate::config::get();
    let (on, auto) = (cfg.streamer_mode, cfg.streamer_auto);
    setting_row(
        tr("Streamer mode"),
        tr("Hides your email, connections, invite links and what notifications say."),
        p,
        choices()
            .child(segment("streamer-off", tr("Off"), !on && !auto, p, |s| tweak(s, |c| (c.streamer_mode, c.streamer_auto) = (false, false))))
            .child(segment("streamer-auto", tr("While sharing"), !on && auto, p, |s| tweak(s, |c| (c.streamer_mode, c.streamer_auto) = (false, true))))
            .child(segment("streamer-on", tr("On"), on, p, |s| tweak(s, |c| c.streamer_mode = true))),
    )
}

fn keybinds(s: &State, p: &Pal) -> El {
    sheet().child(voice::talk_key_row(s, p)).child(part_of(tr("Keyboard shortcuts"), col().w_full().gap(sc(4.0)).children(shortcuts::help_rows(p)), p))
}

fn advanced(p: &Pal) -> El {
    let file = tf!("Config file: {display}", display = crate::config::path().display());
    sheet().child(setting_list(notify::tray::settings_rows(p), p)).child(para(file, p))
}

fn view(s: &State, p: &Pal) -> El {
    let open = s.settings.page;
    let query = s.settings.find.text.trim().to_lowercase();
    let mut list = Vec::new();
    for (group, pages) in found(&query) {
        if !list.is_empty() {
            list.push(line(p));
        }
        list.push(heading(tr(group), p));
        list.extend(pages.into_iter().map(|(page, name)| {
            section(format!("settings-page-{page:?}").to_lowercase(), name, page == open, p, move |s| s.open_settings_page(page))
        }));
    }
    if list.is_empty() {
        list.push(para(tr("No settings match your search."), p));
    }
    if query.is_empty() {
        list.push(line(p));
        list.push(
            item("settings-logout", tr("Log out"), false, p.danger, p)
                .role("button")
                .child(rune::icon(&icons::SIGN_OUT, sc(16.0)).color(p.danger))
                .on_press(|s: &mut State, tx: &mut Tx| s.ask_logout(tx)),
        );
    }
    let search = row()
        .w_full()
        .h(sc(32.0))
        .px(sc(8.0))
        .gap(sc(6.0))
        .center_y()
        .radius(control_radius())
        .fill(p.input)
        .child(
            text_input(&s.settings.find, style(14.0, 400.0))
                .key("settings-search")
                .label(tr("Search settings"))
                .placeholder(tr("Search"), p.muted)
                .color(p.text)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut State| &mut s.settings.find)
                .on_submit(|s: &mut State, _: &mut Tx| {
                    let query = s.settings.find.text.trim().to_lowercase();
                    let first = found(&query).next().map(|(_, pages)| pages[0].0);
                    if let Some(page) = first {
                        s.open_settings_page(page);
                    }
                }),
        )
        .child(rune::icon(&icons::SEARCH, sc(16.0)).color(p.muted));
    let body = match open {
        SettingsPage::Account => account::settings::login_page(s, p),
        SettingsPage::Privacy => account::settings::privacy_page(s, p),
        SettingsPage::Family => account::family::page(s, p),
        SettingsPage::Devices => account::settings::devices_page(s, p),
        SettingsPage::Connections => account::settings::connections_page(s, p),
        SettingsPage::Apps => account::apps::page(s, p),
        SettingsPage::Subscriptions => account::billing::subscriptions_page(s, p),
        SettingsPage::Gifts => gifts::page(s, p),
        SettingsPage::Billing => account::billing::billing_page(s, p),
        SettingsPage::Appearance => appearance(s, p),
        SettingsPage::Accessibility => accessibility(p),
        SettingsPage::Voice => voice::page(s, p),
        SettingsPage::Notifications => notifications(s, p),
        SettingsPage::Overlay => game_overlay::page(s, p),
        SettingsPage::Keybinds => keybinds(s, p),
        SettingsPage::Language => language(p),
        SettingsPage::Streamer => streamer(p),
        SettingsPage::Advanced => advanced(p),
    };
    let parts = screen::Parts {
        title: tr("Settings"),
        page: name_of(open),
        section: format!("{open:?}"),
        search: Some(search),
        list,
        body: sheet().child(title(name_of(open), p)).child(body),
        bar: None,
    };
    screen::frame(s, parts, p)
}

pub(super) fn scene_search(s: &mut State) {
    account::settings::scene_account(s);
    s.settings.find = TextEdit::new("sound".to_owned());
}

pub(super) fn scene_search_empty(s: &mut State) {
    account::settings::scene_account(s);
    s.settings.find = TextEdit::new("printer".to_owned());
}
