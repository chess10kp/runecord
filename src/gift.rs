//! Gift codes in links and addresses. Whoever reads one can claim the gift, so they are kept out
//! of everything that is logged or announced.

use std::borrow::Cow;

/// What gift links start with, before the code.
const HOSTS: [&str; 3] = ["discord.gift/", "discord.com/gifts/", "discordapp.com/gifts/"];

fn is_code_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

fn is_code(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_code_char)
}

/// The code in a gift link.
pub fn parse(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let code = HOSTS.into_iter().find_map(|p| rest.strip_prefix(p))?;
    code.split(['?', '#', '/']).next().filter(|c| is_code(c))
}

/// The code in what someone typed: a link, or the code alone.
pub fn typed(text: &str) -> Option<&str> {
    let text = text.trim();
    parse(text).or_else(|| Some(text).filter(|t| is_code(t)))
}

/// Gift codes in a message, without repeats.
pub fn codes(content: &str) -> Vec<&str> {
    let mut found = Vec::new();
    if !content.contains("gift") {
        return found;
    }
    for word in content.split(|c: char| c.is_whitespace() || "<>()[]|\"'`".contains(c)) {
        let word = word.trim_start_matches(['*', '_', '~']).trim_end_matches(['.', ',', '!', '?', ':', ';', '*', '_', '~']);
        if let Some(code) = parse(word)
            && !found.contains(&code)
        {
            found.push(code);
        }
    }
    found
}

/// `text` with the codes of its gift links left out, wherever in a word they are.
pub fn without_codes(text: String) -> String {
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(end) = HOSTS.iter().filter_map(|h| Some(rest.find(*h)? + h.len())).min() {
        let (before, after) = rest.split_at(end);
        let code = after.find(|c: char| !is_code_char(c)).unwrap_or(after.len());
        out.push_str(before);
        out.push_str(if code > 0 { "…" } else { "" });
        rest = &after[code..];
    }
    if out.is_empty() {
        return text;
    }
    out.push_str(rest);
    out
}

/// `text` about a request to `path`, without the gift code the path holds.
pub fn without_code_of<'a>(path: &str, text: &'a str) -> Cow<'a, str> {
    let code = path.split_once("/gift-codes/").and_then(|(_, rest)| rest.split(['/', '?', '#']).next());
    match code.filter(|c| !c.is_empty()) {
        Some(code) => text.replace(code, "…").into(),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_found_in_links_and_typed_text() {
        assert_eq!(parse("https://discord.gift/AbC123?x=1"), Some("AbC123"));
        assert_eq!(parse("discord.com/gifts/WUMP-1"), Some("WUMP-1"));
        assert_eq!(parse("https://evil.example/discord.gift/abc"), None);
        assert_eq!((parse("discord.gift/"), parse("https://discord.gift.evil.example/abc")), (None, None));
        assert_eq!(codes("**discord.gift/a** <https://discord.gift/b>, ||discord.gift/c|| discord.gift/a!"), ["a", "b", "c"]);
        assert_eq!((typed("  AbC "), typed("https://discord.gift/AbC"), typed("two words"), typed("")), (Some("AbC"), Some("AbC"), None, None));
    }

    #[test]
    fn codes_are_left_out_of_text_and_addresses() {
        assert_eq!(without_codes("for you: https://discord.gift/SECRET1 enjoy".into()), "for you: https://discord.gift/… enjoy");
        assert_eq!(without_codes("code:https://discord.gift/A-1 discord.com/gifts/B2, discord.gift/".into()), "code:https://discord.gift/… discord.com/gifts/…, discord.gift/");
        assert_eq!(without_codes("no gift here".into()), "no gift here");
        let path = "/entitlements/gift-codes/SECRET1/redeem?a=b";
        assert_eq!(without_code_of(path, path), "/entitlements/gift-codes/…/redeem?a=b");
        assert_eq!(without_code_of(path, "no SECRET1"), "no …");
        assert_eq!(without_code_of("/users/@me/entitlements/gift-codes", "x"), "x");
    }
}
