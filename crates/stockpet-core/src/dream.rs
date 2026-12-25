//! 장이 마감된 뒤 어떤 꿈을 꾸는지 정한다 (설계서 2.4).
//!
//! [`resolve`]는 종가와 평단가로 꿈을 판정하고, [`DreamKeeper`]는 한 번 정한 꿈을
//! 다음 장이 시작될 때까지 유지한다.

use crate::quote::{change_percent, DailyClose};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dream {
    Nightmare,
    Plain,
    Happy,
}

impl Dream {
    pub const ALL: [Dream; 3] = [Dream::Happy, Dream::Plain, Dream::Nightmare];

    pub fn label(self) -> &'static str {
        match self {
            Dream::Happy => "행복한 꿈",
            Dream::Plain => "꿈 없는 잠",
            Dream::Nightmare => "악몽",
        }
    }
}

/// 설정의 `dream.basis`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DreamBasis {
    /// 종목의 기준을 따른다. 평단가면 평단가 대비, 시작가면 직전 장 등락률이다.
    #[serde(alias = "lastSession")] // 예전 설정값
    Auto,
    /// 시작가를 쓰는 종목도 평단가와 비교한다.
    Average,
}

/// 실제로 비교에 쓴 기준. 말풍선에 표시한다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DreamSource {
    LastSession,
    Average,
}

impl DreamSource {
    pub fn label(self) -> &'static str {
        match self {
            DreamSource::LastSession => "직전 장",
            DreamSource::Average => "평단가 대비",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub dream: Dream,
    pub change: Decimal,
    pub source: DreamSource,
}

/// 꿈을 판정한다. `closes`는 끝난 거래일의 종가이며 최신순이다.
///
/// 평단가 기준인데 평단가가 없으면 직전 장 등락률로 대신하고, 그것도 없으면 `None`이다.
/// 날짜를 보지 않으므로 주말과 휴장일에도 마지막 거래일이 기준이 된다.
pub fn resolve(
    basis: DreamBasis,
    basis_is_average: bool,
    closes: &[DailyClose],
    average: Option<Decimal>,
    threshold: Decimal,
) -> Option<Decision> {
    let last = closes.first()?.close;
    let use_average = basis_is_average || basis == DreamBasis::Average;
    let by_average = average
        .filter(|_| use_average)
        .and_then(|avg| change_percent(last, avg))
        .map(|change| (change, DreamSource::Average));
    let by_session = || {
        let change = change_percent(last, closes.get(1)?.close)?;
        Some((change, DreamSource::LastSession))
    };
    let (change, source) = by_average.or_else(by_session)?;
    let dream = if change >= threshold {
        Dream::Happy
    } else if change <= -threshold {
        Dream::Nightmare
    } else {
        Dream::Plain
    };
    Some(Decision {
        dream,
        change,
        source,
    })
}

/// 마감 중에 정한 꿈을 보관한다.
#[derive(Default)]
pub struct DreamKeeper(Option<Decision>);

impl DreamKeeper {
    pub fn get(&self) -> Option<Decision> {
        self.0
    }

    /// 아직 정하지 못했을 때만 값을 받는다. 이미 정한 꿈은 바뀌지 않는다.
    pub fn decide(&mut self, decision: Option<Decision>) {
        self.0 = self.0.or(decision);
    }

    /// 장이 시작되거나 종목·꿈 기준·평단가가 바뀌면 부른다.
    pub fn reset(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    const HALF: Decimal = Decimal::from_parts(5, 0, 0, false, 1);

    fn closes(values: &[i64]) -> Vec<DailyClose> {
        values
            .iter()
            .map(|v| DailyClose {
                trading_date: NaiveDate::default(),
                close: Decimal::from(*v),
            })
            .collect()
    }

    fn last_session(last: i64) -> Dream {
        resolve(
            DreamBasis::Auto,
            false,
            &closes(&[last, 10_000]),
            None,
            HALF,
        )
        .unwrap()
        .dream
    }

    #[test]
    fn boundaries() {
        assert_eq!(last_session(9_950), Dream::Nightmare);
        assert_eq!(last_session(9_951), Dream::Plain);
        assert_eq!(last_session(10_049), Dream::Plain);
        assert_eq!(last_session(10_050), Dream::Happy);
    }

    #[test]
    fn basis_selection_and_fallback() {
        let c = closes(&[110, 100]);
        let avg = Some(Decimal::from(200));
        let source = |basis, is_avg, avg| resolve(basis, is_avg, &c, avg, HALF).unwrap().source;
        assert_eq!(
            source(DreamBasis::Auto, false, avg),
            DreamSource::LastSession
        );
        assert_eq!(source(DreamBasis::Auto, true, avg), DreamSource::Average);
        assert_eq!(
            source(DreamBasis::Average, false, avg),
            DreamSource::Average
        );
        assert_eq!(
            source(DreamBasis::Average, true, None),
            DreamSource::LastSession
        );
        assert!(resolve(DreamBasis::Auto, false, &closes(&[110]), avg, HALF).is_none());
    }

    /// 평단가 기준이면 직전 장에 올랐어도 평단가 대비 손실에 따라 꿈을 고른다.
    #[test]
    fn average_basis_follows_average_change() {
        let c = closes(&[1_010, 1_000]);
        let dream = |avg: i64| resolve(DreamBasis::Auto, true, &c, Some(avg.into()), HALF).unwrap();
        assert_eq!(dream(1_443).dream, Dream::Nightmare); // -30%
        assert_eq!(dream(1_010).dream, Dream::Plain);
        assert_eq!(dream(900).dream, Dream::Happy);
    }

    #[test]
    fn keeper_holds_first_decision_until_reset() {
        let decide = |last| resolve(DreamBasis::Auto, false, &closes(&[last, 100]), None, HALF);
        let mut keeper = DreamKeeper::default();
        keeper.decide(None);
        assert!(keeper.get().is_none());
        keeper.decide(decide(110));
        keeper.decide(decide(90));
        assert_eq!(keeper.get().unwrap().dream, Dream::Happy);
        keeper.reset();
        keeper.decide(decide(90));
        assert_eq!(keeper.get().unwrap().dream, Dream::Nightmare);
    }
}
