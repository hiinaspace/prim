//! The shared queue is on by default (2026-12-23). With it switched off (`Config::shared_queue` /
//! `ArbConfig::shared_queue`, `PRIM_SHARED_QUEUE=0`) a follower sends no queue edits and takes in no
//! queue records or replies, and an arbiter answers a queue edit with `BadRequest` (so the sender
//! says the queue is unavailable instead of waiting) and writes no queue.
mod common;
use common::*;
use prim_cowatch::arbiter::*;
use prim_cowatch::queue::*;
use prim_cowatch::wire::*;
use prim_cowatch::*;
use std::collections::BTreeSet;

const S: u64 = 1_000_000;

fn link(n: u32) -> Vec<u8> {
    format!("https://example.test/film-{n}.mp4").into_bytes()
}

fn add(n: u32) -> UserCommand {
    UserCommand::Queue(QueueOp::Add { kind: SourceKind::Url, source: link(n), next: false, play: false })
}

/// A scripted session of two clients: load, pause, resume, seek, a queue edit from each, a second
/// film. Returns the set of records written and control kinds sent (followers and arbiters), and
/// the world.
fn session(shared: bool) -> (BTreeSet<String>, World) {
    let mut w = World::new(40, 2, net(0, 10));
    w.shared_queue = shared;
    for i in 0..2 {
        w.start(i, 20.0, 0.0, 1_000_000 * (i as i64 + 1) * 3, 0.0);
        w.run(100);
    }
    w.command(1, url("https://example.test/one.mp4"));
    w.run_until(8_000, |w| w.all_playing(&[0, 1]));
    w.command(1, UserCommand::Pause);
    w.run(1_500);
    w.command(0, UserCommand::Play);
    w.run(1_500);
    w.command(1, UserCommand::SeekTo(8.0));
    w.run(2_000);
    w.command(1, add(1));
    w.command(0, add(2));
    w.run(2_000);
    w.command(0, url("https://example.test/two.mp4"));
    w.run(30_000);
    (w.action_log.iter().cloned().collect(), w)
}

fn queue_traffic(log: &BTreeSet<String>) -> Vec<String> {
    log.iter().filter(|e| e.contains("queue") || e.ends_with(":3") || e.ends_with(":4")).cloned().collect()
}

#[test]
fn with_the_queue_off_nothing_of_the_queue_is_written_or_sent() {
    let (log, w) = session(false);
    assert_eq!(queue_traffic(&log), Vec::<String>::new(), "{log:?}");
    // Playback itself went through the arbiter as usual.
    assert!(log.contains("write:member:cowseen") && log.contains("awrite:playback"), "{log:?}");
    for i in 0..2 {
        assert!(w.n(i).m.queue_view().is_none(), "member {i} holds a queue");
        assert!(!w.n(i).m.view(w.sim.now_us).queue_capable);
        assert!(w.n(i).notices.iter().any(|(_, n)| *n == Notice::QueueUnavailable), "member {i} was not told");
        assert_eq!(String::from_utf8_lossy(&w.n(i).p.src), "https://example.test/two.mp4");
    }
}

/// The same script with the queue on does send and write queue traffic, so the oracle above can see it.
#[test]
fn with_the_queue_on_the_same_session_edits_the_room_queue() {
    let (log, w) = session(true);
    let q = queue_traffic(&log);
    assert!(q.contains(&"send:3".to_string()) && q.contains(&"awrite:queue".to_string()) && q.contains(&"asend:4".to_string()), "{q:?}");
    for i in 0..2 {
        assert_eq!(w.n(i).m.queue_view().map(|v| v.entries.len()), Some(2), "member {i}");
    }
}

fn off_follower() -> Cowatch {
    let mut cfg = Config::new([0xb; 32], 1);
    cfg.shared_queue = false;
    let mut m = Cowatch::new(cfg, 0).0;
    m.handle(0, Event::Synced);
    m.handle(0, Event::Coordinator(Some(CoordView { generation: 1, term: 0, holder: [0xa; 32], state: CoordState::Live })));
    m
}

