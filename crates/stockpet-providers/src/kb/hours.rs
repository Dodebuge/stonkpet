//! KB용 장 운영 시간 (설계서 9.2).
//!
//! KB의 장운영상태 조회는 휴장일을 어떻게 알리는지 명세에 없어 쓰지 않는다. 토스증권이
//! 연결돼 있으면 토스 달력을 쓰고, 아니면 평일 09:00~15:30(한국 시간)으로 본다. 이때는
//! 공휴일과 시간외 거래를 구분하지 못한다.

use crate::toss::Sessions;
use crate::{MarketCalendar, ProviderError};
use chrono::{DateTime, Datelike, NaiveDateTime, NaiveTime, TimeDelta, Utc};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use stockpet_core::quote::{DailyClose, Market};
use tokio::time::Instant;

/// 토스 달력 조회에 실패한 뒤 다시 시도할 때까지의 간격.
const RETRY: Duration = Duration::from_secs(60);
/// 장이 끝난 뒤 종가가 일봉에 반영되기를 기다리는 시간.
const SETTLE: TimeDelta = TimeDelta::seconds(60);

pub(super) struct Hours {
    calendar: Option<Arc<dyn MarketCalendar>>,
    /// 달력이 없으면 항상 정규장이다.
    pub(super) sessions: Sessions,
    retry_at: Mutex<Option<Instant>>,
}

fn time(hour: u32, minute: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(hour, minute, 0).unwrap_or_default()
}

fn korean(now: DateTime<Utc>) -> NaiveDateTime {
    now.naive_utc() + TimeDelta::hours(9)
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

    pub(super) async fn is_open(&self, now: DateTime<Utc>) -> bool {
        let waiting = self.retry_at().is_some_and(|at| Instant::now() < at);
        if let (Some(calendar), false) = (&self.calendar, waiting) {
            match calendar.is_open(Market::Kr, now).await {
                Ok(open) => return open,
                Err(_) => *self.retry_at() = Some(Instant::now() + RETRY),
            }
        }
        let now = korean(now);
        now.weekday().num_days_from_monday() < 5 && (time(9, 0)..time(15, 30)).contains(&now.time())
    }

    /// 끝난 거래일만 남긴다. 방금 끝나 종가가 확정되지 않았으면 `NotReady`.
    pub(super) fn finished(
        &self,
        mut closes: Vec<DailyClose>,
        now: DateTime<Utc>,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        let end = match self.sessions {
            Sessions::Regular => time(15, 30),
            Sessions::All => time(20, 0),
        };
        let now = korean(now);
        let since_end = now.time() - end;
        if (TimeDelta::zero()..SETTLE).contains(&since_end) {
            return Err(ProviderError::NotReady);
        }
        let today_ended = since_end >= SETTLE;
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
        for (time, open) in [
            ("2026-06-22T08:59:59+09:00", false),
            ("2026-06-22T09:00:00+09:00", true),
            ("2026-06-22T15:30:00+09:00", false),
            ("2026-06-21T10:00:00+09:00", false), // 일요일
        ] {
            assert_eq!(hours.is_open(at(time)).await, open, "{time}");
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
                .is_open(monday)
                .await
        );

        let broken = Arc::new(Calendar(Err(()), AtomicUsize::new(0)));
        let hours = Hours::new(Some(broken.clone()), Sessions::All);
        for _ in 0..10 {
            assert!(hours.is_open(monday).await);
        }
        assert_eq!(broken.1.load(Ordering::Relaxed), 1);
        tokio::time::advance(RETRY).await;
        hours.is_open(monday).await;
        assert_eq!(broken.1.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn today_counts_after_close() {
        let hours = Hours::new(None, Sessions::Regular);
        let newest = |time: &str| {
            let closes = ["2026-06-22", "2026-06-19"].map(|d| DailyClose {
                trading_date: d.parse().unwrap(),
                close: Decimal::ONE,
            });
            hours
                .finished(closes.into(), at(time))
                .map(|c| c[0].trading_date.to_string())
        };
        assert_eq!(newest("2026-06-22T08:30:00+09:00").unwrap(), "2026-06-19");
        assert_eq!(newest("2026-06-22T15:31:00+09:00").unwrap(), "2026-06-22");
        assert_eq!(newest("2026-06-23T07:00:00+09:00").unwrap(), "2026-06-22");
        assert!(matches!(
            newest("2026-06-22T15:30:30+09:00"),
            Err(ProviderError::NotReady)
        ));
    }
}
