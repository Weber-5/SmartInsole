use std::time::{Duration, Instant};

use tokio::{
    sync::{mpsc, oneshot, watch},
    time,
};
use uuid::Uuid;

use super::{
    Hub,
    capture::{Capture, Source},
    gatt::{Connection, Subscription},
    types::{Address, Arrival, Device, Fault, Feature, Operation, Phase, Result},
};
use crate::preview::{Observer, Signal};
use crate::{binding, serial::protocol::Receiver};

#[cfg(test)]
mod tests;

// Callback traffic and operator marks share one bounded acceptance order.
// Terminal errors use a separate signal so a full queue cannot hide a gap.
const QUEUE_SIZE: usize = 1024;
enum Input {
    Bytes {
        subscription: Uuid,
        time: Arrival,
        bytes: Result<Vec<u8>>,
    },
    Operator {
        operation: Operation,
        time: Arrival,
        reply: oneshot::Sender<Result<()>>,
    },
}

#[derive(Clone)]
pub(super) struct Control {
    tx: mpsc::Sender<Input>,
    end: watch::Sender<Option<Result<()>>>,
}

impl Control {
    fn terminate(&self, reason: Result<()>) {
        self.end.send_if_modified(|status| {
            if status.is_none() {
                *status = Some(reason);
                true
            } else {
                false
            }
        });
    }

    pub fn cancel(&self) {
        self.terminate(Ok(()));
    }

    pub fn send(&self, operation: Operation) -> Result<oneshot::Receiver<Result<()>>> {
        let (reply, result) = oneshot::channel();
        self.tx
            .try_send(Input::Operator {
                operation,
                time: Arrival::now(),
                reply,
            })
            .map_err(|_| Fault::Busy)?;
        Ok(result)
    }

    fn notify(&self, subscription: Uuid, time: Arrival, bytes: Result<Vec<u8>>) {
        if self
            .tx
            .try_send(Input::Bytes {
                subscription,
                time,
                bytes,
            })
            .is_err()
        {
            self.terminate(Err(Fault::Overflow));
        }
    }
}

struct Stream {
    id: Uuid,
    feature: Feature,
    preview: Observer,
    receiver: Receiver,
    sequence: u64,
}

impl Stream {
    fn new(id: Uuid, feature: Feature) -> Self {
        Self {
            id,
            feature,
            preview: Observer::new(Instant::now()),
            receiver: Receiver::ble(),
            sequence: 0,
        }
    }
}

pub(super) struct Worker {
    epoch: Uuid,
    control: Control,
    rx: mpsc::Receiver<Input>,
    end: watch::Receiver<Option<Result<()>>>,
    stream: Option<Stream>,
    handler: Option<Subscription>,
    capture: Option<Capture>,
}

impl Worker {
    pub fn new(epoch: Uuid) -> (Control, Self) {
        let (tx, rx) = mpsc::channel(QUEUE_SIZE);
        let (signal, end) = watch::channel(None);
        let control = Control { tx, end: signal };
        (
            control.clone(),
            Self {
                epoch,
                control,
                rx,
                end,
                stream: None,
                handler: None,
                capture: None,
            },
        )
    }

    async fn connect(
        hub: &Hub,
        epoch: Uuid,
        control: Control,
        address: Address,
    ) -> Result<Connection> {
        let mut connection = Connection::open(address, move || {
            control.terminate(Err(Fault::Disconnected));
        })
        .await?;
        hub.update(epoch, |s| s.phase = Phase::Discovering)?;
        let (services, skipped, features) = connection.discover().await?;
        hub.update(epoch, |s| {
            s.phase = Phase::Ready;
            s.services = services;
            s.skipped = skipped;
            s.features = features;
        })?;
        Ok(connection)
    }

    pub async fn run(mut self, hub: &Hub, device: Device) -> Result<()> {
        let connecting = Self::connect(hub, self.epoch, self.control.clone(), device.address);
        let connection = tokio::select! {
            biased;
            _ = self.end.changed() => return self.reason(),
            result = time::timeout(Duration::from_secs(35), connecting) => result.map_err(|_| Fault::Timeout)??,
        };
        let result = self.listen(hub, &connection).await;
        self.rx.close();
        if self.capture.is_some() {
            // A transport fault interrupts the sample even if the queue still
            // contains readable notifications. Preserve that accepted prefix.
            let mut reason = result.err().unwrap_or(Fault::Disconnected);
            if reason != Fault::Storage {
                while let Ok(event) = self.rx.try_recv() {
                    if let Input::Bytes {
                        subscription,
                        time,
                        bytes,
                    } = event
                        && let Err(fault) = self.receive(subscription, time, bytes).await
                    {
                        reason = fault;
                        break;
                    }
                }
            }
            let _ = self.finish_sample(hub, Arrival::now(), Some(reason)).await;
        }
        if let Some(handler) = self.handler.take()
            && connection.connected()
        {
            let removed = handler.stop().await;
            result.and(removed)
        } else {
            result
        }
    }

