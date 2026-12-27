mod api;
mod app;
mod auth;
mod client;
mod config;
mod emoji;
mod folders;
mod gateway;
mod gif;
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
#[cfg(test)]
mod tests;
mod worker;

fn main() {
    if let Err(e) = config::init() {
        eprintln!("{e}");
    }
    let headless = std::env::args().any(|a| a == "--scene" || a == "--snap");
    if !headless {
        let identity = rune_notify::Identity::new("com.runecord.app", "runecord");
        if let Err(e) = rune_notify::register(&identity) {
            eprintln!("notification registration skipped: {e}");
        }
        rune_notify::prepare();
        worker::sounds::enable();
    }
    let app = rune::App::new(app::spec())
        // Don't load a graphics driver for plain chat. Rune promotes the window
        // automatically when a frame needs GPU-only content.
        .cpu_first(rune::CpuFirst::Only)
        .on_key_capture(|s: &mut app::State, ev: &rune::KeyEvent, tx: &mut rune::Tx| s.on_key(ev, tx))
        .on_window_pointer(|_| app::people::status::note_input())
        .keep_running()
        .on_close(|s: &mut app::State, tx: &mut rune::Tx| {
            s.window_focus(false);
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
