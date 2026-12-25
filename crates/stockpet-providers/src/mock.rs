//! 키 없이 전체 동작을 보여 주는 모의 제공자 (설계서 11장).
//!
//! 종목마다 기준 가격을 중심으로 [`Scenario`]에 따라 움직이는 시세를 0.5초마다 만든다.
//! 평단가, 일봉 종가, 장 운영 여부도 같은 시나리오에서 나온다.

use crate::{
    ConnectionState, DailyCloseProvider, HoldingsProvider, MarketCalendar, ProviderError,
    ProviderEvent, QuoteProvider,
};
use async_trait::async_trait;
use chrono::{DateTime, Days, Utc};
use rust_decimal::Decimal;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use stockpet_core::quote::{AverageCost, DailyClose, Market, Quote, Symbol};
use tokio::sync::{mpsc, watch};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

const TICK: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// -12%와 +12% 사이를 왕복하며 모든 기분을 지난다. 한 번 왕복에 96초.
    Sweep,
    /// +5% 경계에서 흔들린다.
    Flicker,
    /// 10초 연결, 10초 끊김을 반복한다.
    Disconnect,
    ClosedHappy,
    ClosedPlain,
    ClosedNightmare,
}

impl Scenario {
    pub const ALL: [Scenario; 6] = [
        Scenario::Sweep,
        Scenario::Flicker,
        Scenario::Disconnect,
        Scenario::ClosedHappy,
        Scenario::ClosedPlain,
        Scenario::ClosedNightmare,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Scenario::Sweep => "sweep",
            Scenario::Flicker => "flicker",
            Scenario::Disconnect => "disconnect",
            Scenario::ClosedHappy => "closed-happy",
            Scenario::ClosedPlain => "closed-plain",
            Scenario::ClosedNightmare => "closed-nightmare",
        }
    }

    /// 마감 시나리오면 직전 장의 등락률(%).
    fn closed_change(self) -> Option<Decimal> {
        match self {
            Scenario::ClosedHappy => Some(Decimal::new(23, 1)),
            Scenario::ClosedPlain => Some(Decimal::new(1, 1)),
            Scenario::ClosedNightmare => Some(Decimal::new(-31, 1)),
            _ => None,
        }
    }

    /// `tick`번째 시세의 기준 가격 대비 등락률(%). 끊긴 동안은 `None`.
    fn change(self, tick: u32) -> Option<Decimal> {
        // 0%에서 시작해 0.25%p씩 오르내리는 삼각파.
        let sweep = || {
            let n = i64::from((tick + 48) % 192);
            Decimal::new(n.min(192 - n) * 25 - 1200, 2)
        };
        match self {
            Scenario::Sweep => Some(sweep()),
            Scenario::Flicker => Some(Decimal::new(if tick % 2 == 0 { 510 } else { 490 }, 2)),
            Scenario::Disconnect => (tick % 40 < 20).then(sweep),
            _ => self.closed_change(),
        }
    }
}

struct Inner {
    scenario: Scenario,
    /// 종목과 기준 가격. 같은 종목은 한 번만 들어 있다.
    bases: Vec<(Symbol, Decimal)>,
}

pub struct MockProvider(Mutex<Inner>);

impl MockProvider {
    pub fn new(scenario: Scenario, symbols: &[(Symbol, Decimal)]) -> Self {
        let mock = Self(Mutex::new(Inner {
            scenario,
            bases: Vec::new(),
        }));
        mock.set_symbols(symbols);
        mock
    }

    pub fn set_scenario(&self, scenario: Scenario) {
        self.lock().scenario = scenario;
    }

    /// 새로 추가된 종목만 기준 가격을 받는다. 시작가만 바뀌면 시세는 그대로 이어지므로
    /// 실제 시세처럼 등락률이 달라진다.
    pub fn set_symbols(&self, symbols: &[(Symbol, Decimal)]) {
        let mut inner = self.lock();
        let mut next: Vec<(Symbol, Decimal)> = Vec::new();
        for (symbol, base) in symbols {
            if next.iter().all(|(s, _)| s != symbol) {
                let base = inner.base(symbol).unwrap_or(*base);
                next.push((symbol.clone(), base));
            }
        }
        inner.bases = next;
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 모든 종목의 `tick`번째 시세. 끊긴 동안은 `None`.
    fn quotes(&self, tick: u32) -> Option<Vec<Quote>> {
        let inner = self.lock();
        let change = inner.scenario.change(tick)?;
        let quote = |(symbol, base): &(Symbol, Decimal)| Quote {
            symbol: symbol.clone(),
            price: apply(*base, change, symbol.market),
            currency: symbol.market.currency().into(),
            at: Utc::now(),
        };
        Some(inner.bases.iter().map(quote).collect())
    }
}

impl Inner {
    fn base(&self, symbol: &Symbol) -> Option<Decimal> {
        let found = self.bases.iter().find(|(s, _)| s == symbol);
        found.map(|(_, base)| *base)
    }
}

/// `base`에 등락률을 적용하고 시장의 가격 단위로 반올림한다.
fn apply(base: Decimal, change: Decimal, market: Market) -> Decimal {
    let places = if market == Market::Kr { 0 } else { 2 };
    base.saturating_mul(Decimal::ONE + change / Decimal::ONE_HUNDRED)
        .round_dp(places)
}

#[async_trait]
impl QuoteProvider for MockProvider {
    fn supported_markets(&self) -> &[Market] {
        &[Market::Kr, Market::Us]
    }

