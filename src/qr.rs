//! Logging in by scanning a code with Discord's phone app.

use crate::i18n::tr;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use rsa::pkcs8::EncodePublicKey;
use rsa::{Oaep, RsaPrivateKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub const URL: &str = "wss://remote-auth-gateway.discord.gg/?v=2";

/// Where the login is.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The link to show as a code.
    Code(String),
    /// Someone scanned it and has to confirm on their phone.
    Scanned(String),
    /// What Discord trades for a token.
    Ticket(String),
}

/// One attempt's key pair.
pub struct Key(RsaPrivateKey);

impl Key {
    /// Takes a moment: blocks.
    pub fn new() -> Result<Self, String> {
        RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).map(Self).map_err(|e| e.to_string())
    }

    fn public(&self) -> Result<Vec<u8>, String> {
        let der = self.0.to_public_key().to_public_key_der().map_err(|e| e.to_string())?;
        Ok(der.as_bytes().to_vec())
    }

    fn open(&self, sealed: &Value) -> Result<Vec<u8>, String> {
        let bytes = STANDARD.decode(sealed.as_str().unwrap_or_default()).map_err(|e| e.to_string())?;
        self.0.decrypt(Oaep::new::<Sha256>(), &bytes).map_err(|e| e.to_string())
    }

    /// The token in Discord's answer to a ticket.
    pub fn token(&self, answer: &Value) -> Result<String, String> {
        String::from_utf8(self.open(&answer["encrypted_token"])?).map_err(|e| e.to_string())
    }
}

/// Runs until a ticket arrives, reporting each step. An error says why it stopped.
pub async fn run(url: &str, key: &Key, on: impl Fn(Step)) -> Result<(), String> {
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    request.headers_mut().insert("Origin", "https://discord.com".parse().expect("a header value"));
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.map_err(|e| e.to_string())?;
    let public = key.public()?;
    let mut beat = tokio::time::interval(Duration::from_secs(3600));
    loop {
        let frame = tokio::select! {
            _ = beat.tick() => {
                ws.send(Ws::text(json!({"op": "heartbeat"}).to_string())).await.map_err(|e| e.to_string())?;
                continue;
            }
            frame = ws.next() => frame,
        };
        let text = match frame {
            Some(Ok(Ws::Text(t))) => t,
            Some(Ok(Ws::Close(_))) | None => return Err(tr("The code expired.").into()),
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.to_string()),
        };
        let v: Value = serde_json::from_str(text.as_str()).map_err(|e| e.to_string())?;
        let reply = match v["op"].as_str().unwrap_or_default() {
            "hello" => {
                let every = Duration::from_millis(v["heartbeat_interval"].as_u64().unwrap_or(41_250).max(1000));
                beat = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
                json!({"op": "init", "encoded_public_key": STANDARD.encode(&public)})
            }
            "nonce_proof" => {
                let nonce = key.open(&v["encrypted_nonce"])?;
                json!({"op": "nonce_proof", "nonce": URL_SAFE_NO_PAD.encode(nonce)})
            }
            "pending_remote_init" => {
                // Anything else would log in on someone else's key.
                let ours = URL_SAFE_NO_PAD.encode(Sha256::digest(&public));
                if v["fingerprint"] != ours.as_str() {
                    return Err(tr("Discord answered for a different key.").into());
                }
                on(Step::Code(format!("https://discord.com/ra/{ours}")));
                continue;
            }
            "pending_ticket" => {
                let user = String::from_utf8_lossy(&key.open(&v["encrypted_user_payload"])?).into_owned();
                on(Step::Scanned(user.rsplit(':').next().unwrap_or_default().to_owned()));
                continue;
            }
            "pending_login" => {
                on(Step::Ticket(v["ticket"].as_str().unwrap_or_default().to_owned()));
                return Ok(());
            }
            "cancel" => return Err(tr("The login was cancelled on the phone.").into()),
            _ => continue,
        };
        ws.send(Ws::text(reply.to_string())).await.map_err(|e| e.to_string())?;
    }
}

/// The dark squares of `text` as a code, row by row, and its width.
pub fn squares(text: &str) -> (Vec<bool>, usize) {
    match qrcode::QrCode::new(text) {
        Ok(code) => {
            let width = code.width();
            (code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect(), width)
        }
        Err(_) => (Vec::new(), 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::DecodePublicKey;
    use std::sync::Mutex;

    #[tokio::test]
    async fn the_handshake_ends_with_a_ticket_and_a_token_only_we_can_read() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/?v=2", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            async fn read<S: StreamExt<Item = Result<Ws, E>> + Unpin, E: std::fmt::Debug>(ws: &mut S) -> Value {
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap()
            }
            ws.send(Ws::text(json!({"op": "hello", "heartbeat_interval": 41250}).to_string())).await.unwrap();
            let init = read(&mut ws).await;
            let der = STANDARD.decode(init["encoded_public_key"].as_str().unwrap()).unwrap();
            let public = rsa::RsaPublicKey::from_public_key_der(&der).unwrap();
            let seal = |b: &[u8]| STANDARD.encode(public.encrypt(&mut rsa::rand_core::OsRng, Oaep::new::<Sha256>(), b).unwrap());
            ws.send(Ws::text(json!({"op": "nonce_proof", "encrypted_nonce": seal(b"nonce")}).to_string())).await.unwrap();
            assert_eq!(read(&mut ws).await["nonce"], URL_SAFE_NO_PAD.encode("nonce"));
            let print = URL_SAFE_NO_PAD.encode(Sha256::digest(&der));
            for m in [
                json!({"op": "pending_remote_init", "fingerprint": print}),
                json!({"op": "pending_ticket", "encrypted_user_payload": seal(b"1:0:abc:ann")}),
                json!({"op": "pending_login", "ticket": "T"}),
            ] {
                ws.send(Ws::text(m.to_string())).await.unwrap();
            }
            (print, seal(b"the-token"))
        });
        let key = Key::new().unwrap();
        let steps = Mutex::new(Vec::new());
        run(&url, &key, |s| steps.lock().unwrap().push(s)).await.unwrap();
        let (print, sealed) = server.await.unwrap();
        assert_eq!(steps.into_inner().unwrap(), [
            Step::Code(format!("https://discord.com/ra/{print}")),
            Step::Scanned("ann".into()),
            Step::Ticket("T".into()),
        ]);
        assert_eq!(key.token(&json!({"encrypted_token": sealed})).unwrap(), "the-token");
        let (dots, width) = squares("https://discord.com/ra/x");
        assert!(width >= 21 && dots.len() == width * width);
    }
}
