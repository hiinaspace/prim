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
    /// Times the authority's capability record was missing when this edit's turn came.
    pub waited_cap: u8,
}

/// A queue write in flight.
pub(super) struct QWrite {
    scope: WriteScope,
    prev: Option<(Key, QueueRec)>,
    rev: u32,
    /// Who asked for this change (sender, request id), so a retry that arrives before the daemon
    /// answered is attached to this write instead of being answered from an uncommitted record.
    from: Option<(Key, u32)>,
    /// Answers to send once the daemon took the record (the request and any retries of it).
    replies: Vec<(Key, Control)>,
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
    /// Members this view has named the authority at some point: only their acting records count.
    pub trusted: BTreeSet<Key>,
    /// A record of a version this build cannot read is in the room: do not act, and say so.
    pub newer: BTreeSet<(bool, Key)>,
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
        if q.rev >= ID_LIMIT {
            return; // hostile or corrupt: it would freeze the queue
        }
        let me = self.cfg.me;
        // A revision far above what we hold is not an edit.
        if let Some((_, top)) = self.q_effective() {
            if writer != me && q.rev > top.rev.saturating_add(1 << 20) {
                return;
            }
        }
        if self.q.ghost.as_ref().is_some_and(|(_, g)| g.rev <= q.rev) {
            self.q.ghost = None;
        }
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
            // Held, but it counts only once `writer` is the authority (see `q_trusts`).
            self.q.acting.insert(writer, q);
        }
    }

    pub(super) fn drop_queue(&mut self, room: bool, writer: Option<Key>) {
        match writer {
            Some(w) => {
                self.q.newer.remove(&(room, w));
            }
            None => self.q.newer.retain(|(r, _)| *r != room),
        }
        self.q_ghost_if(|me_, w| if room { me_.q.room.as_ref().is_some_and(|r| r.0 == w) } else { writer == Some(w) });
        if room {
            self.q.room = None;
        } else if let Some(w) = writer {
            self.q.acting.remove(&w);
        }
    }

    /// The whole of one scope was forgotten (a resubscribe): keep what was in force as the ghost, so
    /// an edit made in the gap does not start from an empty queue.
    pub(super) fn reset_queue(&mut self, room: bool) {
        self.q.newer.retain(|(r, _)| *r != room);
        self.q_ghost_if(|me_, w| if room { me_.q.room.as_ref().is_some_and(|r| r.0 == w) } else { me_.q.acting.contains_key(&w) });
        if room {
            self.q.room = None;
        } else {
            self.q.acting.clear();
        }
    }

    fn q_ghost_if(&mut self, hit: impl Fn(&Self, Key) -> bool) {
        if let Some((w, q)) = self.q_effective().map(|(w, q)| (w, q.clone())) {
            if hit(self, w) {
                self.q.ghost = Some((w, q));
            }
        }
    }

    /// Whose acting records count: ours, and those of members this view has named the authority.
    fn q_trusts(&self, w: &Key) -> bool {
        *w == self.cfg.me || self.q.trusted.contains(w)
    }

    /// Highest revision wins; at equal revisions a room record beats an acting one beats the ghost
    /// (what was in force when its writer went), then the lowest writer. Acting records of members
    /// that were never the authority are not candidates.
    pub(super) fn q_effective(&self) -> Option<(Key, &QueueRec)> {
        let room = self.q.room.iter().map(|(w, q)| (*w, q, 2u8));
        let acting = self.q.acting.iter().filter(|(w, _)| self.q_trusts(w)).map(|(w, q)| (*w, q, 1u8));
        let ghost = self.q.ghost.iter().map(|(w, q)| (*w, q, 0u8));
        room.chain(acting).chain(ghost).max_by_key(|(w, q, r)| (q.rev, *r, std::cmp::Reverse(*w))).map(|(w, q, _)| (w, q))
    }

    fn q_max_rev(&self) -> u32 {
        let mut m = self.q.last_written;
        if let Some((_, q)) = &self.q.room {
            m = m.max(q.rev);
        }
        for (w, q) in &self.q.acting {
            if self.q_trusts(w) {
                m = m.max(q.rev);
            }
        }
        if let Some((_, q)) = &self.q.ghost {
            m = m.max(q.rev);
        }
        m
    }

    /// Whether the member that holds the authority understands queue requests.
    pub fn queue_capable(&self) -> bool {
        if !self.cfg.shared_queue {
            return false;
        }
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

    /// Write `q` as the next revision under this member's scope. `from`: the request this write
    /// answers (sender, request id), `None` for a change of our own accord. Returns (revision, token).
    fn write_queue(&mut self, mode: Mode, mut q: QueueRec, from: Option<(Key, u32)>, retry: Option<QueueOp>, out: &mut Vec<Action>) -> (u32, u64) {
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
        self.q.writes.insert(token, QWrite { scope, prev, rev, from, replies: Vec::new(), retry });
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
            for (to, c) in w.replies {
                self.send_control(to, c, out);
            }
            return true;
        }
        // The daemon refused: we were not the one allowed to write. Everything written on top of the
        // refused record is void with it: go back to the state before the oldest of them and ask
        // again for each edit, in order (the senders ask again for theirs).
        let me = self.cfg.me;
        let later: Vec<u64> = self.q.writes.range(token..).map(|(t, _)| *t).collect();
        let mut chain = vec![w];
        for t in later {
            if let Some(x) = self.q.writes.remove(&t) {
                chain.push(x);
            }
        }
        let first_rev = chain[0].rev;
        let scope = chain[0].scope;
        let prev = chain[0].prev.clone();
        match scope {
            WriteScope::Room => {
                if self.q.room.as_ref().is_some_and(|(wr, q)| *wr == me && q.rev >= first_rev) {
                    self.q.room = prev;
                }
            }
            WriteScope::Member => {
                if self.q.acting.get(&me).is_some_and(|q| q.rev >= first_rev) {
                    match prev {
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
        for x in chain {
            if let Some(op) = x.retry {
                self.queue_push(now_us, op, Some(now_us + 500_000));
            }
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
        if !self.q.newer.is_empty() {
            // A record we cannot read is in the room: starting from an empty queue would overwrite it.
            if local {
                out.push(Action::Notice(Notice::QueueNewer));
            } else {
                self.send_control(sender, Control::QueueReply { req_id, status: QueueStatus::Newer, rev: 0, id: 0 }, out);
            }
            return;
        }
        let answer = |status: QueueStatus, rev: u32, id: u32| Control::QueueReply { req_id, status, rev, id };
        let dedupe = !self.cfg.faults.queue_no_dedupe;
        // The same request again while its write is still with the daemon: answer it with that write.
        if dedupe && !local {
            if let Some(w) = self.q.writes.values_mut().find(|w| w.from == Some((sender, req_id))) {
                let c = Control::QueueReply { req_id, status: QueueStatus::Applied, rev: w.rev, id: 0 };
                w.replies.push((sender, c));
                return;
            }
        }
        let fresh = self.cfg.faults.queue_fresh_on_takeover && self.q_effective().is_some_and(|(w, _)| w != self.cfg.me);
        let base = if fresh { QueueRec::default() } else { self.q_effective().map(|(_, q)| q.clone()).unwrap_or_default() };
        // Duplicates and replays: exactly-once, in order, per sender.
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
                let from = (!local).then_some((sender, req_id));
                let (rev, token) = self.write_queue(auth.mode, q, from, retry, out);
                if !local {
                    if let Some(w) = self.q.writes.get_mut(&token) {
                        w.replies.push((sender, answer(QueueStatus::Applied, rev, eff.created)));
                    } else {
                        self.send_control(sender, answer(QueueStatus::Applied, rev, eff.created), out);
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
        if !self.cfg.shared_queue {
            return;
        }
        let Some(auth) = self.auth else { return };
        if !self.q.newer.is_empty() {
            return;
        }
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
        if !self.cfg.shared_queue {
            return;
        }
        if !self.is_authority() && !self.cfg.faults.queue_advance_any {
            return;
        }
        self.queue_advance(now_us, out);
    }

    /// The authority's own player gave up on the film (its reloads are used up). The queue must not
    /// stall behind one host's trouble with a link: the authority skips the entry. The rule, in one
    /// line: the authority moves on when its player ends the entry cleanly or has given up on it.
    /// Others who could play it are cut short; that is the price of not having the room wait for ever
    /// on a link only the authority cannot open. (A film that fails for everyone moves on the same way.)
    pub(super) fn queue_on_failed(&mut self, now_us: u64, out: &mut Vec<Action>) {
        if !self.cfg.shared_queue {
            return;
        }
        if !self.is_authority() {
            return;
        }
        let Some((_, q)) = self.q_effective() else { return };
        // Only an entry of the queue (a film loaded from outside it is the person's to deal with).
        if q.current().is_none() {
            return;
        }
        self.queue_advance(now_us, out);
    }

    fn queue_advance(&mut self, now_us: u64, out: &mut Vec<Action>) {
        let Some(auth) = self.auth else { return };
        if !self.q.newer.is_empty() {
            return;
        }
        let Some((_, q)) = self.q_effective() else { return };
        let playing_rev = self.effective().map_or(0, |(_, i)| i.rev);
        // The playback record that carries the queue's playing entry has not landed: this end is
        // the previous film's, which was already advanced from.
        if playing_rev < q.cur_rev && !self.cfg.faults.queue_double_advance {
            return;
        }
        // What ended must be what the queue is playing: an end of some other film (or of a film the
        // player has already replaced) is not this entry's.
        if let Some(cur) = q.current() {
            let ours = self.player_src.as_ref().is_some_and(|(k, s)| *k == cur.kind && *s == cur.source);
            if !ours && !self.cfg.faults.queue_double_advance {
                return;
            }
        }
        let mut q = q.clone();
        let Some(eff) = q.advance() else { return };
        let Some((kind, source)) = eff.play else { return };
        q.cur_rev = self.max_rev().saturating_add(1);
        self.write_queue(auth.mode, q, None, None, out);
        self.apply_body_inner(now_us, Body { source: Some((kind, source)), ..Default::default() }, out);
    }

    /// Run on every pass: a member that holds no authority (or not in the scope its record is in)
    /// retracts its own acting record, so it cannot come back as a stale copy; one that holds the
    /// authority takes over a queue that lives in someone else's scope (or that nobody holds any
    /// more) and finishes an advance whose playback write never landed.
    pub(super) fn queue_maintain(&mut self, now_us: u64, out: &mut Vec<Action>) -> bool {
        if !self.cfg.shared_queue {
            return false;
        }
        let me = self.cfg.me;
        let Some(auth) = self.auth else { return false };
        // An acting record is only the room's while we are the acting authority.
        if self.q.acting.contains_key(&me) && (auth.key.holder != me || auth.mode != Mode::Acting) {
            let still_ours = self.q.writes.values().any(|w| w.scope == WriteScope::Member);
            if !still_ours {
                self.drop_queue(false, Some(me));
                let token = self.token();
                out.push(Action::Write { token, scope: WriteScope::Member, name: NAME_QUEUE, value: Vec::new() });
            }
        }
        if !self.is_authority() {
            return false;
        }
        if !self.q.newer.is_empty() {
            self.q.takeover = false;
            return false;
        }
        let Some((w, q)) = self.q_effective().map(|(w, q)| (w, q.clone())) else {
            self.q.takeover = false;
            return false;
        };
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
        if !self.cfg.shared_queue {
            out.push(Action::Notice(Notice::QueueUnavailable));
            return;
        }
        if !self.q.newer.is_empty() {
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
        if self.cfg.faults.queue_lww && !self.is_authority() && self.queue_capable() {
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
            waited_cap: 0,
        });
    }

    /// Send (or, as the authority, apply) the edit at the front of the line.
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
            // Just after a handover the new authority's capability record may not have reached us:
            // give it a few seconds before saying the room's player is too old.
            let p = self.q.out.front_mut().unwrap();
            p.waited_cap += 1;
            if p.waited_cap <= 6 {
                p.next_try_us = now_us + 500_000;
                return;
            }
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
        if ok && !self.synced {
            return; // the queue is not known yet: the sender asks again
        }
        if !ok {
            self.send_control(from, Control::QueueReply { req_id, status: QueueStatus::WrongAuthority, rev: 0, id: 0 }, out);
            return;
        }
        // A member may play and queue what it likes (the room is its own trust domain), but only links:
        // a file name means something different on every member's machine.
        let bad = match &op {
            QueueOp::Add { kind, .. } => *kind != SourceKind::Url,
            _ => false,
        };
        if bad {
            self.send_control(from, Control::QueueReply { req_id, status: QueueStatus::BadRequest, rev: 0, id: 0 }, out);
            return;
        }
        self.queue_apply(now_us, from, req_id, op, false, out);
    }

    pub(super) fn on_queue_reply(&mut self, now_us: u64, from: Key, req_id: u32, status: QueueStatus, rev: u32, out: &mut Vec<Action>) {
        // Only the member we asked: a reply from anyone else is noise (request ids are guessable).
        if self.auth.is_none_or(|a| a.key.holder != from) {
            return;
        }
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
            QueueStatus::Newer => {
                self.q.out.pop_front();
                out.push(Action::Notice(Notice::QueueNewer));
            }
            QueueStatus::Stale => {
                // The authority has applied a higher id from us (we restarted, or an old retry): ask again above it.
                if rev >= ID_LIMIT {
                    self.q.out.pop_front(); // not a request id of ours or anyone's
                } else if rev >= req_id {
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
