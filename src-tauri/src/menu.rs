//! 트레이 메뉴와 캐릭터 우클릭 메뉴 (설계서 8장 "조작").
//!
//! 두 메뉴의 항목은 같다. Ubuntu에서는 트레이 클릭 이벤트가 오지 않으므로 모든 기능을
//! 메뉴 항목으로 제공한다. 캐릭터가 여럿이면 트레이 메뉴는 캐릭터별 하위 메뉴로 나눈다.
//!
//! 캐릭터 하나에 적용하는 항목의 번호는 `동작@캐릭터 id`이고, 앱 전체 항목에는 `@`가 없다.

use crate::settings::BasisMode;
use crate::state::{AppState, Bubble, Preview};
use crate::windows;
use std::sync::{Mutex, PoisonError};
use stockpet_core::behavior::Behavior;
use stockpet_core::dream::Dream;
use stockpet_core::mood::Mood;
use stockpet_providers::mock::Scenario;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{App, AppHandle, Manager, Wry};

const TRAY: &str = "main";

const POSES: [(Behavior, &str); 4] = [
    (Behavior::Drag, "집힘"),
    (Behavior::Fall, "낙하"),
    (Behavior::Land, "착지"),
    (Behavior::Confused, "연결 이상"),
];

type Items = Vec<Box<dyn IsMenuItem<Wry>>>;

/// 떠 있는 우클릭 메뉴. 고르기 전에 사라지지 않도록 다음 메뉴를 띄울 때까지 보관한다.
#[derive(Default)]
pub struct PetMenu(Mutex<Option<Menu<Wry>>>);

impl PetMenu {
    pub fn keep(&self, menu: Menu<Wry>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(menu);
    }
}

pub fn build(app: &App) -> tauri::Result<()> {
    let handle = app.handle();
    app.on_menu_event(|app, event| on_click(app, event.id().as_ref()));
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("StockPet")
        .menu(&tray_menu(handle)?)
        .show_menu_on_left_click(true);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(PetMenu::default());
    Ok(())
}

/// 캐릭터 목록이나 체크 표시가 바뀌면 트레이 메뉴를 다시 만든다.
pub fn sync(app: &AppHandle) {
    let result = tray_menu(app).and_then(|menu| match app.tray_by_id(TRAY) {
        Some(tray) => tray.set_menu(Some(menu)),
        None => Ok(()),
    });
    if let Err(e) = result {
        eprintln!("트레이 메뉴를 바꾸지 못했습니다: {e}");
    }
}

/// 우클릭한 캐릭터의 메뉴.
pub fn for_pet(app: &AppHandle, id: &str) -> tauri::Result<Menu<Wry>> {
    let mut items = pet_items(app, id)?;
    items.extend(app_items(app)?);
    menu_of(app, &items)
}

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let pets: Vec<(String, String)> = {
        let state = app.state::<AppState>();
        let inner = state.lock();
        let pets = inner.settings.pets.iter();
        pets.map(|p| (p.id.clone(), p.symbol.clone())).collect()
    };
    if let [(id, _)] = &pets[..] {
        return for_pet(app, id);
    }
    let mut items: Items = Vec::new();
    for (i, (id, symbol)) in pets.iter().enumerate() {
        let submenu = Submenu::new(app, format!("{}. {symbol}", i + 1), true)?;
        for item in pet_items(app, id)? {
            submenu.append(&*item)?;
        }
        items.push(Box::new(submenu));
    }
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.extend(app_items(app)?);
    menu_of(app, &items)
}

fn menu_of(app: &AppHandle, items: &Items) -> tauri::Result<Menu<Wry>> {
    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|item| &**item).collect();
    Menu::with_items(app, &refs)
}

fn item(app: &AppHandle, id: String, text: &str) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(app, id, text, true, None::<&str>)
}

/// 캐릭터 하나에 적용하는 항목.
fn pet_items(app: &AppHandle, pet: &str) -> tauri::Result<Items> {
    let on = uses_average(&app.state::<AppState>(), pet);
    let id = |action: &str| format!("{action}@{pet}");
    let average =
        CheckMenuItem::with_id(app, id("average"), "평단가 기준", true, on, None::<&str>)?;

    let preview = Submenu::new(app, "기분 미리보기", true)?;
    preview.append(&item(app, id("preview:off"), "미리보기 끄기")?)?;
    preview.append(&PredefinedMenuItem::separator(app)?)?;
    for (i, mood) in Mood::ALL.iter().enumerate() {
        preview.append(&item(app, id(&format!("mood:{i}")), mood.label())?)?;
    }
    preview.append(&PredefinedMenuItem::separator(app)?)?;
    for (i, dream) in Dream::ALL.iter().enumerate() {
        let text = format!("잠: {}", dream.label());
        preview.append(&item(app, id(&format!("dream:{i}")), &text)?)?;
    }
    preview.append(&PredefinedMenuItem::separator(app)?)?;
    for (i, (_, label)) in POSES.iter().enumerate() {
        preview.append(&item(app, id(&format!("pose:{i}")), label)?)?;
    }
    Ok(vec![
        Box::new(average),
        Box::new(item(app, id("refresh"), "평단가 새로고침")?),
        Box::new(preview),
    ])
}

