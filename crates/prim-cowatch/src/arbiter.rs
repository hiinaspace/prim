//! The arbiter: the one writer of the room's film (`room/playback`) and queue (`room/queue`).
//!
//! It runs wherever the room daemon runs (a thread of `prim session`, or `prim cowatch-arbiter`
//! beside a bare daemon) and acts only while its node holds the coordinator claim. It needs no
//! player: the record is a timeline (position at a moment of the writer's clock), so keeping it is
//! arithmetic. Members ask it for changes (control kinds 1, 3, 5), it applies them in arrival order
//! and answers once the daemon has taken the write; members report what their players show in
//! `member/<k>/cowseen` and it moves the queue on when the playing film has ended.
//!
//! What makes it the only writer is the daemon: a room record is valid only from the holder of the
//! claim for its `(generation, term)`, and readers keep the greatest version. So there is no
//! election here, no revision chosen against other writers, and nothing to retract: when the claim
//! moves, the next arbiter continues from the greatest records it holds under its own epoch.
//!
//! The follower half (the player, the correction loop, requests out) is [`crate::machine::Cowatch`].

use std::collections::{BTreeMap, BTreeSet};

use crate::clock::Estimator;
use crate::correct::target_position;
use crate::machine::{Action, CoordState, CoordView, Dest, MemberState, WriteScope};
use crate::queue::*;
use crate::wire::*;

/// How far before the duration the room's projected position may be when a member reports a clean
/// end and the arbiter believes it (members end early by up to the follower's early-EOF slack, and
/// their clocks are estimates).
const END_SLACK_S: f64 = 4.0;
/// Ping ids of the arbiter (the follower on the same node shares the probe channel).
const PING_ID_BASE: u32 = 0x4000_0000;
/// How long an arbiter waits for its daemon to resync with a peer before it acts anyway.
const UNSYNCED_GRACE_US: u64 = 10_000_000;
/// A [`Control::Branch`] older than this is no longer evidence of what the other side watches.
const BRANCH_MAX_AGE_US: u64 = 60_000_000;
/// Most branch reports held at once (a heal of more sides than this is not a private room).
const MAX_BRANCHES: usize = 8;
/// How long a former holder keeps sending its branch report.
const BRANCH_RESEND_US: u64 = 15_000_000;

#[derive(Clone, Debug)]
pub enum ArbEvent {
    Tick,
    Coordinator(Option<CoordView>),
    Member { key: Key, state: MemberState },
    /// The first snapshots of `room/playback`, `room/queue` and `member/*/cowseen` have arrived.
    Synced,
    /// The daemon's `status.synced`: it holds the room's state as of a peer's snapshot. False
    /// after a daemon restart or reconnect until a peer's snapshot ends; the arbiter does not act
    /// on what may be a stale view meanwhile (at most `UNSYNCED_GRACE_US`, so a member alone in
    /// its room can still watch).
    DaemonSynced(bool),
    Playback { writer: Key, version: Ver, value: Vec<u8> },
    PlaybackRemoved,
    PlaybackReset,
    Queue { writer: Key, version: Ver, value: Vec<u8> },
    QueueRemoved,
    QueueReset,
    Seen { writer: Key, value: Vec<u8> },
    SeenRemoved { writer: Key },
    SeenReset,
    Message { from: Key, payload: Vec<u8> },
    Datagram { from: Key, payload: Vec<u8> },
    WriteResult { token: u64, ok: bool },
}

#[derive(Clone, Debug, Default)]
#[doc(hidden)]
pub struct ArbFaults {
    /// Advance on any end report, whatever film it names and wherever the room's timeline is.
    pub advance_any_end: bool,
    /// At a takeover, write an empty queue and no film over the room's.
    pub fresh_on_takeover: bool,
    /// Answer `Applied` as soon as a change is applied, before the daemon took the write.
    pub reply_before_write: bool,
    /// Apply a request whatever epoch it was addressed to.
    pub ignore_request_epoch: bool,
    /// Do not finish an advance whose playback write never landed.
    pub no_complete: bool,
    /// Apply a request id however often it arrives.
    pub no_dedupe: bool,
    /// Apply queue edits without the entry and record-size limits.
    pub no_cap: bool,
    /// Act as soon as the local snapshot is in, whether or not the daemon has resynced with a peer.
    pub ignore_daemon_sync: bool,
    /// Keep no playback acks in the record (dedupe from this arbiter's memory only).
    pub no_playback_acks: bool,
    /// At a heal, keep the winning claim's film whatever most members were watching (no vote).
    pub no_heal_vote: bool,
}

#[derive(Clone, Debug)]
pub struct ArbConfig {
    pub me: Key,
    /// Seeds film ids and request memo (unix ms when this arbiter started).
    pub since_ms: u64,
    pub shared_queue: bool,
    pub probe_interval_ms: u64,
    pub faults: ArbFaults,
}

impl ArbConfig {
    pub fn new(me: Key, since_ms: u64) -> Self {
        Self { me, since_ms, shared_queue: true, probe_interval_ms: 1_000, faults: ArbFaults::default() }
    }
}

/// A write in flight and what to do when the daemon answers it.
struct AWrite {
    name: &'static str,
    /// The record before this write (restored if the daemon refuses it).
    prev_playback: Option<Option<(Key, Ver, Intent)>>,
    prev_queue: Option<Option<(Key, Ver, QueueRec)>>,
    /// Answers that go out once the daemon took the record.
    replies: Vec<(Key, Control)>,
    /// The request this write carries (sender, kind 1 or 3, id): a retry while it is in flight joins it.
    from: Option<(Key, u8, u32)>,
}

