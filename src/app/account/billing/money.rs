//! Amounts and plan intervals in the interface's language.

use super::*;

/// How many decimals a currency has. Discord counts amounts in its smallest unit, and says how
/// many decimals that is for some of them only.
fn places(currency: &str) -> u32 {
    match currency {
        "bif" | "clp" | "djf" | "gnf" | "isk" | "jpy" | "kmf" | "krw" | "pyg" | "rwf" | "ugx" | "vnd" | "vuv" | "xaf" | "xof" | "xpf" => 0,
        "bhd" | "iqd" | "jod" | "kwd" | "lyd" | "omr" | "tnd" => 3,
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

/// `exponent` is how many decimals Discord says the amount has.
pub(super) fn money(amount: i64, currency: &str, exponent: Option<u32>) -> String {
    let currency = currency.to_ascii_lowercase();
    if currency == "discord_orb" {
        return tf!("{n} Orbs", n = i18n::decimal(amount, 0));
    }
    let n = i18n::decimal(amount, exponent.unwrap_or_else(|| places(&currency)));
    match symbol(&currency) {
        Some(symbol) => tf!("{symbol}{n}", symbol = symbol, n = n),
        None => tf!("{n} {code}", n = n, code = currency.to_uppercase()),
    }
}

/// How often a plan is paid, from Discord's interval and how many of them pass between payments.
pub(super) fn every(interval: u64, count: u64) -> Option<String> {
    Some(match (interval, count) {
        (1, 1) => tr("every month").to_owned(),
        (1, n) => tf!("every {n} months", n = n),
        (2, 1) => tr("every year").to_owned(),
        (2, n) => tf!("every {n} years", n = n),
        (3, 1) => tr("every day").to_owned(),
        (3, n) => tf!("every {n} days", n = n),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_have_as_many_decimals_as_their_currency() {
        assert_eq!(money(999, "usd", None), "$9.99");
        assert_eq!(money(5, "eur", None), "€0.05");
        assert_eq!(money(1_100_000, "vnd", None), "1,100,000 VND");
        assert_eq!(money(1200, "jpy", None), "¥1,200");
        assert_eq!(money(1234, "kwd", None), "1.234 KWD");
        assert_eq!(money(1200, "isk", None), "1,200 ISK");
        assert_eq!(money(120_000, "mga", None), "1,200.00 MGA");
        assert_eq!(money(1999, "xyz", Some(1)), "199.9 XYZ");
        assert_eq!(money(700, "discord_orb", None), "700 Orbs");
    }
}
