//! REST client. The base URL is injectable so tests can point it at a local mock.

use crate::i18n::{self, tf, tr};
use crate::model::{
    ActiveThreadResponse, Channel, Emoji, Guild, GuildRole, Message, Relationship, SearchResponse,
    User, MAX_GROUP_DM_RECIPIENTS, percent_encode,
};
use crate::slash::IndexSource;
use crate::worker::SearchTarget;
use crate::worker::recorder::VoiceMessage;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

pub const DEFAULT_BASE: &str = "https://discord.com/api/v9";

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    base: String,
    token: String,
    /// Discord's read-state acknowledgement token is scoped to this login.
    ack_token: Arc<Mutex<Option<String>>>,
}

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    Http(u16, String),
    /// No answer came; what the connection said about it.
    Net(String),
    /// An answer that isn't what it should be, and how.
    Garbled(String),
    /// Not sent, for a reason already in the user's words.
    Unsent(String),
    /// Discord asked for a captcha, which a native client can't solve.
    Captcha,
    /// Discord wants a confirmation of who we are; its ticket and methods.
    MfaNeeded(serde_json::Value),
}

/// A 401: Discord wants a confirmation for this one request, or the token is no good.
fn refused(body: &str) -> ApiError {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    if v["code"] == 60003 { ApiError::MfaNeeded(v["mfa"].clone()) } else { ApiError::Unauthorized }
}

/// A request that got no answer. Its address stays out, as it can hold a gift code.
fn unreachable(e: reqwest::Error) -> ApiError {
    ApiError::Net(e.without_url().to_string())
}

/// The string fields of `body` and the file, as a form.
fn fields_form(body: Option<&serde_json::Value>, files: &[UploadPart]) -> reqwest::multipart::Form {
    let fields = body.and_then(|b| b.as_object()).into_iter().flatten();
    let form = fields
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .fold(reqwest::multipart::Form::new(), |form, (k, v)| form.text(k, v));
    files.iter().fold(form, |form, f| {
        let part = reqwest::multipart::Part::bytes(f.bytes.clone()).file_name(f.filename.clone());
        match part.mime_str(&f.content_type) {
            Ok(part) => form.part("file", part),
            Err(_) => form,
        }
    })
}

/// The error code of a message sent too soon in a slow channel.
const SLOWMODE: &str = "20016";

impl ApiError {
    /// How long a slow channel wants us to wait, in seconds.
    pub fn slowmode(&self) -> Option<f64> {
        match self {
            Self::Http(429, body) if body.contains(SLOWMODE) => {
                serde_json::from_str::<serde_json::Value>(body).ok()?["retry_after"].as_f64()
            }
            _ => None,
        }
    }

    /// Discord's number for why it refused, when it gave one.
    pub fn code(&self) -> Option<u64> {
        match self {
            Self::Http(_, body) => serde_json::from_str::<serde_json::Value>(body).ok()?["code"].as_u64(),
            _ => None,
        }
    }

    /// The HTTP status of a refusal.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Unauthorized | Self::MfaNeeded(_) => Some(401),
            Self::Http(status, _) => Some(*status),
            _ => None,
        }
    }

    /// Whether Discord asked for a captcha to go on.
    pub fn wants_captcha(&self) -> bool {
        match self {
            Self::Captcha => true,
            Self::Http(_, body) => asks_captcha(body),
            _ => false,
        }
    }

    /// The error of a request to `path`, without the gift code the path holds.
    fn without_gift(self, path: &str) -> Self {
        match self {
            Self::Http(status, body) => Self::Http(status, crate::gift::answer_without_code_of(path, body)),
            Self::Net(e) => Self::Net(crate::gift::without_code_of(path, &e).into_owned()),
            Self::Garbled(e) => Self::Garbled(crate::gift::without_code_of(path, &e).into_owned()),
            other => other,
        }
    }
}

/// A sentence for the user, with the technical part in parentheses after it.
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => f.write_str(tr("Discord no longer accepts this login. Log in again.")),
            Self::Http(status @ 500.., _) => f.write_str(&tf!("Discord has a problem right now ({e})", e = format!("HTTP {status}"))),
            Self::Http(status, body) => match said(body) {
                Some(why) if *status == 400 => f.write_str(&why),
                Some(why) => write!(f, "{why} (HTTP {status})"),
                None => f.write_str(&tf!("Discord refused this ({e})", e = format!("HTTP {status}"))),
            },
            Self::Net(e) => f.write_str(&tf!("Discord can't be reached ({e})", e = e)),
            Self::Garbled(e) => f.write_str(&tf!("Discord's answer can't be read ({e})", e = e)),
            Self::Unsent(why) => f.write_str(why),
            Self::Captcha => f.write_str(tr("Discord wants a captcha. Log in elsewhere and paste a token instead")),
            Self::MfaNeeded(_) => f.write_str(tr("Discord wants you to confirm who you are")),
        }
    }
}

