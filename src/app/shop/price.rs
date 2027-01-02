//! Prices as Discord lists them, in words of the interface's language.

use super::*;

/// What Discord calls its own currency.
const ORBS: &str = "discord_orb";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Price {
    /// In the currency's smallest unit.
    amount: u64,
    currency: String,
    /// How many of the digits are after the separator.
    exponent: u32,
}

/// The prices of one kind of purchase, in the country they were asked for. One that lacks a part
/// is left out rather than guessed.
pub(super) fn of(v: &Value) -> Vec<Price> {
    let list = v["country_prices"]["prices"].as_array().into_iter().flatten();
    list.filter_map(|x| {
        Some(Price {
            amount: x["amount"].as_u64()?,
            currency: x["currency"].as_str()?.to_lowercase(),
            exponent: u32::try_from(x["exponent"].as_u64()?).ok().filter(|e| *e <= 6)?,
        })
    })
    .collect()
}

/// Several prices are ways to pay for the same thing.
pub(super) fn words(prices: &[Price]) -> Option<String> {
    (!prices.is_empty()).then(|| prices.iter().map(Price::words).collect::<Vec<_>>().join(tr(" or ")))
}

fn sign(currency: &str) -> Option<&'static str> {
    Some(match currency {
        "usd" => "$",
        "eur" => "€",
        "gbp" => "£",
        "jpy" => "¥",
        "brl" => "R$",
        "inr" => "₹",
        "krw" => "₩",
        "try" => "₺",
        "uah" => "₴",
        "vnd" => "₫",
        _ => return None,
    })
}

impl Price {
    fn words(&self) -> String {
        if self.currency == ORBS {
            return tf!("{count} Orbs", count = digits(self.amount, 0));
        }
        let number = digits(self.amount, self.exponent);
        match sign(&self.currency) {
            Some(sign) => tf!("{sign}{number}", sign = sign, number = number),
            None => tf!("{code} {number}", code = self.currency.to_uppercase(), number = number),
        }
    }
}

fn digits(amount: u64, exponent: u32) -> String {
    // A sample number of the language shows its separators.
    let mut marks = tr("1,234.5").chars().filter(|c| !c.is_ascii_digit());
    let (group, point) = (marks.next().unwrap_or(','), marks.next().unwrap_or('.'));
    let unit = 10u64.pow(exponent);
    let whole = (amount / unit).to_string();
    let mut out = String::new();
    for (i, d) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(group);
        }
        out.push(d);
    }
    if exponent > 0 {
        out.push(point);
        out.push_str(&format!("{:0width$}", amount % unit, width = exponent as usize));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_read_naturally_and_incomplete_ones_are_left_out() {
        let of = |prices: Value| words(&of(&json!({"country_prices": {"country_code": "US", "prices": prices}})));
        assert_eq!(of(json!([{"currency": "usd", "amount": 499, "exponent": 2}])).as_deref(), Some("$4.99"));
        assert_eq!(of(json!([{"currency": "jpy", "amount": 1_200_000, "exponent": 0}])).as_deref(), Some("¥1,200,000"));
        assert_eq!(of(json!([{"currency": "pln", "amount": 1205, "exponent": 2}])).as_deref(), Some("PLN 12.05"));
        let both = json!([{"currency": "eur", "amount": 1000, "exponent": 2}, {"currency": "discord_orb", "amount": 3000, "exponent": 0}]);
        assert_eq!(of(both).as_deref(), Some("€10.00 or 3,000 Orbs"));
        assert_eq!(of(json!([{"currency": "usd", "amount": 499}])), None);
        assert_eq!(words(&super::of(&Value::Null)), None);
    }
}
