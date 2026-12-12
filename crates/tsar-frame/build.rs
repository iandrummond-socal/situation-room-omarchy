//! The two custom commands get Tauri's generated `allow-popout` / `allow-set-title` permissions; nothing else is
//! declared, so `capabilities/frame.json` can grant exactly those two.
fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(&["popout", "set_title"])),
    )
    .expect("tauri-build failed");
}
