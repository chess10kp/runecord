//! A message away from its conversation: search results, pins and the inbox.

use crate::app::*;
use std::ops::Range;

/// What a card says at most; the message itself is a press away.
const LENGTH: usize = 400;

/// A card to show. `key` and `label` name it to the keyboard and screen readers.
pub(in crate::app) struct MessageCard<'a> {
    pub key: String,
    pub label: String,
    pub message: &'a Message,
    /// Words to mark, in lower case.
    pub terms: &'a [String],
    /// The message last opened from this list.
    pub marked: bool,
    /// Another action, shown with "Jump".
    pub action: Option<El>,
}

/// Avatar, author, time, text and first picture. "Jump" shows under the pointer or the focus; the
/// caller says what a press does.
pub(in crate::app) fn message_card(s: &State, card: MessageCard<'_>, p: &Pal) -> El {
    let m = card.message;
    // Nicknames and server avatars belong to the open server.
    let here = m.guild_id.is_none() || m.guild_id == s.location.guild;
    let (name, face) = if here {
        (s.name_here(&m.author), s.avatar_url_here(&m.author))
    } else {
        (m.author.display(), m.author.avatar_url())
    };
    let color = s.color_here(&m.author.id).filter(|_| here).map_or(p.text, |c| p.legible(c));
    let words = plain_text(s, m);
    let marks = matches(&words, card.terms).into_iter().map(|r| Span::new(r.start, r.end).color(p.text).bg(c("#f0b232").alpha(0.35), 2.0));
    let marks = marks.collect();
    let tools = row()
        .pin(None, Some(sc(8.0)), Some(sc(8.0)), None)
        .h(sc(28.0))
        .px(sc(2.0))
        .center_y()
        .radius(control_radius())
        .fill(p.panel)
        .border(1.0, p.edge)
        .group_opacity(0.0, 1.0)
        .children(card.action)
        .child(
            el().key(format!("jump-{}", m.id))
                .h(sc(24.0))
                .px(sc(8.0))
                .center()
                .child(text(tr("Jump")).font(style(12.0, 600.0)).color(p.text)),
        );
    row()
        .key(card.key)
        .role("button")
        .label(card.label)
        .focusable(true)
        .w_full()
        .padding(sc(12.0))
        .gap(sc(12.0))
        .radius(sc(8.0))
        .fill(if card.marked { p.selected } else { p.chat })
        .border(1.0, p.edge)
        .reacts(p.hover)
        .hover_group()
        .child(avatar(s, name, &m.author.id, 32.0, face, p))
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(4.0))
                .child(
                    row()
                        .w_full()
                        .gap(sc(8.0))
                        .center_y()
                        .child(text(name.to_owned()).font(style(14.0, 600.0)).color(color).shrink().min_w(0.0).max_lines(1))
                        .child(text(stamp(m)).font(style(11.0, 400.0)).color(p.muted)),
                )
                .child(rich(words, marks).font(style(14.0, 400.0)).color(p.body).w_full().wrap_anywhere().max_lines(6))
                .children(message_picture(s, m).map(|url| wanted_picture(s, url, p).w(sc(132.0)).h(sc(84.0)))),
        )
        .child(tools)
}

/// Why the chat wouldn't show a message, if so.
fn withheld(s: &State, m: &Message) -> Option<&'static str> {
    if s.is_hidden(&m.author.id) {
        Some(tr("Message from someone you blocked or ignored"))
    } else {
        s.channel(&m.channel_id).and_then(|c| s.unconfirmed(c)).map(|_| tr("Age-restricted channel"))
    }
}

/// The first picture of a message that isn't covered in the chat, as a still.
pub(in crate::app) fn message_picture(s: &State, m: &Message) -> Option<String> {
    if withheld(s, m).is_some() {
        return None;
    }
    let spoilered = |url: &str| s.spoilered_link(&m.id, &m.content, url).is_some();
    m.attachments
        .iter()
        .find(|a| a.has_still() && !s.is_spoilered(&m.id, a))
        .map(|a| a.still_url())
        .or_else(|| m.embeds.iter().filter(|e| !e.url.as_deref().is_some_and(spoilered)).find_map(|e| e.image_preview_url()))
}

