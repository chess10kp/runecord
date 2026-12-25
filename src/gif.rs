//! GIF search results as Discord's own picker gets them. The route is undocumented; Discord
//! relays its GIF provider (Klipy now, Tenor before).

use serde_json::Value;

/// Results shown in the grid.
pub const MAX_RESULTS: usize = 12;

/// Domains the providers serve pictures from.
const PROVIDERS: [&str; 4] = ["klipy.com", "tenor.com", "tenor.co", "giphy.com"];

#[derive(Clone, Debug, PartialEq)]
pub struct Gif {
    /// Its page, which a message sends and Discord unfurls into the animation.
    pub url: String,
    /// A small picture or animation for the grid.
    pub preview: String,
}

/// The first entries of a `/gifs/search` response, for the grid of `/gif`.
pub fn parse(results: &Value) -> Vec<Gif> {
    let mut gifs = parse_all(results);
    gifs.truncate(MAX_RESULTS);
    gifs
}

/// The usable entries of a GIF list.
pub fn parse_all(results: &Value) -> Vec<Gif> {
    results
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|gif| {
            let url = gif["url"].as_str().filter(|u| u.starts_with("https://"))?;
            // `src` is the small rendition asked for; the others can be several megabytes.
            let preview = ["src", "gif_src", "preview"]
                .into_iter()
                .filter_map(|key| gif[key].as_str())
                .map(|u| match u.strip_prefix("//") {
                    Some(rest) => format!("https://{rest}"),
                    None => u.to_owned(),
                })
                .find(|u| is_preview_url(u) && is_picture(u))?;
            Some(Gif {
                url: url.to_owned(),
                preview,
            })
        })
        .collect()
}

/// Whether the grid may fetch `url`: https, from a GIF provider or Discord's own proxy. The
/// request carries no credentials, but it does tell the host this machine's address.
pub fn is_preview_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let provider = !host.contains(['@', ':'])
        && PROVIDERS.iter().any(|domain| {
            host.strip_suffix(domain)
                .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
        });
    provider || crate::worker::is_cdn(url)
}

/// Whether the address names a format the grid can draw; videos are not.
fn is_picture(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        ["gif", "webp", "png", "jpg", "jpeg"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn results_keep_the_page_and_the_small_picture_from_known_hosts() {
        let results = json!([
            // The small rendition wins over the full ones.
            {"url": "https://klipy.com/gifs/a", "src": "https://static.klipy.com/a-tiny.gif",
             "gif_src": "https://static.klipy.com/a.webp", "preview": "https://static.klipy.com/a.gif"},
            // A video can't be drawn; the next picture is used, scheme added.
            {"url": "https://tenor.com/view/b", "src": "https://media.tenor.com/b.mp4",
             "gif_src": "//media.tenor.com/b.gif"},
            // Nothing to send, nothing to show, and pictures from somewhere else.
            {"src": "https://static.klipy.com/c.gif"},
            {"url": "https://klipy.com/gifs/d", "src": "https://static.klipy.com/d.mp4"},
            {"url": "https://klipy.com/gifs/e", "src": "https://evil-klipy.com/e.gif",
             "gif_src": "http://static.klipy.com/e.gif", "preview": "https://klipy.com@evil.test/e.gif"}
        ]);
        assert_eq!(
            parse(&results),
            [
                Gif {
                    url: "https://klipy.com/gifs/a".into(),
                    preview: "https://static.klipy.com/a-tiny.gif".into()
                },
                Gif {
                    url: "https://tenor.com/view/b".into(),
                    preview: "https://media.tenor.com/b.gif".into()
                },
            ]
        );
        assert!(parse(&json!({"message": "nope"})).is_empty());
    }
}
