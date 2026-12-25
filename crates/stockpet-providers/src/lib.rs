//! 시세, 보유 종목, 일봉, 장 운영 시간 제공자 (설계서 6장 "주요 타입").
//!
//! 앱은 아래 트레이트만 알고 증권사별 차이는 모른다. [`mock`]은 모의 시세, [`toss`]는
//! 토스증권, [`kb`]는 KB증권이다. 이 크레이트에는 조회 기능만 둔다.

mod connection;
pub mod kb;
pub mod mock;
#[cfg(test)]
mod test_server;
mod token;
pub mod toss;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use stockpet_core::quote::{AverageCost, DailyClose, Market, Quote, Symbol};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Live,
    Reconnecting,
    ActionRequired,
}

pub enum ProviderEvent {
    Quote(Quote),
    State(ConnectionState),
    Rejected(Symbol),
}

#[async_trait]
pub trait QuoteProvider: Send + Sync {
    fn supported_markets(&self) -> &[Market];
    /// 취소될 때까지 실행한다. 종목 목록이 바뀌면 `symbols`로 전달된다.
    async fn run(
        &self,
        symbols: watch::Receiver<Vec<Symbol>>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError>;
    /// 화면에 보여 줄 종목명. 제공하지 않으면 `None`.
    async fn name(&self, _symbol: &Symbol) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }
}

#[async_trait]
pub trait HoldingsProvider: Send + Sync {
    /// 이 시장의 보유 종목. 다른 시장의 종목이 섞여 있을 수 있다. 조회 실패는 `Err`, 미보유는
    /// 결과 목록에 없는 것으로 구분한다.
    async fn average_costs(&self, market: Market) -> Result<Vec<AverageCost>, ProviderError>;
}

#[async_trait]
pub trait DailyCloseProvider: Send + Sync {
    /// 끝난 거래일의 종가를 최신순으로 반환한다. 진행 중인 거래일은 제외한다.
    async fn recent_closes(
        &self,
        symbol: &Symbol,
        count: usize,
    ) -> Result<Vec<DailyClose>, ProviderError>;
}

#[async_trait]
pub trait MarketCalendar: Send + Sync {
    /// 설정의 openSessions에 따라 정규장 또는 전체 세션으로 판단한다.
    async fn is_open(&self, market: Market, now: DateTime<Utc>) -> Result<bool, ProviderError>;
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("network error")]
    Network,
    #[error("authentication failed")]
    Unauthorized,
    #[error("access denied")]
    Forbidden,
    #[error("rate limited")]
    RateLimited {
        retry_after: Option<std::time::Duration>,
    },
    #[error("unexpected response")]
    InvalidResponse,
    #[error("unknown symbol")]
    UnknownSymbol,
    /// 장이 막 끝나 종가가 아직 확정되지 않았다. 잠시 뒤 다시 조회한다.
    #[error("not ready yet")]
    NotReady,
    /// 계좌가 여러 개이거나 골라 둔 계좌가 없어졌다. 사용자가 골라야 한다.
    #[error("account not selected")]
    AccountRequired,
}
