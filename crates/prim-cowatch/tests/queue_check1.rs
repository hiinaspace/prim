//! Outside check 1 of the shared queue (`reports/prim-architecture-2026-11/tactical/video-queue-check1.md`):
//! one test per finding, first written red on 308d914 and green on the fix, ported (2026-12-23) to the
//! coordinator-only design: the coordinator's arbiter ([`Arbiter`]) is the only writer of `room/queue` and
//! `room/playback`, members follow ([`Cowatch`]). Each test names its finding.
mod common;
use common::*;
use prim_cowatch::arbiter::*;
use prim_cowatch::queue::*;
use prim_cowatch::wire::*;
use prim_cowatch::*;

fn k(b: u8) -> Key {
    [b; 32]
}
const A: u8 = 0xa;
const B: u8 = 0xb;
const C: u8 = 0xc;
const X: u8 = 0xee;
const S: u64 = 1_000_000;
/// Revisions, ids and request ids at or above this are never legitimate.
const HARD_LIMIT: u32 = 0x8000_0000;

fn link(n: u32) -> Vec<u8> {
    format!("https://example.test/film-{n}.mp4").into_bytes()
}

fn add_op(n: u32) -> QueueOp {
    QueueOp::Add { kind: SourceKind::Url, source: link(n), next: false, play: false }
}

fn qrec(rev: u32, urls: &[u32]) -> QueueRec {
    let mut q = QueueRec { rev, next_id: urls.len() as u32 + 1, ..Default::default() };
    for (i, n) in urls.iter().enumerate() {
        q.entries.push(Entry { id: i as u32 + 1, kind: SourceKind::Url, source: link(*n) });
    }
    q
}

fn v(term: u32, seq: u64) -> Ver {
    Ver { generation: 1, term, seq }
}

fn cview(term: u32, who: u8, state: CoordState) -> CoordView {
    CoordView { generation: 1, term, holder: k(who), state }
}

fn coord(term: u32, who: u8, state: CoordState) -> Event {
    Event::Coordinator(Some(cview(term, who, state)))
}

fn acoord(term: u32, who: u8, state: CoordState) -> ArbEvent {
    ArbEvent::Coordinator(Some(cview(term, who, state)))
}

fn qev(who: u8, ver: Ver, q: &QueueRec) -> Event {
    Event::Queue { writer: k(who), version: ver, value: q.encode() }
}

fn aqueue(who: u8, ver: Ver, q: &QueueRec) -> ArbEvent {
    ArbEvent::Queue { writer: k(who), version: ver, value: q.encode() }
}

fn film(n: u32, id: u64, pos_ms: u64, ref_us: u64, dur_ms: u64) -> Intent {
    Intent {
        rev: n,
        paused: false,
        live: false,
        rate_milli: 1000,
        position_ms: pos_ms,
        ref_us,
        duration_ms: dur_ms,
        kind: SourceKind::Url,
        source: link(n),
        film: id,
        acks: Vec::new(),
        healed: false,
    }
}

fn pev(who: u8, ver: Ver, i: &Intent) -> Event {
    Event::Playback { writer: k(who), version: ver, value: i.encode() }
}

fn apev(who: u8, ver: Ver, i: &Intent) -> ArbEvent {
    ArbEvent::Playback { writer: k(who), version: ver, value: i.encode() }
}

fn seen(who: u8, film: u64, state: SeenState, dur_ms: u64) -> ArbEvent {
    ArbEvent::Seen { writer: k(who), value: Seen { film, playback: Ver::default(), queue: Ver::default(), state, duration_ms: dur_ms }.encode() }
}

fn machine(me: u8, since: u64, faults: Faults) -> Cowatch {
    let mut cfg = Config::new(k(me), since);
    cfg.faults = faults;
    let mut m = Cowatch::new(cfg, 0).0;
    m.handle(0, Event::Synced);
    m
}

/// A's arbiter, holding the claim (generation 1, term 0), synced.
fn arb(faults: ArbFaults) -> Arbiter {
    let mut cfg = ArbConfig::new(k(A), 1_000);
    cfg.faults = faults;
    let mut a = Arbiter::new(cfg);
    a.handle(0, acoord(0, A, CoordState::Live));
    a.handle(0, ArbEvent::Synced);
    assert!(a.acting().is_some());
    a
}

/// The queue records written in `acts`, decoded, newest last.
fn queue_writes(acts: &[Action]) -> Vec<QueueRec> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Write { name, value, .. } if *name == NAME_QUEUE && !value.is_empty() => QueueRec::decode(value).ok(),
            _ => None,
        })
        .collect()
}

fn playback_writes(acts: &[Action]) -> Vec<Intent> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Write { scope: WriteScope::Room, name, value, .. } if *name == NAME_PLAYBACK => Intent::decode(value).ok(),
            _ => None,
        })
        .collect()
}

fn write_tokens(acts: &[Action]) -> Vec<u64> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Write { token, .. } => Some(*token),
            _ => None,
        })
        .collect()
}

fn sends(acts: &[Action]) -> Vec<Control> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Send { payload, .. } => Control::decode(payload).ok(),
            _ => None,
        })
        .collect()
}

fn loads(acts: &[Action]) -> Vec<Vec<u8>> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Player(PlayerCmd::Load { source, .. }) => Some(source.clone()),
            _ => None,
        })
        .collect()
}

fn load_token(acts: &[Action]) -> Option<u32> {
    acts.iter().find_map(|a| if let Action::Player(PlayerCmd::Load { token, .. }) = a { Some(*token) } else { None })
}

fn notice_named(acts: &[Action], name: &str) -> bool {
    acts.iter().any(|a| matches!(a, Action::Notice(n) if format!("{n:?}").contains(name)))
}

fn qrequest(a: &mut Arbiter, now: u64, from: u8, req_id: u32, op: QueueOp) -> Vec<Action> {
    let key = a.acting().expect("acting");
    a.handle(now, ArbEvent::Message { from: k(from), payload: Control::QueueRequest { req_id, key, op }.encode() })
}

fn prequest(a: &mut Arbiter, now: u64, from: u8, req_id: u32, body: Body) -> Vec<Action> {
    let key = a.acting().expect("acting");
    a.handle(now, ArbEvent::Message { from: k(from), payload: Control::Request { req_id, key, body }.encode() })
}

/// Tell the arbiter the daemon took every write in `acts` and what that produces; returns it all.
fn commit(a: &mut Arbiter, now: u64, acts: Vec<Action>) -> Vec<Action> {
    let mut all = acts;
    let mut i = 0;
    while i < all.len() {
        if let Action::Write { token, .. } = all[i] {
            let more = a.handle(now, ArbEvent::WriteResult { token, ok: true });
            all.extend(more);
        }
        i += 1;
    }
    all
}

fn qstatus(acts: &[Action]) -> Vec<(u32, QueueStatus)> {
    sends(acts)
        .into_iter()
        .filter_map(|c| match c {
            Control::QueueReply { req_id, status, .. } => Some((req_id, status)),
            _ => None,
        })
        .collect()
}

// =============================================================================================
// Finding 1: whose record counts
// =============================================================================================