pub struct Arbiter {
    cfg: ArbConfig,
    est: Estimator,
    coord: Option<CoordView>,
    members: BTreeMap<Key, MemberState>,
    synced: bool,
    /// Since when the daemon has said it is not synced with a peer (None: synced, or never told).
    daemon_unsynced_since: Option<u64>,
    now_us: u64,
    /// A subscription restarted (playback, queue): its next value is the room's, taken as is.
    resnap: (bool, bool),
    /// When the playback record in force arrived as a live update (our clock), for a takeover
    /// with no clock estimate of its writer.
    heard_us: Option<u64>,
    playback: Option<(Key, Ver, Intent)>,
    queue: Option<(Key, Ver, QueueRec)>,
    /// `room/queue` holds a record of a version this build cannot read: leave it alone.
    queue_newer: bool,
    seen: BTreeMap<Key, Seen>,
    /// The epoch this arbiter has anchored the records under (it acts as the writer of this epoch).
    anchored: Option<AuthKey>,
    film_ctr: u64,
    rev: u32,
    qrev: u32,
    next_token: u64,
    writes: BTreeMap<u64, AWrite>,
    /// Playback requests: last id per sender and its answer.
    last_from: BTreeMap<Key, (u32, ReplyStatus, u32)>,
    /// Queue refusals per sender (the record's acks hold the applied ones).
    qseen: BTreeMap<Key, (u32, QueueStatus, u32, u32)>,
    next_probe_us: u64,
    adopt_since: Option<u64>,
    /// Films whose end this arbiter already acted on (a replay of the same reports does nothing).
    ended_films: Vec<u64>,
    // ----- heal policy (d): the room ends on the film most members were watching -----
    /// While acting: the epoch, the record we wrote last, and the members watching its film. Sent to
    /// the new holder if a greater claim overtakes ours (a heal).
    branch_snap: Option<(AuthKey, Intent, Vec<Key>)>,
    /// The epoch whose film we already reported.
    branch_sent: Option<AuthKey>,
    /// The report in flight: (to, message, next send, last send). Sent again every second for
    /// `BRANCH_RESEND_US` (right after a heal the link to the new holder may not be up yet; the
    /// holder counts one report per sender and epoch).
    branch_out: Option<(Key, Vec<u8>, u64, u64)>,
    /// Reports already counted: (sender, its epoch).
    voted: BTreeSet<(Key, AuthKey)>,
    /// Members seen away (not online) while acting under `away_key`: only they can have watched
    /// another side's film. A member who stayed with us cannot count for the other side.
    away: BTreeSet<Key>,
    away_key: Option<AuthKey>,
    /// Branch reports waiting for us to act: (sender, its epoch, its film, its members, when heard).
    branches: Vec<(Key, AuthKey, Intent, Vec<Key>, u64)>,
    /// The film a heal vote switched us to, and the members counted for it.
    adopted: Option<(u64, BTreeSet<Key>)>,
    /// The next playback write is a heal vote's switch ([`Intent::healed`]).
    heal_next: bool,
}

impl Arbiter {
    pub fn new(cfg: ArbConfig) -> Self {
        let mut est = Estimator::default();
        est.set_id_base(PING_ID_BASE);
        Self {
            film_ctr: cfg.since_ms,
            cfg,
            est,
            coord: None,
            members: BTreeMap::new(),
            synced: false,
            daemon_unsynced_since: None,
            now_us: 0,
            resnap: (false, false),
            heard_us: None,
            playback: None,
            queue: None,
            queue_newer: false,
            seen: BTreeMap::new(),
            anchored: None,
            rev: 0,
            qrev: 0,
            next_token: 0,
            writes: BTreeMap::new(),
            last_from: BTreeMap::new(),
            qseen: BTreeMap::new(),
            next_probe_us: 0,
            adopt_since: None,
            ended_films: Vec::new(),
            branch_snap: None,
            branch_sent: None,
            branch_out: None,
            voted: BTreeSet::new(),
            away: BTreeSet::new(),
            away_key: None,
            branches: Vec::new(),
            adopted: None,
            heal_next: false,
        }
    }

    /// The epoch this arbiter writes under now, if its node holds the claim and the view is synced.
    pub fn acting(&self) -> Option<AuthKey> {
        let c = self.coord?;
        let daemon_ok = self.cfg.faults.ignore_daemon_sync
            || self.daemon_unsynced_since.is_none_or(|t| self.now_us.saturating_sub(t) >= UNSYNCED_GRACE_US);
        (self.synced && daemon_ok && c.holder == self.cfg.me && c.state == CoordState::Live)
            .then_some(AuthKey { generation: c.generation, term: c.term, holder: c.holder })
    }

    pub fn playback(&self) -> Option<&Intent> {
        self.playback.as_ref().map(|p| &p.2)
    }

    pub fn queue(&self) -> Option<&QueueRec> {
        self.queue.as_ref().map(|q| &q.2)
    }

    fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    pub fn handle(&mut self, now_us: u64, ev: ArbEvent) -> Vec<Action> {
        let mut out = Vec::new();
        self.now_us = now_us;
        match ev {
            ArbEvent::Tick => {}
            ArbEvent::DaemonSynced(true) => self.daemon_unsynced_since = None,
            ArbEvent::DaemonSynced(false) => {
                self.daemon_unsynced_since.get_or_insert(now_us);
            }
            ArbEvent::Coordinator(c) => {
                self.coord = c;
                self.report_branch(now_us, c, &mut out);
            }
            ArbEvent::Member { key, state } => {
                if state != MemberState::Online {
                    self.away.insert(key);
                }
                self.members.insert(key, state);
            }
            ArbEvent::Synced => self.synced = true,
            ArbEvent::Playback { writer, version, value } => {
                if let Ok(i) = Intent::decode(&value) {
                    // Our own echo behind what we have written since: keep ours.
                    let snap = self.resnap.0 || !self.synced;
                    let behind = !std::mem::take(&mut self.resnap.0)
                        && writer == self.cfg.me
                        && self.playback.as_ref().is_some_and(|(w, _, cur)| *w == self.cfg.me && cur.rev > i.rev);
                    if !behind {
                        self.rev = self.rev.max(i.rev);
                        self.film_ctr = self.film_ctr.max(i.film & 0xffff_ffff);
                        self.playback = Some((writer, version, i));
                        // A live update was written a network delay ago; a snapshot's could be old.
                        self.heard_us = (!snap).then_some(now_us);
                    }
                }
            }
            ArbEvent::PlaybackRemoved => self.playback = None,
            // A restarted subscription: its snapshot follows. Keep the record in force until it
            // does; an edit or a pass in between must not see "no film" (and restart the queue's
            // film from 0) or "no queue" (and replace the room's queue with a queue of one). The
            // snapshot's value then wins whatever its revision (it is the room's, not an echo).
            ArbEvent::PlaybackReset => self.resnap.0 = true,
            ArbEvent::Queue { writer, version, value } => match QueueRec::decode(&value) {
                Ok(q) => {
                    self.queue_newer = false;
                    let behind = !std::mem::take(&mut self.resnap.1)
                        && writer == self.cfg.me
                        && self.queue.as_ref().is_some_and(|(w, _, cur)| *w == self.cfg.me && cur.rev > q.rev);
                    if !behind {
                        self.qrev = self.qrev.max(q.rev);
                        self.queue = Some((writer, version, q));
                    }
                }
                // A record of an older version (a room upgraded under it) is replaced at the next
                // edit; only a newer one is left alone.
                Err(DecodeError::Version) if value.first().is_some_and(|v| *v < QVER) => {
                    self.queue = None;
                    self.queue_newer = false;
                }
                Err(DecodeError::Version) => self.queue_newer = true,
                Err(_) => {}
            },
            ArbEvent::QueueRemoved => {
                self.queue = None;
                self.queue_newer = false;
            }
            ArbEvent::QueueReset => self.resnap.1 = true,
            ArbEvent::Seen { writer, value } => {
                if let Ok(s) = Seen::decode(&value) {
                    self.seen.insert(writer, s);
                }
            }
            ArbEvent::SeenRemoved { writer } => {
                self.seen.remove(&writer);
            }
            ArbEvent::SeenReset => self.seen.clear(),
            ArbEvent::Message { from, payload } => self.on_message(now_us, from, &payload, &mut out),
            ArbEvent::Datagram { from, payload } => self.on_datagram(now_us, from, &payload, &mut out),
            ArbEvent::WriteResult { token, ok } => self.on_write_result(token, ok, &mut out),
        }
        self.run(now_us, &mut out);
        out
    }

    // ----- clock ---------------------------------------------------------------------------

    /// The clock the playback record is written in, keyed by the record's own epoch and writer
    /// (a new claim does not change the old writer's clock, so samples survive a handover).
    fn clock_key(&self) -> Option<AuthKey> {
        let (w, v, _) = self.playback.as_ref()?;
        (*w != self.cfg.me).then_some(AuthKey { generation: v.generation, term: v.term, holder: *w })
    }

    fn writer_now(&self, now_us: u64) -> Option<u64> {
        let (w, _, _) = self.playback.as_ref()?;
        if *w == self.cfg.me {
            return Some(now_us);
        }
        let off = self.est.offset_us(now_us)?;
        Some((now_us as i64).saturating_add(off).max(0) as u64)
    }

    /// Where the room's film is now: (position s, paused). None without a film or a clock.
    fn position(&self, now_us: u64) -> Option<(f64, bool)> {
        let (_, _, rec) = self.playback.as_ref()?;
        if rec.kind == SourceKind::None {
            return None;
        }
        let host = self.writer_now(now_us)?;
        let mut pos = target_position(
            rec.position_ms as f64 / 1000.0,
            rec.ref_us as f64 / 1e6,
            host as f64 / 1e6,
            rec.paused,
            rec.rate_milli as f64 / 1000.0,
        );
        let dur = self.duration_s();
        if dur > 0.0 {
            pos = pos.min(dur);
        }
        Some((pos, rec.paused))
    }

    /// Without a clock to the writer: the record's position carried on from when it reached us
    /// as a live update (it was written a network delay before; better than rewinding and
    /// pausing at the position of the last write).
    fn position_from_heard(&self, now_us: u64) -> Option<(f64, bool)> {
        let (_, _, rec) = self.playback.as_ref()?;
        let heard = self.heard_us?;
        let base = rec.position_ms as f64 / 1000.0;
        let mut pos = if rec.paused { base } else { base + now_us.saturating_sub(heard) as f64 / 1e6 * rec.rate_milli as f64 / 1000.0 };
        let dur = self.duration_s();
        if dur > 0.0 {
            pos = pos.min(dur);
        }
        Some((pos, rec.paused))
    }

    /// The film's duration: the record's, else the longest any member's player found for this film.
    fn duration_s(&self) -> f64 {
        let Some((_, _, rec)) = self.playback.as_ref() else { return 0.0 };
        if rec.duration_ms > 0 {
            return rec.duration_ms as f64 / 1000.0;
        }
        self.seen.values().filter(|s| s.film == rec.film && rec.film != 0).map(|s| s.duration_ms).max().unwrap_or(0) as f64 / 1000.0
    }

    fn on_datagram(&mut self, now_us: u64, from: Key, payload: &[u8], out: &mut Vec<Action>) {
        let Ok(p) = Probe::decode(payload) else { return };
        match p {
            // Anyone following a record we wrote needs our clock, claim or not.
            Probe::Ping { id, key, t1_us } if key.holder == self.cfg.me => out.push(Action::Datagram {
                to: from,
                payload: Probe::Pong { id, key, t1_us, t2_us: now_us, t3_us: now_us }.encode(),
            }),
            Probe::Pong { .. } => {
                if Some(from) == self.est.key().map(|k| k.holder) {
                    self.est.pong(now_us, &p);
                }
            }
            _ => {}
        }
    }