/// A picture that is fetched once it comes into view, filling the element it returns.
pub(in crate::app) fn wanted_picture(s: &State, url: String, p: &Pal) -> El {
    let frame = el().key(format!("picture-{url}")).radius(sc(6.0)).fill(p.hover);
    let frame = match s.assets.images.get(&url) {
        Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => frame,
    };
    composing::emoji::wanting(frame, url)
}

/// The clock for today's messages, else the day too.
fn stamp(m: &Message) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(&m.timestamp) else { return String::new() };
    let at = at.with_timezone(&chrono::Local);
    let today = at.date_naive() == crate::clock::now().with_timezone(&chrono::Local).date_naive();
    i18n::date(&at, if today { "%H:%M" } else { "%b %-d, %Y %H:%M" })
}

/// A message's text on one line: no markdown, and what the chat covers stays covered. None
/// when it has no text.
pub(in crate::app) fn message_words(s: &State, m: &Message) -> Option<String> {
    words_with(s, m, &|_, _| true)
}

/// [`message_words`] with only the spoilers covered that `covers` says, given their text and number.
/// Gift codes are left out: these words are read out, announced and shown in previews.
fn words_with(s: &State, m: &Message, covers: &dyn Fn(&str, u16) -> bool) -> Option<String> {
    let known = withheld(s, m).map(str::to_owned).or_else(|| content::summary(m));
    let words = known.or_else(|| {
        let mut words = String::new();
        flatten(&m.content, &|kind, id| s.mention_name(kind, id, &m.mentions), covers, &mut words);
        Some(words).filter(|w| !w.is_empty())
    });
    words.map(crate::gift::without_codes)
}

/// [`message_words`] for a card, or what the message has instead of text.
pub(in crate::app) fn plain_text(s: &State, m: &Message) -> String {
    words_or_kind(message_words(s, m), m)
}

/// [`plain_text`] as the chat shows it, where spoilers may have been opened.
pub(in crate::app) fn shown_text(s: &State, m: &Message) -> String {
    words_or_kind(words_with(s, m, &|src, spoiler| s.spoiler_hidden(&m.id, src, spoiler)), m)
}

fn words_or_kind(words: Option<String>, m: &Message) -> String {
    if let Some(words) = words {
        return shorten(words, LENGTH);
    }
    let what = if !m.attachments.is_empty() {
        tr("Attachment")
    } else if !m.embeds.is_empty() {
        tr("Embed")
    } else {
        tr("(no text)")
    };
    what.to_owned()
}

/// At most `most` characters, the last one telling that there was more.
pub(in crate::app) fn shorten(mut words: String, most: usize) -> String {
    if words.chars().nth(most).is_some()
        && let Some((end, _)) = words.char_indices().nth(most - 1)
    {
        words.truncate(end);
        words.push('…');
    }
    words
}

/// Markdown as plain words on one line, with spoilers covered.
pub(in crate::app) fn covered_words(src: &str, resolve: markdown::Resolve) -> String {
    let mut words = String::new();
    flatten(src, resolve, &|_, _| true, &mut words);
    words
}

fn flatten(src: &str, resolve: markdown::Resolve, covers: &dyn Fn(&str, u16) -> bool, out: &mut String) {
    use markdown::Block;
    for block in markdown::blocks(src) {
        match block {
            Block::Text(t) | Block::Heading(_, t) | Block::Subtext(t) => push_prose(&t, resolve, covers, out),
            Block::List(items) => items.iter().for_each(|i| push_prose(&i.text, resolve, covers, out)),
            Block::Quote(t) => flatten(&t, resolve, covers, out),
            Block::Code { body, .. } => push_words(&body, out),
        }
    }
}

fn push_prose(src: &str, resolve: markdown::Resolve, covers: &dyn Fn(&str, u16) -> bool, out: &mut String) {
    let (shown, runs) = markdown::parse(src, resolve);
    let mut at = 0;
    let mut open = String::with_capacity(shown.len());
    for r in runs.iter().filter(|r| r.flags.spoiler != 0 && covers(src, r.flags.spoiler)) {
        open.push_str(&shown[at..r.start]);
        open.extend(shown[r.start..r.end].chars().map(|c| if c.is_whitespace() { c } else { '█' }));
        at = r.end;
    }
    open.push_str(&shown[at..]);
    push_words(&open, out);
}

