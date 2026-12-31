//! RATE replies carry neither foot nor transaction ID. Fail closed on ambiguity.
use super::{
    Fault,
    ports::Config,
    protocol::{Packet, Reply, Side},
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio_serial::{DataBits, FlowControl, Parity, StopBits};
use uuid::Uuid;

const RECENT: Duration = Duration::from_secs(2);
const REPLY_LIMIT: Duration = Duration::from_secs(3);
#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub side: Side,
    pub hz: u8,
    pub ticket: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum State {
    Waiting,
    Available,
    Querying,
    Confirmed,
    Setting,
    Accepted,
    Rejected,
    Conflict,
    Timeout,
    Mismatch,
    Stale,
    WrongConfig,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct View {
    state: State,
    target: Option<Side>,
    confirmed_hz: Option<u8>,
    requested_hz: Option<u8>,
    ticket: Option<Uuid>,
}

impl View {
    pub(super) fn pending(&self) -> bool {
        matches!(self.state, State::Querying | State::Setting)
    }

    pub(super) fn rate_for(&self, side: Side) -> Option<u8> {
        self.confirmed_hz
            .filter(|_| self.target == Some(side) && self.state == State::Accepted)
    }
}

pub(super) struct Rate {
    view: View,
    last: Option<Instant>,
    consecutive: u32,
    pending: Option<Instant>,
}

impl Rate {
    pub fn new(actual: Config) -> Self {
        let host = actual.baud_rate == 512000
            && actual.data_bits == DataBits::Eight
            && actual.parity == Parity::None
            && actual.stop_bits == StopBits::One
            && actual.flow_control == FlowControl::None;
        Self {
            view: View {
                state: if host {
                    State::Waiting
                } else {
                    State::WrongConfig
                },
                target: None,
                confirmed_hz: None,
                requested_hz: None,
                ticket: None,
            },
            last: None,
            consecutive: 0,
            pending: None,
        }
    }

    fn locked(&self) -> bool {
        matches!(
            self.view.state,
            State::Conflict | State::Timeout | State::Mismatch | State::WrongConfig
        )
    }

    fn invalidate(&mut self, reason: State) {
        self.consecutive = 0;
        self.view.state = reason;
        self.pending = None;
        self.view.ticket = None;
        self.view.confirmed_hz = None;
    }

    fn expire(&mut self, now: Instant) {
        if self.locked() {
            return;
        }
        if self
            .pending
            .is_some_and(|t| now.duration_since(t) >= REPLY_LIMIT)
        {
            self.invalidate(State::Timeout);
        } else if self.last.is_some_and(|t| now.duration_since(t) >= RECENT) {
            self.invalidate(if self.pending.is_some() {
                State::Mismatch
            } else {
                State::Stale
            });
        }
    }

    pub fn observe(&mut self, packet: Packet, now: Instant) {
        self.expire(now);
        if self.locked() {
            return;
        }
        match packet {
            Packet::Frame(label, _) => {
                let side = label.foot();
                if self.view.target.is_some_and(|s| s != side) {
                    self.invalidate(State::Conflict);
                    self.view.target = None;
                    return;
                }
                self.view.target = Some(side);
                self.consecutive = self.consecutive.saturating_add(1);
                self.last = Some(now);
                if self.consecutive >= 2
                    && matches!(
                        self.view.state,
                        State::Waiting | State::Stale | State::Rejected
                    )
                {
                    self.view.state = State::Available;
                    self.view.ticket = Some(Uuid::new_v4());
                }
            }
            Packet::Notice | Packet::Bad(_) => {
                self.invalidate(if self.pending.is_some() {
                    State::Mismatch
                } else {
                    State::Stale
                });
            }
            Packet::Control(reply) => {
                // No implicit retries. Unsolicited replies cannot arm a write.
                if self.pending.take().is_none() {
                    self.invalidate(State::Mismatch);
                    return;
                }
                match (self.view.state, reply) {
                    (State::Querying, Reply::Rate(hz)) => {
                        self.view.state = State::Confirmed;
                        self.view.confirmed_hz = Some(hz);
                        self.pending = Some(now);
                    }
                    (State::Setting, Reply::Accepted(hz)) if Some(hz) == self.view.requested_hz => {
                        self.view.state = State::Accepted;
                        self.view.ticket = Some(Uuid::new_v4());
                        self.view.confirmed_hz = Some(hz);
                    }
                    (_, Reply::Rejected) => self.invalidate(State::Rejected),
                    _ => self.invalidate(State::Mismatch),
                }
            }
        }
    }

    pub fn snapshot(&mut self, now: Instant) -> View {
        self.expire(now);
        self.view.clone()
    }

    // A single explicit Send performs the query and exactly one conditional write.
    pub fn prepare(&mut self, request: Request, now: Instant) -> Result<&'static str, Fault> {
        self.expire(now);
        if self.view.target != Some(request.side)
            || self.view.ticket != Some(request.ticket)
            || !(1..=100).contains(&request.hz)
            || !matches!(self.view.state, State::Available | State::Accepted)
            || self.consecutive < 2
            || self.pending.is_some()
        {
            return Err(Fault::RateGuard);
        }
        self.view.state = State::Querying;
        self.view.requested_hz = Some(request.hz);
        self.view.confirmed_hz = None;
        self.view.ticket = None;
        self.pending = Some(now);
        Ok("RATE?\r\n")
    }

    pub fn after_read(&mut self, now: Instant, allowed: bool) -> Option<String> {
        self.expire(now);
        if self.view.state != State::Confirmed {
            return None;
        }
        if !allowed {
            self.invalidate(State::Mismatch);
            return None;
        }
        let hz = self.view.requested_hz?;
        self.view.state = State::Setting;
        self.view.confirmed_hz = None;
        self.pending = Some(now);
        Some(format!("RATE={hz}\r\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial::protocol::{Receiver, WireLabel};
    use std::time::UNIX_EPOCH;

    fn valid(rate: &mut Rate, label: WireLabel, now: Instant) {
        let line = format!(
            "{label:?},0.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,7.000000,8.000000,9.000000,10.000000,11.000000,3.81\r\n"
        );
        Receiver::default().receive(line.as_bytes(), now, UNIX_EPOCH, |p| rate.observe(p, now));
    }
    fn ready(now: Instant) -> (Rate, Request) {
        let mut rate = Rate::new(crate::serial::tests::config());
        valid(&mut rate, WireLabel::R, now);
        assert!(rate.snapshot(now).ticket.is_none());
        valid(&mut rate, WireLabel::R, now);
        let ticket = rate.snapshot(now).ticket.unwrap();
        (
            rate,
            Request {
                side: Side::L,
                hz: 50,
                ticket,
            },
        )
    }

    #[test]
    fn one_input_performs_guarded_query_then_write() {
        let now = Instant::now();
        for hz in [1, 50, 100] {
            let (mut rate, mut request) = ready(now);
            request.hz = hz;
            for invalid in [0, 101, 255] {
                assert!(
                    rate.prepare(
                        Request {
                            hz: invalid,
                            ..request
                        },
                        now
                    )
                    .is_err()
                );
            }
            assert!(
                rate.prepare(
                    Request {
                        side: Side::R,
                        ..request
                    },
                    now
                )
                .is_err()
            );
            assert!(
                rate.prepare(
                    Request {
                        ticket: Uuid::new_v4(),
                        ..request
                    },
                    now
                )
                .is_err()
            );
            assert_eq!(rate.prepare(request, now), Ok("RATE?\r\n"));
            assert!(rate.prepare(request, now).is_err());
            assert!(rate.after_read(now, true).is_none());
            rate.observe(Packet::Control(Reply::Rate(100)), now);
            assert_eq!(rate.after_read(now, true), Some(format!("RATE={hz}\r\n")));
            assert!(rate.after_read(now, true).is_none());
            assert_eq!(rate.snapshot(now).rate_for(Side::L), None);
            rate.observe(Packet::Control(Reply::Accepted(hz)), now);
            assert_eq!(rate.snapshot(now).rate_for(Side::L), Some(hz));
            assert!(rate.prepare(request, now).is_err());
        }
    }

    #[test]
    fn mixed_sides_stale_or_mismatched_replies_never_arm_another_write() {
        let now = Instant::now();
        let (mut rate, request) = ready(now);
        rate.prepare(request, now).unwrap();
        rate.observe(Packet::Control(Reply::Rate(80)), now);
        valid(&mut rate, WireLabel::L, now);
        assert!(rate.after_read(now, true).is_none());
        assert_eq!(rate.view.state, State::Conflict);
        let (mut rate, request) = ready(now);
        rate.prepare(request, now).unwrap();
        rate.observe(Packet::Control(Reply::Rate(80)), now);
        assert!(rate.after_read(now, false).is_none());
        let (mut rate, request) = ready(now);
        rate.prepare(request, now).unwrap();
        rate.observe(Packet::Control(Reply::Rate(100)), now + REPLY_LIMIT);
        assert!(rate.after_read(now + REPLY_LIMIT, true).is_none());
        assert_eq!(rate.view.state, State::Timeout);
        let (mut rate, request) = ready(now);
        rate.prepare(request, now).unwrap();
        rate.observe(Packet::Control(Reply::Rate(100)), now);
        rate.after_read(now, true).unwrap();
        rate.observe(Packet::Control(Reply::Accepted(51)), now);
        assert_eq!(rate.view.state, State::Mismatch);
        assert!(rate.view.confirmed_hz.is_none());
        let (mut rate, request) = ready(now);
        assert!(rate.prepare(request, now + RECENT).is_err());
        let mut config = crate::serial::tests::config();
        config.baud_rate = 9600;
        let mut wrong = Rate::new(config);
        valid(&mut wrong, WireLabel::R, now);
        valid(&mut wrong, WireLabel::R, now);
        assert_eq!(wrong.snapshot(now).state, State::WrongConfig);
        assert!(wrong.prepare(request, now).is_err());
    }
}
