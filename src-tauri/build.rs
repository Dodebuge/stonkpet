//! 앱 명령을 선언해, 창마다 `capabilities`에서 허용한 명령만 부를 수 있게 한다 (설계서 10장).

fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            // 캐릭터 창
            "pet_view",
            "pet_ready",
            "drag_start",
            "drag_end",
            "pet_menu",
            // 말풍선 창
            "bubble_ready",
            // 설정 창
            "get_settings",
            "save_settings",
            "inspect_images",
            "pick_path",
            "current_price",
            "toss_connected",
            "connect_toss",
            "test_toss",
            "disconnect_toss",
            "toss_accounts",
            "select_toss_account",
            "kb_connected",
            "connect_kb",
            "test_kb",
            "disconnect_kb",
        ]),
    ))
    .expect("failed to run tauri-build");
}
