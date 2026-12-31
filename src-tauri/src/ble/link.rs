use std::time::{Duration, Instant};

use tokio::{
    sync::{mpsc, oneshot, watch},
    time,
};
use uuid::Uuid;

use super::{
    Hub,
    gatt::{Connection, Subscription},
    types::{Address, Arrival, Device, Fault, Operation, Phase, Result},
};
use crate::preview::Observer;
use crate::{binding, serial::protocol::Receiver};

#[cfg(test)]
mod tests;

// Callback traffic and source commands share one bounded acceptance order.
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
    preview: Observer,
    receiver: Receiver,
}

impl Stream {
    fn new(id: Uuid, epoch: Uuid, device: Uuid, hub: &Hub) -> Self {
        let source = binding::Source::Ble {
            connection_epoch: epoch,
            source_id: device,
            subscription_id: id,
        };
        Self {
            id,
            preview: Observer::new(Instant::now()),
            receiver: Receiver::live(&hub.bindings, source),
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
                    if self.stream.is_some() { self.publish(hub); }
                }
                event = self.rx.recv() => match event.ok_or(Fault::Disconnected)? {
                    Input::Bytes { subscription, time, bytes } => self.receive(subscription, time, bytes)?,
                    Input::Operator { operation, time, reply } => {
                        let result = self.operate(hub, connection, operation, time).await;
                        self.publish(hub);
                        let _ = reply.send(result);
                        if let Err(Fault::Timeout | Fault::Disconnected | Fault::Unsubscribe) = result {
                            return result;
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
        let _ = hub.update(self.epoch, |item| {
            item.preview = preview;
            item.readings = readings;
        });
    }

    fn receive(&mut self, id: Uuid, time: Arrival, bytes: Result<Vec<u8>>) -> Result<()> {
        let Some(stream) = self.stream.as_mut().filter(|s| s.id == id) else {
            // A late callback from an unsubscribed or replaced handler.
            return Ok(());
        };
        let bytes = bytes?;
        stream.preview.notification(&bytes, time.at, time.wall);
        stream.receiver.receive(&bytes, time.at, time.wall, |_| {});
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
                let device = hub.update(self.epoch, |s| {
                    if !s.features.iter().any(|f| f.id == feature_id) {
                        return Err(Fault::Stale);
                    }
                    s.phase = Phase::Subscribing;
                    s.selected = Some(feature_id);
                    Ok(s.device.id)
                })??;
                let id = Uuid::new_v4();
                let sender = self.control.clone();
                let stream = Stream::new(id, self.epoch, device, hub);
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
                    s.selected = None;
                    s.subscription = None;
                    s.preview = None;
                })
            }
            Operation::Preview {
                subscription,
                visible,
            } => {
                self.current(subscription)?.preview.set_visible(visible);
                Ok(())
            }
            Operation::Configure {
                subscription,
                request,
            } => self
                .current(subscription)?
                .receiver
                .configure(request, time)
                .map_err(Fault::Binding),
        }
    }
}
