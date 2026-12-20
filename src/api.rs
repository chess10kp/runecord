//! REST client. The base URL is injectable so tests can point it at a local mock.

use crate::model::{Channel, Guild, Message, Relationship, User, percent_encode};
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
    /// Discord asked for a captcha, which a native client can't solve.
    Captcha,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => write!(f, "token rejected (401)"),
            Self::Http(code, body) if *code == 400 => write!(f, "{body}"),
            Self::Http(code, body) => write!(f, "HTTP {code}: {body}"),
            Self::Net(e) => write!(f, "network error: {e}"),
            Self::Captcha => write!(f, "Discord wants a captcha. Log in elsewhere and paste a token instead"),
        }
    }
}

/// What Discord answered to an email/password login.
#[derive(Debug, PartialEq)]
pub enum LoginStep {
    Token(String),
    Mfa { ticket: String, totp: bool, sms: bool },
}

/// Pulls a human message out of a Discord error body.
fn error_message(body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    if let Some(m) = v["errors"].as_object().and_then(|o| {
        o.values().find_map(|f| f["_errors"][0]["message"].as_str().map(str::to_owned))
    }) {
        return m;
    }
    v["message"].as_str().map(str::to_owned).unwrap_or_else(|| "Login failed.".into())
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

    async fn post<T: DeserializeOwned>(&self, path: &str, payload: &serde_json::Value) -> Result<T, ApiError> {
        let url = format!("{}{}", self.base, path);
        let body = self.send(|| self.http.post(&url).json(payload)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Net(format!("decode {path}: {e}")))
    }

    /// POST without credentials (the login endpoints). Returns the status and body.
    async fn post_anon(&self, path: &str, payload: &serde_json::Value) -> Result<(u16, String), ApiError> {
        let url = format!("{}{}", self.base, path);
        let resp = self.http.post(&url).json(payload).send().await.map_err(|e| ApiError::Net(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(|e| ApiError::Net(e.to_string()))?;
        Ok((status, body))
    }

    fn token_from(body: &str) -> Result<String, ApiError> {
        serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v["token"].as_str().map(str::to_owned))
            .ok_or_else(|| ApiError::Net("login response had no token".into()))
    }

    pub async fn password_login(&self, email: &str, password: &str) -> Result<LoginStep, ApiError> {
        let payload = serde_json::json!({
            "login": email, "password": password, "undelete": false,
            "login_source": null, "gift_code_sku_id": null,
        });
        let (status, body) = self.post_anon("/auth/login", &payload).await?;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        match status {
            200..=299 if v["mfa"].as_bool() == Some(true) => Ok(LoginStep::Mfa {
                ticket: v["ticket"].as_str().unwrap_or_default().to_owned(),
                totp: v["totp"].as_bool().unwrap_or(false),
                sms: v["sms"].as_bool().unwrap_or(false),
            }),
            200..=299 => Self::token_from(&body).map(LoginStep::Token),
            _ if v.get("captcha_key").is_some() => Err(ApiError::Captcha),
            _ => Err(ApiError::Http(status, error_message(&body))),
        }
    }

    /// `kind` is "totp" or "sms".
    pub async fn mfa_login(&self, kind: &str, ticket: &str, code: &str) -> Result<String, ApiError> {
        let payload = serde_json::json!({
            "code": code, "ticket": ticket, "login_source": null, "gift_code_sku_id": null,
        });
        let (status, body) = self.post_anon(&format!("/auth/mfa/{kind}"), &payload).await?;
        match status {
            200..=299 => Self::token_from(&body),
            _ => Err(ApiError::Http(status, error_message(&body))),
        }
    }

    pub async fn mfa_send_sms(&self, ticket: &str) -> Result<(), ApiError> {
        let (status, body) = self.post_anon("/auth/mfa/sms/send", &serde_json::json!({ "ticket": ticket })).await?;
        match status {
            200..=299 => Ok(()),
            _ => Err(ApiError::Http(status, error_message(&body))),
        }
    }

    pub async fn me(&self) -> Result<User, ApiError> {
        self.get("/users/@me").await
    }

    pub async fn guilds(&self) -> Result<Vec<Guild>, ApiError> {
        self.get("/users/@me/guilds").await
    }

    pub async fn guild_channels(&self, guild: &str) -> Result<Vec<Channel>, ApiError> {
        let mut chans: Vec<Channel> = self.get(&format!("/guilds/{guild}/channels")).await?;
        // Text, announcement, voice, stage and category channels; the rest (forums, threads) are skipped.
        chans.retain(|c| matches!(c.kind, 0 | 2 | 4 | 5 | 13));
        chans.sort_by_key(|c| c.position);
        Ok(chans)
    }

    pub async fn dm_channels(&self) -> Result<Vec<Channel>, ApiError> {
        let mut chans: Vec<Channel> = self.get("/users/@me/channels").await?;
        // Most recently active first: last_message_id isn't modelled, so order by channel id.
        chans.sort_by(|a, b| crate::model::snowflake_cmp(&b.id, &a.id));
        Ok(chans)
    }

    pub async fn relationships(&self) -> Result<Vec<Relationship>, ApiError> {
        self.get("/users/@me/relationships").await
    }

    /// Profile responses wrap user details in `user` and optional fields in `user_profile`.
    /// Accept the flat variant too, as the private endpoint has changed shape before.
    pub async fn profile(&self, user_id: &str) -> Result<User, ApiError> {
        let id = percent_encode(user_id);
        let value: serde_json::Value = self.get(&format!("/users/{id}/profile")).await?;
        let user_value = value.get("user").cloned().unwrap_or_else(|| value.clone());
        let mut user: User = serde_json::from_value(user_value.clone())
            .map_err(|e| ApiError::Net(format!("decode profile user: {e}")))?;
        let details = value.get("user_profile").or_else(|| value.get("profile")).unwrap_or(&value);
        user.bio = details.get("bio").and_then(serde_json::Value::as_str).map(str::to_owned).or(user.bio);
        user.banner = details.get("banner").and_then(serde_json::Value::as_str).map(str::to_owned).or(user.banner);
        user.accent_color = details.get("accent_color").and_then(serde_json::Value::as_u64).map(|c| c as u32).or(user.accent_color);
        Ok(user)
    }

    /// Creates (or reopens) a one-to-one DM with the given user.
    pub async fn create_dm(&self, user_id: &str) -> Result<Channel, ApiError> {
        self.post("/users/@me/channels", &serde_json::json!({ "recipient_id": user_id })).await
    }

    /// Oldest first.
    pub async fn messages(&self, channel: &str, limit: u32) -> Result<Vec<Message>, ApiError> {
        let mut msgs: Vec<Message> =
            self.get(&format!("/channels/{channel}/messages?limit={limit}")).await?;
        msgs.sort_by(|a, b| crate::model::snowflake_cmp(&a.id, &b.id));
        Ok(msgs)
    }

    /// Messages older than `before`, oldest first.
    pub async fn messages_before(&self, channel: &str, before: &str, limit: u32) -> Result<Vec<Message>, ApiError> {
        let mut msgs: Vec<Message> =
            self.get(&format!("/channels/{channel}/messages?limit={limit}&before={before}")).await?;
        msgs.sort_by(|a, b| crate::model::snowflake_cmp(&a.id, &b.id));
        Ok(msgs)
    }

    pub async fn send_message(&self, channel: &str, content: &str, nonce: &str, reply_to: Option<&str>) -> Result<Message, ApiError> {
        let url = format!("{}/channels/{channel}/messages", self.base);
        let mut payload = serde_json::json!({ "content": content, "nonce": nonce, "tts": false });
        if let Some(id) = reply_to {
            payload["message_reference"] = serde_json::json!({ "message_id": id, "channel_id": channel, "fail_if_not_exists": false });
        }
        let body = self.send(|| self.http.post(&url).json(&payload)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Net(format!("decode send: {e}")))
    }

    pub async fn edit_message(&self, channel: &str, id: &str, content: &str) -> Result<Message, ApiError> {
        let url = format!("{}/channels/{channel}/messages/{id}", self.base);
        let payload = serde_json::json!({ "content": content });
        let body = self.send(|| self.http.patch(&url).json(&payload)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Net(format!("decode edit: {e}")))
    }

    pub async fn delete_message(&self, channel: &str, id: &str) -> Result<(), ApiError> {
        let url = format!("{}/channels/{channel}/messages/{id}", self.base);
        self.send(|| self.http.delete(&url)).await.map(|_| ())
    }

    /// Adds (or with `add == false` removes) our reaction.
    pub async fn set_reaction(&self, channel: &str, message: &str, emoji_key: &str, add: bool) -> Result<(), ApiError> {
        let url = format!("{}/channels/{channel}/messages/{message}/reactions/{emoji_key}/@me", self.base);
        self.send(|| if add { self.http.put(&url).header("content-length", "0") } else { self.http.delete(&url) }).await.map(|_| ())
    }

    pub async fn typing(&self, channel: &str) -> Result<(), ApiError> {
        let url = format!("{}/channels/{channel}/typing", self.base);
        self.send(|| self.http.post(&url).header("content-length", "0")).await.map(|_| ())
    }
}
