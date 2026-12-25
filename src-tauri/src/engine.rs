//! 시세를 기분과 꿈으로 바꾸는 루프 (설계서 6장).
//!
//! 0.25초마다 캐릭터별로 등락률, 기분, 꿈을 계산해 [`crate::state::Status`]에 쓴다.
//! 캐릭터의 움직임은 모른다.
//!
//! - [`Link`]: 제공자 하나와의 연결. 토스는 동시 연결 수가 정해져 있어 같은 제공자를 쓰는
//!   캐릭터가 모두 함께 쓴다. 종목별로 최신 시세만 남긴다.
//! - [`Holdings`]: 증권사 하나의 평단가 조회. 시세와 다른 증권사를 고를 수 있다.
//! - [`Track`]: 캐릭터 하나의 기분과 꿈.
//!
//! 장 운영 시간과 종가 조회는 오래 걸릴 수 있어 [`watch_market`]이 따로 맡는다.
//! [`Engine::evaluate`]는 네트워크를 기다리지 않는다.

use crate::holdings::{Checked, HoldingsWatch};
use crate::settings::{BasisMode, ColorScheme, PetConfig, Settings};
use crate::source::{self, guide, no_key, Source};
use crate::split::SplitWatch;
use crate::state::{AppState, Bubble, PetState, Status};
use chrono::{Local, Utc};
use rust_decimal::Decimal;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use stockpet_core::basis::{self, Average, Basis, Kind};
use stockpet_core::dream::{resolve, Dream, DreamBasis, DreamKeeper};
use stockpet_core::format;
use stockpet_core::mood::Mood;
use stockpet_core::quote::{quote_change, DailyClose, Market, Quote, Symbol};
use stockpet_providers::{ConnectionState, ProviderError, ProviderEvent};
use tauri::{AppHandle, Manager};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

const EVALUATE_EVERY: Duration = Duration::from_millis(250);
/// 장 정보 조회에 실패한 뒤 다시 시도할 때까지의 간격.
const RETRY: Duration = Duration::from_secs(10);
/// 다음 계산까지 쌓아 둘 수 있는 시세 수. 넘치면 제공자가 잠깐 기다린다.
const EVENT_QUEUE: usize = 4096;

/// 천천히 바뀌는 장 정보. 아직 모르는 값은 `None`.
#[derive(Clone, Default)]
struct Facts {
    open: Option<bool>,
    /// 장이 끝난 뒤에 한 번 조회한 최근 종가.
    closes: Option<Vec<DailyClose>>,
    name: Option<String>,
}

/// 제공자 하나와의 연결. 버리면 작업도 모두 멈춘다.
struct Link {
    source: Source,
    symbols: watch::Sender<Vec<Symbol>>,
    events: mpsc::Receiver<ProviderEvent>,
    latest: HashMap<Symbol, Quote>,
    connection: ConnectionState,
    /// 사용자가 조치해야 다시 받을 수 있는 이유.
    problem: Arc<OnceLock<String>>,
    problem_shown: bool,
    stop: CancellationToken,
    _stop: DropGuard,
}

/// 증권사 하나의 평단가 조회. 평단가를 쓰는 캐릭터가 있을 때만 둔다.
struct Holdings {
    watch: HoldingsWatch,
    /// 마지막으로 알린 조회 오류. 같은 내용은 한 번만 알린다.
    told: Option<String>,
}

