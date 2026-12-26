#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod binding;
mod ble;
mod diagnostics;
mod feed;
mod preview;
mod serial;
mod settings;
mod trial;

use std::{env, fs, io, path::PathBuf, sync::Arc};

use serde::Serialize;
use settings::Preferences;
use tauri::{Manager, State, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
use uuid::Uuid;

struct Workbench {
    instance: Uuid,
    root: PathBuf,
    basic_graphics: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    schema: u8,
    instance: Uuid,
    pid: u32,
    version: &'static str,
    connected_sides: Vec<String>,
    trial_id: Option<Uuid>,
    saving: bool,
    settings: Preferences,
    settings_unreadable: bool,
    basic_graphics: bool,
}

impl Workbench {
    fn snapshot(&self) -> Snapshot {
        let settings = Preferences::read(&self.root);
        Snapshot {
            schema: 1,
            instance: self.instance,
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION"),
            connected_sides: Vec::new(),
            trial_id: None,
            saving: false,
            settings_unreadable: settings.is_err(),
            basic_graphics: self.basic_graphics,
            settings: settings.unwrap_or_default(),
        }
    }
}

#[tauri::command]
fn get_snapshot(state: State<'_, Workbench>) -> Snapshot {
    state.snapshot()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandError {
    request_id: Uuid,
    code: &'static str,
    scope: &'static str,
    message: &'static str,
    retryable: bool,
}

#[tauri::command]
fn save_settings(
    state: State<'_, Workbench>,
    recorder: State<'_, Arc<trial::Recorder>>,
    request_id: Uuid,
    directory_token: Option<Uuid>,
    settings: Preferences,
) -> Result<Preferences, CommandError> {
    recorder
        .save_preferences(&state.root, &settings, directory_token)
        .map_err(|message| CommandError {
            request_id,
            code: "SETTINGS_WRITE_FAILED",
            scope: "settings",
            message,
            retryable: true,
        })?;
    Ok(settings)
}

fn local_entry(url: &tauri::Url) -> bool {
    // The CLI enables tauri/custom-protocol directly on production builds.
    let origin = if tauri::is_dev() {
        "http://127.0.0.1:1420"
    } else {
        "http://tauri.localhost"
    };
    url.origin().ascii_serialization() == origin && matches!(url.path(), "/" | "/index.html")
}

fn data_root(isolated: Option<PathBuf>, hidden: bool, default: PathBuf) -> io::Result<PathBuf> {
    match isolated {
        Some(path) if path.is_absolute() => Ok(path),
        None if !hidden => Ok(default),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "独立运行需要 SMARTSOLE_DATA_DIR 绝对路径",
        )),
    }
}

fn main() {
    tauri::Builder::default()
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                let recorder = window.state::<Arc<trial::Recorder>>();
                if !recorder.begin_close() {
                    api.prevent_close();
                    return;
                }
                let hub = window.state::<Arc<ble::Hub>>().inner().clone();
                match window.state::<Arc<serial::Service>>().request_close(&hub) {
                    ble::OnClose::Now => (),
                    ble::OnClose::Wait => {
                        recorder.cancel_close();
                        api.prevent_close();
                    }
                    ble::OnClose::Drain => {
                        api.prevent_close();
                        let window = window.clone();
                        tauri::async_runtime::spawn(async move {
                            hub.drained().await;
                            let _ = window.close();
                        });
                    }
                }
            }
            tauri::WindowEvent::Destroyed => window.state::<Arc<serial::Service>>().shutdown(),
            _ => (),
        })
        .setup(|app| {
            let hidden = env::var("SMARTSOLE_VERIFY_HIDDEN").as_deref() == Ok("1");
            let root = data_root(
                env::var_os("SMARTSOLE_DATA_DIR").map(PathBuf::from),
                hidden,
                app.path().app_local_data_dir()?,
            )?;
            let basic_graphics = env::args_os().skip(1).any(|arg| arg == "--basic-graphics");
            let profile = root.join(if basic_graphics {
                "webview-basic"
            } else {
                "webview"
            });
            fs::create_dir_all(&profile)?;
            let instance = Uuid::new_v4();
            let bindings = binding::Bindings::new(root.join("diagnostics"), instance);
            app.manage(bindings.trials.clone());
            app.manage(Arc::new(serial::Service::new(bindings.clone())));
            app.manage(Arc::new(ble::Hub::new(bindings)));
            app.manage(Workbench {
                instance,
                root,
                basic_graphics,
            });
            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()));
            let window = if basic_graphics {
                window.additional_browser_args(
                    "--disable-gpu --disable-webgl --disable-accelerated-2d-canvas",
                )
            } else {
                window
            };
            window
                .title("Smartsole 4.0")
                .inner_size(1280., 800.)
                .min_inner_size(900., 560.)
                .center()
                .visible(!hidden)
                .focused(!hidden)
                .data_directory(profile)
                .on_navigation(local_entry)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            save_settings,
            serial::list_serial_ports,
            serial::inspect_serial_text,
            serial::serial_action,
            serial::subscribe_serial,
            serial::ack_serial,
            ble::ble_action,
            ble::subscribe_ble,
            ble::ack_ble,
            ble::review::list_ble_samples,
            ble::review::inspect_ble_sample,
            trial::trial_action,
            trial::subscribe_trial,
            trial::ack_trial
        ])
        .run(tauri::generate_context!())
        .expect("Smartsole 启动失败，请检查 WebView2 与本地数据目录权限");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_reads_do_not_reinitialize_or_create_trials() {
        let directory = tempfile::tempdir().unwrap();
        let workbench = Workbench {
            instance: Uuid::new_v4(),
            root: directory.path().to_owned(),
            basic_graphics: false,
        };
        let first = workbench.snapshot();
        let next = workbench.snapshot();
        assert_eq!(first.instance, next.instance);
        assert!(first.connected_sides.is_empty() && next.trial_id.is_none() && !next.saving);
        assert!(!first.settings_unreadable);
        assert_eq!(directory.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn hidden_launch_never_falls_back_to_the_normal_profile() {
        let root = env::temp_dir();
        assert!(data_root(None, true, root.clone()).is_err());
        assert!(data_root(Some("relative".into()), true, root.clone()).is_err());
        let isolated = root.join("独立配置");
        assert_eq!(
            data_root(Some(isolated.clone()), true, root).unwrap(),
            isolated
        );
    }

    #[test]
    fn block_external_navigation_and_non_entry_paths() {
        let parse = |address| local_entry(&tauri::Url::parse(address).unwrap());
        assert!(!parse("https://example.org/"));
        assert!(!parse("http://tauri.localhost.example.org/"));
        assert!(!parse("http://tauri.localhost/other.html"));
        assert!(!parse("http://127.0.0.1:1421/"));
        assert_eq!(parse("http://tauri.localhost/"), !tauri::is_dev());
        assert_eq!(parse("http://127.0.0.1:1420/"), tauri::is_dev());
    }
}
