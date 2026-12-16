//! The shared queue's half of the machine (`queue.rs` has the record and its rules).
//!
//! Authority: applies requests in arrival order, writes the record, answers once the daemon took
//! the write, advances when the film it started ends, and finishes an advance a predecessor began.
//! Everyone else: holds a copy of the record (so it can take over), and sends its edits one at a
//! time (stop and wait), so a request id is never applied out of order.

use super::*;
use crate::queue::*;
use std::collections::{BTreeSet, VecDeque};

/// `member/<me>/cowqueue`: "I understand the shared queue". Only an authority that publishes it is sent queue requests.
pub const NAME_QCAP: &str = "cowqueue";

/// One edit waiting to be sent (or applied, if this member holds the authority when it is its turn).
pub(super) struct QPending {
    pub req_id: u32,
    pub op: QueueOp,
    pub deadline_us: u64,
    pub next_try_us: u64,
    pub attempt: usize,
}

/// A queue write in flight.
pub(super) struct QWrite {
    scope: WriteScope,
    prev: Option<(Key, QueueRec)>,
    rev: u32,
    /// Answer the sender once the daemon took the record.
    reply: Option<(Key, Control)>,
    /// A local edit to try again if the daemon refuses the write.
    retry: Option<QueueOp>,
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
    pub room: Option<(Key, QueueRec)>,
    pub acting: BTreeMap<Key, QueueRec>,
    pub ghost: Option<(Key, QueueRec)>,
    pub caps: BTreeSet<Key>,
    pub last_written: u32,
    /// This member just became the authority: look once at whether the film it holds already ended.
    pub takeover: bool,
    pub out: VecDeque<QPending>,
    pub next_req: u32,
    pub writes: BTreeMap<u64, QWrite>,
    pub in_flight: BTreeMap<u64, u32>,
    /// Memo of requests answered without a change (refusals), per sender, so a retry is answered the same.
    pub seen: BTreeMap<Key, (u32, QueueStatus, u32, u32)>,
}

impl Cowatch {
    // ----- record store ------------------------------------------------------------

    pub(super) fn store_queue(&mut self, room: bool, writer: Key, q: QueueRec) {
        if q.rev >= 0x8000_0000 {
            return; // hostile or corrupt: it would freeze the queue
        }
        self.q.ghost = None;
        let me = self.cfg.me;
        if room {
            if let Some((w, old)) = &self.q.room {
                if *w == me && writer == me && old.rev > q.rev {
                    return; // our own echo, behind what we wrote since
                }
            }
            self.q.room = Some((writer, q));
        } else {
            if let Some(old) = self.q.acting.get(&writer) {
                if writer == me && old.rev > q.rev {
                    return;
                }
            }
            self.q.acting.insert(writer, q);
        }
    }

    pub(super) fn drop_queue(&mut self, room: bool, writer: Option<Key>) {
        if let Some((w, q)) = self.q_effective().map(|(w, q)| (w, q.clone())) {
            let hit = if room { self.q.room.as_ref().is_some_and(|r| r.0 == w) } else { writer == Some(w) };
            if hit {
                self.q.ghost = Some((w, q));
            }
        }
        if room {
            self.q.room = None;
        } else if let Some(w) = writer {
            self.q.acting.remove(&w);
        }
    }

    /// Highest revision wins; at equal revisions a room record beats an acting one, then the lowest writer.
    pub(super) fn q_effective(&self) -> Option<(Key, &QueueRec)> {
        let room = self.q.room.iter().map(|(w, q)| (*w, q, true));
        let acting = self.q.acting.iter().map(|(w, q)| (*w, q, false));
        room.chain(acting)
            .max_by_key(|(w, q, r)| (q.rev, *r, std::cmp::Reverse(*w)))
            .map(|(w, q, _)| (w, q))
            .or_else(|| self.q.ghost.as_ref().map(|(w, q)| (*w, q)))
    }

    fn q_max_rev(&self) -> u32 {
        let mut m = self.q.last_written;
        if let Some((_, q)) = &self.q.room {
            m = m.max(q.rev);
        }
        for q in self.q.acting.values() {
            m = m.max(q.rev);
        }
        if let Some((_, q)) = &self.q.ghost {
            m = m.max(q.rev);
        }
        m
    }