#[test]
fn f1_a_strangers_queue_record_is_not_the_rooms_queue_and_its_acks_swallow_nothing() {
    // Before: a member-scope record from someone who was not the authority could replace the queue,
    // be copied into the room by the authority, and carry acks that made the authority drop a
    // member's later edits. Now `room/queue` is the only queue, the daemon takes a room write only
    // from the coordinator, and nothing reads a member-scope queue.
    let mut w = room_of(3, 120.0, 0);
    let auth = (0..3).find(|&i| w.n(i).m.is_authority()).expect("a coordinator");
    let (one, two) = ((auth + 1) % 3, (auth + 2) % 3);
    w.command(one, add_cmd(1));
    w.run(2_000);
    let before: Vec<_> = (0..3).map(|i| w.n(i).m.queue_view().map(|v| (v.rev, v.entries.len()))).collect();
    assert!(before.iter().all(|v| *v == before[0] && v.is_some_and(|x| x.1 == 1)), "{before:?}");
    let mut forged = qrec(0x7FFF_FFFF, &[9, 9, 9]);
    for i in 0..3 {
        forged.acks.push((w.sim.key(i).0, 0x7FFF_FFFF));
    }
    w.raw_write(two, WriteScope::Member, NAME_QUEUE, forged.encode());
    assert!(!w.try_raw_write(two, WriteScope::Room, NAME_QUEUE, forged.encode()), "the daemon took a room write from a member that is not the coordinator");
    w.run(3_000);
    let after: Vec<_> = (0..3).map(|i| w.n(i).m.queue_view().map(|v| (v.rev, v.entries.len()))).collect();
    assert_eq!(after, before, "a stranger's record changed the room's queue");
    // A later edit of the member the forged acks name lands.
    w.command(two, add_cmd(2));
    w.run(2_000);
    for i in 0..3 {
        let v = w.n(i).m.queue_view().unwrap();
        let srcs: Vec<_> = v.entries.iter().map(|e| e.source.clone()).collect();
        assert_eq!(srcs, vec![link(1), link(2)], "member {i}");
    }
}

#[test]
fn f1_a_revision_at_the_ceiling_does_not_freeze_the_arbiter() {
    for top in [0x7FFF_FFFF, u32::MAX] {
        let mut a = arb(ArbFaults::default());
        let mut acts = a.handle(S, aqueue(A, v(0, 3), &qrec(top, &[9])));
        acts.extend(qrequest(&mut a, 2 * S, B, 3, add_op(2)));
        let w = queue_writes(&acts);
        assert!(!w.is_empty());
        let last = w.last().unwrap();
        assert_eq!(last.entries.len(), 2, "rev {top:#x}");
        assert!(w.iter().all(|q| q.rev < HARD_LIMIT), "the arbiter wrote revision {:#x}, which every member drops", last.rev);
        assert_eq!(last.last_applied(&k(B)), Some(3));
    }
}

// =============================================================================================
// Finding 2 and P1: nothing rolls back when the coordinator (or a member) leaves
// =============================================================================================

/// A's arbiter watched C write the queue up to revision 50; C leaves and A gets the claim.
fn queue_after_handover(faults: ArbFaults) -> Vec<Action> {
    let mut cfg = ArbConfig::new(k(A), 1_000);
    cfg.faults = faults;
    let mut a = Arbiter::new(cfg);
    a.handle(0, acoord(0, A, CoordState::Live));
    a.handle(0, ArbEvent::Synced);
    a.handle(0, aqueue(A, v(0, 2), &qrec(10, &[1])));
    a.handle(S, acoord(1, C, CoordState::Live));
    a.handle(S, aqueue(C, v(1, 4), &qrec(50, &[1, 2, 3])));
    a.handle(2 * S, ArbEvent::Tick);
    a.handle(3 * S, acoord(1, C, CoordState::Left));
    a.handle(3 * S, ArbEvent::Member { key: k(C), state: MemberState::Removed });
    let mut acts = a.handle(4 * S, acoord(2, A, CoordState::Live));
    let acts2 = { let x = std::mem::take(&mut acts); commit(&mut a, 4 * S, x) };
    let mut all = acts2;
    all.extend(qrequest(&mut a, 5 * S, B, 1, add_op(4)));
    all
}

#[test]
fn f2_the_queue_does_not_roll_back_when_the_coordinator_leaves() {
    let all = queue_after_handover(ArbFaults::default());
    let w = queue_writes(&all);
    assert!(w.len() >= 2, "{w:?}");
    assert_eq!(w[0].entries.len(), 3, "the takeover re-anchored a rolled-back queue");
    assert!(w[0].rev > 50);
    let last = w.last().unwrap();
    assert_eq!(last.entries.len(), 4, "the next edit did not continue the room's queue");
    assert!(last.rev > w[0].rev);
}

#[test]
fn red_f2_an_arbiter_that_starts_fresh_at_a_takeover_loses_the_queue() {
    let all = queue_after_handover(ArbFaults { fresh_on_takeover: true, ..Default::default() });
    assert_eq!(queue_writes(&all).last().map(|q| q.entries.len()), Some(1), "the oracle must see the queue rolled back to one entry");
}

#[test]
fn f2_the_rooms_queue_survives_its_coordinator_leaving() {
    let mut w = room_of(3, 120.0, 0);
    let auth = (0..3).find(|&i| w.n(i).m.is_authority()).unwrap();
    let rest: Vec<usize> = (0..3).filter(|&i| i != auth).collect();
    for n in 1..=3 {
        w.command(rest[0], add_cmd(n));
    }
    w.run(2_500);
    let rev = w.n(rest[0]).m.queue_view().unwrap().rev;
    let epoch = w.n(rest[0]).m.queue_version().unwrap().epoch();
    w.kill(auth, false);
    let took = w.run_until(20_000, |w| rest.iter().any(|&i| w.n(i).m.is_authority()) && rest.iter().all(|&i| w.n(i).m.queue_version().is_some_and(|v| v.epoch() > epoch)));
    assert!(took.is_some(), "no new coordinator re-anchored the queue");
    for &i in &rest {
        let v = w.n(i).m.queue_view().expect("a queue");
        assert!(v.entries.len() == 3 && v.rev >= rev, "member {i}: rolled back to revision {} with {} entries", v.rev, v.entries.len());
    }
    w.command(rest[1], add_cmd(4));
    w.run(2_500);
    for &i in &rest {
        assert_eq!(w.n(i).m.queue_view().unwrap().entries.len(), 4, "member {i}: the next edit did not continue the queue");
    }
}

