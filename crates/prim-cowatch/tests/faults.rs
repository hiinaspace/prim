//! Fault injection for the coordinator-only writer (2026-12-23, S: "coordinator is always the only
//! writer"). The property: no two members watch different films or queues without being told, and
//! no stale record ever wins. Each oracle has a `red_*` twin that runs the same schedule under a
//! seeded fault (`Faults` / `ArbFaults`) and asserts the oracle notices.
mod common;
use common::*;
use prim_cowatch::arbiter::{ArbEvent, ArbFaults};
use prim_cowatch::queue::*;
use prim_cowatch::wire::*;
use prim_cowatch::*;

const SEEDS: std::ops::RangeInclusive<u64> = 1..=3;

fn link(n: u32) -> Vec<u8> {
    format!("https://example.test/film-{n}.mp4").into_bytes()
}

fn film_url(n: u32) -> UserCommand {
    UserCommand::Load { kind: SourceKind::Url, source: link(n) }
}

fn add(n: u32) -> UserCommand {
    UserCommand::Queue(QueueOp::Add { kind: SourceKind::Url, source: link(n), next: false, play: false })
}

fn start_all(w: &mut World, idxs: &[usize], secs: f64) {
    for &i in idxs {
        let k = i as i64;
        w.start(i, secs, (k % 3 - 1) as f64 * 100.0, 1_000_000 * (k + 1) * 7, ((k + 1) % 3 - 1) as f64 * 200.0);
        w.run(100);
    }
}

fn now(w: &World) -> u64 {
    w.sim.now_us
}

/// Views are asked at the node's own clock (the machines run on it), not the sim's.
fn film(w: &World, i: usize) -> Option<u64> {
    w.n(i).m.view(w.clock(i)).film
}

fn sync(w: &World, i: usize) -> SyncView {
    w.n(i).m.view(w.clock(i)).sync
}

/// The node whose daemon `i` believes holds the claim.
fn coordinator(w: &World, i: usize) -> Option<usize> {
    let (_, h) = w.sim.status(i).coordinator?;
    (0..w.nodes.len()).find(|&j| w.sim.key(j) == h)
}

fn srcs(w: &World, idxs: &[usize]) -> Vec<String> {
    idxs.iter().map(|&i| String::from_utf8_lossy(&w.n(i).p.src).into_owned()).collect()
}

fn agree(w: &World, idxs: &[usize]) -> bool {
    let f0 = film(w, idxs[0]);
    f0.is_some() && idxs.iter().all(|&i| film(w, i) == f0 && w.n(i).p.src == w.n(idxs[0]).p.src)
}

fn qcur(w: &World, i: usize) -> Option<(Vec<String>, u32)> {
    w.n(i).m.queue_view().map(|q| (q.entries.iter().map(|e| String::from_utf8_lossy(&e.source).into_owned()).collect(), q.cur))
}

// -------------------------------------------------------------------------------------------------
// Split brain: each side believes it has a coordinator, then heal
// -------------------------------------------------------------------------------------------------

struct Split {
    /// Every follower showed a mismatch at some point during the split.
    seen_mismatch: bool,
    /// Ticks during the split at which some follower said all was well.
    ok_during_split: u32,
    /// The room agreed on one film within the bound after the heal and every sync view cleared.
    converged: bool,
    /// A player loaded a superseded film after the room had converged.
    stale_after: bool,
    /// Every member whose film the heal replaced was told (`Notice::Reconciled`).
    told: bool,
}

fn split_brain(seed: u64, faults: Faults) -> Split {
    let all = [0, 1, 2, 3];
    let mut w = World::new(seed, 4, net(5, 20));
    w.faults = faults;
    start_all(&mut w, &all, 3600.0);
    w.command(1, film_url(1));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some(), "seed {seed}: never started");
    w.run(2_000);
    w.sim.partition(&[&[0, 3], &[1, 2]]);
    // The other side elects its own coordinator; its arbiter re-anchors the film it last knew.
    assert!(w.run_until(40_000, |w| coordinator(w, 1).is_some_and(|c| c == 1 || c == 2)).is_some(), "seed {seed}: no second coordinator");
    w.run(3_000);
    // Each side changes the film on its own.
    w.command(2, film_url(2));
    w.command(3, film_url(3));
    let mut seen = [false; 4];
    let mut ok_during = 0;
    for _ in 0..(20_000 / STEP_MS) {
        w.step();
        for i in all {
            let s = sync(&w, i);
            if s.ok() {
                // A moment after the change is allowed (diverge_after_ms); counted, not failed outright.
                ok_during += 1;
            } else {
                seen[i] = true;
            }
        }
    }
    // The tail of the split must show the mismatch on every member, whatever happened early.
    let ok_at_end = all.iter().filter(|&&i| sync(&w, i).ok()).count() as u32;
    let before: Vec<Option<u64>> = all.iter().map(|&i| film(&w, i)).collect();
    let heal_at = now(&w);
    w.sim.heal();
    let converged = w
        .run_until(60_000, |w| {
            w.all_playing(&all) && agree(w, &all) && all.iter().all(|&i| sync(w, i).ok())
        })
        .is_some();
    let told = all.iter().all(|&i| {
        film(&w, i) == before[i] || w.n(i).notices.iter().any(|(t, n)| *t >= heal_at && *n == Notice::Reconciled)
    });
    let winner = w.n(0).p.src.clone();
    let loads_at: Vec<usize> = all.iter().map(|&i| w.n(i).p.load_log.len()).collect();
    w.run(30_000);
    let stale_after = all.iter().any(|&i| w.n(i).p.load_log[loads_at[i]..].iter().any(|s| *s != winner))
        || !agree(&w, &all);
    println!(
        "seed {seed}: mismatch seen {seen:?}, ok ticks during split {ok_during}, ok at end {ok_at_end}, converged {converged}, srcs {:?}",
        srcs(&w, &all)
    );
    Split { seen_mismatch: seen.iter().all(|&s| s) && ok_at_end == 0, ok_during_split: ok_during, converged, stale_after, told }
}

