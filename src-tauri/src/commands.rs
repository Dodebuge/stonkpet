//! 웹뷰가 부를 수 있는 명령. 창별 허용 목록은 `capabilities/`에 있다 (설계서 10장).

use crate::images::CharacterSet;
use crate::menu::{self, PetMenu};
use crate::platform;
use crate::settings::{Character, Settings};
use crate::source::{guide, KB, TOSS};
use crate::state::{load_images, next_generation, AppState, Bubble, View};
use crate::{vault, windows};
use serde::Serialize;
use std::sync::Arc;
use stockpet_core::quote::{Market, Symbol};
use stockpet_providers::kb::{self, KbClient};
use stockpet_providers::toss::{Credentials, TossClient};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ---- 캐릭터 창 ----

const NO_PET: &str = "캐릭터를 찾을 수 없습니다";

/// 부른 창이 맡은 캐릭터의 id.
fn pet_id(window: &WebviewWindow) -> Result<&str, String> {
    windows::pet_id(window.label()).ok_or_else(|| NO_PET.into())
}

#[tauri::command]
pub fn pet_view(window: WebviewWindow, state: State<AppState>) -> Result<View, String> {
    let mut inner = state.lock();
    Ok(inner.pet(pet_id(&window)?).ok_or(NO_PET)?.view())
}

/// 첫 그림을 그린 뒤에 불러 흰 화면이 번쩍이지 않게 한다.
#[tauri::command]
pub fn pet_ready(window: WebviewWindow) -> Result<(), String> {
    window.show().map_err(text)
}

#[tauri::command]
pub fn drag_start(window: WebviewWindow, state: State<AppState>) -> Result<(), String> {
    if platform::fixed_mode_reason().is_some() {
        // 창을 직접 옮길 수 없는 환경. OS가 옮기며, 언제 놓았는지는 알 수 없다.
        return window.start_dragging().map_err(text);
    }
    let mut inner = state.lock();
    inner.pet(pet_id(&window)?).ok_or(NO_PET)?.pet.start_drag();
    drop(inner);
    state.wake_motion();
    Ok(())
}

#[tauri::command]
pub fn drag_end(window: WebviewWindow, state: State<AppState>) -> Result<(), String> {
    let mut inner = state.lock();
    inner.pet(pet_id(&window)?).ok_or(NO_PET)?.pet.release();
    Ok(())
}

/// 웹뷰 이벤트 처리와 겹치지 않도록 async로 두어 메뉴를 나중에 띄운다.
#[tauri::command]
pub async fn pet_menu(window: WebviewWindow, shown: State<'_, PetMenu>) -> Result<(), String> {
    let menu = menu::for_pet(window.app_handle(), pet_id(&window)?).map_err(text)?;
    shown.keep(menu.clone());
    window.popup_menu(&menu).map_err(text)
}

// ---- 말풍선 창 ----

/// 말풍선 창을 표시하고, 미뤄 둔 시작 알림이 있으면 보여 준다.
#[tauri::command]
pub fn bubble_ready(window: WebviewWindow, state: State<AppState>) -> Result<(), String> {
    // Linux에서는 표시한 적 없는 창에 클릭 통과를 설정하면 tao가 패닉하므로 먼저 표시한다.
    window.show().map_err(text)?;
    window.set_ignore_cursor_events(true).map_err(text)?;
    let mut inner = state.lock();
    let lines = std::mem::take(&mut inner.startup);
    if !lines.is_empty() {
        let bubble = Bubble {
            lines,
            ..Bubble::default()
        };
        if let Some(pet) = inner.pets.first_mut() {
            pet.notify(bubble, 10);
        }
    }
    Ok(())
}

// ---- 설정 창 ----

/// 자동 실행은 OS 설정에서도 끌 수 있으므로 실제로 등록된 상태를 돌려준다.
#[tauri::command]
pub fn get_settings(app: AppHandle, state: State<AppState>) -> Settings {
    let mut settings = state.lock().settings.clone();
    if let Ok(on) = app.autolaunch().is_enabled() {
        settings.ui.start_at_login = on;
    }
    settings
}