/// P1 at the unit level: A's arbiter holds an old film it wrote itself (term 0) and the newer film
/// C's arbiter wrote (term 1); C leaves and A gets the claim. A continues the newer film, the same
/// playing of it (film id), and a follower that saw both never goes back.
fn p1_handover(faults: ArbFaults) -> (Vec<Intent>, Vec<Vec<u8>>) {
    let old = film(1, 11, 10_000, 5 * S, 100_000);
    let new = film(2, 22, 20_000, 5 * S, 100_000);
    let mut cfg = ArbConfig::new(k(A), 1_000);
    cfg.faults = faults;
    let mut a = Arbiter::new(cfg);
    a.handle(0, acoord(0, A, CoordState::Live));
    a.handle(0, ArbEvent::Synced);
    a.handle(0, apev(A, v(0, 3), &old));
    a.handle(S, acoord(1, C, CoordState::Live));
    a.handle(S, apev(C, v(1, 2), &new));
    a.handle(2 * S, ArbEvent::Tick);
    a.handle(3 * S, acoord(1, C, CoordState::Left));
    let mut acts = Vec::new();
    for t in 0..8 {
        acts.extend(a.handle(3 * S + t * 500_000, ArbEvent::Tick));
    }
    acts.extend(a.handle(7 * S, acoord(2, A, CoordState::Live)));
    for t in 1..10 {
        acts.extend(a.handle(7 * S + t * 500_000, ArbEvent::Tick));
    }
    let written = playback_writes(&acts);
    // The follower on A: the same records, in the daemon's version order.
    let mut m = machine(A, 1, Faults::default());
    let mut fl = Vec::new();
    fl.extend(m.handle(0, coord(0, A, CoordState::Live)));
    fl.extend(m.handle(0, pev(A, v(0, 3), &old)));
    fl.extend(m.handle(S, coord(1, C, CoordState::Live)));
    fl.extend(m.handle(S, pev(C, v(1, 2), &new)));
    fl.extend(m.handle(3 * S, coord(1, C, CoordState::Left)));
    fl.extend(m.handle(4 * S, Event::Tick));
    fl.extend(m.handle(7 * S, coord(2, A, CoordState::Live)));
    for (i, w) in written.iter().enumerate() {
        fl.extend(m.handle(7 * S + 1, pev(A, v(2, i as u64 + 1), w)));
    }
    fl.extend(m.handle(9 * S, Event::Tick));
    (written, loads(&fl))
}

#[test]
fn p1_playback_does_not_roll_back_when_the_coordinator_leaves() {
    let (written, loads) = p1_handover(ArbFaults::default());
    assert!(!written.is_empty(), "the new arbiter never re-anchored the film");
    for w in &written {
        assert_eq!((w.source.clone(), w.film), (link(2), 22), "the arbiter wrote another film than the newest: {w:?}");
    }
    assert!(!loads.iter().any(|s| *s == link(1)) || loads.iter().rposition(|s| *s == link(1)) < loads.iter().position(|s| *s == link(2)), "the room went back to the film it had left: {loads:?}");
    assert_eq!(loads.iter().filter(|s| **s == link(2)).count(), 1, "the newer film was loaded again at the takeover: {loads:?}");
}

#[test]
fn red_p1_an_arbiter_that_starts_fresh_at_a_takeover_drops_the_film() {
    let (written, _) = p1_handover(ArbFaults { fresh_on_takeover: true, ..Default::default() });
    assert!(written.iter().all(|w| w.source != link(2)), "the oracle must see the film not carried over");
}

/// P1 on the simulator: three members watch film 2 (film 1 before it); `leaver` goes (gracefully or
/// silently). Nobody goes back to film 1, nobody reloads film 2, and the room keeps the same playing of
/// film 2 (its film id) and its timeline.
fn p1_world(leaver_is_coordinator: bool, silent: bool) {
    let mut w = room_of(3, 600.0, 0);
    let auth = (0..3).find(|&i| w.n(i).m.is_authority()).unwrap();
    let other = (auth + 1) % 3;
    w.command(other, url("https://example.test/second.mp4"));
    let all: Vec<usize> = (0..3).collect();
    let ok = w.run_until(10_000, |w| all.iter().all(|&i| w.n(i).p.src == b"https://example.test/second.mp4" && w.n(i).p.playing_ready()));
    assert!(ok.is_some(), "the second film never played everywhere");
    w.run(3_000);
    let film_id = w.n(other).m.view(w.sim.now_us).film.unwrap();
    let leaver = if leaver_is_coordinator { auth } else { (auth + 2) % 3 };
    let rest: Vec<usize> = all.iter().copied().filter(|&i| i != leaver).collect();
    let loads_before: Vec<usize> = rest.iter().map(|&i| w.n(i).p.load_log.len()).collect();
    let pos_before = w.n(rest[0]).p.pos;
    w.kill(leaver, silent);
    let t0 = w.sim.now_us;
    let mut worst_skew: f64 = 0.0;
    for _ in 0..(30_000 / STEP_MS) {
        w.step();
        if rest.iter().all(|&i| w.n(i).p.playing_ready()) {
            worst_skew = worst_skew.max(w.skew(&rest));
        }
    }
    let label = format!("leaver {} silent {silent}", if leaver_is_coordinator { "coordinator" } else { "member" });
    for (j, &i) in rest.iter().enumerate() {
        let n = w.n(i);
        let after: Vec<String> = n.p.load_log[loads_before[j]..].iter().map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        assert!(after.is_empty(), "{label}: member {i} loaded {after:?} after the leave");
        assert_eq!(n.p.src, b"https://example.test/second.mp4", "{label}: member {i} shows another film");
        let view = n.m.view(w.sim.now_us);
        assert_eq!(view.film, Some(film_id), "{label}: member {i} follows another playing of the film");
        assert!(n.p.playing_ready() && !n.p.paused, "{label}: member {i} is not playing");
        // 30 s later the film has moved on about 30 s, not restarted or jumped back.
        let moved = n.p.pos - pos_before;
        assert!(moved > 25.0 && moved < 35.0, "{label}: member {i} moved {moved:.1} s in {:.1} s", (w.sim.now_us - t0) as f64 / 1e6);
    }
    assert!(worst_skew < 1.0, "{label}: skew {worst_skew:.2} s after the leave");
    if leaver_is_coordinator {
        assert!(rest.iter().any(|&i| w.n(i).m.is_authority()), "{label}: nobody took the claim");
        assert!(rest.iter().all(|&i| w.n(i).m.view(w.sim.now_us).sync.room == "ok"), "{label}: {:?}", rest.iter().map(|&i| w.n(i).m.view(w.sim.now_us).sync).collect::<Vec<_>>());
    }
}

#[test]
fn p1_on_the_simulator_the_film_survives_the_coordinator_leaving() {
    p1_world(true, false);
}

#[test]
fn p1_on_the_simulator_the_film_survives_the_coordinator_crashing() {
    p1_world(true, true);
}

#[test]
fn p1_on_the_simulator_the_film_survives_a_member_leaving() {
    p1_world(false, false);
}

// =============================================================================================
// Finding 3: the size cap and what grows after an add
// =============================================================================================

#[test]
fn f3_a_full_queue_cannot_outgrow_the_daemons_limit() {
    let mut q = QueueRec::default();
    let long = |n: u32| format!("https://example.test/{n}/{}", "x".repeat(560)).into_bytes();
    let mut n = 0;
    loop {
        n += 1;
        let op = QueueOp::Add { kind: SourceKind::Url, source: long(n), next: false, play: false };
        if q.apply(&op).is_err() {
            break;
        }
        assert!(n < 100);
    }
    // Then shorter links, until the record is as full as the add check allows.
    for len in [400usize, 250, 150, 100, 60, 40, 25, 15, 8] {
        for _ in 0..50 {
            n += 1;
            let src = format!("https://e.test/{n}/{}", "y".repeat(len)).into_bytes();
            if q.apply(&QueueOp::Add { kind: SourceKind::Url, source: src, next: false, play: false }).is_err() {
                break;
            }
        }
    }
    // Eight members, each doing something to the queue, and every entry gets played.
    for s in 0..8u8 {
        q.ack(k(s), 100 + s as u32);
        let id = q.entries[(s as usize) % q.entries.len()].id;
        let _ = q.apply(&QueueOp::PlayAt { id });
        q.cur_film = u64::MAX;
        assert!(q.encode().len() <= 4096, "{} bytes after sender {s}", q.encode().len());
    }
    for e in q.entries.clone() {
        let _ = q.apply(&QueueOp::PlayAt { id: e.id });
    }
    for s in 8..20u8 {
        q.ack(k(s), 200 + s as u32);
    }
    assert!(q.encode().len() <= 4096, "{} bytes with every ack slot used and every entry played", q.encode().len());
}