fn push_words(src: &str, out: &mut String) {
    for word in src.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The words of a query that results are marked with.
pub(super) fn terms(query: &str) -> Vec<String> {
    let words = query.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    words.map(|w| w.chars().map(lower).collect()).collect()
}

/// Where a word of `text` starts with one of `terms`, as byte ranges in order.
fn matches(text: &str, terms: &[String]) -> Vec<Range<usize>> {
    if terms.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().map(|(i, c)| (i, lower(c))).collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        // Scripts written without spaces match anywhere.
        let word = at == 0 || !chars[at - 1].1.is_alphanumeric() || !chars[at].1.is_ascii();
        let here = |term: &&String| chars.len() - at >= term.chars().count() && term.chars().zip(&chars[at..]).all(|(t, c)| t == c.1);
        match terms.iter().filter(|_| word).filter(here).map(|t| t.chars().count()).max() {
            Some(len) => {
                found.push(chars[at].0..chars.get(at + len).map_or(text.len(), |c| c.0));
                at += len;
            }
            None => at += 1,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_start_words_in_any_case_and_keep_their_bytes() {
        let found = |text: &str, query: &str| {
            matches(text, &terms(query)).into_iter().map(|r| text[r].to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(found("The Renderer re-renders; prerender", "render"), ["Render", "render"]);
        assert_eq!(found("ÉTÉ à l'été", "été"), ["ÉTÉ", "été"]);
        assert_eq!(found("今日は東京です", "東京"), ["東京"]);
        assert_eq!(found("a cat", "cat cats"), ["cat"]);
        assert!(found("nothing here", "").is_empty());
    }

    #[test]
    fn a_result_is_plain_words_with_spoilers_covered() {
        let (s, _rx) = testing::state();
        let said = |content: &str| {
            let m = Message { content: content.into(), mentions: vec![demo_user("9", "Bob")], ..Default::default() };
            plain_text(&s, &m)
        };
        assert_eq!(said("**Hi** <@9>,\n> see `code`"), "Hi @Bob, see code");
        assert_eq!(said("it was ||the cat||"), "it was ███ ███");
        assert_eq!(said("look:\n```rust\nfn main() {}\n```"), "look: fn main() {}");
        assert_eq!(said(&"word ".repeat(200)).chars().count(), LENGTH);
        let forwarded = json!({"id": "1", "channel_id": "22", "author": {"id": "9", "username": "bob"},
            "message_snapshots": [{"message": {"content": "so ||the cat||"}}]});
        assert_eq!(plain_text(&s, &serde_json::from_value(forwarded).unwrap()), "Forwarded: so ███ ███");
    }

    #[test]
    fn what_the_chat_covers_stays_off_the_cards() {
        let (mut s, _rx) = testing::state();
        let message = |extra: serde_json::Value| -> Message {
            let mut v = json!({"id": "1", "channel_id": "22", "content": "look", "author": {"id": "9", "username": "bob"}});
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            serde_json::from_value(v).unwrap()
        };
        let file = "https://cdn.discordapp.com/attachments/1/SPOILER_a.png";
        let spoiler = message(json!({"attachments": [{"id": "1", "filename": "SPOILER_a.png", "url": file,
            "content_type": "image/png", "width": 10, "height": 10}]}));
        assert_eq!(message_picture(&s, &spoiler), None);
        s.uncover(State::cover_key("1", file));
        assert!(message_picture(&s, &spoiler).is_some(), "opened in the chat");

        let link = |content: &str| {
            message(json!({"content": content, "embeds": [{"url": "https://x.io/a", "image": {"url": "https://x.io/a.png",
                "proxy_url": "https://images-ext-1.discordapp.net/external/a/https/x.io/a.png", "width": 10, "height": 10}}]}))
        };
        assert!(message_picture(&s, &link("https://x.io/a")).is_some());
        assert_eq!(message_picture(&s, &link("||https://x.io/a||")), None);

        let mut channel = s.channel("22").unwrap().clone();
        channel.nsfw = true;
        s.channels.upsert("100", channel);
        assert_eq!(message_picture(&s, &spoiler), None);
        assert_eq!(plain_text(&s, &spoiler), "Age-restricted channel");
        s.local.adult.insert("22".into());
        assert_eq!(plain_text(&s, &spoiler), "look");

        s.people.apply_relationship(Relationship { id: "9".into(), kind: 2, user: Some(demo_user("9", "Bob")), nickname: None });
        assert_eq!(message_picture(&s, &spoiler), None);
        assert_eq!(plain_text(&s, &spoiler), "Message from someone you blocked or ignored");
    }
}
