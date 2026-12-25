//! 액면분할이나 병합이 의심되면 알린다 (설계서 3.3).
//!
//! 앱을 끈 사이에 일어난 분할도 알 수 있도록 마지막 가격을 `last-price.json`에 남긴다.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use stockpet_core::quote::{looks_split, Market, Quote};

const SAVE_EVERY: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Last {
    market: Market,
    code: String,
    price: Decimal,
}

pub struct SplitWatch {
    path: PathBuf,
    /// ponytail: 종목 하나만 기억한다. 여러 종목을 띄우는 M5에서 종목별로 늘린다.
    last: Option<Last>,
    saved_at: Option<Instant>,
}

impl SplitWatch {
    /// 파일이 없거나 깨졌으면 비교할 가격이 없는 것으로 본다.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("last-price.json");
        let last = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            path,
            last,
            saved_at: None,
        }
    }

    /// 직전 가격과 비교해 분할이 의심되면 참. 새 가격을 기억한다.
    pub fn check(&mut self, quote: &Quote) -> bool {
        let now = Last {
            market: quote.symbol.market,
            code: quote.symbol.code.clone(),
            price: quote.price,
        };
        let same = |old: &&Last| old.market == now.market && old.code == now.code;
        let old = self.last.as_ref().filter(same);
        let split = old.is_some_and(|old| looks_split(old.price, now.price));
        let new_symbol = old.is_none();
        self.last = Some(now);
        if split || new_symbol || self.saved_at.is_none_or(|t| t.elapsed() >= SAVE_EVERY) {
            self.saved_at = Some(Instant::now());
            if let Ok(json) = serde_json::to_vec(&self.last) {
                let _ = std::fs::write(&self.path, json); // 실패하면 다음에 다시 쓴다
            }
        }
        split
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::test_dir;
    use stockpet_core::quote::Symbol;

    #[test]
    fn detects_split_across_restart() {
        let dir = test_dir("split");
        let quote = |code: &str, price: i64| Quote {
            symbol: Symbol {
                market: Market::Us,
                code: code.into(),
            },
            price: Decimal::from(price),
            currency: "USD".into(),
            at: chrono::Utc::now(),
        };
        let mut watch = SplitWatch::load(&dir);
        assert!(!watch.check(&quote("AAPL", 200)));
        let mut watch = SplitWatch::load(&dir); // 다시 시작
        assert!(watch.check(&quote("AAPL", 100)));
        assert!(!watch.check(&quote("AAPL", 101)), "한 번만 알린다");
        assert!(
            !watch.check(&quote("TSLA", 400)),
            "다른 종목과 비교하지 않는다"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
