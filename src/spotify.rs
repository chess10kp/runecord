//! Spotify's Web API player, used with the access token of the account's Spotify connection.

use crate::model::percent_encode;
use reqwest::{Method, Url};
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::time::Duration;

const PLAYER: &str = "https://api.spotify.com/v1/me/player";
/// The only host that is sent the token.
const API_HOST: &str = "api.spotify.com";
const ART: &str = "https://i.scdn.co/image/";
/// Seconds to wait when Spotify says it's busy but not for how long.
const SHORT_BREAK: u64 = 5;

/// An access token, left out of debug output.
#[derive(Clone, PartialEq)]
pub struct Token(String);

impl Token {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(hidden)")
    }
}

/// The account's Spotify connection.
#[derive(Clone, Debug, PartialEq)]
pub struct Linked {
    pub token: Token,
    /// The account is set to show what Spotify plays.
    pub shown: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// What the player is doing.
    State,
    Play { track: String, at_ms: i64 },
    Seek { at_ms: i64 },
    /// Pauses only while the player still plays this track; answers with what it was doing.
    Pause { track: String },
}

/// What the player was doing when asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playing {
    pub track: Option<String>,
    /// The track asked for, when Spotify plays another copy of it in this country.
    pub original: Option<String>,
    pub playing: bool,
    pub at_ms: i64,
    pub length_ms: Option<i64>,
}

impl Playing {
    fn parse(v: &Value) -> Option<Self> {
        let id = |v: &Value| v["id"].as_str().map(str::to_owned);
        v.is_object().then(|| Self {
            track: id(&v["item"]),
            original: id(&v["item"]["linked_from"]),
            playing: v["is_playing"] == true,
            at_ms: v["progress_ms"].as_i64().unwrap_or(0),
            length_ms: v["item"]["duration_ms"].as_i64(),
        })
    }

    pub fn is(&self, track: &str) -> bool {
        self.track.as_deref() == Some(track) || self.original.as_deref() == Some(track)
    }
}

/// Why Spotify can't be used.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    NotLinked,
    /// The connection no longer works, or allows too little.
    Relink,
    /// The token ran out.
    Expired,
    Premium,
    NoDevice,
    /// Too many requests: seconds until the next one.
    Busy(u64),
    /// Every request Discord's app may make is used up.
    Quota,
    Refused(String),
    Down(String),
}

/// The id of the Spotify connection in Discord's list of ours, and whether the account shows what it plays.
pub fn connection(list: &Value) -> Result<(String, bool), Problem> {
    let ours = list.as_array().into_iter().flatten().filter(|c| c["type"] == "spotify");
    let best = ours.min_by_key(|c| c["revoked"] == true).ok_or(Problem::NotLinked)?;
    match best["id"].as_str() {
        Some(id) if best["revoked"] != true => Ok((percent_encode(id), best["show_activity"] == true)),
        _ => Err(Problem::Relink),
    }
}

