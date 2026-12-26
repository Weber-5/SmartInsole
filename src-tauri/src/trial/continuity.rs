//! Half-open recording intervals. The union is shared by the live clock,
//! sealed record and arbitrary offline selections.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Cause {
    Silent,
    Disconnected,
    Invalidated,
    Delayed,
    Verified,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Change {
    pub side: Side,
    pub cause: Cause,
    pub from_ns: i64,
    pub until_ns: Option<i64>,
    pub device: Option<Value>,
}

#[derive(Clone, Default)]
pub(super) struct Coverage {
    pauses: Vec<(i64, Option<i64>)>,
    gaps: [Vec<(i64, Option<i64>)>; 2],
}

const ORDER: &str = "中断或暂停边界不一致，请核对试次。";

fn begin(list: &mut Vec<(i64, Option<i64>)>, at: i64) -> Result<()> {
    if at < 0
        || list
            .last()
            .is_some_and(|(_, end)| end.is_none_or(|v| v > at))
    {
        return Err(ORDER);
    }
    list.push((at, None));
    Ok(())
}

fn finish(list: &mut [(i64, Option<i64>)], at: i64) -> Result<()> {
    let span = list
        .last_mut()
        .filter(|(start, end)| *start <= at && end.is_none())
        .ok_or(ORDER)?;
    span.1 = Some(at);
    Ok(())
}

impl Coverage {
    pub fn pause(&mut self, at: i64) -> Result<()> {
        begin(&mut self.pauses, at)
    }
    pub fn resume(&mut self, at: i64) -> Result<()> {
        finish(&mut self.pauses, at)
    }
    pub fn open(&mut self, side: Side, at: i64) -> Result<()> {
        begin(&mut self.gaps[side.index()], at)
    }
    pub fn close(&mut self, side: Side, at: i64) -> Result<()> {
        finish(&mut self.gaps[side.index()], at)
    }
    pub fn lost(&self, side: Side) -> bool {
        self.gaps[side.index()]
            .last()
            .is_some_and(|s| s.1.is_none())
    }
    pub fn interrupted(&self, scope: Scope) -> bool {
        [Side::L, Side::R]
            .into_iter()
            .all(|side| !scope.includes(side) || self.lost(side))
    }

    pub fn apply(&mut self, event: &Event, scope: Scope) -> Result<()> {
        let at = event.at_ns;
        match (event.kind, &event.change) {
            (Kind::Pause, None) => self.pause(at),
            (Kind::Resume, None) => self.resume(at),
            (Kind::Start | Kind::End | Kind::Mark, None) => Ok(()),
            (kind, Some(c)) if scope.includes(c.side) && (0..=at).contains(&c.from_ns) => {
                match (kind, c.cause) {
                    (Kind::Lost, Cause::Silent | Cause::Disconnected | Cause::Invalidated)
                        if c.until_ns.is_none() && c.device.is_none() =>
                    {
                        self.open(c.side, c.from_ns)
                    }
                    (Kind::Restored, Cause::Verified)
                        if c.device.as_ref().is_some_and(|v| {
                            v["side"] == serde_json::json!(c.side)
                                && v["wireLabel"] == serde_json::json!(c.side.wire())
                                && v["binding"]
                                    .as_str()
                                    .is_some_and(|id| Uuid::parse_str(id).is_ok())
                        }) =>
                    {
                        self.close(c.side, at)
                    }
                    (Kind::Delay, Cause::Delayed) if c.until_ns.is_some_and(|v| v <= at) => {
                        self.open(c.side, c.from_ns)?;
                        self.close(c.side, c.until_ns.ok_or(ORDER)?)
                    }
                    _ => Err(ORDER),
                }
            }
            _ => Err(ORDER),
        }
    }

    // Sweep both feet's unavailable ranges. Shared pauses and concurrent gaps
    // subtract once, even when the selection starts inside an open interval.
    pub fn times(&self, scope: Scope, from: i64, until: i64) -> (i64, [i64; 2]) {
        let mut edges = Vec::new();
        for (list, mask) in [(&self.pauses, 3), (&self.gaps[0], 1), (&self.gaps[1], 2)] {
            for &(start, end) in list {
                let (a, b) = (start.max(from), end.unwrap_or(until).min(until));
                if b > a {
                    edges.push((a, mask));
                    edges.push((b, -mask));
                }
            }
        }
        edges.sort_unstable();
        let mut blocked = [i32::from(scope == Scope::R), i32::from(scope == Scope::L)];
        let mut last = from;
        let mut active = 0;
        let mut feet = [0; 2];
        for (at, delta) in edges.into_iter().chain([(until, 0i32)]) {
            let duration = at - last;
            if blocked.contains(&0) {
                active += duration;
            }
            for i in 0..2 {
                if blocked[i] == 0 {
                    feet[i] += duration;
                }
                if delta.abs() & (1 << i) != 0 {
                    blocked[i] += delta.signum();
                }
            }
            last = at;
        }
        (active, feet)
    }

    pub fn read(events: &[Event], scope: Scope) -> Result<Self> {
        let mut result = Self::default();
        for e in events {
            result.apply(e, scope)?;
        }
        Ok(result)
    }