/// Larger uploads go to the file storage first: Discord takes no message request this big.
const MAX_REQUEST: u64 = 100 << 20;
/// For uploads, which the usual limit would cut short on a slow line.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// One file already read and size-checked by the worker.
pub struct UploadPart {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadLimits {
    pub per_file_bytes: u64,
    pub total_bytes: u64,
}

/// What Discord answered to an email/password login.
#[derive(Debug, PartialEq)]
pub enum LoginStep {
    Token(String),
    Mfa {
        ticket: String,
        totp: bool,
        sms: bool,
        backup: bool,
        /// A security key's request, when the account has one.
        webauthn: Option<String>,
    },
}

/// The body may have been cut short, so it isn't parsed for this.
fn asks_captcha(body: &str) -> bool {
    body.contains("\"captcha_key\"")
}

/// What an error body says to people: its first field error, however deeply nested, else its
/// message. Plain text is taken as it is, shortened; other shapes say nothing.
fn said(body: &str) -> Option<String> {
    if asks_captcha(body) {
        return Some(tr("Discord wants a captcha, which can't be shown here").to_owned());
    }
    fn field_error(v: &serde_json::Value) -> Option<&str> {
        let fields = v.as_object()?;
        fields
            .get("_errors")
            .and_then(|e| e[0]["message"].as_str())
            .or_else(|| fields.values().find_map(field_error))
    }
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    match field_error(&v["errors"]).or_else(|| v["message"].as_str()) {
        Some(message) => Some(message.to_owned()),
        None => Some(body.trim()).filter(|b| !b.is_empty() && !b.starts_with(['{', '[', '<'])).map(|b| b.chars().take(200).collect()),
    }
}

/// Adds `extra`'s fields to `payload`; per-file entries of `attachments` add to the files'.
fn merge(payload: &mut serde_json::Value, extra: &serde_json::Value) {
    for (key, value) in extra.as_object().into_iter().flatten() {
        match (payload.get_mut(key), value.as_array()) {
            (Some(serde_json::Value::Array(files)), Some(more)) if key == "attachments" => {
                for (file, more) in files.iter_mut().zip(more) {
                    merge(file, more);
                }
            }
            _ => payload[key.as_str()] = value.clone(),
        }
    }
}

/// Pulls a human message out of a Discord error body.
fn error_message(body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    if let Some(m) = v["errors"].as_object().and_then(|o| {
        o.values()
            .find_map(|f| f["_errors"][0]["message"].as_str().map(str::to_owned))
    }) {
        return m;
    }
    v["message"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| tr("Login failed.").into())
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
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("static reqwest config");
        Self {
            http,
            base: base.into(),
            token: token.into(),
            ack_token: Arc::new(Mutex::new(None)),
        }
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
                .map_err(unreachable)?;
            let status = resp.status().as_u16();
            let path = (status >= 400 && std::env::var_os("RUNECORD_DEBUG").is_some()).then(|| resp.url().path().to_owned());
            let body = resp
                .text()
                .await
                .map_err(unreachable)?;
            if let Some(path) = path {
                let why = said(&body).unwrap_or_else(|| body.chars().take(200).collect());
                eprintln!("{} refused HTTP {status} {}: {}", chrono::Local::now().format("%H:%M:%S"), crate::gift::path_without_code(&path), crate::gift::without_code_of(&path, &why));
            }
            match status {
                200..=299 => return Ok(body),
                401 => return Err(refused(&body)),
                // Slowmode is for the user to wait out, not a rate limit.
                429 if attempt == 0 && !body.contains(SLOWMODE) => {
                    let wait = serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| v["retry_after"].as_f64())
                        .unwrap_or(1.0)
                        .clamp(0.0, 30.0);
                    tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                }
                _ => return Err(ApiError::Http(status, body.chars().take(2000).collect())),
            }
        }
        Err(ApiError::Http(429, tr("rate limited").into()))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let url = format!("{}{}", self.base, path);
        let body = self.send(|| self.http.get(&url)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Garbled(format!("decode {path}: {e}")))
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        payload: &serde_json::Value,
    ) -> Result<T, ApiError> {
        let url = format!("{}{}", self.base, path);
        let body = self.send(|| self.http.post(&url).json(payload)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Garbled(format!("decode {path}: {e}")))
    }

    async fn delete(&self, path: &str) -> Result<(), ApiError> {
        let url = format!("{}{}", self.base, path);
        self.send(|| self.http.delete(&url)).await?;
        Ok(())
    }

    /// POST without credentials (the login endpoints). Returns the status and body.
    async fn post_anon(
        &self,
        path: &str,
        payload: &serde_json::Value,
    ) -> Result<(u16, String), ApiError> {
        let url = format!("{}{}", self.base, path);
        let resp = self
            .http
            .post(&url)
            .json(payload)
            .send()
            .await
            .map_err(|e| ApiError::Net(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp
            .text()
            .await
            .map_err(|e| ApiError::Net(e.to_string()))?;
        Ok((status, body))
    }

    fn token_from(body: &str) -> Result<String, ApiError> {
        serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v["token"].as_str().map(str::to_owned))
            .ok_or_else(|| ApiError::Garbled("login response had no token".into()))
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
                backup: v["backup"].as_bool().unwrap_or(false),
                webauthn: v["webauthn"].as_str().map(str::to_owned),
            }),
            200..=299 => Self::token_from(&body).map(LoginStep::Token),
            _ if v.get("captcha_key").is_some() => Err(ApiError::Captcha),
            _ => Err(ApiError::Http(status, error_message(&body))),
        }
    }

    /// `kind` is "totp" or "sms".
    pub async fn mfa_login(
        &self,
        kind: &str,
        ticket: &str,
        code: &str,
    ) -> Result<String, ApiError> {
        let payload = serde_json::json!({
            "code": code, "ticket": ticket, "login_source": null, "gift_code_sku_id": null,
        });
        let (status, body) = self
            .post_anon(&format!("/auth/mfa/{kind}"), &payload)
            .await?;
        match status {
            200..=299 => Self::token_from(&body),
            _ => Err(ApiError::Http(status, error_message(&body))),
        }
    }

    /// Trades a code login's ticket for its sealed token.
    pub async fn qr_login(&self, ticket: &str) -> Result<serde_json::Value, ApiError> {
        let (status, body) = self.post_anon("/users/@me/remote-auth/login", &serde_json::json!({ "ticket": ticket })).await?;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        match status {
            200..=299 => Ok(v),
            _ if v.get("captcha_key").is_some() => Err(ApiError::Captcha),
            _ => Err(ApiError::Http(status, error_message(&body))),
        }
    }

    pub async fn mfa_send_sms(&self, ticket: &str) -> Result<(), ApiError> {
        let (status, body) = self
            .post_anon(
                "/auth/mfa/sms/send",
                &serde_json::json!({ "ticket": ticket }),
            )
            .await?;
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
        // Threads are fetched through their parent's active-thread endpoint rather than the guild
        // channel listing.
        chans.retain(Channel::is_listed);
        chans.sort_by_key(|c| c.position);
        Ok(chans)
    }

    pub async fn guild_roles(&self, guild: &str) -> Result<Vec<GuildRole>, ApiError> {
        self.get(&format!("/guilds/{guild}/roles")).await
    }

    /// Custom emoji available to the current guild. DMs intentionally use visible emoji instead.
    pub async fn guild_emojis(&self, guild: &str) -> Result<Vec<Emoji>, ApiError> {
        self.get(&format!("/guilds/{guild}/emojis")).await
    }

    /// Active threads of a forum or text channel, latest first. `threads/active` would give them in
    /// one go, but it is for bots: Discord locks user accounts that call it.
    pub async fn active_threads(&self, channel: &str) -> Result<Vec<Channel>, ApiError> {
        const PAGE: usize = 25;
        let mut threads: Vec<Channel> = Vec::new();
        let (mut offset, mut waits) = (0, 0);
        while offset < 4 * PAGE {
            let path = format!(
                "/channels/{channel}/threads/search?archived=false&sort_by=last_message_time&sort_order=desc&limit={PAGE}&offset={offset}"
            );
            let answer: serde_json::Value = self.get(&path).await?;
            if answer["code"] == 110_000 {
                waits += 1;
                if waits == 5 {
                    return Err(ApiError::Net(tr("Discord is still indexing these threads. Try again in a minute.").into()));
                }
                let wait = answer["retry_after"].as_f64().unwrap_or(2.0).clamp(0.5, 15.0);
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                continue;
            }
            let more = answer["has_more"] == true;
            let page: ActiveThreadResponse =
                serde_json::from_value(answer).map_err(|e| ApiError::Garbled(format!("decode {path}: {e}")))?;
            // One bumped between two pages comes twice.
            for thread in page.threads.into_iter().filter(Channel::is_thread) {
                if !threads.iter().any(|t| t.id == thread.id) {
                    threads.push(thread);
                }
            }
            if !more {
                break;
            }
            offset += PAGE;
        }
        Ok(threads)
    }

    /// Creates a text-only post in a forum. This request is deliberately not retried after a
    /// 429: the non-idempotent create may already have succeeded, so retrying could duplicate it.
    pub async fn create_forum_post(
        &self,
        forum: &str,
        title: &str,
        content: &str,
        tags: &[String],
        files: Vec<UploadPart>,
        limits: UploadLimits,
    ) -> Result<Channel, ApiError> {
        let url = format!("{}/channels/{forum}/threads", self.base);
        let mut payload = serde_json::json!({ "name": title, "message": { "content": content } });
        if !tags.is_empty() {
            payload["applied_tags"] = serde_json::json!(tags);
        }
        let body = if files.is_empty() {
            self.send(|| self.http.post(&url).json(&payload)).await?
        } else {
            let listed = files.iter().enumerate();
            let listed: Vec<_> = listed.map(|(id, f)| serde_json::json!({ "id": id, "filename": f.filename })).collect();
            payload["message"]["attachments"] = listed.into();
            self.post_files(forum, &url, payload, files, limits).await?
        };
        let mut thread: Channel = serde_json::from_str(&body)
            .map_err(|e| ApiError::Garbled(format!("decode created forum post: {e}")))?;
        if thread.id.is_empty() || !thread.is_thread() {
            return Err(ApiError::Garbled("forum post response did not contain a thread".into()));
        }
        thread.parent_id.get_or_insert_with(|| forum.to_owned());
        thread.name.get_or_insert_with(|| title.to_owned());
        Ok(thread)
    }

    pub async fn dm_channels(&self) -> Result<Vec<Channel>, ApiError> {
        let mut chans: Vec<Channel> = self.get("/users/@me/channels").await?;
        // Most recently active first; channels with no messages fall back to their creation time.
        let last = |c: &Channel| c.last_message_id.clone().unwrap_or_else(|| c.id.clone());
        chans.sort_by(|a, b| crate::model::snowflake_cmp(&last(b), &last(a)));
        Ok(chans)
    }

    pub async fn relationships(&self) -> Result<Vec<Relationship>, ApiError> {
        self.get("/users/@me/relationships").await
    }

    /// Profile responses wrap user details in `user` and optional fields in `user_profile`.
    /// Accept the flat variant too, as the private endpoint has changed shape before.
    pub async fn profile(&self, user_id: &str, guild_id: Option<&str>) -> Result<User, ApiError> {
        let id = percent_encode(user_id);
        let path = guild_id
            .map(|guild| format!("&guild_id={}", percent_encode(guild)))
            .unwrap_or_default();
        let path = format!("/users/{id}/profile?with_mutual_guilds=true&with_mutual_friends=true{path}");
        let value: serde_json::Value = self.get(&path).await?;
        let user_value = value.get("user").cloned().unwrap_or_else(|| value.clone());
        let mut user: User = serde_json::from_value(user_value.clone())
            .map_err(|e| ApiError::Garbled(format!("decode profile user: {e}")))?;
        let details = value
            .get("user_profile")
            .or_else(|| value.get("profile"))
            .unwrap_or(&value);
        user.bio = details
            .get("bio")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .or(user.bio);
        user.banner = details
            .get("banner")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .or(user.banner);
        user.accent_color = details
            .get("accent_color")
            .and_then(serde_json::Value::as_u64)
            .map(|c| c as u32)
            .or(user.accent_color);
        let role_ids: Vec<String> = value
            .get("guild_member")
            .and_then(|m| m.get("roles"))
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|role| role.as_str().map(str::to_owned))
            .collect();
        let profile_roles: Vec<GuildRole> = match guild_id {
            Some(guild) if !role_ids.is_empty() => {
                let mut roles = self.guild_roles(guild).await.unwrap_or_default();
                roles.retain(|role| role_ids.contains(&role.id));
                roles
            }
            _ => Vec::new(),
        };
        let mutual_guilds: Vec<String> = value
            .get("mutual_guilds")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|guild| {
                guild.as_str().map(str::to_owned).or_else(|| {
                    guild
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
            })
            .collect();
        let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
        let list = |k: &str| value[k].as_array().into_iter().flatten();
        user.profile = Some(Box::new(crate::model::ProfileDetails {
            roles: profile_roles,
            mutual_guilds,
            pronouns: text(&details["pronouns"]),
            badges: list("badges").map(|b| text(&b["description"])).filter(|b| !b.is_empty()).collect(),
            connections: list("connected_accounts").map(|c| (text(&c["type"]), text(&c["name"]))).collect(),
            mutual_friends: list("mutual_friends").filter_map(|u| serde_json::from_value(u.clone()).ok()).collect(),
        }));
        Ok(user)
    }

    /// Creates (or reopens) a one-to-one DM with the given user.
    pub async fn create_dm(&self, user_id: &str) -> Result<Channel, ApiError> {
        self.post(
            "/users/@me/channels",
            &serde_json::json!({ "recipient_id": user_id }),
        )
        .await
    }

    /// Creates a group DM for two or more recipients.
    pub async fn create_group_dm(&self, user_ids: &[String]) -> Result<Channel, ApiError> {
        let unique: std::collections::HashSet<&str> = user_ids.iter().map(String::as_str).collect();
        if !(2..=MAX_GROUP_DM_RECIPIENTS).contains(&user_ids.len())
            || user_ids.iter().any(String::is_empty)
            || unique.len() != user_ids.len()
        {
            return Err(ApiError::Unsent(tf!("A group needs 2 to {most} different people.", most = MAX_GROUP_DM_RECIPIENTS)));
        }
        self.post(
            "/users/@me/channels",
            &serde_json::json!({ "recipients": user_ids }),
        )
        .await
    }

    /// Accept an incoming request. Assumption: the user-relationship endpoint accepts type 1.
    pub async fn accept_friend_request(&self, user_id: &str) -> Result<(), ApiError> {
        let id = percent_encode(user_id);
        let url = format!("{}/users/@me/relationships/{id}", self.base);
        self.send(|| self.http.put(&url).json(&serde_json::json!({ "type": 1 })))
            .await?;
        Ok(())
    }

    /// Decline an incoming request by deleting the relationship.
    pub async fn decline_friend_request(&self, user_id: &str) -> Result<(), ApiError> {
        let id = percent_encode(user_id);
        self.delete(&format!("/users/@me/relationships/{id}"))
            .await?;
        Ok(())
    }

    /// Oldest first.
    pub async fn messages(&self, channel: &str, limit: u32) -> Result<Vec<Message>, ApiError> {
        let mut msgs: Vec<Message> = self
            .get(&format!("/channels/{channel}/messages?limit={limit}"))
            .await?;
        msgs.sort_by(|a, b| crate::model::snowflake_cmp(&a.id, &b.id));
        Ok(msgs)
    }

    /// Messages older than `before`, oldest first.
    pub async fn messages_before(
        &self,
        channel: &str,
        before: &str,
        limit: u32,
    ) -> Result<Vec<Message>, ApiError> {
        let mut msgs: Vec<Message> = self
            .get(&format!(
                "/channels/{channel}/messages?limit={limit}&before={before}"
            ))
            .await?;
        msgs.sort_by(|a, b| crate::model::snowflake_cmp(&a.id, &b.id));
        Ok(msgs)
    }

    /// Messages surrounding a search result or pin, oldest first.
    pub async fn messages_around(
        &self,
        channel: &str,
        message: &str,
        limit: u32,
    ) -> Result<Vec<Message>, ApiError> {
        let mut msgs: Vec<Message> = self
            .get(&format!(
                "/channels/{channel}/messages?around={message}&limit={limit}"
            ))
            .await?;
        msgs.sort_by(|a, b| crate::model::snowflake_cmp(&a.id, &b.id));
        Ok(msgs)
    }

    /// Searches messages; `params` is the encoded query string. The DM endpoint is undocumented
    /// and may be unavailable for some accounts. Waits while Discord builds the index.
    pub async fn search(
        &self,
        target: &SearchTarget,
        params: &str,
    ) -> Result<SearchResponse, ApiError> {
        let path = match target {
            SearchTarget::Guild(guild) => format!("/guilds/{guild}/messages/search?{params}"),
            SearchTarget::GuildChannel { guild, channel } => {
                format!("/guilds/{guild}/messages/search?channel_id={channel}&{params}")
            }
            SearchTarget::Channel(channel) => {
                format!("/channels/{channel}/messages/search?{params}")
            }
        };
        for _ in 0..5 {
            let answer: serde_json::Value = self.get(&path).await?;
            if answer["code"] != 110_000 {
                return serde_json::from_value(answer)
                    .map_err(|e| ApiError::Garbled(format!("decode {path}: {e}")));
            }
            let wait = answer["retry_after"].as_f64().unwrap_or(2.0).clamp(0.5, 15.0);
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
        }
        Err(ApiError::Net(
            tr("Discord is still indexing these messages. Try again in a minute.").into(),
        ))
    }

    /// Read the pinned messages in a channel.
    pub async fn pins(&self, channel: &str) -> Result<Vec<Message>, ApiError> {
        let mut messages = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();
        let mut seen_cursors = std::collections::HashSet::new();
        let mut before: Option<String> = None;
        for _ in 0..100 {
            let mut path = format!("/channels/{channel}/messages/pins?limit=50");
            if let Some(cursor) = before.as_deref() {
                path.push_str("&before=");
                path.push_str(&percent_encode(cursor));
            }
            let value: serde_json::Value = self.get(&path).await?;
            let items = value
                .get("items")
                .and_then(serde_json::Value::as_array)
                .or_else(|| value.as_array())
                .ok_or_else(|| ApiError::Garbled("decode pinned messages: missing items".into()))?;
            let has_more = value
                .get("has_more")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let next_cursor = items
                .last()
                .and_then(|item| item.get("pinned_at"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            for item in items {
                let message = item.get("message").cloned().unwrap_or_else(|| item.clone());
                let message: Message = serde_json::from_value(message)
                    .map_err(|e| ApiError::Garbled(format!("decode pinned message: {e}")))?;
                if seen_ids.insert(message.id.clone()) {
                    messages.push(message);
                }
            }
            if !has_more {
                return Ok(messages);
            }
            let Some(next_cursor) = next_cursor.filter(|cursor| !cursor.is_empty()) else {
                return Err(ApiError::Garbled(
                    "decode pinned messages: has_more without a pinned_at cursor".into(),
                ));
            };
            if !seen_cursors.insert(next_cursor.clone()) {
                return Err(ApiError::Garbled(
                    "decode pinned messages: repeated pagination cursor".into(),
                ));
            }
            before = Some(next_cursor);
        }
        Err(ApiError::Garbled(
            "decode pinned messages: page limit exceeded".into(),
        ))
    }

    /// Pin or unpin a message. Discord enforces the channel's pin permission; callers surface
    /// that response rather than assuming local permissions are authoritative.
    pub async fn set_pin(
        &self,
        channel: &str,
        message: &str,
        pinned: bool,
    ) -> Result<(), ApiError> {
        let url = format!("{}/channels/{channel}/messages/pins/{message}", self.base);
        let request = if pinned {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        self.send(|| request.try_clone().expect("request can be cloned"))
            .await?;
        Ok(())
    }

    pub async fn send_message(
        &self,
        channel: &str,
        content: &str,
        nonce: &str,
        reply_to: Option<&str>,
        extra: &serde_json::Value,
    ) -> Result<Message, ApiError> {
        let url = format!("{}/channels/{channel}/messages", self.base);
        let mut payload = serde_json::json!({ "content": content, "nonce": nonce, "tts": false });
        if let Some(id) = reply_to {
            payload["message_reference"] = serde_json::json!({ "message_id": id, "channel_id": channel, "fail_if_not_exists": false });
        }
        merge(&mut payload, extra);
        let body = self.send(|| self.http.post(&url).json(&payload)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Garbled(format!("decode send: {e}")))
    }

    /// Uploads a message exactly once: unlike ordinary requests, an upload is not retried after
    /// a 429 because the server may already have accepted the non-idempotent request.
    pub async fn upload_message(
        &self,
        channel: &str,
        content: &str,
        nonce: &str,
        reply_to: Option<&str>,
        extra: &serde_json::Value,
        files: Vec<UploadPart>,
        limits: UploadLimits,
    ) -> Result<Message, ApiError> {
        if files.is_empty() {
            return Err(ApiError::Unsent(
                tr("Choose at least one file to upload.").into(),
            ));
        }
        let url = format!("{}/channels/{channel}/messages", self.base);
        let mut payload = serde_json::json!({ "content": content, "nonce": nonce, "tts": false });
        if let Some(id) = reply_to {
            payload["message_reference"] = serde_json::json!({ "message_id": id, "channel_id": channel, "fail_if_not_exists": false });
        }
        payload["attachments"] = serde_json::Value::Array(
            files
                .iter()
                .enumerate()
                .map(|(id, file)| serde_json::json!({ "id": id, "filename": file.filename }))
                .collect(),
        );
        merge(&mut payload, extra);
        let body = self.post_files(channel, &url, payload, files, limits).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Garbled(format!("decode upload: {e}")))
    }

    /// The commands installed for a server, a conversation or this account.
    pub async fn command_index(&self, source: &IndexSource) -> Result<serde_json::Value, ApiError> {
        self.get(&source.path()).await
    }

    /// GIFs matching `query`, as the client's picker asks for them (an undocumented route).
    pub async fn gif_search(&self, query: &str) -> Result<serde_json::Value, ApiError> {
        let url = format!("{}/gifs/search", self.base);
        let params = [
            ("q", query),
            ("media_format", "tinygif"),
            ("locale", i18n::locale()),
            ("limit", "20"),
        ];
        let body = self.send(|| self.http.get(&url).query(&params)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Garbled(format!("decode GIFs: {e}")))
    }

    /// Runs or autocompletes an application command. Discord answers 204 and reports the
    /// outcome to the gateway session named in `payload`.
    pub async fn interact(
        &self,
        payload: &serde_json::Value,
        files: Vec<UploadPart>,
        limits: UploadLimits,
    ) -> Result<(), ApiError> {
        let url = format!("{}/interactions", self.base);
        if files.is_empty() {
            self.send(|| self.http.post(&url).json(payload)).await?;
        } else {
            self.post_multipart(&url, payload, files, limits).await?;
        }
        Ok(())
    }

    /// A `payload_json` request with files, size-checked and sent once.
    async fn post_multipart(
        &self,
        url: &str,
        payload: &serde_json::Value,
        files: Vec<UploadPart>,
        limits: UploadLimits,
    ) -> Result<String, ApiError> {
        let mut total = 0u64;
        for file in &files {
            let size = file.bytes.len() as u64;
            if size > limits.per_file_bytes {
                return Err(ApiError::Unsent(tf!(
                    "{name} is larger than the {mb} MiB per-file limit.",
                    name = file.filename,
                    mb = limits.per_file_bytes.div_ceil(1024 * 1024)
                )));
            }
            total = total.saturating_add(size);
        }
        if total > limits.total_bytes {
            return Err(ApiError::Unsent(tf!(
                "Attachments exceed the {mb} MiB combined limit.",
                mb = limits.total_bytes.div_ceil(1024 * 1024)
            )));
        }

        let mut form = reqwest::multipart::Form::new().part(
            "payload_json",
            reqwest::multipart::Part::text(payload.to_string())
                .mime_str("application/json")
                .map_err(|e| ApiError::Net(e.to_string()))?,
        );
        for (id, file) in files.into_iter().enumerate() {
            let part = reqwest::multipart::Part::bytes(file.bytes)
                .file_name(file.filename)
                .mime_str(&file.content_type)
                .map_err(|e| ApiError::Net(e.to_string()))?;
            form = form.part(format!("files[{id}]"), part);
        }
        let resp = self
            .http
            .post(url)
            .header("Authorization", &self.token)
            .timeout(UPLOAD_TIMEOUT)
            .multipart(form)
            .send()
            .await
            .map_err(|e| ApiError::Net(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp
            .text()
            .await
            .map_err(|e| ApiError::Net(e.to_string()))?;
        match status {
            200..=299 => Ok(body),
            401 => Err(ApiError::Unauthorized),
            _ => Err(ApiError::Http(status, body.chars().take(2000).collect())),
        }
    }

    /// Posts a message with files: in one request, or through the file storage when they're
    /// more than one request carries.
    async fn post_files(
        &self,
        channel: &str,
        url: &str,
        mut payload: serde_json::Value,
        files: Vec<UploadPart>,
        limits: UploadLimits,
    ) -> Result<String, ApiError> {
        let sizes = || files.iter().map(|f| f.bytes.len() as u64);
        let fits = sizes().all(|n| n <= limits.per_file_bytes) && sizes().sum::<u64>() <= limits.total_bytes;
        if !fits || sizes().sum::<u64>() <= MAX_REQUEST {
            return self.post_multipart(url, &payload, files, limits).await;
        }
        let stored = self.store_files(channel, files).await?;
        let list = if payload["message"].is_object() { &mut payload["message"]["attachments"] } else { &mut payload["attachments"] };
        for (file, name) in list.as_array_mut().into_iter().flatten().zip(stored) {
            file["uploaded_filename"] = name.into();
        }
        self.send(|| self.http.post(url).json(&payload)).await
    }

    /// Uploads files to Discord's storage, and says what they are called there.
    async fn store_files(&self, channel: &str, files: Vec<UploadPart>) -> Result<Vec<String>, ApiError> {
        let listed: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(i, f)| serde_json::json!({"id": i.to_string(), "filename": f.filename, "file_size": f.bytes.len()}))
            .collect();
        let slots: serde_json::Value = self
            .post(&format!("/channels/{channel}/attachments"), &serde_json::json!({"files": listed}))
            .await?;
        let mut names = Vec::with_capacity(files.len());
        for (i, file) in files.into_iter().enumerate() {
            let slot = &slots["attachments"][i];
            let (Some(url), Some(name)) = (slot["upload_url"].as_str(), slot["upload_filename"].as_str()) else {
                return Err(ApiError::Unsent(tf!("Discord gave no place to upload {name}", name = file.filename)));
            };
            // The storage host authorizes by the URL itself; the account token stays out of it.
            let stored = self
                .http
                .put(url)
                .timeout(UPLOAD_TIMEOUT)
                .header("content-type", file.content_type)
                .body(file.bytes)
                .send()
                .await
                .map_err(|e| ApiError::Net(e.without_url().to_string()))?;
            if !stored.status().is_success() {
                return Err(ApiError::Http(stored.status().as_u16(), tf!("{name} was not stored", name = file.filename)));
            }
            names.push(name.to_owned());
        }
        Ok(names)
    }

    /// Uploads a recording and posts it. Discord takes voice messages only through its
    /// two-step upload: a slot for the file first, then the message naming it.
    pub async fn send_voice_message(
        &self,
        channel: &str,
        message: VoiceMessage,
        reply_to: Option<&str>,
        nonce: &str,
    ) -> Result<Message, ApiError> {
        use base64::Engine;
        const NAME: &str = "voice-message.ogg";
        let (seconds, waveform) = (message.seconds, message.waveform);
        let file = UploadPart { filename: NAME.into(), content_type: "audio/ogg".into(), bytes: message.ogg };
        let uploaded = self.store_files(channel, vec![file]).await?.remove(0);
        let mut payload = serde_json::json!({
            "content": "",
            "nonce": nonce,
            "flags": 1 << 13,
            "attachments": [{
                "id": "0",
                "filename": NAME,
                "uploaded_filename": uploaded,
                "duration_secs": seconds,
                "waveform": base64::engine::general_purpose::STANDARD.encode(waveform),
            }],
        });
        if let Some(id) = reply_to {
            payload["message_reference"] = serde_json::json!({ "message_id": id, "channel_id": channel, "fail_if_not_exists": false });
        }
        self.post(&format!("/channels/{channel}/messages"), &payload).await
    }

    /// Any endpoint, for features without a method of their own. Returns `Null` for an empty body.
    pub async fn call(
        &self,
        request: &crate::app::Request,
        files: Vec<UploadPart>,
        limits: UploadLimits,
    ) -> Result<serde_json::Value, ApiError> {
        let path = &request.path;
        let url = format!("{}{path}", self.base);
        let method = reqwest::Method::from_bytes(request.method.as_bytes())
            .map_err(|e| ApiError::Net(e.to_string()))?;
        let text = if files.is_empty() || request.form {
            self.send(|| {
                let mut r = self.http.request(method.clone(), &url);
                if request.form {
                    r = r.multipart(fields_form(request.body.as_ref(), &files));
                } else if let Some(body) = &request.body {
                    r = r.json(body);
                }
                if let Some(reason) = &request.reason {
                    r = r.header("x-audit-log-reason", percent_encode(reason));
                }
                if let Some(mfa) = &request.mfa {
                    r = r.header("x-discord-mfa-authorization", mfa);
                }
                r
            })
            .await
            .map_err(|e| e.without_gift(path))?
        } else {
            let empty = serde_json::json!({});
            self.post_multipart(&url, request.body.as_ref().unwrap_or(&empty), files, limits)
                .await?
        };
        if text.trim().is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| ApiError::Garbled(format!("decode {path}: {e}")).without_gift(path))
    }

    /// `keep` lists the attachments that stay; without it they all do.
    pub async fn edit_message(
        &self,
        channel: &str,
        id: &str,
        content: &str,
        keep: Option<&[String]>,
    ) -> Result<Message, ApiError> {
        let url = format!("{}/channels/{channel}/messages/{id}", self.base);
        let mut payload = serde_json::json!({ "content": content });
        if let Some(keep) = keep {
            payload["attachments"] = keep.iter().map(|id| serde_json::json!({ "id": id })).collect();
        }
        let body = self.send(|| self.http.patch(&url).json(&payload)).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Garbled(format!("decode edit: {e}")))
    }

    pub async fn delete_message(&self, channel: &str, id: &str) -> Result<(), ApiError> {
        let url = format!("{}/channels/{channel}/messages/{id}", self.base);
        self.send(|| self.http.delete(&url)).await.map(|_| ())
    }

    /// Adds (or with `add == false` removes) our reaction.
    pub async fn set_reaction(
        &self,
        channel: &str,
        message: &str,
        emoji_key: &str,
        add: bool,
        burst: bool,
    ) -> Result<(), ApiError> {
        let mine = match (add, burst) {
            (_, false) => "@me",
            (true, true) => "@me?type=1",
            (false, true) => "1/@me",
        };
        let url = format!("{}/channels/{channel}/messages/{message}/reactions/{emoji_key}/{mine}", self.base);
        self.send(|| {
            if add {
                self.http.put(&url).header("content-length", "0")
            } else {
                self.http.delete(&url)
            }
        })
        .await
        .map(|_| ())
    }

    pub async fn typing(&self, channel: &str) -> Result<(), ApiError> {
        let url = format!("{}/channels/{channel}/typing", self.base);
        self.send(|| self.http.post(&url).header("content-length", "0"))
            .await
            .map(|_| ())
    }

    /// Acknowledges the latest message visible in a channel. Discord's undocumented ack route
    /// expects a token field, initially null, and can return a token for later acknowledgements.
    pub async fn ack_message(&self, channel: &str, message: &str) -> Result<(), ApiError> {
        let mut ack_token = self.ack_token.lock().await;
        let url = format!("{}/channels/{channel}/messages/{message}/ack", self.base);
        let payload = serde_json::json!({ "token": ack_token.clone() });
        let body = self.send(|| self.http.post(&url).json(&payload)).await?;
        if let Ok(response) = serde_json::from_str::<serde_json::Value>(&body)
            && let Some(next) = response["token"].as_str()
        {
            *ack_token = Some(next.to_owned());
        }
        Ok(())
    }

    /// Marks several channels read at once, 100 per request (Discord's limit). `reads` pairs each
    /// channel with the newest message read.
    pub async fn ack_bulk(&self, reads: &[(String, String)]) -> Result<(), ApiError> {
        let url = format!("{}/read-states/ack-bulk", self.base);
        for chunk in reads.chunks(100) {
            let read_states: Vec<_> = chunk
                .iter()
                .map(|(channel, message)| {
                    serde_json::json!({ "channel_id": channel, "message_id": message, "read_state_type": 0 })
                })
                .collect();
            let payload = serde_json::json!({ "read_states": read_states });
            self.send(|| self.http.post(&url).json(&payload)).await?;
        }
        Ok(())
    }

    /// "Mark unread": moves the read marker back to `message`, leaving newer ones unread.
    pub async fn mark_unread(
        &self,
        channel: &str,
        message: &str,
        mentions: u64,
    ) -> Result<(), ApiError> {
        let url = format!("{}/channels/{channel}/messages/{message}/ack", self.base);
        let payload = serde_json::json!({ "manual": true, "mention_count": mentions });
        self.send(|| self.http.post(&url).json(&payload))
            .await
            .map(|_| ())
    }
    pub async fn stream_preview(&self, stream_key: &str) -> Result<Option<String>, ApiError> {
        let url = format!("{}/streams/{stream_key}/preview", self.base);
        let resp = self.http.get(url).header("Authorization", &self.token).send().await
            .map_err(|e| ApiError::Net(e.to_string()))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND { return Ok(None); }
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(|e| ApiError::Net(e.to_string()))?;
        if !(200..300).contains(&status) { return Err(ApiError::Http(status, body.chars().take(2000).collect())); }
        let value: serde_json::Value = serde_json::from_str(&body)
            .map_err(|e| ApiError::Garbled(format!("decode stream preview: {e}")))?;
        Ok(value["url"].as_str().map(str::to_owned))
    }

    pub async fn upload_stream_preview(&self, stream_key: &str, thumbnail: &str) -> Result<(), ApiError> {
        let url = format!("{}/streams/{stream_key}/preview", self.base);
        self.send(|| self.http.post(&url).json(&serde_json::json!({ "thumbnail": thumbnail })))
            .await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn ack_server(
        responses: Vec<(u16, &'static str)>,
    ) -> (String, Arc<StdMutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(StdMutex::new(Vec::new()));
        let seen = requests.clone();
        tokio::spawn(async move {
            for (status, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 2048];
                let (header_end, body_len) = loop {
                    let n = sock.read(&mut chunk).await.unwrap();
                    assert!(n > 0, "client closed before sending request");
                    bytes.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&bytes);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let headers = text[..end].to_ascii_lowercase();
                        let length = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length: "))
                            .and_then(|n| n.parse::<usize>().ok())
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break (end, length);
                        }
                    }
                };
                let request = String::from_utf8_lossy(&bytes).to_string();
                let first = request.lines().next().unwrap_or("");
                let body_start = header_end + 4;
                let req_body = &request[body_start..body_start + body_len];
                seen.lock().unwrap().push(format!("{first}\n{req_body}"));
                let phrase = match status {
                    204 => "No Content",
                    429 => "Too Many Requests",
                    _ => "Forbidden",
                };
                let response = format!(
                    "HTTP/1.1 {status} {phrase}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (format!("http://{addr}"), requests)
    }

    #[tokio::test]
    async fn ack_sends_path_and_reuses_returned_token() {
        let (base, requests) = ack_server(vec![(200, r#"{"token":"next"}"#), (204, "")]).await;
        let api = Api::new(base, "mock-auth");
        api.ack_message("20", "105").await.unwrap();
        api.ack_message("20", "106").await.unwrap();
        let requests = requests.lock().unwrap().clone();
        assert!(requests[0].starts_with("POST /channels/20/messages/105/ack HTTP/1.1"));
        assert!(requests[0].contains(r#"{"token":null}"#));
        assert!(requests[1].starts_with("POST /channels/20/messages/106/ack HTTP/1.1"));
        assert!(requests[1].contains(r#"{"token":"next"}"#));
    }

    #[tokio::test]
    async fn ack_retries_rate_limit_and_reports_failure() {
        let (base, requests) = ack_server(vec![(429, r#"{"retry_after":0}"#), (204, "")]).await;
        Api::new(base, "mock-auth")
            .ack_message("20", "105")
            .await
            .unwrap();
        assert_eq!(requests.lock().unwrap().len(), 2);
        // Slowmode is reported with its wait instead of being sat out.
        let (base, requests) = ack_server(vec![(429, r#"{"code":20016,"retry_after":7.5}"#)]).await;
        let refused = Api::new(base, "mock-auth").ack_message("20", "105").await.unwrap_err();
        assert_eq!((refused.slowmode(), requests.lock().unwrap().len()), (Some(7.5), 1));
        let (base, _) = ack_server(vec![(403, r#"{"message":"denied"}"#)]).await;
        assert!(matches!(
            Api::new(base, "mock-auth").ack_message("20", "105").await,
            Err(ApiError::Http(403, _))
        ));
    }

    #[tokio::test]
    async fn a_gift_code_stays_out_of_errors() {
        let limits = UploadLimits { per_file_bytes: 0, total_bytes: 0 };
        let request = crate::app::Request::get("/entitlements/gift-codes/SECRET1?with_application=true");
        let answers = vec![(404, r#"{"message":"Unknown Gift Code SECRET1","code":10038}"#), (200, "SECRET1 isn't JSON")];
        let (base, _) = ack_server(answers).await;
        let api = Api::new(base, "mock-auth");
        let refused = api.call(&request, Vec::new(), limits).await.unwrap_err();
        assert_eq!((refused.code(), refused.to_string().as_str()), (Some(10038), "Unknown Gift Code … (HTTP 404)"));
        let garbled = api.call(&request, Vec::new(), limits).await.unwrap_err();
        // Nothing listens there, and the error would name the address.
        let unreachable = Api::new("http://127.0.0.1:1", "mock-auth").call(&request, Vec::new(), limits).await.unwrap_err();
        for e in [garbled, unreachable] {
            assert!(!e.to_string().contains("SECRET1") && !format!("{e:?}").contains("SECRET1"), "{e}");
        }
    }

    #[test]
    fn errors_are_sentences_with_the_technical_part_apart() {
        let http = |status, body: &str| ApiError::Http(status, body.into());
        let said = [
            (http(403, r#"{"message":"Missing Access","code":50001}"#), "Missing Access (HTTP 403)"),
            (http(400, r#"{"errors":{"name":{"_errors":[{"message":"Too long."}]}}}"#), "Too long."),
            (http(403, "<html>blocked</html>"), "Discord refused this (HTTP 403)"),
            (http(503, "upstream connect error"), "Discord has a problem right now (HTTP 503)"),
            (ApiError::Net("timed out".into()), "Discord can't be reached (timed out)"),
            (ApiError::Garbled("EOF".into()), "Discord's answer can't be read (EOF)"),
        ];
        for (e, words) in &said {
            assert_eq!(e.to_string(), *words);
        }
        for l in i18n::LANGUAGES.iter().filter(|l| l.code != "en") {
            i18n::in_language(l.code, || {
                for (e, words) in &said[2..] {
                    let detail = &words[words.find('(').unwrap()..];
                    assert!(e.to_string().ends_with(detail) && e.to_string() != *words, "{}: {e}", l.code);
                }
                assert_ne!(ApiError::Unauthorized.to_string(), "Discord no longer accepts this login. Log in again.");
            });
        }
    }

    #[tokio::test]
    async fn bulk_ack_sends_at_most_100_per_request_and_mark_unread_is_manual() {
        let (base, requests) = ack_server(vec![(204, ""), (204, ""), (204, "")]).await;
        let api = Api::new(base, "mock-auth");
        let reads: Vec<(String, String)> = (0..101).map(|i| (i.to_string(), "9".into())).collect();
        api.ack_bulk(&reads).await.unwrap();
        api.mark_unread("20", "104", 2).await.unwrap();
        let requests = requests.lock().unwrap().clone();
        let count = |r: &str| {
            let body = r.split_once('\n').unwrap().1;
            serde_json::from_str::<serde_json::Value>(body).unwrap()["read_states"]
                .as_array()
                .unwrap()
                .len()
        };
        assert!(requests[0].starts_with("POST /read-states/ack-bulk HTTP/1.1"));
        assert_eq!((count(&requests[0]), count(&requests[1])), (100, 1));
        assert!(requests[2].starts_with("POST /channels/20/messages/104/ack HTTP/1.1"));
        assert!(requests[2].contains(r#""manual":true"#) && requests[2].contains(r#""mention_count":2"#));
    }
}
