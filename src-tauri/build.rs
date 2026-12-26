fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "get_snapshot",
        "save_settings",
        "list_serial_ports",
        "inspect_serial_text",
        "serial_action",
        "subscribe_serial",
        "ack_serial",
        "ble_action",
        "subscribe_ble",
        "ack_ble",
        "list_ble_samples",
        "inspect_ble_sample",
        "trial_action",
        "subscribe_trial",
        "ack_trial",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("无法构建 Smartsole 的桌面清单");
}
