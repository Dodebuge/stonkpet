//! 시세를 기분과 꿈으로 바꾸는 루프 (설계서 6장).
//!
//! 제공자가 보낸 시세 중 최신값만 남기고 0.25초마다 등락률, 기분, 꿈을 계산해
//! [`crate::state::Status`]에 쓴다. 캐릭터의 움직임은 모른다.
//!
//! 장 운영 시간과 종가 조회는 오래 걸릴 수 있어 [`watch_market`]이 따로 맡는다.
//! [`Engine::evaluate`]는 네트워크를 기다리지 않는다.

use crate::holdings::{Checked, HoldingsWatch};
use crate::settings::{BasisMode, ColorScheme, Settings};
use crate::source::{guide, Source};
use crate::split::SplitWatch;
use crate::state::{AppState, Bubble, Inner, Status};
use chrono::{Local, Utc};
use rust_decimal::Decimal;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use stockpet_core::basis::{self, Average, Basis, Kind};
use stockpet_core::dream::{resolve, Dream, DreamBasis, DreamKeeper};
use stockpet_core::format;
use stockpet_core::mood::Mood;
use stockpet_core::quote::{quote_change, DailyClose, Quote, Symbol};
use stockpet_providers::{ConnectionState, ProviderError, ProviderEvent};
use tauri::{AppHandle, Manager};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

const EVALUATE_EVERY: Duration = Duration::from_millis(250);
/// 장 정보 조회에 실패한 뒤 다시 시도할 때까지의 간격.
const RETRY: Duration = Duration::from_secs(10);

/// 천천히 바뀌는 장 정보. 아직 모르는 값은 `None`.
#[derive(Clone, Default)]
struct Facts {
    open: Option<bool>,
    /// 장이 끝난 뒤에 한 번 조회한 최근 종가.
    closes: Option<Vec<DailyClose>>,
    name: Option<String>,
}

/// 제공자 하나를 쓰는 동안의 연결. 버리면 작업도 모두 멈춘다.
struct Session {
    source: Source,
    events: mpsc::Receiver<ProviderEvent>,
    facts: watch::Receiver<Facts>,
    /// 사용자가 조치해야 다시 받을 수 있는 이유.
    problem: Arc<OnceLock<String>>,
    problem_shown: bool,
    stop: CancellationToken,
    _stop: DropGuard,
    _stop_facts: Option<DropGuard>,
}

impl Session {
    fn start(source: Source, symbols: watch::Receiver<Vec<Symbol>>) -> Self {
        let (tx, events) = mpsc::channel(256);
        let stop = CancellationToken::new();
        let problem = Arc::new(OnceLock::new());
        match source.data.clone() {
            Some(data) => {
                let (stop, problem) = (stop.clone(), problem.clone());
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = data.run(symbols, tx, stop.clone()).await {
                        let _ = problem.set(guide(&e)); // 먼저 알려진 이유를 남긴다
                        stop.cancel();
                    }
                });
            }
            None => {
                let _ = problem.set("설정의 증권사에서 토스증권 키를 연결하세요".into());
            }
        }
        Self {
            source,
            events,
            facts: watch::channel(Facts::default()).1,
            problem,
            problem_shown: false,
            _stop: stop.clone().drop_guard(),
            stop,
            _stop_facts: None,
        }
    }

    /// 장 정보를 처음부터 다시 조회한다.
    fn restart_facts(&mut self, symbol: Symbol) {
        let (tx, rx) = watch::channel(Facts::default());
        let stop = self.stop.child_token();
        self.facts = rx;
        self._stop_facts = Some(stop.clone().drop_guard());
        let (source, problem, all) = (self.source.clone(), self.problem.clone(), self.stop.clone());
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                Err(e) = watch_market(source, symbol, tx) => {
                    let _ = problem.set(guide(&e));
                    all.cancel();
                }
            }
        });
    }
}

