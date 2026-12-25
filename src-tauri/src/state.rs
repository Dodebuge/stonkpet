//! 스레드와 창이 함께 쓰는 앱 상태.
//!
//! 엔진([`crate::engine`])이 [`Status`]를 쓰고, 이동 루프([`crate::motion_loop`])가 그것을
//! 읽어 캐릭터를 움직인다. 웹뷰에는 [`View`]와 [`Bubble`]만 보낸다.
//!
//! 잠금 규칙: [`AppState::lock`]을 쥔 채로 창의 크기나 위치를 조회하지 않는다. 조회는 메인
//! 스레드의 응답을 기다리므로, 메인 스레드의 명령이 같은 잠금을 기다리면 멈춘다.

use crate::images::{CharacterSet, Dirs, Resolved};
use crate::platform;
use crate::settings::{Placement, Settings};
use crate::source::{self, Source};
use rust_decimal::Decimal;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::{Duration, Instant};
use stockpet_core::behavior::Behavior;
use stockpet_core::dream::Dream;
use stockpet_core::mood::Mood;
use stockpet_core::motion::{Env, Pet};
use stockpet_core::quote::Symbol;
use stockpet_providers::mock::{MockProvider, Scenario};
use stockpet_providers::toss::{Credentials, TossClient};
use tokio::sync::{watch, Notify};

/// 말풍선에 표시할 내용. 모두 서식을 맞춘 문자열이다.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Bubble {
    pub lines: Vec<String>,
    pub percent: Option<String>,
    pub color: Option<&'static str>,
}

impl Bubble {
    pub fn text(line: impl Into<String>) -> Self {
        Self {
            lines: vec![line.into()],
            ..Self::default()
        }
    }
}

/// 캐릭터 창이 그릴 내용. 바뀔 때만 보낸다.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub behavior: Behavior,
    pub mood: Mood,
    pub dream: Dream,
    /// 내장 임시 그림에 함께 표시할 이름.
    pub label: &'static str,
    /// 왼쪽을 보도록 뒤집는다.
    pub flip: bool,
    /// 비어 있으면 내장 임시 그림을 쓴다.
    pub frames: Vec<String>,
    pub delays: Vec<u32>,
    /// 한 번만 재생하고 마지막 장에서 멈춘다.
    pub once: bool,
    pub bob: bool,
    pub balloon: bool,
}

/// 우클릭 메뉴의 "기분 미리보기".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preview {
    Mood(Mood),
    Sleep(Dream),
    Pose(Behavior),
}

/// 엔진이 0.25초마다 계산한 결과.
pub struct Status {
    pub mood: Mood,
    pub dream: Dream,
    pub asleep: bool,
    pub confused: bool,
    /// 마우스를 올렸을 때 보여 줄 내용.
    pub info: Bubble,
    /// 마지막 시세. 설정 화면의 "현재가로 채우기"가 쓴다.
    pub price: Option<(Symbol, Decimal)>,
}

pub struct Inner {
    pub settings: Settings,
    pub status: Status,
    /// 종목, 기준, 시나리오가 바뀌어 기분과 꿈을 처음부터 다시 정해야 함.
    pub reset: bool,
    pub pet: Pet,
    pub preview: Option<Preview>,
    /// 방해 금지: 항상 클릭을 통과시킨다.
    pub do_not_disturb: bool,
    pub images: CharacterSet,
    /// 설정 화면에서 확인 중인 이미지.
    pub draft: CharacterSet,
    /// 토스 연결. 유효한 토큰이 하나뿐이므로 앱 전체가 이것만 쓴다.
    pub toss: Option<Arc<TossClient>>,
    notice: Option<(Bubble, Instant)>,
    /// 말풍선 창이 준비되면 보여 줄 시작 알림.
    pub startup: Vec<String>,
}

pub struct AppState {
    inner: Mutex<Inner>,
    pub mock: Arc<MockProvider>,
    /// 지금 쓰는 시세 제공자. `inner`를 잠근 채로만 바꿔 설정과 어긋나지 않게 한다.
    pub source: watch::Sender<Source>,
    pub symbols: watch::Sender<Vec<Symbol>>,
    /// 평단가를 지금 다시 조회하게 한다.
    pub refresh_holdings: Arc<Notify>,
    pub dirs: Dirs,
    pub settings_path: PathBuf,
    /// 쉬고 있는 이동 루프를 깨울 때 쓴다.
    pub motion_thread: OnceLock<Thread>,
}

