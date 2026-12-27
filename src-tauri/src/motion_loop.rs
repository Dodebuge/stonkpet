//! 창을 직접 옮기는 루프 (설계서 6장 "역할 분담", 8장).
//!
//! 하나라도 걷거나 끌리거나 떨어지는 중이면 초당 60회, 모두 쉴 때는 0.05초마다 돈다. 매번
//! 커서를 읽어 클릭 통과를 판정하고, 그림이나 말풍선이 바뀌었을 때만 웹뷰에 알린다. 통과
//! 상태에서는 웹뷰가 마우스 이벤트를 받지 못하므로 판정은 반드시 여기서 한다.
//!
//! 전체 화면 앱이 있는 모니터의 캐릭터는 숨기고, 숨은 동안에는 움직이지 않는다.

use crate::platform::{self, Fullscreen};
use crate::state::{AppState, View};
use crate::windows::pet_label;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::{Duration, Instant};
use stockpet_core::behavior::Behavior;
use stockpet_core::motion::{percent_pos, Bounds, Frame};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow};

const FRAME: Duration = Duration::from_micros(16_667);
const REST: Duration = Duration::from_millis(50);
/// 전체 화면 앱이 있는지 살피는 간격.
const FULLSCREEN_EVERY: Duration = Duration::from_millis(500);
/// 말풍선과 캐릭터 사이 간격(논리 픽셀).
const BUBBLE_GAP: f64 = 4.0;

/// 물리 픽셀 좌표나 크기.
type Point = (f64, f64);

/// 캐릭터 창에 마지막으로 적용한 것. 같은 값을 다시 보내지 않으려고 기억한다.
#[derive(Default)]
struct Shown {
    placed: Option<PhysicalPosition<i32>>,
    /// 이미 옮겨 놓은 고정 위치 설정.
    fixed_at: Option<(u8, u8)>,
    ignoring: bool,
    view: Option<View>,
    hidden: bool,
}

/// 창과 모니터의 현재 상태. 물리 픽셀이다.
struct Place {
    size: Point,
    actual: Point,
    area_pos: Point,
    area_size: Point,
    scale: f64,
}

/// 한 캐릭터를 진행한 결과.
struct Stepped {
    pos: Point,
    moving: bool,
    hovering: bool,
}

pub fn run(app: AppHandle, bubble_window: WebviewWindow) {
    let state = app.state::<AppState>();
    let mut fullscreen = Fullscreen::default();
    let mut next_check = Instant::now();
    let mut last = Instant::now();
    let mut moving = false;
    let mut shown: HashMap<String, Shown> = HashMap::new();
    let mut shown_bubble = None;
    loop {
        if moving {
            // park_timeout은 Windows에서 약 16ms 단위로 깨어나 60fps가 흔들린다.
            std::thread::sleep(FRAME);
        } else {
            std::thread::park_timeout(REST);
        }
        let now = Instant::now();
        let dt = (now - last).as_secs_f64().min(0.1);
        last = now;
        let check = now >= next_check;
        if check {
            next_check = now + FULLSCREEN_EVERY;
        }

        let ids: Vec<String> = state.lock().pets.iter().map(|p| p.id.clone()).collect();
        shown.retain(|id, _| ids.contains(id));
        let cursor = app.cursor_position().ok().map(|c| (c.x, c.y));
        moving = false;
        let mut hovered = None;
        let mut places = HashMap::new();
        for id in &ids {
            // 창을 만드는 중이거나 없애는 중이면 건너뛴다.
            let Some(window) = app.get_webview_window(&pet_label(id)) else {
                continue;
            };
            let entry = shown.entry(id.clone()).or_default();
            if check {
                hide_for_fullscreen(&state, id, &window, entry, &mut fullscreen);
            }
            if entry.hidden {
                continue;
            }
            // 창과 모니터 조회는 잠금을 쥐기 전에 끝낸다 (state.rs의 잠금 규칙).
            let Some(place) = locate(&window) else {
                continue;
            };
            let Some(stepped) = step(&state, id, &window, entry, &place, cursor, now, dt) else {
                continue;
            };
            moving |= stepped.moving;
            if stepped.hovering {
                hovered = Some(id.as_str());
            }
            places.insert(id.as_str(), (stepped.pos, place));
        }

        let hidden: Vec<&str> = ids
            .iter()
            .map(String::as_str)
            .filter(|id| !places.contains_key(id))
            .collect();
        let speech = state.lock().bubble(hovered, &hidden, now);
        if let Some((pos, place)) = speech.as_ref().and_then(|(id, _)| places.get(id.as_str())) {
            place_bubble(&bubble_window, *pos, place);
        }
        let bubble = speech.map(|(_, bubble)| bubble);
        if shown_bubble != bubble && bubble_window.emit_to("bubble", "bubble", &bubble).is_ok() {
            shown_bubble = bubble;
        }
    }
}

/// 전체 화면 앱이 있으면 숨기고, 없어지면 다시 보인다. 끌고 있는 동안에는 숨기지 않는다.
fn hide_for_fullscreen(
    state: &AppState,
    id: &str,
    window: &WebviewWindow,
    entry: &mut Shown,
    fullscreen: &mut Fullscreen,
) {
    let dragging = |s: &AppState| {
        let mut inner = s.lock();
        inner.pet(id).map(|p| p.pet.behavior()) == Some(Behavior::Drag)
    };
    let hide = fullscreen.covers(window) && !dragging(state);
    if hide {
        // 숨은 사이에 웹뷰가 첫 그림을 준비해 창을 띄웠을 수도 있어 매번 숨긴다.
        platform::set_shown(window, false);
    } else if entry.hidden {
        platform::set_shown(window, true);
    }
    entry.hidden = hide;
}

