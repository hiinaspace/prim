//! The room's shared queue on the real `room_core` simulator. The coordinator's arbiter is the
//! only writer of `room/queue`; members send edits and follow the record. Oracles have a seeded
//! fault (an `ArbFaults` field, or a harness knob on the arbiter's writes) under which they must
//! fail: the test named `red_*` runs the same scenario with the fault and asserts the oracle notices.
mod common;
use common::*;
use prim_cowatch::arbiter::{ArbEvent, ArbFaults};
use prim_cowatch::queue::*;
use prim_cowatch::wire::*;
use prim_cowatch::*;

fn link(n: u32) -> Vec<u8> {
    format!("https://example.test/film-{n}.mp4").into_bytes()
}

fn add(n: u32) -> UserCommand {
    UserCommand::Queue(QueueOp::Add { kind: SourceKind::Url, source: link(n), next: false, play: false })
}

fn qv(w: &World, i: usize) -> Option<QueueView> {
    w.n(i).m.queue_view()
}

fn ids_urls(w: &World, i: usize) -> Vec<(u32, String)> {
    qv(w, i).map(|q| q.entries.iter().map(|e| (e.id, String::from_utf8_lossy(&e.source).into_owned())).collect()).unwrap_or_default()
}

/// The member whose arbiter writes the room's records now (its node holds the coordinator claim).
fn authority(w: &World, n: usize) -> usize {
    (0..n).find(|&i| w.arbs[i].is_some() && w.arb(i).acting().is_some()).expect("an acting arbiter")
}

/// `n` members with players, all queue-capable and sharing one playing film of `secs` seconds.
fn room(af: ArbFaults, n: usize, secs: f64) -> World {
    let mut w = World::new(21, n, net(0, 10));
    w.shared_queue = true;
    w.arb_faults = af;
    // Host clocks are set before the arbiters start (at the first step) and shared with the players.
    for i in 0..n {
        w.clocks[i] = (0.0, 1_000_000 * (i as i64 + 1) * 3);
    }
    for i in 0..n {
        // Media clocks a little apart: the players do not all reach the end in the same step.
        let (ppm, off) = w.clocks[i];
        w.start(i, secs, ppm, off, (i as f64 - 1.0) * 4_000.0);
        w.run(100);
    }
    w.command(1, url("https://example.test/first.mp4"));
    w.run_until(8_000, |w| w.all_playing(&(0..n).collect::<Vec<_>>()));
    let now = w.sim.now_us;
    let ok = w.run_until(5_000, |w| (0..n).all(|i| w.n(i).m.view(now).queue_capable || w.n(i).m.view(w.sim.now_us).queue_capable));
    assert!(ok.is_some(), "the members never saw a coordinator to send queue edits to");
    w
}

fn settle(w: &mut World) {
    w.run(2_500);
}

fn all_same(w: &World, idxs: &[usize]) -> bool {
    let first = qv(w, idxs[0]);
    idxs.iter().all(|&i| qv(w, i) == first)
}

// --- concurrent adds ---------------------------------------------------------------------

fn concurrent_adds() -> bool {
    let mut w = room(ArbFaults::default(), 3, 120.0);
    // Two members add in the same instant; the coordinator's arbiter orders them.
    w.command(1, add(1));
    w.command(2, add(2));
    settle(&mut w);
    let a = ids_urls(&w, 0);
    let both = a.len() == 2 && a.iter().any(|(_, u)| u.ends_with("film-1.mp4")) && a.iter().any(|(_, u)| u.ends_with("film-2.mp4"));
    both && all_same(&w, &[0, 1, 2])
}

#[test]
fn two_clients_add_at_once_and_both_entries_survive_in_one_order() {
    assert!(concurrent_adds());
}

// --- advance exactly once ------------------------------------------------------------------