/// A track's id is 22 letters and digits.
pub fn is_track(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The song's page, which Spotify's app opens too.
pub fn track_page(track: &str) -> String {
    format!("https://open.spotify.com/track/{track}")
}

/// Where the picture an activity names as `spotify:<id>` is.
pub fn art_url(name: &str) -> Option<String> {
    let url = format!("{ART}{}", name.strip_prefix("spotify:")?);
    is_art(&url).then_some(url)
}

pub fn is_art(url: &str) -> bool {
    url.strip_prefix(ART).is_some_and(|id| (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn allowed(url: &Url) -> bool {
    url.scheme() == "https" && url.host_str() == Some(API_HOST) && url.port().is_none() && url.username().is_empty()
}

/// What an answer means. A success without a body is `Null`.
fn judge(status: u16, retry_after: Option<u64>, body: &str) -> Result<Value, Problem> {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(v);
    }
    let (reason, message) = (v["error"]["reason"].as_str().unwrap_or_default(), v["error"]["message"].as_str().unwrap_or_default());
    let says = |word: &str| message.to_lowercase().contains(word);
    Err(match (status, reason) {
        (401, _) => Problem::Expired,
        (429, "QUOTA_EXCEEDED") => Problem::Quota,
        (429, _) => Problem::Busy(retry_after.unwrap_or(SHORT_BREAK)),
        (_, "PREMIUM_REQUIRED") => Problem::Premium,
        (_, "NO_ACTIVE_DEVICE") => Problem::NoDevice,
        (403, "") if says("scope") => Problem::Relink,
        (403, _) if says("premium") => Problem::Premium,
        (404, _) if says("device") => Problem::NoDevice,
        (500.., _) => Problem::Down(format!("HTTP {status}")),
        _ if message.is_empty() => Problem::Refused(format!("HTTP {status}")),
        _ => Problem::Refused(message.chars().take(200).collect()),
    })
}

async fn ask(token: &Token, method: Method, path: &str, body: Option<&Value>) -> Result<Value, Problem> {
    static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
        // A redirect would carry the request elsewhere.
        reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client")
    });
    let url = Url::parse(&format!("{PLAYER}{path}")).ok().filter(allowed).ok_or_else(|| Problem::Refused("bad address".into()))?;
    let request = HTTP.request(method.clone(), url).bearer_auth(&token.0);
    let request = match body {
        Some(body) => request.json(body),
        // Spotify turns away a change that doesn't say it is empty.
        None if method == Method::PUT => request.header(reqwest::header::CONTENT_LENGTH, "0"),
        None => request,
    };
    let down = |e: reqwest::Error| Problem::Down(e.without_url().to_string());
    let response = request.send().await.map_err(down)?;
    let status = response.status().as_u16();
    let retry_after = response.headers().get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok()?.trim().parse().ok());
    judge(status, retry_after, &response.text().await.map_err(down)?)
}

/// The one computer with Spotify open. Music shouldn't start on a speaker nobody chose.
fn only_computer(devices: &Value) -> Option<&str> {
    let all = devices["devices"].as_array().into_iter().flatten();
    let mut ours = all.filter(|d| d["type"] == "Computer" && d["is_restricted"] != true).filter_map(|d| d["id"].as_str());
    ours.next().filter(|_| ours.next().is_none())
}

