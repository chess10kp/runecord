//! REST client. The base URL is injectable so tests can point it at a local mock.

use crate::model::{Channel, Guild, Message, User};
use serde::de::DeserializeOwned;
use std::time::Duration;

pub const DEFAULT_BASE: &str = "https://discord.com/api/v9";

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    base: String,
    token: String,
}

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    Http(u16, String),
    Net(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => write!(f, "token rejected (401)"),
            Self::Http(code, body) => write!(f, "HTTP {code}: {body}"),
            Self::Net(e) => write!(f, "network error: {e}"),
        }
    }
}

impl Api {
    pub fn new(base: impl Into<String>, token: impl Into<String>) -> Self {
        use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert("priority", HeaderValue::from_static("u=1"));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("empty"));
        headers.insert("sec-fetch-mode", HeaderValue::from_static("cors"));
        headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        if let Ok(v) = HeaderValue::from_str(&crate::client::super_properties()) {
            headers.insert("x-super-properties", v);
        }
        let http = reqwest::Client::builder()
            .user_agent(crate::client::user_agent())
            .default_headers(headers)
            .timeout(Duration::from_secs(30))
            .build()
            .expect("static reqwest config");
        Self { http, base: base.into(), token: token.into() }
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    async fn send(&self, build: impl Fn() -> reqwest::RequestBuilder) -> Result<String, ApiError> {
        // One retry after a 429, honouring retry_after.
        for attempt in 0..2 {
            let resp = build()
                .header("Authorization", &self.token)
                .send()
                .await
                .map_err(|e| ApiError::Net(e.to_string()))?;
            let status = resp.status().as_u16();
            let body = resp.text().await.map_err(|e| ApiError::Net(e.to_string()))?;
            match status {
                200..=299 => return Ok(body),
                401 => return Err(ApiError::Unauthorized),
                429 if attempt == 0 => {
                    let wait = serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| v["retry_after"].as_f64())
                        .unwrap_or(1.0)
                        .clamp(0.0, 30.0);
                    tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                }
                _ => return Err(ApiError::Http(status, body.chars().take(200).collect())),
            }
        }
        Err(ApiError::Http(429, "rate limited".into()))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let url = format!("{}{}", self.base, path);
        let body = self.send(|| self.http.get(&url)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Net(format!("decode {path}: {e}")))
    }

    pub async fn me(&self) -> Result<User, ApiError> {
        self.get("/users/@me").await
    }

    pub async fn guilds(&self) -> Result<Vec<Guild>, ApiError> {
        self.get("/users/@me/guilds").await
    }

    pub async fn guild_channels(&self, guild: &str) -> Result<Vec<Channel>, ApiError> {
        let mut chans: Vec<Channel> = self.get(&format!("/guilds/{guild}/channels")).await?;
        chans.retain(Channel::is_textual);
        chans.sort_by_key(|c| c.position);
        Ok(chans)
    }

    pub async fn dm_channels(&self) -> Result<Vec<Channel>, ApiError> {
        let mut chans: Vec<Channel> = self.get("/users/@me/channels").await?;
        // Most recently active first: last_message_id isn't modelled, so order by channel id.
        chans.sort_by(|a, b| crate::model::snowflake_cmp(&b.id, &a.id));
        Ok(chans)
    }

    /// Oldest first.
    pub async fn messages(&self, channel: &str, limit: u32) -> Result<Vec<Message>, ApiError> {
        let mut msgs: Vec<Message> =
            self.get(&format!("/channels/{channel}/messages?limit={limit}")).await?;
        msgs.sort_by(|a, b| crate::model::snowflake_cmp(&a.id, &b.id));
        Ok(msgs)
    }

    pub async fn send_message(&self, channel: &str, content: &str, nonce: &str) -> Result<Message, ApiError> {
        let url = format!("{}/channels/{channel}/messages", self.base);
        let payload = serde_json::json!({ "content": content, "nonce": nonce, "tts": false });
        let body = self.send(|| self.http.post(&url).json(&payload)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Net(format!("decode send: {e}")))
    }
}
