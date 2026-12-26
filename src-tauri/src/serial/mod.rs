mod capture;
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
    Recording,
    NoSource,
    BadMarker,
    Metadata,
    Storage,
    Verify,
    Overflow,
    Pending,
    Binding(&'static str),
}

impl Fault {
    fn error(self, request_id: Uuid) -> CommandError {
        let (code, message) = match self {
            Self::Binding(message) => ("SERIAL_BINDING", message),
            Self::Recording => ("SERIAL_RECORDING", "正在留样或校验文件，请先停止并保存。"),
            Self::NoSource => (
                "SERIAL_SOURCE",
                "无法确认来源。请核对所选足侧、供电和最近有效行，等待调频操作结束。",
            ),
            Self::BadMarker => (
                "SERIAL_MARKER",
                "标记已变化或这一段缺少有效行。请核对足侧、数据与当前动作。",
            ),
            Self::Metadata => (
                "SERIAL_METADATA",
                "版本只填简短型号或版本号，最长 32 字。请勿填写地址、路径或个人资料。",
            ),
            Self::Storage => (
                "SERIAL_STORAGE",
                "留样未能写入，请检查磁盘空间和目录权限。请保留已有文件。",
            ),
            Self::Verify => (
                "SERIAL_VERIFY",
                "留样回读校验失败，请保留本地文件并检查磁盘。",
            ),
            Self::Overflow => (
                "SERIAL_OVERFLOW",
                "留样队列已满或读取块不连续，已停止留样。请检查系统负载和磁盘。",
            ),
            Self::Pending => ("SERIAL_PENDING", "串口正在处理上一项操作，请稍后核对状态。"),
            Self::RateGuard => (
                "RATE_GUARD",
                "无法确认单脚来源或查询已过期。请确认只有目标鞋垫供电，重连主机并重新查询。",
            ),
            Self::RateWrite => (
                "RATE_WRITE",
                "串口命令写入失败，设备状态未知。已停止本次连接，请重连后先查询。",
            ),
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
            Self::Config => (
                "SERIAL_CONFIG",
                "串口参数无效或驱动拒绝配置。请恢复 4.0 预设或核对驱动支持的参数。",
            ),
            Self::Open => (
                "SERIAL_OPEN",
                "端口打开或配置失败。请核对驱动、波特率和占用情况，恢复 4.0 预设后重试。",
            ),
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
    sample: capture::View,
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
    Verify {
        epoch: Uuid,
        request: binding::Request,
    },
    Rate {
        epoch: Uuid,
        request: rate::Request,
    },
    Sample {
        epoch: Uuid,
        request: capture::Request,
    },
}

enum Request {
    Verify(binding::Request),
    Rate(rate::Request),
    Sample(capture::Request),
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
    sampling: bool,
}

struct Worker {
    epoch: Uuid,
    stop: oneshot::Receiver<()>,
    visibility: watch::Receiver<bool>,
    operations: mpsc::Receiver<Operation>,
    rate: rate::Rate,
    previous_epoch: Option<Uuid>,
    actual: Config,
    sample: Option<capture::Sample>,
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
            || s.sample.recording.is_some()
            || s.sample.saving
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
            sampling: false,
        });
        let (previous_epoch, recent) = self
            .feed
            .latest
            .borrow()
            .as_ref()
            .map(|s| (Some(s.epoch), s.sample.recent.clone()))
            .unwrap_or_default();
        self.feed.latest.send_replace(Some(Status {
            epoch,
            port,
            requested: config,
            actual: None,
            phase: Phase::Opening,
            preview: None,
            readings: None,
            rate: None,
            sample: capture::View::new(recent),
            error: None,
        }));
        Ok(Some(Worker {
            epoch,
            stop: stopped,
            visibility: visible,
            operations: receive,
            rate: rate::Rate::new(config),
            previous_epoch,
            actual: config,
            sample: None,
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
        if active.sampling
            && matches!(
                request,
                Request::Rate(_)
                    | Request::Verify(_)
                    | Request::Sample(capture::Request::Start { .. })
            )
        {
            return Err(Fault::Recording);
        }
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
        if active.sampling {
            return Err(Fault::Recording);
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

    // Serialize the close decision with Start. No file can be created between
    // the busy check and accepting the window close.
    pub fn request_close(&self, hub: &crate::ble::Hub) -> crate::ble::OnClose {
        use crate::ble::OnClose;
        let mut current = self.control.lock().unwrap();
        if let Some(active) = &current.active
            && active.sampling
        {
            self.publish(active.epoch, |s| s.sample.close_blocked = true);
            return OnClose::Wait;
        }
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

    fn reserve(&self, epoch: Uuid, ticket: Uuid) -> Result<(), Fault> {
        let mut current = self.control.lock().unwrap();
        let active = current
            .active
            .as_mut()
            .filter(|c| c.epoch == epoch && c.stop.is_some() && !c.sampling)
            .ok_or(Fault::Stale)?;
        let accepted = self.feed.latest.send_if_modified(|view| {
            let Some(s) = view.as_mut().filter(|s| {
                s.epoch == epoch && s.sample.ticket == ticket && s.phase == Phase::Connected
            }) else {
                return false;
            };
            s.sample.ticket = Uuid::new_v4();
            s.sample.available = capture::Availability::default();
            s.sample.saving = true;
            true
        });
        if !accepted {
            return Err(Fault::Stale);
        }
        active.sampling = true;
        Ok(())
    }

    fn release(&self, epoch: Uuid, receipt: Option<capture::Receipt>) {
        let mut current = self.control.lock().unwrap();
        if let Some(active) = current.active.as_mut().filter(|c| c.epoch == epoch) {
            active.sampling = false;
            self.publish(epoch, |s| {
                s.sample.close_blocked = false;
                s.sample.saving = false;
                s.sample.recording = None;
                if let Some(result) = receipt {
                    s.sample.recent.insert(0, result);
                    s.sample.recent.truncate(16);
                }
            });
        }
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
                s.sample.available = capture::Availability::default();
            }
        });
    }
}

struct Input {
    origin: Instant,
    observer: Observer,
    receiver: protocol::Receiver,
    sequence: u64,
}

impl Input {
    fn new() -> Self {
        let origin = Instant::now();
        Self {
            origin,
            observer: Observer::new(origin),
            receiver: protocol::Receiver::default(),
            sequence: 0,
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
        self.actual = actual;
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
        let mut input = Input::new();
        let result = self.pump(service, stream, live, &mut input).await;
        if self.sample.is_some() {
            let fault = result.err().unwrap_or(Fault::Lost);
            self.save(service, &input, Some(fault)).await;
        }
        result
    }

    async fn save(&mut self, service: &Service, input: &Input, fault: Option<Fault>) {
        if let Some(sample) = self.sample.take() {
            let time = Arrival::now();
            service.publish(self.epoch, |s| {
                s.sample.recording = Some(sample.status(time.at));
                s.sample.saving = true;
            });
            let receipt = sample
                .finish(time, input.receiver.has_partial_line(), fault)
                .await;
            service.release(self.epoch, Some(receipt));
        }
    }

    async fn operate(
        &mut self,
        service: &Service,
        input: &Input,
        request: capture::Request,
    ) -> Result<(), Fault> {
        let time = Arrival::now();
        match request {
            capture::Request::Start {
                ticket,
                mode,
                confirmed,
                hardware,
                firmware,
            } => {
                if self.sample.is_some() {
                    return Err(Fault::Recording);
                }
                if !confirmed
                    || !capture::Availability::check(&input.receiver, time.at, self.rate.pending())
                        .allows(mode)
                {
                    return Err(Fault::NoSource);
                }
                service.reserve(self.epoch, ticket)?;
                self.rate.disarm();
                let source = capture::Source {
                    host: service.bindings.host,
                    epoch: self.epoch,
                    previous_epoch: self.previous_epoch,
                    origin: input.origin,
                    sequence: input.sequence,
                    actual: self.actual,
                    partial: input.receiver.has_partial_line(),
                    prior_conflict: input.receiver.prior_conflict(input.origin),
                };
                match capture::Sample::begin(
                    &service.bindings.directory,
                    source,
                    mode,
                    &hardware,
                    &firmware,
                    time,
                )
                .await
                {
                    Ok(sample) => {
                        self.sample = Some(sample);
                        Ok(())
                    }
                    Err(e) => {
                        service.release(self.epoch, None);
                        Err(e)
                    }
                }
            }
            capture::Request::Mark { sample_id, step } => self
                .sample
                .as_mut()
                .ok_or(Fault::Stale)?
                .mark(sample_id, step, input.receiver.has_partial_line(), time),
            capture::Request::Stop { sample_id } => {
                if self
                    .sample
                    .as_ref()
                    .is_none_or(|sample| sample.id != sample_id)
                {
                    return Err(Fault::Stale);
                }
                self.save(service, input, None).await;
                Ok(())
            }
        }
    }

    async fn write_rate<R: AsyncWrite + Unpin>(
        &mut self,
        stream: &mut R,
        request: rate::Request,
    ) -> Result<(), Fault> {
        if self.sample.is_some() {
            return Err(Fault::Recording);
        }
        let command = self.rate.prepare(request, Instant::now())?;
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
        let available = capture::Availability::check(
            &input.receiver,
            now,
            self.rate.pending() || self.sample.is_some(),
        );
        let recording = self.sample.as_ref().map(|s| s.status(now));
        service.publish(self.epoch, |s| {
            s.preview = Some(view);
            s.readings = Some(readings);
            s.rate = Some(rate);
            s.sample.available = available;
            s.sample.recording = recording;
            s.sample.saving = false;
        });
    }

    fn receive(&mut self, input: &mut Input, bytes: &[u8], time: Arrival) -> Result<(), Fault> {
        input.sequence += 1;
        input.observer.receive(bytes, time.at, time.wall);
        let mut block = capture::Block::default();
        input
            .receiver
            .receive_indexed(bytes, time.at, time.wall, |packet, end| {
                self.rate.observe(packet, time.at);
                if let Some(sample) = self.sample.as_mut() {
                    sample.classify(&mut block, packet, end);
                }
            });
        if let Some(sample) = self.sample.as_mut() {
            sample.accept(time, input.sequence, bytes, block)?;
        }
        Ok(())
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
                _ = tick.tick() => {
                    if self.sample.as_ref().is_some_and(capture::Sample::failed) {return Err(Fault::Storage);}
                    self.publish(service, input);
                }
                Some(op) = self.operations.recv() => {
                    let result = match op.request {
                        Request::Sample(capture::Request::Start {..}) | Request::Rate(_)
                            if service.bindings.trials.busy() => Err(Fault::Binding("正在记录试次，请先结束并保存。")),
                        Request::Verify(_) if self.sample.is_some() => Err(Fault::Recording),
                        Request::Verify(request) => {
                            let source = binding::Source::Serial { connection_epoch: self.epoch };
                            input.receiver.verify(&service.bindings, source, request, Arrival::now())
                                .await.map_err(Fault::Binding)
                        }
                        Request::Rate(_) if !input.receiver.identifiable() => Err(Fault::RateGuard),
                        Request::Rate(request) => self.write_rate(stream, request).await,
                        Request::Sample(request) => self.operate(service, input, request).await,
                    };
                    self.publish(service, input);
                    let _ = op.reply.send(result);
                    if result == Err(Fault::RateWrite) || (self.sample.is_some() &&
                        matches!(result, Err(Fault::Overflow | Fault::Storage))) { return result; }
                }
                result = stream.read(&mut buf) => match result {
                    Ok(0) => return Err(Fault::Lost),
                    Ok(length) => self.receive(input, &buf[..length], Arrival::now())?,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err(Fault::Lost),
                },
            }
        }
    }
}

#[tauri::command]
pub fn inspect_serial_text(
    text: String,
    request_id: Uuid,
) -> Result<protocol::Summary, CommandError> {
    protocol::inspect(&text).ok_or(CommandError {
        request_id,
        code: "INVALID_DIAGNOSTIC_TEXT",
        scope: "serial",
        message: "请粘贴非空的串口文本，每次最多 64 KiB。",
        retryable: true,
    })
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
        Action::Verify { epoch, request } => {
            match service.dispatch(epoch, Request::Verify(request)) {
                Ok(reply) => reply.await.unwrap_or(Err(Fault::Stale)),
                Err(fault) => Err(fault),
            }
        }
        Action::Rate { epoch, request } => match service.dispatch(epoch, Request::Rate(request)) {
            Ok(reply) => reply.await.unwrap_or(Err(Fault::Stale)),
            Err(fault) => Err(fault),
        },
        Action::Sample { epoch, request } => {
            match service.dispatch(epoch, Request::Sample(request)) {
                Ok(reply) => reply.await.unwrap_or(Err(Fault::Stale)),
                Err(fault) => Err(fault),
            }
        }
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
