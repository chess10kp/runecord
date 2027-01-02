//! Prices as Discord lists them.

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Price {
    /// In the currency's smallest unit.
    amount: i64,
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
            amount: x["amount"].as_i64()?,
            currency: x["currency"].as_str()?.to_owned(),
            exponent: u32::try_from(x["exponent"].as_u64()?).ok().filter(|e| *e <= 6)?,
        })
    })
    .collect()
}

/// Several prices are ways to pay for the same thing.
pub(super) fn words(prices: &[Price]) -> Option<String> {
    (!prices.is_empty()).then(|| prices.iter().map(|p| i18n::money(p.amount, &p.currency, Some(p.exponent))).collect::<Vec<_>>().join(tr(" or ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_read_naturally_and_incomplete_ones_are_left_out() {
        let of = |prices: Value| words(&of(&json!({"country_prices": {"country_code": "US", "prices": prices}})));
        assert_eq!(of(json!([{"currency": "usd", "amount": 499, "exponent": 2}])).as_deref(), Some("$4.99"));
        assert_eq!(of(json!([{"currency": "jpy", "amount": 1_200_000, "exponent": 0}])).as_deref(), Some("¥1,200,000"));
        assert_eq!(of(json!([{"currency": "pln", "amount": 1205, "exponent": 2}])).as_deref(), Some("12.05 PLN"));
        let both = json!([{"currency": "eur", "amount": 1000, "exponent": 2}, {"currency": "discord_orb", "amount": 3000, "exponent": 0}]);
        assert_eq!(of(both).as_deref(), Some("€10.00 or 3,000 Orbs"));
        assert_eq!(of(json!([{"currency": "usd", "amount": 499}])), None);
        assert_eq!(words(&super::of(&Value::Null)), None);
    }
}
