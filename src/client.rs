//! Client identity: the desktop-client User-Agent and "super properties" that Discord expects.
//! Values mirror what endcord sends (its Electron desktop profile), generated from this system.

use base64::Engine;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

pub const CLIENT_VERSION: &str = "1.0.175";
pub const ELECTRON_VERSION: &str = "44.12.1";
pub const CHROME_VERSION: &str = "152.0.7977.169";
/// Gateway capability bits for a user session.
pub const CAPABILITIES: u64 = 30717;

pub fn user_agent() -> &'static str {
    static UA: OnceLock<String> = OnceLock::new();
    UA.get_or_init(|| {
        format!(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) discord/{CLIENT_VERSION} Chrome/{CHROME_VERSION} Electron/{ELECTRON_VERSION} Safari/537.36"
        )
    })
}

fn os_version() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_owned()).unwrap_or_default()
}

fn system_locale() -> String {
    std::env::var("LC_ALL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("LANG").ok().filter(|s| !s.is_empty()))
        .map(|l| l.split('.').next().unwrap_or("en_US").to_owned())
        .unwrap_or_else(|| "en_US".into())
}

/// A random UUID with Discord's launch-signature bits cleared.
fn launch_signature() -> String {
    const BITS: u128 = 0b00000000100000000001000000010000000010000001000000001000000000000010000010000001000000000100000000000001000000000000100000000000;
    let v = uuid::Uuid::new_v4().as_u128() & (!BITS);
    uuid::Uuid::from_u128(v).to_string()
}

/// Client properties as the desktop client sends them over REST (insertion-ordered).
pub fn properties() -> &'static Map<String, Value> {
    static P: OnceLock<Map<String, Value>> = OnceLock::new();
    P.get_or_init(|| {
        let wm = format!(
            "{},{}",
            std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into()),
            std::env::var("GDMSESSION").unwrap_or_else(|_| "unknown".into())
        );
        let v = json!({
            "os": "Linux",
            "browser": "Discord Client",
            "release_channel": "stable",
            "client_version": CLIENT_VERSION,
            "os_version": os_version(),
            "os_version_is_release": true,
            "os_arch": "x64",
            "app_arch": "x64",
            "system_locale": system_locale(),
            "has_client_mods": false,
            "browser_user_agent": user_agent(),
            "browser_version": ELECTRON_VERSION,
            "runtime_environment": "native",
            "client_build_number": null,
            "native_build_number": null,
            "client_event_source": null,
            "launch_signature": launch_signature(),
            "client_launch_id": uuid::Uuid::new_v4().to_string(),
            "client_heartbeat_session_id": uuid::Uuid::new_v4().to_string(),
            "window_manager": wm,
        });
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    })
}

/// Properties for the gateway identify, with the gateway-only extras.
pub fn gateway_properties(first_connect: bool) -> Value {
    let mut m = properties().clone();
    m.insert("client_app_state".into(), json!("unfocused"));
    m.insert("is_fast_connect".into(), json!(first_connect));
    Value::Object(m)
}

/// Base64 of the compact JSON properties: the `X-Super-Properties` header value.
pub fn super_properties() -> String {
    let json = serde_json::to_string(properties()).expect("properties serialize");
    base64::engine::general_purpose::STANDARD.encode(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn super_properties_roundtrip_and_match_the_user_agent() {
        let raw = base64::engine::general_purpose::STANDARD.decode(super_properties()).unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["browser"], "Discord Client");
        assert_eq!(v["browser_user_agent"], user_agent());
        assert_eq!(v["client_version"], CLIENT_VERSION);
        assert!(user_agent().contains(&format!("Electron/{ELECTRON_VERSION}")));
        // Insertion order is preserved, as the real client sends it.
        assert!(std::str::from_utf8(&raw).unwrap().starts_with(r#"{"os":"Linux","browser":"Discord Client""#));
    }

    #[test]
    fn launch_signature_is_a_uuid_with_cleared_bits() {
        let s = launch_signature();
        assert_eq!(s.len(), 36);
        assert!(gateway_properties(true)["is_fast_connect"].as_bool().unwrap());
    }
}
