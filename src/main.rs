mod api;
mod app;
mod auth;
mod client;
mod config;
mod gateway;
mod model;
#[cfg(test)]
mod tests;
mod worker;

fn main() {
    if let Err(e) = config::init() {
        eprintln!("{e}");
    }
    rune::run(app::spec());
}
