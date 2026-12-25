//! KB용 장 운영 시간 (설계서 9.2).
//!
//! KB의 장운영상태 조회는 휴장일을 어떻게 알리는지 명세에 없어 쓰지 않는다. 토스증권이
//! 연결돼 있으면 토스 달력을 쓰고, 아니면 평일 정규장(국내 09:00~15:30, 미국 현지
//! 09:30~16:00) 시간으로 본다. 이때는 공휴일, 조기 폐장, 시간외 거래를 구분하지 못한다.

use crate::toss::Sessions;
use crate::{MarketCalendar, ProviderError};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Utc, Weekday};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use stockpet_core::quote::{DailyClose, Market};
use tokio::time::Instant;

/// 토스 달력 조회에 실패한 뒤 다시 시도할 때까지의 간격.
const RETRY: Duration = Duration::from_secs(60);
/// 장이 끝난 뒤 마지막 가격이 현재가와 일봉에 반영되기를 기다리는 시간.
/// KB의 미국 시세는 최대 15분 늦다.
pub(super) fn settle(market: Market) -> Duration {
    match market {
        Market::Kr => Duration::from_secs(60),
        Market::Us => Duration::from_secs(20 * 60),
    }
}

pub(super) struct Hours {
    calendar: Option<Arc<dyn MarketCalendar>>,
    /// 달력이 없으면 항상 정규장이다.
    pub(super) sessions: Sessions,
    retry_at: Mutex<Option<Instant>>,
}

fn time(hour: u32, minute: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(hour, minute, 0).unwrap_or_default()
}

/// 거래소의 현지 시각.
pub(super) fn local(market: Market, now: DateTime<Utc>) -> NaiveDateTime {
    let utc = now.naive_utc();
    let hours = match market {
        Market::Kr => 9,
        Market::Us if summer_time(utc) => -4,
        Market::Us => -5,
    };
    utc + TimeDelta::hours(hours)
}

/// 미국 서머타임: 3월 둘째 일요일 02:00부터 11월 첫째 일요일 02:00까지(현지 시각).
fn summer_time(utc: NaiveDateTime) -> bool {
    let sunday = |month, nth, hour| {
        NaiveDate::from_weekday_of_month_opt(utc.year(), month, Weekday::Sun, nth)
            .map(|day| day.and_time(time(hour, 0)))
    };
    match (sunday(3, 2, 7), sunday(11, 1, 6)) {
        (Some(start), Some(end)) => (start..end).contains(&utc),
        _ => false,
    }
}

/// 정규장이 열리고 닫히는 현지 시각.
fn regular(market: Market) -> (NaiveTime, NaiveTime) {
    match market {
        Market::Kr => (time(9, 0), time(15, 30)),
        Market::Us => (time(9, 30), time(16, 0)),
    }
}

impl Hours {
    pub(super) fn new(calendar: Option<Arc<dyn MarketCalendar>>, sessions: Sessions) -> Self {
        Self {
            sessions: match calendar {
                Some(_) => sessions,
                None => Sessions::Regular,
            },
            calendar,
            retry_at: Mutex::default(),
        }
    }

    fn retry_at(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.retry_at.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) async fn is_open(&self, market: Market, now: DateTime<Utc>) -> bool {
        let waiting = self.retry_at().is_some_and(|at| Instant::now() < at);
        if let (Some(calendar), false) = (&self.calendar, waiting) {
            match calendar.is_open(market, now).await {
                Ok(open) => return open,
                Err(_) => *self.retry_at() = Some(Instant::now() + RETRY),
            }
        }
        let now = local(market, now);
        let (open, close) = regular(market);
        now.weekday().num_days_from_monday() < 5 && (open..close).contains(&now.time())
    }