// =============================================================================================
// Finding 4: an answer waits for the daemon; a refused pipeline is not applied twice
// =============================================================================================

fn f4_first_answer(faults: ArbFaults) -> Vec<Action> {
    let mut a = arb(faults);
    qrequest(&mut a, S, B, 1, add_op(1))
}

#[test]
fn f4_a_retry_is_not_answered_applied_before_the_daemon_took_the_write() {
    let mut a = arb(ArbFaults::default());
    let acts = qrequest(&mut a, S, B, 1, add_op(1));
    let t = write_tokens(&acts);
    assert_eq!(t.len(), 1);
    assert!(sends(&acts).is_empty(), "answered before the write was taken");
    // The sender's first retry (250 ms) arrives before the daemon answered.
    let retry = qrequest(&mut a, S + 250_000, B, 1, add_op(1));
    assert!(qstatus(&retry).iter().all(|c| c.1 != QueueStatus::Applied), "a retry was told 'applied' from an uncommitted record");
    assert!(write_tokens(&retry).is_empty(), "the retry was written again while the first was in flight");
    // The daemon refuses (the coordinator changed): nothing was applied, so the next retry applies it.
    let r = a.handle(S + 300_000, ArbEvent::WriteResult { token: t[0], ok: false });
    assert!(sends(&r).is_empty(), "a refused write was answered");
    assert!(a.queue().is_none_or(|q| q.entries.is_empty()), "the refused edit stayed in the arbiter's queue");
    let again = qrequest(&mut a, S + 600_000, B, 1, add_op(1));
    let w = queue_writes(&again);
    assert_eq!(w.len(), 1, "the edit was lost: the retry found it 'applied'");
    assert_eq!(w[0].entries.len(), 1);
    // Taken: now, and only now, the answer goes out.
    let done = a.handle(S + 650_000, ArbEvent::WriteResult { token: write_tokens(&again)[0], ok: true });
    assert!(qstatus(&done).contains(&(1, QueueStatus::Applied)));
}

#[test]
fn red_f4_replying_before_the_write_tells_the_sender_applied_too_early() {
    let acts = f4_first_answer(ArbFaults { reply_before_write: true, ..Default::default() });
    assert!(qstatus(&acts).contains(&(1, QueueStatus::Applied)), "the oracle must see the early answer");
}

#[test]
fn f4_two_refused_pipelined_edits_are_each_applied_once() {
    // B's and C's edits are both written before the daemon answers either; both are refused.
    let mut a = arb(ArbFaults::default());
    let a1 = qrequest(&mut a, S, B, 1, add_op(1));
    let a2 = qrequest(&mut a, S + 1000, C, 1, add_op(2));
    let (t1, t2) = (write_tokens(&a1), write_tokens(&a2));
    assert_eq!((t1.len(), t2.len()), (1, 1), "the edits were not both written before an answer");
    assert_eq!(queue_writes(&a2)[0].entries.len(), 2, "the second write is built on the first");
    a.handle(S + 2000, ArbEvent::WriteResult { token: t1[0], ok: false });
    a.handle(S + 3000, ArbEvent::WriteResult { token: t2[0], ok: false });
    // Both senders retry (same ids), and keep retrying until answered.
    let mut now = 2 * S;
    let mut answered = std::collections::BTreeSet::new();
    for _ in 0..6 {
        now += 600_000;
        for (who, n) in [(B, 1), (C, 2)] {
            if answered.contains(&who) {
                continue;
            }
            let acts = qrequest(&mut a, now, who, 1, add_op(n));
            let all = commit(&mut a, now, acts);
            if qstatus(&all).contains(&(1, QueueStatus::Applied)) {
                answered.insert(who);
            }
        }
    }
    assert_eq!(answered.len(), 2);
    let urls: Vec<_> = a.queue().unwrap().entries.iter().map(|e| String::from_utf8_lossy(&e.source).into_owned()).collect();
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert_ne!(urls[0], urls[1], "{urls:?}");
}

// =============================================================================================
// Finding 5: a resubscribe keeps what was in force
// =============================================================================================

#[test]
fn f5_an_edit_after_a_resubscribe_continues_the_queue_it_does_not_replace_it() {
    // The daemon restarts the `room/queue` subscription (a Reset, the snapshot follows); an edit
    // arriving in between must not be applied to an empty queue.
    let mut a = arb(ArbFaults::default());
    a.handle(0, aqueue(A, v(0, 2), &qrec(7, &[1, 2])));
    a.handle(S, ArbEvent::QueueReset);
    let acts = qrequest(&mut a, 2 * S, B, 1, add_op(3));
    let w = queue_writes(&acts);
    assert!(w.iter().all(|q| q.entries.len() != 1), "the room's queue was replaced by a queue of one: {w:?}");
}

#[test]
fn f5_a_playback_resubscribe_does_not_restart_the_queues_film() {
    // The queue plays entry 1; 30 s in, the `room/playback` subscription restarts. The arbiter must
    // not take the gap for "the queue's film is not playing" and write it again from 0.
    let mut a = arb(ArbFaults::default());
    a.handle(0, aqueue(A, v(0, 2), &qrec(7, &[1, 2])));
    let acts = qrequest(&mut a, S, B, 1, QueueOp::PlayAt { id: 1 });
    let acts = commit(&mut a, S, acts);
    let started = playback_writes(&acts);
    assert_eq!(started.len(), 1);
    let mut acts = a.handle(31 * S, ArbEvent::PlaybackReset);
    acts.extend(a.handle(31 * S + 50_000, ArbEvent::Tick));
    let w = playback_writes(&acts);
    assert!(w.iter().all(|i| i.position_ms > 25_000), "the film was restarted from {:?} ms", w.iter().map(|i| i.position_ms).collect::<Vec<_>>());
}

// =============================================================================================
// Finding 7 and 6: an end belongs to the load it was read under; a seek belongs to its film
// =============================================================================================

fn report(token: u32, state: PlayerState, pos: f64, dur: f64) -> Event {
    Event::Player(PlayerReport { token, state, position_s: pos, duration_s: dur, paused: false, sample_us: None })
}

/// A follows its own arbiter's films: film 1 at `S`, film 2 a second later. Returns what the second
/// load and the reports after it produced.
fn stale_end(faults: Faults) -> Vec<Action> {
    let mut a = machine(A, 1, faults);
    a.handle(0, coord(0, A, CoordState::Live));
    let mut now = S;
    let t1 = load_token(&a.handle(now, pev(A, v(0, 1), &film(1, 1, 0, now, 10_000)))).expect("film 1 loaded");
    now += 500_000;
    a.handle(now, report(t1, PlayerState::Ready, 0.0, 10.0));
    now += S;
    let mut acts = a.handle(now, pev(A, v(0, 2), &film(2, 2, 0, now, 10_000)));
    let t2 = load_token(&acts).expect("film 2 loaded");
    // The player's observed properties still say "ended at 10 s of 10": under the new token, once.
    now += 100_000;
    acts.extend(a.handle(now, report(t2, PlayerState::Ended, 10.0, 10.0)));
    for i in 1..6 {
        now += 100_000;
        acts.extend(a.handle(now, report(t2, PlayerState::Ready, 0.1 * i as f64, 10.0)));
    }
    acts
}

