//! 창 만들기 (설계서 8장 "창"). 창의 옵션은 `tauri.conf.json`에 있다.
//!
//! 캐릭터와 말풍선 창은 숨긴 채로 만들고, 첫 그림이 준비되면 웹뷰가 표시를 요청한다.
//! 설정 창은 열 때 만들고 닫으면 없애서 평소 메모리를 쓰지 않는다.

use crate::images::CharacterSet;
use crate::state::AppState;
use tauri::{
    AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

pub fn create(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == label)
        .ok_or(tauri::Error::WindowNotFound)?;
    WebviewWindowBuilder::from_config(app, config)?.build()
}

/// 캐릭터 창을 설정의 표시 크기(논리 픽셀)에 맞춘다. 고정 모드에서도 화면 밖으로 나가지
/// 않도록 발 위치(아래쪽 가운데)를 유지한다.
pub fn resize_pet(app: &AppHandle, display_size: u32) {
    let Some(window) = app.get_webview_window("pet") else {
        return;
    };
    let resize = || -> tauri::Result<()> {
        let (old, pos) = (window.outer_size()?, window.outer_position()?);
        let new: PhysicalSize<u32> =
            LogicalSize::new(display_size, display_size).to_physical(window.scale_factor()?);
        window.set_size(new)?;
        window.set_position(PhysicalPosition::new(
            pos.x + (old.width as i32 - new.width as i32) / 2,
            pos.y + old.height as i32 - new.height as i32,
        ))
    };
    if let Err(e) = resize() {
        eprintln!("캐릭터 창 크기를 바꾸지 못했습니다: {e}");
    }
}

pub fn open_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    // Windows에서는 이벤트 처리 중에 창을 만들면 멈출 수 있어 다른 스레드에서 만든다.
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = create(&app, "settings") {
            eprintln!("설정 창을 열지 못했습니다: {e}");
        }
    });
}

pub fn on_event(window: &tauri::Window, event: &WindowEvent) {
    match (window.label(), event) {
        // 캐릭터 창이 닫히면(Alt+F4 등) 말풍선만 남지 않도록 앱을 끝낸다.
        ("pet", WindowEvent::CloseRequested { .. }) => window.app_handle().exit(0),
        ("settings", WindowEvent::Destroyed) => {
            window.state::<AppState>().lock().draft = CharacterSet::default();
        }
        _ => {}
    }
}
