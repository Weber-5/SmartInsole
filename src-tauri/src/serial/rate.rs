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
const ARM_LIMIT: Duration = Duration::from_secs(30);

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Query {
        side: Side,
        isolated: bool,
    },
    Set {
        side: Side,
        isolated: bool,
        hz: u8,
        ticket: Uuid,
    },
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
            .filter(|_| self.target == Some(side) && self.state == State::Confirmed)
    }
}

pub(super) struct Rate {
    view: View,
    last: Option<Instant>,
    consecutive: u32,
    pending: Option<Instant>,
    queried: Option<Instant>,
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
            queried: None,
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
        self.queried = None;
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
        } else if self
            .queried
            .is_some_and(|t| now.duration_since(t) >= ARM_LIMIT)
        {
            self.view.ticket = None;
            self.queried = None;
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
                if self.consecutive >= 2 && matches!(self.view.state, State::Waiting | State::Stale)
                {
                    self.view.state = State::Available;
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
                        self.queried = Some(now);
                        self.view.ticket = Some(Uuid::new_v4());
                    }
                    (State::Setting, Reply::Accepted(hz)) if Some(hz) == self.view.requested_hz => {
                        self.view.state = State::Accepted;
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

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn disarm(&mut self) {
        self.queried = None;
        self.view.ticket = None;
    }

    pub fn prepare(&mut self, request: Request, now: Instant) -> Result<String, Fault> {
        self.expire(now);
        let (Request::Query { side, isolated } | Request::Set { side, isolated, .. }) = request;
        if !isolated
            || self.locked()
            || self.view.target != Some(side)
            || self.consecutive < 2
            || self.pending.is_some()
        {
            return Err(Fault::RateGuard);
        }
        let command = match request {
            Request::Query { .. } => {
                self.view.state = State::Querying;
                "RATE?\r\n".to_owned()
            }
            Request::Set { hz, ticket, .. } => {
                if !(1..=100).contains(&hz) || self.view.ticket != Some(ticket) {
                    return Err(Fault::RateGuard);
                }
                self.view.state = State::Setting;
                self.view.requested_hz = Some(hz);
                format!("RATE={hz}\r\n")
            }
        };
        self.pending = Some(now);
        self.queried = None;
        self.view.ticket = None;
        self.view.confirmed_hz = None;
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial::protocol::{Receiver, WireLabel};
    use std::time::UNIX_EPOCH;
    const ASK: Request = Request::Query {
        side: Side::L,
        isolated: true,
    };
    fn command(ticket: Uuid, hz: u8) -> Request {
        Request::Set {
            side: Side::L,
            isolated: true,
            hz,
            ticket,
        }
    }
    fn valid(rate: &mut Rate, label: WireLabel, now: Instant) {
        let line = format!(
            "{label:?},0.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,7.000000,8.000000,9.000000,10.000000,11.000000,3.81\r\n"
        );
        Receiver::default().receive(line.as_bytes(), now, UNIX_EPOCH, |p| rate.observe(p, now));
    }
    fn single(now: Instant) -> Rate {
        let mut rate = Rate::new(crate::serial::tests::config());
        valid(&mut rate, WireLabel::R, now);
        valid(&mut rate, WireLabel::R, now);
        assert_eq!(rate.view.target, Some(Side::L));
        rate
    }
    fn queried(now: Instant) -> (Rate, Uuid) {
        let mut rate = single(now);
        assert_eq!(rate.prepare(ASK, now).unwrap().as_bytes(), b"RATE?\r\n");
        rate.observe(Packet::Control(Reply::Rate(100)), now);
        let ticket = rate.snapshot(now).ticket.unwrap();
        (rate, ticket)
    }

    #[test]
    fn target_and_physical_isolation_are_mandatory() {
        let now = Instant::now();
        let mut config = crate::serial::tests::config();
        let mut rx = Rate::new(config);
        assert_eq!(rx.prepare(ASK, now), Err(Fault::RateGuard));
        valid(&mut rx, WireLabel::R, now);
        assert!(rx.prepare(ASK, now).is_err());
        valid(&mut rx, WireLabel::R, now);
        assert!(
            rx.prepare(
                Request::Query {
                    side: Side::L,
                    isolated: false
                },
                now
            )
            .is_err()
        );
        assert!(
            rx.prepare(
                Request::Query {
                    side: Side::R,
                    isolated: true
                },
                now
            )
            .is_err()
        );
        assert!(rx.prepare(command(Uuid::new_v4(), 50), now).is_err());
        config.baud_rate = 9600;
        let mut wrong = Rate::new(config);
        for _ in 0..3 {
            valid(&mut wrong, WireLabel::R, now);
        }
        assert!(wrong.prepare(ASK, now).is_err());
    }

    #[test]
    fn one_shot_ticket_range_and_reply_validation() {
        for hz in [1, 50, 100] {
            let now = Instant::now();
            let (mut rx, ticket) = queried(now);
            for bad in [0, 101, 255] {
                assert!(rx.prepare(command(ticket, bad), now).is_err());
            }
            assert!(rx.prepare(command(Uuid::new_v4(), hz), now).is_err());
            assert_eq!(
                rx.prepare(command(ticket, hz), now).unwrap(),
                format!("RATE={hz}\r\n")
            );
            assert!(rx.prepare(ASK, now).is_err());
            rx.observe(Packet::Control(Reply::Accepted(hz)), now);
            assert_eq!(rx.view.state, State::Accepted);
            assert_eq!(rx.view.confirmed_hz, Some(hz));
            assert!(rx.prepare(command(ticket, hz), now).is_err());
        }
    }

    #[test]
    fn no_late_or_ambiguous_reply_can_confirm_a_change() {
        let t = Instant::now();
        let (mut rate, ticket) = queried(t);
        valid(&mut rate, WireLabel::L, t);
        valid(&mut rate, WireLabel::R, t);
        assert_eq!(rate.view.state, State::Conflict);
        assert!(rate.prepare(command(ticket, 50), t).is_err());
        let (mut rate, ticket) = queried(t);
        rate.prepare(command(ticket, 50), t).unwrap();
        rate.observe(Packet::Control(Reply::Accepted(51)), t);
        assert_eq!(rate.view.state, State::Mismatch);
        assert!(rate.view.confirmed_hz.is_none());
        let mut rate = single(t);
        rate.prepare(ASK, t).unwrap();
        rate.observe(Packet::Control(Reply::Rate(100)), t + REPLY_LIMIT);
        assert_eq!(rate.view.state, State::Timeout);
        assert!(rate.view.ticket.is_none());
        let (mut rate, ticket) = queried(t);
        for i in 1..=31 {
            valid(&mut rate, WireLabel::R, t + Duration::from_secs(i));
        }
        assert!(rate.prepare(command(ticket, 50), t + ARM_LIMIT).is_err());
        let (mut rate, ticket) = queried(t);
        rate.prepare(command(ticket, 50), t).unwrap();
        rate.observe(Packet::Control(Reply::Rejected), t);
        assert_eq!(rate.view.state, State::Rejected);
        assert!(rate.view.confirmed_hz.is_none());
    }
}
