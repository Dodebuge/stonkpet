//! 트레이 메뉴와 캐릭터 우클릭 메뉴 (설계서 8장 "조작").
//!
//! 두 곳에 같은 메뉴를 쓴다. Ubuntu에서는 트레이 클릭 이벤트가 오지 않으므로 모든 기능을
//! 메뉴 항목으로 제공한다. 시작가/평단가 전환은 M4에서 추가한다.

use crate::state::{AppState, Bubble, Preview};
use crate::windows;
use stockpet_core::behavior::Behavior;
use stockpet_core::dream::Dream;
use stockpet_core::mood::Mood;
use stockpet_providers::mock::Scenario;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{App, AppHandle, Manager, Wry};

const POSES: [(Behavior, &str); 4] = [
    (Behavior::Drag, "집힘"),
    (Behavior::Fall, "낙하"),
    (Behavior::Land, "착지"),
    (Behavior::Confused, "연결 이상"),
];

/// 우클릭할 때 다시 띄우기 위해 보관한다.
pub struct PetMenu(pub Menu<Wry>);

pub fn build(app: &App) -> tauri::Result<()> {
    let item = |id: String, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let separator = || PredefinedMenuItem::separator(app);

    let preview = Submenu::new(app, "기분 미리보기", true)?;
    preview.append(&item("preview:off".into(), "미리보기 끄기")?)?;
    preview.append(&separator()?)?;
    for (i, mood) in Mood::ALL.iter().enumerate() {
        preview.append(&item(format!("mood:{i}"), mood.label())?)?;
    }
    preview.append(&separator()?)?;
    for (i, dream) in Dream::ALL.iter().enumerate() {
        let text = format!("잠: {}", dream.label());
        preview.append(&item(format!("dream:{i}"), &text)?)?;
    }
    preview.append(&separator()?)?;
    for (i, (_, label)) in POSES.iter().enumerate() {
        preview.append(&item(format!("pose:{i}"), label)?)?;
    }

    let scenarios = Submenu::new(app, "모의 시나리오", true)?;
    for (i, scenario) in Scenario::ALL.iter().enumerate() {
        scenarios.append(&item(format!("scenario:{i}"), scenario.name())?)?;
    }

    let dnd = CheckMenuItem::with_id(app, "dnd", "방해 금지", true, false, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &preview,
            &scenarios,
            &dnd,
            &separator()?,
            &item("settings".into(), "설정...")?,
            &item("quit".into(), "종료")?,
        ],
    )?;

    app.on_menu_event(move |app, event| {
        let id = event.id().as_ref();
        if id == "dnd" {
            let on = dnd.is_checked().unwrap_or(false);
            app.state::<AppState>().lock().do_not_disturb = on;
        } else {
            on_click(app, id);
        }
    });

    let mut tray = TrayIconBuilder::new()
        .tooltip("StockPet")
        .menu(&menu)
        .show_menu_on_left_click(true);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(PetMenu(menu));
    Ok(())
}

fn on_click(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    match id {
        "quit" => return app.exit(0),
        "settings" => return windows::open_settings(app),
        "preview:off" => state.lock().preview = None,
        _ => {
            let Some((kind, index)) = id.split_once(':') else {
                return;
            };
            let Ok(i) = index.parse::<usize>() else {
                return;
            };
            match kind {
                "mood" => {
                    if let Some(mood) = Mood::ALL.get(i) {
                        state.lock().preview = Some(Preview::Mood(*mood));
                    }
                }
                "dream" => {
                    if let Some(dream) = Dream::ALL.get(i) {
                        state.lock().preview = Some(Preview::Sleep(*dream));
                    }
                }
                "pose" => {
                    if let Some((pose, _)) = POSES.get(i) {
                        state.lock().preview = Some(Preview::Pose(*pose));
                    }
                }
                "scenario" => {
                    if let Some(scenario) = Scenario::ALL.get(i) {
                        state.mock.set_scenario(*scenario);
                        let mut inner = state.lock();
                        inner.preview = None;
                        inner.reset = true;
                        let text = if state.source.borrow().is_mock {
                            format!("모의 시나리오: {}", scenario.name())
                        } else {
                            "모의 시나리오는 모의 시세에서만 보입니다".into()
                        };
                        inner.notify(Bubble::text(text), 3);
                    }
                }
                _ => {}
            }
        }
    }
    state.wake_motion();
}