/// Three members, a queue of four, the first entry playing a short film. A moment before its end
/// one member removes the second entry; at the end the room must go to the third, once, on every
/// member. (An advance from a copy that had not heard of the removal would play the second; a
/// second advance on the same end would go on to the fourth.)
fn advance_once(af: ArbFaults) -> bool {
    let mut w = room(af, 3, 30.0);
    for n in 1..=4 {
        w.command(1, add(n));
    }
    settle(&mut w);
    let ids: Vec<u32> = ids_urls(&w, 0).iter().map(|e| e.0).collect();
    w.command(2, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    w.run_until(8_000, |w| w.all_playing(&[0, 1, 2]) && w.n(0).p.src.ends_with(b"film-1.mp4"));
    w.run_until(40_000, |w| (0..3).map(|i| w.n(i).p.pos).fold(f64::MAX, f64::min) > 29.9);
    w.command(2, UserCommand::Queue(QueueOp::Remove { id: ids[1] }));
    w.run(8_000);
    settle(&mut w);
    let q = qv(&w, 0).unwrap();
    // Counted, not just where it ended up: a second advance (past the entry) would leave the room on
    // the last entry too, but it would show as a load of something that must never play, or twice.
    let once = (0..3).all(|i| {
        let l = &w.n(i).p.load_log;
        let count = |s: &[u8]| l.iter().filter(|x| x.ends_with(s)).count();
        count(b"film-1.mp4") == 1 && count(b"film-2.mp4") == 0 && count(b"film-3.mp4") == 1 && count(b"film-4.mp4") == 0
    });
    once && q.cur == ids[2] && (0..3).all(|i| w.n(i).p.src.ends_with(b"film-3.mp4")) && all_same(&w, &[0, 1, 2])
}

#[test]
fn the_film_ending_advances_the_queue_once_with_three_clients() {
    assert!(advance_once(ArbFaults::default()));
}

#[test]
fn red_advancing_on_any_end_report_skips_entries() {
    // The arbiter advances only on an end report that names the playing film's id (and only when
    // the room's timeline is at its end). With that off, the reports of the film that just ended
    // advance the queue again past the next one.
    let af = ArbFaults { advance_any_end: true, ..ArbFaults::default() };
    assert!(!advance_once(af), "the oracle did not catch an advance on a stale end report");
}

// --- move / remove racing an advance ---------------------------------------------------------

fn race_advance() -> bool {
    let mut w = room(ArbFaults::default(), 3, 25.0);
    for n in 1..=4 {
        w.command(1, add(n));
    }
    settle(&mut w);
    let ids: Vec<u32> = ids_urls(&w, 0).iter().map(|e| e.0).collect();
    if ids.len() < 4 {
        return false; // the adds did not all land: the oracle fails
    }
    w.command(2, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    w.run_until(8_000, |w| w.n(0).p.src.ends_with(b"film-1.mp4") && w.all_playing(&[0, 1, 2]));
    // Just before the end: one member removes the next entry, another moves the last to the front.
    w.run_until(40_000, |w| w.n(0).p.pos > 23.5);
    w.command(1, UserCommand::Queue(QueueOp::Remove { id: ids[1] }));
    w.command(2, UserCommand::Queue(QueueOp::Move { id: ids[3], after: 0 }));
    w.run(6_000);
    settle(&mut w);
    let q = qv(&w, 0).unwrap();
    let urls = ids_urls(&w, 0);
    // The order of the three events may differ; the outcome must be one consistent queue in which
    // the removed entry is gone, nothing duplicated, the playing entry is the one that plays on all.
    let playing = q.current().map(|e| e.source.clone());
    let consistent = all_same(&w, &[0, 1, 2])
        && urls.iter().all(|(id, _)| *id != ids[1])
        && urls.len() == 3
        && match playing {
            Some(src) => (0..3).all(|i| w.n(i).p.src == src),
            None => true,
        };
    consistent
}

trait Cur {
    fn current(&self) -> Option<&Entry>;
}
impl Cur for QueueView {
    fn current(&self) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == self.cur)
    }
}

#[test]
fn a_move_and_a_remove_racing_an_advance_leave_one_consistent_queue() {
    assert!(race_advance());
}

// --- a late joiner ------------------------------------------------------------------------

