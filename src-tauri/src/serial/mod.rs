mod ports;
pub(crate) mod protocol;
mod rate;
#[cfg(test)]
mod tests;

use std::{
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) use ports::{Config, Port};
use serde::{Deserialize, Serialize};
use tauri::{State, ipc::Channel};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{mpsc, oneshot, watch},
    time,
};
use tokio_serial::SerialPort;
use uuid::Uuid;

use crate::{
    CommandError, binding,
    diagnostics::Arrival,
    feed::Feed,
    preview::{Observer, Preview},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    Enumerate,
    Busy,
    Missing,
    Config,
    Open,
    ReadBack,
    Lost,
    Active,
    Stale,
    RateGuard,
    RateWrite,
    Pending,
    Binding(&'static str),
}

impl Fault {
    fn error(self, request_id: Uuid) -> CommandError {
        let (code, message) = match self {
            Self::Binding(message) => ("SERIAL_BINDING", message),
            Self::Pending => ("SERIAL_PENDING", "串口正在处理上一项操作，请稍后核对状态。"),
            Self::RateGuard => ("RATE_GUARD", "仅可为单一有效来源设置 1–100 Hz。"),
            Self::RateWrite => ("RATE_WRITE", "采样率发送失败，请重连串口。"),
            Self::Enumerate => (
                "SERIAL_ENUMERATION",
                "无法读取串口列表。请检查设备管理器中的驱动后刷新。",
            ),
            Self::Busy => (
                "SERIAL_BUSY",
                "端口被占用或无权访问。请关闭串口助手等程序，检查访问权限后重连。",
            ),
            Self::Missing => (
                "SERIAL_MISSING",
                "端口已消失或设备信息变化。请重新插入接收器，刷新后重新选择。",
            ),
            Self::Config => ("SERIAL_CONFIG", "串口参数无效或驱动拒绝配置。"),
            Self::Open => ("SERIAL_OPEN", "无法打开串口，请检查驱动、参数和端口占用。"),
            Self::ReadBack => (
                "SERIAL_READBACK",
                "无法读回实际串口参数，已释放端口。请检查驱动后重试。",
            ),
            Self::Lost => (
                "SERIAL_LOST",
                "串口读取中断。请检查接收器是否拔出，重新插入后刷新并重连。",
            ),
            Self::Active => (
                "SERIAL_ACTIVE",
                "已有串口正在使用。请先断开并等待释放，再更换端口。",
            ),
            Self::Stale => (
                "SERIAL_STALE",
                "连接已变化。请核对当前端口和连接代次后再操作。",
            ),
        };
        CommandError {
            request_id,
            code,
            scope: "serial",
            message,
            retryable: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Opening,
    Connected,
    Closing,
    Disconnected,
    Failed,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    epoch: Uuid,
    port: Port,
    requested: Config,
    actual: Option<Config>,
    phase: Phase,
    preview: Option<Preview>,
    readings: Option<protocol::Summary>,
    rate: Option<rate::View>,
    error: Option<CommandError>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Connect {
        port: Port,
        config: Config,
    },
    Disconnect {
        epoch: Uuid,
    },
    Preview {
        epoch: Uuid,
        visible: bool,
    },
    Configure {
        epoch: Uuid,
        request: binding::Request,
    },
    Rate {
        epoch: Uuid,
        request: rate::Request,
    },
}

enum Request {
    Configure(binding::Request),
    Rate(rate::Request),
}

struct Operation {
    request: Request,
    reply: oneshot::Sender<Result<(), Fault>>,
}

struct Control {
    epoch: Uuid,
    request_id: Uuid,
    stop: Option<oneshot::Sender<()>>,
    visibility: watch::Sender<bool>,
    operations: mpsc::Sender<Operation>,
}

struct Worker {
    epoch: Uuid,
    stop: oneshot::Receiver<()>,
    visibility: watch::Receiver<bool>,
    operations: mpsc::Receiver<Operation>,
    rate: rate::Rate,
}

#[derive(Default)]
struct Registry {
    active: Option<Control>,
    exiting: bool,
}

pub struct Service {
    control: Mutex<Registry>,
    feed: Feed<Option<Status>>,
    bindings: binding::Bindings,
}

impl Service {
    pub fn trial_device(&self, side: protocol::Side) -> Option<crate::trial::Device> {
        let state = self.feed.latest.borrow();
        let s = state.as_ref()?;
        let readings = s.readings.as_ref()?;
        if s.phase != Phase::Connected
            || readings.conflict.is_some()
            || s.rate.as_ref().is_some_and(rate::View::pending)
        {
            return None;
        }
        let source = binding::Source::Serial {
            connection_epoch: s.epoch,
        };
        let config = s.actual?;
        crate::trial::Device::from_reading(
            &readings.sides[side.index()],
            source,
            serde_json::json!({"port":s.port.name, "config":config, "confirmedRateHz":s.rate.as_ref().and_then(|r| r.rate_for(side))}),
        )
    }

    pub fn new(bindings: binding::Bindings) -> Self {
        Self {
            control: Mutex::default(),
            feed: Feed::new(None),
            bindings,
        }
    }

    fn begin(&self, request_id: Uuid, port: Port, config: Config) -> Result<Option<Worker>, Fault> {
        config.validate()?;
        let mut current = self.control.lock().unwrap();
        if current.exiting {
            return Err(Fault::Stale);
        }
        if let Some(active) = current.active.as_ref() {
            if active.request_id == request_id {
                return Ok(None);
            }
            return Err(Fault::Active);
        }
        let epoch = Uuid::new_v4();
        let (stop, stopped) = oneshot::channel();
        let (visibility, visible) = watch::channel(true);
        let (operations, receive) = mpsc::channel(1);
        current.active = Some(Control {
            epoch,
            request_id,
            stop: Some(stop),
            visibility,
            operations,
        });
        self.feed.latest.send_replace(Some(Status {
            epoch,
            port,
            requested: config,
            actual: None,
            phase: Phase::Opening,
            preview: None,
            readings: None,
            rate: None,
            error: None,
        }));
        Ok(Some(Worker {
            epoch,
            stop: stopped,
            visibility: visible,
            operations: receive,
            rate: rate::Rate::new(config),
        }))
    }

    fn publish(&self, epoch: Uuid, update: impl FnOnce(&mut Status)) {
        self.feed.latest.send_if_modified(|snapshot| {
            if let Some(s) = snapshot
                && s.epoch == epoch
                && matches!(s.phase, Phase::Opening | Phase::Connected)
            {
                update(s);
                true
            } else {
                false
            }
        });
    }

    fn set_preview(&self, epoch: Uuid, visible: bool) -> Result<(), Fault> {
        let current = self.control.lock().unwrap();
        let active = current
            .active
            .as_ref()
            .filter(|c| c.epoch == epoch && c.stop.is_some())
            .ok_or(Fault::Stale)?;
        active.visibility.send(visible).map_err(|_| Fault::Stale)
    }

    fn dispatch(
        &self,
        epoch: Uuid,
        request: Request,
    ) -> Result<oneshot::Receiver<Result<(), Fault>>, Fault> {
        let current = self.control.lock().unwrap();
        let active = current
            .active
            .as_ref()
            .filter(|c| c.epoch == epoch && c.stop.is_some())
            .ok_or(Fault::Stale)?;
        let (reply, response) = oneshot::channel();
        active
            .operations
            .try_send(Operation { request, reply })
            .map_err(|_| Fault::Pending)?;
        Ok(response)
    }

    fn disconnect(&self, expected: Option<Uuid>) -> Result<(), Fault> {
        let mut current = self.control.lock().unwrap();
        let Some(active) = current.active.as_mut() else {
            return Ok(());
        };
        if expected.is_some_and(|epoch| epoch != active.epoch) {
            return Err(Fault::Stale);
        }
        if let Some(stop) = active.stop.take() {
            self.publish(active.epoch, |s| s.phase = Phase::Closing);
            let _ = stop.send(());
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        let _ = self.disconnect(None);
    }

    pub fn request_close(&self, hub: &crate::ble::Hub) -> crate::ble::OnClose {
        use crate::ble::OnClose;
        let mut current = self.control.lock().unwrap();
        let decision = hub.request_close();
        if !matches!(decision, OnClose::Wait) {
            current.exiting = true;
            if let Some(active) = current.active.as_mut()
                && let Some(stop) = active.stop.take()
            {
                self.publish(active.epoch, |s| s.phase = Phase::Closing);
                let _ = stop.send(());
            }
        }
        decision
    }

    // Called only after the reader and its Windows handle have been dropped.
    fn finish(&self, epoch: Uuid, result: Result<(), Fault>) {
        let mut current = self.control.lock().unwrap();
        if current.active.as_ref().is_none_or(|c| c.epoch != epoch) {
            return;
        }
        let old = current.active.take().unwrap();
        self.feed.latest.send_modify(|snapshot| {
            if let Some(s) = snapshot {
                s.error = result
                    .err()
                    .filter(|_| old.stop.is_some())
                    .map(|f| f.error(old.request_id));
                s.phase = if s.error.is_some() {
                    Phase::Failed
                } else {
                    Phase::Disconnected
                };
                s.preview = None;
                s.readings = None;
                s.rate = None;
            }
        });
    }
}

struct Input {
    observer: Observer,
    receiver: protocol::Receiver,
}

impl Input {
    fn new(service: &Service, epoch: Uuid) -> Self {
        Self {
            observer: Observer::new(Instant::now()),
            receiver: protocol::Receiver::live(
                &service.bindings,
                binding::Source::Serial {
                    connection_epoch: epoch,
                },
            ),
        }
    }
}

impl Worker {
    async fn start(mut self, service: &Service, port: Port, config: Config) -> Result<(), Fault> {
        // Windows drivers can block during CreateFile. Never hold the service lock
        // or reuse this slot before the driver has returned and released the port.
        let (mut stream, actual) = tokio::task::spawn_blocking(move || ports::open(port, config))
            .await
            .map_err(|_| Fault::Open)??;
        if self.stop.try_recv().is_ok() {
            return Ok(());
        }
        self.rate = rate::Rate::new(actual);
        service.publish(self.epoch, |s| {
            s.actual = Some(actual);
            s.phase = Phase::Connected;
        });
        self.read(service, &mut stream, |port| port.bytes_to_read().is_ok())
            .await
    }

    async fn read<R: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        service: &Service,
        stream: &mut R,
        live: impl Fn(&R) -> bool,
    ) -> Result<(), Fault> {
        let mut input = Input::new(service, self.epoch);
        self.pump(service, stream, live, &mut input).await
    }

    async fn write_rate<R: AsyncWrite + Unpin>(stream: &mut R, command: &str) -> Result<(), Fault> {
        let write = async {
            stream.write_all(command.as_bytes()).await?;
            stream.flush().await
        };
        match time::timeout(Duration::from_secs(1), write).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Fault::RateWrite),
        }
    }

    fn publish(&mut self, service: &Service, input: &mut Input) {
        let now = Instant::now();
        let view = input.observer.snapshot(now);
        let readings = input.receiver.snapshot(now);
        let rate = self.rate.snapshot(now);
        service.publish(self.epoch, |s| {
            s.preview = Some(view);
            s.readings = Some(readings);
            s.rate = Some(rate);
        });
    }

    async fn pump<R: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        service: &Service,
        stream: &mut R,
        live: impl Fn(&R) -> bool,
        input: &mut Input,
    ) -> Result<(), Fault> {
        let mut buf = [0; 4096];
        let mut tick = time::interval(Duration::from_millis(160));
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut check = time::interval(Duration::from_secs(2));
        check.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = &mut self.stop => return Ok(()),
                change = self.visibility.changed() => {
                    if change.is_err() { return Ok(()); }
                    input.observer.set_visible(*self.visibility.borrow_and_update());
                    self.publish(service, input);
                }
                _ = check.tick() => if !live(stream) { return Err(Fault::Lost); },
                _ = tick.tick() => self.publish(service, input),
                Some(op) = self.operations.recv() => {
                    let result = match op.request {
                        Request::Configure(request) => input.receiver.configure(request, Arrival::now()).map_err(Fault::Binding),
                        Request::Rate(_) if service.bindings.trials.busy() => Err(Fault::Binding("录制中无法调频。")),
                        Request::Rate(_) if !input.receiver.identifiable() => Err(Fault::RateGuard),
                        Request::Rate(request) => match self.rate.prepare(request, Instant::now()) {
                            Ok(cmd) => Self::write_rate(stream, cmd).await,
                            Err(error) => Err(error),
                        },
                    };
                    self.publish(service, input);
                    let _ = op.reply.send(result);
                    if result == Err(Fault::RateWrite) { return result; }
                }
                result = stream.read(&mut buf) => match result {
                    Ok(0) => return Err(Fault::Lost),
                    Ok(length) => {
                        let now = Arrival::now();
                        input.observer.receive(&buf[..length], now.at, now.wall);
                        input.receiver.receive(&buf[..length], now.at, now.wall, |packet| self.rate.observe(packet, now.at));
                        // Decide only after the whole read: a later row can identify another foot.
                        if let Some(cmd) = self.rate.after_read(now.at, input.receiver.identifiable() && !service.bindings.trials.busy()) {
                            Self::write_rate(stream, &cmd).await?;
                        }
                    },
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err(Fault::Lost),
                },
            }
        }
    }
}