    // ----- the periodic pass -------------------------------------------------------------------

    fn run(&mut self, now_us: u64, out: &mut Vec<Action>) {
        if self.est.set_key(self.clock_key()) {
            self.next_probe_us = now_us;
        }
        self.resend_branch(now_us, out);
        if self.est.key().is_some() && now_us >= self.next_probe_us {
            if let (Some(k), Some(p)) = (self.est.key(), self.est.ping(now_us)) {
                out.push(Action::Datagram { to: k.holder, payload: p.encode() });
            }
            self.next_probe_us = now_us + if self.est.has_samples() { self.cfg.probe_interval_ms * 1000 } else { 200_000 };
        }
        let Some(key) = self.acting() else {
            self.anchored = None;
            self.adopt_since = None;
            return;
        };
        if self.away_key != Some(key) {
            self.away_key = Some(key);
            self.away = self.members.iter().filter(|(_, s)| **s != MemberState::Online).map(|(k, _)| *k).collect();
            self.adopted = None;
            self.branch_snap = None;
            self.voted.clear();
        }
        if self.anchored != Some(key) && !self.takeover(now_us, key, out) {
            return;
        }
        self.heal_vote(now_us, key, out);
        self.note_branch(key);
        self.maintain(now_us, out);
    }

    // ----- heal policy (d) -------------------------------------------------------------------------

    /// Who watches the film `film` with us: present members whose player reports it.
    fn watching(&self, film: u64) -> BTreeSet<Key> {
        self.seen
            .iter()
            .filter(|(k, s)| self.present(k) && s.film == film && matches!(s.state, SeenState::Loading | SeenState::Showing | SeenState::Ended))
            .map(|(k, _)| *k)
            .collect()
    }

    /// While acting, remember what we would tell a claim that overtakes ours.
    fn note_branch(&mut self, key: AuthKey) {
        let Some((w, _, rec)) = self.playback.as_ref() else { return };
        if *w != self.cfg.me || rec.film == 0 || rec.kind == SourceKind::None {
            return;
        }
        let mut members: Vec<Key> = self.watching(rec.film).into_iter().collect();
        members.truncate(MAX_BRANCH_MEMBERS);
        self.branch_snap = Some((key, rec.clone(), members));
    }

    /// The claim moved from us to a greater one while we were acting (the other side of a healed
    /// partition): tell its holder which film our side watched, and who watched it.
    fn report_branch(&mut self, now_us: u64, c: Option<CoordView>, out: &mut Vec<Action>) {
        let Some(c) = c else { return };
        let Some((k, rec, members)) = self.branch_snap.as_ref() else { return };
        if c.holder == self.cfg.me || (c.generation, c.term) <= (k.generation, k.term) || self.branch_sent == Some(*k) {
            return;
        }
        let (k, mut rec, members) = (*k, rec.clone(), members.clone());
        self.branch_snap = None;
        self.branch_sent = Some(k);
        if self.cfg.faults.no_heal_vote {
            return;
        }
        // We wrote the record, so its timeline is in our clock: project it to now.
        let mut pos = target_position(rec.position_ms as f64 / 1000.0, rec.ref_us as f64 / 1e6, now_us as f64 / 1e6, rec.paused, rec.rate_milli as f64 / 1000.0);
        if rec.duration_ms > 0 {
            pos = pos.min(rec.duration_ms as f64 / 1000.0);
        }
        rec.position_ms = (pos.max(0.0) * 1000.0).round() as u64;
        rec.ref_us = now_us;
        let payload = Control::Branch { key: k, film: rec.encode(), members }.encode();
        self.branch_out = Some((c.holder, payload, now_us, now_us + BRANCH_RESEND_US));
        self.resend_branch(now_us, out);
    }

    fn resend_branch(&mut self, now_us: u64, out: &mut Vec<Action>) {
        let Some((to, payload, next, until)) = self.branch_out.as_mut() else { return };
        // Stop when the window is over, or when the claim moved on from the holder we report to.
        if now_us > *until || self.coord.is_some_and(|c| c.holder != *to) {
            self.branch_out = None;
            return;
        }
        if now_us >= *next {
            *next = now_us + 1_000_000;
            self.next_token += 1;
            out.push(Action::Send { token: self.next_token, to: Dest::Member(*to), payload: payload.clone() });
        }
    }

    fn on_branch(&mut self, now_us: u64, from: Key, key: AuthKey, film: &[u8], members: Vec<Key>) {
        if self.cfg.faults.no_heal_vote || key.holder != from {
            return;
        }
        let Ok(rec) = Intent::decode(film) else { return };
        if rec.kind == SourceKind::None || rec.film == 0 || rec.source.is_empty() || rec.source.len() > MAX_SOURCE {
            return;
        }
        self.branches.retain(|b| b.0 != from);
        if self.branches.len() >= MAX_BRANCHES {
            self.branches.remove(0);
        }
        self.branches.push((from, key, rec, members, now_us));
    }