/// `refuse`: the daemon refuses the coordinator's queue writes (the queue lives only in the
/// arbiter's memory).
fn late_joiner(refuse: bool) -> bool {
    let mut w = World::new(33, 3, net(0, 10));
    w.shared_queue = true;
    w.clocks = vec![(0.0, 3_000_000), (0.0, 6_000_000), (0.0, 9_000_000)];
    if refuse {
        w.refuse_queue.insert(0); // node 0 founds the room: the coordinator
    }
    for i in 0..2 {
        w.start(i, 120.0, 0.0, 1_000_000 * (i as i64 + 1) * 3, 0.0);
        w.run(100);
    }
    w.command(1, url("https://example.test/first.mp4"));
    w.run_until(8_000, |w| w.all_playing(&[0, 1]));
    w.run(2_000);
    for n in 1..=3 {
        w.command(1, add(n));
    }
    settle(&mut w);
    let ids: Vec<u32> = ids_urls(&w, 0).iter().map(|e| e.0).collect();
    if ids.len() < 3 {
        return false; // the adds never reached the room's record: the oracle fails
    }
    w.command(1, UserCommand::Queue(QueueOp::PlayAt { id: ids[1] }));
    w.run(4_000);
    // The third member joins its player now.
    w.start(2, 120.0, 0.0, 1_000_000 * 9, 0.0);
    w.run_until(12_000, |w| w.all_playing(&[0, 1, 2]));
    settle(&mut w);
    let a = ids_urls(&w, 2);
    let q = qv(&w, 2);
    a.len() == 3
        && q.as_ref().is_some_and(|q| q.cur == ids[1])
        && w.n(2).p.src.ends_with(b"film-2.mp4")
        && all_same(&w, &[0, 1, 2])
}

#[test]
fn a_late_joiner_gets_the_queue_and_the_current_entry() {
    assert!(late_joiner(false));
}

#[test]
fn red_a_queue_that_is_never_written_does_not_reach_a_late_joiner() {
    assert!(!late_joiner(true));
}

// --- authority handover -----------------------------------------------------------------------

