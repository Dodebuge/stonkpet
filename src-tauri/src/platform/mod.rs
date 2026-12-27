//! OS마다 다른 코드를 모두 여기에 둔다 (설계서 0장 규칙 9, 8장 "OS별 주의점").
//!
//! macOS와 Ubuntu 분기는 아직 실제 화면에서 실행해 보지 않았다(미확인).

/// GTK와 웹뷰를 초기화하기 전에 부른다.
pub fn before_init() {
    // Wayland는 창 위치 지정, 항상 위, 커서 위치 조회를 지원하지 않으므로 XWayland로
    // 실행한다. 사용자가 이미 지정한 값은 유지한다.
    #[cfg(target_os = "linux")]
    if std::env::var_os("GDK_BACKEND").is_none() {
        std::env::set_var("GDK_BACKEND", "x11");
    }
}

pub fn setup(app: &mut tauri::App) {
    // macOS는 skipTaskbar를 지원하지 않으므로 Dock 아이콘을 숨긴다.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// 창을 마음대로 옮길 수 없는 환경이면 고정 모드로 바꾸는 이유를 돌려준다.
pub fn fixed_mode_reason() -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    if std::env::var("GDK_BACKEND").is_ok_and(|v| v.starts_with("wayland")) {
        return Some("Wayland에서는 창을 옮길 수 없어 고정 모드로 실행합니다");
    }
    None
}

/// GTK는 `resizable: false`인 창을 웹뷰의 기본 크기(200px)로 늘리므로, Linux에서는 크기를 바꿀 수
/// 있는 창으로 만들고 [`lock_size`]로 최소와 최대를 같게 묶는다.
pub const RESIZABLE_PETS: bool = cfg!(target_os = "linux");

pub fn lock_size(
    window: &tauri::WebviewWindow,
    size: tauri::PhysicalSize<u32>,
) -> tauri::Result<()> {
    if RESIZABLE_PETS {
        window.set_min_size(Some(size))?;
        window.set_max_size(Some(size))?;
    }
    Ok(())
}

#[cfg(windows)]
#[path = "fullscreen_windows.rs"]
mod fullscreen;

/// macOS는 전체 화면 앱이 별도 공간을 쓰므로 캐릭터가 따라가지 않을 것으로 본다(미확인).
/// Ubuntu는 구현하지 않았다.
#[cfg(not(windows))]
mod fullscreen {
    use tauri::WebviewWindow;

    #[derive(Default)]
    pub struct Fullscreen {}

    impl Fullscreen {
        pub fn covers(&mut self, _: &WebviewWindow) -> bool {
            false
        }
    }

    pub fn set_shown(_: &WebviewWindow, _: bool) {}
}

pub use fullscreen::{set_shown, Fullscreen};
