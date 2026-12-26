use super::*;
use crate::{CommandError, Workbench, ble, serial};
use serde_json::json;
use std::path::Path;
use storage::{export, history, recovery};
use tauri::{State as AppState, ipc::Channel};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Info {
        repeat: Option<Uuid>,
    },
    Choose,
    ChooseDefault,
    Suggest {
        subject: String,
        activity: String,
    },
    Traces {
        after: u64,
    },
    Preflight {
        draft: Draft,
    },
    Start {
        draft: Draft,
    },
    Mark {
        id: Uuid,
    },
    Pause {
        id: Uuid,
    },
    Restore {
        id: Uuid,
        side: Side,
        pin: Pin,
    },
    Resume {
        id: Uuid,
    },
    Events {
        id: Uuid,
    },
    Annotate {
        id: Uuid,
        marker: Uuid,
        note: String,
    },
    KeepOpen {
        id: Uuid,
    },
    FinishForClose {
        id: Uuid,
    },
    Stop {
        id: Uuid,
    },
    List {
        filter: history::Filter,
    },
    Select {
        id: Uuid,
        selection: history::Selection,
    },
    Seek {
        id: Uuid,
        stamp: String,
        record: i64,
        step: i8,
    },
    ScanRecovery {
        custom: bool,
    },
    Repair {
        token: Uuid,
    },
    CopyTrial {
        id: Uuid,
    },
    ChooseExport,
    Export {
        id: Uuid,
        selection: Option<history::Selection>,
        folder: Option<Uuid>,
        format: export::Output,
    },
    ExportStatus {
        token: Uuid,
        cancel: bool,
    },
    ShowExport {
        token: Uuid,
    },
    PreviewRemoval {
        id: Uuid,
    },
    Remove {
        id: Uuid,
        token: Uuid,
    },
    Review {
        id: Uuid,
        from: i64,
    },
    Show {
        id: Uuid,
    },
}

fn choose_folder(title: &str) -> Result<Option<PathBuf>> {
    #[cfg(windows)]
    {
        let path = rfd::FileDialog::new().set_title(title).pick_folder();
        if let Some(p) = &path {
            storage::check_folder(p)?;
        }
        Ok(path)
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        Err(LOCATION)
    }
}

impl Recorder {
    fn info(&self, root: &Path, repeat: Option<Uuid>) -> Result<Value> {
        let recent = storage::recent(root)?;
        let original = repeat.map(|id| storage::repeat(root, id)).transpose()?;
        let mut selection = self.directory.lock().unwrap();
        let suggestion = original.map(|(path, number)| {
            *selection = Some(Directory {
                token: Uuid::new_v4(),
                path,
            });
            number
        });
        if repeat.is_none() {
            let saved = crate::settings::Preferences::read(root).unwrap_or_default();
            *selection = Some(Directory {
                token: Uuid::new_v4(),
                path: saved.directory.unwrap_or_else(|| root.join("trials")),
            });
        }
        let directory = selection.as_ref().ok_or(LOCATION)?;
        Ok(json!({"directory":directory, "recent":recent.map(|(id,_)|id), "suggestion":suggestion}))
    }

    pub(crate) fn save_preferences(
        &self,
        root: &Path,
        prefs: &crate::settings::Preferences,
        token: Option<Uuid>,
    ) -> Result<()> {
        let mut selected = self.chosen_default.lock().unwrap();
        if let Some(path) = &prefs.directory {
            let old = crate::settings::Preferences::read(root).unwrap_or_default();
            if old.directory.as_ref() != Some(path)
                && !selected
                    .as_ref()
                    .is_some_and(|d| Some(d.token) == token && &d.path == path)
            {
                return Err(LOCATION);
            }
            storage::probe(path)?;
        }
        prefs
            .write(root)
            .map_err(|_| "无法保存设置。请检查输入、目录权限和磁盘空间后重试。")?;
        *selected = None;
        *self.directory.lock().unwrap() = None;
        Ok(())
    }

    fn choose(&self, preference: bool) -> Result<Value> {
        if self.busy() {
            return Err(BUSY);
        }
        #[cfg(windows)]
        {
            let Some(path) = choose_folder("选择本机试次目录")? else {
                return Ok(Value::Null);
            };
            let directory = Directory {
                token: Uuid::new_v4(),
                path,
            };
            let mut data = json!(directory);
            if preference {
                data["spaceMiB"] = json!(storage::probe(&directory.path)? / 1_048_576);
                *self.chosen_default.lock().unwrap() = Some(directory);
            } else {
                *self.directory.lock().unwrap() = Some(directory);
            }
            Ok(data)
        }
        #[cfg(not(windows))]
        Err(LOCATION)
    }

