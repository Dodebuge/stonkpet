fn main() {
    // Declaring commands makes Tauri require per-window permission for each (doc §10).
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&["drag_start", "drag_end", "pet_ready"]),
    ))
    .expect("failed to run tauri-build");
}
