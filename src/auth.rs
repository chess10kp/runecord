//! Token storage in the OS keyring (falling back to a 0600 file when no keyring is running), with a
//! `DISCORD_TOKEN` env override for development.

const SERVICE: &str = "runecord";
const ACCOUNT: &str = "discord-token";

fn entry() -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, ACCOUNT).ok()
}

pub fn load() -> Option<String> {
    if let Ok(t) = std::env::var("DISCORD_TOKEN")
        && !t.trim().is_empty() {
            return Some(t);
        }
    if let Some(t) = entry().and_then(|e| e.get_password().ok()).filter(|t| !t.is_empty()) {
        return Some(t);
    }
    std::fs::read_to_string(token_file()).ok().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
}

fn token_file() -> std::path::PathBuf {
    crate::config::path().with_file_name("token")
}

fn save_file(token: &str) -> Result<(), String> {
    save_file_at(&token_file(), token)
}

fn save_file_at(path: &std::path::Path, token: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map_err(|e| e.to_string())?;
    f.write_all(token.as_bytes()).map_err(|e| e.to_string())
}

pub fn save(token: &str) -> Result<(), String> {
    match entry().ok_or("no keyring available".to_owned()).and_then(|e| e.set_password(token).map_err(|e| e.to_string())) {
        Ok(()) => Ok(()),
        // No secret service (common outside a full desktop session): keep it in a private file.
        Err(_) => save_file(token),
    }
}

pub fn clear() {
    if let Some(e) = entry() {
        let _ = e.delete_credential();
    }
    let _ = std::fs::remove_file(token_file());
}

#[cfg(test)]
mod tests {
    #[test]
    fn token_file_is_private_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("runecord-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("token");
        super::save_file_at(&path, "tok123").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "tok123");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