    fn target(&self, token: Uuid) -> Result<PathBuf> {
        self.directory
            .lock()
            .unwrap()
            .as_ref()
            .filter(|d| d.token == token)
            .map(|d| d.path.clone())
            .ok_or(LOCATION)
    }

    fn execute(self: &Arc<Self>, app: &Context, request_id: Uuid, action: Action) -> Result<Value> {
        let root = &app.root;
        let start = matches!(action, Action::Start { .. });
        // Serialize file mutations with acquisition start, leaving cancellation
        // and the receiver's queue independent of long disk operations.
        let _guard = if matches!(
            action,
            Action::ScanRecovery { .. }
                | Action::Repair { .. }
                | Action::CopyTrial { .. }
                | Action::Start { .. }
                | Action::Preflight { .. }
                | Action::Export { .. }
                | Action::Remove { .. }
                | Action::Annotate { .. }
        ) {
            let lock = self
                .operations
                .try_lock()
                .map_err(|_| "正在处理其他文件操作，请稍后重试。")?;
            if self.state.lock().unwrap().closing {
                return Err(BUSY);
            }
            Some(lock)
        } else {
            None
        };
        match action {
            Action::Info { repeat } => self.info(root, repeat),
            Action::Choose => self.choose(false),
            Action::ChooseDefault => self.choose(true),
            Action::Suggest { subject, activity } => Ok(json!(storage::suggest(
                root,
                subject.trim(),
                activity.trim()
            )?)),
            Action::Traces { after } => Ok(self.traces(after)),
            Action::Mark { id } => self
                .control(id, request_id, Kind::Mark)
                .map(|()| json!(request_id)),
            Action::Pause { id } => self
                .control(id, request_id, Kind::Pause)
                .map(|()| json!(request_id)),
            Action::Restore { id, side, pin } => {
                let device = app
                    .serial
                    .trial_device(side)
                    .or_else(|| app.ble.trial_device(side))
                    .ok_or(NO_SOURCE)?;
                self.restore(id, pin, device)?;
                Ok(Value::Null)
            }
            Action::Resume { id } => self
                .control(id, request_id, Kind::Resume)
                .map(|()| json!(request_id)),
            Action::KeepOpen { id } => self.keep_open(id).map(|()| Value::Null),
            Action::FinishForClose { .. } => Err(BUSY),
            Action::Events { id } => storage::events(root, id),
            Action::Annotate { id, marker, note } => {
                self.annotate(root, id, marker, request_id, note)?;
                Ok(Value::Null)
            }
            Action::List { filter } => history::list(root, &filter),
            Action::Select { id, selection } => history::select(root, id, selection),
            Action::Seek {
                id,
                stamp,
                record,
                step,
            } => history::seek(root, id, &stamp, record, step),
            Action::ScanRecovery { custom } => {
                if self.busy() {
                    return Err(BUSY);
                }
                let path = if custom {
                    let Some(path) = choose_folder("选择保存试次的上级目录")? else {
                        return Ok(Value::Null);
                    };
                    path
                } else {
                    root.join("trials")
                };
                if !path.try_exists().map_err(|_| LOCATION)? {
                    return Err("没有找到默认试次目录。如使用自选位置，请检查其他目录。");
                }
                let plan = recovery::scan(root, &path)?;
                let summary = plan.describe();
                *self.repair.lock().unwrap() = Some((request_id, plan));
                Ok(json!({"token":request_id,"summary":summary}))
            }
            Action::Repair { token } => {
                if self.busy() {
                    return Err(BUSY);
                }
                let (_, plan) = self
                    .repair
                    .lock()
                    .unwrap()
                    .take()
                    .filter(|(t, _)| *t == token)
                    .ok_or("请先检查要修复的目录。")?;
                plan.apply(root)
            }
            Action::CopyTrial { id } => {
                if self.busy() {
                    return Err(BUSY);
                }
                let Some(path) = choose_folder("选择副本保存位置，核对后历史记录将切换至新目录")?
                else {
                    return Ok(Value::Null);
                };
                recovery::migrate(root, id, &path)
            }
            Action::ChooseExport => self.exports.choose(),
            Action::Export {
                id,
                selection,
                folder,
                format,
            } => {
                if self.busy() {
                    return Err(BUSY);
                }
                self.exports
                    .run(root, id, request_id, folder, selection, format)
            }
            Action::ExportStatus { token, cancel } => Ok(self.exports.status(token, cancel)),
            Action::PreviewRemoval { id } => {
                if self.busy() || self.exports.busy() {
                    return Err(BUSY);
                }
                let details = history::removal(root, id)?;
                *self.removal.lock().unwrap() = Some((id, request_id, details.clone()));
                Ok(json!({"token":request_id,"details":details}))
            }
            Action::Remove { id, token } => {
                if self.busy() || self.exports.busy() {
                    return Err(BUSY);
                }
                let (_, _, expected) = self
                    .removal
                    .lock()
                    .unwrap()
                    .take()
                    .filter(|(trial, nonce, _)| *trial == id && *nonce == token)
                    .ok_or("请重新确认删除范围。")?;
                history::remove(root, id, &expected)
            }
            Action::Review { id, from } => {
                if self.busy() {
                    return Err(BUSY);
                }
                storage::review(root, id, from)
            }
            Action::Show { id } | Action::ShowExport { token: id } => {
                let directory = if matches!(action, Action::ShowExport { .. }) {
                    self.exports.directory(id)?
                } else {
                    storage::location(root, id)?
                };
                let windows = std::env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .ok_or(LOCATION)?;
                std::process::Command::new(windows.join("explorer.exe"))
                    .arg(directory)
                    .spawn()
                    .map_err(|_| LOCATION)?;
                Ok(Value::Null)
            }
            Action::Stop { id } => {
                self.stop(id)?;
                Ok(Value::Null)
            }
            Action::Preflight { mut draft } | Action::Start { mut draft } => {
                if start
                    && let Some(p) = self.feed.latest.borrow().as_ref()
                    && p.request_id == request_id
                {
                    return Ok(json!(p.id));
                }
                if self.busy() {
                    return Err(BUSY);
                }
                if self.exports.busy() {
                    return Err("请等待导出完成后再开始采集。");
                }
                draft.validate()?;
                let directory = self.target(draft.directory)?;
                let space = match storage::preflight(root, &directory, &draft) {
                    Err(DUPLICATE) if !start => {
                        return Ok(
                            json!({"ok":false,"message":DUPLICATE,"suggestion":storage::next_number(root, &draft)?}),
                        );
                    }
                    result => result?,
                };
                let devices = [Side::L, Side::R].map(|side| {
                    if !draft.side.includes(side) {
                        return None;
                    }
                    app.serial
                        .trial_device(side)
                        .or_else(|| app.ble.trial_device(side))
                });
                if !start {
                    self.state
                        .lock()
                        .unwrap()
                        .ready(&draft, &devices, Instant::now())?;
                    return Ok(json!({"ok":true,"spaceMiB":space / 1_048_576}));
                }
                let record = Recording {
                    root: root.clone(),
                    directory,
                    id: Uuid::new_v4(),
                    draft,
                    devices,
                    host: app.host,
                    options: crate::settings::Preferences::read(root)
                        .map_err(|_| "设置文件无法读取，先在设置中核对并保存。")?
                        .experiment,
                    start: Arrival::now(),
                };
                Ok(json!(self.start(request_id, record)?))
            }
        }
    }
}