impl AppState {
    /// 설정과 이미지를 읽어 처음 상태를 만든다. 문제가 있으면 시작 알림에 담는다.
    pub fn load(dirs: Dirs, toss: Option<Credentials>) -> Self {
        let settings_path = dirs.settings.join("settings.json");
        let (mut settings, notice) = Settings::load(&settings_path);
        if settings.active().is_none() {
            settings = Settings::default(); // 검증을 통과했으면 일어나지 않는다
        }
        let mut startup: Vec<String> = notice.into_iter().collect();

        let mut images = CharacterSet::default();
        let mut symbol = None;
        if let Some((pet, character)) = settings.active() {
            let (set, reports) = CharacterSet::load(character, &dirs, next_generation());
            images = set;
            let failed = reports.iter().filter(|r| r.result.is_err()).count();
            if failed > 0 {
                startup.push(format!(
                    "이미지 {failed}개 동작을 읽지 못해 대체 그림을 씁니다. 설정에서 확인하세요"
                ));
            }
            symbol = Some((pet.symbol(), pet.basis.start_price));
        }
        let (symbol, base) = symbol.unwrap_or_else(|| {
            let pet = &Settings::default().pets[0];
            (pet.symbol(), pet.basis.start_price)
        });
        // 개발용: STOCKPET_SCENARIO=closed-happy 처럼 시작 시나리오를 고른다.
        let wanted = std::env::var("STOCKPET_SCENARIO").unwrap_or_default();
        let scenario = Scenario::ALL
            .into_iter()
            .find(|s| s.name() == wanted)
            .unwrap_or(Scenario::Sweep);

        let mut pet = Pet::default();
        pet.set_fixed(wants_fixed(&settings));
        startup.extend(platform::fixed_mode_reason().map(String::from));
        let mock = Arc::new(MockProvider::new(scenario, symbol.clone(), base));
        let toss = toss
            .and_then(|keys| TossClient::new(keys).ok())
            .map(Arc::new);
        Self {
            source: watch::Sender::new(source::select(&settings, &mock, toss.as_ref())),
            mock,
            symbols: watch::Sender::new(vec![symbol]),
            refresh_holdings: Arc::default(),
            dirs,
            settings_path,
            motion_thread: OnceLock::new(),
            inner: Mutex::new(Inner {
                settings,
                status: Status {
                    mood: Mood::Calm,
                    dream: Dream::Plain,
                    asleep: false,
                    confused: false,
                    info: Bubble::text("시세를 기다리는 중"),
                    price: None,
                },
                reset: false,
                pet,
                preview: None,
                do_not_disturb: false,
                images,
                draft: CharacterSet::default(),
                toss,
                notice: None,
                startup,
            }),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 설정과 토스 연결에 맞는 제공자로 바꾸고 시세를 처음부터 다시 받는다.
    pub fn restart_source(&self, inner: &mut Inner) {
        let source = source::select(&inner.settings, &self.mock, inner.toss.as_ref());
        self.source.send_replace(source);
        inner.reset = true;
    }

    pub fn wake_motion(&self) {
        if let Some(thread) = self.motion_thread.get() {
            thread.unpark();
        }
    }
}

/// 이미지를 읽을 때마다 새 번호를 준다. 웹뷰가 바뀌기 전 그림과 헷갈리지 않게 한다.
pub fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// 사용자가 고정 모드를 골랐거나 환경이 창 이동을 지원하지 않으면 참.
pub fn wants_fixed(settings: &Settings) -> bool {
    settings.ui.placement == Placement::Fixed || platform::fixed_mode_reason().is_some()
}

impl Inner {
    pub fn notify(&mut self, bubble: Bubble, secs: u64) {
        self.notice = Some((bubble, Instant::now() + Duration::from_secs(secs)));
    }

    /// 지금 보여 줄 말풍선. 알림이 마우스 올리기 정보보다 우선한다.
    pub fn bubble(&self, hovering: bool, now: Instant) -> Option<Bubble> {
        match &self.notice {
            Some((bubble, until)) if *until > now => Some(bubble.clone()),
            _ => hovering.then(|| self.status.info.clone()),
        }
    }

    /// 미리보기를 반영한, 상태 머신에 줄 상황.
    pub fn env(&self) -> Env {
        let awake = |mood| Env {
            mood,
            asleep: false,
            confused: false,
            hold: false,
        };
        let s = &self.status;
        match self.preview {
            None => Env {
                asleep: s.asleep,
                confused: s.confused,
                ..awake(s.mood)
            },
            Some(Preview::Mood(mood)) => awake(mood),
            Some(Preview::Sleep(_)) => Env {
                asleep: true,
                ..awake(s.mood)
            },
            Some(Preview::Pose(pose)) => Env {
                confused: pose == Behavior::Confused,
                hold: true,
                ..awake(s.mood)
            },
        }
    }

    /// 지금 그릴 동작과 그림.
    fn scene(&self) -> (Behavior, Mood, Dream, Resolved) {
        let mood = self.env().mood;
        let behavior = match (self.preview, self.pet.behavior()) {
            (Some(Preview::Pose(pose)), Behavior::Idle) => pose,
            (_, behavior) => behavior,
        };
        let dream = match self.preview {
            Some(Preview::Sleep(dream)) => dream,
            _ => self.status.dream,
        };
        let resolved = self.images.resolve(behavior, mood, dream);
        (behavior, mood, dream, resolved)
    }

    pub fn view(&self) -> View {
        let (behavior, mood, dream, resolved) = self.scene();
        let (frames, delays) = resolved
            .key
            .and_then(|key| self.images.playback(key))
            .unwrap_or_default();
        View {
            behavior,
            mood,
            dream,
            label: match behavior {
                Behavior::Sleep => dream.label(),
                Behavior::Confused => "연결 이상",
                _ => mood.label(),
            },
            flip: self.pet.faces_left(),
            frames,
            delays,
            once: behavior == Behavior::Land && self.preview.is_none(),
            bob: resolved.bob,
            balloon: resolved.balloon,
        }
    }

    /// 창 안의 위치(창 크기 대비 0 이상 1 미만)가 캐릭터 위인지.
    pub fn hit(&self, x: f64, y: f64) -> bool {
        let (_, _, _, resolved) = self.scene();
        self.images.hit(resolved.key, x, y, self.pet.faces_left())
    }
}
