//! Whether this desktop lets anything be drawn above a game.

use crate::app::notify::tray::APP;
use crate::i18n::tr;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

const LAYER_SHELL: &str = "zwlr_layer_shell_v1";
/// For the compositor's whole answer.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Session {
    /// Wayland with layer-shell, which has a place above fullscreen windows.
    Layer,
    X11,
    /// Wayland without layer-shell, where an X11 window can still stay on top.
    Xwayland,
    /// Gamescope shows one game and only its own overlays.
    Gamescope,
    /// Wayland with neither: a window there can't even ask to stay on top.
    Bare,
}

impl Session {
    pub fn works(self) -> bool {
        matches!(self, Self::Layer | Self::X11 | Self::Xwayland)
    }

    pub fn note(self) -> &'static str {
        match self {
            Self::Layer => tr("Works on this desktop, also above fullscreen games. A game that runs outside the desktop, like one in its own gamescope session, can't be drawn over."),
            Self::X11 => tr("Works on this desktop above windowed and borderless games. One in exclusive fullscreen may cover it."),
            Self::Xwayland => tr("This desktop, like GNOME, has no layer-shell, so the overlay goes through XWayland. Some fullscreen games may cover it; borderless ones work best."),
            Self::Gamescope => tr("Can't work here: gamescope, as in Steam's Game Mode, has no place for other programs' overlays."),
            Self::Bare => tr("Can't work here: the desktop offers neither layer-shell nor XWayland, so nothing can be kept above other windows."),
        }
    }
}

/// The session we run in. The first call starts looking, away from the window's thread: a busy
/// compositor may take its time. The app is brought up to date when it's known.
pub fn current() -> Option<Session> {
    static LOOK: Once = Once::new();
    static FOUND: OnceLock<Session> = OnceLock::new();
    LOOK.call_once(|| {
        let look = || {
            let _ = FOUND.set(find(|key| std::env::var(key).ok(), layer_shell));
            if let Some(app) = APP.get() {
                app.update(|s, tx| {
                    s.now = tx.clock();
                    s.overlay_tick();
                });
            }
        };
        let _ = std::thread::Builder::new().name("overlay-session".into()).spawn(look);
    });
    FOUND.get().copied()
}

fn find(env: impl Fn(&str) -> Option<String>, layer_shell: impl FnOnce(&Path) -> bool) -> Session {
    let env = |key: &str| env(key).filter(|v| !v.is_empty());
    if env("GAMESCOPE_WAYLAND_DISPLAY").is_some() || env("XDG_CURRENT_DESKTOP").is_some_and(|d| d.split(':').any(|d| d.eq_ignore_ascii_case("gamescope"))) {
        return Session::Gamescope;
    }
    let wayland = env("WAYLAND_DISPLAY");
    // A full path, or a name in the runtime directory; without one there is nowhere to ask.
    let socket = wayland.as_ref().map(|name| PathBuf::from(env("XDG_RUNTIME_DIR").unwrap_or_default()).join(name));
    if socket.filter(|s| s.is_absolute()).is_some_and(|s| layer_shell(&s)) {
        return Session::Layer;
    }
    // GNOME names its X server before starting it, which the first connection does. So the name
    // is trusted here; when nothing answers, the surface Rune makes says so.
    match (wayland.is_some(), env("DISPLAY").is_some()) {
        (true, true) => Session::Xwayland,
        (false, true) => Session::X11,
        (_, false) => Session::Bare,
    }
}

fn layer_shell(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok_and(|mut stream| offers(&mut stream, LAYER_SHELL, PATIENCE).unwrap_or(false))
}

