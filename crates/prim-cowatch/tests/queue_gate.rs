//! The shared queue is an opt-in (`Config::shared_queue`, off by default). With it off a client speaks exactly the
//! playback protocol of main before the queue: the same records written and the same request kinds sent, and it
//! ignores everything of the queue it is sent.
mod common;
use common::*;
use prim_cowatch::queue::*;
use prim_cowatch::wire::*;
use prim_cowatch::*;
use std::collections::BTreeSet;

/// A scripted session of two clients: load, pause, resume, seek, a second film, and its end. Returns the set of
/// records written and control kinds sent (by every machine).
fn session(shared: bool, faults: Faults) -> BTreeSet<String> {
    let mut w = World::new(40, 2, net(0, 10));
    w.shared_queue = shared;
    w.faults = faults;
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
    w.command(0, url("https://example.test/two.mp4"));
    w.run(30_000);
    // Stop both cleanly, as a client leaving does.
    for i in 0..2 {
        let a = w.nm(i).m.stop();
        for x in a {
            if let Action::Write { scope, name, .. } = x {
                w.action_log.push(format!("write:{}:{}", if scope == WriteScope::Room { "room" } else { "member" }, name));
            }
        }
    }
    w.action_log.iter().cloned().collect()
}

/// What main (8d1cbf1, before the queue) writes and sends in the same script: measured on main's own machine with
/// the same harness logging (see the report).
const MAIN: &[&str] = &["send:1", "send:2", "write:member:cowatch", "write:room:playback"];

fn main_set() -> BTreeSet<String> {
    MAIN.iter().map(|s| s.to_string()).collect()
}

#[test]
fn with_the_queue_off_the_session_writes_and_sends_what_main_does() {
    assert_eq!(session(false, Faults::default()), main_set());
}

#[test]
fn red_a_client_that_publishes_the_capability_with_the_queue_off_is_caught() {
    let f = Faults { queue_publish_cap_off: true, ..Faults::default() };
    assert_ne!(session(false, f), main_set(), "the oracle did not see cowqueue published with the switch off");
}

#[test]
fn with_the_queue_on_the_session_adds_only_the_capability_and_the_tagged_kind() {
    let on = session(true, Faults::default());
    let extra: Vec<_> = on.difference(&main_set()).cloned().collect();
    // The capability, and the tagged seek and pause (kind 5) that go with it.
    assert!(extra.iter().all(|e| e.contains("cowqueue") || e == "send:5"), "{extra:?}");
    assert!(on.contains("write:member:cowqueue"));
}

fn off_machine() -> Cowatch {
    let mut cfg = Config::new([0xa; 32], 1);
    cfg.faults = Faults::default();
    let mut m = Cowatch::new(cfg, 0).0;
    m.handle(0, Event::Synced);
    m
}

#[test]
fn with_the_queue_off_queue_records_capabilities_and_messages_are_ignored() {
    let mut m = off_machine();
    m.handle(0, Event::Cap { writer: [0xa; 32], value: Cap { since_ms: 1 }.encode() });
    m.handle(0, Event::Cap { writer: [0xb; 32], value: Cap { since_ms: 2 }.encode() });
    m.handle(0, Event::QueueCap { writer: [0xa; 32], value: vec![1] });
    let mut q = QueueRec { rev: 3, next_id: 2, ..Default::default() };
    q.entries.push(Entry { id: 1, kind: SourceKind::Url, source: b"https://x.test/1".to_vec() });
    m.handle(0, Event::Queue { room: false, writer: [0xa; 32], value: q.encode() });
    assert!(m.queue_view().is_none(), "a queue record was taken in");
    assert!(!m.queue_capable(), "the queue is on offer with the switch off");
    let key = m.view(0).authority.unwrap().key;
    // A request, a reply and a tagged request arrive: nothing is sent back and nothing written.
    let mut acts = Vec::new();
    for c in [
        Control::QueueRequest { req_id: 1, key, op: QueueOp::Clear },
        Control::QueueReply { req_id: 1, status: QueueStatus::Applied, rev: 1, id: 0 },
        Control::RequestFor { req_id: 2, key, tag: 7, body: Body { seek_ms: Some(1000), ..Default::default() } },
    ] {
        acts.extend(m.handle(1_000_000, Event::Message { from: [0xb; 32], payload: c.encode() }));
    }
    assert!(!acts.iter().any(|a| matches!(a, Action::Send { .. } | Action::Write { .. })), "{acts:?}");
    // The person's own queue edit: told the queue stays on this computer, nothing sent or written.
    let acts = m.handle(2_000_000, Event::Command(UserCommand::Queue(QueueOp::Next)));
    assert!(acts.contains(&Action::Notice(Notice::QueueUnavailable)));
    assert!(!acts.iter().any(|a| matches!(a, Action::Send { .. } | Action::Write { .. })));
}

#[test]
fn with_the_queue_off_a_seek_request_is_the_plain_kind() {
    // B follows A's film; B seeks: the request on the wire is kind 1 (not the tagged kind 5), even toward an
    // authority that publishes the queue capability.
    let mut b = Config::new([0xb; 32], 5);
    b.shared_queue = false;
    let mut m = Cowatch::new(b, 0).0;
    m.handle(0, Event::Synced);
    m.handle(0, Event::Cap { writer: [0xa; 32], value: Cap { since_ms: 1 }.encode() });
    m.handle(0, Event::Cap { writer: [0xb; 32], value: Cap { since_ms: 5 }.encode() });
    m.handle(0, Event::QueueCap { writer: [0xa; 32], value: vec![1] });
    let i = Intent { rev: 1, paused: false, live: false, rate_milli: 1000, position_ms: 1000, ref_us: 1_000_000, duration_ms: 10_000, kind: SourceKind::Url, source: b"https://x.test/1".to_vec() };
    m.handle(0, Event::Playback { room: false, writer: [0xa; 32], value: i.encode() });
    let acts = m.handle(1_000_000, Event::Command(UserCommand::SeekTo(5.0)));
    let kinds: Vec<u8> = acts.iter().filter_map(|a| if let Action::Send { payload, .. } = a { Some(payload[0] & 15) } else { None }).collect();
    assert_eq!(kinds, vec![1]);
}