/// 앱 전체에 적용하는 항목.
fn app_items(app: &AppHandle) -> tauri::Result<Items> {
    let scenarios = Submenu::new(app, "모의 시나리오", true)?;
    for (i, scenario) in Scenario::ALL.iter().enumerate() {
        scenarios.append(&item(app, format!("scenario:{i}"), scenario.name())?)?;
    }
    let dnd = app.state::<AppState>().lock().do_not_disturb;
    Ok(vec![
        Box::new(scenarios),
        Box::new(CheckMenuItem::with_id(
            app,
            "dnd",
            "방해 금지",
            true,
            dnd,
            None::<&str>,
        )?),
        Box::new(PredefinedMenuItem::separator(app)?),
        Box::new(item(app, "settings".into(), "설정...")?),
        Box::new(item(app, "quit".into(), "종료")?),
    ])
}

fn uses_average(state: &AppState, id: &str) -> bool {
    let inner = state.lock();
    let mut pets = inner.settings.pets.iter();
    pets.any(|p| p.id == id && p.basis.mode == BasisMode::Average)
}

/// 시작가와 평단가 기준을 바꿔 저장한다. 저장하지 못하면 바꾸지 않는다.
fn toggle_basis(state: &AppState, id: &str) {
    let mut settings = state.lock().settings.clone();
    let Some(config) = settings.pets.iter_mut().find(|p| p.id == id) else {
        return;
    };
    let (mode, text) = match config.basis.mode {
        BasisMode::Manual => (BasisMode::Average, "평단가를 기준으로 합니다"),
        BasisMode::Average => (BasisMode::Manual, "시작가를 기준으로 합니다"),
    };
    config.basis.mode = mode;
    let saved = settings.save(&state.settings_path);
    let mut inner = state.lock();
    let text = match saved {
        Ok(()) => {
            inner.settings = settings;
            text.into()
        }
        Err(e) => e,
    };
    if let Some(pet) = inner.pet(id) {
        pet.reset = true;
        pet.notify(Bubble::text(text), 3);
    }
}

fn on_click(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    match id.split_once('@') {
        Some((action, pet)) => on_pet_click(app, &state, action, pet),
        None => match id {
            "quit" => return app.exit(0),
            "settings" => return windows::open_settings(app),
            "dnd" => {
                {
                    let mut inner = state.lock();
                    inner.do_not_disturb = !inner.do_not_disturb;
                }
                sync(app);
            }
            _ => {
                let index = id.strip_prefix("scenario:").and_then(|i| i.parse().ok());
                let index: Option<usize> = index;
                if let Some(scenario) = index.and_then(|i| Scenario::ALL.get(i)) {
                    set_scenario(&state, *scenario);
                }
            }
        },
    }
    state.wake_motion();
}

/// 모의 시세를 쓰는 캐릭터에 모두 적용한다.
fn set_scenario(state: &AppState, scenario: Scenario) {
    state.mock.set_scenario(scenario);
    let mut inner = state.lock();
    let pets = inner.settings.pets.iter();
    let mock: Vec<bool> = pets.map(|p| p.quote_provider == "mock").collect();
    for (pet, _) in inner.pets.iter_mut().zip(&mock).filter(|(_, mock)| **mock) {
        pet.preview = None;
        pet.reset = true;
    }
    let text = if mock.contains(&true) {
        format!("모의 시나리오: {}", scenario.name())
    } else {
        "모의 시나리오는 모의 시세에서만 보입니다".into()
    };
    let speaker = mock.iter().position(|mock| *mock).unwrap_or(0);
    if let Some(pet) = inner.pets.get_mut(speaker) {
        pet.notify(Bubble::text(text), 3);
    }
}

fn on_pet_click(app: &AppHandle, state: &AppState, action: &str, id: &str) {
    if action == "average" {
        toggle_basis(state, id);
        return sync(app);
    }
    let average = uses_average(state, id);
    let mut inner = state.lock();
    let Some(pet) = inner.pet(id) else {
        return;
    };
    if action == "refresh" {
        let text = if average {
            state.refresh_holdings.send_replace(());
            "평단가를 다시 조회합니다"
        } else {
            "평단가 기준일 때만 조회합니다"
        };
        return pet.notify(Bubble::text(text), 3);
    }
    let Some((kind, index)) = action.split_once(':') else {
        return;
    };
    let index = index.parse::<usize>().unwrap_or(usize::MAX);
    pet.preview = match kind {
        "mood" => Mood::ALL.get(index).map(|m| Preview::Mood(*m)),
        "dream" => Dream::ALL.get(index).map(|d| Preview::Sleep(*d)),
        "pose" => POSES.get(index).map(|(pose, _)| Preview::Pose(*pose)),
        _ => None, // "preview:off"
    };
}