    fn reason(&self) -> Result<()> {
        self.end.borrow().unwrap_or(Err(Fault::Disconnected))
    }

    async fn listen(&mut self, hub: &Hub, connection: &Connection) -> Result<()> {
        let mut tick = time::interval(Duration::from_millis(150));
        let mut health = time::interval_at(
            time::Instant::now() + Duration::from_secs(2),
            Duration::from_secs(2),
        );
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        health.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = self.end.changed() => return self.reason(),
                _ = health.tick() => if !connection.connected() { return Err(Fault::Disconnected); },
                _ = tick.tick() => {
                    if let Some(capture) = &mut self.capture { capture.flush().await?; }
                    if self.stream.is_some() { self.publish(hub); }
                }
                event = self.rx.recv() => match event.ok_or(Fault::Disconnected)? {
                    Input::Bytes { subscription, time, bytes } => self.receive(subscription, time, bytes).await?,
                    Input::Operator { operation, time, reply } => {
                        let result = self.operate(hub, connection, operation, time).await;
                        self.publish(hub);
                        let _ = reply.send(result);
                        match result {
                            Err(Fault::Timeout | Fault::Disconnected | Fault::Unsubscribe) => return result,
                            Err(Fault::Storage) if self.capture.is_some() => return result,
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    fn publish(&mut self, hub: &Hub) {
        let now = Instant::now();
        let preview = self.stream.as_ref().map(|s| s.preview.snapshot(now));
        let readings = self.stream.as_mut().map(|s| s.receiver.snapshot(now));
        let recording = self.capture.as_ref().map(Capture::status);
        let _ = hub.update(self.epoch, |item| {
            item.preview = preview;
            item.readings = readings;
            item.recording = recording;
        });
    }

    async fn receive(&mut self, id: Uuid, time: Arrival, bytes: Result<Vec<u8>>) -> Result<()> {
        let Some(stream) = self.stream.as_mut().filter(|s| s.id == id) else {
            // A late callback from an unsubscribed or replaced handler.
            return Ok(());
        };
        let bytes = bytes?;
        stream.sequence += 1;
        stream.preview.notification(&bytes, time.at, time.wall);
        stream.receiver.receive(&bytes, time.at, time.wall, |_| {});
        if let Some(capture) = &mut self.capture {
            capture.notification(time, stream.sequence, &bytes).await?;
        }
        Ok(())
    }

    fn current(&mut self, subscription: Uuid) -> Result<&mut Stream> {
        self.stream
            .as_mut()
            .filter(|s| s.id == subscription)
            .ok_or(Fault::Stale)
    }

    fn detach(&mut self, subscription: Uuid) -> Result<()> {
        self.current(subscription)?;
        if self.capture.is_some() {
            return Err(Fault::Busy);
        }
        self.stream = None;
        Ok(())
    }

    async fn operate(
        &mut self,
        hub: &Hub,
        connection: &Connection,
        operation: Operation,
        time: Arrival,
    ) -> Result<()> {
        match operation {
            Operation::Subscribe { feature_id } => {
                if self.stream.is_some() {
                    return Err(Fault::Busy);
                }
                let feature = hub
                    .update(self.epoch, |s| {
                        let feature = s.features.iter().find(|f| f.id == feature_id).cloned();
                        if feature.is_some() {
                            s.phase = Phase::Subscribing;
                            s.selected = Some(feature_id);
                        }
                        feature
                    })?
                    .ok_or(Fault::Stale)?;
                let id = Uuid::new_v4();
                let sender = self.control.clone();
                let stream = Stream::new(id, feature);
                let result = connection
                    .subscribe(feature_id, move |time, bytes| {
                        sender.notify(id, time, bytes)
                    })
                    .await;
                match result {
                    Ok(handler) => {
                        self.handler = Some(handler);
                        self.stream = Some(stream);
                        hub.update(self.epoch, |s| {
                            s.phase = Phase::Subscribed;
                            s.subscription = Some(id);
                        })
                    }
                    Err(fault) => {
                        hub.update(self.epoch, |s| {
                            s.phase = Phase::Ready;
                            s.selected = None;
                        })?;
                        Err(fault)
                    }
                }
            }
            Operation::Unsubscribe { subscription } => {
                self.detach(subscription)?;
                hub.update(self.epoch, |s| {
                    s.phase = Phase::Unsubscribing;
                    s.readings = None;
                })?;
                self.handler.take().ok_or(Fault::Stale)?.stop().await?;
                hub.update(self.epoch, |s| {
                    s.phase = Phase::Ready;
                    s.side = None;
                    s.selected = None;
                    s.subscription = None;
                    s.preview = None;
                })
            }
            operation => self.diagnostic(hub, operation, time).await,
        }
    }

    async fn diagnostic(&mut self, hub: &Hub, operation: Operation, time: Arrival) -> Result<()> {
        match operation {
            Operation::SetSide {
                side: Some(side), ..
            } if !hub.bindings.trials.can_assign(side.foot()) => {
                Err(Fault::Binding("仅可为中断脚重新核验原鞋垫。"))
            }
            Operation::SetSide { side: None, .. } | Operation::Start { .. }
                if hub.bindings.trials.busy() =>
            {
                Err(Fault::Binding("正在记录试次，请先结束并保存。"))
            }
            Operation::Subscribe { .. } | Operation::Unsubscribe { .. } => Err(Fault::Stale),
            Operation::Preview {
                subscription,
                visible,
            } => {
                self.current(subscription)?.preview.set_visible(visible);
                Ok(())
            }
            Operation::SetSide { subscription, side } => {
                self.current(subscription)?;
                if self.capture.is_some() {
                    return Err(Fault::Busy);
                }
                hub.assign(self.epoch, side)?;
                self.current(subscription)?.receiver.reset_checks();
                Ok(())
            }
            Operation::Verify {
                subscription,
                request,
            } => {
                if self.capture.is_some() {
                    return Err(Fault::Busy);
                }
                let epoch = self.epoch;
                let stream = self.current(subscription)?;
                let source_id = hub.update(epoch, |s| {
                    if s.phase != Phase::Subscribed
                        || s.subscription != Some(subscription)
                        || s.side.map(|v| v.foot()) != Some(request.side)
                    {
                        return Err(Fault::Stale);
                    }
                    Ok(s.device.id)
                })??;
                let source = binding::Source::Ble {
                    connection_epoch: epoch,
                    source_id,
                    subscription_id: subscription,
                };
                stream
                    .receiver
                    .verify(&hub.bindings, source, request, time)
                    .await
                    .map_err(Fault::Binding)
            }
            Operation::Start {
                subscription,
                side,
                hardware,
                firmware,
            } => {
                if self.capture.is_some() {
                    return Err(Fault::Busy);
                }
                let stream = self.current(subscription)?;
                if stream.preview.signal(time.at) != Signal::Unverified {
                    return Err(Fault::NoNotifications);
                }
                let feature = stream.feature.clone();
                let device = hub.update(self.epoch, |s| {
                    if s.phase != Phase::Subscribed || s.side != Some(side) {
                        return Err(Fault::Stale);
                    }
                    s.saving = true;
                    Ok(s.device.id)
                })??;
                let source = Source {
                    host: hub.bindings.host,
                    origin: hub.origin,
                    device,
                    epoch: self.epoch,
                    subscription,
                    feature,
                    side,
                };
                let capture =
                    Capture::begin(&hub.bindings.directory, source, &hardware, &firmware, time)
                        .await;
                hub.update(self.epoch, |s| {
                    s.saving = false;
                    s.recording = capture.as_ref().ok().map(Capture::status);
                })?;
                self.capture = Some(capture?);
                Ok(())
            }
            Operation::Mark { sample_id, step } => {
                if self
                    .stream
                    .as_ref()
                    .is_none_or(|s| s.preview.signal(time.at) != Signal::Unverified)
                {
                    return Err(Fault::NoNotifications);
                }
                self.capture
                    .as_mut()
                    .ok_or(Fault::Stale)?
                    .mark(sample_id, step, time)
                    .await
            }
            Operation::Stop { sample_id } => {
                if self
                    .capture
                    .as_ref()
                    .is_none_or(|s| s.status().id != sample_id)
                {
                    return Err(Fault::Stale);
                }
                self.finish_sample(hub, time, None).await
            }
        }
    }

    async fn finish_sample(
        &mut self,
        hub: &Hub,
        time: Arrival,
        reason: Option<Fault>,
    ) -> Result<()> {
        let capture = self.capture.take().ok_or(Fault::Stale)?;
        let _ = hub.update(self.epoch, |s| {
            s.saving = true;
            s.recording = None;
        });
        let receipt = capture.finish(time, reason).await;
        let ok = receipt.verified;
        hub.remember(receipt);
        if ok { Ok(()) } else { Err(Fault::Verify) }
    }
}