/// 장 운영 여부를 살피고, 장이 끝나면 종가를 한 번 조회한다. 사용자가 조치해야 하는
/// 오류만 돌려주고 나머지는 [`RETRY`] 간격으로 다시 시도한다.
async fn watch_market(
    source: Source,
    symbol: Symbol,
    out: watch::Sender<Facts>,
) -> Result<(), ProviderError> {
    let Some(data) = source.data else {
        return Ok(());
    };
    let mut facts = Facts::default();
    let mut next_closes = Instant::now();
    let mut next_name = Some(Instant::now());
    loop {
        let mut wait = EVALUATE_EVERY;
        match retryable(data.is_open(symbol.market, Utc::now()).await)? {
            Some(open) => {
                facts.open = Some(open);
                if open {
                    facts.closes = None;
                }
                out.send_replace(facts.clone());
            }
            None => wait = RETRY,
        }
        if facts.open == Some(false) && facts.closes.is_none() && next_closes <= Instant::now() {
            facts.closes = retryable(data.recent_closes(&symbol, 2).await)?;
            next_closes = Instant::now() + RETRY;
            out.send_replace(facts.clone());
        }
        if next_name.is_some_and(|at| at <= Instant::now()) {
            match retryable(data.name(&symbol).await)? {
                Some(name) => {
                    facts.name = name;
                    next_name = None;
                    out.send_replace(facts.clone());
                }
                None => next_name = Some(Instant::now() + RETRY),
            }
        }
        tokio::time::sleep(wait).await;
    }
}

fn retryable<T>(result: Result<T, ProviderError>) -> Result<Option<T>, ProviderError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e @ (ProviderError::Unauthorized | ProviderError::Forbidden)) => Err(e),
        Err(_) => Ok(None),
    }
}

struct Engine {
    session: Session,
    source: watch::Receiver<Source>,
    split: SplitWatch,
    /// 평단가를 쓸 때만 조회한다.
    holdings: Option<HoldingsWatch>,
    /// 지난 계산에 쓴 평단가. 바뀌면 꿈을 다시 정한다.
    average: Average,
    /// 평단가에 관해 마지막으로 알린 문구. 같은 내용은 한 번만 알린다.
    average_notice: Option<String>,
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
    let mut engine = Engine::new(&state);
    let mut tick = tokio::time::interval(EVALUATE_EVERY);
    loop {
        tokio::select! {
            Some(event) = engine.session.events.recv() => engine.on_event(&state, event),
            _ = tick.tick() => engine.evaluate(&state),
        }
    }
}

impl Engine {
    fn new(state: &AppState) -> Self {
        let mut source = state.source.subscribe();
        let current = source.borrow_and_update().clone();
        state.lock().reset = true; // 첫 계산에서 장 정보 조회를 시작한다
        Self {
            session: Session::start(current, state.symbols.subscribe()),
            source,
            split: SplitWatch::load(&state.dirs.settings),
            holdings: None,
            average: Average::Unknown,
            average_notice: None,
            mood: Mood::Calm,
            mood_known: false,
            latest: None,
            connection: ConnectionState::Connecting,
            open: true,
            dream: DreamKeeper::default(),
        }
    }