#[test]
fn f7_a_stale_end_state_under_a_new_load_is_not_the_films_end() {
    let acts = stale_end(Faults::default());
    assert!(!acts.contains(&Action::Notice(Notice::Finished)), "a stale end state ended the film");
    assert_eq!(loads(&acts), vec![link(2)], "the film was loaded again");
    // ... and nothing told the arbiter it ended.
    let ended = acts.iter().any(|a| matches!(a, Action::Write { name, value, .. } if *name == NAME_SEEN && Seen::decode(value).is_ok_and(|s| s.state == SeenState::Ended)));
    assert!(!ended, "an end was reported for film 2");
}

#[test]
fn red_f7_an_unsettled_end_state_is_believed() {
    let acts = stale_end(Faults { queue_ended_unsettled: true, ..Default::default() });
    assert!(acts.contains(&Action::Notice(Notice::Finished)), "the oracle must see the stale end believed");
}

#[test]
fn f7_a_real_end_that_stands_is_still_believed_without_ever_being_seen_playing() {
    // A clip so short, or a cache so warm, that the first thing the player says is "ended".
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, coord(0, A, CoordState::Live));
    let mut now = S;
    let t = load_token(&a.handle(now, pev(A, v(0, 1), &film(1, 1, 9_500, now, 10_000)))).unwrap();
    let mut all = Vec::new();
    for _ in 0..8 {
        now += 100_000;
        all.extend(a.handle(now, report(t, PlayerState::Ended, 10.0, 10.0)));
    }
    assert!(all.contains(&Action::Notice(Notice::Finished)));
}

#[test]
fn f7_duplicate_and_late_end_reports_advance_the_queue_once() {
    let mut a = arb(ArbFaults::default());
    a.handle(0, aqueue(A, v(0, 2), &qrec(7, &[1, 2, 3])));
    let acts = { let x = qrequest(&mut a, S, B, 1, QueueOp::PlayAt { id: 1 }); commit(&mut a, S, x) };
    let f1 = playback_writes(&acts)[0].film;
    // 11 s later every member reports film 1 ended, twice.
    let mut all = Vec::new();
    for who in [A, B, C, B] {
        let acts = a.handle(12 * S, seen(who, f1, SeenState::Ended, 10_000));
        all.extend(commit(&mut a, 12 * S, acts));
    }
    let w = playback_writes(&all);
    assert_eq!(w.iter().map(|i| i.source.clone()).collect::<Vec<_>>(), vec![link(2)], "film 1's end moved the queue more than once");
    // A late report about film 1, after film 2 started: nothing.
    let late = a.handle(13 * S, seen(C, f1, SeenState::Ended, 10_000));
    assert!(playback_writes(&late).is_empty() && queue_writes(&late).is_empty(), "{late:?}");
    assert_eq!(a.queue().unwrap().cur, 2);
}

fn early_end(faults: ArbFaults) -> Vec<Intent> {
    // A member says film 1 ended (its player dropped the stream early, or its clock is off), but
    // the room's timeline is only 3 s into the 10 s film.
    let mut a = arb(faults);
    a.handle(0, aqueue(A, v(0, 2), &qrec(7, &[1, 2])));
    let acts = { let x = qrequest(&mut a, S, B, 1, QueueOp::PlayAt { id: 1 }); commit(&mut a, S, x) };
    let f1 = playback_writes(&acts)[0].film;
    let acts = a.handle(4 * S, seen(B, f1, SeenState::Ended, 10_000));
    playback_writes(&commit(&mut a, 4 * S, acts))
}

#[test]
fn f7_an_end_report_before_the_room_reaches_the_end_does_not_advance() {
    assert!(early_end(ArbFaults::default()).is_empty(), "the queue moved on 7 s before the end");
}

#[test]
fn red_f7_advancing_on_any_end_report_skips_the_rest_of_the_film() {
    assert!(!early_end(ArbFaults { advance_any_end: true, ..Default::default() }).is_empty(), "the oracle must see the early advance");
}

/// B follows A. B seeks while film 1 plays; the film changes before the request is answered.
fn seek_across_films(faults: Faults) -> Vec<Action> {
    let mut b = machine(B, 5, faults);
    b.handle(0, coord(0, A, CoordState::Live));
    b.handle(0, pev(A, v(0, 1), &film(1, 1, 9_000, S, 10_000)));
    let mut all = b.handle(S, Event::Command(UserCommand::SeekTo(9.0)));
    all.extend(b.handle(S + 1000, pev(A, v(0, 2), &film(2, 2, 0, S, 10_000))));
    for i in 1..8 {
        all.extend(b.handle(S + i * 300_000, Event::Tick));
    }
    all
}

fn seek_sends(acts: &[Action]) -> Vec<Control> {
    sends(acts)
        .into_iter()
        .filter(|c| matches!(c, Control::Request { body, .. } | Control::RequestFor { body, .. } if body.seek_ms.is_some()))
        .collect()
}

#[test]
fn f6_a_seek_made_against_the_previous_film_is_not_sent_to_the_next() {
    let all = seek_across_films(Faults::default());
    let seeks = seek_sends(&all);
    // One send happens at the command itself (against film 1); none may follow the change.
    assert_eq!(seeks.len(), 1, "the seek was sent again after the film changed: {seeks:?}");
    assert!(matches!(seeks[0], Control::RequestFor { .. }));
    assert!(all.contains(&Action::Notice(Notice::ControlUnavailable)));
}

#[test]
fn red_f6_an_untagged_seek_follows_the_next_film() {
    let seeks = seek_sends(&seek_across_films(Faults { queue_stale_request: true, ..Default::default() }));
    assert!(seeks.len() > 1 && seeks.iter().all(|c| matches!(c, Control::Request { .. })), "the oracle must see the seek re-sent: {seeks:?}");
}

#[test]
fn f6_the_arbiter_drops_a_seek_made_against_another_film() {
    let mut a = arb(ArbFaults::default());
    let load = |n: u32| Body { source: Some((SourceKind::Url, link(n))), ..Default::default() };
    let first = { let x = prequest(&mut a, S, C, 1, load(2)); commit(&mut a, S, x) };
    let tag_first = film_tag(&playback_writes(&first)[0]);
    // The same link loaded again is another playing of it.
    let again = { let x = prequest(&mut a, 2 * S, C, 2, load(2)); commit(&mut a, 2 * S, x) };
    let tag_now = film_tag(&playback_writes(&again)[0]);
    assert_ne!(tag_first, tag_now);
    let key = a.acting().unwrap();
    let seek = |id: u32, tag: u32, ms: u64| Control::RequestFor { req_id: id, key, tag, body: Body { seek_ms: Some(ms), ..Default::default() } };
    let c = seek(1, tag_first, 9_000);
    let acts = a.handle(3 * S, ArbEvent::Message { from: k(B), payload: c.encode() });
    assert!(playback_writes(&acts).is_empty(), "a seek meant for the earlier playing was applied to this one");
    assert!(sends(&acts).iter().any(|c| matches!(c, Control::Reply { status: ReplyStatus::BadRequest, .. })));
    let c = seek(2, tag_now, 3_000);
    let ok = { let x = a.handle(3 * S, ArbEvent::Message { from: k(B), payload: c.encode() }); commit(&mut a, 3 * S, x) };
    assert_eq!(playback_writes(&ok).iter().map(|i| i.position_ms).collect::<Vec<_>>(), vec![3_000]);
    assert!(sends(&ok).iter().any(|c| matches!(c, Control::Reply { status: ReplyStatus::Applied, .. })));
}

