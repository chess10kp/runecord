//! Token storage in the OS keyring (falling back to 0600 files when no keyring is running), one
//! per account, with a `DISCORD_TOKEN` env override for development.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const SERVICE: &str = "runecord";
/// Where versions with a single account kept its token.
const SINGLE: &str = "discord-token";

/// An account logged in on this computer. Its token is kept apart, by id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub id: String,
    pub name: String,
}

fn name_of(id: &str) -> String {
    if id.is_empty() { SINGLE.to_owned() } else { format!("{SINGLE}-{id}") }
}

fn entry(id: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, &name_of(id)).ok()
}

fn list_file() -> PathBuf {
    crate::config::path().with_file_name("accounts.json")
}

fn token_file(id: &str) -> PathBuf {
    let name = if id.is_empty() { "token".to_owned() } else { format!("token-{id}") };
    crate::config::path().with_file_name(name)
}

/// The accounts to log in to, the one last used first. An account from an older version has no
/// id until it logs in again.
pub fn accounts() -> Vec<(Account, String)> {
    if let Ok(t) = std::env::var("DISCORD_TOKEN")
        && !t.trim().is_empty()
    {
        return vec![(Account::default(), t)];
    }
    let listed: Vec<Account> = std::fs::read(list_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut found: Vec<_> = listed.into_iter().filter_map(|a| token(&a.id).map(|t| (a, t))).collect();
    if found.is_empty()
        && let Some(t) = token("")
    {
        found.push((Account::default(), t));
    }
    found
}

fn token(id: &str) -> Option<String> {
    let kept = entry(id).and_then(|e| e.get_password().ok()).filter(|t| !t.is_empty());
    kept.or_else(|| {
        let text = std::fs::read_to_string(token_file(id)).ok()?;
        Some(text.trim().to_owned()).filter(|t| !t.is_empty())
    })
}

fn write_private(path: &Path, text: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map_err(|e| e.to_string())?;
    f.write_all(text).map_err(|e| e.to_string())
}

/// Keeps an account's token.
pub fn save(id: &str, token: &str) -> Result<(), String> {
    match entry(id).ok_or("no keyring available".to_owned()).and_then(|e| e.set_password(token).map_err(|e| e.to_string())) {
        Ok(()) => {}
        // No secret service (common outside a full desktop session): keep it in a private file.
        Err(_) => write_private(&token_file(id), token.as_bytes())?,
    }
    if !id.is_empty() {
        clear("");
    }
    Ok(())
}

/// Records which accounts there are, the one in use first.
pub fn save_list(accounts: &[Account]) -> Result<(), String> {
    write_private(&list_file(), &serde_json::to_vec(accounts).map_err(|e| e.to_string())?)
}

/// Forgets an account's token.
pub fn clear(id: &str) {
    if let Some(e) = entry(id) {
        let _ = e.delete_credential();
    }
    let _ = std::fs::remove_file(token_file(id));
}

#[cfg(test)]
mod tests {
    #[test]
    fn token_files_are_private_and_apart() {
        let dir = std::env::temp_dir().join(format!("runecord-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("token");
        super::write_private(&path, b"tok123").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "tok123");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(dir).unwrap();
        assert_ne!(super::name_of("1"), super::name_of("2"));
        assert_eq!(super::name_of(""), super::SINGLE);
    }
}