impl Link {
    fn start(source: Source, symbols: Vec<Symbol>) -> Self {
        let (tx, events) = mpsc::channel(EVENT_QUEUE);
        let symbols = watch::Sender::new(symbols);
        let stop = CancellationToken::new();
        let problem = Arc::new(OnceLock::new());
        match source.data.clone() {
            Some(data) => {
                let (stop, problem) = (stop.clone(), problem.clone());
                let label = source.label;
                let symbols = symbols.subscribe();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = data.run(symbols, tx, stop.clone()).await {
                        let _ = problem.set(guide(label, &e)); // 먼저 알려진 이유를 남긴다
                        stop.cancel();
                    }
                });
            }
            None => {
                let _ = problem.set(no_key(source.label));
            }
        }
        Self {
            source,
            symbols,
            events,
            latest: HashMap::new(),
            connection: ConnectionState::Connecting,
            problem,
            problem_shown: false,
            _stop: stop.clone().drop_guard(),
            stop,
        }
    }

    /// 구독할 종목을 바꾼다. 빠진 종목의 시세는 버린다.
    fn subscribe(&mut self, wanted: Vec<Symbol>) {
        self.latest.retain(|symbol, _| wanted.contains(symbol));
        self.symbols.send_if_modified(|now| {
            let changed = *now != wanted;
            *now = wanted;
            changed
        });
    }

    /// 종목의 장 정보를 처음부터 조회한다.
    fn watch_facts(&self, symbol: Symbol) -> (watch::Receiver<Facts>, DropGuard) {
        let (tx, rx) = watch::channel(Facts::default());
        let stop = self.stop.child_token();
        let guard = stop.clone().drop_guard();
        let (source, problem, all) = (self.source.clone(), self.problem.clone(), self.stop.clone());
        let label = source.label;
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                Err(e) = watch_market(source, symbol, tx) => {
                    let _ = problem.set(guide(label, &e));
                    all.cancel();
                }
            }
        });
        (rx, guard)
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

/// 캐릭터 하나의 계산 상태.
struct Track {
    provider: String,
    facts: Option<(watch::Receiver<Facts>, DropGuard)>,
    /// 지난 계산에 쓴 평단가. 바뀌면 꿈을 다시 정한다.
    average: Average,
    mood: Mood,
    /// 처음 정한 기분은 "바뀐 것"이 아니므로 알리지 않는다.
    mood_known: bool,
    open: bool,
    dream: DreamKeeper,
}

impl Track {
    fn new(provider: &str) -> Self {
        Self {
            provider: provider.into(),
            facts: None,
            average: Average::Unknown,
            mood: Mood::Calm,
            mood_known: false,
            open: true,
            dream: DreamKeeper::default(),
        }
    }
}

struct Engine {
    links: HashMap<String, Link>,
    holdings: HashMap<(String, Market), Holdings>,
    tracks: HashMap<String, Track>,
    split: SplitWatch,
}

pub async fn run(app: AppHandle) {
    let state = app.state::<AppState>();
    let mut engine = Engine::new(&state);
    let mut tick = tokio::time::interval(EVALUATE_EVERY);
    loop {
        tick.tick().await;
        engine.evaluate(&state);
    }
}

/// 이 종목을 쓰는 캐릭터마다 알린다.
fn notify(state: &AppState, provider: &str, symbol: &Symbol, text: &str) {
    let mut inner = state.lock();
    let ids: Vec<String> = inner
        .settings
        .pets
        .iter()
        .filter(|p| inner.brokers.resolve(&p.quote_provider) == provider && p.symbol() == *symbol)
        .map(|p| p.id.clone())
        .collect();
    for id in ids {
        if let Some(pet) = inner.pet(&id) {
            pet.notify(Bubble::text(text), 10);
        }
    }
}

impl Engine {
    fn new(state: &AppState) -> Self {
        Self {
            links: HashMap::new(),
            holdings: HashMap::new(),
            tracks: HashMap::new(),
            split: SplitWatch::load(&state.dirs.settings),
        }
    }

