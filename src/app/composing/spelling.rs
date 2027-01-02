//! Spellcheck in the message box: what isn't checked, and the choice of language.

use super::*;
use std::ops::Range;

/// The parts of a message that aren't prose: code, links, mentions, emoji and commands.
pub(in crate::app) fn skipped(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    if text.starts_with('/') {
        out.push(0..text.find(char::is_whitespace).unwrap_or(text.len()));
    }
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let word = || rest.find(char::is_whitespace).unwrap_or(rest.len());
        let start_of_word = text[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let len = match c {
            '`' => {
                let ticks = rest.len() - rest.trim_start_matches('`').len();
                let fence = &rest[..ticks];
                // An open fence is code to the end; an open single tick is only a character.
                match rest[ticks..].find(fence) {
                    Some(end) => ticks + end + ticks,
                    None if ticks >= 3 => rest.len(),
                    None => 0,
                }
            }
            '<' if ["@", "#", ":", "/", "a:", "t:", "id:", "http"].iter().any(|p| rest[1..].starts_with(p)) => rest.find('>').map_or(0, |e| e + 1),
            '@' | '#' if start_of_word => word(),
            ':' if start_of_word => rest[1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|e| *e > 0 && rest[1 + e..].starts_with(':')).map_or(0, |e| e + 2),
            'h' | 'w' if start_of_word && ["https://", "http://", "www."].iter().any(|p| rest.starts_with(p)) => word(),
            _ => 0,
        };
        if len > 0 {
            out.push(at..at + len);
            at += len;
        } else {
            at += c.len_utf8();
        }
    }
    out
}

/// Takes the language from the configuration.
pub(in crate::app) fn choose() {
    let language = crate::config::get().spellcheck_language.clone();
    let chosen: Vec<String> = (!language.is_empty()).then_some(language).into_iter().collect();
    rune::spell::set_languages(&chosen);
}

/// "Spellcheck" in the settings: off, the system's language, or one that is installed.
pub(in crate::app) fn setting(p: &Pal) -> El {
    let cfg = crate::config::get();
    // A scene doesn't depend on the dictionaries of the computer it is drawn on.
    let installed = if crate::drawing_scene() { Vec::new() } else { rune::spell::available_languages() };
    let chosen = if cfg.spellcheck { Some(cfg.spellcheck_language.as_str()) } else { None };
    let pick = |key: String, label: String, value: Option<String>| {
        segment(&key, &label, chosen == value.as_deref(), p, move |s: &mut State| {
            tweak(s, |c| {
                c.spellcheck = value.is_some();
                c.spellcheck_language = value.clone().unwrap_or_default();
            });
            choose();
        })
    };
    let mut choices = row().max_w(sc(300.0)).flex_wrap().justify_end().gap(sc(6.0)).child(pick("spell-off".into(), tr("Off").into(), None)).child(pick("spell-system".into(), tr("System").into(), Some(String::new())));
    for tag in &installed {
        choices = choices.child(pick(format!("spell-{tag}"), rune::spell::language_name(tag), Some(tag.clone())));
    }
    let about = if installed.is_empty() {
        tr("Marks misspelled words. No dictionaries are installed: add one with the system's package manager, like hunspell-en_us.")
    } else {
        tr("Marks misspelled words, with suggestions in the menu.")
    };
    setting_row(tr("Spellcheck"), about, p, choices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_links_and_mentions_are_not_checked() {
        let left = |text: &str| {
            let mut out = text.to_owned();
            for r in skipped(text).into_iter().rev() {
                out.replace_range(r, "·");
            }
            out
        };
        assert_eq!(left("see `foo bar` and ```rs\nlet x``` ok"), "see · and · ok");
        assert_eq!(left("open ```rs\nlet x"), "open ·");
        assert_eq!(left("a ` b"), "a ` b");
        assert_eq!(left("ask @Åsa or #gen, <@!12> <a:wave:5> :wave: at 10:30:00"), "ask · or · · · · at 10:30:00");
        assert_eq!(left("https://x.y/z www.a.b me@home whale"), "· · me@home whale");
        assert_eq!(left("/roll two dice"), "· two dice");
        assert_eq!(left("ñandú: é <3"), "ñandú: é <3");
    }
}