#[test]
fn split_brain_each_side_shows_the_mismatch_and_the_heal_converges_with_no_old_film_back() {
    for seed in SEEDS {
        let s = split_brain(seed, Faults::default());
        assert!(s.seen_mismatch, "seed {seed}: a member was not told during the split");
        assert!(s.converged, "seed {seed}: the room did not converge (or a sync view did not clear) after the heal");
        assert!(!s.stale_after, "seed {seed}: a superseded film came back after the room converged");
        assert!(s.told, "seed {seed}: a member whose film the heal replaced was not told");
    }
}

#[test]
fn red_a_blind_client_says_nothing_during_the_split() {
    let s = split_brain(1, Faults { sync_blind: true, ..Faults::default() });
    assert!(!s.seen_mismatch, "the oracle did not notice a client that hides the split ({} ok ticks)", s.ok_during_split);
    assert!(!s.told, "the oracle did not notice a heal that replaced a film silently");
}

// -------------------------------------------------------------------------------------------------
// Coordinator loss mid-film, and a graceful handoff: the film, its id, its timeline and the queue survive
// -------------------------------------------------------------------------------------------------

struct Loss {
    same_film: bool,
    reloads: u32,
    max_jump_s: f64,
    queue_kept: bool,
    control_ok: bool,
}

fn coordinator_loss(seed: u64, silent: bool, arb: ArbFaults) -> Loss {
    let all = [0, 1, 2];
    let live = [1, 2];
    let mut w = World::new(seed, 3, net(5, 20));
    w.arb_faults = arb;
    start_all(&mut w, &all, 3600.0);
    for n in 1..=3 {
        w.command(1, add(n));
        w.run(300);
    }
    w.run(1_500);
    let ids: Vec<u32> = w.n(1).m.queue_view().expect("a queue").entries.iter().map(|e| e.id).collect();
    w.command(2, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some(), "seed {seed}: never started");
    w.command(2, UserCommand::SeekTo(600.0));
    w.run(5_000);
    let before_film = film(&w, 1);
    let before_q = qcur(&w, 1);
    let loads: Vec<u32> = live.iter().map(|&i| w.n(i).p.loads).collect();
    assert_eq!(coordinator(&w, 1), Some(0), "seed {seed}: node 0 should be the founder's coordinator");
    w.kill(0, silent);
    let mut last = [w.n(1).p.pos, w.n(2).p.pos];
    let mut max_jump: f64 = 0.0;
    for _ in 0..(30_000 / STEP_MS) {
        w.step();
        for (k, &i) in live.iter().enumerate() {
            let p = w.n(i).p.pos;
            // Playback runs at 1x: a step moves 0.05 s; anything far off is a jump.
            max_jump = max_jump.max((p - last[k] - 0.05).abs());
            last[k] = p;
        }
    }
    let same_film = live.iter().all(|&i| film(&w, i) == before_film) && agree(&w, &live);
    let reloads = live.iter().enumerate().map(|(k, &i)| w.n(i).p.loads - loads[k]).sum();
    let queue_kept = live.iter().all(|&i| qcur(&w, i) == before_q);
    w.command(1, UserCommand::Pause);
    let control_ok = w.run_until(8_000, |w| w.all_paused(&live)).is_some();
    println!("seed {seed} silent {silent}: same film {same_film}, reloads {reloads}, jump {max_jump:.2}, queue kept {queue_kept}, control {control_ok}");
    Loss { same_film, reloads, max_jump_s: max_jump, queue_kept, control_ok }
}

#[test]
fn coordinator_lost_mid_film_keeps_the_film_its_timeline_and_the_queue() {
    for seed in SEEDS {
        let l = coordinator_loss(seed, true, ArbFaults::default());
        assert!(l.same_film && l.reloads == 0, "seed {seed}: the film changed or reloaded ({} reloads)", l.reloads);
        assert!(l.max_jump_s < 1.0, "seed {seed}: the timeline jumped {:.2} s", l.max_jump_s);
        assert!(l.queue_kept, "seed {seed}: the queue changed across the takeover");
        assert!(l.control_ok, "seed {seed}: no control after the takeover");
    }
}

#[test]
fn a_graceful_handoff_keeps_the_film_its_timeline_and_the_queue() {
    for seed in SEEDS {
        let l = coordinator_loss(seed, false, ArbFaults::default());
        assert!(l.same_film && l.reloads == 0, "seed {seed}: the film changed or reloaded ({} reloads)", l.reloads);
        assert!(l.max_jump_s < 1.0, "seed {seed}: the timeline jumped {:.2} s", l.max_jump_s);
        assert!(l.queue_kept, "seed {seed}: the queue changed across the handoff");
        assert!(l.control_ok, "seed {seed}: no control after the handoff");
    }
}

