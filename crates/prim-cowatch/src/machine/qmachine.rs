//! The shared queue's half of the follower (`queue.rs` has the record and its rules; the arbiter
//! applies edits and writes it). A member holds the room's record for its view and sends its edits
//! one at a time (stop and wait), so a request id is never applied out of order.

use super::*;
use crate::queue::*;
use std::collections::VecDeque;

/// One edit waiting to be sent.
pub(super) struct QPending {
    pub req_id: u32,
    pub op: QueueOp,
    pub deadline_us: u64,
    pub next_try_us: u64,
    pub attempt: usize,
    pub sent_to: Option<AuthKey>,
}

/// What a UI draws.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueView {
    pub rev: u32,
    pub writer: Key,
    pub entries: Vec<Entry>,
    pub cur: u32,
    pub repeat: Repeat,
    pub shuffle: bool,
    /// Edits sent and not yet answered (an add shows as a pending row until it is).
    pub pending: Vec<QueueOp>,
}

#[derive(Default)]
pub(super) struct QState {
    pub room: Option<(Key, Ver, QueueRec)>,
    /// `room/queue` holds a record of a version this build cannot read.
    pub newer: bool,
    pub out: VecDeque<QPending>,
    pub next_req: u32,
    pub in_flight: BTreeMap<u64, u32>,
}

impl Cowatch {
    pub(super) fn store_queue(&mut self, writer: Key, version: Ver, value: &[u8]) {
        match QueueRec::decode(value) {
            Ok(q) => {
                self.q.newer = false;
                self.q.room = Some((writer, version, q));
            }
            Err(DecodeError::Version) if value.first().is_some_and(|v| *v < crate::queue::QVER) => {
                self.q.room = None;
                self.q.newer = false;
            }
            Err(DecodeError::Version) => self.q.newer = true,
            Err(_) => {}
        }
    }

    /// Whether queue edits go to the room's queue: the switch is on here and there is a coordinator.
    pub fn queue_capable(&self) -> bool {
        self.cfg.shared_queue && self.auth().is_some()
    }

    pub fn queue_view(&self) -> Option<QueueView> {
        let (writer, _, q) = self.q.room.as_ref()?;
        Some(QueueView {
            rev: q.rev,
            writer: *writer,
            entries: q.entries.clone(),
            cur: q.cur,
            repeat: q.repeat,
            shuffle: q.shuffle,
            pending: self.q.out.iter().map(|p| p.op.clone()).collect(),
        })
    }

    /// The version of the room's queue record in this view (changes whenever the record does).
    pub fn queue_version(&self) -> Option<Ver> {
        self.q.room.as_ref().map(|q| q.1)
    }

    pub(super) fn queue_command(&mut self, now_us: u64, op: QueueOp, out: &mut Vec<Action>) {
        if !self.cfg.shared_queue {
            out.push(Action::Notice(Notice::QueueUnavailable));
            return;
        }
        if self.q.newer {
            out.push(Action::Notice(Notice::QueueNewer));
            return;
        }
        // Links only: a file name means something different on every member's machine.
        if matches!(&op, QueueOp::Add { kind, .. } if *kind != SourceKind::Url) {
            out.push(Action::Notice(Notice::QueueRefused(Refusal::BadLink)));
            return;
        }
        if self.q.out.len() >= 16 {
            out.push(Action::Notice(Notice::QueueRefused(Refusal::Full)));
            return;
        }
        let req_id = self.q.next_req.max(1);
        self.q.next_req = (req_id + 1).min(ID_LIMIT - 1);
        self.q.out.push_back(QPending { req_id, op, deadline_us: now_us + self.cfg.request_ttl_ms * 1000, next_try_us: now_us, attempt: 0, sent_to: None });
    }

    /// Send the edit at the front of the line (to the coordinator, ours included).
    pub(super) fn queue_pump(&mut self, now_us: u64, out: &mut Vec<Action>) {
        if !self.cfg.shared_queue {
            return;
        }
        let Some(p) = self.q.out.front() else { return };
        if now_us >= p.deadline_us {
            self.q.out.pop_front();
            out.push(Action::Notice(Notice::ControlUnavailable));
            return;
        }
        let Some(auth) = self.auth() else { return };
        let rerouted = p.sent_to.is_some_and(|k| k != auth.key) && !self.cfg.faults.no_reroute;
        if now_us < p.next_try_us && !rerouted {
            return;
        }
        let p = self.q.out.front_mut().unwrap();
        let backoff = REQ_BACKOFF_MS[p.attempt.min(REQ_BACKOFF_MS.len() - 1)];
        p.attempt += 1;
        p.next_try_us = now_us + backoff * 1000;
        p.sent_to = Some(auth.key);
        let req_id = p.req_id;
        let payload = Control::QueueRequest { req_id, key: auth.key, op: p.op.clone() }.encode();
        let token = self.token();
        self.q.in_flight.insert(token, req_id);
        out.push(Action::Send { token, to: Dest::Coordinator, payload });
    }

    pub(super) fn queue_on_send_result(&mut self, now_us: u64, token: u64, outcome: SendOutcome) -> bool {
        let Some(req_id) = self.q.in_flight.remove(&token) else { return false };
        self.note_outcome(outcome);
        if outcome != SendOutcome::Delivered && self.q.out.front().is_some_and(|p| p.req_id == req_id) {
            if let Some(p) = self.q.out.front_mut() {
                let b = REQ_BACKOFF_MS[p.attempt.saturating_sub(1).min(REQ_BACKOFF_MS.len() - 1)];
                p.next_try_us = now_us + b * 1000 / 2;
            }
        }
        true
    }

    pub(super) fn on_queue_reply(&mut self, now_us: u64, req_id: u32, status: QueueStatus, rev: u32, out: &mut Vec<Action>) {
        if self.q.out.front().is_none_or(|p| p.req_id != req_id) {
            return;
        }
        match status {
            QueueStatus::Applied => {
                self.q.out.pop_front();
            }
            QueueStatus::BadRequest => {
                self.q.out.pop_front();
                out.push(Action::Notice(Notice::QueueUnavailable));
            }
            QueueStatus::Refused(why) => {
                self.q.out.pop_front();
                out.push(Action::Notice(Notice::QueueRefused(why)));
            }
            QueueStatus::Newer => {
                self.q.out.pop_front();
                out.push(Action::Notice(Notice::QueueNewer));
            }
            QueueStatus::Stale => {
                // The coordinator has applied a higher id from us (we restarted): ask again above it.
                if rev >= ID_LIMIT - 1 {
                    self.q.out.pop_front(); // not a request id of ours or anyone's
                } else if rev >= req_id {
                    self.q.next_req = self.q.next_req.max(rev + 1);
                    let id = self.q.next_req;
                    self.q.next_req = (id + 1).min(ID_LIMIT - 1);
                    let p = self.q.out.front_mut().unwrap();
                    p.req_id = id;
                    p.next_try_us = now_us;
                } else {
                    self.q.out.pop_front();
                }
            }
            QueueStatus::WrongAuthority => {
                self.q.out.front_mut().unwrap().next_try_us = now_us + 500_000;
            }
        }
    }
}
