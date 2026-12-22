fn main() {
    // Without this list, every page in the window could call every command.
    let commands = tauri_build::AppManifest::new().commands(&["call", "ready"]);
    let attributes = tauri_build::Attributes::new().app_manifest(commands);
    tauri_build::try_build(attributes).expect("the app's configuration has a mistake");
}