#[test]
fn red_a_new_arbiter_that_starts_fresh_loses_the_film_and_the_queue() {
    let l = coordinator_loss(1, false, ArbFaults { fresh_on_takeover: true, ..ArbFaults::default() });
    assert!(!(l.same_film && l.queue_kept), "the oracle did not notice an arbiter that forgets the room at a takeover");
}

// -------------------------------------------------------------------------------------------------
// Coordinator loss mid queue edit: the edit lands exactly once, whenever the crash falls
// -------------------------------------------------------------------------------------------------

/// Node 1 adds an entry; the coordinator dies `after_ms` later (before, while or after it applied
/// it). With `lose_reply` its answer never arrives, so the edit is applied and replicated but node 1
/// still waits for it and asks the next coordinator. Returns how many copies of the entry the room
/// ends with, or None if it never settled.
fn edit_then_crash(seed: u64, after_ms: u64, lose_reply: bool, arb: ArbFaults) -> Option<usize> {
    let all = [0, 1, 2];
    let live = [1, 2];
    let mut w = World::new(seed, 3, net(0, 20));
    w.arb_faults = arb;
    start_all(&mut w, &all, 3600.0);
    w.command(1, add(1));
    w.run(2_000);
    if lose_reply {
        w.drop_arb_sends.insert(0);
    }
    w.command(1, add(7));
    w.run(after_ms);
    w.kill(0, true);
    w.run_until(40_000, |w| {
        live.iter().all(|&i| w.n(i).m.queue_view().is_some_and(|q| q.pending.is_empty() && q.writer != w.sim.key(0).0))
    })?;
    w.run(2_000);
    let count = |i: usize| qcur(&w, i).map_or(0, |(e, _)| e.iter().filter(|s| s.ends_with("film-7.mp4")).count());
    let c = count(1);
    (count(2) == c).then_some(c)
}

#[test]
fn an_edit_in_flight_when_the_coordinator_dies_lands_exactly_once() {
    for seed in SEEDS {
        for lose_reply in [false, true] {
            for after in [0, 50, 100, 150, 200, 300, 400, 1_000, 2_000] {
                let n = edit_then_crash(seed, after, lose_reply, ArbFaults::default());
                assert_eq!(n, Some(1), "seed {seed}: crash {after} ms after the edit (reply lost {lose_reply})");
            }
        }
    }
}

#[test]
fn red_without_dedupe_a_rerouted_edit_lands_twice() {
    let mut caught = false;
    for after in [0, 50, 100, 150, 200, 300, 400, 1_000, 2_000] {
        if edit_then_crash(1, after, true, ArbFaults { no_dedupe: true, ..ArbFaults::default() }) != Some(1) {
            caught = true;
        }
    }
    assert!(caught, "the oracle never saw the edit applied twice without dedupe");
}

// -------------------------------------------------------------------------------------------------
// End of film: duplicate and late reports advance once
// -------------------------------------------------------------------------------------------------

/// Three members play a queue of three 20 s films; then a member re-reports the first film's end
/// while the second plays. Returns the sources the room played, in order (from node 1's player).
fn end_reports(arb: ArbFaults) -> (Vec<String>, bool) {
    let all = [0, 1, 2];
    let mut w = World::new(5, 3, net(0, 20));
    w.arb_faults = arb;
    start_all(&mut w, &all, 20.0);
    for n in 1..=3 {
        w.command(1, add(n));
        w.run(300);
    }
    w.run(1_500);
    let ids: Vec<u32> = w.n(1).m.queue_view().expect("a queue").entries.iter().map(|e| e.id).collect();
    w.command(2, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && w.n(1).p.src.ends_with(b"film-1.mp4")).is_some());
    let film1 = film(&w, 1).unwrap();
    // Everyone reaches the end of film 1 (three Ended reports for one film).
    w.run_until(30_000, |w| w.n(1).p.src.ends_with(b"film-2.mp4") && w.all_playing(&all));
    w.run(3_000);
    // A late (or replayed) end report for film 1 from node 2.
    let late = Seen { film: film1, playback: Ver::default(), queue: Ver::default(), state: SeenState::Ended, duration_ms: 20_000 };
    w.raw_write(2, WriteScope::Member, NAME_SEEN, late.encode());
    w.run(1_500);
    let still_two = w.n(1).p.src.ends_with(b"film-2.mp4");
    let played: Vec<String> = w.n(1).p.load_log.iter().map(|s| String::from_utf8_lossy(s).into_owned()).collect();
    (played, still_two)
}

#[test]
fn duplicate_and_late_end_reports_advance_the_queue_once() {
    let (played, still_two) = end_reports(ArbFaults::default());
    assert!(still_two, "a late end report for the previous film moved the room on: {played:?}");
    let ones = played.iter().filter(|s| s.ends_with("film-1.mp4")).count();
    let twos = played.iter().filter(|s| s.ends_with("film-2.mp4")).count();
    assert!(ones == 1 && twos == 1 && !played.iter().any(|s| s.ends_with("film-3.mp4")), "{played:?}");
}

#[test]
fn red_an_arbiter_that_believes_any_end_report_skips_a_film() {
    let (played, still_two) = end_reports(ArbFaults { advance_any_end: true, ..ArbFaults::default() });
    let twos = played.iter().filter(|s| s.ends_with("film-2.mp4")).count();
    assert!(!still_two || twos != 1, "the oracle did not notice a stale end report skipping film 2: {played:?}");
}

