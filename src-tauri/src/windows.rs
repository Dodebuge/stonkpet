//! 창 만들기 (설계서 8장 "창"). 창의 옵션은 `tauri.conf.json`에 있다.
//!
//! `additionalBrowserArgs`(Windows 전용)는 메모리를 줄이려고 창들이 웹뷰 프로세스를 함께
//! 쓰게 한다. 값이 다르면 창이 만들어지지 않으므로 모든 창에 똑같이 적는다.
//! 앞의 `--disable-features`는 이 옵션을 적으면 사라지는 wry의 기본값이다.
//!
//! 캐릭터와 말풍선 창은 숨긴 채로 만들고, 첫 그림이 준비되면 웹뷰가 표시를 요청한다.
//! 캐릭터 창은 하나마다 `pet:<id>`라는 이름으로 만든다. 설정 창은 열 때 만들고 닫으면 없애서 평소 메모리를 쓰지 않는다.

use crate::images::CharacterSet;
use crate::platform;
use crate::state::AppState;
use std::collections::BTreeMap;
use tauri::{
    AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

const PET_PREFIX: &str = "pet:";

pub fn pet_label(id: &str) -> String {
    format!("{PET_PREFIX}{id}")
}

/// 캐릭터 창이면 그 캐릭터의 id.
pub fn pet_id(label: &str) -> Option<&str> {
    label.strip_prefix(PET_PREFIX)
}

/// `tauri.conf.json`의 같은 이름 설정으로 창을 만든다. 캐릭터 창은 `pet` 설정을 함께 쓴다.
pub fn create(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    let template = pet_id(label).map_or(label, |_| "pet");
    let windows = &app.config().app.windows;
    let config = windows.iter().find(|w| w.label == template);
    let mut config = config.ok_or(tauri::Error::WindowNotFound)?.clone();
    config.label = label.into();
    config.resizable |= template == "pet" && platform::RESIZABLE_PETS;
    WebviewWindowBuilder::from_config(app, &config)?.build()
}

/// 설정에 맞춰 캐릭터 창을 만들고, 없애고, 크기를 바꾼다.
pub fn sync_pets(app: &AppHandle) -> tauri::Result<()> {
    let sizes: BTreeMap<String, u32> = {
        let state = app.state::<AppState>();
        let inner = state.lock();
        let size = |name| inner.settings.characters.get(name).map(|c| c.display_size);
        let pets = inner.settings.pets.iter();
        pets.filter_map(|p| Some((pet_label(&p.id), size(&p.character)?)))
            .collect()
    };
    for (label, window) in app.webview_windows() {
        if pet_id(&label).is_some() && !sizes.contains_key(&label) {
            window.destroy()?; // 닫기 이벤트를 보내지 않으므로 앱이 끝나지 않는다
        }
    }
    for (label, size) in sizes {
        let window = match app.get_webview_window(&label) {
            Some(window) => window,
            None => create(app, &label)?,
        };
        resize_pet(&window, size);
    }
    Ok(())
}

/// 캐릭터 창을 설정의 표시 크기(논리 픽셀)에 맞춘다. 고정 모드에서도 화면 밖으로 나가지
/// 않도록 발 위치(아래쪽 가운데)를 유지한다.
fn resize_pet(window: &WebviewWindow, display_size: u32) {
    let resize = || -> tauri::Result<()> {
        let (old, pos) = (window.outer_size()?, window.outer_position()?);
        let new: PhysicalSize<u32> =
            LogicalSize::new(display_size, display_size).to_physical(window.scale_factor()?);
        platform::lock_size(window, new)?;
        if new == old {
            return Ok(());
        }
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
        (label, WindowEvent::CloseRequested { .. }) if pet_id(label).is_some() => {
            window.app_handle().exit(0);
        }
        ("settings", WindowEvent::Destroyed) => {
            window.state::<AppState>().lock().draft = CharacterSet::default();
        }
        _ => {}
    }
}
