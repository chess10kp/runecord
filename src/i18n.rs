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
    /// Numbers with fewer digits before the decimals aren't grouped.
    least: usize,
    source: &'static str,
}

pub static LANGUAGES: [Language; 2] = [
    Language { code: "en", name: "English", dates: chrono::Locale::en_US, point: '.', group: ',', least: 4, source: "" },
    Language { code: "es", name: "Español", dates: chrono::Locale::es_ES, point: ',', group: '.', least: 5, source: include_str!("../lang/es.tsv") },
];

#[cfg(not(test))]
static CURRENT: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
thread_local! {
    /// Tests run side by side, so each has a language of its own.
    static CURRENT: AtomicUsize = const { AtomicUsize::new(0) };
}

/// The language in use, in [`LANGUAGES`].
fn current() -> usize {
    #[cfg(not(test))]
    return CURRENT.load(Ordering::Relaxed);
    #[cfg(test)]
    CURRENT.with(|c| c.load(Ordering::Relaxed))
}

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
    let chosen = chosen.unwrap_or_else(|| system(|k| std::env::var(k).ok()));
    #[cfg(not(test))]
    CURRENT.store(chosen, Ordering::Relaxed);
    #[cfg(test)]
    CURRENT.with(|c| c.store(chosen, Ordering::Relaxed));
}

/// The current language as Discord names it, for lists Discord translates itself.
pub fn locale() -> &'static str {
    match LANGUAGES[current()].code {
        "es" => "es-ES",
        _ => "en-US",
    }
}

/// `en` in the current language.
pub fn tr(en: &'static str) -> &'static str {
    match current() {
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
    let dates = LANGUAGES[current()].dates;
    at.format_localized(tr(format), dates).to_string()
}

/// The day of a time in Unix seconds, here and in the current language.
pub fn day(at: i64) -> String {
    date(&local(at), "%B %-d, %Y")
}

/// The same with the time of day.
pub fn moment(at: i64) -> String {
    date(&local(at), "%B %-d, %Y %H:%M")
}

fn local(at: i64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&chrono::Local)
}

/// A whole number, as the current language writes it.
pub fn number(n: u64) -> String {
    LANGUAGES[current()].grouped(n, 0)
}

/// An amount counted in units of its last decimal, as the current language writes it.
pub fn decimal(amount: i64, places: u32) -> String {
    let sign = if amount < 0 { "-" } else { "" };
    format!("{sign}{}", LANGUAGES[current()].grouped(amount.unsigned_abs(), places))
}

impl Language {
    fn grouped(&self, amount: u64, places: u32) -> String {
        // No currency has more; a bigger number is a mistake and would only add zeros.
        let places = places.min(8) as usize;
        let digits = format!("{amount:0>width$}", width = places + 1);
        let (whole, part) = digits.split_at(digits.len() - places);
        let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
        for (i, d) in whole.chars().enumerate() {
            if i > 0 && whole.len() >= self.least && (whole.len() - i) % 3 == 0 {
                out.push(self.group);
            }
            out.push(d);
        }
        if places > 0 {
            out.push(self.point);
            out.push_str(part);
        }
        out
    }
}

/// How many digits a currency, in lower case, has after the point, by ISO 4217 as of 2026-09-17; the rest have two.
/// https://www.six-group.com/dam/download/financial-information/data-center/iso-currrency/lists/list-one.xml
fn digits_of(currency: &str) -> u32 {
    match currency {
        "bif" | "clp" | "djf" | "gnf" | "isk" | "jpy" | "kmf" | "krw" | "pyg" | "rwf" | "ugx" | "uyi" | "vnd" | "vuv" | "xaf" | "xof" | "xpf" => 0,
        "bhd" | "iqd" | "jod" | "kwd" | "lyd" | "omr" | "tnd" => 3,
        "clf" | "uyw" => 4,
        _ => 2,
    }
}

fn symbol(currency: &str) -> Option<&'static str> {
    Some(match currency {
        // Many currencies share the sign, so languages differ on whether it is enough.
        "usd" => tr("$"),
        "eur" => "€",
        "gbp" => "£",
        "jpy" => "¥",
        "krw" => "₩",
        "inr" => "₹",
        "brl" => "R$",
        "try" => "₺",
        "cad" => "CA$",
        "aud" => "A$",
        "mxn" => "MX$",
        _ => return None,
    })
}

/// An amount in its currency's smallest unit, as the current language writes it: "$1,499.00".
/// `exponent` is how many decimals Discord says it has; without it the currency tells.
pub fn money(amount: i64, currency: &str, exponent: Option<u32>) -> String {
    let currency = currency.to_ascii_lowercase();
    if currency == "discord_orb" {
        return tf!("{n} Orbs", n = decimal(amount, 0));
    }
    let n = decimal(amount, exponent.unwrap_or_else(|| digits_of(&currency)));
    match symbol(&currency) {
        Some(symbol) => tf!("{symbol}{n}", symbol = symbol, n = n),
        None => tf!("{n} {code}", n = n, code = currency.to_uppercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_the_language() {
        let [en, es] = &LANGUAGES;
        let of = |l: &Language| [912, 4821, 48_210, 1_204_553].map(|n| l.grouped(n, 0));
        assert_eq!(of(en), ["912", "4,821", "48,210", "1,204,553"]);
        assert_eq!(of(es), ["912", "4821", "48.210", "1.204.553"]);
        let of = |l: &Language| [7, 482_100, 1_234_567].map(|n| l.grouped(n, 2));
        assert_eq!(of(en), ["0.07", "4,821.00", "12,345.67"]);
        assert_eq!(of(es), ["0,07", "4821,00", "12.345,67"]);
    }

    #[test]
    fn amounts_have_as_many_decimals_as_their_currency() {
        assert_eq!(money(999, "usd", None), "$9.99");
        assert_eq!(money(149_900, "USD", Some(2)), "$1,499.00");
        assert_eq!(money(5, "eur", None), "€0.05");
        assert_eq!(money(1_100_000, "vnd", None), "1,100,000 VND");
        assert_eq!(money(1200, "jpy", None), "¥1,200");
        assert_eq!(money(1234, "kwd", None), "1.234 KWD");
        assert_eq!(money(5, "kwd", None), "0.005 KWD");
        assert_eq!(money(1200, "isk", None), "1,200 ISK");
        assert_eq!(money(120_000, "mga", None), "1,200.00 MGA");
        assert_eq!(money(1500, "mga", Some(0)), "1,500 MGA");
        assert_eq!(money(1999, "xyz", Some(1)), "199.9 XYZ");
        assert_eq!(money(700, "discord_orb", None), "700 Orbs");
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