    async fn run(
        &self,
        symbols: watch::Receiver<Vec<Symbol>>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut state = ConnectionState::Connecting;
        let mut tick = 0;
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Ok(()),
                _ = interval.tick() => {}
            }
            let quotes = self.quotes(tick);
            tick = tick.wrapping_add(1);
            let next = match quotes {
                Some(_) => ConnectionState::Live,
                None => ConnectionState::Reconnecting,
            };
            let mut out = Vec::new();
            if state != next {
                state = next;
                out.push(ProviderEvent::State(next));
            }
            let mut quotes = quotes.unwrap_or_default();
            quotes.retain(|q| symbols.borrow().contains(&q.symbol));
            out.extend(quotes.into_iter().map(ProviderEvent::Quote));
            for event in out {
                if events.send(event).await.is_err() {
                    return Ok(()); // 받는 쪽이 사라짐
                }
            }
        }
    }
}

#[async_trait]
impl HoldingsProvider for MockProvider {
    /// 기준 가격을 평단가로 돌려준다.
    async fn average_costs(&self, _market: Market) -> Result<Vec<AverageCost>, ProviderError> {
        let cost = |(symbol, base): &(Symbol, Decimal)| AverageCost {
            symbol: symbol.clone(),
            average_price: *base,
            currency: symbol.market.currency().into(),
        };
        Ok(self.lock().bases.iter().map(cost).collect())
    }
}

#[async_trait]
impl DailyCloseProvider for MockProvider {
    async fn recent_closes(
        &self,
        symbol: &Symbol,
        count: usize,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        let inner = self.lock();
        let base = inner.base(symbol).ok_or(ProviderError::InvalidResponse)?;
        let change = inner.scenario.closed_change().unwrap_or_default();
        let last = apply(base, change, symbol.market);
        let today = Utc::now().date_naive();
        Ok([last, base]
            .into_iter()
            .zip(0..)
            .map(|(close, days)| DailyClose {
                trading_date: today - Days::new(days),
                close,
            })
            .take(count)
            .collect())
    }
}

#[async_trait]
impl MarketCalendar for MockProvider {
    async fn is_open(&self, _: Market, _: DateTime<Utc>) -> Result<bool, ProviderError> {
        Ok(self.lock().scenario.closed_change().is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stockpet_core::dream::{resolve, Dream, DreamBasis};
    use stockpet_core::mood::{Mood, MoodClassifier};

    fn symbol() -> Symbol {
        Symbol {
            market: Market::Kr,
            code: "005930".into(),
        }
    }

    fn moods(scenario: Scenario) -> Vec<Mood> {
        let classifier = MoodClassifier::default();
        let mut mood = Mood::Calm;
        let mut seen = Vec::new();
        for tick in 0..192 {
            if let Some(change) = scenario.change(tick) {
                mood = classifier.next(mood, change);
                if seen.last() != Some(&mood) {
                    seen.push(mood);
                }
            }
        }
        seen
    }

    #[test]
    fn sweep_visits_every_mood_and_flicker_does_not_blink() {
        let seen = moods(Scenario::Sweep);
        assert!(Mood::ALL.iter().all(|m| seen.contains(m)), "{seen:?}");
        assert_eq!(moods(Scenario::Flicker), [Mood::Joy]);
        assert_eq!(Scenario::Disconnect.change(25), None);
    }

    #[tokio::test]
    async fn closed_scenarios_give_three_dreams() {
        for (scenario, dream) in [
            (Scenario::ClosedHappy, Dream::Happy),
            (Scenario::ClosedPlain, Dream::Plain),
            (Scenario::ClosedNightmare, Dream::Nightmare),
        ] {
            let mock = MockProvider::new(scenario, &[(symbol(), Decimal::from(70_000))]);
            assert!(!mock.is_open(Market::Kr, Utc::now()).await.unwrap());
            let closes = mock.recent_closes(&symbol(), 2).await.unwrap();
            let average = mock.average_costs(Market::Kr).await.unwrap()[0].average_price;
            for basis in [DreamBasis::Auto, DreamBasis::Average] {
                let got = resolve(basis, false, &closes, Some(average), Decimal::new(5, 1));
                assert_eq!(got.unwrap().dream, dream);
            }
        }
    }

    #[test]
    fn each_symbol_keeps_its_own_base() {
        let apple = Symbol {
            market: Market::Us,
            code: "AAPL".into(),
        };
        let bases = [
            (symbol(), Decimal::from(70_000)),
            (apple.clone(), Decimal::from(200)),
            (symbol(), Decimal::ONE), // 같은 종목은 처음 값만 쓴다
        ];
        let mock = MockProvider::new(Scenario::Flicker, &bases);
        mock.set_symbols(&[(apple, Decimal::from(150)), (symbol(), Decimal::ONE)]);
        let prices: Vec<Decimal> = mock.quotes(0).unwrap().iter().map(|q| q.price).collect();
        assert_eq!(prices, [Decimal::new(21_020, 2), Decimal::from(73_570)]);
    }

    #[tokio::test(start_paused = true)]
    async fn run_reports_state_then_quotes_until_cancelled() {
        let mock = MockProvider::new(Scenario::Disconnect, &[(symbol(), Decimal::from(70_000))]);
        let (_symbols, rx_symbols) = watch::channel(vec![symbol()]);
        let (tx, mut rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let consume = async {
            let mut states = Vec::new();
            let mut quotes = 0;
            while states.len() < 3 {
                match rx.recv().await {
                    Some(ProviderEvent::State(s)) => states.push(s),
                    Some(ProviderEvent::Quote(_)) => quotes += 1,
                    _ => {}
                }
            }
            cancel.cancel();
            (states, quotes)
        };
        let (result, (states, quotes)) =
            tokio::join!(mock.run(rx_symbols, tx, cancel.clone()), consume);
        assert!(result.is_ok());
        assert_eq!(
            states,
            [
                ConnectionState::Live,
                ConnectionState::Reconnecting,
                ConnectionState::Live
            ]
        );
        assert_eq!(quotes, 20);
    }
}