#[tauri::command]
pub async fn list_serial_ports(request_id: Uuid) -> Result<Vec<Port>, CommandError> {
    tokio::task::spawn_blocking(ports::enumerate)
        .await
        .unwrap_or(Err(Fault::Enumerate))
        .map_err(|f| f.error(request_id))
}

#[tauri::command]
pub async fn serial_action(
    service: State<'_, Arc<Service>>,
    request_id: Uuid,
    action: Action,
) -> Result<(), CommandError> {
    let service = Arc::clone(service.inner());
    let result = match action {
        Action::Connect { port, config } => {
            service
                .begin(request_id, port.clone(), config)
                .map(|worker| {
                    if let Some(worker) = worker {
                        tauri::async_runtime::spawn(async move {
                            let epoch = worker.epoch;
                            let result = worker.start(&service, port, config).await;
                            service.finish(epoch, result);
                        });
                    }
                })
        }
        Action::Disconnect { epoch } => service.disconnect(Some(epoch)),
        Action::Preview { epoch, visible } => service.set_preview(epoch, visible),
        Action::Configure { epoch, request } => {
            match service.dispatch(epoch, Request::Configure(request)) {
                Ok(reply) => reply.await.unwrap_or(Err(Fault::Stale)),
                Err(fault) => Err(fault),
            }
        }
        Action::Rate { epoch, request } => match service.dispatch(epoch, Request::Rate(request)) {
            Ok(reply) => reply.await.unwrap_or(Err(Fault::Stale)),
            Err(fault) => Err(fault),
        },
    };
    result.map_err(|fault| fault.error(request_id))
}

#[tauri::command]
pub fn subscribe_serial(
    service: State<'_, Arc<Service>>,
    subscription_id: Uuid,
    channel: Channel<Option<Status>>,
) {
    service.feed.subscribe(subscription_id, channel);
}

#[tauri::command]
pub fn ack_serial(service: State<'_, Arc<Service>>, subscription_id: Uuid) {
    service.feed.acknowledge(subscription_id);
}
