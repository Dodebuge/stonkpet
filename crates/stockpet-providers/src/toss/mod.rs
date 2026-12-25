//! 토스증권 Open API 제공자 (설계서 9.1).
//!
//! - [`client`]: 토큰 관리와 REST 호출, 계좌와 평단가. 부를 수 있는 주소는 `Endpoint` 열거형이 전부다.
//! - [`stream`]: 실시간 체결 WebSocket, 재연결, REST 보정
//! - [`market`]: 장 운영 시간과 일봉 종가
//!
//! 공식 명세(openapi.json, asyncapi.json)는 2026-12-25에 확인했다.

mod client;
mod market;
mod stream;
#[cfg(test)]
mod test_server;

pub use client::{Account, Credentials, TossClient};
pub use market::Sessions;

use crate::{
    DailyCloseProvider, HoldingsProvider, MarketCalendar, ProviderError, ProviderEvent,
    QuoteProvider,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::sync::Arc;
use stockpet_core::quote::{AverageCost, DailyClose, Market, Symbol};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

/// 시세, 일봉, 장 운영 시간을 하나의 [`TossClient`]로 제공한다. 유효한 토큰이
/// 클라이언트당 1개뿐이므로 앱 전체가 같은 클라이언트를 함께 써야 한다.
pub struct TossProvider {
    client: Arc<TossClient>,
    calendar: market::Calendar,
}

impl TossProvider {
    pub fn new(client: Arc<TossClient>, sessions: Sessions) -> Self {
        Self {
            client,
            calendar: market::Calendar::new(sessions),
        }
    }
}

#[async_trait]
impl QuoteProvider for TossProvider {
    fn supported_markets(&self) -> &[Market] {
        &[Market::Kr, Market::Us]
    }

    async fn run(
        &self,
        symbols: watch::Receiver<Vec<Symbol>>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        stream::run(&self.client, symbols, events, cancel).await
    }

    async fn name(&self, symbol: &Symbol) -> Result<Option<String>, ProviderError> {
        self.client.stock_name(symbol).await
    }
}

#[async_trait]
impl HoldingsProvider for TossProvider {
    async fn average_costs(&self) -> Result<Vec<AverageCost>, ProviderError> {
        self.client.average_costs().await
    }
}

#[async_trait]
impl DailyCloseProvider for TossProvider {
    async fn recent_closes(
        &self,
        symbol: &Symbol,
        count: usize,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        self.calendar
            .recent_closes(&self.client, symbol, count, Utc::now())
            .await
    }
}

#[async_trait]
impl MarketCalendar for TossProvider {
    async fn is_open(&self, market: Market, now: DateTime<Utc>) -> Result<bool, ProviderError> {
        self.calendar.is_open(&self.client, market, now).await
    }
}
