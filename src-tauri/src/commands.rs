//! 웹뷰가 부를 수 있는 명령. 창별 허용 목록은 `capabilities/`에 있다 (설계서 10장).

use crate::images::CharacterSet;
use crate::menu::PetMenu;
use crate::settings::{Character, Settings};
use crate::state::{next_generation, wants_fixed, AppState, Bubble, View};
use crate::windows;
use serde::Serialize;
use stockpet_core::quote::Market;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ---- 캐릭터 창 ----

#[tauri::command]
pub fn pet_view(state: State<AppState>) -> View {
    state.lock().view()
}

/// 첫 그림을 그린 뒤에 불러 흰 화면이 번쩍이지 않게 한다.
#[tauri::command]
pub fn pet_ready(window: WebviewWindow) -> Result<(), String> {
    window.show().map_err(text)
}

#[tauri::command]
pub fn drag_start(window: WebviewWindow, state: State<AppState>) -> Result<(), String> {
    let fixed = {
        let mut inner = state.lock();
        inner.pet.start_drag();
        inner.pet.is_fixed()
    };
    if fixed {
        return window.start_dragging().map_err(text); // 고정 모드는 OS가 창을 옮긴다
    }
    state.wake_motion();
    Ok(())
}

#[tauri::command]
pub fn drag_end(state: State<AppState>) {
    state.lock().pet.release();
}

/// 웹뷰 이벤트 처리와 겹치지 않도록 async로 두어 메뉴를 나중에 띄운다.
#[tauri::command]
pub async fn pet_menu(window: WebviewWindow, menu: State<'_, PetMenu>) -> Result<(), String> {
    window.popup_menu(&menu.0).map_err(text)
}

// ---- 말풍선 창 ----

/// 말풍선 창을 표시하고, 미뤄 둔 시작 알림이 있으면 보여 준다.
#[tauri::command]
pub fn bubble_ready(window: WebviewWindow, state: State<AppState>) -> Result<(), String> {
    window.set_ignore_cursor_events(true).map_err(text)?;
    window.show().map_err(text)?;
    let mut inner = state.lock();
    let lines = std::mem::take(&mut inner.startup);
    if !lines.is_empty() {
        let bubble = Bubble {
            lines,
            ..Bubble::default()
        };
        inner.notify(bubble, 10);
    }
    Ok(())
}

// ---- 설정 창 ----

#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Settings {
    state.lock().settings.clone()
}

/// 동작 하나의 확인 결과.
#[derive(Serialize)]
pub struct ImageReport {
    key: String,
    count: usize,
    /// 미리보기에 쓸 첫 프레임 번호.
    first: Option<String>,
    error: Option<String>,
}

/// 저장하지 않은 이미지 설정을 읽어 보고 동작별 장수와 오류를 돌려준다.
#[tauri::command]
pub async fn inspect_images(
    character: Character,
    state: State<'_, AppState>,
) -> Result<Vec<ImageReport>, String> {
    let (set, reports) = CharacterSet::load(&character, &state.dirs, next_generation());
    let out = reports
        .into_iter()
        .map(|r| ImageReport {
            key: r.key.name(),
            count: *r.result.as_ref().unwrap_or(&0),
            first: set
                .playback(r.key)
                .and_then(|(ids, _)| ids.into_iter().next()),
            error: r.result.err(),
        })
        .collect();
    state.lock().draft = set;
    Ok(out)
}

/// 검증하고 이미지를 모두 읽은 뒤에만 저장하고 적용한다. 실패하면 기존 상태를 유지한다.
#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    settings: Settings,
    state: State<'_, AppState>,
) -> Result<(), String> {
    settings.validate()?;
    let (pet, character) = settings.active().ok_or("캐릭터 설정이 없습니다")?;
    let (images, reports) = CharacterSet::load(character, &state.dirs, next_generation());
    let errors: Vec<String> = reports
        .into_iter()
        .filter_map(|r| Some(format!("{}: {}", r.key.name(), r.result.err()?)))
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    settings.save(&state.settings_path)?;

    let symbol = pet.symbol();
    let display_size = character.display_size;
    state.mock.set_symbol(symbol.clone(), pet.basis.start_price);
    state.symbols.send_replace(vec![symbol]);
    {
        let mut inner = state.lock();
        let old = &inner.settings;
        inner.reset |=
            old.pets != settings.pets || old.dream != settings.dream || old.mood != settings.mood;
        inner.pet.set_fixed(wants_fixed(&settings));
        inner.images = images;
        inner.settings = settings;
    }
    windows::resize_pet(&app, display_size);
    state.wake_motion();
    Ok(())
}

/// 폴더나 GIF 파일을 고르게 한다. 취소하면 `None`.
#[tauri::command]
pub async fn pick_path(window: WebviewWindow, folder: bool) -> Result<Option<String>, String> {
    let dialog = window.app_handle().dialog().file().set_parent(&window);
    let picked = if folder {
        dialog.blocking_pick_folder()
    } else {
        dialog.add_filter("GIF", &["gif"]).blocking_pick_file()
    };
    match picked {
        Some(path) => {
            let path = path.into_path().map_err(text)?;
            Ok(Some(path.to_string_lossy().replace('\\', "/")))
        }
        None => Ok(None),
    }
}

/// "현재가로 채우기". 지금 시세를 받고 있는 종목만 가능하다.
#[tauri::command]
pub fn current_price(
    market: Market,
    symbol: String,
    state: State<AppState>,
) -> Result<String, String> {
    match &state.lock().status.price {
        Some((s, price)) if s.market == market && s.code == symbol => Ok(price.to_string()),
        _ => {
            Err("이 종목의 시세가 아직 없습니다. 시작가를 입력해 저장한 뒤 다시 시도하세요".into())
        }
    }
}