// -------------------------------------------------------------------------------------------------
// A hostile or confused member: huge revisions and ids, forged replies
// -------------------------------------------------------------------------------------------------

/// Node 2 misbehaves while film 1 (60 s, the first of a two-entry queue) plays: an end report with absurd versions for the playing
/// film at its start, a request id at the ceiling, and a forged reply to node 1. Returns (room still
/// on film 1 at the right place, node 2's real controls still work, node 1 believed the forged reply).
fn hostile(arb: ArbFaults, faults: Faults) -> (bool, bool, bool) {
    let all = [0, 1, 2];
    let mut w = World::new(9, 3, net(0, 20));
    w.arb_faults = arb;
    w.faults = faults;
    start_all(&mut w, &all, 60.0);
    for n in 1..=2 {
        w.command(1, add(n));
        w.run(300);
    }
    w.run(1_500);
    let ids: Vec<u32> = w.n(1).m.queue_view().expect("a queue").entries.iter().map(|e| e.id).collect();
    w.command(1, UserCommand::Queue(QueueOp::PlayAt { id: ids[0] }));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some());
    let f = film(&w, 1).unwrap();
    let huge = Ver { generation: u32::MAX, term: u32::MAX, seq: u64::MAX };
    let lie = Seen { film: f, playback: huge, queue: huge, state: SeenState::Ended, duration_ms: 1 };
    w.raw_write(2, WriteScope::Member, NAME_SEEN, lie.encode());
    // A request at the id ceiling, addressed correctly.
    let key = w.n(2).m.auth().expect("an authority").key;
    let body = Body { source: Some((SourceKind::Url, link(9))), ..Body::default() };
    let bogus = Control::Request { req_id: u32::MAX, key, body }.encode();
    w.raw_send(2, Dest::Coordinator, CH_ARBITER, bogus);
    // Node 1 asks for a pause and node 2 forges the coordinator's answer with an absurd revision.
    w.command(1, UserCommand::Pause);
    let pend = w.n(1).m.view(w.clock(1)).request_pending;
    let req_id = w.n(1).m.pending_request_id().expect("a pending pause");
    let forged = Control::Reply { req_id, status: ReplyStatus::Applied, rev: u32::MAX }.encode();
    w.inject(1, Event::Message { from: w.sim.key(2).0, payload: forged });
    let believed = pend && !w.n(1).m.view(w.clock(1)).request_pending;
    w.run(5_000);
    let on_film = agree(&w, &all) && w.n(0).p.src.ends_with(b"film-1.mp4") && film(&w, 0) == Some(f);
    w.command(2, UserCommand::Play);
    w.command(2, UserCommand::SeekTo(30.0));
    let steer = w.run_until(8_000, |w| all.iter().all(|&i| (w.n(i).p.pos - 30.0).abs() < 1.5 && !w.n(i).p.paused)).is_some();
    (on_film, steer, believed)
}

#[test]
fn a_member_claiming_huge_revisions_moves_nothing() {
    let (on_film, steer, believed) = hostile(ArbFaults::default(), Faults::default());
    assert!(on_film, "a lying end report or a ceiling id changed the room's film");
    assert!(steer, "the misbehaving member's real controls stopped working");
    assert!(!believed, "a reply from a member that is not the coordinator answered a request");
}

#[test]
fn red_believing_any_end_report_or_any_reply_is_caught() {
    let (on_film, _, _) = hostile(ArbFaults { advance_any_end: true, ..ArbFaults::default() }, Faults::default());
    assert!(!on_film, "the oracle did not notice a lying end report advancing the room");
    let (_, _, believed) = hostile(ArbFaults::default(), Faults { reply_from_anyone: true, ..Faults::default() });
    assert!(believed, "the oracle did not notice a forged reply being believed");
}

// -------------------------------------------------------------------------------------------------
// Leaving never rolls the room back
// -------------------------------------------------------------------------------------------------

/// Film 1 then film 2 (asked by node 2); then `leaver` leaves. Returns whether any remaining player
/// went back to film 1, and whether the room still agrees on film 2.
fn leave(seed: u64, leaver: usize, arb: ArbFaults) -> (bool, bool) {
    let all = [0, 1, 2, 3];
    let mut w = World::new(seed, 4, net(5, 20));
    w.arb_faults = arb;
    start_all(&mut w, &all, 3600.0);
    w.command(1, film_url(1));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some());
    w.run(2_000);
    w.command(2, film_url(2));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all) && w.n(0).p.src.ends_with(b"film-2.mp4")).is_some());
    w.run(2_000);
    let rest: Vec<usize> = all.iter().copied().filter(|&i| i != leaver).collect();
    let loads: Vec<usize> = all.iter().map(|&i| w.n(i).p.load_log.len()).collect();
    let f2 = film(&w, rest[0]);
    w.kill(leaver, false);
    w.run(30_000);
    let back = rest.iter().any(|&i| w.n(i).p.load_log[loads[i]..].iter().any(|s| s.ends_with(b"film-1.mp4")));
    let on_two = agree(&w, &rest) && film(&w, rest[0]) == f2 && w.n(rest[0]).p.src.ends_with(b"film-2.mp4") && w.all_playing(&rest);
    (back, on_two)
}

