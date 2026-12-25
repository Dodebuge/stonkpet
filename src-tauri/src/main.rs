//! StockPet 앱의 시작점.
//!
//! - [`settings`]: `settings.json` 읽기, 쓰기, 검증
//! - [`images`]: 캐릭터 이미지 읽기, 대체 순서, 클릭 마스크
//! - [`state`]: 스레드와 창이 함께 쓰는 상태
//! - [`source`]: 시세 제공자 선택과 오류 안내
//! - [`engine`]: 시세 → 기분, 꿈
//! - [`holdings`]: 평단가 주기적 조회
//! - [`split`]: 액면분할 의심 알림
//! - [`vault`]: OS 보안 저장소에 증권사 키 보관
//! - [`motion_loop`]: 창 이동, 클릭 통과, 말풍선 위치
//! - [`commands`], [`menu`], [`windows`]: 웹뷰 명령, 메뉴, 창
//! - [`platform`]: OS마다 다른 코드
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod engine;
mod holdings;
mod images;
mod menu;
mod motion_loop;
mod platform;
mod settings;
mod source;
mod split;
mod state;
mod vault;
mod windows;

use images::Dirs;
use source::Brokers;
use state::AppState;
use tauri::http::{header, Response, StatusCode};
use tauri::{App, Manager, Runtime, UriSchemeContext};
use tauri_plugin_autostart::MacosLauncher;

fn main() {
    platform::before_init();
    tauri::Builder::default()
        // 중복 실행하면 새로 띄우지 않고 기존 앱의 설정 창을 연다. 가장 먼저 등록해야 한다.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            windows::open_settings(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .register_uri_scheme_protocol("petimg", |ctx, request| {
            serve_image(&ctx, request.uri().path().trim_start_matches('/'))
        })
        .invoke_handler(tauri::generate_handler![
            commands::pet_view,
            commands::pet_ready,
            commands::drag_start,
            commands::drag_end,
            commands::pet_menu,
            commands::bubble_ready,
            commands::get_settings,
            commands::save_settings,
            commands::inspect_images,
            commands::pick_path,
            commands::current_price,
            commands::toss_connected,
            commands::connect_toss,
            commands::test_toss,
            commands::disconnect_toss,
            commands::toss_accounts,
            commands::select_toss_account,
            commands::kb_connected,
            commands::connect_kb,
            commands::test_kb,
            commands::disconnect_kb,
        ])
        .on_window_event(windows::on_event)
        .setup(setup)
        .run(tauri::generate_context!())
        .expect("failed to start StockPet");
}

/// 상태를 먼저 등록한 다음 창을 만든다. 웹뷰가 곧바로 명령을 부르기 때문이다.
fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    platform::setup(app);
    let dirs = Dirs {
        home: app.path().home_dir()?,
        settings: app.path().app_config_dir()?,
    };
    app.manage(AppState::load(dirs, Brokers::from_vault()));
    menu::build(app)?;

    let handle = app.handle().clone();
    windows::sync_pets(&handle)?;
    let bubble = windows::create(&handle, "bubble")?;

    tauri::async_runtime::spawn(engine::run(handle.clone()));
    let motion = std::thread::spawn(move || motion_loop::run(handle, bubble));
    let _ = app
        .state::<AppState>()
        .motion_thread
        .set(motion.thread().clone());
    Ok(())
}

/// 검증한 이미지를 번호로 찾아 돌려준다. 파일 경로는 받지 않는다.
fn serve_image<R: Runtime>(ctx: &UriSchemeContext<'_, R>, id: &str) -> Response<Vec<u8>> {
    let png = ctx.app_handle().try_state::<AppState>().and_then(|state| {
        let inner = state.lock();
        let mut pets = inner.pets.iter();
        let found = pets.find_map(|p| p.images.png(id));
        let found = found.or_else(|| inner.draft.png(id));
        found.map(<[u8]>::to_vec)
    });
    let mut response = Response::new(Vec::new());
    match png {
        Some(png) => {
            let headers = response.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("image/png"),
            );
            // 번호는 실행할 때마다 다시 시작하므로 디스크 캐시에 남기지 않는다.
            headers.insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            *response.body_mut() = png;
        }
        None => *response.status_mut() = StatusCode::NOT_FOUND,
    }
    response
}