    /// Whether the member that holds the authority understands queue requests.
    pub fn queue_capable(&self) -> bool {
        self.auth.is_some_and(|a| a.key.holder == self.cfg.me || self.q.caps.contains(&a.key.holder))
    }

    pub fn queue_view(&self) -> Option<QueueView> {
        let (writer, q) = self.q_effective()?;
        Some(QueueView {
            rev: q.rev,
            writer,
            entries: q.entries.clone(),
            cur: q.cur,
            repeat: q.repeat,
            shuffle: q.shuffle,
            pending: self.q.out.iter().map(|p| p.op.clone()).collect(),
        })
    }

    // ----- writing (authority) ------------------------------------------------------

    /// Write `q` as the next revision under this member's scope. Returns the revision.
    fn write_queue(&mut self, mode: Mode, mut q: QueueRec, reply: Option<(Key, Control)>, retry: Option<QueueOp>, out: &mut Vec<Action>) -> (u32, u64) {
        let rev = self.q_max_rev().saturating_add(1);
        q.rev = rev;
        self.q.last_written = rev;
        let me = self.cfg.me;
        let scope = if mode == Mode::Coordinator { WriteScope::Room } else { WriteScope::Member };
        let prev = if scope == WriteScope::Room { self.q.room.clone() } else { self.q.acting.get(&me).cloned().map(|q| (me, q)) };
        let value = q.encode();
        let skip_write = self.cfg.faults.queue_no_write;
        if scope == WriteScope::Room {
            self.q.room = Some((me, q));
        } else {
            self.q.acting.insert(me, q);
        }
        self.q.ghost = None;
        let token = self.token();
        self.q.writes.insert(token, QWrite { scope, prev, rev, reply, retry });
        if skip_write {
            // The seeded fault: nobody else ever hears of it. The write "succeeds".
            self.q.writes.remove(&token);
        } else {
            out.push(Action::Write { token, scope, name: NAME_QUEUE, value });
        }
        (rev, token)
    }

    pub(super) fn on_queue_write_result(&mut self, now_us: u64, token: u64, ok: bool, out: &mut Vec<Action>) -> bool {
        let Some(w) = self.q.writes.remove(&token) else { return false };
        if ok {
            if let Some((to, c)) = w.reply {
                self.send_control(to, c, out);
            }
            return true;
        }
        // The daemon refused: we were not the one allowed to write. Undo; the sender (or, for our
        // own edit, we) ask again once the view has settled.
        let me = self.cfg.me;
        match w.scope {
            WriteScope::Room => {
                if self.q.room.as_ref().is_some_and(|(wr, q)| *wr == me && q.rev == w.rev) {
                    self.q.room = w.prev;
                }
            }
            WriteScope::Member => {
                if self.q.acting.get(&me).is_some_and(|q| q.rev == w.rev) {
                    match w.prev {
                        Some((_, q)) => {
                            self.q.acting.insert(me, q);
                        }
                        None => {
                            self.q.acting.remove(&me);
                        }
                    }
                }
            }
        }
        if let Some(op) = w.retry {
            self.queue_push(now_us, op, Some(now_us + 500_000));
        }
        if self.coord.is_some_and(|c| c.holder == me) {
            self.blocked.insert(me, (now_us, 0));
        }
        true
    }

    fn send_control(&mut self, to: Key, c: Control, out: &mut Vec<Action>) {
        let token = self.token();
        out.push(Action::Send { token, to: Dest::Member(to), payload: c.encode() });
    }

    // ----- applying a request (authority) ---------------------------------------------