#[test]
fn a_member_or_the_coordinator_leaving_never_rolls_the_film_back() {
    for seed in SEEDS {
        for leaver in [2, 1, 0] {
            let (back, on_two) = leave(seed, leaver, ArbFaults::default());
            assert!(!back && on_two, "seed {seed}: node {leaver} leaving rolled the room back (back {back}, on film 2 {on_two})");
        }
    }
}

#[test]
fn red_a_takeover_from_an_older_record_is_caught() {
    let (back, on_two) = leave(1, 0, ArbFaults { fresh_on_takeover: true, ..ArbFaults::default() });
    assert!(back || !on_two, "the oracle did not notice the room losing film 2 at the takeover");
}

// -------------------------------------------------------------------------------------------------
// The coordinator crashes and restarts before it resynced
// -------------------------------------------------------------------------------------------------

/// The coordinator is cut off alone, crashes, restarts (incarnation + 1) and is used while still
/// alone; then the partition heals. The room must end on one film, every view clear.
#[test]
fn a_coordinator_restarted_before_it_resynced_converges_with_the_room() {
    for seed in SEEDS {
        let all = [0, 1, 2];
        let mut w = World::new(seed, 3, net(5, 20));
        start_all(&mut w, &all, 3600.0);
        w.command(1, film_url(1));
        assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some());
        w.run(2_000);
        w.sim.partition(&[&[0], &[1, 2]]);
        w.run(1_000);
        w.kill(0, true);
        w.run(2_000);
        w.restart(0);
        w.start(0, 3600.0, 0.0, 7_000_000, 0.0);
        w.run(5_000);
        w.command(0, film_url(4));
        w.command(1, film_url(5));
        w.run(20_000);
        w.sim.heal();
        let ok = w.run_until(60_000, |w| w.all_playing(&all) && agree(w, &all) && all.iter().all(|&i| sync(w, i).ok()));
        println!("seed {seed}: srcs {:?}", srcs(&w, &all));
        assert!(ok.is_some(), "seed {seed}: no convergence after the restarted coordinator healed: {:?}", srcs(&w, &all));
    }
}

// -------------------------------------------------------------------------------------------------
// No arbiter: the room says so, and starting one fixes it
// -------------------------------------------------------------------------------------------------

#[test]
fn a_coordinator_without_an_arbiter_is_shown_and_an_arbiter_starting_takes_the_held_request() {
    let all = [0, 1, 2];
    let mut w = World::new(3, 3, net(0, 20));
    w.no_arbiter.insert(0);
    start_all(&mut w, &all, 3600.0);
    w.command(1, film_url(1));
    let shown = w.run_until(5_000, |w| sync(w, 1).room == "no_film_service");
    assert!(shown.is_some(), "the member was not told no one runs the room's film: {:?}", sync(&w, 1));
    w.start_arbiter(0);
    let ok = w.run_until(20_000, |w| w.all_playing(&all) && agree(w, &all) && all.iter().all(|&i| sync(w, i).ok()));
    assert!(ok.is_some(), "the held load did not land once the arbiter started: {:?} {:?}", srcs(&w, &all), sync(&w, 1));
}

// -------------------------------------------------------------------------------------------------
// The claim/state race at a heal: the winning side's film arrives before its claim
// -------------------------------------------------------------------------------------------------

/// Three sides: the old coordinator alone, and two sides that each elect a coordinator and load
/// their own film. On a member of the side that will lose, the winning side's playback record is
/// delivered first and its claim only afterwards (the order room-core used to reject the record
/// in, so that member kept its own side's film while believing the winner's claim). Then the
/// network heals. Every member must end on the winner's film with a clear view. Room-core's own
/// oracle is `e_a_winning_record_that_arrives_before_its_claim_is_kept`.
#[test]
fn the_winning_film_arriving_before_its_claim_is_kept_on_the_losing_side() {
    use room_core::record::{Body as RBody, Kind, Record};
    for seed in SEEDS {
        let all = [0, 1, 2, 3, 4];
        let mut w = World::new(seed, 5, net(0, 20));
        start_all(&mut w, &all, 3600.0);
        w.command(1, film_url(1));
        assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some(), "seed {seed}: never started");
        w.run(2_000);
        let c = coordinator(&w, 1).unwrap();
        let rest: Vec<usize> = all.iter().copied().filter(|&i| i != c).collect();
        let (b, d) = (rest[..2].to_vec(), rest[2..].to_vec());
        w.sim.partition(&[&[c], &b, &d]);
        assert!(
            w.run_until(60_000, |w| coordinator(w, b[0]).is_some_and(|x| b.contains(&x)) && coordinator(w, d[0]).is_some_and(|x| d.contains(&x)))
                .is_some(),
            "seed {seed}: the sides did not elect"
        );
        w.run(5_000);
        w.command(b[0], film_url(2));
        w.command(d[0], film_url(3));
        w.run(8_000);
        let (cb, cd) = (coordinator(&w, b[0]).unwrap(), coordinator(&w, d[0]).unwrap());
        let claim_of = |w: &World, x: usize| -> Record {
            w.sim
                .room(x)
                .grants()
                .unwrap()
                .records()
                .filter(|r| r.kind == Kind::Claim && r.issuer == w.sim.key(x))
                .max_by_key(|r| match r.body {
                    RBody::Claim { term, .. } => term,
                    _ => 0,
                })
                .unwrap()
                .clone()
        };
        let rank = |r: &Record| match r.body {
            RBody::Claim { rank, .. } => (rank, r.issuer),
            _ => unreachable!(),
        };
        let (wb, wdc) = (claim_of(&w, cb), claim_of(&w, cd));
        let (win, win_claim, lose_side, lose_coord) = if rank(&wb) < rank(&wdc) { (cb, wb, d.clone(), cd) } else { (cd, wdc, b.clone(), cb) };
        let want: &[u8] = if win == cb { b"film-2.mp4" } else { b"film-3.mp4" };
        let x = *lose_side.iter().find(|&&i| i != lose_coord).unwrap();
        let rec = w.sim.room(win).room_record_bytes("playback").expect("the winner's playback record");
        assert!(w.sim.replay_state(x, lose_coord, rec), "seed {seed}: no link on the losing side");
        w.run(500);
        assert!(w.sim.replay_records(x, lose_coord, &[win_claim]), "seed {seed}");
        w.run(3_000);
        let x_on_winner = w.n(x).p.src.ends_with(want);
        w.sim.heal();
        let ok = w.run_until(60_000, |w| w.all_playing(&all) && agree(w, &all) && all.iter().all(|&i| sync(w, i).ok()));
        println!("seed {seed}: winner {win} x {x} on winner before heal {x_on_winner}, srcs {:?}", srcs(&w, &all));
        assert!(x_on_winner, "seed {seed}: the member that got the winning film before its claim did not play it");
        assert!(ok.is_some() && w.n(0).p.src.ends_with(want), "seed {seed}: the room did not end on the winner's film: {:?}", srcs(&w, &all));
    }
}