    fn evaluate(&mut self, state: &AppState) {
        let (mut settings, resets, brokers) = {
            let mut inner = state.lock();
            if std::mem::take(&mut inner.restart_brokers) {
                self.links.retain(|name, _| name == "mock");
                self.holdings.retain(|(name, _), _| name == "mock");
                self.tracks.retain(|_, track| track.provider == "mock");
            }
            let taken = |p: &mut PetState| (p.id.clone(), std::mem::take(&mut p.reset));
            let resets: HashMap<String, bool> = inner.pets.iter_mut().map(taken).collect();
            (inner.settings.clone(), resets, inner.brokers.clone())
        };
        settings.pets.iter_mut().for_each(|p| brokers.route(p));
        self.links
            .retain(|name, _| settings.pets.iter().any(|p| p.quote_provider == *name));
        self.tracks
            .retain(|id, _| settings.pets.iter().any(|p| p.id == *id));

        for pet in &settings.pets {
            let name = &pet.quote_provider;
            if self.links.contains_key(name) {
                continue;
            }
            let source = source::select(name, &settings, &state.mock, &brokers);
            let link = Link::start(source, symbols_of(&settings, name));
            self.links.insert(name.clone(), link);
        }
        self.holdings
            .retain(|(name, market), _| needs_holdings(&settings, name, *market));
        for pet in &settings.pets {
            let key = (pet.holdings_provider().to_owned(), pet.market);
            if needs_holdings(&settings, &key.0, key.1) && !self.holdings.contains_key(&key) {
                let source = source::select(&key.0, &settings, &state.mock, &brokers);
                let refresh = state.refresh_holdings.subscribe();
                let watch = HoldingsWatch::start(source, pet.market, refresh);
                self.holdings.insert(key, Holdings { watch, told: None });
            }
        }
        for (name, link) in &mut self.links {
            link.subscribe(symbols_of(&settings, name));
            while let Ok(event) = link.events.try_recv() {
                on_event(link, name, &mut self.split, state, event);
            }
        }
        for pet in &settings.pets {
            let Some(link) = self.links.get_mut(&pet.quote_provider) else {
                continue;
            };
            let track = self
                .tracks
                .entry(pet.id.clone())
                .or_insert_with(|| Track::new(&pet.quote_provider));
            if track.provider != pet.quote_provider {
                *track = Track::new(&pet.quote_provider);
            }
            if resets.get(&pet.id) == Some(&true) || track.facts.is_none() {
                track.facts = Some(link.watch_facts(pet.symbol()));
                track.mood = Mood::Calm;
                track.mood_known = false;
                track.dream.reset();
            }
            let holdings = self
                .holdings
                .get_mut(&(pet.holdings_provider().to_owned(), pet.market));
            track.evaluate(state, &settings, pet, link, holdings);
        }
    }
}

/// 이 제공자에서 받을 종목. 여러 캐릭터가 같은 종목을 써도 한 번만 넣는다.
fn symbols_of(settings: &Settings, provider: &str) -> Vec<Symbol> {
    let mut out: Vec<Symbol> = Vec::new();
    for pet in settings
        .pets
        .iter()
        .filter(|p| p.quote_provider == provider)
    {
        let symbol = pet.symbol();
        if !out.contains(&symbol) {
            out.push(symbol);
        }
    }
    out
}

/// 이 제공자에서 이 시장의 평단가를 쓰는 캐릭터가 있는지.
fn needs_holdings(settings: &Settings, provider: &str, market: Market) -> bool {
    let always = settings.dream.basis == DreamBasis::Average;
    let mut pets = settings.pets.iter();
    pets.any(|p| {
        p.holdings_provider() == provider
            && p.market == market
            && (always || p.basis.mode == BasisMode::Average)
    })
}

fn on_event(
    link: &mut Link,
    provider: &str,
    split: &mut SplitWatch,
    state: &AppState,
    event: ProviderEvent,
) {
    match event {
        ProviderEvent::Quote(quote) => {
            // 시각이 더 최신인 값만 반영한다.
            let old = link.latest.get(&quote.symbol);
            if old.is_some_and(|old| old.at > quote.at) {
                return;
            }
            if !link.source.is_mock && split.check(&quote) {
                let text = "액면분할이나 병합이 있었는지 확인하고 시작가를 수정하세요";
                notify(state, provider, &quote.symbol, text);
            }
            link.latest.insert(quote.symbol.clone(), quote);
        }
        ProviderEvent::State(connection) => link.connection = connection,
        ProviderEvent::Rejected(symbol) => {
            let text = format!("종목 코드를 확인하세요: {}", symbol.code);
            notify(state, provider, &symbol, &text);
        }
    }
}