    /// A former holder told us what its side watched: switch the room to that film if more members
    /// were watching it than ours. Only members we saw away count for the other side (a stale report
    /// from a node that slept cannot take people who stayed with us); a tie keeps our film.
    fn heal_vote(&mut self, now_us: u64, key: AuthKey, out: &mut Vec<Action>) {
        for (from, bkey, rec, members, heard) in std::mem::take(&mut self.branches) {
            if now_us.saturating_sub(heard) > BRANCH_MAX_AGE_US || (bkey.generation, bkey.term) >= (key.generation, key.term) {
                continue;
            }
            let Some((_, _, cur)) = self.playback.clone() else { continue };
            if cur.film == rec.film || !self.away.contains(&from) || !self.voted.insert((from, bkey)) {
                continue;
            }
            let theirs: BTreeSet<Key> = members.into_iter().filter(|k| self.away.contains(k) && *k != self.cfg.me).collect();
            let mut ours = self.watching(cur.film);
            if let Some((f, m)) = &self.adopted {
                if *f == cur.film {
                    ours.extend(m.iter().copied());
                }
            }
            ours.retain(|k| !theirs.contains(k));
            if theirs.len() <= ours.len() {
                continue;
            }
            // Switch: their film, at their position carried on since we heard it, under our epoch.
            let mut pos = rec.position_ms as f64 / 1000.0;
            if !rec.paused {
                pos += now_us.saturating_sub(heard) as f64 / 1e6 * rec.rate_milli as f64 / 1000.0;
            }
            if rec.duration_ms > 0 {
                pos = pos.min(rec.duration_ms as f64 / 1000.0);
            }
            if self.cfg.shared_queue && !self.queue_newer {
                if let Some((_, _, q)) = self.queue.clone() {
                    if q.cur != 0 {
                        let mut nq = q;
                        nq.cur = 0;
                        nq.cur_film = 0;
                        self.write_queue(nq, None, out);
                    }
                }
            }
            // Requests either side applied stay applied (a retry is answered, not applied again).
            if let Some(p) = self.playback.as_mut() {
                for (k, id) in &rec.acks {
                    if p.2.last_applied(k).is_none_or(|l| l < *id) {
                        p.2.ack(*k, *id);
                    }
                }
            }
            self.rev = self.rev.max(rec.rev);
            let (film, paused) = (rec.film, rec.paused);
            self.heal_next = true;
            self.write_playback(now_us, rec, pos, paused, film, None, out);
            self.adopted = Some((film, theirs));
        }
    }

    /// This node just got the claim (or the view became synced under it): continue the room's film
    /// and queue under our epoch. Returns false while it waits for a clock to the old writer.
    fn takeover(&mut self, now_us: u64, key: AuthKey, out: &mut Vec<Action>) -> bool {
        if self.cfg.faults.fresh_on_takeover {
            // The fault: start the room over (an empty queue, no film) instead of continuing it.
            self.adopt_since = None;
            self.anchored = Some(key);
            self.write_queue(QueueRec::default(), None, out);
            self.write_playback(now_us, blank(SourceKind::None, &[], now_us), 0.0, true, 0, None, out);
            return true;
        }
        // The film: projected through our estimate of the old writer's clock. Without one after
        // 3 s, hold it at the record's position, paused (better than a jump).
        let film = self.playback.as_ref().map(|p| p.2.clone()).filter(|i| i.kind != SourceKind::None);
        let pos = match &film {
            Some(i) => match self.position(now_us).or_else(|| self.position_from_heard(now_us)) {
                Some(p) => Some(p),
                None => {
                    let since = *self.adopt_since.get_or_insert(now_us);
                    if now_us.saturating_sub(since) < 3_000_000 {
                        return false;
                    }
                    Some((i.position_ms as f64 / 1000.0, true))
                }
            },
            None => None,
        };
        self.adopt_since = None;
        self.anchored = Some(key);
        if !self.queue_newer {
            if let Some((_, qv, mut q)) = self.queue.clone() {
                // Decide "a film from outside the queue came after its entry" now, from the versions
                // we inherited: once both records are rewritten under our epoch their order is ours,
                // not the predecessor's. (A queue newer than the playback is a half-done advance:
                // `maintain` completes it in this pass.)
                let outside = self.cfg.shared_queue
                    && q.current().is_some()
                    && self.playback.as_ref().is_some_and(|(_, pv, i)| i.film != q.cur_film && i.film != 0 && *pv > qv);
                if outside {
                    q.cur = 0;
                    q.cur_film = 0;
                }
                self.write_queue(q, None, out);
            }
        }
        if let (Some(base), Some((p, paused))) = (film, pos) {
            let film = base.film;
            self.write_playback(now_us, base, p, paused, film, None, out);
        }
        true
    }

    /// Every pass while acting: finish an advance a predecessor began, and move the queue on when
    /// the playing film has ended.
    fn maintain(&mut self, now_us: u64, out: &mut Vec<Action>) {
        if !self.cfg.shared_queue || self.queue_newer {
            return;
        }
        let Some((_, _, q)) = self.queue.clone() else { return };
        let playing = self.playback.as_ref().map(|p| p.2.clone());
        if let Some(cur) = q.current().cloned() {
            let carries = playing.as_ref().is_some_and(|i| i.film == q.cur_film && i.kind == cur.kind && i.source == cur.source);
            if !carries {
                if playing.as_ref().is_some_and(|i| i.film != q.cur_film && i.film != 0 && self.is_newer_film(i.film, q.cur_film)) {
                    // Something else was loaded after the queue's entry (from outside the queue): the
                    // queue stops claiming it.
                    let mut nq = q.clone();
                    nq.cur = 0;
                    nq.cur_film = 0;
                    self.write_queue(nq, None, out);
                } else if !self.cfg.faults.no_complete {
                    // The previous arbiter wrote the queue and went before the playback: write it.
                    let base = blank(cur.kind, &cur.source, now_us);
                    self.write_playback(now_us, base, 0.0, false, q.cur_film, None, out);
                }
                return;
            }
        }
        let Some(rec) = playing else { return };
        if rec.film == 0 || self.ended_films.contains(&rec.film) {
            return;
        }
        let ours = q.cur != 0 && q.cur_film == rec.film;
        if !ours && !self.cfg.faults.advance_any_end {
            return;
        }
        if self.film_ended(now_us, &rec) || self.film_failed(&rec) {
            self.ended_films.push(rec.film);
            if self.ended_films.len() > 16 {
                self.ended_films.remove(0);
            }
            self.advance(now_us, q, out);
        }
    }

