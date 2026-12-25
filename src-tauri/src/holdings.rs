//! 평단가를 5분마다 조회한다 (설계서 3.2).
//!
//! 한 번에 한 시장의 보유 종목 전체를 받으므로 증권사와 시장이 같은 캐릭터가 결과를 함께 쓴다.
//! 시세와 따로 실행하므로 여기서 생긴 문제는 시세를 멈추지 않는다. 조회에 실패하면
//! 마지막으로 성공한 값을 남겨 둔다.

use crate::source::{guide, no_key, Source};
use chrono::{DateTime, Utc};
use std::time::Duration;
use stockpet_core::basis::Average;
use stockpet_core::quote::{AverageCost, Market, Symbol};
use stockpet_providers::{HoldingsProvider, ProviderError};
use tokio::sync::watch;
use tokio_util::sync::{CancellationToken, DropGuard};

const REFRESH: Duration = Duration::from_secs(300);
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
pub struct Checked {
    /// 마지막으로 성공한 조회 결과. 한 번도 성공하지 못했으면 `None`.
    costs: Option<Vec<AverageCost>>,
    /// 마지막으로 성공한 조회 시각.
    pub at: Option<DateTime<Utc>>,
    /// 마지막 조회가 실패했으면 그 이유.
    pub error: Option<String>,
}

impl Checked {
    /// 이 종목의 평단가. "아직 모름"과 "보유하지 않음"을 구분한다.
    pub fn average(&self, symbol: &Symbol) -> Average {
        let Some(costs) = &self.costs else {
            return Average::Unknown;
        };
        let held = costs.iter().find(|c| c.symbol == *symbol);
        held.map_or(Average::NotHeld, |c| Average::Held {
            price: c.average_price,
            currency: c.currency.clone(),
        })
    }
}

/// 증권사 하나의 한 시장 평단가 조회. 버리면 멈춘다.
pub struct HoldingsWatch {
    pub checked: watch::Receiver<Checked>,
    _stop: DropGuard,
}

impl HoldingsWatch {
    /// `refresh`가 바뀌면 기다리지 않고 바로 다시 조회한다. 키가 없으면 안내만 남긴다.
    pub fn start(source: Source, market: Market, refresh: watch::Receiver<()>) -> Self {
        let (tx, checked) = watch::channel(Checked::default());
        let stop = CancellationToken::new();
        let token = stop.clone();
        if let Some(provider) = source.holdings {
            tauri::async_runtime::spawn(async move {
                tokio::select! {
                    () = token.cancelled() => {}
                    () = poll(source.label, &*provider, market, refresh, &tx) => {}
                }
            });
        } else {
            tx.send_modify(|checked| checked.error = Some(no_key(source.label)));
        }
        Self {
            checked,
            _stop: stop.drop_guard(),
        }
    }
}

async fn poll(
    label: &str,
    provider: &dyn HoldingsProvider,
    market: Market,
    mut refresh: watch::Receiver<()>,
    out: &watch::Sender<Checked>,
) {
    loop {
        let result = provider.average_costs(market).await;
        // 사용자가 조치해야 하는 문제는 "지금 새로고침"이나 다시 연결할 때까지 재시도하지 않는다.
        let wait = match &result {
            Ok(_) => Some(REFRESH),
            Err(
                ProviderError::Unauthorized
                | ProviderError::Forbidden
                | ProviderError::AccountRequired,
            ) => None,
            Err(ProviderError::RateLimited {
                retry_after: Some(wait),
            }) => Some(*wait.max(&RETRY)),
            Err(_) => Some(RETRY),
        };
        out.send_modify(|checked| match result {
            Ok(costs) => {
                *checked = Checked {
                    costs: Some(costs),
                    at: Some(Utc::now()),
                    error: None,
                };
            }
            Err(e) => checked.error = Some(guide(label, &e)),
        });
        let timer = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = timer => {}
            Ok(()) = refresh.changed() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rust_decimal::Decimal;
    use std::sync::Mutex;

    /// 정해 둔 결과를 차례로 돌려준다.
    struct Script(Mutex<Vec<Result<Vec<AverageCost>, ProviderError>>>);

    #[async_trait]
    impl HoldingsProvider for Script {
        async fn average_costs(&self, _market: Market) -> Result<Vec<AverageCost>, ProviderError> {
            self.0.lock().unwrap().remove(0)
        }
    }

    /// 실패하면 이전 값을 지키고, 성공했는데 종목이 없을 때만 미보유로 본다.
    #[tokio::test]
    async fn failure_keeps_value_and_missing_means_not_held() {
        let symbol = Symbol {
            market: Market::Kr,
            code: "005930".into(),
        };
        let cost = AverageCost {
            symbol: symbol.clone(),
            average_price: Decimal::from(65_000),
            currency: "KRW".into(),
        };
        let script = Script(Mutex::new(vec![
            Err(ProviderError::Network),
            Ok(vec![cost]),
            Err(ProviderError::Forbidden),
            Ok(vec![]),
            Err(ProviderError::AccountRequired),
        ]));
        let (tx, mut rx) = watch::channel(Checked::default());
        let refresh = watch::Sender::new(());
        let check = async {
            let mut seen = Vec::new();
            for _ in 0..4 {
                rx.changed().await.unwrap();
                let now = rx.borrow_and_update().clone();
                seen.push((now.average(&symbol), now.error.is_some()));
                refresh.send_replace(());
            }
            seen
        };
        let seen = tokio::select! {
            () = poll("모의 시세", &script, Market::Kr, refresh.subscribe(), &tx) => unreachable!(),
            seen = check => seen,
        };
        let held = Average::Held {
            price: Decimal::from(65_000),
            currency: "KRW".into(),
        };
        assert_eq!(
            seen,
            [
                (Average::Unknown, true),
                (held.clone(), false),
                (held, true),
                (Average::NotHeld, false),
            ]
        );
    }
}