fn locate(window: &WebviewWindow) -> Option<Place> {
    let (size, actual) = (window.outer_size().ok()?, window.outer_position().ok()?);
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())?;
    let area = monitor.work_area();
    Some(Place {
        size: (f64::from(size.width), f64::from(size.height)),
        actual: (f64::from(actual.x), f64::from(actual.y)),
        area_pos: (f64::from(area.position.x), f64::from(area.position.y)),
        area_size: (f64::from(area.size.width), f64::from(area.size.height)),
        scale: monitor.scale_factor(),
    })
}

/// 캐릭터를 한 프레임 진행하고, 바뀐 것만 창에 적용한다.
#[allow(clippy::too_many_arguments)]
fn step(
    state: &AppState,
    id: &str,
    window: &WebviewWindow,
    shown: &mut Shown,
    place: &Place,
    cursor: Option<Point>,
    now: Instant,
    dt: f64,
) -> Option<Stepped> {
    let mut inner = state.lock();
    let do_not_disturb = inner.do_not_disturb;
    let config = inner.settings.pets.iter().find(|p| p.id == id);
    let fixed_position = config.and_then(|p| p.fixed_position);
    let pet = inner.pet(id)?;
    let fixed = pet.pet.is_fixed();
    if fixed && pet.pet.behavior() != Behavior::Drag {
        pet.pet.sync_pos(place.actual);
    }
    let frame = Frame {
        now,
        dt,
        cursor: cursor.unwrap_or_default(),
        bounds: Bounds::new(place.area_pos, place.area_size, place.size),
        scale: place.scale,
        env: pet.env(),
        land_secs: pet.images.land_secs(),
    };
    let pos = pet.pet.step(&frame, &mut random_unit);
    let moving = pet.pet.is_moving();
    let dragging = pet.pet.behavior() == Behavior::Drag;
    // 커서가 창 밖이거나 위치를 읽을 수 없으면 None.
    let over = cursor.and_then(|c| {
        let (x, y) = ((c.0 - pos.0) / place.size.0, (c.1 - pos.1) / place.size.1);
        let inside = (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y);
        inside.then(|| pet.hit(x, y))
    });
    let view = pet.view();
    drop(inner);

    let target = PhysicalPosition::new(pos.0.round() as i32, pos.1.round() as i32);
    if (dragging || !fixed) && shown.placed != Some(target) && window.set_position(target).is_ok() {
        shown.placed = Some(target);
    }
    place_fixed(window, shown, place, fixed_position, fixed, dragging);
    if !dragging {
        let want = do_not_disturb || over.map_or(shown.ignoring && cursor.is_some(), |on| !on);
        // Linux에서는 표시한 적 없는 창에 클릭 통과를 설정하면 tao가 패닉하므로 표시된 뒤에 한다.
        if want != shown.ignoring
            && window.is_visible().unwrap_or(false)
            && window.set_ignore_cursor_events(want).is_ok()
        {
            shown.ignoring = want;
        }
    }
    if shown.view.as_ref() != Some(&view) && window.emit_to(window.label(), "view", &view).is_ok() {
        shown.view = Some(view);
    }
    Some(Stepped {
        pos,
        moving,
        hovering: over == Some(true) && !dragging && !do_not_disturb,
    })
}

/// 고정 모드의 캐릭터를 설정한 자리로 옮긴다. 시작할 때와 설정이 바뀔 때만 옮기고, 사용자가
/// 끌었으면 놓은 자리를 따른다. 창 관리자가 창을 띄우며 옮길 수 있어 도착할 때까지 다시 한다.
fn place_fixed(
    window: &WebviewWindow,
    shown: &mut Shown,
    place: &Place,
    want: Option<(u8, u8)>,
    fixed: bool,
    dragging: bool,
) {
    let Some(percent) = want.filter(|_| !dragging) else {
        shown.fixed_at = want;
        return;
    };
    if !fixed
        || shown.fixed_at == want
        || platform::fixed_mode_reason().is_some()
        || !window.is_visible().unwrap_or(false)
    {
        return;
    }
    let (x, y) = percent_pos(place.area_pos, place.area_size, place.size, percent);
    if (place.actual.0 - x).abs() < 2.0 && (place.actual.1 - y).abs() < 2.0 {
        shown.fixed_at = want;
    } else {
        // 실패하면 다음 프레임에 다시 시도한다.
        let _ = window.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
    }
}

/// 말풍선을 캐릭터 머리 위 가운데에 둔다. 위쪽이 모자라면 화면 안으로 밀어 넣는다.
fn place_bubble(window: &WebviewWindow, pet: Point, place: &Place) {
    let Ok(size) = window.outer_size() else {
        return;
    };
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    let (area, area_size) = (place.area_pos, place.area_size);
    let x = pet.0 + (place.size.0 - w) / 2.0;
    let y = pet.1 - h - BUBBLE_GAP * place.scale;
    let max_x = (area.0 + area_size.0 - w).max(area.0);
    let target = PhysicalPosition::new(x.clamp(area.0, max_x) as i32, y.max(area.1) as i32);
    // 창이 사라지는 중이면 실패할 수 있다. 다음 프레임에 다시 시도한다.
    let _ = window.set_position(target);
}

/// 0 이상 1 미만의 난수. 걷기 시간과 방향에만 쓰므로 표준 라이브러리로 충분하다.
fn random_unit() -> f64 {
    let bits = RandomState::new().build_hasher().finish() >> 11;
    bits as f64 / (1_u64 << 53) as f64
}
