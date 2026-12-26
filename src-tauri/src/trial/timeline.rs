//! The receiver and the operator share one ordered, bounded writer queue.
use super::*;
use std::path::Path;

const CHANGED: &str = "试次或采集状态已变更，请核对当前记录。";
const FULL: &str = "写入队列暂时繁忙，操作未生效，请核对状态后重试。";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Kind {
    Start,
    Mark,
    Pause,
    Resume,
    Lost,
    Restored,
    Delay,
    End,
}

pub(super) struct Event {
    pub id: Uuid,
    pub kind: Kind,
    pub accept_no: i64,
    pub after_record: i64,
    pub at_ns: i64,
    pub unix_ms: String,
    pub segment: i64,
    pub drops: [i64; 2],
    pub change: Option<Change>,
    pub note: String,
}

pub(super) struct Revision {
    pub id: Uuid,
    pub marker: Uuid,
    pub note: String,
}

pub(super) enum Entry {
    Sample(Sample),
    Event(Event),
    Note(Revision, SyncSender<Result<()>>),
}

impl Event {
    pub fn start(time: Arrival) -> Self {
        Self {
            id: Uuid::new_v4(),
            kind: Kind::Start,
            accept_no: 1,
            after_record: 0,
            at_ns: 0,
            unix_ms: time.unix_ms(),
            segment: 1,
            drops: [0; 2],
            change: None,
            note: String::new(),
        }
    }
}

impl Session {
    pub(super) fn next_accept(&self) -> i64 {
        // The start boundary is first. Record numbers continue to count samples only.
        self.progress.accepted + self.controls.len() as i64 + 2
    }

    pub(super) fn event(&self, id: Uuid, kind: Kind, time: Arrival) -> Event {
        Event {
            id,
            kind,
            accept_no: self.next_accept(),
            after_record: self.progress.accepted,
            at_ns: time.at.duration_since(self.start.at).as_nanos() as i64,
            unix_ms: time.unix_ms(),
            segment: self.progress.segment + i64::from(kind == Kind::Resume),
            drops: self.progress.boundary_drops,
            change: None,
            note: String::new(),
        }
    }
}

impl Recorder {
    pub(super) fn control(&self, id: Uuid, request: Uuid, kind: Kind) -> Result<()> {
        self.control_using(id, request, kind, Arrival::now)
    }

    pub(super) fn control_using(
        &self,
        id: Uuid,
        request: Uuid,
        kind: Kind,
        clock: impl FnOnce() -> Arrival,
    ) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let s = state
            .session
            .as_mut()
            .filter(|s| s.progress.id == id)
            .ok_or(CHANGED)?;
        if let Some(saved) = s.controls.get(&request) {
            return if *saved == kind { Ok(()) } else { Err(CHANGED) };
        }
        let now = clock();
        if !matches!(
            (s.progress.phase, kind),
            (Phase::Recording, Kind::Mark | Kind::Pause) | (Phase::Paused, Kind::Resume)
        ) {
            return Err(CHANGED);
        }
        if kind == Kind::Resume {
            for side in [Side::L, Side::R] {
                if s.active(side) && now.at.duration_since(s.last[side.index()]) >= SILENCE {
                    s.lose(side, Cause::Silent);
                    self.publish(s);
                }
            }
        }
        if s.coverage.interrupted(s.progress.draft.side) {
            return Err(CHANGED);
        }
        let event = s.event(request, kind, now);
        s.tx.as_ref()
            .ok_or(CHANGED)?
            .try_send(Entry::Event(event))
            .map_err(|_| FULL)?;
        s.controls.insert(request, kind);
        // Admission changes immediately. Only the writer may acknowledge a boundary.
        if kind == Kind::Pause {
            s.coverage.pause(s.ns(now.at))?;
            s.boundary = now.at;
            s.paused = true;
            s.progress.phase = Phase::Pausing;
        } else if kind == Kind::Resume {
            s.coverage.resume(s.ns(now.at))?;
            s.boundary = now.at;
            s.paused = false;
            s.progress.segment += 1;
            s.progress.phase = Phase::Resuming;
        }
        self.publish(s);
        Ok(())
    }

    pub(super) fn committed_event(&self, event: &Event) {
        let mut state = self.state.lock().unwrap();
        let Some(s) = state.session.as_mut() else {
            return;
        };
        let p = &mut s.progress;
        match event.kind {
            Kind::Pause if p.phase == Phase::Pausing => p.phase = Phase::Paused,
            Kind::Resume if p.phase == Phase::Resuming => p.phase = Phase::Recording,
            Kind::Restored if p.phase == Phase::Resuming => {
                p.phase = if s.paused {
                    Phase::Paused
                } else {
                    Phase::Recording
                }
            }
            Kind::Mark => {
                p.mark_count += 1;
                p.last_mark_ms = Some(event.at_ns as u64 / 1_000_000);
            }
            _ => (),
        }
        self.publish(s);
    }

    pub(super) fn annotate(
        &self,
        root: &Path,
        id: Uuid,
        marker: Uuid,
        request: Uuid,
        note: String,
    ) -> Result<()> {
        let note = note.trim();
        if note.chars().count() > 1000 || note.contains('\0') {
            return Err("标记备注最多 1000 字，请检查内容。");
        }
        let revision = Revision {
            id: request,
            marker,
            note: note.to_owned(),
        };
        let state = self.state.lock().unwrap();
        if let Some(s) = &state.session {
            if s.progress.id != id || s.controls.get(&marker) != Some(&Kind::Mark) {
                return Err(CHANGED);
            }
            let (reply, rx) = mpsc::sync_channel(1);
            s.tx.as_ref()
                .ok_or(BUSY)?
                .try_send(Entry::Note(revision, reply))
                .map_err(|_| FULL)?;
            drop(state);
            return rx.recv().map_err(|_| STORAGE)?;
        }
        drop(state);
        storage::annotate(root, id, &revision)
    }

    pub(super) fn keep_open(&self, id: Uuid) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let s = state
            .session
            .as_mut()
            .filter(|s| s.progress.id == id)
            .ok_or(CHANGED)?;
        s.progress.close_blocked = false;
        self.publish(s);
        Ok(())
    }

    pub(super) async fn finish_for_close(&self, id: Uuid) -> Result<()> {
        let mut updates = self.feed.latest.subscribe();
        {
            let mut state = self.state.lock().unwrap();
            let s = state
                .session
                .as_mut()
                .filter(|s| s.progress.id == id && s.progress.close_blocked)
                .ok_or(CHANGED)?;
            s.stop(None);
            self.publish(s);
        }
        loop {
            {
                let current = updates.borrow_and_update();
                let p = current.as_ref().filter(|p| p.id == id).ok_or(CHANGED)?;
                match p.phase {
                    Phase::Completed => return Ok(()),
                    Phase::Finalizing => (),
                    _ => return Err("试次未完整保存，已保留窗口，请核对记录。"),
                }
            }
            updates.changed().await.map_err(|_| STORAGE)?;
        }
    }
}