    /// 끝난 거래일만 남긴다. 방금 끝나 종가가 확정되지 않았으면 `NotReady`.
    pub(super) fn finished(
        &self,
        market: Market,
        mut closes: Vec<DailyClose>,
        now: DateTime<Utc>,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        let end = match self.sessions {
            Sessions::Regular => regular(market).1,
            Sessions::All => time(20, 0),
        };
        let now = local(market, now);
        let since_end = now.time() - end;
        let settle = TimeDelta::seconds(settle(market).as_secs() as i64);
        if (TimeDelta::zero()..settle).contains(&since_end) {
            return Err(ProviderError::NotReady);
        }
        let today_ended = since_end >= settle;
        closes.retain(|c| {
            c.trading_date < now.date() || (c.trading_date == now.date() && today_ended)
        });
        Ok(closes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rust_decimal::Decimal;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    #[tokio::test]
    async fn weekdays_without_calendar() {
        let hours = Hours::new(None, Sessions::All);
        assert_eq!(hours.sessions, Sessions::Regular);
        for (market, time, open) in [
            (Market::Kr, "2026-06-22T08:59:59+09:00", false),
            (Market::Kr, "2026-06-22T09:00:00+09:00", true),
            (Market::Kr, "2026-06-22T15:30:00+09:00", false),
            (Market::Kr, "2026-06-21T10:00:00+09:00", false), // 일요일
            (Market::Us, "2026-06-22T22:29:59+09:00", false), // 서머타임
            (Market::Us, "2026-06-22T22:30:00+09:00", true),
            (Market::Us, "2026-06-20T04:59:59+09:00", true), // 현지 금요일
            (Market::Us, "2026-06-20T05:00:00+09:00", false),
            (Market::Us, "2026-12-21T22:30:00+09:00", false),
            (Market::Us, "2026-12-21T23:30:00+09:00", true),
            (Market::Us, "2026-03-06T14:29:00Z", false), // 서머타임 시작 전후
            (Market::Us, "2026-03-09T13:30:00Z", true),
            (Market::Us, "2026-10-30T13:30:00Z", true), // 서머타임 끝 전후
            (Market::Us, "2026-11-02T13:30:00Z", false),
        ] {
            assert_eq!(hours.is_open(market, at(time)).await, open, "{time}");
        }
    }

    struct Calendar(Result<bool, ()>, AtomicUsize);

    #[async_trait]
    impl MarketCalendar for Calendar {
        async fn is_open(&self, _: Market, _: DateTime<Utc>) -> Result<bool, ProviderError> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.map_err(|()| ProviderError::Unauthorized)
        }
    }

    /// 휴장일은 토스 달력을 따르고, 토스가 실패하면 평일 기준으로 보되 자꾸 묻지 않는다.
    #[tokio::test(start_paused = true)]
    async fn toss_calendar_first() {
        let monday = at("2026-06-22T10:00:00+09:00");
        let holiday = Arc::new(Calendar(Ok(false), AtomicUsize::new(0)));
        assert!(
            !Hours::new(Some(holiday), Sessions::All)
                .is_open(Market::Kr, monday)
                .await
        );

        let broken = Arc::new(Calendar(Err(()), AtomicUsize::new(0)));
        let hours = Hours::new(Some(broken.clone()), Sessions::All);
        for _ in 0..10 {
            assert!(hours.is_open(Market::Kr, monday).await);
        }
        assert_eq!(broken.1.load(Ordering::Relaxed), 1);
        tokio::time::advance(RETRY).await;
        hours.is_open(Market::Kr, monday).await;
        assert_eq!(broken.1.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn today_counts_after_close() {
        let hours = Hours::new(None, Sessions::Regular);
        let newest = |market, time: &str| {
            let closes = ["2026-06-22", "2026-06-19"].map(|d| DailyClose {
                trading_date: d.parse().unwrap(),
                close: Decimal::ONE,
            });
            hours
                .finished(market, closes.into(), at(time))
                .map(|c| c[0].trading_date.to_string())
        };
        assert_eq!(
            newest(Market::Kr, "2026-06-22T08:30:00+09:00").unwrap(),
            "2026-06-19"
        );
        assert_eq!(
            newest(Market::Kr, "2026-06-22T15:31:00+09:00").unwrap(),
            "2026-06-22"
        );
        assert_eq!(
            newest(Market::Kr, "2026-06-23T07:00:00+09:00").unwrap(),
            "2026-06-22"
        );
        assert!(matches!(
            newest(Market::Kr, "2026-06-22T15:30:30+09:00"),
            Err(ProviderError::NotReady)
        ));
        // 미국은 늦게 오는 종가를 20분 기다린다.
        assert_eq!(
            newest(Market::Us, "2026-06-22T19:59:00Z").unwrap(),
            "2026-06-19"
        );
        assert!(matches!(
            newest(Market::Us, "2026-06-22T20:19:00Z"),
            Err(ProviderError::NotReady)
        ));
        assert_eq!(
            newest(Market::Us, "2026-06-22T20:20:00Z").unwrap(),
            "2026-06-22"
        );
    }
}