// =============================================================================================
// Finding 8: replies come from the coordinator and carry sane numbers
// =============================================================================================

fn follower_b_with_pending(faults: Faults) -> (Cowatch, u32) {
    let mut b = machine(B, 5, faults);
    b.handle(0, coord(0, A, CoordState::Live));
    b.handle(0, qev(A, v(0, 1), &qrec(1, &[1])));
    let acts = b.handle(S, Event::Command(UserCommand::Queue(add_op(1))));
    let req = sends(&acts)
        .into_iter()
        .find_map(|c| match c {
            Control::QueueRequest { req_id, .. } => Some(req_id),
            _ => None,
        })
        .expect("a request went out");
    (b, req)
}

fn forged_reply(faults: Faults) -> usize {
    let (mut b, req) = follower_b_with_pending(faults);
    let forged = Control::QueueReply { req_id: req, status: QueueStatus::Applied, rev: 1, id: 0 }.encode();
    b.handle(2 * S, Event::Message { from: k(X), payload: forged });
    b.queue_view().map_or(0, |v| v.pending.len())
}

#[test]
fn f8_a_reply_from_somebody_else_does_not_answer_our_request() {
    assert_eq!(forged_reply(Faults::default()), 1, "a stranger answered our edit");
}

#[test]
fn red_f8_a_reply_believed_from_anyone_answers_our_request() {
    assert_eq!(forged_reply(Faults { reply_from_anyone: true, ..Default::default() }), 0, "the oracle must see the stranger believed");
}

#[test]
fn f8_a_stale_reply_with_an_absurd_number_cannot_push_our_ids_to_the_ceiling() {
    let (mut b, req) = follower_b_with_pending(Faults::default());
    let stale = Control::QueueReply { req_id: req, status: QueueStatus::Stale, rev: 0xFFFF_FFFF, id: 0 }.encode();
    b.handle(2 * S, Event::Message { from: k(A), payload: stale });
    let acts = b.handle(3 * S, Event::Command(UserCommand::Queue(add_op(2))));
    let mut all = acts;
    all.extend(b.handle(4 * S, Event::Tick));
    let mut n = 0;
    for c in sends(&all) {
        if let Control::QueueRequest { req_id, .. } = c {
            n += 1;
            assert!(req_id < HARD_LIMIT, "a request went out with id {req_id:#x}");
        }
    }
    assert!(n > 0);
}

// =============================================================================================
// Finding 9: ids cannot overflow
// =============================================================================================

#[test]
fn f9_next_id_at_the_ceiling_is_refused_not_wrapped() {
    let mut q = QueueRec { rev: 1, next_id: u32::MAX, ..Default::default() };
    let r = std::panic::catch_unwind(move || q.apply(&add_op(1)));
    assert!(matches!(r, Ok(Err(_))), "an add at the id ceiling panicked or wrapped");
    let hostile = QueueRec { rev: 1, next_id: u32::MAX, ..Default::default() }.encode();
    assert!(QueueRec::decode(&hostile).is_err(), "a record with next_id = u32::MAX decodes");
}

// =============================================================================================
// Findings 12, 13, 14, 16, 17
// =============================================================================================

/// An outside film (not from the queue) plays and ends; the queue gets an entry before or after.
fn outside_film_end(add_first: bool, faults: ArbFaults) -> Vec<Intent> {
    let mut a = arb(faults);
    let load = Body { source: Some((SourceKind::Url, link(7))), ..Default::default() };
    let acts = { let x = prequest(&mut a, S, B, 1, load); commit(&mut a, S, x) };
    let f7 = playback_writes(&acts)[0].film;
    let mut all = Vec::new();
    if add_first {
        all.extend({ let x = qrequest(&mut a, 2 * S, C, 1, add_op(1)); commit(&mut a, 2 * S, x) });
    }
    for who in [A, B, C] {
        all.extend({ let x = a.handle(12 * S, seen(who, f7, SeenState::Ended, 10_000)); commit(&mut a, 12 * S, x) });
    }
    if !add_first {
        all.extend({ let x = qrequest(&mut a, 13 * S, C, 1, add_op(1)); commit(&mut a, 13 * S, x) });
    }
    for t in 1..8 {
        all.extend(a.handle(13 * S + t * 300_000, ArbEvent::Tick));
    }
    playback_writes(&all)
}

#[test]
fn f12_the_arbiter_does_not_start_the_queue_because_an_outside_film_ended() {
    for add_first in [false, true] {
        let w = outside_film_end(add_first, ArbFaults::default());
        assert!(w.is_empty(), "add_first {add_first}: the first entry started by itself: {w:?}");
    }
}

#[test]
fn red_f12_advancing_on_any_end_starts_the_queue() {
    let w = outside_film_end(true, ArbFaults { advance_any_end: true, ..Default::default() });
    assert!(w.iter().any(|i| i.source == link(1)), "the oracle must see the queue started");
}

#[test]
fn f12_an_exhausted_queue_does_not_start_again_from_the_top() {
    let mut q = qrec(5, &[1, 2, 3]);
    q.played = vec![1, 2, 3];
    assert!(q.advance().is_none(), "the round was over; an outside film's end restarted the queue");
    q.repeat = Repeat::All;
    assert!(q.advance().is_some());
}

#[test]
fn f13_a_file_path_is_never_queued() {
    // The follower refuses it before sending ...
    let mut b = machine(B, 5, Faults::default());
    b.handle(0, coord(0, A, CoordState::Live));
    let file = QueueOp::Add { kind: SourceKind::File, source: b"/home/x/film.mkv".to_vec(), next: false, play: false };
    let acts = b.handle(S, Event::Command(UserCommand::Queue(file.clone())));
    assert!(sends(&acts).is_empty(), "a local path was sent to the room's queue");
    assert!(acts.contains(&Action::Notice(Notice::QueueRefused(Refusal::BadLink))));
    // ... and the arbiter refuses one that arrives anyway.
    let mut a = arb(ArbFaults::default());
    let acts = qrequest(&mut a, S, B, 1, file);
    assert!(queue_writes(&acts).is_empty(), "a local path went into the room's queue");
    assert_eq!(qstatus(&acts), vec![(1, QueueStatus::BadRequest)]);
}

/// The queue plays entry 1 of [1, 2]; members' players report on it.
fn failing_entry(reports: &[(u8, SeenState)]) -> Vec<Intent> {
    let mut a = arb(ArbFaults::default());
    a.handle(0, aqueue(A, v(0, 2), &qrec(7, &[1, 2])));
    let acts = { let x = qrequest(&mut a, S, B, 1, QueueOp::PlayAt { id: 1 }); commit(&mut a, S, x) };
    let f1 = playback_writes(&acts)[0].film;
    let mut all = Vec::new();
    for (who, st) in reports {
        all.extend({ let x = a.handle(2 * S, seen(*who, f1, *st, 0)); commit(&mut a, 2 * S, x) });
    }
    all.extend(a.handle(3 * S, ArbEvent::Tick));
    playback_writes(&all)
}

