//! 화면에 보낼 문자열을 만든다. 반올림은 여기서만 한다 (설계서 0장 규칙 6, 2.3).

use rust_decimal::{Decimal, RoundingStrategy};

fn round(value: Decimal, places: u32) -> Decimal {
    value.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero)
}

/// `+5.1%`, `-0.3%`, `0.0%`
pub fn percent(value: Decimal) -> String {
    let r = round(value, 1);
    if r.is_zero() {
        "0.0%".into()
    } else {
        format!("{r:+.1}%")
    }
}

/// `70,000 KRW`, `243.26 USD`
pub fn price(value: Decimal, currency: &str) -> String {
    let places = if currency == "KRW" { 0 } else { 2 };
    let text = format!("{:.*}", places as usize, round(value, places));
    let (int, frac) = text.split_at(text.find('.').unwrap_or(text.len()));
    let mut out = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{out}{frac} {currency}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings() {
        assert_eq!(percent(Decimal::new(51, 1)), "+5.1%");
        assert_eq!(percent(Decimal::new(-35, 2)), "-0.4%");
        assert_eq!(percent(Decimal::new(-4, 2)), "0.0%");
        assert_eq!(percent(Decimal::from(12)), "+12.0%");
        assert_eq!(price(Decimal::from(70_000), "KRW"), "70,000 KRW");
        assert_eq!(price(Decimal::from(700), "KRW"), "700 KRW");
        assert_eq!(price(Decimal::new(12_345_675, 3), "USD"), "12,345.68 USD");
    }
}