impl Track {
    fn evaluate(
        &mut self,
        state: &AppState,
        settings: &Settings,
        pet: &PetConfig,
        link: &mut Link,
        holdings: Option<&mut Holdings>,
    ) {
        let symbol = pet.symbol();
        let mut notices: Vec<String> = Vec::new();
        if let Some(problem) = link.problem.get() {
            link.connection = ConnectionState::ActionRequired;
            if !std::mem::replace(&mut link.problem_shown, true) {
                notices.push(problem.clone());
            }
        }

        let use_average = pet.basis.mode == BasisMode::Average;
        let checked = holdings
            .as_ref()
            .map(|h| h.watch.checked.borrow().clone())
            .unwrap_or_default();
        let average = checked.average(&symbol);
        if self.average != average {
            self.dream.reset();
            if use_average && average == Average::NotHeld {
                let market = match pet.market {
                    Market::Kr => "국내",
                    Market::Us => "미국",
                };
                notices.push(format!(
                    "{market} 보유 종목에 {}이(가) 없어 시작가를 기준으로 합니다",
                    pet.symbol
                ));
            }
            self.average = average;
        }
        if let Some(holdings) = holdings.filter(|h| h.told != checked.error) {
            if self.average == Average::Unknown {
                notices.extend(checked.error.clone());
            }
            holdings.told = checked.error.clone();
        }
        let start = (pet.basis.start_price, pet.basis.currency.as_str());
        let basis = basis::choose(use_average, start, &self.average);

        let facts = self.facts.as_ref().map(|(facts, _)| facts.borrow().clone());
        let facts = facts.unwrap_or_default();
        // 조회에 실패하면 직전 판단을 유지한다.
        self.open = facts.open.unwrap_or(self.open);
        if self.open {
            self.dream.reset();
        } else if self.dream.get().is_none() {
            if let Some(closes) = &facts.closes {
                let average = match &self.average {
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

        let quote = link.latest.get(&symbol);
        let change = quote
            .zip(basis)
            .map(|(q, b)| quote_change(q, b.price, b.currency));
        let before = self.mood;
        if let Some(Ok(change)) = change {
            self.mood = settings.mood.next(self.mood, change);
        }
        let basis = basis_line(settings, basis, &checked);
        let info = self.info(settings, pet, link, facts.name.as_deref(), basis, change);

        let mut inner = state.lock();
        let Some(target) = inner.pet(&pet.id) else {
            return;
        };
        for text in notices {
            target.notify(Bubble::text(text), 10);
        }
        if target.reset {
            return; // 계산하는 동안 설정이 바뀌었다. 다음 차례에 다시 계산한다.
        }
        if let Some(Ok(change)) = change {
            let changed = self.mood_known && self.mood != before;
            if changed && self.open && target.preview.is_none() {
                target.announce(announcement(settings, before, self.mood, change));
            }
            self.mood_known = true;
        }
        target.status = Status {
            mood: self.mood,
            dream: self.dream.get().map_or(Dream::Plain, |d| d.dream),
            asleep: !self.open,
            confused: matches!(
                link.connection,
                ConnectionState::Reconnecting | ConnectionState::ActionRequired
            ),
            info,
            price: quote.map(|q| (symbol, q.price)),
        };
    }

    /// 마우스를 올렸을 때 보여 줄 내용 (설계서 8장 "조작").
    fn info(
        &self,
        settings: &Settings,
        pet: &PetConfig,
        link: &Link,
        name: Option<&str>,
        basis: Option<String>,
        change: Option<Result<Decimal, &str>>,
    ) -> Bubble {
        let title = name.map_or(pet.symbol.clone(), |n| format!("{n} {}", pet.symbol));
        let mut lines = vec![format!("{title} ({})", link.source.label)];
        lines.extend(link.problem.get().cloned());
        if !self.open {
            lines.push(match self.dream.get() {
                Some(d) => {
                    let change = format::percent(d.change);
                    format!("{} ({} {change})", d.dream.label(), d.source.label())
                }
                None => Dream::Plain.label().into(),
            });
        }
        let Some(quote) = link.latest.get(&pet.symbol()) else {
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
        let delayed = if link.connection == ConnectionState::Live {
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
fn announcement(settings: &Settings, before: Mood, after: Mood, change: Decimal) -> Bubble {
    Bubble {
        lines: vec![format!("{} → {}", before.label(), after.label())],
        percent: Some(format::percent(change)),
        color: Some(color(settings.ui.color_scheme, change)),
    }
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
    use crate::source::Brokers;
    use crate::state::{Images, Preview};
    use stockpet_core::behavior::Behavior;
    use stockpet_core::quote::Market;
    use stockpet_providers::mock::Scenario;

    fn start(name: &str) -> (std::path::PathBuf, AppState, Engine) {
        let dir = test_dir(name);
        let dirs = Dirs {
            home: dir.clone(),
            settings: dir.clone(),
        };
        let state = AppState::load(dirs, Brokers::default());
        let engine = Engine::new(&state);
        (dir, state, engine)
    }

    /// 조회는 다른 작업이 하므로 `done`이 참이 될 때까지 계산을 되풀이한다.
    fn evaluate_until(engine: &mut Engine, state: &AppState, done: impl Fn(&Status) -> bool) {
        for _ in 0..100 {
            engine.evaluate(state);
            if done(&state.lock().pets[0].status) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("상태가 바뀌지 않음: {:?}", state.lock().pets[0].status.info);
    }

    /// 모의 시세 대신 시험이 정한 시세만 받게 한다.
    fn take_over(engine: &mut Engine) -> mpsc::Sender<ProviderEvent> {
        let (tx, rx) = mpsc::channel(16);
        let link = engine.links.get_mut("mock").unwrap();
        link.events = rx;
        link.latest.clear();
        link.connection = ConnectionState::Live;
        tx
    }

    fn quote(symbol: Symbol, price: i64, secs: i64) -> ProviderEvent {
        ProviderEvent::Quote(Quote {
            currency: symbol.market.currency().into(),
            symbol,
            price: Decimal::from(price),
            at: chrono::DateTime::from_timestamp(secs, 0).unwrap(),
        })
    }

    /// 시세 → 기분, 장 마감 → 꿈까지 한 번에 확인한다.
    #[test]
    fn quotes_become_moods_and_dreams() {
        let (dir, state, mut engine) = start("engine");
        let samsung = Settings::default().pets[0].symbol();
        let now = std::time::Instant::now();
        engine.evaluate(&state);
        let tx = take_over(&mut engine);
        engine.tracks.clear();

        tx.try_send(quote(samsung.clone(), 71_000, 10)).unwrap();
        engine.evaluate(&state);
        assert_eq!(state.lock().pets[0].status.mood, Mood::Healthy);
        let first = state.lock().bubble(None, &[], now);
        assert!(first.is_none(), "첫 기분은 알리지 않음");

        tx.try_send(quote(samsung.clone(), 50_000, 9)).unwrap(); // 늦게 도착한 옛 시세
        engine.evaluate(&state);
        assert_eq!(state.lock().pets[0].status.mood, Mood::Healthy);
        tx.try_send(quote(samsung, 73_570, 11)).unwrap();
        engine.evaluate(&state);
        {
            let mut inner = state.lock();
            assert_eq!(inner.pets[0].status.mood, Mood::Joy);
            let (id, bubble) = inner.bubble(None, &[], now).unwrap();
            assert_eq!(id, "pet-1");
            assert_eq!(bubble.lines, ["건강 → 즐거움"]);
            assert_eq!(bubble.percent.as_deref(), Some("+5.1%"));
            assert_eq!(bubble.color, Some("red"));
        }

        state.mock.set_scenario(Scenario::ClosedNightmare);
        state.lock().pets[0].reset = true;
        evaluate_until(&mut engine, &state, |s| s.dream == Dream::Nightmare);
        let mut inner = state.lock();
        let pet = &mut inner.pets[0];
        assert!(pet.status.asleep);
        assert_eq!(pet.status.info.lines[1], "악몽 (직전 장 -3.1%)");
        pet.preview = Some(Preview::Pose(Behavior::Drag));
        assert_eq!(pet.view().behavior, Behavior::Drag);

        // 평단가 기준으로 바꾸면 조회한 뒤 꿈의 기준도 평단가로 바뀐다.
        pet.reset = true;
        inner.settings.pets[0].basis.mode = BasisMode::Average;
        drop(inner);
        evaluate_until(&mut engine, &state, |s| {
            let lines = &s.info.lines;
            lines[1] == "악몽 (평단가 대비 -3.1%)" && lines[3].starts_with("평단가 70,000")
        });

        // 키 없이 토스로 바꾸면 모의 가격을 버리고 안내한다.
        state.lock().settings.pets[0].quote_provider = "toss".into();
        engine.evaluate(&state);
        let inner = state.lock();
        let status = &inner.pets[0].status;
        assert!(status.price.is_none());
        assert!(status.confused);
        assert_eq!(status.info.lines[0], "005930 (토스증권)");
        assert!(status.info.lines[1].contains("토스증권 키를 연결하세요"));
        drop(inner);

        // 평단가만 다른 증권사로 바꿔도 시세 연결은 그대로 둔다.
        state.lock().settings.pets[0].basis.holdings_provider = Some("kb".into());
        engine.evaluate(&state);
        assert_eq!(engine.links.keys().collect::<Vec<_>>(), ["toss"]);
        let holdings = &engine.holdings[&("kb".into(), Market::Kr)];
        assert!(holdings
            .told
            .as_ref()
            .unwrap()
            .contains("KB증권 키를 연결하세요"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 캐릭터마다 자기 종목으로 기분을 정하고, 알림은 말풍선 하나로 차례대로 보여 준다.
    #[test]
    fn each_pet_follows_its_own_symbol() {
        let (dir, state, mut engine) = start("pets");
        let mut settings = Settings::default();
        let mut apple = settings.pets[0].clone();
        apple.id = "pet-2".into();
        apple.market = Market::Us;
        apple.symbol = "AAPL".into();
        apple.basis.start_price = Decimal::from(200);
        apple.basis.currency = "USD".into();
        settings.pets.push(apple);
        settings.validate().unwrap();
        state.mock.set_symbols(&settings.mock_symbols());
        state.lock().apply(settings.clone(), &Images::new());
        let symbols: Vec<Symbol> = settings.pets.iter().map(PetConfig::symbol).collect();

        engine.evaluate(&state);
        assert_eq!(engine.links.len(), 1, "같은 제공자는 연결 하나를 함께 쓴다");
        let tx = take_over(&mut engine);
        engine.tracks.clear();
        for (at, prices) in [(1, [70_000, 200]), (2, [80_000, 170])] {
            for (symbol, price) in symbols.iter().zip(prices) {
                tx.try_send(quote(symbol.clone(), price, at)).unwrap();
            }
            engine.evaluate(&state);
        }
        let mut inner = state.lock();
        let moods: Vec<Mood> = inner.pets.iter().map(|p| p.status.mood).collect();
        assert_eq!(moods, [Mood::Frenzy, Mood::Patient]);

        let now = std::time::Instant::now();
        let who = |b: Option<(String, Bubble)>| b.map(|(id, _)| id);
        let later = now + Duration::from_secs(4);
        assert_eq!(who(inner.bubble(None, &["pet-1"], now)).unwrap(), "pet-2");
        assert_eq!(who(inner.bubble(Some("pet-1"), &[], now)).unwrap(), "pet-1");
        assert_eq!(who(inner.bubble(None, &[], later)), None, "3초 뒤에 끝난다");

        // 하나를 없애도 남은 캐릭터는 그대로 이어진다.
        settings.pets.remove(0);
        inner.apply(settings, &Images::new());
        assert_eq!(inner.pets.len(), 1);
        assert_eq!(inner.pets[0].status.mood, Mood::Patient);
        assert!(!inner.pets[0].reset);
        drop(inner);
        engine.evaluate(&state);
        assert_eq!(engine.tracks.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