fn handover(af: ArbFaults, lose_playback: bool) -> (bool, bool) {
    let mut w = room(af, 3, 40.0);
    for n in 1..=3 {
        w.command(1, add(n));
    }
    settle(&mut w);
    let ids: Vec<u32> = ids_urls(&w, 0).iter().map(|e| e.0).collect();
    w.command(1, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    w.run_until(8_000, |w| w.n(0).p.src.ends_with(b"film-1.mp4") && w.all_playing(&[0, 1, 2]));
    let old = authority(&w, 3);
    // The coordinator's arbiter advances at the film's end, but the playback write of that advance
    // is lost with it (the daemon is gone before it lands).
    if lose_playback {
        w.lose_playback.insert(old);
    }
    w.run_until(60_000, |w| w.n(old).p.pos > 38.0);
    // It goes away the moment it has advanced the queue.
    w.run_until(6_000, |w| qv(w, old).is_some_and(|q| q.cur == ids[1]) || !lose_playback);
    if lose_playback {
        w.kill(old, true);
    } else {
        w.run(500);
        w.kill(old, true);
    }
    let rest: Vec<usize> = (0..3).filter(|&i| i != old).collect();
    w.run_until(60_000, |w| rest.iter().all(|&i| w.n(i).p.src.ends_with(b"film-2.mp4")));
    w.run(6_000);
    // The next coordinator edits the queue it continued (not a fresh one).
    w.command(rest[1], add(4));
    settle(&mut w);
    let kept = rest.iter().all(|&i| ids_urls(&w, i).len() == 4) && all_same(&w, &rest);
    let q = qv(&w, rest[0]).unwrap();
    // On entry two, once: not skipped to three.
    let on_two = q.cur == ids[1] && rest.iter().all(|&i| w.n(i).p.src.ends_with(b"film-2.mp4"));
    for &i in &rest {
        let now = w.sim.now_us;
        eprintln!("  node {i}: view={:?} notices={:?} pos={:.1} state={:?} {}", w.n(i).m.view(now), w.n(i).notices.iter().map(|n| n.1).collect::<Vec<_>>(), w.n(i).p.pos, w.n(i).p.state, w.n(i).m.debug_state());
    }
    eprintln!("handover: kept={kept} cur={} want={} srcs={:?}", q.cur, ids[1], rest.iter().map(|&i| String::from_utf8_lossy(&w.n(i).p.src).into_owned()).collect::<Vec<_>>());
    (kept, on_two)
}

#[test]
fn the_coordinator_leaving_after_an_advance_keeps_the_queue_and_does_not_double_advance() {
    let (kept, on_two) = handover(ArbFaults::default(), false);
    assert!(kept && on_two, "kept={kept} on_two={on_two}");
}

#[test]
fn an_advance_whose_playback_write_was_lost_is_finished_by_the_next_coordinators_arbiter_once() {
    let (kept, on_two) = handover(ArbFaults::default(), true);
    assert!(kept && on_two, "kept={kept} on_two={on_two}");
}

#[test]
fn red_a_new_arbiter_that_starts_from_an_empty_queue_loses_it() {
    let af = ArbFaults { fresh_on_takeover: true, ..ArbFaults::default() };
    let (kept, _) = handover(af, false);
    assert!(!kept, "the oracle did not notice the queue being lost");
}

#[test]
fn red_an_unfinished_advance_is_not_completed() {
    let af = ArbFaults { no_complete: true, ..ArbFaults::default() };
    let (_, on_two) = handover(af, true);
    assert!(!on_two, "the oracle did not notice the half-done advance");
}

#[test]
fn red_advancing_on_the_ended_films_reports_advances_twice() {
    // After the next arbiter finishes the half-done advance, the members' end reports still name
    // the film before: only the film id keeps them from advancing the queue again.
    let af = ArbFaults { advance_any_end: true, ..ArbFaults::default() };
    let (_, on_two) = handover(af, true);
    assert!(!on_two, "the oracle did not notice a second advance");
}

// --- the cap -----------------------------------------------------------------------------------

fn cap(af: ArbFaults) -> (usize, Vec<Notice>) {
    // The most anyone holds: the arbiter is the one that applies, a follower only sees what was written.
    let mut w = room(af, 2, 120.0);
    // The member that is not the coordinator does the adding, so the refusal travels back.
    let auth = authority(&w, 2);
    let who = 1 - auth;
    for n in 0..(MAX_ENTRIES as u32 + 3) {
        w.command(who, add(n));
        w.run(120);
    }
    settle(&mut w);
    let n = (0..2).map(|i| qv(&w, i).map_or(0, |q| q.entries.len())).max().unwrap();
    let n = n.max(w.arb(auth).queue().map_or(0, |q| q.entries.len()));
    let notices = w.n(who).notices.iter().map(|x| x.1).filter(|n| matches!(n, Notice::QueueRefused(_))).collect();
    (n, notices)
}

#[test]
fn the_fifty_first_link_is_refused_with_a_notice_and_the_queue_is_untouched() {
    let (n, notices) = cap(ArbFaults::default());
    assert_eq!(n, MAX_ENTRIES);
    assert!(notices.iter().all(|x| *x == Notice::QueueRefused(Refusal::Full)) && notices.len() == 3, "{notices:?}");
}

#[test]
fn a_record_that_would_not_fit_is_refused_as_too_large() {
    let mut w = room(ArbFaults::default(), 2, 120.0);
    let who = 1 - authority(&w, 2);
    let long = |n: u32| {
        let mut s = format!("https://example.test/{n}/").into_bytes();
        s.resize(MAX_LINK, b'x');
        s
    };
    for n in 0..10 {
        w.command(who, UserCommand::Queue(QueueOp::Add { kind: SourceKind::Url, source: long(n), next: false, play: false }));
        w.run(150);
    }
    settle(&mut w);
    let q = qv(&w, who).unwrap();
    assert!(q.entries.len() < 10 && q.entries.len() >= 5, "{} entries", q.entries.len());
    assert!(w.n(who).notices.iter().any(|n| n.1 == Notice::QueueRefused(Refusal::TooLarge)));
    let enc = QueueRec::decode(&QueueRec { rev: 1, next_id: 99, entries: q.entries.clone(), ..Default::default() }.encode()).unwrap();
    assert!(enc.entries.len() == q.entries.len());
}

#[test]
fn red_without_the_limits_the_queue_overflows() {
    let af = ArbFaults { no_cap: true, ..ArbFaults::default() };
    let (n, _) = cap(af);
    assert!(n > MAX_ENTRIES, "the oracle did not notice the missing cap ({n})");
}

// --- a request id replayed --------------------------------------------------------------------------

fn replay(af: ArbFaults) -> usize {
    let mut w = room(af, 2, 120.0);
    let auth = authority(&w, 2);
    let from = 1 - auth;
    let from_key = w.sim.key(from).0;
    let key = w.arb(auth).acting().unwrap();
    let payload = Control::QueueRequest { req_id: 77, key, op: QueueOp::Add { kind: SourceKind::Url, source: link(1), next: false, play: false } }.encode();
    for _ in 0..3 {
        w.inject_arb(auth, ArbEvent::Message { from: from_key, payload: payload.clone() });
        w.run(100);
    }
    // And a request with an older id, after a newer one.
    let newer = Control::QueueRequest { req_id: 79, key, op: QueueOp::Add { kind: SourceKind::Url, source: link(2), next: false, play: false } }.encode();
    let older = Control::QueueRequest { req_id: 78, key, op: QueueOp::Add { kind: SourceKind::Url, source: link(3), next: false, play: false } }.encode();
    w.inject_arb(auth, ArbEvent::Message { from: from_key, payload: newer });
    w.run(100);
    w.inject_arb(auth, ArbEvent::Message { from: from_key, payload: older });
    w.run(100);
    settle(&mut w);
    ids_urls(&w, auth).len()
}

#[test]
fn a_replayed_request_id_is_applied_once_and_an_older_one_not_at_all() {
    assert_eq!(replay(ArbFaults::default()), 2);
}

#[test]
fn red_without_dedupe_a_replay_adds_again() {
    let af = ArbFaults { no_dedupe: true, ..ArbFaults::default() };
    assert!(replay(af) > 2);
}

// --- the wire ---------------------------------------------------------------------------------------

#[test]
fn records_and_requests_round_trip_and_reject_garbage() {
    let mut q = QueueRec { rev: 9, repeat: Repeat::All, shuffle: true, next_id: 5, cur: 2, cur_film: 7 << 32 | 3, ..Default::default() };
    q.acks.push(([3; 32], 41));
    q.played = vec![1, 2];
    for (id, n) in [(1u32, 1u32), (2, 2), (4, 3)] {
        q.entries.push(Entry { id, kind: SourceKind::Url, source: link(n) });
    }
    let b = q.encode();
    assert_eq!(QueueRec::decode(&b).unwrap(), q);
    for cut in 0..b.len() {
        assert!(QueueRec::decode(&b[..cut]).is_err(), "truncated at {cut}");
    }
    // Version 2 (film ids); the version 1 record (`cur_rev`) and a later one are not read.
    assert_eq!(b[0], 2);
    for v in [1u8, 3] {
        let mut bad = b.clone();
        bad[0] = v;
        assert_eq!(QueueRec::decode(&bad), Err(DecodeError::Version));
    }
    let mut trailing = b.clone();
    trailing.push(0);
    assert_eq!(QueueRec::decode(&trailing), Err(DecodeError::Trailing));
    let mut dup = q.clone();
    dup.entries[1].id = 1;
    assert!(QueueRec::decode(&dup.encode()).is_err());
    let mut gone = q.clone();
    gone.cur = 3;
    assert!(QueueRec::decode(&gone.encode()).is_err());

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
    ] {
        let c = Control::QueueRequest { req_id: 5, key, op };
        let e = c.encode();
        assert_eq!(Control::decode(&e).unwrap(), c);
        assert!(Control::decode(&e[..e.len() - 1]).is_err() || e.len() <= 2 + 4 + 40);
    }
    let r = Control::QueueReply { req_id: 5, status: QueueStatus::Refused(Refusal::Full), rev: 3, id: 0 };
    assert_eq!(Control::decode(&r.encode()).unwrap(), r);
}

/// An older client rejects the queue's control kinds (it ignores the message) and never sees its records.
#[test]
fn an_older_client_ignores_what_it_does_not_know() {
    let key = AuthKey::default();
    let m = Control::QueueRequest { req_id: 1, key, op: QueueOp::Clear }.encode();
    // What an old decoder does with kind 3 and 4: the header's version nibble is 1, the kind is not 1 or 2.
    assert_eq!(m[0], 1 << 4 | 3);
    assert_eq!(Control::QueueReply { req_id: 1, status: QueueStatus::Applied, rev: 1, id: 0 }.encode()[0], 1 << 4 | 4);
}