/// Does one thing with the player. Only `State` and `Pause` answer with what it was doing.
pub async fn run(token: &Token, action: &Action) -> Result<Option<Playing>, Problem> {
    match action {
        Action::State => Ok(Playing::parse(&ask(token, Method::GET, "", None).await?)),
        Action::Play { track, at_ms } => {
            let body = json!({"uris": [format!("spotify:track:{track}")], "position_ms": at_ms});
            match ask(token, Method::PUT, "/play", Some(&body)).await {
                // Spotify forgets an open player that hasn't played for a while, unless it is named.
                Err(Problem::NoDevice) => {
                    let devices = ask(token, Method::GET, "/devices", None).await?;
                    let id = percent_encode(only_computer(&devices).ok_or(Problem::NoDevice)?);
                    ask(token, Method::PUT, &format!("/play?device_id={id}"), Some(&body)).await?;
                }
                answer => _ = answer?,
            }
            Ok(None)
        }
        Action::Seek { at_ms } => {
            ask(token, Method::PUT, &format!("/seek?position_ms={at_ms}"), None).await?;
            Ok(None)
        }
        Action::Pause { track } => {
            let now = Playing::parse(&ask(token, Method::GET, "", None).await?);
            if now.as_ref().is_some_and(|p| p.playing && p.is(track)) {
                ask(token, Method::PUT, "/pause", None).await?;
            }
            Ok(now)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_say_what_is_missing() {
        let player = |status, reason: &str| judge(status, None, &json!({"error": {"status": status, "message": "Player command failed", "reason": reason}}).to_string());
        assert_eq!(judge(204, None, ""), Ok(Value::Null));
        assert_eq!(judge(401, None, r#"{"error":{"status":401,"message":"The access token expired"}}"#), Err(Problem::Expired));
        assert_eq!(player(403, "PREMIUM_REQUIRED"), Err(Problem::Premium));
        assert_eq!(player(404, "NO_ACTIVE_DEVICE"), Err(Problem::NoDevice));
        assert_eq!(player(403, "UNKNOWN"), Err(Problem::Refused("Player command failed".into())));
        assert_eq!(judge(403, None, r#"{"error":{"status":403,"message":"Insufficient client scope"}}"#), Err(Problem::Relink));
        assert_eq!(judge(429, Some(7), r#"{"error":{"status":429,"message":"Too many requests"}}"#), Err(Problem::Busy(7)));
        assert_eq!(judge(429, None, ""), Err(Problem::Busy(SHORT_BREAK)));
        assert_eq!(judge(429, Some(7), r#"{"error":{"status":429,"reason":"QUOTA_EXCEEDED"}}"#), Err(Problem::Quota));
        assert_eq!(judge(502, None, "<html>"), Err(Problem::Down("HTTP 502".into())));
    }

    #[test]
    fn the_token_goes_to_spotify_only_and_never_shows() {
        let to = |url: &str| allowed(&Url::parse(url).unwrap());
        assert!(to("https://api.spotify.com/v1/me/player/play?device_id=a"));
        for bad in ["http://api.spotify.com/v1", "https://api.spotify.com.evil.example/", "https://api.spotify.com@evil.example/", "https://api.spotify.com:8443/", "https://open.spotify.com/"] {
            assert!(!to(bad), "{bad}");
        }
        let linked = Linked { token: Token::new("s3cret"), shown: true };
        assert!(!format!("{linked:?}").contains("s3cret"));
    }

    #[test]
    fn a_working_connection_is_preferred_and_a_missing_or_revoked_one_told_apart() {
        let spotify = |id: &str, revoked: bool| json!({"type": "spotify", "id": id, "revoked": revoked, "show_activity": true});
        let github = json!({"type": "github", "id": "1"});
        assert_eq!(connection(&json!([github])), Err(Problem::NotLinked));
        assert_eq!(connection(&json!([github, spotify("a", true)])), Err(Problem::Relink));
        assert_eq!(connection(&json!([spotify("a", true), spotify("b/c", false)])), Ok(("b%2Fc".into(), true)));
    }

    #[test]
    fn an_idle_player_is_used_only_when_it_is_the_one_computer() {
        let device = |kind: &str, id: &str| json!({"type": kind, "id": id, "is_restricted": false});
        assert_eq!(only_computer(&json!({"devices": [device("Speaker", "s"), device("Computer", "c")]})), Some("c"));
        assert_eq!(only_computer(&json!({"devices": [device("Speaker", "s")]})), None);
        assert_eq!(only_computer(&json!({"devices": [device("Computer", "a"), device("Computer", "b")]})), None);
    }

    #[test]
    fn pictures_come_from_spotifys_image_host_only() {
        assert_eq!(art_url("spotify:ab67616d").as_deref(), Some("https://i.scdn.co/image/ab67616d"));
        assert_eq!(art_url("spotify:../x"), None);
        assert_eq!(art_url("mp:external/a.png"), None);
        assert!(!is_art("https://i.scdn.co.evil.example/image/ab"));
    }

    #[test]
    fn a_copy_of_a_track_for_this_country_counts_as_the_track() {
        let p = Playing::parse(&json!({"is_playing": true, "progress_ms": 5, "item": {"id": "here", "duration_ms": 9, "linked_from": {"id": "asked"}}})).unwrap();
        assert!(p.is("asked") && p.is("here") && !p.is("other"));
        assert_eq!((p.at_ms, p.length_ms), (5, Some(9)));
        assert_eq!(Playing::parse(&Value::Null), None);
    }
}
