//! Proving who we are with a USB security key.

use crate::i18n::{tf, tr};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ctap_hid_fido2::fidokey::GetAssertionArgsBuilder;
use ctap_hid_fido2::{Cfg, FidoKeyHidFactory};
use serde_json::{Value, json};

/// Where the answer says it was made; keys only sign for Discord's own site.
const ORIGIN: &str = "https://discord.com";

struct Challenge {
    site: String,
    /// What the key signs, along with its own data.
    client_data: String,
    keys: Vec<Vec<u8>>,
}

fn read(options: &str) -> Result<Challenge, String> {
    let bad = || tr("Discord's security key request can't be read").to_owned();
    let v: Value = serde_json::from_str(options).map_err(|_| bad())?;
    let key = &v["publicKey"];
    let challenge = key["challenge"].as_str().ok_or_else(bad)?;
    let listed = key["allowCredentials"].as_array().into_iter().flatten();
    let keys = listed.filter_map(|c| URL_SAFE_NO_PAD.decode(c["id"].as_str()?.trim_end_matches('=')).ok()).collect();
    let client_data = json!({"type": "webauthn.get", "challenge": challenge.trim_end_matches('='), "origin": ORIGIN, "crossOrigin": false});
    Ok(Challenge {
        site: key["rpId"].as_str().unwrap_or("discord.com").to_owned(),
        client_data: client_data.to_string(),
        keys,
    })
}

fn answer(client_data: &str, id: &[u8], data: &[u8], signature: &[u8], user: &[u8]) -> String {
    let b = |bytes: &[u8]| URL_SAFE_NO_PAD.encode(bytes);
    json!({
        "id": b(id),
        "rawId": b(id),
        "type": "public-key",
        "authenticatorAttachment": "cross-platform",
        "clientExtensionResults": {},
        "response": {
            "authenticatorData": b(data),
            "clientDataJSON": b(client_data.as_bytes()),
            "signature": b(signature),
            "userHandle": (!user.is_empty()).then(|| b(user)),
        },
    })
    .to_string()
}

/// Has the plugged-in key answer Discord's request, waiting for a touch. Blocks.
pub fn sign(options: &str, pin: &str) -> Result<String, String> {
    let c = read(options)?;
    let key = FidoKeyHidFactory::create(&Cfg::init())
        .map_err(|_| tr("Plug in one security key and try again.").to_owned())?;
    let mut args = GetAssertionArgsBuilder::new(&c.site, c.client_data.as_bytes());
    for id in &c.keys {
        args = args.add_credential_id(id);
    }
    args = if pin.is_empty() { args.without_pin_and_uv() } else { args.pin(pin) };
    let found = key
        .get_assertion_with_args(&args.build())
        .map_err(|e| tf!("The security key refused: {e}", e = e))?;
    let a = found.first().ok_or(tr("The security key has nothing for this account."))?;
    // A key asked about a single credential may leave out which one it used.
    let id = match (a.credential_id.is_empty(), &c.keys[..]) {
        (true, [only]) => only,
        _ => &a.credential_id,
    };
    Ok(answer(&c.client_data, id, &a.auth_data, &a.signature, &a.user.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_answers_use_the_browser_format() {
        let options = r#"{"publicKey":{"challenge":"a8a1cHP7","rpId":"discord.com","allowCredentials":[{"type":"public-key","id":"AQID"}]}}"#;
        let c = read(options).unwrap();
        assert_eq!((c.site.as_str(), c.keys), ("discord.com", vec![vec![1, 2, 3]]));
        assert_eq!(c.client_data, r#"{"type":"webauthn.get","challenge":"a8a1cHP7","origin":"https://discord.com","crossOrigin":false}"#);
        let v: Value = serde_json::from_str(&answer(&c.client_data, &[1, 2, 3], &[4], &[5], &[])).unwrap();
        assert_eq!((v["rawId"].as_str(), v["response"]["signature"].as_str(), &v["response"]["userHandle"]), (Some("AQID"), Some("BQ"), &Value::Null));
        assert!(read("{}").is_err());
    }
}
