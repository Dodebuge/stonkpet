//! 시세를 기분과 꿈으로 바꾸는 루프 (설계서 6장).
//!
//! 제공자가 보낸 시세 중 최신값만 남기고 0.25초마다 등락률, 기분, 꿈을 계산해
//! [`crate::state::Status`]에 쓴다. 캐릭터의 움직임은 모른다.

use crate::settings::{BasisMode, ColorScheme, Settings};
use crate::state::{AppState, Bubble, Inner, Status};
use chrono::{Local, Utc};
use rust_decimal::Decimal;
use std::time::Duration;
use stockpet_core::dream::{resolve, Dream, DreamKeeper};
use stockpet_core::format;
use stockpet_core::mood::Mood;
use stockpet_core::quote::{quote_change, Quote};
use stockpet_providers::{
    ConnectionState, DailyCloseProvider, HoldingsProvider, MarketCalendar, ProviderEvent,
    QuoteProvider,
};
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const EVALUATE_EVERY: Duration = Duration::from_millis(250);

struct Engine {
    mood: Mood,
    /// 처음 정한 기분은 "바뀐 것"이 아니므로 알리지 않는다.
    mood_known: bool,
    latest: Option<Quote>,
    connection: ConnectionState,
    open: bool,
    dream: DreamKeeper,
}

pub async fn run(app: AppHandle) {
    let state = app.state::<AppState>();
    let (tx, mut events) = mpsc::channel(256);
    let mock = state.mock.clone();
    let symbols = state.symbols.subscribe();
    tauri::async_runtime::spawn(async move {
        // 모의 제공자는 앱이 끝날 때까지 실행한다. 제공자 교체와 취소는 M3에서 쓴다.
        if let Err(e) = mock.run(symbols, tx, CancellationToken::new()).await {
            eprintln!("시세 제공자가 멈췄습니다: {e}");
        }
    });

    let mut engine = Engine {
        mood: Mood::Calm,
        mood_known: false,
        latest: None,
        connection: ConnectionState::Connecting,
        open: true,
        dream: DreamKeeper::default(),
    };
    let mut tick = tokio::time::interval(EVALUATE_EVERY);
    loop {
        tokio::select! {
            Some(event) = events.recv() => engine.on_event(&state, event),
            _ = tick.tick() => engine.evaluate(&state).await,
        }
    }
}

impl Engine {
    fn on_event(&mut self, state: &AppState, event: ProviderEvent) {
        match event {
            ProviderEvent::Quote(quote) => {
                // 같은 종목이면 시각이 더 최신인 값만 반영한다.
                let stale = self
                    .latest
                    .as_ref()
                    .is_some_and(|old| old.symbol == quote.symbol && old.at > quote.at);
                if !stale {
                    self.latest = Some(quote);
                }
            }
            ProviderEvent::State(connection) => self.connection = connection,
            ProviderEvent::Rejected(symbol) => {
                let text = format!("종목 코드를 확인하세요: {}", symbol.code);
                state.lock().notify(Bubble::text(text), 5);
            }
        }
    }

    async fn evaluate(&mut self, state: &AppState) {
        let (settings, reset) = {
            let mut inner = state.lock();
            (inner.settings.clone(), std::mem::take(&mut inner.reset))
        };
        let Some((pet, _)) = settings.active() else {
            return;
        };
        let symbol = pet.symbol();
        if reset {
            self.mood = Mood::Calm;
            self.mood_known = false;
            self.dream.reset();
        }
        self.latest.take_if(|q| q.symbol != symbol);

        // 조회에 실패하면 직전 판단을 유지한다.
        if let Ok(open) = state.mock.is_open(pet.market, Utc::now()).await {
            self.open = open;
        }
        if self.open {
            self.dream.reset();
        } else if self.dream.get().is_none() {
            self.decide_dream(state, &settings).await;
        }

        let change = self
            .latest
            .as_ref()
            .map(|q| quote_change(q, pet.basis.start_price, &pet.basis.currency));
        let before = self.mood;
        if let Some(Ok(change)) = change {
            self.mood = settings.mood.next(self.mood, change);
        }
        let info = self.info(&settings, change);

        let mut inner = state.lock();
        if inner.reset {
            return; // 계산하는 동안 설정이 바뀌었다. 다음 차례에 다시 계산한다.
        }
        if let Some(Ok(change)) = change {
            let changed = self.mood_known && self.mood != before;
            if changed && self.open && inner.preview.is_none() {
                announce(&mut inner, before, self.mood, change);
            }
            self.mood_known = true;
        }
        inner.status = Status {
            mood: self.mood,
            dream: self.dream.get().map_or(Dream::Plain, |d| d.dream),
            asleep: !self.open,
            confused: matches!(
                self.connection,
                ConnectionState::Reconnecting | ConnectionState::ActionRequired
            ),
            info,
            price: self.latest.as_ref().map(|q| (symbol, q.price)),
        };
    }

