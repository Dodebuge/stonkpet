//! 시세 타입과 기준가 대비 등락률 (설계서 2.1, 3장, 6장).
//!
//! 등락률은 당일이 아니라 기준가를 정한 시점부터의 누적값이다. 통화가 다르면
//! 환산하지 않고 오류로 돌려준다.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Market {
    Kr,
    Us,
}

impl Market {
    /// 종목의 거래 통화.
    pub fn currency(self) -> &'static str {
        match self {
            Market::Kr => "KRW",
            Market::Us => "USD",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Symbol {
    pub market: Market,
    pub code: String,
}

#[derive(Clone, Debug)]
pub struct Quote {
    pub symbol: Symbol,
    pub price: Decimal,
    pub currency: String,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct AverageCost {
    pub symbol: Symbol,
    pub average_price: Decimal,
    pub currency: String,
}

/// 끝난 거래일 하나의 종가.
#[derive(Clone, Debug)]
pub struct DailyClose {
    pub trading_date: NaiveDate,
    pub close: Decimal,
}

/// (현재가 - 기준가) / 기준가 × 100. 반올림하지 않는다. 기준가가 0 이하이거나 넘치면 `None`.
pub fn change_percent(price: Decimal, basis: Decimal) -> Option<Decimal> {
    if basis <= Decimal::ZERO {
        return None;
    }
    price
        .checked_sub(basis)?
        .checked_div(basis)?
        .checked_mul(Decimal::ONE_HUNDRED)
}

/// 시세를 기준가와 비교한다. 화면에 그대로 보여 줄 수 있는 오류 문구를 돌려준다.
pub fn quote_change(
    quote: &Quote,
    basis: Decimal,
    currency: &str,
) -> Result<Decimal, &'static str> {
    if quote.currency != currency {
        return Err("현재가와 기준가의 통화가 다릅니다");
    }
    change_percent(quote.price, basis).ok_or("등락률을 계산할 수 없습니다")
}

/// 액면분할이나 병합을 의심할 만큼 가격이 달라졌는지 (45% 이상, 설계서 3.3).
pub fn looks_split(before: Decimal, now: Decimal) -> bool {
    change_percent(now, before).is_some_and(|c| c.abs() >= Decimal::from(45))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_is_suspected_from_45_percent() {
        for (now, expected) in [
            (50, true),
            (55, true),
            (56, false),
            (144, false),
            (145, true),
        ] {
            assert_eq!(looks_split(Decimal::ONE_HUNDRED, now.into()), expected);
        }
        assert!(!looks_split(Decimal::ZERO, Decimal::ONE));
    }

    #[test]
    fn change_and_currency() {
        let quote = Quote {
            symbol: Symbol {
                market: Market::Kr,
                code: "005930".into(),
            },
            price: Decimal::from(77_000),
            currency: "KRW".into(),
            at: DateTime::UNIX_EPOCH,
        };
        let basis = Decimal::from(70_000);
        assert_eq!(quote_change(&quote, basis, "KRW"), Ok(Decimal::from(10)));
        assert!(quote_change(&quote, basis, "USD").is_err());
        assert!(quote_change(&quote, Decimal::ZERO, "KRW").is_err());
    }
}
