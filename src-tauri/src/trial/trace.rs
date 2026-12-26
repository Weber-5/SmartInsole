//! Bounded preview of verified frames. A read never consumes the writer's data.
use super::*;
use std::collections::VecDeque;

const MAX_ROWS: usize = 6400;
const WINDOW_MS: f64 = 30_000.;

#[derive(Clone, Copy, Serialize)]
struct Point {
    #[serde(skip)]
    cursor: u64,
    ms: f64,
    values: Measurements,
}

pub(super) struct Trace {
    pub pin: Pin,
    pub at: Instant,
    rows: VecDeque<Point>,
}

impl Trace {
    pub fn new(pin: Pin, at: Instant) -> Self {
        Self {
            pin,
            at,
            rows: VecDeque::new(),
        }
    }

    pub fn push(&mut self, cursor: u64, at: Instant, ms: f64, values: Measurements) {
        self.at = at;
        while self.rows.len() >= MAX_ROWS
            || self.rows.front().is_some_and(|p| p.ms < ms - WINDOW_MS)
        {
            self.rows.pop_front();
        }
        self.rows.push_back(Point { cursor, ms, values });
    }
}

#[derive(Serialize)]
struct Preview {
    pin: Pin,
    rows: Vec<Point>,
}

impl Recorder {
    pub(super) fn traces(&self, after: u64) -> Value {
        let state = self.state.lock().unwrap();
        let now = self.origin.elapsed().as_secs_f64() * 1000.;
        let cursor = state.cursor;
        let feet = state.live.each_ref().map(|slot| {
            let trace = slot.as_ref()?;
            let start = trace
                .rows
                .partition_point(|p| p.cursor <= after || p.ms < now - WINDOW_MS);
            Some(Preview {
                pin: trace.pin,
                rows: trace.rows.range(start..).copied().collect(),
            })
        });
        drop(state);
        serde_json::json!({"cursor":cursor,"nowMs":now,"feet":feet})
    }
}