/// The coordinator's arbiter dies while a film plays and nobody asks for anything: the players go
/// on with the record, and within a few seconds every member says nobody runs the room's film.
#[test]
fn a_dead_arbiter_is_shown_without_anyone_asking() {
    assert!(dead_arbiter(Faults::default()), "members still say all is well with the arbiter dead");
}

#[test]
fn red_a_blind_client_hides_the_dead_arbiter() {
    assert!(!dead_arbiter(Faults { sync_blind: true, ..Faults::default() }), "the oracle did not notice a client that hides a dead arbiter");
}

fn dead_arbiter(faults: Faults) -> bool {
    let all = [0, 1, 2];
    let mut w = World::new(4, 3, net(5, 20));
    w.faults = faults;
    start_all(&mut w, &all, 3600.0);
    w.command(1, film_url(1));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all) && all.iter().all(|&i| sync(w, i).ok())).is_some());
    let c = coordinator(&w, 1).unwrap();
    w.stop_arbiter(c);
    let others: Vec<usize> = all.iter().copied().filter(|&i| i != c).collect();
    let shown = w.run_until(10_000, |w| others.iter().all(|&i| sync(w, i).room == "no_film_service"));
    if shown.is_none() {
        return false;
    }
    assert!(w.all_playing(&all) && agree(&w, &all), "the players stopped following the record");
    w.start_arbiter(c);
    assert!(w.run_until(15_000, |w| all.iter().all(|&i| sync(w, i).ok())).is_some(), "the view did not clear when the arbiter came back");
    true
}

// -------------------------------------------------------------------------------------------------
// A coordinator whose daemon restarts does not act on its empty view before it resynced
// -------------------------------------------------------------------------------------------------

/// The coordinator's daemon crashes and comes straight back (it keeps the claim); its own player
/// adds an entry at once. The room's three entries must survive: the edit lands on the room's
/// queue, not on an empty one. Returns the entries the room ends with.
fn restart_then_edit(arb: ArbFaults) -> Vec<String> {
    let all = [0, 1, 2];
    let mut w = World::new(8, 3, net(0, 20));
    w.arb_faults = arb;
    start_all(&mut w, &all, 3600.0);
    for n in 1..=3 {
        w.command(1, add(n));
        w.run(300);
    }
    w.run(2_000);
    let c = coordinator(&w, 1).unwrap();
    w.kill(c, true);
    w.run(200);
    w.restart(c);
    let (ppm, off) = w.clocks[c];
    w.start(c, 3600.0, ppm, off, 0.0);
    w.command(c, add(9));
    w.run(20_000);
    qcur(&w, 1).map(|(e, _)| e).unwrap_or_default()
}

#[test]
fn a_restarted_coordinator_does_not_edit_an_empty_view_of_the_queue() {
    let e = restart_then_edit(ArbFaults::default());
    for n in [1, 2, 3, 9] {
        assert!(e.iter().filter(|s| s.ends_with(&format!("film-{n}.mp4"))).count() == 1, "entry {n}: {e:?}");
    }
}

#[test]
fn red_an_arbiter_that_acts_before_its_daemon_resynced_wipes_the_queue() {
    let e = restart_then_edit(ArbFaults { ignore_daemon_sync: true, ..ArbFaults::default() });
    assert!(e.len() != 4, "the oracle did not notice the queue edited from an empty view: {e:?}");
}

// -------------------------------------------------------------------------------------------------
// A playback request retried across a takeover is applied once (the record's acks)
// -------------------------------------------------------------------------------------------------