    /// Film ids are (start ms of the arbiter that loaded it) << 32 | counter... except that two arbiters'
    /// ids do not order. "Newer" here only means: not the queue's, and written after it (the playback
    /// record's version is past the queue's).
    fn is_newer_film(&self, _playing: u64, _queued: u64) -> bool {
        match (&self.playback, &self.queue) {
            (Some((_, pv, _)), Some((_, qv, _))) => pv > qv,
            _ => false,
        }
    }

    /// A present member's player ended this film cleanly, and the room's timeline is at its end.
    fn film_ended(&self, now_us: u64, rec: &Intent) -> bool {
        let reports: Vec<&Seen> = self
            .seen
            .iter()
            .filter(|(k, s)| (s.film == rec.film || self.cfg.faults.advance_any_end) && s.state == SeenState::Ended && self.present(k))
            .map(|(_, s)| s)
            .collect();
        if reports.is_empty() {
            return false;
        }
        if self.cfg.faults.advance_any_end {
            return true;
        }
        let dur = self.duration_s().max(reports.iter().map(|s| s.duration_ms).max().unwrap_or(0) as f64 / 1000.0);
        if dur <= 0.0 {
            return false;
        }
        match self.position(now_us) {
            Some((pos, _)) => pos >= dur - END_SLACK_S,
            // No clock to the writer (we are not it and have no estimate): trust a report.
            None => true,
        }
    }

    /// Every present member that has a player and is on this film gave up on it.
    fn film_failed(&self, rec: &Intent) -> bool {
        let on: Vec<&Seen> = self
            .seen
            .iter()
            .filter(|(k, s)| self.present(k) && s.state != SeenState::Idle && s.film == rec.film)
            .map(|(_, s)| s)
            .collect();
        !on.is_empty() && on.iter().all(|s| s.state == SeenState::Failed)
    }

    fn present(&self, k: &Key) -> bool {
        matches!(self.members.get(k), None | Some(MemberState::Online))
    }

    fn advance(&mut self, now_us: u64, mut q: QueueRec, out: &mut Vec<Action>) {
        let Some(eff) = q.advance() else {
            // The queue is over: the record keeps the last film (players show it ended).
            return;
        };
        let Some((kind, source)) = eff.play else { return };
        let film = self.new_film();
        q.cur_film = film;
        self.write_queue(q, None, out);
        self.write_playback(now_us, blank(kind, &source, now_us), 0.0, false, film, None, out);
    }

    fn new_film(&mut self) -> u64 {
        self.film_ctr = self.film_ctr.wrapping_add(1) & 0xffff_ffff;
        // High half: this arbiter's key, so two sides of a partition never mint the same id.
        let k = u32::from_le_bytes(self.cfg.me[..4].try_into().unwrap()) as u64;
        let f = (k << 32) | self.film_ctr;
        if f == 0 { 1 } else { f }
    }

