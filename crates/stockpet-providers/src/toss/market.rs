//! 토스 장 운영 시간과 일봉 종가 (설계서 2.4, 9.1).
//!
//! 달력은 직전·당일·다음 영업일을 함께 주므로 30분마다 한 번만 조회한다. 조회에 실패하면
//! 마지막으로 받은 달력을 계속 쓴다.
//!
//! 국내 달력의 정규장은 `integrated.regularMarket`이다(공식 명세 확인). 국내 일봉 종가가
//! KRX 정규장 기준인지 NXT를 포함하는지는 명세에 없어 **미확인**이다. 여기서는 장이
//! 끝나고 1분 뒤의 당일 봉을 끝난 거래일로 본다.

use super::client::{Endpoint, TossClient};
use crate::ProviderError;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;
use stockpet_core::quote::{DailyClose, Market, Symbol};
use tokio::sync::Mutex;
use tokio::time::Instant;

const REFRESH: Duration = Duration::from_secs(30 * 60);
/// 달력 조회에 실패한 뒤 다시 시도할 때까지의 간격.
const RETRY: Duration = Duration::from_secs(30);
/// 정규장이 끝난 뒤 종가가 일봉에 반영되기를 기다리는 시간.
const SETTLE: TimeDelta = TimeDelta::seconds(60);

/// 어떤 세션을 "장중"으로 볼지 (`ui.openSessions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sessions {
    Regular,
    All,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
}

/// 한 시장의 하루 세션. 휴장이면 모두 `None`이다.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hours {
    day_market: Option<Session>,
    pre_market: Option<Session>,
    regular_market: Option<Session>,
    after_market: Option<Session>,
}

/// 국내는 `integrated` 안에, 미국은 바로 아래에 세션이 있다.
#[derive(Clone, Debug, Deserialize)]
struct Day {
    date: NaiveDate,
    #[serde(default)]
    integrated: Option<Hours>,
    #[serde(flatten)]
    direct: Hours,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Days {
    previous_business_day: Day,
    today: Day,
    next_business_day: Day,
}

#[derive(Deserialize)]
struct Candles {
    candles: Vec<Candle>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candle {
    /// 일봉은 해당 거래일의 현지 자정이다. 날짜 부분만 쓰므로 시간대를 바꾸지 않는다.
    timestamp: DateTime<chrono::FixedOffset>,
    close_price: Decimal,
}

impl Day {
    fn sessions(&self, which: Sessions) -> Vec<Session> {
        let hours = self.integrated.as_ref().unwrap_or(&self.direct);
        let all = [
            hours.day_market,
            hours.pre_market,
            hours.regular_market,
            hours.after_market,
        ];
        match which {
            Sessions::Regular => hours.regular_market.into_iter().collect(),
            Sessions::All => all.into_iter().flatten().collect(),
        }
    }
}

impl Days {
    fn iter(&self) -> impl Iterator<Item = &Day> {
        [
            &self.previous_business_day,
            &self.today,
            &self.next_business_day,
        ]
        .into_iter()
    }

    fn is_open(&self, which: Sessions, now: DateTime<Utc>) -> bool {
        self.iter()
            .flat_map(|day| day.sessions(which))
            .any(|s| s.start_time <= now && now < s.end_time)
    }

    /// `date`의 거래가 끝난 시각. 달력에 없는 날은 `None`.
    fn close_time(&self, which: Sessions, date: NaiveDate) -> Option<DateTime<Utc>> {
        let day = self.iter().find(|day| day.date == date)?;
        day.sessions(which).iter().map(|s| s.end_time).max()
    }

    /// 끝난 거래일만 남긴다. 방금 끝나 종가가 확정되지 않았으면 `NotReady`.
    fn finished(
        &self,
        which: Sessions,
        closes: Vec<DailyClose>,
        now: DateTime<Utc>,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        let settling = self
            .iter()
            .filter_map(|day| self.close_time(which, day.date))
            .any(|end| end <= now && now < end + SETTLE);
        if settling {
            return Err(ProviderError::NotReady);
        }
        Ok(closes
            .into_iter()
            .filter(|c| {
                // 달력보다 오래된 날은 이미 끝났다.
                self.close_time(which, c.trading_date)
                    .map_or(c.trading_date < self.today.date, |end| end <= now)
            })
            .collect())
    }
}

struct Cached {
    days: Days,
    refresh_at: Instant,
}

pub(super) struct Calendar {
    sessions: Sessions,
    cache: Mutex<HashMap<Market, Cached>>,
}

impl Calendar {
    pub(super) fn new(sessions: Sessions) -> Self {
        Self {
            sessions,
            cache: Mutex::default(),
        }
    }

    async fn days(&self, client: &TossClient, market: Market) -> Result<Days, ProviderError> {
        let mut cache = self.cache.lock().await;
        if let Some(cached) = cache.get(&market) {
            if Instant::now() < cached.refresh_at {
                return Ok(cached.days.clone());
            }
        }
        let (days, wait) = match client.get::<Days>(Endpoint::Calendar(market), &[]).await {
            Ok(days) => (days, REFRESH),
            Err(e) => match cache.get(&market) {
                Some(old) => (old.days.clone(), RETRY),
                None => return Err(e),
            },
        };
        let cached = Cached {
            days: days.clone(),
            refresh_at: Instant::now() + wait,
        };
        cache.insert(market, cached);
        Ok(days)
    }

