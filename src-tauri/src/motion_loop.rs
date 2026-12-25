//! 창을 직접 옮기는 루프 (설계서 6장 "역할 분담", 8장).
//!
//! 걷기, 드래그, 낙하 중에는 초당 60회, 쉴 때는 0.05초마다 돈다. 매번 커서를 읽어 클릭
//! 통과를 판정하고, 그림이나 말풍선이 바뀌었을 때만 웹뷰에 알린다. 통과 상태에서는
//! 웹뷰가 마우스 이벤트를 받지 못하므로 판정은 반드시 여기서 한다.

use crate::state::AppState;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::{Duration, Instant};
use stockpet_core::behavior::Behavior;
use stockpet_core::motion::{Bounds, Frame};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow};

const FRAME: Duration = Duration::from_micros(16_667);
const REST: Duration = Duration::from_millis(50);
/// 말풍선과 캐릭터 사이 간격(논리 픽셀).
const BUBBLE_GAP: f64 = 4.0;

pub fn run(app: AppHandle, pet_window: WebviewWindow, bubble_window: WebviewWindow) {
    let state = app.state::<AppState>();
    let mut rand = random_unit;
    let mut last = Instant::now();
    let mut moving = false;
    let mut placed = None;
    let mut ignoring = false;
    let mut shown_view = None;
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

        // 창과 모니터 조회는 잠금을 쥐기 전에 끝낸다 (state.rs의 잠금 규칙).
        let (Ok(size), Ok(actual)) = (pet_window.outer_size(), pet_window.outer_position()) else {
            continue;
        };
        let Some(monitor) = pet_window
            .current_monitor()
            .ok()
            .flatten()
            .or_else(|| pet_window.primary_monitor().ok().flatten())
        else {
            continue;
        };
        let cursor = app.cursor_position().ok().map(|c| (c.x, c.y));
        let area = monitor.work_area();
        let area_pos = (f64::from(area.position.x), f64::from(area.position.y));
        let area_size = (f64::from(area.size.width), f64::from(area.size.height));
        let size = (f64::from(size.width), f64::from(size.height));
        let scale = monitor.scale_factor();

        let mut inner = state.lock();
        let fixed = inner.pet.is_fixed();
        if fixed {
            inner
                .pet
                .sync_pos((f64::from(actual.x), f64::from(actual.y)));
        }
        let frame = Frame {
            now,
            dt,
            cursor: cursor.unwrap_or_default(),
            bounds: Bounds::new(area_pos, area_size, size),
            scale,
            env: inner.env(),
            land_secs: inner.images.land_secs(),
        };
        let pos = inner.pet.step(&frame, &mut rand);
        moving = inner.pet.is_moving();
        let dragging = inner.pet.behavior() == Behavior::Drag;
        // 커서가 창 밖이거나 위치를 읽을 수 없으면 None.
        let over = cursor.and_then(|c| {
            let (x, y) = ((c.0 - pos.0) / size.0, (c.1 - pos.1) / size.1);
            let inside = (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y);
            inside.then(|| inner.hit(x, y))
        });
        let do_not_disturb = inner.do_not_disturb;
        let hovering = over == Some(true) && !dragging && !do_not_disturb;
        let view = inner.view();
        let bubble = inner.bubble(hovering, now);
        drop(inner);

        let target = PhysicalPosition::new(pos.0.round() as i32, pos.1.round() as i32);
        if !fixed && placed != Some(target) && pet_window.set_position(target).is_ok() {
            placed = Some(target);
        }
        if !dragging {
            let want = do_not_disturb || over.map_or(ignoring && cursor.is_some(), |on| !on);
            if want != ignoring && pet_window.set_ignore_cursor_events(want).is_ok() {
                ignoring = want;
            }
        }
        if shown_view.as_ref() != Some(&view) && pet_window.emit_to("pet", "view", &view).is_ok() {
            shown_view = Some(view);
        }
        if bubble.is_some() {
            place_bubble(&bubble_window, pos, size, area_pos, area_size, scale);
        }
        if shown_bubble != bubble && bubble_window.emit_to("bubble", "bubble", &bubble).is_ok() {
            shown_bubble = bubble;
        }
    }
}

/// 말풍선을 캐릭터 머리 위 가운데에 둔다. 위쪽이 모자라면 화면 안으로 밀어 넣는다.
fn place_bubble(
    window: &WebviewWindow,
    pet: (f64, f64),
    pet_size: (f64, f64),
    area: (f64, f64),
    area_size: (f64, f64),
    scale: f64,
) {
    let Ok(size) = window.outer_size() else {
        return;
    };
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    let x = pet.0 + (pet_size.0 - w) / 2.0;
    let y = pet.1 - h - BUBBLE_GAP * scale;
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
