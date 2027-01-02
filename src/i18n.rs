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
    source: &'static str,
}

pub static LANGUAGES: [Language; 2] = [
    Language { code: "en", name: "English", dates: chrono::Locale::en_US, source: "" },
    Language { code: "es", name: "Español", dates: chrono::Locale::es_ES, source: include_str!("../lang/es.tsv") },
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

/// How many digits a currency has after the point, by ISO 4217 as of 2026-09-17; the rest have two.
/// https://www.six-group.com/dam/download/financial-information/data-center/iso-currrency/lists/list-one.xml
fn digits_of(currency: &str) -> u32 {
    match currency.to_ascii_lowercase().as_str() {
        "bif" | "clp" | "djf" | "gnf" | "isk" | "jpy" | "kmf" | "krw" | "pyg" | "rwf" | "ugx" | "uyi" | "vnd" | "vuv" | "xaf" | "xof" | "xpf" => 0,
        "bhd" | "iqd" | "jod" | "kwd" | "lyd" | "omr" | "tnd" => 3,
        "clf" | "uyw" => 4,
        _ => 2,
    }
}

/// An amount in its currency's smallest unit, as the current language writes it: "1,499.00 USD".
/// `exponent` says how many digits are after the point; without it the currency does.
pub fn money(amount: u64, exponent: Option<u32>, currency: &str) -> String {
    money_in(LANGUAGES[CURRENT.load(Ordering::Relaxed)].code, amount, exponent, currency)
}

fn money_in(language: &str, amount: u64, exponent: Option<u32>, currency: &str) -> String {
    let digits = exponent.unwrap_or_else(|| digits_of(currency)).min(8);
    let unit = 10u64.pow(digits);
    let whole = (amount / unit).to_string();
    // Spanish leaves four digits together.
    let (point, comma, least) = if language == "es" { (',', '.', 5) } else { ('.', ',', 4) };
    let mut out = String::new();
    for (i, d) in whole.chars().enumerate() {
        if i > 0 && whole.len() >= least && (whole.len() - i) % 3 == 0 {
            out.push(comma);
        }
        out.push(d);
    }
    if digits > 0 {
        out.push_str(&format!("{point}{:0width$}", amount % unit, width = digits as usize));
    }
    format!("{out} {}", currency.to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_follows_the_language_and_the_currencys_smallest_unit() {
        assert_eq!(money_in("en", 149_900, Some(2), "usd"), "1,499.00 USD");
        assert_eq!(money_in("es", 149_900, None, "eur"), "1499,00 EUR");
        assert_eq!(money_in("es", 1_234_567_805, None, "eur"), "12.345.678,05 EUR");
        assert_eq!(money_in("en", 1500, None, "jpy"), "1,500 JPY");
        assert_eq!(money_in("en", 5, None, "kwd"), "0.005 KWD");
        assert_eq!(money_in("en", 1500, None, "isk"), "1,500 ISK");
        assert_eq!(money_in("en", 1500, None, "mga"), "15.00 MGA");
        assert_eq!(money_in("en", 1500, Some(0), "mga"), "1,500 MGA");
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