/// Node 1 seeks to 100 s; the coordinator applies it but the answer is lost, so node 1 keeps
/// asking. The coordinator leaves; node 2 seeks to 500 s under the new one; only then does node
/// 1's retry get through. It must be answered "applied", not applied again (which would take the
/// room back to 100 s). Returns the room's position a few seconds later.
fn retried_seek(arb: ArbFaults) -> f64 {
    let all = [0, 1, 2];
    let mut w = World::new(6, 3, net(0, 20));
    w.arb_faults = arb;
    start_all(&mut w, &all, 3600.0);
    w.command(1, film_url(1));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some());
    let c = coordinator(&w, 1).unwrap();
    assert_eq!(c, 0, "the founder coordinates");
    w.drop_arb_sends.insert(0);
    w.command(1, UserCommand::SeekTo(100.0));
    w.run(2_000);
    assert!(w.n(1).m.view(w.clock(1)).request_pending, "the seek's answer was not lost");
    w.drop_sends.insert(1);
    w.kill(0, false);
    let live = [1, 2];
    assert!(w.run_until(10_000, |w| coordinator(w, 1).is_some_and(|x| x != 0)).is_some());
    w.run(2_000);
    w.command(2, UserCommand::SeekTo(500.0));
    assert!(w.run_until(5_000, |w| live.iter().all(|&i| (w.n(i).p.pos - 500.0).abs() < 2.0)).is_some(), "node 2's seek did not land");
    w.drop_sends.clear();
    w.run(6_000);
    assert!(!w.n(1).m.view(w.clock(1)).request_pending, "node 1's retry was never answered");
    w.n(1).p.pos
}

#[test]
fn a_seek_retried_across_a_takeover_is_applied_once() {
    let pos = retried_seek(ArbFaults::default());
    assert!(pos > 500.0 && pos < 520.0, "the room went to {pos:.1} s: the old seek was applied again");
}

#[test]
fn red_without_the_records_acks_the_retried_seek_lands_twice() {
    let pos = retried_seek(ArbFaults { no_playback_acks: true, ..ArbFaults::default() });
    assert!(pos < 200.0, "the oracle did not notice the retried seek taking the room back (at {pos:.1} s)");
}

// -------------------------------------------------------------------------------------------------
// Heal policy (d), S 2026-12-23: at a heal the room converges on the film most members were watching
// -------------------------------------------------------------------------------------------------

/// How long after the network heals every member must be playing the one film the room settled on.
const HEAL_BOUND_MS: u64 = 15_000;

struct Heal {
    /// The node whose claim won the heal.
    winner: Option<usize>,
    /// Sim ms from the heal until every member played `want`, if within the bound.
    settled_ms: Option<u64>,
    /// After settling, a player loaded something other than `want`, or the room stopped agreeing.
    stray_after: bool,
    srcs: Vec<String>,
    /// Loads of something other than `want` between the heal and settling, summed over members
    /// (the brief flicker of a side that first followed the winning claim's film).
    detours: usize,
}

/// `sides[0]` holds node 0 (the founder's coordinator); `sides[1]` elects its own coordinator.
/// `cmd[s]` asks a film change on side `s` during the split (node, film n). The room must end on
/// film `want` within [`HEAL_BOUND_MS`] and stay there.
fn heal(seed: u64, sides: [&[usize]; 2], cmd: [(usize, u32); 2], want: u32, arb: ArbFaults, faults: Faults) -> Heal {
    let n = sides[0].len() + sides[1].len();
    let all: Vec<usize> = (0..n).collect();
    let mut w = World::new(seed, n, net(5, 20));
    w.arb_faults = arb;
    w.faults = faults;
    start_all(&mut w, &all, 3600.0);
    w.command(1, film_url(1));
    assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some(), "seed {seed}: never started");
    w.run(2_000);
    assert_eq!(coordinator(&w, 1), Some(0), "seed {seed}: node 0 should be the founder's coordinator");
    w.sim.partition(&[sides[0], sides[1]]);
    let b = sides[1];
    assert!(w.run_until(40_000, |w| coordinator(w, b[0]).is_some_and(|c| b.contains(&c))).is_some(), "seed {seed}: no second coordinator");
    w.run(3_000);
    for (node, f) in cmd {
        w.command(node, film_url(f));
    }
    w.run(15_000);
    let want_src = link(want);
    w.sim.heal();
    let loads: Vec<usize> = all.iter().map(|&i| w.n(i).p.load_log.len()).collect();
    let settled_ms = w.run_until(HEAL_BOUND_MS, |w| {
        w.all_playing(&all) && agree(w, &all) && all.iter().all(|&i| w.n(i).p.src == want_src)
    });
    let winner = coordinator(&w, 0).filter(|&c| all.iter().all(|&i| coordinator(&w, i) == Some(c)));
    let detours = all.iter().map(|&i| w.n(i).p.load_log[loads[i]..].iter().filter(|s| **s != want_src).count()).sum();
    let at: Vec<usize> = all.iter().map(|&i| w.n(i).p.load_log.len()).collect();
    let mut stray_after = false;
    if settled_ms.is_some() {
        for _ in 0..(30_000 / STEP_MS) {
            w.step();
            if all.iter().any(|&i| w.n(i).p.src != want_src) {
                stray_after = true;
            }
        }
        stray_after |= all.iter().any(|&i| w.n(i).p.load_log[at[i]..].iter().any(|s| *s != want_src)) || !agree(&w, &all);
    }
    let srcs = srcs(&w, &all);
    println!("seed {seed}: winner {winner:?}, settled {settled_ms:?} ms, detour loads {detours}, stray after {stray_after}, srcs {srcs:?}");
    Heal { winner, settled_ms, stray_after, srcs, detours }
}