/// 자동 실행을 바뀐 경우에만 OS에 등록하거나 해제한다.
fn set_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    let auto = app.autolaunch();
    if auto.is_enabled().map_err(text)? == on {
        return Ok(());
    }
    if on && cfg!(debug_assertions) {
        return Err("개발 실행에서는 자동 실행을 켤 수 없습니다".into());
    }
    let result = if on { auto.enable() } else { auto.disable() };
    result.map_err(|e| format!("자동 실행을 바꾸지 못했습니다: {e}"))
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
    let (images, errors) = load_images(&settings, &state.dirs);
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    set_autostart(&app, settings.ui.start_at_login)?;
    settings.save(&state.settings_path)?;

    state.mock.set_symbols(&settings.mock_symbols());
    state.lock().apply(settings, &images);
    windows::sync_pets(&app).map_err(text)?;
    menu::sync(&app);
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

/// "현재가로 채우기". 증권사는 바로 조회하고, 모의 시세는 지금 받고 있는 종목만 가능하다.
#[tauri::command]
pub async fn current_price(
    provider: String,
    market: Market,
    symbol: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    if provider != "mock" {
        let symbol = Symbol {
            market,
            code: symbol,
        };
        let provider = state.lock().brokers.resolve(&provider).to_owned();
        let quote = if provider == "kb" {
            let client = kb_client(&state)?;
            client.price(&symbol).await.map_err(|e| guide(KB, &e))?
        } else {
            let client = toss_client(&state)?;
            client.price(&symbol).await.map_err(|e| guide(TOSS, &e))?
        };
        return Ok(quote.price.to_string());
    }
    let inner = state.lock();
    let mut prices = inner.pets.iter().filter_map(|p| p.status.price.as_ref());
    prices
        .find(|(s, _)| s.market == market && s.code == symbol)
        .map(|(_, price)| price.to_string())
        .ok_or_else(|| {
            "이 종목의 시세가 아직 없습니다. 시작가를 입력해 저장한 뒤 다시 시도하세요".into()
        })
}

// 증권사 키는 웹뷰에서 한 번 받기만 한다. 저장된 키를 돌려주는 명령은 만들지 않는다.

/// 새로 연결한 증권사로 바로 시세를 받도록, 모의 시세를 쓰던 캐릭터를 옮겨 저장한다.
fn use_broker(app: &AppHandle, broker: &str, label: &str, saved: Result<(), String>) -> String {
    let state = app.state::<AppState>();
    let mut text = match saved {
        Ok(()) => format!("{label}에 연결했습니다"),
        Err(e) => format!("연결했지만 {e}. 앱을 다시 켜면 키를 다시 입력해야 합니다"),
    };
    let mut settings = state.lock().settings.clone();
    if settings.leave_mock(broker) {
        match settings.save(&state.settings_path) {
            Ok(()) => {
                state.lock().settings = settings;
                menu::sync(app);
                text += ". 모의 시세를 쓰던 캐릭터도 이 증권사로 바꿨습니다. 시작가를 확인하세요";
            }
            Err(e) => text += &format!(". 시세 제공자는 바꾸지 못했습니다: {e}"),
        }
    }
    text
}

fn toss_client(state: &AppState) -> Result<Arc<TossClient>, String> {
    let client = state.lock().brokers.toss.clone();
    client.ok_or_else(|| "토스증권 키를 먼저 연결하세요".into())
}

/// 키가 등록돼 있는지만 알려 준다.
#[tauri::command]
pub fn toss_connected(state: State<AppState>) -> bool {
    state.lock().brokers.toss.is_some()
}

/// 키로 접속해 보고, 성공했을 때만 OS 보안 저장소에 저장한다.
#[tauri::command]
pub async fn connect_toss(
    client_id: String,
    client_secret: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let keys = Credentials {
        client_id: client_id.trim().into(),
        client_secret: client_secret.trim().into(),
        account: None,
    };
    if keys.client_id.is_empty() || keys.client_secret.is_empty() {
        return Err("Client ID와 Client Secret을 모두 입력하세요".into());
    }
    let client = TossClient::new(keys.clone()).map_err(|e| guide(TOSS, &e))?;
    client.check().await.map_err(|e| guide(TOSS, &e))?;
    let saved = vault::run(move || vault::save(vault::TOSS, &keys)).await;
    {
        let mut inner = state.lock();
        inner.brokers.toss = Some(Arc::new(client));
        inner.restart_brokers = true;
    }
    Ok(use_broker(&app, "toss", TOSS, saved))
}

