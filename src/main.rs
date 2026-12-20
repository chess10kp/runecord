mod api;
mod app;
mod auth;
mod client;
mod gateway;
mod model;
#[cfg(test)]
mod tests;
mod worker;

fn main() {
    rune::run(app::spec());
}