    /// 종가와 평단가를 조회해 꿈을 정한다. 실패하면 다음 차례에 다시 시도한다.
    async fn decide_dream(&mut self, state: &AppState, settings: &Settings) {
        // ponytail: 실패하면 0.25초마다 다시 조회한다. 실제 증권사를 붙이는 M3에서 간격을 둔다.
        let Some((pet, _)) = settings.active() else {
            return;
        };
        let symbol = pet.symbol();
        let Ok(closes) = state.mock.recent_closes(&symbol, 2).await else {
            return;
        };
        let average = state.mock.average_costs().await.ok().and_then(|costs| {
            costs
                .into_iter()
                .find(|c| c.symbol == symbol && c.currency == pet.basis.currency)
                .map(|c| c.average_price)
        });
        self.dream.decide(resolve(
            settings.dream.basis,
            pet.basis.mode == BasisMode::Average,
            &closes,
            average,
            settings.dream.threshold,
        ));
    }

    /// 마우스를 올렸을 때 보여 줄 내용 (설계서 8장 "조작").
    fn info(&self, settings: &Settings, change: Option<Result<Decimal, &str>>) -> Bubble {
        let Some((pet, _)) = settings.active() else {
            return Bubble::default();
        };
        let mut lines = vec![format!("{} (모의 시세)", pet.symbol)];
        if !self.open {
            lines.push(match self.dream.get() {
                Some(d) => {
                    let change = format::percent(d.change);
                    format!("{} ({} {change})", d.dream.label(), d.source.label())
                }
                None => Dream::Plain.label().into(),
            });
        }
        let Some(quote) = &self.latest else {
            lines.push("시세를 기다리는 중".into());
            return Bubble {
                lines,
                ..Bubble::default()
            };
        };
        if !settings.ui.hide_prices {
            let basis = format::price(pet.basis.start_price, &pet.basis.currency);
            lines.push(format!(
                "현재가 {}",
                format::price(quote.price, &quote.currency)
            ));
            lines.push(format!("시작가 {basis}"));
        }
        let delayed = if self.connection == ConnectionState::Live {
            ""
        } else {
            " · 지연됨"
        };
        let time = quote.at.with_timezone(&Local).format("%H:%M:%S");
        lines.push(format!("{time} 기준{delayed}"));
        match change {
            Some(Ok(change)) => Bubble {
                lines,
                percent: Some(format::percent(change)),
                color: Some(color(settings.ui.color_scheme, change)),
            },
            Some(Err(reason)) => {
                lines.push(reason.into());
                Bubble {
                    lines,
                    ..Bubble::default()
                }
            }
            None => Bubble {
                lines,
                ..Bubble::default()
            },
        }
    }
}

/// "건강 → 즐거움 (+5.1%)"을 3초간 보여 준다.
fn announce(inner: &mut Inner, before: Mood, after: Mood, change: Decimal) {
    let bubble = Bubble {
        lines: vec![format!("{} → {}", before.label(), after.label())],
        percent: Some(format::percent(change)),
        color: Some(color(inner.settings.ui.color_scheme, change)),
    };
    inner.notify(bubble, 3);
}

fn color(scheme: ColorScheme, change: Decimal) -> &'static str {
    if change.is_zero() {
        return "gray";
    }
    match (scheme, change.is_sign_positive()) {
        (ColorScheme::Kr, true) | (ColorScheme::Us, false) => "red",
        (ColorScheme::Kr, false) => "blue",
        (ColorScheme::Us, true) => "green",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::Dirs;
    use crate::settings::test_dir;
    use stockpet_core::behavior::Behavior;
    use stockpet_providers::mock::Scenario;

    /// 시세 → 기분, 장 마감 → 꿈까지 한 번에 확인한다.
    #[tokio::test]
    async fn quotes_become_moods_and_dreams() {
        let dir = test_dir("engine");
        let state = AppState::load(Dirs {
            home: dir.clone(),
            settings: dir.clone(),
        });
        let mut engine = Engine {
            mood: Mood::Calm,
            mood_known: false,
            latest: None,
            connection: ConnectionState::Live,
            open: true,
            dream: DreamKeeper::default(),
        };
        let quote = |price: i64, secs: i64| {
            ProviderEvent::Quote(Quote {
                symbol: Settings::default().pets[0].symbol(),
                price: Decimal::from(price),
                currency: "KRW".into(),
                at: chrono::DateTime::from_timestamp(secs, 0).unwrap(),
            })
        };
        let now = std::time::Instant::now();

        engine.on_event(&state, quote(71_000, 10));
        engine.evaluate(&state).await;
        assert_eq!(state.lock().status.mood, Mood::Healthy);
        assert!(
            state.lock().bubble(false, now).is_none(),
            "첫 기분은 알리지 않음"
        );

        engine.on_event(&state, quote(50_000, 9)); // 늦게 도착한 옛 시세
        engine.on_event(&state, quote(73_570, 11));
        engine.evaluate(&state).await;
        {
            let inner = state.lock();
            assert_eq!(inner.status.mood, Mood::Joy);
            let bubble = inner.bubble(false, now).unwrap();
            assert_eq!(bubble.lines, ["건강 → 즐거움"]);
            assert_eq!(bubble.percent.as_deref(), Some("+5.1%"));
            assert_eq!(bubble.color, Some("red"));
        }

        state.mock.set_scenario(Scenario::ClosedNightmare);
        engine.evaluate(&state).await;
        let mut inner = state.lock();
        assert!(inner.status.asleep);
        assert_eq!(inner.status.dream, Dream::Nightmare);
        assert_eq!(inner.status.info.lines[1], "악몽 (직전 장 -3.1%)");

        inner.preview = Some(crate::state::Preview::Pose(Behavior::Drag));
        assert_eq!(inner.view().behavior, Behavior::Drag);
        drop(inner);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