#[test]
fn with_the_queue_off_a_follower_ignores_queue_records_and_replies_and_sends_no_edit() {
    let mut m = off_follower();
    let mut q = QueueRec { rev: 3, next_id: 2, ..Default::default() };
    q.entries.push(Entry { id: 1, kind: SourceKind::Url, source: b"https://x.test/1".to_vec() });
    m.handle(0, Event::Queue { writer: [0xa; 32], version: Ver { generation: 1, term: 0, seq: 1 }, value: q.encode() });
    assert!(m.queue_view().is_none(), "a queue record was taken in");
    assert!(m.queue_version().is_none());
    assert!(!m.queue_capable(), "the queue is on offer with the switch off");
    // A queue reply from the coordinator: nothing.
    let acts = m.handle(S, Event::Message { from: [0xa; 32], payload: Control::QueueReply { req_id: 1, status: QueueStatus::Applied, rev: 1, id: 0 }.encode() });
    assert!(!acts.iter().any(|a| matches!(a, Action::Send { .. } | Action::Notice(_))), "{acts:?}");
    // The person's own queue edit: told the queue is unavailable, nothing sent, ever.
    let mut acts = m.handle(2 * S, Event::Command(add(1)));
    assert!(acts.contains(&Action::Notice(Notice::QueueUnavailable)));
    for t in 1..10 {
        acts.extend(m.handle(2 * S + t * 300_000, Event::Tick));
    }
    assert!(!acts.iter().any(|a| matches!(a, Action::Send { .. })), "{acts:?}");
    assert!(m.queue_view().is_none());
}

fn arbiter(shared: bool) -> Arbiter {
    let mut cfg = ArbConfig::new([0xa; 32], 1);
    cfg.shared_queue = shared;
    let mut a = Arbiter::new(cfg);
    a.handle(0, ArbEvent::Coordinator(Some(CoordView { generation: 1, term: 0, holder: [0xa; 32], state: CoordState::Live })));
    a.handle(0, ArbEvent::Synced);
    a
}

fn queue_replies(acts: &[Action]) -> Vec<(u32, QueueStatus)> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Send { payload, .. } => match Control::decode(payload).ok()? {
                Control::QueueReply { req_id, status, .. } => Some((req_id, status)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn queue_request(a: &mut Arbiter, req_id: u32) -> Vec<Action> {
    let key = a.acting().unwrap();
    let op = QueueOp::Add { kind: SourceKind::Url, source: link(1), next: false, play: true };
    a.handle(S, ArbEvent::Message { from: [0xb; 32], payload: Control::QueueRequest { req_id, key, op }.encode() })
}

#[test]
fn with_the_queue_off_an_arbiter_answers_a_queue_edit_bad_request_and_writes_nothing() {
    let mut a = arbiter(false);
    let acts = queue_request(&mut a, 5);
    assert_eq!(queue_replies(&acts), vec![(5, QueueStatus::BadRequest)]);
    assert!(!acts.iter().any(|x| matches!(x, Action::Write { .. })), "{acts:?}");
    assert!(a.queue().is_none());
    // With the switch on, the same edit is applied (and started: `play`).
    let mut on = arbiter(true);
    let acts = queue_request(&mut on, 5);
    let names: Vec<&str> = acts.iter().filter_map(|x| if let Action::Write { name, .. } = x { Some(*name) } else { None }).collect();
    assert_eq!(names, vec![NAME_QUEUE, NAME_PLAYBACK]);
}

/// The coordinator's arbiter runs with the queue switched off; the other member has it on. Its queue
/// edit is answered at once and the person told; playback control keeps working.
#[test]
fn a_coordinator_with_the_queue_off_turns_edits_away_and_playback_still_works() {
    let mut w = World::new(34, 2, net(0, 10));
    w.shared_queue = false;
    w.start_arbiter(0);
    w.shared_queue = true;
    for i in 0..2 {
        w.start(i, 120.0, 0.0, 1_000_000 * (i as i64 + 1) * 3, 0.0);
        w.run(100);
    }
    assert!(w.n(0).m.is_authority(), "node 0 founded the room and holds the claim");
    w.command(1, url("https://example.test/first.mp4"));
    w.run_until(8_000, |w| w.all_playing(&[0, 1]));
    w.run(3_000);
    let before = w.n(1).notices.len();
    w.command(1, add(1));
    let told = w.run_until(2_000, |w| w.n(1).notices[before..].iter().any(|(_, n)| *n == Notice::QueueUnavailable));
    assert!(told.is_some(), "the person was not told: {:?}", &w.n(1).notices[before..]);
    assert!(w.n(1).m.queue_view().is_none_or(|v| v.pending.is_empty()), "the edit is still waiting");
    assert!(!w.action_log.iter().any(|e| e == "awrite:queue"));
    w.command(1, UserCommand::SeekTo(30.0));
    w.run(3_000);
    assert!(w.n(1).p.pos > 29.0, "playback control broke with a coordinator whose queue is off");
}
