mod api;
mod app;
mod auth;
mod client;
mod clock;
mod config;
mod emoji;
mod folders;
mod games;
mod gateway;
mod gif;
mod gift;
mod guild;
mod history;
mod image_cache;
mod i18n;
mod markdown;
mod model;
mod passkey;
mod presence;
mod proto;
mod qr;
mod slash;
mod spotify;
#[cfg(test)]
mod tests;
mod worker;

/// Whether this run only draws a scene (`--scene`, `--snap`): it must never log in, and has to
/// look the same on every computer.
fn drawing_scene() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::args().any(|a| a == "--scene" || a == "--snap"));
    *ON
}

fn main() {
    // Big blocks go back to the system as soon as they're freed. By default glibc raises this
    // limit as they come and go, and then keeps what decoded pictures and the GPU driver used.
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt takes no pointers, and no other thread runs yet.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
    if let Err(e) = config::init() {
        eprintln!("{e}");
    }
    // Before `app::spec`'s setup, as a scene is built ahead of that and keeps translated text.
    i18n::choose(&config::get().language);
    let headless = drawing_scene();
    if !headless {
        let identity = rune_notify::Identity::new("com.runecord.app", "runecord");
        if let Err(e) = rune_notify::register(&identity) {
            eprintln!("notification registration skipped: {e}");
        }
        rune_notify::prepare();
        worker::sounds::enable();
    }
    let app = rune::App::new(app::spec())
        .cpu_first(app::RENDERER)
        // Animated pictures and stickers need no more; input lifts both caps at once, and video
        // asks for its own frames (see the wakers in `app::spec`).
        .ambient_fps(30.0)
        .unfocused_fps(15.0)
        .on_key_capture(|s: &mut app::State, ev: &rune::KeyEvent, tx: &mut rune::Tx| s.on_key(ev, tx))
        .on_window_pointer(|_| app::people::status::note_input())
        .keep_running()
        // In the tray nothing is drawn, and the graphics driver holds most of our memory.
        .release_gpu_when_closed()
        .on_close(|s: &mut app::State, tx: &mut rune::Tx| {
            s.window_closed();
            if !app::notify::tray::keeps_running() {
                tx.quit();
            }
        });
    // Without "Close to tray" there would be no way to open a hidden window.
    let hidden = std::env::args().any(|a| a == "--hidden") && config::get().close_to_tray;
    let app = if hidden { app.windowless() } else { app };
    if !headless {
        let handle = app.handle();
        let _ = app::notify::tray::APP.set(handle.clone());
        if hidden {
            handle.update(|s: &mut app::State, _| s.window_focus(false));
        }
        rune_notify::on_click(move |click| {
            let Some(channel) = click.get("channel").map(str::to_owned) else { return };
            let guild = click.get("guild").map(str::to_owned);
            let account = click.get("account").map(str::to_owned);
            handle.activate(click.activation_token().unwrap_or_default());
            handle.update(move |s: &mut app::State, tx: &mut rune::Tx| {
                if account.as_deref().is_none_or(|a| s.switch_to(a, tx)) {
                    s.open_notification(&channel, guild.as_deref(), tx);
                }
            });
        });
    }
    app.run();
    // Leaves no dead socket behind.
    presence::share(false);
}