#[test]
fn f14_the_queue_moves_on_when_every_player_fails_an_entry_and_only_then() {
    use SeenState::*;
    // (Reports are fed in this order; the arbiter judges on each one, so the failures come last.)
    let w = failing_entry(&[(C, Idle), (B, Showing), (A, Failed)]);
    assert!(w.is_empty(), "one host's trouble cut the room's film short: {w:?}");
    let w = failing_entry(&[(C, Idle), (B, Failed), (A, Failed)]);
    assert_eq!(w.iter().map(|i| i.source.clone()).collect::<Vec<_>>(), vec![link(2)], "the queue stalled on an entry no player can open");
    // The coordinator alone has a player (the others only listen) and it fails: the queue moves on.
    let w = failing_entry(&[(A, Failed)]);
    assert_eq!(w.iter().map(|i| i.source.clone()).collect::<Vec<_>>(), vec![link(2)]);
}

#[test]
fn f16_a_record_of_a_newer_version_is_left_alone() {
    let mut v3 = qrec(9, &[1, 2]).encode();
    v3[0] = 3;
    // The arbiter: no takeover write, no edit, the sender told.
    let mut cfg = ArbConfig::new(k(A), 1_000);
    cfg.faults = ArbFaults::default();
    let mut a = Arbiter::new(cfg);
    a.handle(0, acoord(0, C, CoordState::Live));
    a.handle(0, ArbEvent::Synced);
    a.handle(S, ArbEvent::Queue { writer: k(C), version: v(0, 3), value: v3.clone() });
    let mut acts = a.handle(2 * S, acoord(1, A, CoordState::Live));
    acts.extend(qrequest(&mut a, 3 * S, B, 1, add_op(3)));
    assert!(queue_writes(&acts).is_empty(), "wrote a queue over one it could not read");
    assert_eq!(qstatus(&acts), vec![(1, QueueStatus::Newer)]);
    // The follower: the person is told at once, nothing is sent.
    let mut b = machine(B, 5, Faults::default());
    b.handle(0, coord(0, A, CoordState::Live));
    b.handle(S, Event::Queue { writer: k(A), version: v(0, 3), value: v3 });
    let acts = b.handle(2 * S, Event::Command(UserCommand::Queue(add_op(3))));
    assert!(sends(&acts).is_empty());
    assert!(notice_named(&acts, "QueueNewer"), "the person was not told");
}

#[test]
fn f17_a_mode_change_that_changes_nothing_about_shuffle_keeps_the_played_list() {
    let mut q = qrec(5, &[1, 2, 3]);
    q.played = vec![1, 2];
    q.cur = 2;
    q.apply(&QueueOp::SetMode { repeat: Some(Repeat::All), shuffle: Some(false) }).unwrap();
    assert_eq!(q.played, vec![1, 2]);
}

#[test]
fn f17_a_retried_refusal_is_answered_as_before() {
    // The answer to a refused request is remembered per sender.
    let mut a = arb(ArbFaults::default());
    let first = qrequest(&mut a, S, B, 4, QueueOp::Remove { id: 99 });
    let again = qrequest(&mut a, S + 300_000, B, 4, QueueOp::Remove { id: 99 });
    assert_eq!(qstatus(&first), vec![(4, QueueStatus::Refused(Refusal::NoSuchEntry))]);
    assert_eq!(qstatus(&again), qstatus(&first));
}

// =============================================================================================
// Finding 18: the tests that were missing
// =============================================================================================

#[test]
fn t18_every_op_is_cut_short_at_every_byte_and_never_decodes() {
    let key = AuthKey { generation: 1, term: 2, holder: [7; 32] };
    for op in [
        QueueOp::Add { kind: SourceKind::Url, source: link(1), next: true, play: true },
        QueueOp::Remove { id: 4 },
        QueueOp::Move { id: 4, after: 0 },
        QueueOp::Clear,
        QueueOp::PlayAt { id: 3 },
        QueueOp::Next,
        QueueOp::Previous,
        QueueOp::SetMode { repeat: Some(Repeat::One), shuffle: None },
        QueueOp::SetMode { repeat: None, shuffle: Some(true) },
    ] {
        let e = Control::QueueRequest { req_id: 5, key, op: op.clone() }.encode();
        assert_eq!(Control::decode(&e).unwrap(), Control::QueueRequest { req_id: 5, key, op });
        for cut in 0..e.len() {
            assert!(Control::decode(&e[..cut]).is_err(), "decoded when cut to {cut} of {}", e.len());
        }
    }
}

/// A record in the exact bytes a version-2 build writes (frozen here); version 1 (`cur_rev`, before
/// 2026-12-23) and a later version are told apart.
#[test]
fn t18_a_frozen_version_2_record_still_reads_and_other_versions_are_told_apart() {
    let mut v2 = vec![2u8];
    v2.extend_from_slice(&9u32.to_le_bytes()); // rev
    v2.push(1 | 4); // repeat all, shuffle
    v2.extend_from_slice(&3u32.to_le_bytes()); // next_id
    v2.extend_from_slice(&2u32.to_le_bytes()); // cur
    v2.extend_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes()); // cur_film
    v2.push(0); // no acks
    v2.extend_from_slice(&0u16.to_le_bytes()); // played
    v2.extend_from_slice(&2u16.to_le_bytes()); // entries
    for (id, url) in [(1u32, "https://a.test/1"), (2, "https://a.test/2")] {
        v2.extend_from_slice(&id.to_le_bytes());
        v2.push(1);
        v2.extend_from_slice(&(url.len() as u16).to_le_bytes());
        v2.extend_from_slice(url.as_bytes());
    }
    let q = QueueRec::decode(&v2).unwrap();
    assert_eq!((q.rev, q.cur, q.cur_film, q.repeat, q.shuffle, q.entries.len()), (9, 2, 0x0102_0304_0506_0708, Repeat::All, true, 2));
    assert_eq!(q.encode(), v2, "the writer no longer produces the version-2 bytes");
    for ver in [1u8, 3] {
        let mut other = v2.clone();
        other[0] = ver;
        assert_eq!(QueueRec::decode(&other), Err(DecodeError::Version), "version {ver}");
    }
}

// =============================================================================================
// Findings 7, 6, 4 and a half-done advance on the simulator (several members, real timing)
// =============================================================================================

fn room_of(n: usize, secs: f64, stale_end_ms: u64) -> World {
    let mut w = World::new(33, n, net(0, 10));
    for i in 0..n {
        w.start(i, secs, 0.0, 1_000_000 * (i as i64 + 1) * 3, (i as f64 - 1.0) * 4_000.0);
        w.nm(i).p.stale_end_ms = stale_end_ms;
        w.run(100);
    }
    w.command(1, url("https://example.test/first.mp4"));
    let all: Vec<usize> = (0..n).collect();
    w.run_until(8_000, |w| w.all_playing(&all));
    w.run_until(5_000, |w| (0..n).all(|i| w.n(i).m.view(w.sim.now_us).queue_capable));
    w
}