struct Context {
    root: PathBuf,
    host: Uuid,
    serial: Arc<serial::Service>,
    ble: Arc<ble::Hub>,
}

#[tauri::command]
pub async fn trial_action(
    window: tauri::WebviewWindow,
    workbench: AppState<'_, Workbench>,
    recorder: AppState<'_, Arc<Recorder>>,
    serial: AppState<'_, Arc<serial::Service>>,
    ble: AppState<'_, Arc<ble::Hub>>,
    request_id: Uuid,
    action: Action,
) -> std::result::Result<Value, CommandError> {
    let app = Context {
        root: workbench.root.clone(),
        host: workbench.instance,
        serial: serial.inner().clone(),
        ble: ble.inner().clone(),
    };
    let recorder = recorder.inner().clone();
    // Timestamp control clicks before any file IO or blocking-pool wait.
    let result = match action {
        Action::Mark { .. }
        | Action::Pause { .. }
        | Action::Resume { .. }
        | Action::KeepOpen { .. }
        | Action::Stop { .. } => recorder.execute(&app, request_id, action),
        Action::FinishForClose { id } => match recorder.finish_for_close(id).await {
            Ok(()) => window
                .close()
                .map(|()| Value::Null)
                .map_err(|_| "试次已保存，窗口未关闭。"),
            Err(message) => Err(message),
        },
        _ => tokio::task::spawn_blocking(move || recorder.execute(&app, request_id, action))
            .await
            .unwrap_or(Err(STORAGE)),
    };
    result.map_err(|message| CommandError {
        request_id,
        code: "TRIAL_FAILED",
        scope: "trial",
        message,
        retryable: true,
    })
}

#[tauri::command]
pub fn subscribe_trial(
    state: AppState<'_, Arc<Recorder>>,
    subscription_id: Uuid,
    channel: Channel<Option<Progress>>,
) {
    state.feed.subscribe(subscription_id, channel);
}

#[tauri::command]
pub fn ack_trial(state: AppState<'_, Arc<Recorder>>, subscription_id: Uuid) {
    state.feed.acknowledge(subscription_id);
}
