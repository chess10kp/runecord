//! The interface's language. English text in the source is the key; `lang/*.tsv` holds each
//! translation as `English<tab>translated`, and what a file leaves out stays English.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A language, by the code settings and the system use.
pub struct Language {
    pub code: &'static str,
    /// In the language itself.
    pub name: &'static str,
    dates: chrono::Locale,
    /// Before decimals, and between thousands.
    point: char,
    group: char,
    source: &'static str,
}

pub static LANGUAGES: [Language; 2] = [
    Language { code: "en", name: "English", dates: chrono::Locale::en_US, point: '.', group: ',', source: "" },
    Language { code: "es", name: "Español", dates: chrono::Locale::es_ES, point: ',', group: '.', source: include_str!("../lang/es.tsv") },
];

/// The language in use, in [`LANGUAGES`].
static CURRENT: AtomicUsize = AtomicUsize::new(0);

fn catalog(language: usize) -> &'static HashMap<String, &'static str> {
    static CATALOGS: [OnceLock<HashMap<String, &'static str>>; LANGUAGES.len()] = [const { OnceLock::new() }; LANGUAGES.len()];
    CATALOGS[language].get_or_init(|| {
        let lines = LANGUAGES[language].source.lines().filter_map(|l| l.split_once('\t'));
        lines.map(|(en, own)| (en.replace("\\n", "\n"), own)).collect()
    })
}

/// The first of the system's languages we have.
fn system(var: impl Fn(&str) -> Option<String>) -> usize {
    let listed = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"].into_iter().filter_map(var);
    let mut codes = listed.flat_map(|v| v.split(':').map(str::to_owned).collect::<Vec<_>>());
    codes
        .find_map(|c| {
            let c = c.split(['_', '.', '-', '@']).next().unwrap_or_default().to_lowercase();
            LANGUAGES.iter().position(|l| l.code == c)
        })
        .unwrap_or(0)
}

/// Uses the language with this code, or the system's when it is empty.
pub fn choose(code: &str) {
    let chosen = LANGUAGES.iter().position(|l| l.code == code);
    CURRENT.store(chosen.unwrap_or_else(|| system(|k| std::env::var(k).ok())), Ordering::Relaxed);
}

/// `en` in the current language.
pub fn tr(en: &'static str) -> &'static str {
    match CURRENT.load(Ordering::Relaxed) {
        0 => en,
        language => catalog(language).get(en).copied().unwrap_or(en),
    }
}

/// Puts values in a translated template; use [`tf!`](crate::i18n::tf).
pub fn fill(template: &'static str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = tr(template);
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let Some((name, after)) = after.split_once('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        if let Some((_, value)) = values.iter().find(|v| v.0 == name) {
            let _ = write!(out, "{value}");
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `format!` in the current language: `tf!("Kick {name}?", name = user)`.
macro_rules! tf {
    ($template:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::fill($template, &[$((stringify!($name), &$value as &dyn std::fmt::Display)),*])
    };
}
pub(crate) use tf;

/// A date in the current language; `format` is translated too, as its order may differ.
pub fn date<Tz: chrono::TimeZone>(at: &chrono::DateTime<Tz>, format: &'static str) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let dates = LANGUAGES[CURRENT.load(Ordering::Relaxed)].dates;
    at.format_localized(tr(format), dates).to_string()
}

/// An amount counted in units of its last decimal, as the current language writes numbers.
pub fn decimal(amount: i64, places: u32) -> String {
    let l = &LANGUAGES[CURRENT.load(Ordering::Relaxed)];
    grouped(amount, places, l.point, l.group)
}

fn grouped(amount: i64, places: u32, point: char, group: char) -> String {
    // No currency has more; a bigger number is a mistake and would only add zeros.
    let places = places.min(8) as usize;
    let digits = format!("{:0>width$}", amount.unsigned_abs(), width = places + 1);
    let (whole, part) = digits.split_at(digits.len() - places);
    let mut out = String::new();
    if amount < 0 {
        out.push('-');
    }
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(group);
        }
        out.push(c);
    }
    if places > 0 {
        out.push(point);
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(grouped(1_234_567, 2, '.', ','), "12,345.67");
        assert_eq!(grouped(1_234_567, 2, ',', '.'), "12.345,67");
        assert_eq!((grouped(7, 2, ',', '.').as_str(), grouped(1000, 0, '.', ',').as_str()), ("0,07", "1,000"));
    }

    #[test]
    fn the_first_known_system_language_wins() {
        let of = |pairs: &'static [(&str, &str)]| {
            system(move |k| pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_owned()))
        };
        assert_eq!(LANGUAGES[of(&[("LANG", "es_MX.UTF-8")])].code, "es");
        assert_eq!(LANGUAGES[of(&[("LANGUAGE", "xx:es"), ("LANG", "en_US.UTF-8")])].code, "es");
        assert_eq!(LANGUAGES[of(&[("LANG", "C")])].code, "en");
    }

    #[test]
    fn templates_fill_by_name_in_any_order() {
        assert_eq!(tf!("{a} and {b}", b = 2, a = "one"), "one and 2");
        assert_eq!(tf!("nothing"), "nothing");
    }

    /// A translation that loses a value, or keys text the source no longer has, is a mistake.
    #[test]
    fn catalogs_match_the_source_and_keep_every_value() {
        let names = |s: &str| {
            let mut found: Vec<String> = s.split('{').skip(1).filter_map(|p| Some(p.split_once('}')?.0.to_owned())).collect();
            found.sort();
            found
        };
        fn read(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    read(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push_str(&std::fs::read_to_string(path).unwrap());
                }
            }
        }
        let mut source = String::new();
        read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut source);
        for l in LANGUAGES.iter().filter(|l| !l.source.is_empty()) {
            for line in l.source.lines() {
                let (en, own) = line.split_once('\t').unwrap_or_else(|| panic!("{}: no tab in {line:?}", l.code));
                assert_eq!(names(en), names(own), "{}: {en}", l.code);
                assert!(!own.trim().is_empty(), "{}: {en}", l.code);
                let quoted = format!("\"{}\"", en.replace('"', "\\\""));
                assert!(source.contains(&quoted), "{}: not in the source: {en}", l.code);
            }
        }
    }
}
