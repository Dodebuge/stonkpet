//! All OS-specific code lives here (design doc rule 9).

/// Runs before Tauri initialises GTK/WebView.
pub fn before_init() {
    // Wayland cannot position windows, keep them on top or read the cursor: use XWayland
    // unless the user already chose a backend. (Untested until M0 runs on Ubuntu.)
    #[cfg(target_os = "linux")]
    if std::env::var_os("GDK_BACKEND").is_none() {
        std::env::set_var("GDK_BACKEND", "x11");
    }
}

pub fn setup(app: &mut tauri::App) {
    // skipTaskbar is ignored on macOS; hide the Dock icon instead. (Untested until M0 runs on macOS.)
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}
