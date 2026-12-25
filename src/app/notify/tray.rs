//! The tray icon, and running on after the window closes.

use super::*;
use rune::tray::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The running app, for events that arrive outside its window.
pub static APP: OnceLock<rune::AppHandle<super::super::State>> = OnceLock::new();
/// Whether a tray shows our icon: without one, a closed window couldn't be opened again.
static SHOWN: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub(in crate::app) struct State {
    tray: Option<Tray>,
    /// The tray couldn't be made; it isn't tried again.
    failed: bool,
    drawn: Option<(u8, bool)>,
}

/// A speech bubble, with a dot when something is unread (1) or mentions us (2).
fn picture(state: u8) -> TrayIcon {
    const N: u32 = 32;
    let mut pixels = Vec::with_capacity((N * N * 4) as usize);
    let inside = |x: f32, y: f32| {
        let body = {
            let (dx, dy) = ((x - 16.0).abs() - 7.0, (y - 14.0).abs() - 5.0);
            dx.max(0.0).hypot(dy.max(0.0)) < 6.0
        };
        let tail = (22.0..29.0).contains(&y) && x > 9.0 && x < 9.0 + (29.0 - y);
        body || tail
    };
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dot = (fx - 25.0).hypot(fy - 7.0);
            let color = if state > 0 && dot < 6.5 {
                if state == 2 { [237, 66, 69, 255] } else { [255, 255, 255, 255] }
            } else if state > 0 && dot < 8.5 {
                [0; 4]
            } else if inside(fx, fy) {
                [88, 101, 242, 255]
            } else {
                [0; 4]
            };
            pixels.extend_from_slice(&color);
        }
    }
    TrayIcon::rgba(N, N, pixels)
}

fn menu(quiet: bool) -> Vec<TrayItem> {
    let action = |id: &str, label: &str| TrayItem::Action {
        id: id.into(),
        label: label.into(),
        enabled: true,
    };
    vec![
        action("open", tr("Open runecord")),
        TrayItem::Check {
            id: "quiet".into(),
            label: tr("Mute notifications").into(),
            enabled: true,
            checked: quiet,
        },
        TrayItem::Separator,
        action("quit", tr("Quit")),
    ]
}

fn on_event(event: TrayEvent) {
    let Some(app) = APP.get() else { return };
    match event {
        TrayEvent::Activate { token } => app.activate(token.unwrap_or_default()),
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => app.activate(String::new()),
            "quiet" => app.update(|s, _| {
                let mode = match s.notification_mode {
                    NotificationMode::Off => NotificationMode::All,
                    _ => NotificationMode::Off,
                };
                set_notification_mode(s, mode);
            }),
            "quit" => app.quit(),
            _ => {}
        },
        TrayEvent::HostChanged(shown) => {
            // The tray went away while the window was closed: bring the window back.
            if SHOWN.swap(shown, Ordering::Relaxed) && !shown {
                app.open();
            }
        }
        _ => {}
    }
}

/// Whether closing the window should leave runecord running.
pub fn keeps_running() -> bool {
    crate::config::get().close_to_tray && SHOWN.load(Ordering::Relaxed)
}

impl super::super::State {
    pub(super) fn tray_tick(&mut self) {
        // Only the running app has a handle: tests and scenes never touch the desktop.
        if APP.get().is_none() || self.notify.tray.failed || self.is_behind() {
            return;
        }
        let wanted = crate::config::get().close_to_tray;
        if !wanted {
            self.notify.tray.tray = None;
            self.notify.tray.drawn = None;
            SHOWN.store(false, Ordering::Relaxed);
            return;
        }
        let unread = self.dms_unread()
            || self.channels.values().flatten().any(|c| self.has_unread(c));
        let state = if self.total_badge() + self.others_badge() > 0 { 2 } else { u8::from(unread) };
        let look = (state, self.notification_mode == NotificationMode::Off);
        if self.notify.tray.drawn == Some(look) {
            return;
        }
        let slot = &mut self.notify.tray;
        match &slot.tray {
            Some(tray) => {
                let _ = tray.set_icon(picture(state));
                tray.set_menu(menu(look.1));
            }
            None => {
                let spec = TraySpec::new("com.runecord.app", "runecord", picture(state))
                    .tooltip("runecord")
                    .menu(menu(look.1));
                match Tray::new(spec, on_event) {
                    Ok(tray) => {
                        if let Some(shown) = tray.host_shown() {
                            SHOWN.store(shown, Ordering::Relaxed);
                        }
                        slot.tray = Some(tray);
                    }
                    Err(e) => {
                        slot.failed = true;
                        eprintln!("no tray icon: {e}");
                    }
                }
            }
        }
        slot.drawn = Some(look);
    }
}

/// Starting with the session, hidden in the tray.
fn login_item() -> rune::login_item::LoginItemOptions {
    rune::login_item::LoginItemOptions::new()
        .app_id("com.runecord.app")
        .display_name("runecord")
        .arg("--hidden")
}

pub(in crate::app) fn settings_rows(p: &Pal) -> Vec<El> {
    let on = crate::config::get().close_to_tray;
    let login = rune::login_item::status_with(&login_item()).is_enabled();
    let toggle = |key: &str, on: bool, press: fn(&mut super::super::State, bool)| {
        segment(key, if on { tr("On") } else { tr("Off") }, on, p, move |s| press(s, !on))
    };
    vec![
        setting_row(
            tr("Close to tray"),
            tr("Closing the window keeps runecord running for notifications."),
            p,
            toggle("set-tray", on, |s, on| tweak(s, |c| c.close_to_tray = on)),
        ),
        setting_row(
            tr("Start at login"),
            tr("Opens hidden in the tray when \"Close to tray\" is on."),
            p,
            toggle("set-login", login, |s, on| {
                if let Err(e) = rune::login_item::set_enabled_with(on, &login_item()) {
                    s.notice = Some(tf!("Could not change what starts at login: {e}", e = e));
                }
            }),
        ),
    ]
}
