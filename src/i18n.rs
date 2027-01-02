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
    /// As Discord names it: https://docs.discord.food/reference#locales
    locale: &'static str,
    dates: chrono::Locale,
    /// Before decimals, and between thousands.
    point: char,
    group: char,
    /// Numbers with fewer digits before the decimals aren't grouped.
    least: usize,
    source: &'static str,
}

/// English comes first: it is what the source is in.
pub static LANGUAGES: [Language; 5] = [
    Language { code: "en", name: "English", locale: "en-US", dates: chrono::Locale::en_US, point: '.', group: ',', least: 4, source: "" },
    Language { code: "de", name: "Deutsch", locale: "de", dates: chrono::Locale::de_DE, point: ',', group: '.', least: 4, source: include_str!("../lang/de.tsv") },
    Language { code: "es", name: "Español", locale: "es-ES", dates: chrono::Locale::es_ES, point: ',', group: '.', least: 5, source: include_str!("../lang/es.tsv") },
    Language { code: "fr", name: "Français", locale: "fr", dates: chrono::Locale::fr_FR, point: ',', group: '\u{202f}', least: 4, source: include_str!("../lang/fr.tsv") },
    Language { code: "pt-BR", name: "Português do Brasil", locale: "pt-BR", dates: chrono::Locale::pt_BR, point: ',', group: '.', least: 4, source: include_str!("../lang/pt-BR.tsv") },
];

/// The languages a native speaker has read through, a code and a tab before who did.
const REVIEWED: &str = include_str!("../lang/reviewed.tsv");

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

fn set_current(language: usize) {
    #[cfg(not(test))]
    CURRENT.store(language, Ordering::Relaxed);
    #[cfg(test)]
    CURRENT.with(|c| c.store(language, Ordering::Relaxed));
}

/// Runs `f` in the language with this code, on this thread alone.
#[cfg(test)]
pub fn in_language<R>(code: &str, f: impl FnOnce() -> R) -> R {
    struct Back(usize);
    impl Drop for Back {
        fn drop(&mut self) {
            set_current(self.0);
        }
    }
    let _back = Back(current());
    set_current(known(code).unwrap_or_else(|| panic!("no language {code}")));
    f()
}

/// The code of the language that needs the most room.
#[cfg(test)]
pub fn longest() -> &'static str {
    // What a file leaves out is as long as it is in English.
    let extra = |i: usize| catalog(i).iter().map(|(en, own)| own.chars().count() as i64 - en.chars().count() as i64).sum::<i64>();
    LANGUAGES[(0..LANGUAGES.len()).max_by_key(|&i| extra(i)).unwrap_or(0)].code
}

fn catalog(language: usize) -> &'static HashMap<String, &'static str> {
    static CATALOGS: [OnceLock<HashMap<String, &'static str>>; LANGUAGES.len()] = [const { OnceLock::new() }; LANGUAGES.len()];
    CATALOGS[language].get_or_init(|| {
        let lines = LANGUAGES[language].source.lines().filter_map(|l| l.split_once('\t'));
        lines.map(|(en, own)| (en.replace("\\n", "\n"), own)).collect()
    })
}

/// The language a code like "de", "pt-BR" or "fr_CA.UTF-8" means, in [`LANGUAGES`]: that very one,
/// or the same language from elsewhere.
fn known(code: &str) -> Option<usize> {
    let code = code.split(['.', '@']).next().unwrap_or_default().trim().replace('_', "-");
    // What the source is in is also what a system without a language gets.
    if code.eq_ignore_ascii_case("C") || code.eq_ignore_ascii_case("POSIX") {
        return Some(0);
    }
    let tongue = |code: &str| code.split('-').next().unwrap_or_default().to_ascii_lowercase();
    let wanted = tongue(&code);
    LANGUAGES
        .iter()
        .position(|l| l.code.eq_ignore_ascii_case(&code))
        .or_else(|| LANGUAGES.iter().position(|l| tongue(l.code) == wanted))
}

/// The first of the system's languages we have, chosen as gettext does: LANGUAGE is a list and
/// goes before the locale, unless that is plain "C".
fn system(var: impl Fn(&str) -> Option<String>) -> usize {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(&set).unwrap_or_default();
    if locale == "C" || locale == "POSIX" {
        return 0;
    }
    let listed = set("LANGUAGE").unwrap_or_default();
    listed.split(':').chain([locale.as_str()]).find_map(known).unwrap_or(0)
}

/// Uses the language with this code, or the system's when it is empty or we don't know it.
pub fn choose(code: &str) {
    set_current(known(code).unwrap_or_else(|| system(|k| std::env::var(k).ok())));
}

/// The language [`choose`] takes for a code, unless it follows the system.
pub fn named(code: &str) -> Option<&'static Language> {
    known(code).map(|i| &LANGUAGES[i])
}