    fn on_event(&mut self, state: &AppState, event: ProviderEvent) {
        match event {
            ProviderEvent::Quote(quote) => {
                // 같은 종목이면 시각이 더 최신인 값만 반영한다.
                let stale = self
                    .latest
                    .as_ref()
                    .is_some_and(|old| old.symbol == quote.symbol && old.at > quote.at);
                if !stale {
                    if !self.session.source.is_mock && self.split.check(&quote) {
                        let text = "액면분할이나 병합이 있었는지 확인하고 시작가를 수정하세요";
                        state.lock().notify(Bubble::text(text), 10);
                    }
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

    fn evaluate(&mut self, state: &AppState) {
        // 설정과 제공자는 같은 잠금 안에서 바뀌므로 함께 읽는다.
        let (settings, reset, new_source) = {
            let mut inner = state.lock();
            let changed = self.source.has_changed().unwrap_or(false);
            let source = changed.then(|| self.source.borrow_and_update().clone());
            let reset = std::mem::take(&mut inner.reset);
            (inner.settings.clone(), reset, source)
        };
        let Some((pet, _)) = settings.active() else {
            return;
        };
        let symbol = pet.symbol();
        if let Some(source) = new_source {
            self.session = Session::start(source, state.symbols.subscribe());
            self.holdings = None;
            self.latest = None; // 다른 제공자의 가격을 이어 쓰지 않는다
            self.connection = ConnectionState::Connecting;
        }
        if reset {
            self.session.restart_facts(symbol.clone());
            self.mood = Mood::Calm;
            self.mood_known = false;
            self.dream.reset();
        }
        self.latest.take_if(|q| q.symbol != symbol);

        if let Some(problem) = self.session.problem.get() {
            self.connection = ConnectionState::ActionRequired;
            if !std::mem::replace(&mut self.session.problem_shown, true) {
                state.lock().notify(Bubble::text(problem), 10);
            }
        }

        let use_average = pet.basis.mode == BasisMode::Average;
        let checked = self.check_average(state, &settings, &symbol);
        let start = (pet.basis.start_price, pet.basis.currency.as_str());
        let basis = basis::choose(use_average, start, &checked.average);

        let facts = self.session.facts.borrow().clone();
        // 조회에 실패하면 직전 판단을 유지한다.
        self.open = facts.open.unwrap_or(self.open);
        if self.open {
            self.dream.reset();
        } else if self.dream.get().is_none() {
            if let Some(closes) = &facts.closes {
                let average = match &checked.average {
                    Average::Held { price, currency } if currency == pet.market.currency() => {
                        Some(*price)
                    }
                    _ => None,
                };
                self.dream.decide(resolve(
                    settings.dream.basis,
                    use_average,
                    closes,
                    average,
                    settings.dream.threshold,
                ));
            }
        }

        let change = self
            .latest
            .as_ref()
            .zip(basis)
            .map(|(q, b)| quote_change(q, b.price, b.currency));
        let before = self.mood;
        if let Some(Ok(change)) = change {
            self.mood = settings.mood.next(self.mood, change);
        }
        let basis = basis_line(&settings, basis, &checked);
        let info = self.info(&settings, facts.name.as_deref(), basis, change);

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

    /// 필요할 때만 평단가를 조회하고, 지금까지 아는 값을 돌려준다.
    fn check_average(&mut self, state: &AppState, settings: &Settings, symbol: &Symbol) -> Checked {
        let mode = settings.active().map(|(pet, _)| pet.basis.mode);
        let basis_uses = mode == Some(BasisMode::Average);
        let wanted = basis_uses || settings.dream.basis == DreamBasis::Average;
        self.holdings
            .take_if(|watch| !wanted || watch.symbol != *symbol);
        if wanted && self.holdings.is_none() {
            let refresh = state.refresh_holdings.clone();
            self.holdings = self
                .session
                .source
                .holdings
                .clone()
                .map(|provider| HoldingsWatch::start(provider, symbol.clone(), refresh));
        }
        let checked = self
            .holdings
            .as_ref()
            .map(|watch| watch.checked.borrow().clone())
            .unwrap_or_default();
        if self.average != checked.average {
            self.average = checked.average.clone();
            self.dream.reset();
        }
        let notice = match &checked.average {
            Average::NotHeld if basis_uses => {
                Some("보유하지 않은 종목이라 시작가를 기준으로 합니다".into())
            }
            Average::Unknown => checked.error.clone(),
            _ => None,
        };
        if notice != self.average_notice {
            if let Some(text) = &notice {
                state.lock().notify(Bubble::text(text), 10);
            }
            self.average_notice = notice;
        }
        checked
    }

    /// 마우스를 올렸을 때 보여 줄 내용 (설계서 8장 "조작").
    fn info(
        &self,
        settings: &Settings,
        name: Option<&str>,
        basis: Option<String>,
        change: Option<Result<Decimal, &str>>,
    ) -> Bubble {
        let Some((pet, _)) = settings.active() else {
            return Bubble::default();
        };
        let title = name.map_or(pet.symbol.clone(), |n| format!("{n} {}", pet.symbol));
        let mut lines = vec![format!("{title} ({})", self.session.source.label)];
        lines.extend(self.session.problem.get().cloned());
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
            lines.push(format!(
                "현재가 {}",
                format::price(quote.price, &quote.currency)
            ));
        }
        lines.extend(basis);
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

/// 기준가와 방식. 가격을 숨기면 방식만 보여 준다.
fn basis_line(settings: &Settings, basis: Option<Basis>, checked: &Checked) -> Option<String> {
    let Some(basis) = basis else {
        let reason = checked.error.clone();
        return Some(reason.unwrap_or_else(|| "평단가를 조회하는 중".into()));
    };
    let price = if settings.ui.hide_prices {
        String::new()
    } else {
        format!(" {}", format::price(basis.price, basis.currency))
    };
    match basis.kind {
        Kind::Start => (!settings.ui.hide_prices).then(|| format!("시작가{price}")),
        Kind::NotHeld => Some(format!("시작가{price} (미보유)")),
        Kind::Average => {
            let at = checked.at.map(|t| t.with_timezone(&Local).format("%H:%M"));
            let at = at.map(|t| format!(" ({t} 조회)")).unwrap_or_default();
            let failed = if checked.error.is_some() {
                " · 새로 조회하지 못함"
            } else {
                ""
            };
            Some(format!("평단가{price}{at}{failed}"))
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
    #[test]
    fn quotes_become_moods_and_dreams() {
        let dir = test_dir("engine");
        let dirs = Dirs {
            home: dir.clone(),
            settings: dir.clone(),
        };
        let state = AppState::load(dirs, None);
        let mut engine = Engine::new(&state);
        engine.connection = ConnectionState::Live;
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
        engine.evaluate(&state);
        assert_eq!(state.lock().status.mood, Mood::Healthy);
        assert!(
            state.lock().bubble(false, now).is_none(),
            "첫 기분은 알리지 않음"
        );

        engine.on_event(&state, quote(50_000, 9)); // 늦게 도착한 옛 시세
        engine.on_event(&state, quote(73_570, 11));
        engine.evaluate(&state);
        {
            let inner = state.lock();
            assert_eq!(inner.status.mood, Mood::Joy);
            let bubble = inner.bubble(false, now).unwrap();
            assert_eq!(bubble.lines, ["건강 → 즐거움"]);
            assert_eq!(bubble.percent.as_deref(), Some("+5.1%"));
            assert_eq!(bubble.color, Some("red"));
        }

        state.mock.set_scenario(Scenario::ClosedNightmare);
        state.lock().reset = true;
        // 장 정보는 다른 작업이 조회하므로 도착할 때까지 기다린다.
        for _ in 0..100 {
            engine.evaluate(&state);
            if state.lock().status.dream == Dream::Nightmare {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut inner = state.lock();
        assert!(inner.status.asleep);
        assert_eq!(inner.status.dream, Dream::Nightmare);
        assert_eq!(inner.status.info.lines[1], "악몽 (직전 장 -3.1%)");

        inner.preview = Some(crate::state::Preview::Pose(Behavior::Drag));
        assert_eq!(inner.view().behavior, Behavior::Drag);

        // 평단가 기준으로 바꾸면 조회한 뒤 꿈의 기준도 평단가로 바뀐다.
        inner.settings.pets[0].basis.mode = BasisMode::Average;
        inner.reset = true;
        drop(inner);
        for _ in 0..100 {
            engine.evaluate(&state);
            let lines = state.lock().status.info.lines.clone();
            if lines[1].contains("평단가 대비") && lines[3].starts_with("평단가 70,000") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut inner = state.lock();
        let lines = &inner.status.info.lines;
        assert_eq!(lines[1], "악몽 (평단가 대비 -3.1%)");
        assert!(lines[3].starts_with("평단가 70,000"), "{lines:?}");

        // 키 없이 토스로 바꾸면 모의 가격을 버리고 안내한다.
        inner.settings.pets[0].quote_provider = "toss".into();
        state.restart_source(&mut inner);
        drop(inner);
        engine.evaluate(&state);
        let inner = state.lock();
        assert!(inner.status.price.is_none());
        assert!(inner.status.confused);
        assert_eq!(inner.status.info.lines[0], "005930 (토스증권)");
        assert!(inner.status.info.lines[1].contains("키를 연결하세요"));
        drop(inner);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