/// Like `read_exact`, but done by `until` however slowly the bytes come.
fn fill(stream: &mut UnixStream, mut to: &mut [u8], until: Instant) -> std::io::Result<()> {
    while !to.is_empty() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(to) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => to = &mut to[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Whether a Wayland compositor has this interface. Asks for its list (`wl_display.get_registry`)
/// and for a sign of the list's end (`wl_display.sync`). A message is the object's id, the
/// length and the kind of message in one number, then its values.
fn offers(stream: &mut UnixStream, wanted: &str, within: Duration) -> std::io::Result<bool> {
    const DISPLAY: u32 = 1;
    const REGISTRY: u32 = 2;
    const END: u32 = 3;
    let until = Instant::now() + within;
    stream.set_write_timeout(Some(within))?;
    let ask = [DISPLAY, (12 << 16) | 1, REGISTRY, DISPLAY, 12 << 16, END];
    stream.write_all(&ask.map(u32::to_ne_bytes).concat())?;
    let number = |from: &[u8], at: usize| from.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_ne_bytes);
    loop {
        let mut head = [0; 8];
        fill(stream, &mut head, until)?;
        let (object, rest) = (number(&head, 0), number(&head, 4));
        let mut body = vec![0; (rest >> 16).saturating_sub(8) as usize];
        fill(stream, &mut body, until)?;
        match (object, rest & 0xffff) {
            // A number, the name with a zero at its end, and a version.
            (REGISTRY, 0) => {
                let length = (number(&body, 4) as usize).saturating_sub(1);
                if body.get(8..8 + length) == Some(wanted.as_bytes()) {
                    return Ok(true);
                }
            }
            // The end of the list, or an error.
            (END | DISPLAY, 0) => return Ok(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_desktop_gets_the_overlay_it_can_have() {
        let on = |vars: &[(&str, &str)], layer: bool| {
            let env = |key: &str| vars.iter().find(|v| v.0 == key).map(|v| v.1.to_owned());
            find(env, |socket| {
                assert_eq!(socket, Path::new("/run/user/1/wayland-0"));
                layer
            })
        };
        let wayland = [("WAYLAND_DISPLAY", "wayland-0"), ("XDG_RUNTIME_DIR", "/run/user/1"), ("DISPLAY", ":1")];
        assert_eq!(on(&wayland, true), Session::Layer);
        assert_eq!(on(&wayland, false), Session::Xwayland);
        assert_eq!(on(&wayland[..2], false), Session::Bare);
        assert_eq!(on(&[("WAYLAND_DISPLAY", "/run/user/1/wayland-0")], true), Session::Layer);
        assert_eq!(on(&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_RUNTIME_DIR", "")], true), Session::Bare, "not looked for in the working directory");
        assert_eq!(on(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", ":1.0")], true), Session::X11);
        assert_eq!(on(&[("DISPLAY", ":1"), ("XDG_CURRENT_DESKTOP", "gamescope")], true), Session::Gamescope);
        assert!(!Session::Bare.works() && !Session::Gamescope.works() && Session::Xwayland.works());
    }

    #[test]
    fn a_compositor_that_trickles_is_given_up_on() {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        // Each byte comes in time, but the message they belong to would take minutes.
        let trickle = std::thread::spawn(move || {
            let _ = theirs.write_all(&[2, 0xfff8 << 16].map(u32::to_ne_bytes).concat());
            while theirs.write_all(&[0]).is_ok() {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        assert!(offers(&mut ours, LAYER_SHELL, Duration::from_millis(50)).is_err());
        drop(ours);
        trickle.join().unwrap();
    }

    #[test]
    fn a_compositor_is_asked_what_it_offers() {
        let message = |object: u32, kind: u32, body: &[u8]| {
            let mut out = [object, ((8 + body.len()) as u32) << 16 | kind].map(u32::to_ne_bytes).concat();
            out.extend(body);
            out
        };
        let global = |number: u32, name: &str| {
            let mut body = [number, name.len() as u32 + 1].map(u32::to_ne_bytes).concat();
            body.extend(name.as_bytes());
            body.resize(8 + (name.len() + 1).next_multiple_of(4), 0);
            body.extend(1u32.to_ne_bytes());
            message(2, 0, &body)
        };
        let ask = |globals: &[&str]| {
            let (mut ours, mut theirs) = UnixStream::pair().unwrap();
            for (at, name) in globals.iter().enumerate() {
                theirs.write_all(&global(at as u32, name)).unwrap();
            }
            theirs.write_all(&message(3, 0, &[0; 4])).unwrap();
            offers(&mut ours, LAYER_SHELL, PATIENCE).unwrap()
        };
        assert!(ask(&["wl_compositor", "zwlr_layer_shell_v1", "wl_seat"]));
        assert!(!ask(&["wl_compositor", "zwlr_layer_shell_v10", "wl_seat"]));
        assert!(!ask(&[]));
    }
}