    /// Apply `op` from `sender` as the authority and answer. `local`: the edit is this member's own
    /// (no reply to send; the answer is the notice or the new record).
    pub(super) fn queue_apply(&mut self, now_us: u64, sender: Key, req_id: u32, op: QueueOp, local: bool, out: &mut Vec<Action>) {
        let Some(auth) = self.auth else { return };
        let fresh = self.cfg.faults.queue_fresh_on_takeover && self.q_effective().is_some_and(|(w, _)| w != self.cfg.me);
        let base = if fresh { QueueRec::default() } else { self.q_effective().map(|(_, q)| q.clone()).unwrap_or_default() };
        let answer = |status: QueueStatus, rev: u32, id: u32| Control::QueueReply { req_id, status, rev, id };
        // Duplicates and replays: exactly-once, in order, per sender.
        let dedupe = !self.cfg.faults.queue_no_dedupe;
        if let Some(last) = base.last_applied(&sender).filter(|_| dedupe) {
            if req_id == last {
                let c = answer(QueueStatus::Applied, base.rev, 0);
                if !local {
                    self.send_control(sender, c, out);
                }
                return;
            }
            if req_id < last {
                let c = answer(QueueStatus::Stale, last, 0);
                if !local {
                    self.send_control(sender, c, out);
                }
                return;
            }
        }
        if let Some((r, status, rev, id)) = self.q.seen.get(&sender).copied().filter(|_| dedupe) {
            if r == req_id {
                if !local {
                    self.send_control(sender, answer(status, rev, id), out);
                }
                return;
            }
        }
        let mut q = base;
        match q.apply_with(&op, !self.cfg.faults.queue_no_cap) {
            Err(why) => {
                let status = QueueStatus::Refused(why);
                self.q.seen.insert(sender, (req_id, status, q.rev, 0));
                if local {
                    out.push(Action::Notice(Notice::QueueRefused(why)));
                } else {
                    self.send_control(sender, answer(status, q.rev, 0), out);
                }
            }
            Ok(eff) => {
                q.ack(sender, req_id);
                if eff.play.is_some() {
                    // The playback record is written right after this one, at the next revision.
                    q.cur_rev = if q.cur != 0 { self.max_rev().saturating_add(1) } else { 0 };
                }
                let retry = local.then(|| op.clone());
                // The answer goes out once the daemon took the record: until then the edit may still be undone.
                let (rev, token) = self.write_queue(auth.mode, q, None, retry, out);
                if !local {
                    if let Some(w) = self.q.writes.get_mut(&token) {
                        w.reply = Some((sender, answer(QueueStatus::Applied, rev, eff.created)));
                    }
                }
                if let Some((kind, source)) = eff.play {
                    self.apply_body_inner(now_us, Body { source: Some((kind, source)), ..Default::default() }, out);
                }
            }
        }
    }

    /// A body with a new source was applied by someone other than the queue: nothing of the queue plays now.
    pub(super) fn queue_detach_for(&mut self, kind: SourceKind, source: &[u8], out: &mut Vec<Action>) {
        let Some(auth) = self.auth else { return };
        let Some((_, q)) = self.q_effective() else { return };
        let Some(cur) = q.current() else { return };
        if cur.kind == kind && cur.source == source {
            return;
        }
        let mut q = q.clone();
        q.cur = 0;
        q.cur_rev = 0;
        self.write_queue(auth.mode, q, None, None, out);
    }

    // ----- ending and recovery (authority) ----------------------------------------------

    /// The film ended cleanly (every member sees it; only the authority acts).
    pub(super) fn queue_on_finished(&mut self, now_us: u64, out: &mut Vec<Action>) {
        if !self.is_authority() && !self.cfg.faults.queue_advance_any {
            return;
        }
        let Some(auth) = self.auth else { return };
        let Some((_, q)) = self.q_effective() else { return };
        let playing_rev = self.effective().map_or(0, |(_, i)| i.rev);
        // The playback record that carries the queue's playing entry has not landed: this end is
        // the previous film's, which was already advanced from.
        if playing_rev < q.cur_rev && !self.cfg.faults.queue_double_advance {
            return;
        }
        let mut q = q.clone();
        let Some(eff) = q.advance() else { return };
        let Some((kind, source)) = eff.play else { return };
        q.cur_rev = self.max_rev().saturating_add(1);
        self.write_queue(auth.mode, q, None, None, out);
        self.apply_body_inner(now_us, Body { source: Some((kind, source)), ..Default::default() }, out);
    }

