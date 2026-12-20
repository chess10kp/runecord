mod api;
mod app;
mod auth;
mod client;
mod config;
mod gateway;
mod markdown;
mod model;
#[cfg(test)]
mod tests;
mod worker;

fn main() {
    if let Err(e) = config::init() {
        eprintln!("{e}");
    }
    rune::App::new(app::spec())
        .on_key_capture(|s: &mut app::State, ev: &rune::KeyEvent, tx: &mut rune::Tx| s.on_key(ev, tx))
        .run();
}
