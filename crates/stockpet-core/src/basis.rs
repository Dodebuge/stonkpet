//! 등락률의 기준가를 고른다 (설계서 3장).
//!
//! 평단가를 "아직 모름"과 "보유하지 않음"을 구분한다. 조회 실패를 미보유로 다루면
//! 기준가가 잘못 바뀌기 때문이다.

use rust_decimal::Decimal;

/// 마지막으로 성공한 평단가 조회의 결과.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Average {
    /// 아직 한 번도 조회하지 못했다.
    #[default]
    Unknown,
    /// 조회했지만 이 종목이 없다.
    NotHeld,
    Held {
        price: Decimal,
        currency: String,
    },
}

/// 실제로 쓰는 기준가의 종류.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Start,
    Average,
    /// 평단가를 골랐지만 보유하지 않아 시작가를 쓴다.
    NotHeld,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Basis<'a> {
    pub price: Decimal,
    pub currency: &'a str,
    pub kind: Kind,
}

/// 기준가를 고른다. 평단가를 골랐는데 아직 모르면 `None`이다.
pub fn choose<'a>(
    use_average: bool,
    start: (Decimal, &'a str),
    average: &'a Average,
) -> Option<Basis<'a>> {
    let from_start = |kind| Basis {
        price: start.0,
        currency: start.1,
        kind,
    };
    match average {
        _ if !use_average => Some(from_start(Kind::Start)),
        Average::Unknown => None,
        Average::NotHeld => Some(from_start(Kind::NotHeld)),
        Average::Held { price, currency } => Some(Basis {
            price: *price,
            currency,
            kind: Kind::Average,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_basis() {
        let start = (Decimal::from(100), "KRW");
        let held = Average::Held {
            price: Decimal::from(80),
            currency: "USD".into(),
        };
        let pick = |use_average, average| {
            choose(use_average, start, average).map(|b| (b.price, b.currency.to_string(), b.kind))
        };
        let start_as = |kind| Some((start.0, "KRW".to_string(), kind));
        assert_eq!(pick(false, &held), start_as(Kind::Start));
        assert_eq!(pick(false, &Average::Unknown), start_as(Kind::Start));
        assert_eq!(pick(true, &Average::NotHeld), start_as(Kind::NotHeld));
        assert_eq!(
            pick(true, &Average::Unknown),
            None,
            "모르면 시작가로 바꾸지 않는다"
        );
        // 통화를 그대로 넘겨, 현재가와 다르면 등락률 계산에서 걸러지게 한다.
        let average = Some((Decimal::from(80), "USD".to_string(), Kind::Average));
        assert_eq!(pick(true, &held), average);
    }
}