    /// Run on every pass while this member holds the authority: take over a queue that lives in
    /// someone else's scope (or that nobody holds any more), and finish an advance whose playback
    /// write never landed.
    pub(super) fn queue_maintain(&mut self, now_us: u64, out: &mut Vec<Action>) -> bool {
        if !self.is_authority() {
            return false;
        }
        let Some(auth) = self.auth else { return false };
        let me = self.cfg.me;
        let Some((w, q)) = self.q_effective().map(|(w, q)| (w, q.clone())) else { return false };
        let in_scope = match auth.mode {
            Mode::Coordinator => self.q.room.as_ref().is_some_and(|(rw, _)| *rw == me) && w == me,
            Mode::Acting => w == me && self.q.acting.contains_key(&me),
        };
        let mut acted = false;
        let mut completed = false; // a half-done advance was finished just now: that is this film's end handled
        let mut q = q;
        if !in_scope {
            // Continue the same queue under our scope so everyone rekeys onto us.
            if self.cfg.faults.queue_fresh_on_takeover {
                q = QueueRec::default();
            }
            self.write_queue(auth.mode, q.clone(), None, None, out);
            acted = true;
            if let Some((_, nq)) = self.q_effective() {
                q = nq.clone();
            }
        }
        // The playing entry's playback has not landed (the previous authority wrote the queue and
        // went before the playback): write it.
        if let Some(cur) = q.current().cloned() {
            let playing = self.effective().map(|(_, i)| (i.rev, i.kind, i.source.clone()));
            let landed = playing.as_ref().is_some_and(|(rev, k, s)| *rev >= q.cur_rev && *k == cur.kind && *s == cur.source);
            let foreign = playing.as_ref().is_some_and(|(rev, k, s)| *rev >= q.cur_rev && (*k != cur.kind || *s != cur.source));
            if foreign {
                // Something else is playing now and the queue never heard (an older client's load).
                let mut nq = q.clone();
                nq.cur = 0;
                nq.cur_rev = 0;
                self.write_queue(auth.mode, nq, None, None, out);
                acted = true;
            } else if !landed && !self.cfg.faults.queue_no_complete {
                let mut nq = q.clone();
                nq.cur_rev = self.max_rev().saturating_add(1);
                self.write_queue(auth.mode, nq, None, None, out);
                self.apply_body_inner(now_us, Body { source: Some((cur.kind, cur.source)), ..Default::default() }, out);
                acted = true;
                completed = true;
            }
        }
        // The film ended while nobody who understood it held the authority (the last one went
        // around its end): the end is this member's to act on, once.
        if std::mem::take(&mut self.q.takeover) && self.finished && (!completed || self.cfg.faults.queue_double_advance) {
            self.queue_on_finished(now_us, out);
            acted = true;
        }
        acted
    }

    // ----- this member's own edits -------------------------------------------------------

    pub(super) fn queue_command(&mut self, now_us: u64, op: QueueOp, out: &mut Vec<Action>) {
        if !self.queue_capable() {
            out.push(Action::Notice(Notice::QueueUnavailable));
            return;
        }
        if self.q.out.len() >= 16 {
            out.push(Action::Notice(Notice::QueueRefused(Refusal::Full)));
            return;
        }
        if self.cfg.faults.queue_lww && !self.is_authority() {
            // The seeded fault: edit our copy and write it, as if we were the authority.
            let mut q = self.q_effective().map(|(_, q)| q.clone()).unwrap_or_default();
            if q.apply(&op).is_ok() {
                let mode = self.auth.map_or(Mode::Acting, |a| a.mode);
                self.write_queue(mode, q, None, None, out);
            }
            return;
        }
        self.queue_push(now_us, op, None);
    }

    fn queue_push(&mut self, now_us: u64, op: QueueOp, not_before_us: Option<u64>) {
        let req_id = self.q.next_req.max(1);
        self.q.next_req = req_id.saturating_add(1);
        self.q.out.push_back(QPending {
            req_id,
            op,
            deadline_us: now_us + self.cfg.request_ttl_ms * 1000,
            next_try_us: not_before_us.unwrap_or(now_us),
            attempt: 0,
        });
    }