    // ----- writing ------------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn write_playback(&mut self, now_us: u64, base: Intent, pos_s: f64, paused: bool, film: u64, reply: Option<(Key, u8, u32)>, out: &mut Vec<Action>) -> u64 {
        self.rev = self.rev.wrapping_add(1).min(ID_LIMIT - 1);
        let duration_ms = if base.film == film && base.duration_ms == 0 {
            let cur = self.playback.as_ref().is_some_and(|p| p.2.film == film);
            let seen = || self.seen.values().filter(|s| s.film == film).map(|s| s.duration_ms).max().unwrap_or(0) as f64 / 1000.0;
            (if cur { self.duration_s() } else { seen() } * 1000.0) as u64
        } else if base.film == film {
            base.duration_ms
        } else {
            0
        };
        let rec = Intent {
            rev: self.rev,
            paused,
            live: base.live,
            rate_milli: if base.live { 1000 } else { base.rate_milli },
            position_ms: (pos_s.max(0.0) * 1000.0).round() as u64,
            ref_us: now_us,
            duration_ms,
            kind: base.kind,
            source: base.source,
            film,
            // The acks travel with the room's record whatever is written over it.
            acks: self.playback.as_ref().map(|p| p.2.acks.clone()).unwrap_or_default(),
            healed: std::mem::take(&mut self.heal_next),
        };
        let mut rec = rec;
        if let Some((sender, 1, req_id)) = reply {
            if !self.cfg.faults.no_playback_acks {
                rec.ack(sender, req_id);
            }
        }
        let value = rec.encode();
        let prev = self.playback.clone();
        let ver = self.anchored.map(|k| Ver { generation: k.generation, term: k.term, seq: u64::MAX }).unwrap_or_default();
        self.playback = Some((self.cfg.me, ver, rec));
        let token = self.token();
        self.writes.insert(token, AWrite { name: NAME_PLAYBACK, prev_playback: Some(prev), prev_queue: None, replies: Vec::new(), from: reply });
        out.push(Action::Write { token, scope: WriteScope::Room, name: NAME_PLAYBACK, value });
        token
    }

    fn write_queue(&mut self, mut q: QueueRec, reply: Option<(Key, u8, u32)>, out: &mut Vec<Action>) -> (u32, u64) {
        self.qrev = self.qrev.wrapping_add(1).min(ID_LIMIT - 1);
        q.rev = self.qrev;
        let value = q.encode();
        let prev = self.queue.clone();
        let ver = self.anchored.map(|k| Ver { generation: k.generation, term: k.term, seq: u64::MAX }).unwrap_or_default();
        self.queue = Some((self.cfg.me, ver, q));
        let token = self.token();
        self.writes.insert(token, AWrite { name: NAME_QUEUE, prev_playback: None, prev_queue: Some(prev), replies: Vec::new(), from: reply });
        out.push(Action::Write { token, scope: WriteScope::Room, name: NAME_QUEUE, value });
        (self.qrev, token)
    }

    fn on_write_result(&mut self, token: u64, ok: bool, out: &mut Vec<Action>) {
        let Some(w) = self.writes.remove(&token) else { return };
        if ok {
            for (to, c) in w.replies {
                send(&mut self.next_token, to, c, out);
            }
            return;
        }
        // Refused: we did not hold the claim after all. Every later write of the same record was
        // built on this one: undo back to before it. No answers go out; the senders ask again and
        // reach whoever holds the claim.
        let later: Vec<u64> = self.writes.range(token..).filter(|(_, x)| x.name == w.name).map(|(t, _)| *t).collect();
        for t in later {
            self.writes.remove(&t);
        }
        if let Some(p) = w.prev_playback {
            self.playback = p;
        }
        if let Some(q) = w.prev_queue {
            self.queue = q;
        }
        self.anchored = None;
    }

    // ----- requests -----------------------------------------------------------------------------

    fn on_message(&mut self, now_us: u64, from: Key, payload: &[u8], out: &mut Vec<Action>) {
        let Ok(c) = Control::decode(payload) else { return };
        match c {
            Control::Request { req_id, key, body } => self.on_request(now_us, from, req_id, key, None, body, out),
            Control::RequestFor { req_id, key, tag, body } => self.on_request(now_us, from, req_id, key, Some(tag), body, out),
            Control::QueueRequest { req_id, key, op } if self.cfg.shared_queue => self.on_queue_request(now_us, from, req_id, key, op, out),
            Control::Branch { key, film, members } => self.on_branch(now_us, from, key, &film, members),
            // The queue is switched off here: say so, so the sender shows it rather than waiting.
            Control::QueueRequest { req_id, key, .. } if self.accepts(key) => {
                let c = Control::QueueReply { req_id, status: QueueStatus::BadRequest, rev: 0, id: 0 };
                send(&mut self.next_token, from, c, out);
            }
            _ => {}
        }
    }

    /// Whether a request addressed to `key` is ours to apply now. `None`: answer WrongAuthority.
    fn accepts(&self, key: AuthKey) -> bool {
        match self.acting() {
            Some(k) => k == key || (self.cfg.faults.ignore_request_epoch && k.holder == key.holder),
            None => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_request(&mut self, now_us: u64, from: Key, req_id: u32, key: AuthKey, tag: Option<u32>, body: Body, out: &mut Vec<Action>) {
        let reply = |status: ReplyStatus, rev: u32| Control::Reply { req_id, status, rev };
        if !self.accepts(key) {
            // Not addressed to the claim we act under: the sender re-sends to the one it sees next.
            send(&mut self.next_token, from, reply(ReplyStatus::WrongAuthority, 0), out);
            return;
        }
        if self.anchored.is_none() {
            return; // taking over: the sender asks again
        }
        if req_id >= ID_LIMIT {
            send(&mut self.next_token, from, reply(ReplyStatus::BadRequest, 0), out);
            return;
        }
        if !self.cfg.faults.no_dedupe {
            if let Some(w) = self.writes.values_mut().find(|w| w.from == Some((from, 1, req_id))) {
                w.replies.push((from, reply(ReplyStatus::Applied, 0)));
                return;
            }
            if let Some((last, status, rev)) = self.last_from.get(&from).copied() {
                if req_id == last {
                    send(&mut self.next_token, from, reply(status, rev), out);
                    return;
                }
                if req_id < last {
                    send(&mut self.next_token, from, reply(ReplyStatus::Stale, last), out);
                    return;
                }
            }
            // What a predecessor applied (its memory went with it; the record's acks did not).
            if let Some(last) = self.playback.as_ref().and_then(|p| p.2.last_applied(&from)) {
                if req_id == last {
                    send(&mut self.next_token, from, reply(ReplyStatus::Applied, self.rev), out);
                    return;
                }
                if req_id < last {
                    send(&mut self.next_token, from, reply(ReplyStatus::Stale, last), out);
                    return;
                }
            }
        }
        let valid = !body.is_empty()
            && body.source.as_ref().is_none_or(|(k, s)| *k != SourceKind::None && !s.is_empty() && s.len() <= MAX_SOURCE);
        // A seek or pause made against a film that is no longer the one playing: not for this one.
        let wrong_film = tag.is_some_and(|t| self.playback.as_ref().is_some_and(|(_, _, i)| film_tag(i) != t));
        let status = if !valid || wrong_film { None } else { self.apply_body(now_us, body, Some((from, 1, req_id)), out) };
        match status {
            Some(token) => {
                let rev = self.rev;
                self.last_from.insert(from, (req_id, ReplyStatus::Applied, rev));
                let c = reply(ReplyStatus::Applied, rev);
                if self.cfg.faults.reply_before_write {
                    send(&mut self.next_token, from, c, out);
                } else if let Some(w) = self.writes.get_mut(&token) {
                    w.replies.push((from, c));
                }
            }
            None => {
                self.last_from.insert(from, (req_id, ReplyStatus::BadRequest, 0));
                send(&mut self.next_token, from, reply(ReplyStatus::BadRequest, 0), out);
            }
        }
    }

    /// Apply a playback change; returns the write's token. A new source that is not the queue's
    /// playing entry takes the queue off the screen.
    fn apply_body(&mut self, now_us: u64, body: Body, from: Option<(Key, u8, u32)>, out: &mut Vec<Action>) -> Option<u64> {
        if let Some((kind, src)) = &body.source {
            let film = self.new_film();
            if self.cfg.shared_queue && !self.queue_newer {
                if let Some((_, _, q)) = self.queue.clone() {
                    if q.cur != 0 {
                        let mut nq = q;
                        nq.cur = 0;
                        nq.cur_film = 0;
                        self.write_queue(nq, None, out);
                    }
                }
            }
            let mut base = blank(*kind, src, now_us);
            base.paused = false;
            let pos = body.seek_ms.unwrap_or(0) as f64 / 1000.0;
            return Some(self.write_playback(now_us, base, pos, body.paused.unwrap_or(false), film, from, out));
        }
        let (_, _, base) = self.playback.clone()?;
        if base.kind == SourceKind::None {
            return None;
        }
        let (p, pa) = self.position(now_us).unwrap_or((base.position_ms as f64 / 1000.0, base.paused));
        let pos = body.seek_ms.map_or(p, |s| s as f64 / 1000.0);
        let paused = body.paused.unwrap_or(pa);
        let film = base.film;
        Some(self.write_playback(now_us, base, pos, paused, film, from, out))
    }

    fn on_queue_request(&mut self, now_us: u64, from: Key, req_id: u32, key: AuthKey, op: QueueOp, out: &mut Vec<Action>) {
        let answer = |status: QueueStatus, rev: u32, id: u32| Control::QueueReply { req_id, status, rev, id };
        if !self.accepts(key) {
            send(&mut self.next_token, from, answer(QueueStatus::WrongAuthority, 0, 0), out);
            return;
        }
        if self.anchored.is_none() {
            return; // taking over: the sender asks again
        }
        if req_id >= ID_LIMIT || matches!(&op, QueueOp::Add { kind, .. } if *kind != SourceKind::Url) {
            send(&mut self.next_token, from, answer(QueueStatus::BadRequest, 0, 0), out);
            return;
        }
        if self.queue_newer {
            send(&mut self.next_token, from, answer(QueueStatus::Newer, 0, 0), out);
            return;
        }
        let dedupe = !self.cfg.faults.no_dedupe;
        if dedupe {
            if let Some(w) = self.writes.values_mut().find(|w| w.from == Some((from, 3, req_id))) {
                w.replies.push((from, answer(QueueStatus::Applied, 0, 0)));
                return;
            }
        }
        let base = self.queue.as_ref().map(|q| q.2.clone()).unwrap_or_default();
        if let Some(last) = base.last_applied(&from).filter(|_| dedupe) {
            if req_id == last {
                send(&mut self.next_token, from, answer(QueueStatus::Applied, base.rev, 0), out);
                return;
            }
            if req_id < last {
                send(&mut self.next_token, from, answer(QueueStatus::Stale, last, 0), out);
                return;
            }
        }
        if let Some((r, status, rev, id)) = self.qseen.get(&from).copied().filter(|_| dedupe) {
            if r == req_id {
                send(&mut self.next_token, from, answer(status, rev, id), out);
                return;
            }
        }
        let mut q = base;
        match q.apply_with(&op, !self.cfg.faults.no_cap) {
            Err(why) => {
                let status = QueueStatus::Refused(why);
                self.qseen.insert(from, (req_id, status, q.rev, 0));
                send(&mut self.next_token, from, answer(status, q.rev, 0), out);
            }
            Ok(eff) => {
                q.ack(from, req_id);
                let film = eff.play.as_ref().map(|_| self.new_film());
                if let Some(f) = film {
                    q.cur_film = f;
                }
                let (rev, token) = self.write_queue(q, Some((from, 3, req_id)), out);
                let c = answer(QueueStatus::Applied, rev, eff.created);
                if self.cfg.faults.reply_before_write {
                    send(&mut self.next_token, from, c, out);
                } else if let Some(w) = self.writes.get_mut(&token) {
                    w.replies.push((from, c));
                }
                if let (Some((kind, source)), Some(f)) = (eff.play, film) {
                    self.write_playback(now_us, blank(kind, &source, now_us), 0.0, false, f, None, out);
                }
            }
        }
    }
}

fn blank(kind: SourceKind, source: &[u8], now_us: u64) -> Intent {
    Intent {
        rev: 0,
        paused: false,
        live: kind == SourceKind::Url && is_live_url(source),
        rate_milli: 1000,
        position_ms: 0,
        ref_us: now_us,
        duration_ms: 0,
        kind,
        source: source.to_vec(),
        film: 0,
        acks: Vec::new(),
        healed: false,
    }
}

pub(crate) fn is_live_url(s: &[u8]) -> bool {
    [&b"rtsp://"[..], b"rtsps://", b"rtmp://", b"rtmps://"].iter().any(|p| s.starts_with(p))
}

/// The tag a seek or pause carries (control kind 5): which playing of a film it was made against.
/// The channel an arbiter's datagram goes out on: its own pings and the pongs that answer another
/// arbiter's ping go to [`CH_ARBITER`]; pongs to a player go to [`CH_PROBE`]. (An arbiter's ping ids
/// start at `PING_ID_BASE`; a player's start at 1.)
pub fn datagram_channel(payload: &[u8]) -> u16 {
    match Probe::decode(payload) {
        Ok(Probe::Pong { id, .. }) if id < PING_ID_BASE => CH_PROBE,
        _ => CH_ARBITER,
    }
}

pub fn film_tag(i: &Intent) -> u32 {
    if i.film != 0 {
        (i.film as u32) ^ ((i.film >> 32) as u32) ^ 0x5eed
    } else {
        source_tag(i.kind, &i.source)
    }
}

fn send(next_token: &mut u64, to: Key, c: Control, out: &mut Vec<Action>) {
    *next_token += 1;
    out.push(Action::Send { token: *next_token, to: Dest::Member(to), payload: c.encode() });
}