fn add_cmd(n: u32) -> UserCommand {
    UserCommand::Queue(add_op(n))
}

fn srcs(w: &World, i: usize) -> Vec<String> {
    w.n(i).p.load_log.iter().map(|s| String::from_utf8_lossy(s).rsplit('/').next().unwrap().to_string()).collect()
}

/// Four entries of a ten second film, played through to the end; with `stale` every player says
/// "ended" for a moment after each load, and `racing` members seek near each film's end.
fn four_films(stale: u64, racing: bool, faults: Faults) -> (Vec<Vec<String>>, Vec<(String, f64)>) {
    let mut w = World::new(33, 3, net(0, 10));
    w.faults = faults;
    for i in 0..3 {
        w.start(i, 10.0, 0.0, 1_000_000 * (i as i64 + 1) * 3, (i as f64 - 1.0) * 4_000.0);
        w.nm(i).p.stale_end_ms = stale;
        w.run(100);
    }
    w.command(1, url("https://example.test/first.mp4"));
    w.run_until(8_000, |w| w.all_playing(&[0, 1, 2]));
    w.run_until(5_000, |w| (0..3).all(|i| w.n(i).m.view(w.sim.now_us).queue_capable));
    for n in 1..=4 {
        w.command(1, add_cmd(n));
    }
    w.run(2_500);
    let ids: Vec<u32> = w.n(0).m.queue_view().unwrap().entries.iter().map(|e| e.id).collect();
    w.command(2, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    let mut steps = 0;
    let mut seeked: Vec<u8> = Vec::new();
    while steps < 1_200 {
        w.run(50);
        steps += 1;
        if racing {
            // Member 2 keeps trying to seek back a little while the film it is looking at is nearly over.
            let n = w.n(2);
            if n.p.pos > 9.5 && n.p.src != seeked {
                seeked = n.p.src.clone();
                w.command(2, UserCommand::SeekTo(9.0));
            }
        }
        if (0..3).all(|i| w.n(i).p.load_log.len() >= 5) && w.n(0).p.pos > 9.9 {
            break;
        }
    }
    w.run(4_000);
    let loads: Vec<Vec<String>> = (0..3).map(|i| srcs(&w, i)).collect();
    let seeks = (0..3).flat_map(|i| w.n(i).p.seek_log.iter().map(|(s, t)| (String::from_utf8_lossy(s).rsplit('/').next().unwrap().to_string(), *t)).collect::<Vec<_>>()).collect();
    (loads, seeks)
}

fn expected_loads() -> Vec<String> {
    ["first.mp4", "film-1.mp4", "film-2.mp4", "film-3.mp4", "film-4.mp4"].iter().map(|s| s.to_string()).collect()
}

#[test]
fn f7_four_films_play_through_with_one_load_each_on_every_member() {
    let (loads, _) = four_films(0, false, Faults::default());
    for (i, l) in loads.iter().enumerate() {
        assert_eq!(*l, expected_loads(), "member {i} loaded {l:?}");
    }
}

#[test]
fn f7_a_stale_end_after_every_load_does_not_skip_or_repeat_an_entry() {
    let (loads, _) = four_films(300, false, Faults::default());
    for (i, l) in loads.iter().enumerate() {
        assert_eq!(*l, expected_loads(), "member {i} loaded {l:?}");
    }
}

#[test]
fn f6_a_member_seeking_at_the_end_of_each_film_does_not_move_the_next_one() {
    let (loads, seeks) = four_films(0, true, Faults::default());
    for (i, l) in loads.iter().enumerate() {
        assert_eq!(*l, expected_loads(), "member {i} loaded {l:?}");
    }
    // Member 2 asks for 9 s once per film, while it is looking at that film. A film that was seeked
    // to 9 s twice on one member got a request that was meant for the film before it.
    let mut per: std::collections::BTreeMap<String, usize> = Default::default();
    for (s, t) in &seeks {
        if *t >= 8.9 {
            *per.entry(s.clone()).or_default() += 1;
        }
    }
    // `seeks` joins the three members' logs: a legitimate seek lands once on each of them.
    assert!(per.values().all(|n| *n <= 3), "a film got more end-seeks than members: {per:?}");
}

#[test]
fn f4_an_edit_made_while_the_daemon_refuses_the_arbiters_writes_lands_once() {
    let mut w = room_of(3, 120.0, 0);
    let auth = (0..3).find(|&i| w.n(i).m.is_authority()).unwrap();
    let other = (auth + 1) % 3;
    w.refuse_queue.insert(auth);
    w.command(other, add_cmd(1));
    w.run(1_800); // retries at 250 ms, 500 ms, ... all land while writes are refused
    w.refuse_queue.clear();
    w.run(6_000);
    for i in 0..3 {
        let v = w.n(i).m.queue_view().expect("a queue");
        assert_eq!(v.entries.len(), 1, "member {i} holds {} entries", v.entries.len());
        assert!(v.pending.is_empty(), "member {i} still waits on its edit");
    }
}

/// The arbiter writes the queue (entry 2 is now playing, a new film id) and then its playback write
/// is lost (it crashed between the two). The next one to write finishes the advance.
fn half_done(faults: ArbFaults) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut w = room_of(3, 120.0, 0);
    w.arb_faults = faults;
    let auth = (0..3).find(|&i| w.n(i).m.is_authority()).unwrap();
    let other = (auth + 1) % 3;
    for n in 1..=2 {
        w.command(other, add_cmd(n));
    }
    w.run(2_500);
    let ids: Vec<u32> = w.n(other).m.queue_view().unwrap().entries.iter().map(|e| e.id).collect();
    w.command(other, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    w.run_until(8_000, |w| (0..3).all(|i| w.n(i).p.src == link(1) && w.n(i).p.playing_ready()));
    // The current arbiter's playback writes vanish from here on; it skips to entry 2 on a request.
    w.lose_playback.insert(auth);
    w.command(other, UserCommand::Queue(QueueOp::Next));
    w.run(1_000);
    // It goes away: the next coordinator's arbiter starts with the faults under test.
    for i in 0..3 {
        if i != auth {
            w.stop_arbiter(i);
            w.start_arbiter(i);
        }
    }
    w.kill(auth, true);
    w.run(25_000);
    let rest: Vec<usize> = (0..3).filter(|&i| i != auth).collect();
    let queued = |i: usize| {
        let v = w.n(i).m.queue_view().unwrap();
        v.entries.iter().find(|e| e.id == v.cur).map(|e| e.source.clone()).unwrap_or_default()
    };
    (rest.iter().map(|&i| w.n(i).p.src.clone()).collect(), rest.iter().map(|&i| queued(i)).collect())
}

#[test]
fn a_half_done_advance_is_finished_by_the_next_arbiter() {
    let (shown, queued) = half_done(ArbFaults::default());
    for (s, q) in shown.iter().zip(&queued) {
        assert_eq!(q, &link(2), "the queue does not name entry 2");
        assert_eq!(s, &link(2), "the queue's entry 2 never played");
    }
}

#[test]
fn red_a_half_done_advance_left_unfinished_shows_the_old_film() {
    let (shown, _) = half_done(ArbFaults { no_complete: true, ..Default::default() });
    assert!(shown.iter().all(|s| *s == link(1)), "the oracle must see entry 1 still showing: {shown:?}");
}