    /// Send (or, as the authority, apply) the edit at the front of the line.
    pub(super) fn queue_pump(&mut self, now_us: u64, out: &mut Vec<Action>) {
        let Some(p) = self.q.out.front() else { return };
        if now_us >= p.deadline_us {
            self.q.out.pop_front();
            out.push(Action::Notice(Notice::ControlUnavailable));
            return;
        }
        if now_us < p.next_try_us {
            return;
        }
        let Some(auth) = self.auth else { return };
        if auth.key.holder == self.cfg.me {
            let p = self.q.out.pop_front().unwrap();
            let me = self.cfg.me;
            self.queue_apply(now_us, me, p.req_id, p.op, true, out);
            return;
        }
        if !self.q.caps.contains(&auth.key.holder) {
            let _ = self.q.out.pop_front();
            out.push(Action::Notice(Notice::QueueUnavailable));
            return;
        }
        let p = self.q.out.front_mut().unwrap();
        let backoff = REQ_BACKOFF_MS[p.attempt.min(REQ_BACKOFF_MS.len() - 1)];
        p.attempt += 1;
        p.next_try_us = now_us + backoff * 1000;
        let req_id = p.req_id;
        let payload = Control::QueueRequest { req_id, key: auth.key, op: p.op.clone() }.encode();
        let to = if auth.mode == Mode::Coordinator { Dest::Coordinator } else { Dest::Member(auth.key.holder) };
        let token = self.token();
        self.q.in_flight.insert(token, req_id);
        out.push(Action::Send { token, to, payload });
    }

    pub(super) fn queue_on_send_result(&mut self, now_us: u64, token: u64, outcome: SendOutcome) -> bool {
        let Some(req_id) = self.q.in_flight.remove(&token) else { return false };
        if outcome != SendOutcome::Delivered && self.q.out.front().is_some_and(|p| p.req_id == req_id) {
            if let Some(p) = self.q.out.front_mut() {
                let b = REQ_BACKOFF_MS[p.attempt.saturating_sub(1).min(REQ_BACKOFF_MS.len() - 1)];
                p.next_try_us = now_us + b * 1000 / 2;
            }
        }
        true
    }

    // ----- messages ----------------------------------------------------------------------

    pub(super) fn on_queue_request(&mut self, now_us: u64, from: Key, req_id: u32, key: AuthKey, op: QueueOp, out: &mut Vec<Action>) {
        let ok = self.auth.is_some_and(|a| a.key == key && a.key.holder == self.cfg.me);
        if !ok {
            self.send_control(from, Control::QueueReply { req_id, status: QueueStatus::WrongAuthority, rev: 0, id: 0 }, out);
            return;
        }
        // A member may play and queue what it likes (the room is its own trust domain), but only links:
        // a file name means something different on every member's machine.
        let bad = match &op {
            QueueOp::Add { kind, .. } | QueueOp::PlayNow { kind, .. } => *kind != SourceKind::Url,
            _ => false,
        };
        if bad {
            self.send_control(from, Control::QueueReply { req_id, status: QueueStatus::BadRequest, rev: 0, id: 0 }, out);
            return;
        }
        self.queue_apply(now_us, from, req_id, op, false, out);
    }

    pub(super) fn on_queue_reply(&mut self, now_us: u64, from: Key, req_id: u32, status: QueueStatus, rev: u32, out: &mut Vec<Action>) {
        self.alive(&from);
        if self.q.out.front().is_none_or(|p| p.req_id != req_id) {
            return;
        }
        match status {
            QueueStatus::Applied | QueueStatus::BadRequest => {
                self.q.out.pop_front();
            }
            QueueStatus::Refused(why) => {
                self.q.out.pop_front();
                out.push(Action::Notice(Notice::QueueRefused(why)));
            }
            QueueStatus::Stale => {
                // The authority has applied a higher id from us (we restarted, or an old retry): ask again above it.
                if rev >= req_id {
                    self.q.next_req = self.q.next_req.max(rev.saturating_add(1));
                    let id = self.q.next_req;
                    self.q.next_req = id.saturating_add(1);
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