/// The current language as Discord names it, for what Discord translates or searches itself.
pub fn locale() -> &'static str {
    LANGUAGES[current()].locale
}

/// `en` in the current language, or as it is where a translation is missing.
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
    /// Whether a native speaker has read the whole translation; English needs none.
    pub fn reviewed(&self) -> bool {
        self.source.is_empty() || REVIEWED.lines().any(|l| l.split('\t').next() == Some(self.code))
    }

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
        let of = |code: &str| in_language(code, || [912, 4821, 48_210, 1_204_553].map(number));
        assert_eq!(of("en"), ["912", "4,821", "48,210", "1,204,553"]);
        assert_eq!(of("de"), ["912", "4.821", "48.210", "1.204.553"]);
        assert_eq!(of("es"), ["912", "4821", "48.210", "1.204.553"]);
        assert_eq!(of("fr"), ["912", "4\u{202f}821", "48\u{202f}210", "1\u{202f}204\u{202f}553"]);
        assert_eq!(of("pt-BR"), ["912", "4.821", "48.210", "1.204.553"]);
        let of = |code: &str| in_language(code, || [7, 482_100, -1_234_567].map(|n| decimal(n, 2)));
        assert_eq!(of("en"), ["0.07", "4,821.00", "-12,345.67"]);
        assert_eq!(of("de"), ["0,07", "4.821,00", "-12.345,67"]);
        assert_eq!(of("es"), ["0,07", "4821,00", "-12.345,67"]);
        assert_eq!(of("fr"), ["0,07", "4\u{202f}821,00", "-12\u{202f}345,67"]);
        assert_eq!(of("pt-BR"), ["0,07", "4.821,00", "-12.345,67"]);
    }

    #[test]
    fn money_and_dates_are_in_the_order_of_the_language() {
        let day = chrono::DateTime::from_timestamp(1_797_768_000, 0).unwrap();
        for (code, number, month) in [("de", "1.499,00", "Dezember"), ("es", "1499,00", "diciembre"), ("fr", "1\u{202f}499,00", "décembre"), ("pt-BR", "1.499,00", "dezembro")] {
            let (price, date) = in_language(code, || (money(149_900, "eur", None), date(&day, "%B %-d, %Y")));
            let sign_first = code == "pt-BR";
            assert_eq!((price.starts_with('€'), price.ends_with('€')), (sign_first, !sign_first), "{code}: {price}");
            assert!(price.contains(number), "{code}: {price}");
            let at = |part: &str| date.find(part).unwrap_or_else(|| panic!("{code}: no {part} in {date}"));
            assert!(at("20") < at(month) && at(month) < at("2026"), "{code}: {date}");
        }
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

    /// The code of what the system's variables choose.
    fn from_system(pairs: &[(&str, &str)]) -> &'static str {
        LANGUAGES[system(|k| pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_owned()))].code
    }

    #[test]
    fn the_systems_language_is_matched_by_language_and_region() {
        let codes = [
            ("es_MX.UTF-8", "es"),
            ("de_AT.UTF-8", "de"),
            ("de_DE@euro", "de"),
            ("fr_CA", "fr"),
            ("pt_BR.UTF-8", "pt-BR"),
            ("pt_PT.UTF-8", "pt-BR"),
            ("pt", "pt-BR"),
            ("en_GB.UTF-8", "en"),
            ("C", "en"),
            ("C.UTF-8", "en"),
            ("POSIX", "en"),
            ("tlh_AQ.UTF-8", "en"),
            ("", "en"),
        ];
        for (lang, code) in codes {
            assert_eq!(from_system(&[("LANG", lang)]), code, "{lang}");
        }
        assert_eq!(from_system(&[]), "en");
    }

    #[test]
    fn the_first_known_system_language_wins() {
        assert_eq!(from_system(&[("LANGUAGE", "xx:pt_PT:es"), ("LANG", "en_US.UTF-8")]), "pt-BR");
        assert_eq!(from_system(&[("LANGUAGE", "en:de"), ("LANG", "de_DE.UTF-8")]), "en");
        assert_eq!(from_system(&[("LANGUAGE", "xx:yy"), ("LANG", "fr_FR.UTF-8")]), "fr", "none of the list is known");
        assert_eq!(from_system(&[("LC_ALL", ""), ("LC_MESSAGES", "fr_FR.UTF-8"), ("LANG", "de_DE.UTF-8")]), "fr");
        assert_eq!(from_system(&[("LC_ALL", "de_DE.UTF-8"), ("LC_MESSAGES", "fr_FR.UTF-8")]), "de");
        assert_eq!(from_system(&[("LANGUAGE", "de"), ("LC_ALL", "C"), ("LANG", "es_ES.UTF-8")]), "en", "C asks for no translation");
        assert_eq!(from_system(&[("LANGUAGE", "de"), ("LANG", "C.UTF-8")]), "de");
    }

    #[test]
    fn a_configured_language_wins_and_an_unknown_one_follows_the_system() {
        let of = |code: &str| named(code).map(|l| l.code);
        for (code, language) in [("de", "de"), ("DE", "de"), ("de_AT", "de"), ("pt-BR", "pt-BR"), ("pt_br", "pt-BR"), ("pt", "pt-BR"), ("en", "en")] {
            assert_eq!(of(code), Some(language), "{code}");
        }
        for code in ["", "deutsch", "d", "tlh", "-", "_BR"] {
            assert_eq!(of(code), None, "{code:?}");
        }
        in_language("de", || {
            choose("fr");
            assert_eq!(locale(), "fr");
            choose("frr");
            let followed = locale();
            choose("");
            assert_eq!(locale(), followed, "misspelt is as good as empty");
        });
    }

    #[test]
    fn what_a_language_lacks_stays_english() {
        for l in &LANGUAGES {
            in_language(l.code, || {
                assert_eq!(tr("no catalog has this"), "no catalog has this");
                assert_eq!(tf!("no catalog has {this}", this = 3), "no catalog has 3");
                assert_eq!(tr("Save") == "Save", l.code == "en", "{}", l.code);
            });
        }
    }

    /// From https://docs.discord.food/reference#locales, as of 2026-12-20.
    #[test]
    fn discord_knows_every_locale_it_is_asked_for() {
        const DISCORDS: &[&str] = &[
            "ar", "bg", "cs", "da", "de", "el", "en-GB", "en-US", "es-ES", "es-419", "fi", "fr", "hi", "hr", "hu", "id", "it", "ja", "ko", "lt", "nl", "no", "pl", "pt-BR", "ro", "ru", "sv-SE", "th", "tr", "uk",
            "vi", "zh-CN", "zh-TW",
        ];
        for l in &LANGUAGES {
            assert!(DISCORDS.contains(&l.locale), "{}", l.locale);
        }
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
        // What only tests say isn't shown.
        fn shown(file: &str, out: &mut String) {
            let mut rest = file;
            while let Some((code, tested)) = rest.split_once("\n#[cfg(test)]\n") {
                out.push_str(code);
                let module = tested.lines().next().is_some_and(|l| l.contains("mod ") && l.ends_with('{'));
                rest = if module { tested.split_once("\n}\n").map_or("", |t| t.1) } else { tested };
            }
            out.push_str(rest);
        }
        fn read(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    read(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") && path.file_name().is_some_and(|n| n != "tests.rs") {
                    shown(&std::fs::read_to_string(path).unwrap(), out);
                }
            }
        }
        let mut source = String::new();
        read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut source);
        let mut keys = std::collections::HashSet::new();
        for l in LANGUAGES.iter().filter(|l| !l.source.is_empty()) {
            for line in l.source.lines() {
                let (en, own) = line.split_once('\t').unwrap_or_else(|| panic!("{}: no tab in {line:?}", l.code));
                assert_eq!(names(en), names(own), "{}: {en}", l.code);
                assert!(!own.trim().is_empty(), "{}: {en}", l.code);
                // Every catalog has much the same ones, and looking through the source is slow.
                if keys.insert(en) {
                    let quoted = format!("\"{}\"", en.replace('"', "\\\""));
                    assert!(source.contains(&quoted), "{}: not in the source: {en}", l.code);
                }
            }
        }
    }
}
