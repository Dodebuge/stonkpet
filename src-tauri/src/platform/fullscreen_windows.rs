//! Windows에서 전체 화면 앱을 찾는다 (설계서 12장 M5).
//!
//! 전체 화면 앱을 알려 주는 창 단위 API가 없어, 제목 표시줄 없이 모니터를 모두 덮은 창을
//! 전체 화면으로 본다. 최대화한 창은 제목 표시줄 스타일이 남아 있어 구분된다.

use std::collections::HashMap;
use tauri::WebviewWindow;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, IsIconic, IsWindowVisible,
    ShowWindow, GWL_STYLE, SW_HIDE, SW_SHOWNOACTIVATE, WS_CAPTION,
};

/// 모니터를 덮지만 전체 화면 앱이 아닌 것: 바탕화면, Alt+Tab, 시작 메뉴.
const SHELL: [&str; 4] = [
    "Progman",
    "WorkerW",
    "XamlExplorerHostIslandWindow",
    "Windows.UI.Core.CoreWindow",
];

/// 모니터마다 마지막으로 본 전체 화면 창을 기억한다. 다른 모니터를 쓰는 동안에도 영상이
/// 켜진 모니터에는 캐릭터가 나오지 않게 하기 위해서다.
#[derive(Default)]
pub struct Fullscreen(HashMap<usize, usize>);

impl Fullscreen {
    /// 이 창이 있는 모니터를 전체 화면 앱이 쓰고 있으면 참.
    pub fn covers(&mut self, window: &WebviewWindow) -> bool {
        let Ok(hwnd) = window.hwnd() else {
            return false;
        };
        // SAFETY: 창 핸들만 넘기며, 이미 사라진 창이면 호출이 실패할 뿐이다.
        let (monitor, front, front_monitor) = unsafe {
            let front = GetForegroundWindow();
            (
                MonitorFromWindow(hwnd.0, MONITOR_DEFAULTTONEAREST) as usize,
                front,
                MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) as usize,
            )
        };
        if fills(front, monitor) {
            self.0.insert(monitor, front as usize);
            return true;
        }
        if front_monitor == monitor && !front.is_null() {
            self.0.remove(&monitor);
            return false;
        }
        let last = self.0.get(&monitor);
        last.is_some_and(|last| fills(*last as HWND, monitor))
    }
}

/// 창이 제목 표시줄 없이 모니터 전체를 덮고 있는지.
fn fills(window: HWND, monitor: usize) -> bool {
    // SAFETY: 구조체는 크기를 채워 넘기고, 버퍼 길이는 슬라이스가 정한다. 실패는 모두 확인한다.
    unsafe {
        if window.is_null() || IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
            return false;
        }
        if GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION {
            return false;
        }
        let mut name = [0_u16; 64];
        let len = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
        let name = String::from_utf16_lossy(&name[..len.max(0) as usize]);
        if SHELL.contains(&name.as_str()) {
            return false;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let mut rect: RECT = std::mem::zeroed();
        if GetMonitorInfoW(monitor as _, &mut info) == 0 || GetWindowRect(window, &mut rect) == 0 {
            return false;
        }
        let screen = info.rcMonitor;
        rect.left <= screen.left
            && rect.top <= screen.top
            && rect.right >= screen.right
            && rect.bottom >= screen.bottom
    }
}

/// 창을 숨기거나 다시 보인다. tauri의 `show`는 쓰던 창의 포커스를 빼앗을 수 있어 쓰지 않는다.
pub fn set_shown(window: &WebviewWindow, shown: bool) {
    if let Ok(hwnd) = window.hwnd() {
        let how = if shown { SW_SHOWNOACTIVATE } else { SW_HIDE };
        // SAFETY: 살아 있는 창의 핸들이고, 결과는 이전 표시 상태일 뿐이라 쓰지 않는다.
        unsafe { ShowWindow(hwnd.0, how) };
    }
}
