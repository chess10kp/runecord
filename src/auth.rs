//! Token storage in the OS keyring, with a `DISCORD_TOKEN` env override for development.

const SERVICE: &str = "runecord";
const ACCOUNT: &str = "discord-token";

fn entry() -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, ACCOUNT).ok()
}

pub fn load() -> Option<String> {
    if let Ok(t) = std::env::var("DISCORD_TOKEN") {
        if !t.trim().is_empty() {
            return Some(t);
        }
    }
    entry()?.get_password().ok().filter(|t| !t.is_empty())
}

pub fn save(token: &str) -> Result<(), String> {
    entry().ok_or("no keyring available")?.set_password(token).map_err(|e| e.to_string())
}

pub fn clear() {
    if let Some(e) = entry() {
        let _ = e.delete_credential();
    }
}