    pub fn gaps(&self, events: &[Event]) -> Value {
        let mut pos = [0; 2];
        Value::Array(events.iter().filter(|e|matches!(e.kind,Kind::Lost|Kind::Delay))
            .filter_map(|event| {
                let c=event.change.as_ref()?;
                let i=c.side.index();
                let &(from,end)=self.gaps[i].get(pos[i])?;
                pos[i]+=1;
                Some(serde_json::json!({"id":event.id,"side":c.side,"cause":c.cause,"fromNs":from.to_string(),
                    "detectedNs":event.at_ns.to_string(),"untilNs":end.map(|n|n.to_string()),
                    "estimated":true,"missing":null}))
            }).collect())
    }
}

impl Session {
    pub(super) fn changed(&mut self, kind: Kind, change: Change, now: Arrival) -> Result<()> {
        let id = Uuid::new_v4();
        let mut event = self.event(id, kind, now);
        if kind == Kind::Restored
            && self.coverage.interrupted(self.progress.draft.side)
            && !self.paused
        {
            event.segment += 1;
        }
        let segment = event.segment;
        event.change = Some(change);
        let mut coverage = self.coverage.clone();
        coverage.apply(&event, self.progress.draft.side)?;
        self.tx
            .as_ref()
            .ok_or(BUSY)?
            .try_send(Entry::Event(event))
            .map_err(|_| OVERLOAD)?;
        self.controls.insert(id, kind);
        self.progress.segment = segment;
        self.coverage = coverage;
        Ok(())
    }

    pub(super) fn lose(&mut self, side: Side, cause: Cause) {
        if !self.active(side) {
            return;
        }
        let i = side.index();
        let now = Arrival::now();
        let cause = if now.at.duration_since(self.last[i]) >= SILENCE {
            Cause::Silent
        } else {
            cause
        };
        if self.progress.accepted == 0 {
            self.stop(Some(EMPTY));
            return;
        }
        let change = Change {
            side,
            cause,
            from_ns: self.ns(self.last[i]),
            until_ns: None,
            device: None,
        };
        if self.changed(Kind::Lost, change, now).is_err() {
            self.stop(Some(OVERLOAD));
            return;
        }
        self.progress.lost[i] = true;
        self.progress.causes[i] = Some(cause);
        self.interrupted = Some(LOSS);
        self.progress.message = Some(LOSS);
        if self.coverage.interrupted(self.progress.draft.side) {
            self.progress.phase = Phase::Interrupted;
        } else if self.progress.phase == Phase::Starting && self.progress.committed > 0 {
            self.progress.phase = Phase::Recording;
        }
    }

    pub(super) fn ns(&self, at: Instant) -> i64 {
        at.duration_since(self.start.at).as_nanos() as i64
    }
}

impl Recorder {
    pub fn can_assign(&self, side: Side) -> bool {
        self.state
            .lock()
            .unwrap()
            .session
            .as_ref()
            .is_none_or(|s| s.tx.is_some() && s.progress.lost[side.index()])
    }

    pub(super) fn restore(&self, id: Uuid, pin: Pin, device: Device) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let now = Arrival::now();
        let side = device.side;
        let i = side.index();
        let current = state.live[i].as_ref().ok_or(NO_SOURCE)?;
        if device.pin() != pin || current.pin != pin || now.at.duration_since(current.at) >= SILENCE
        {
            return Err(NO_SOURCE);
        }
        let s = state
            .session
            .as_mut()
            .filter(|s| {
                s.progress.id == id
                    && s.progress.lost[i]
                    && matches!(
                        s.progress.phase,
                        Phase::Interrupted | Phase::Paused | Phase::Recording
                    )
            })
            .ok_or(BUSY)?;
        let old = s.devices[i].as_ref().ok_or(NO_SOURCE)?;
        let same = match (old.source, device.source) {
            (Source::Serial { .. }, Source::Serial { .. }) => {
                old.endpoint["port"].as_str().is_some()
                    && old.endpoint["port"] == device.endpoint["port"]
            }
            (Source::Ble { source_id: a, .. }, Source::Ble { source_id: b, .. }) => a == b,
            _ => false,
        };
        if !same
            || old.binding == pin.receipt
            || old.ticket == pin.ticket
            || !s.progress.lost[1 - i]
                && s.devices[1 - i]
                    .as_ref()
                    .is_some_and(|other| !device.source.independent(other.source))
        {
            return Err("设备来源或核验代次不符，请用原设备重新核验。不确定时结束本试次。");
        }
        let mut draft = s.progress.draft.clone();
        draft.inputs[i] = Some(pin);
        device.check(&draft)?;
        let empty = s.coverage.interrupted(draft.side);
        let change = Change {
            side,
            cause: Cause::Verified,
            from_ns: s.ns(now.at),
            until_ns: None,
            device: Some(serde_json::json!(device)),
        };
        s.changed(Kind::Restored, change, now)?;
        s.devices[i] = Some(device);
        s.progress.draft = draft;
        s.last[i] = now.at;
        s.since[i] = now.at;
        s.progress.lost[i] = false;
        s.progress.causes[i] = None;
        if empty {
            if !s.paused {
                s.boundary = now.at;
            }
            s.progress.phase = Phase::Resuming;
        }
        if !s.progress.lost.contains(&true) {
            s.interrupted = None;
            s.progress.message = Some("来源已重新核验。中断区间保留在时间轴上。");
        }
        self.publish(s);
        Ok(())
    }
}