/// Three members with the founder's coordinator, one cut off alone. The lone member claims the
/// next term, so its claim wins the heal; the room must still end on the film the three watched.
#[test]
fn a_lone_member_that_wins_the_heal_takes_the_majoritys_film() {
    for seed in SEEDS {
        let h = heal(seed, [&[0, 1, 2], &[3]], [(1, 2), (3, 3)], 2, ArbFaults::default(), Faults::default());
        assert_eq!(h.winner, Some(3), "seed {seed}: the premise (the lone member's claim wins the heal) does not hold");
        assert!(h.settled_ms.is_some(), "seed {seed}: the room was not on the majority's film within {HEAL_BOUND_MS} ms: {:?}", h.srcs);
        assert!(!h.stray_after, "seed {seed}: a member played another film after the room settled: {:?}", h.srcs);
        assert_eq!(h.detours, 0, "seed {seed}: the majority loaded the lone member's film before the vote took it back");
    }
}

/// Two against two: no majority. The claim that won keeps its film (one side switches, as before
/// policy (d); the tie-break is deterministic).
#[test]
fn a_two_two_heal_keeps_the_winning_claims_film() {
    for seed in SEEDS {
        let h = heal(seed, [&[0, 3], &[1, 2]], [(3, 3), (2, 2)], 2, ArbFaults::default(), Faults::default());
        assert!(h.winner.is_some_and(|c| c == 1 || c == 2), "seed {seed}: the premise (the side that elected wins) does not hold");
        assert!(h.settled_ms.is_some(), "seed {seed}: the room was not on one film within {HEAL_BOUND_MS} ms: {:?}", h.srcs);
        assert!(!h.stray_after, "seed {seed}: a member played another film after the room settled: {:?}", h.srcs);
        assert_eq!(h.detours, 0, "seed {seed}: a tie made someone load a film it then left");
    }
}

/// The majority's coordinator is the one cut off alone: its claim loses, and the three that elected
/// a new coordinator keep their film (the lone member switches).
#[test]
fn a_lone_coordinator_that_loses_the_heal_takes_the_majoritys_film() {
    for seed in SEEDS {
        let h = heal(seed, [&[0], &[1, 2, 3]], [(0, 3), (2, 2)], 2, ArbFaults::default(), Faults::default());
        assert!(h.winner.is_some_and(|c| c != 0), "seed {seed}: the premise (the elected side wins) does not hold");
        assert!(h.settled_ms.is_some() && !h.stray_after, "seed {seed}: {:?}", h.srcs);
    }
}

#[test]
fn red_without_the_heal_vote_the_lone_members_film_wins() {
    let h = heal(1, [&[0, 1, 2], &[3]], [(1, 2), (3, 3)], 2, ArbFaults { no_heal_vote: true, ..ArbFaults::default() }, Faults::default());
    assert!(h.settled_ms.is_none(), "the oracle did not notice the lone member's film overriding the majority's: {:?}", h.srcs);
}

#[test]
fn red_without_the_hold_the_majority_loads_the_losing_film_first() {
    let h = heal(1, [&[0, 1, 2], &[3]], [(1, 2), (3, 3)], 2, ArbFaults::default(), Faults { no_heal_hold: true, ..Faults::default() });
    assert!(h.settled_ms.is_some(), "the vote should still settle the room: {:?}", h.srcs);
    assert!(h.detours > 0, "the oracle did not notice the majority loading the lone member's film");
}

/// A report from a former holder that names members who stayed with the new coordinator (a node
/// that slept through a takeover and woke with an old view, or a forged report) moves nothing:
/// only members the new coordinator saw away count for another side.
#[test]
fn a_branch_report_naming_members_who_stayed_moves_nothing() {
    for seed in SEEDS {
        let all = [0, 1, 2, 3];
        let live = [1, 2, 3];
        let mut w = World::new(seed, 4, net(5, 20));
        start_all(&mut w, &all, 3600.0);
        w.command(1, film_url(1));
        assert!(w.run_until(10_000, |w| w.all_playing(&all) && agree(w, &all)).is_some(), "seed {seed}: never started");
        w.run(2_000);
        w.kill(0, true);
        assert!(w.run_until(40_000, |w| coordinator(w, 1).is_some_and(|c| c != 0)).is_some(), "seed {seed}: no takeover");
        w.run(5_000);
        let c = coordinator(&w, 1).unwrap();
        let (epoch, _) = w.sim.status(c).coordinator.unwrap();
        let f = film(&w, 1);
        let everyone: Vec<Key> = all.iter().map(|&i| w.sim.key(i).0).collect();
        let stale = Intent { film: 0x77, source: link(9), ..w.arb(c).playback().expect("the room's film").clone() };
        for from in [0, 2] {
            let key = AuthKey { generation: epoch.generation, term: epoch.term - 1, holder: w.sim.key(from).0 };
            let payload = Control::Branch { key, film: stale.encode(), members: everyone.clone() }.encode();
            w.inject_arb(c, ArbEvent::Message { from: w.sim.key(from).0, payload });
            w.run(5_000);
        }
        let back = live.iter().any(|&i| w.n(i).p.load_log.iter().any(|s| *s == link(9)));
        assert!(!back && film(&w, 1) == f && agree(&w, &live), "seed {seed}: a stale branch report moved the room: {:?}", srcs(&w, &live));
    }
}