/// 저장된 키로 접속해 본다. 성공하면 멈춰 있던 시세도 다시 받는다.
#[tauri::command]
pub async fn test_toss(state: State<'_, AppState>) -> Result<String, String> {
    let client = toss_client(&state)?;
    client.check().await.map_err(|e| guide(TOSS, &e))?;
    state.lock().restart_brokers = true;
    Ok("토스증권에 정상으로 연결됩니다".into())
}

/// 저장된 키와 메모리의 연결 정보를 모두 지운다.
#[tauri::command]
pub async fn disconnect_toss(state: State<'_, AppState>) -> Result<(), String> {
    {
        let mut inner = state.lock();
        inner.brokers.toss = None;
        inner.restart_brokers = true;
    }
    vault::run(|| vault::delete(vault::TOSS)).await
}

/// 계좌 선택 목록의 한 줄. 계좌번호는 끝 4자리만 보낸다.
#[derive(Serialize)]
pub struct AccountOption {
    seq: i64,
    label: String,
    selected: bool,
}

#[tauri::command]
pub async fn toss_accounts(state: State<'_, AppState>) -> Result<Vec<AccountOption>, String> {
    let client = toss_client(&state)?;
    let accounts = client.accounts().await.map_err(|e| guide(TOSS, &e))?;
    let chosen = client.account();
    let only = accounts.len() == 1;
    Ok(accounts
        .into_iter()
        .map(|a| AccountOption {
            seq: a.seq,
            label: format!("종합매매 ····{}", a.last_digits),
            selected: only || chosen == Some(a.seq),
        })
        .collect())
}

/// 평단가를 조회할 계좌를 고르고 키와 함께 OS 보안 저장소에 저장한다.
#[tauri::command]
pub async fn select_toss_account(seq: i64, state: State<'_, AppState>) -> Result<(), String> {
    let client = toss_client(&state)?;
    let accounts = client.accounts().await.map_err(|e| guide(TOSS, &e))?;
    if !accounts.iter().any(|a| a.seq == seq) {
        return Err("계좌를 찾을 수 없습니다. 목록을 다시 불러오세요".into());
    }
    client.set_account(seq);
    state.lock().restart_brokers = true; // 이전 계좌의 평단가를 버린다
    let keys = client.credentials();
    vault::run(move || vault::save(vault::TOSS, &keys)).await
}

fn kb_client(state: &AppState) -> Result<Arc<KbClient>, String> {
    let client = state.lock().brokers.kb.clone();
    client.ok_or_else(|| "KB증권 키를 먼저 연결하세요".into())
}

#[tauri::command]
pub fn kb_connected(state: State<AppState>) -> bool {
    state.lock().brokers.kb.is_some()
}

/// 키로 접속해 보고, 성공했을 때만 OS 보안 저장소에 저장한다.
#[tauri::command]
pub async fn connect_kb(
    app_key: String,
    app_secret: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let keys = kb::Credentials {
        app_key: app_key.trim().into(),
        app_secret: app_secret.trim().into(),
    };
    if keys.app_key.is_empty() || keys.app_secret.is_empty() {
        return Err("App Key와 App Secret을 모두 입력하세요".into());
    }
    let client = KbClient::new(keys.clone()).map_err(|e| guide(KB, &e))?;
    client.check().await.map_err(|e| guide(KB, &e))?;
    let saved = vault::run(move || vault::save(vault::KB, &keys)).await;
    {
        let mut inner = state.lock();
        inner.brokers.kb = Some(Arc::new(client));
        inner.restart_brokers = true;
    }
    Ok(use_broker(&app, "kb", KB, saved))
}

/// 저장된 키로 접속해 본다. 성공하면 멈춰 있던 시세도 다시 받는다.
#[tauri::command]
pub async fn test_kb(state: State<'_, AppState>) -> Result<String, String> {
    let client = kb_client(&state)?;
    client.check().await.map_err(|e| guide(KB, &e))?;
    state.lock().restart_brokers = true;
    Ok("KB증권에 정상으로 연결됩니다".into())
}

/// 저장된 키와 메모리의 연결 정보를 모두 지운다.
#[tauri::command]
pub async fn disconnect_kb(state: State<'_, AppState>) -> Result<(), String> {
    {
        let mut inner = state.lock();
        inner.brokers.kb = None;
        inner.restart_brokers = true;
    }
    vault::run(|| vault::delete(vault::KB)).await
}