    pub(super) async fn is_open(
        &self,
        client: &TossClient,
        market: Market,
        now: DateTime<Utc>,
    ) -> Result<bool, ProviderError> {
        let days = self.days(client, market).await?;
        Ok(days.is_open(self.sessions, now))
    }

    pub(super) async fn recent_closes(
        &self,
        client: &TossClient,
        symbol: &Symbol,
        count: usize,
        now: DateTime<Utc>,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        let days = self.days(client, symbol.market).await?;
        // 진행 중인 거래일을 뺄 수 있도록 여유 있게 받는다.
        let wanted = (count + 2).min(200).to_string();
        let query = [
            ("symbol", symbol.code.as_str()),
            ("interval", "1d"),
            ("count", &wanted),
        ];
        let page: Candles = client.get(Endpoint::Candles, &query).await?;
        let closes = page
            .candles
            .into_iter()
            .map(|c| DailyClose {
                trading_date: c.timestamp.date_naive(),
                close: c.close_price,
            })
            .collect();
        let mut closes = days.finished(self.sessions, closes, now)?;
        closes.truncate(count);
        Ok(closes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kr() -> Days {
        let day = |date: &str| {
            serde_json::json!({ "date": date, "integrated": {
                "preMarket": { "startTime": format!("{date}T08:00:00+09:00"), "endTime": format!("{date}T09:00:00+09:00") },
                "regularMarket": { "startTime": format!("{date}T09:00:00+09:00"), "endTime": format!("{date}T15:30:00+09:00") },
                "afterMarket": { "startTime": format!("{date}T15:30:00+09:00"), "endTime": format!("{date}T20:00:00+09:00") }
            }})
        };
        serde_json::from_value(serde_json::json!({
            "previousBusinessDay": day("2026-03-24"),
            "today": day("2026-03-25"),
            "nextBusinessDay": day("2026-03-26"),
        }))
        .unwrap()
    }

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn closes(dates: &[&str]) -> Vec<DailyClose> {
        dates
            .iter()
            .map(|d| DailyClose {
                trading_date: d.parse().unwrap(),
                close: Decimal::ONE,
            })
            .collect()
    }

    #[test]
    fn regular_and_all_sessions() {
        let days = kr();
        for (time, regular, all) in [
            ("2026-03-25T07:59:59+09:00", false, false),
            ("2026-03-25T08:30:00+09:00", false, true),
            ("2026-03-25T09:00:00+09:00", true, true),
            ("2026-03-25T15:30:00+09:00", false, true),
            ("2026-03-25T20:00:00+09:00", false, false),
        ] {
            assert_eq!(days.is_open(Sessions::Regular, at(time)), regular, "{time}");
            assert_eq!(days.is_open(Sessions::All, at(time)), all, "{time}");
        }
    }

    #[test]
    fn unfinished_day_is_excluded() {
        let days = kr();
        let candles = || closes(&["2026-03-25", "2026-03-24", "2026-03-23"]);
        let newest = |time: &str| {
            let kept = days.finished(Sessions::Regular, candles(), at(time));
            kept.map(|c| c[0].trading_date.to_string())
        };
        // 장 시작 전에는 프리마켓 때문에 당일 봉이 있어도 뺀다.
        assert_eq!(newest("2026-03-25T08:30:00+09:00").unwrap(), "2026-03-24");
        assert_eq!(newest("2026-03-25T16:00:00+09:00").unwrap(), "2026-03-25");
        assert!(matches!(
            newest("2026-03-25T15:30:30+09:00"),
            Err(ProviderError::NotReady)
        ));
    }

    /// 휴장일은 세션이 모두 null이다. 마지막 거래일 기준으로 계속 잔다.
    #[test]
    fn us_holiday() {
        let session = serde_json::json!({ "startTime": "2026-03-24T22:30:00+09:00", "endTime": "2026-03-25T05:00:00+09:00" });
        let days: Days = serde_json::from_value(serde_json::json!({
            "previousBusinessDay": { "date": "2026-03-24", "dayMarket": null, "preMarket": null, "regularMarket": session, "afterMarket": null },
            "today": { "date": "2026-03-25", "dayMarket": null, "preMarket": null, "regularMarket": null, "afterMarket": null },
            "nextBusinessDay": { "date": "2026-03-26", "dayMarket": null, "preMarket": null, "regularMarket": null, "afterMarket": null },
        }))
        .unwrap();
        assert!(days.is_open(Sessions::Regular, at("2026-03-25T01:00:00+09:00")));
        let now = at("2026-03-25T23:00:00+09:00");
        assert!(!days.is_open(Sessions::All, now));
        let kept = days
            .finished(
                Sessions::Regular,
                closes(&["2026-03-24", "2026-03-23"]),
                now,
            )
            .unwrap();
        assert_eq!(kept.len(), 2);
    }
}
