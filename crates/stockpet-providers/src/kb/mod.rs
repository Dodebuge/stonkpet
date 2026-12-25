//! KB증권 Open API 제공자 (설계서 9.2). 국내와 미국 주식의 시세와 평단가만 조회한다.
//!
//! - [`client`]: 토큰과 REST 호출. 부를 수 있는 주소는 `Endpoint` 열거형이 전부다.
//! - [`hours`]: 장 운영 시간
//!
//! 공개된 실시간 API가 없어 현재가를 몇 초마다 조회한다. 공식 명세(API문서, 오류코드)는
//! 2026-12-25에 `https://openapi.kbsec.com`에서 확인했다. 호출 한도는 API마다 5초에 200번이다.
//! 미국 시세는 최대 15분 늦다.

mod client;
mod hours;

pub use client::{Credentials, KbClient};

use crate::connection::{backoff, report_state};
use crate::toss::Sessions;
use crate::{
    ConnectionState, DailyCloseProvider, HoldingsProvider, MarketCalendar, ProviderError,
    ProviderEvent, QuoteProvider,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use client::Exchange;
use hours::{local, settle, Hours};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use stockpet_core::quote::{AverageCost, DailyClose, Market, Symbol};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, Instant};
use tokio_util::sync::CancellationToken;

/// 거절된 종목을 다시 확인하는 간격.
const RECHECK: Duration = Duration::from_secs(60);

pub struct KbProvider {
    client: Arc<KbClient>,
    hours: Hours,
    poll: Duration,
}

impl KbProvider {
    /// `calendar`는 토스 달력이다. 없으면 평일 정규장 시간으로 판단한다.
    pub fn new(
        client: Arc<KbClient>,
        calendar: Option<Arc<dyn MarketCalendar>>,
        sessions: Sessions,
        poll: Duration,
    ) -> Self {
        Self {
            client,
            hours: Hours::new(calendar, sessions),
            poll,
        }
    }

    /// 장중과 마감 직후([`settle`])에는 `poll`마다, 장이 닫혀 있으면 종목마다 한 번만 조회한다. 사용자가 조치해야
    /// 하는 오류만 `Err`로 돌려준다.
    async fn poll(
        &self,
        mut symbols: watch::Receiver<Vec<Symbol>>,
        events: &mpsc::Sender<ProviderEvent>,
        up: &watch::Sender<bool>,
    ) -> Result<(), ProviderError> {
        let exchange = match self.hours.sessions {
            Sessions::Regular => Exchange::Krx,
            Sessions::All => Exchange::All,
        };
        let mut failures = 0;
        let mut last_open: HashMap<Market, Instant> = HashMap::new();
        let mut seen: HashSet<Symbol> = HashSet::new();
        let mut rejected: HashMap<Symbol, Instant> = HashMap::new();
        loop {
            let wanted = symbols.borrow_and_update().clone();
            seen.retain(|s| wanted.contains(s));
            rejected.retain(|s, _| wanted.contains(s));
            for market in [Market::Kr, Market::Us] {
                let used = wanted.iter().any(|s| s.market == market);
                if used && self.hours.is_open(market, Utc::now()).await {
                    last_open.insert(market, Instant::now());
                }
            }
            let mut wait = self.poll;
            for symbol in wanted {
                let active = last_open
                    .get(&symbol.market)
                    .is_some_and(|at| at.elapsed() < settle(symbol.market));
                let recheck = rejected
                    .get(&symbol)
                    .is_none_or(|at| at.elapsed() >= RECHECK);
                if !recheck || (!active && seen.contains(&symbol)) {
                    continue;
                }
                let event = match self.client.quote(&symbol, exchange).await {
                    Ok(quote) => {
                        rejected.remove(&symbol);
                        seen.insert(symbol);
                        Some(ProviderEvent::Quote(quote))
                    }
                    Err(ProviderError::UnknownSymbol) => {
                        let first = rejected.insert(symbol.clone(), Instant::now()).is_none();
                        first.then_some(ProviderEvent::Rejected(symbol))
                    }
                    Err(e @ (ProviderError::Unauthorized | ProviderError::Forbidden)) => {
                        return Err(e)
                    }
                    Err(e) => {
                        if !matches!(e, ProviderError::RateLimited { .. }) {
                            up.send_replace(false);
                        }
                        wait = backoff(failures).max(self.poll);
                        failures += 1;
                        break;
                    }
                };
                failures = 0;
                up.send_replace(true);
                if let Some(event) = event {
                    if events.send(event).await.is_err() {
                        return Ok(());
                    }
                }
            }
            tokio::select! {
                () = sleep(wait) => {}
                changed = symbols.changed() => if changed.is_err() { return Ok(()) }
            }
        }
    }
}

#[async_trait]
impl QuoteProvider for KbProvider {
    fn supported_markets(&self) -> &[Market] {
        &[Market::Kr, Market::Us]
    }

