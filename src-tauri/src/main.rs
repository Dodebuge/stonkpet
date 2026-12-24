#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod motion;
mod platform;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use motion::{on_character, Bounds, Pet};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewWindow};

const FRAME: Duration = Duration::from_micros(16_667);

struct Shared(Mutex<Pet>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Pet> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[tauri::command]
fn drag_start(state: State<Shared>) {
    state.lock().start_drag();
}

#[tauri::command]
fn drag_end(state: State<Shared>) {
    state.lock().release();
}

#[tauri::command]
fn pet_ready(window: WebviewWindow) -> Result<(), String> {
    window.show().map_err(|e| e.to_string())
}

// ponytail: runs at 60 Hz even when idle; M1 should sleep while not walking/dragging/falling (doc §6).
fn run_motion_loop(app: AppHandle) {
    let Some(win) = app.get_webview_window("pet") else {
        return;
    };
    let state = app.state::<Shared>();
    let mut last = Instant::now();
    let mut tick: u32 = 0;
    loop {
        std::thread::sleep(FRAME);
        let now = Instant::now();
        let dt = (now - last).as_secs_f64().min(0.1);
        last = now;

        let (Ok(cursor), Ok(Some(monitor)), Ok(size)) = (
            app.cursor_position(),
            win.current_monitor(),
            win.outer_size(),
        ) else {
            continue;
        };
        let area = monitor.work_area();
        let bounds = Bounds {
            left: f64::from(area.position.x),
            right: f64::from(area.position.x) + f64::from(area.size.width) - f64::from(size.width),
            floor: f64::from(area.position.y) + f64::from(area.size.height)
                - f64::from(size.height),
        };
        let cursor = (cursor.x, cursor.y);

        let mut pet = state.lock();
        let pos = pet.step(now, dt, cursor, &bounds, monitor.scale_factor());
        let _ = win.set_position(PhysicalPosition::new(
            pos.0.round() as i32,
            pos.1.round() as i32,
        ));

        // Click-through must be decided here: while ignoring, the webview gets no mouse events.
        if !pet.is_dragging() {
            if let Some(on) = on_character(cursor, pos, f64::from(size.width)) {
                if pet.ignoring == on && win.set_ignore_cursor_events(!on).is_ok() {
                    pet.ignoring = !on;
                }
            }
        }
        drop(pet);

        tick = tick.wrapping_add(1);
        if tick % 6 == 0 {
            let _ = win.emit("cursor", cursor);
        }
    }
}

fn main() {
    platform::before_init();
    tauri::Builder::default()
        .manage(Shared(Mutex::new(Pet::new())))
        .invoke_handler(tauri::generate_handler![drag_start, drag_end, pet_ready])
        .setup(|app| {
            platform::setup(app);
            let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&quit])?;
            let mut tray = TrayIconBuilder::new()
                .tooltip("StockPet")
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(|app, e| {
                    if e.id().as_ref() == "quit" {
                        app.exit(0);
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            let handle = app.handle().clone();
            std::thread::spawn(move || run_motion_loop(handle));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("failed to start StockPet");
}