    async fn run(
        &self,
        symbols: watch::Receiver<Vec<Symbol>>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        let (up_tx, up_rx) = watch::channel(false);
        let result = tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            () = report_state(up_rx, &events) => return Ok(()),
            result = self.poll(symbols, &events, &up_tx) => result,
        };
        if result.is_err() {
            let state = ProviderEvent::State(ConnectionState::ActionRequired);
            let _ = events.send(state).await; // 받는 쪽이 없으면 알릴 곳도 없다
        }
        result
    }

    async fn name(&self, symbol: &Symbol) -> Result<Option<String>, ProviderError> {
        self.client.name(symbol).await
    }
}

#[async_trait]
impl HoldingsProvider for KbProvider {
    async fn average_costs(&self, market: Market) -> Result<Vec<AverageCost>, ProviderError> {
        self.client.average_costs(market).await
    }
}

#[async_trait]
impl DailyCloseProvider for KbProvider {
    async fn recent_closes(
        &self,
        symbol: &Symbol,
        count: usize,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        // 진행 중인 거래일과 거래가 없던 날을 뺄 수 있도록 여유 있게 받는다.
        let now = Utc::now();
        let today = local(symbol.market, now).date();
        let closes = self.client.closes(symbol, today, count + 5).await?;
        let mut closes = self.hours.finished(symbol.market, closes, now)?;
        closes.truncate(count);
        Ok(closes)
    }
}

#[async_trait]
impl MarketCalendar for KbProvider {
    async fn is_open(&self, market: Market, now: DateTime<Utc>) -> Result<bool, ProviderError> {
        Ok(self.hours.is_open(market, now).await)
    }
}

#[cfg(test)]
mod tests {
    use super::client::tests::{ok, samsung, token, PRICE};
    use super::*;
    use crate::test_server::{Reply, RestServer};
    use rust_decimal::Decimal;

    struct Fixed(bool);

    #[async_trait]
    impl MarketCalendar for Fixed {
        async fn is_open(&self, _: Market, _: DateTime<Utc>) -> Result<bool, ProviderError> {
            Ok(self.0)
        }
    }

    /// 0.5초 동안 실행하고 받은 이벤트와 결과를 돌려준다.
    async fn run(
        server: &RestServer,
        open: bool,
        codes: &[&str],
    ) -> (Vec<ProviderEvent>, Option<Result<(), ProviderError>>) {
        let provider = KbProvider::new(
            Arc::new(KbClient::for_test(server.url())),
            Some(Arc::new(Fixed(open))),
            Sessions::Regular,
            Duration::from_millis(50),
        );
        let symbols = codes.iter().map(|code| Symbol {
            code: (*code).into(),
            ..samsung()
        });
        let symbols = watch::Sender::new(symbols.collect());
        let (tx, mut rx) = mpsc::channel(256);
        let running = provider.run(symbols.subscribe(), tx, CancellationToken::new());
        let result = tokio::time::timeout(Duration::from_millis(500), running).await;
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        (events, result.ok())
    }

    fn quotes(events: &[ProviderEvent]) -> usize {
        let price = Decimal::from(368_500);
        events
            .iter()
            .filter(|e| matches!(e, ProviderEvent::Quote(q) if q.price == price))
            .count()
    }

    async fn server() -> RestServer {
        RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => token(issued),
            _ if request.body.contains("999999") => ok(r#"{"is_nm":" ","now_prc":"0"}"#),
            _ => ok(PRICE),
        })
        .await
    }

    #[tokio::test]
    async fn polls_while_open_and_once_while_closed() {
        let (events, _) = run(&server().await, true, &["005930"]).await;
        assert!(quotes(&events) >= 3);
        assert!(events
            .iter()
            .any(|e| matches!(e, ProviderEvent::State(ConnectionState::Live))));
        let (events, _) = run(&server().await, false, &["005930"]).await;
        assert_eq!(quotes(&events), 1);
    }

    /// 잘못된 종목은 한 번만 알리고 다른 종목은 계속 받는다.
    #[tokio::test]
    async fn bad_symbol_does_not_stop_others() {
        let (events, result) = run(&server().await, true, &["999999", "005930"]).await;
        let rejected = events
            .iter()
            .filter(|e| matches!(e, ProviderEvent::Rejected(_)));
        assert_eq!(rejected.count(), 1);
        assert!(quotes(&events) >= 3);
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn forbidden_stops_and_asks_for_action() {
        let server = RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => token(issued),
            _ => Reply::status(403),
        })
        .await;
        let (events, result) = run(&server, true, &["005930"]).await;
        assert!(matches!(result, Some(Err(ProviderError::Forbidden))));
        assert!(matches!(
            events.last(),
            Some(ProviderEvent::State(ConnectionState::ActionRequired))
        ));
        assert_eq!(server.paths().len(), 2);
    }
}
