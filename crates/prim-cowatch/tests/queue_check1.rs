//! Outside check 1 of the shared queue (`reports/prim-architecture-2026-11/tactical/video-queue-check1.md`):
//! one test per finding, written to be red on 308d914 and green on the fix. Each names its finding.
mod common;
use common::*;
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

fn qev(room: bool, who: u8, q: &QueueRec) -> Event {
    Event::Queue { room, writer: k(who), value: q.encode() }
}

fn cap(who: u8, since: u64) -> Event {
    Event::Cap { writer: k(who), value: Cap { since_ms: since }.encode() }
}

fn qcap(who: u8) -> Event {
    Event::QueueCap { writer: k(who), value: vec![1] }
}

fn coord(term: u32, who: u8, state: CoordState) -> Event {
    Event::Coordinator(Some(CoordView { generation: 1, term, holder: k(who), state }))
}

fn machine(me: u8, since: u64, faults: Faults) -> Cowatch {
    let mut cfg = Config::new(k(me), since);
    cfg.faults = faults;
    cfg.shared_queue = true;
    let mut m = Cowatch::new(cfg, 0).0;
    m.handle(0, Event::Synced);
    m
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

fn write_tokens(acts: &[Action]) -> Vec<u64> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Write { token, name, value, .. } if *name == NAME_QUEUE && !value.is_empty() => Some(*token),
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

fn notice_named(acts: &[Action], name: &str) -> bool {
    acts.iter().any(|a| matches!(a, Action::Notice(n) if format!("{n:?}").contains(name)))
}

fn auth_key(m: &Cowatch) -> AuthKey {
    m.view(0).authority.expect("an authority").key
}

fn request(m: &mut Cowatch, now: u64, from: u8, req_id: u32, op: QueueOp) -> Vec<Action> {
    let key = auth_key(m);
    m.handle(now, Event::Message { from: k(from), payload: Control::QueueRequest { req_id, key, op }.encode() })
}

/// Feed every queue write in `acts` back as taken, and keep going with what that produces.
fn accept_all(m: &mut Cowatch, now: u64, acts: Vec<Action>) -> Vec<QueueRec> {
    let mut all = queue_writes(&acts);
    let mut todo = write_tokens(&acts);
    while let Some(t) = todo.pop() {
        let more = m.handle(now, Event::WriteResult { token: t, ok: true });
        all.extend(queue_writes(&more));
        todo.extend(write_tokens(&more));
    }
    all
}

// =============================================================================================
// Finding 1: whose record counts
// =============================================================================================

fn follower_with_forged(forged_rev: u32) -> Cowatch {
    let mut b = machine(B, 5, Faults::default());
    b.handle(0, cap(A, 1));
    b.handle(0, cap(B, 5));
    b.handle(0, qcap(A));
    b.handle(0, qev(false, A, &qrec(5, &[1])));
    let mut forged = qrec(forged_rev, &[9, 9, 9]);
    forged.acks.push((k(B), 0x7FFF_FFFF));
    b.handle(S, qev(false, X, &forged));
    b
}

#[test]
fn f1_a_record_from_a_member_that_is_not_the_authority_is_not_the_queue() {
    let b = follower_with_forged(6);
    let v = b.queue_view().unwrap();
    assert_eq!((v.rev, v.entries.len()), (5, 1), "a stranger's record replaced the room's queue");
}

#[test]
fn f1_forged_acks_do_not_swallow_a_members_later_requests() {
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, cap(A, 1));
    a.handle(0, cap(B, 5));
    let mut forged = qrec(6, &[9]);
    forged.acks.push((k(B), 0x7FFF_FFFF));
    a.handle(S, qev(false, X, &forged));
    let acts = request(&mut a, 2 * S, B, 3, add_op(2));
    let w = queue_writes(&acts);
    assert_eq!(w.len(), 1, "the request was answered without being applied");
    assert_eq!(w[0].entries.len(), 1);
    assert_eq!(w[0].entries[0].source, link(2));
    assert_eq!(w[0].last_applied(&k(B)), Some(3));
}

#[test]
fn f1_a_forged_revision_at_the_ceiling_does_not_freeze_the_authority() {
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, cap(A, 1));
    a.handle(0, cap(B, 5));
    a.handle(S, qev(false, X, &qrec(0x7FFF_FFFF, &[9])));
    let acts = request(&mut a, 2 * S, B, 3, add_op(2));
    let w = queue_writes(&acts);
    assert_eq!(w.len(), 1);
    assert!(w[0].rev < HARD_LIMIT, "the authority wrote revision {:#x}, which every member drops", w[0].rev);
}

#[test]
fn f1_a_forged_record_is_not_laundered_into_the_rooms_queue_by_the_authority() {
    // The authority's takeover pass copies the effective queue into its own scope.
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, cap(A, 1));
    let acts = a.handle(S, qev(false, X, &qrec(6, &[9, 9])));
    let mut seen = queue_writes(&acts);
    for t in 2..6 {
        seen.extend(queue_writes(&a.handle(t * S, Event::Tick)));
    }
    assert!(seen.iter().all(|q| q.entries.is_empty()), "the authority wrote the stranger's list into the room");
}

// =============================================================================================
// Finding 2: a stale acting record must not outrank the ghost
// =============================================================================================

#[test]
fn f2_the_queue_does_not_roll_back_when_the_coordinator_leaves() {
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, cap(A, 1));
    a.handle(0, cap(C, 2));
    // A is the acting authority and has written its queue up to revision 10.
    a.handle(0, qev(false, A, &qrec(10, &[1])));
    // C goes Live and takes over: room/queue climbs to 50.
    a.handle(S, coord(1, C, CoordState::Live));
    a.handle(S, qev(true, C, &qrec(50, &[1, 2, 3])));
    a.handle(2 * S, Event::Tick);
    // C leaves: its presence-bound record goes with it.
    a.handle(3 * S, Event::QueueRemoved { room: true, writer: None });
    a.handle(3 * S, coord(1, C, CoordState::Left));
    a.handle(3 * S, Event::CapRemoved { writer: k(C) });
    let v = a.queue_view().unwrap();
    assert!(v.rev >= 50 && v.entries.len() == 3, "rolled back to revision {} with {} entries", v.rev, v.entries.len());
    // And the next edit continues from it.
    let acts = a.handle(4 * S, Event::Command(UserCommand::Queue(add_op(4))));
    let w = queue_writes(&acts);
    assert_eq!(w.last().map(|q| q.entries.len()), Some(4));
    assert!(w.last().unwrap().rev > 50);
}

#[test]
fn f2_a_member_that_stops_acting_retracts_its_acting_queue() {
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, cap(A, 1));
    a.handle(0, cap(C, 2));
    a.handle(0, qev(false, A, &qrec(10, &[1])));
    let acts = a.handle(S, coord(1, C, CoordState::Live));
    let mut all = acts;
    all.extend(a.handle(2 * S, Event::Tick));
    assert!(
        all.iter().any(|x| matches!(x, Action::Write { scope: WriteScope::Member, name, value, .. } if *name == NAME_QUEUE && value.is_empty())),
        "member/<me>/queue was left behind when the coordinator took over"
    );
}

/// NOT FIXED HERE (finding P1, see the report): the playback record has the same shape. This test
/// is the evidence; it fails today.
#[test]
#[ignore = "finding P1: the playback record rolls back the same way when the coordinator leaves; not fixed in this round"]
fn p1_playback_does_not_roll_back_when_the_coordinator_leaves() {
    let intent = |rev: u32, src: &str| Intent {
        rev,
        paused: false,
        live: false,
        rate_milli: 1000,
        position_ms: 10_000,
        ref_us: 5 * S,
        duration_ms: 100_000,
        kind: SourceKind::Url,
        source: src.as_bytes().to_vec(),
    };
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, cap(A, 1));
    a.handle(0, cap(C, 2));
    a.handle(0, Event::Playback { room: false, writer: k(A), value: intent(10, "https://old.test/x").encode() });
    a.handle(S, coord(1, C, CoordState::Live));
    a.handle(S, Event::Playback { room: true, writer: k(C), value: intent(50, "https://new.test/y").encode() });
    a.handle(2 * S, Event::Tick);
    let mut all = Vec::new();
    all.extend(a.handle(3 * S, Event::PlaybackRemoved { room: true, writer: None }));
    all.extend(a.handle(3 * S, coord(1, C, CoordState::Left)));
    all.extend(a.handle(3 * S, Event::CapRemoved { writer: k(C) }));
    all.extend(a.handle(4 * S, Event::Tick));
    assert!(!loads(&all).iter().any(|s| s == b"https://old.test/x"), "the room went back to the film it had left");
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

fn authority_a() -> Cowatch {
    let mut a = machine(A, 1, Faults::default());
    a.handle(0, cap(A, 1));
    a.handle(0, cap(B, 5));
    a.handle(0, qcap(A));
    a.handle(0, qcap(B));
    a
}

#[test]
fn f4_a_retry_is_not_answered_applied_before_the_daemon_took_the_write() {
    let mut a = authority_a();
    let acts = request(&mut a, S, B, 1, add_op(1));
    let t = write_tokens(&acts);
    assert_eq!(t.len(), 1);
    assert!(sends(&acts).is_empty(), "answered before the write was taken");
    // The sender's first retry (250 ms) arrives before the daemon answered.
    let retry = request(&mut a, S + 250_000, B, 1, add_op(1));
    assert!(sends(&retry).iter().all(|c| !matches!(c, Control::QueueReply { status: QueueStatus::Applied, .. })), "a retry was told 'applied' from an uncommitted record");
    // The daemon refuses (the coordinator changed): nothing was applied, so the next retry applies it.
    let r = a.handle(S + 300_000, Event::WriteResult { token: t[0], ok: false });
    assert!(sends(&r).is_empty());
    let again = request(&mut a, S + 600_000, B, 1, add_op(1));
    let w = queue_writes(&again);
    assert_eq!(w.len(), 1, "the edit was lost: the retry found it 'applied'");
    assert_eq!(w[0].entries.len(), 1);
    // Taken: now, and only now, the answer goes out (to the request and its retry).
    let done = a.handle(S + 650_000, Event::WriteResult { token: write_tokens(&again)[0], ok: true });
    assert!(sends(&done).iter().any(|c| matches!(c, Control::QueueReply { req_id: 1, status: QueueStatus::Applied, .. })));
}

#[test]
fn f4_two_refused_pipelined_edits_are_each_applied_once() {
    let mut a = authority_a();
    let a1 = a.handle(S, Event::Command(UserCommand::Queue(add_op(1))));
    let a2 = a.handle(S + 1000, Event::Command(UserCommand::Queue(add_op(2))));
    let (t1, t2) = (write_tokens(&a1), write_tokens(&a2));
    assert_eq!((t1.len(), t2.len()), (1, 1), "the edits were not both written before an answer");
    a.handle(S + 2000, Event::WriteResult { token: t1[0], ok: false });
    a.handle(S + 3000, Event::WriteResult { token: t2[0], ok: false });
    let mut now = 2 * S;
    for _ in 0..12 {
        now += 600_000;
        let acts = a.handle(now, Event::Tick);
        accept_all(&mut a, now, acts);
    }
    let v = a.queue_view().unwrap();
    let urls: Vec<_> = v.entries.iter().map(|e| String::from_utf8_lossy(&e.source).into_owned()).collect();
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert_ne!(urls[0], urls[1], "{urls:?}");
}

// =============================================================================================
// Finding 5: nothing is acted on before the queue is known; a reset keeps what was in force
// =============================================================================================

#[test]
fn f5_an_edit_after_a_resubscribe_continues_the_queue_it_does_not_replace_it() {
    let mut a = authority_a();
    a.handle(0, qev(false, A, &qrec(7, &[1, 2])));
    a.handle(S, Event::QueueReset { room: false });
    let acts = a.handle(2 * S, Event::Command(UserCommand::Queue(add_op(3))));
    let w = queue_writes(&acts);
    assert_eq!(w.last().map(|q| q.entries.len()), Some(3), "the room's queue was replaced by a queue of one");
}

// =============================================================================================
// Finding 7 and 6: an end belongs to the load it was read under; a seek belongs to its film
// =============================================================================================

fn report(token: u32, state: PlayerState, pos: f64, dur: f64) -> Event {
    Event::Player(PlayerReport { token, state, position_s: pos, duration_s: dur, paused: false, sample_us: None })
}

#[test]
fn f7_a_stale_end_state_under_a_new_load_is_not_the_films_end() {
    let mut a = authority_a();
    let mut now = S;
    let mut all = a.handle(now, Event::Command(UserCommand::Load { kind: SourceKind::Url, source: link(1) }));
    now += 500_000;
    all.extend(a.handle(now, report(1, PlayerState::Ready, 0.0, 10.0)));
    now += S;
    all.extend(a.handle(now, Event::Command(UserCommand::Load { kind: SourceKind::Url, source: link(2) })));
    let before = loads(&all).len();
    // The player's observed properties still say "ended at 10 s of 10": under the new token, once.
    now += 100_000;
    let mut acts = a.handle(now, report(2, PlayerState::Ended, 10.0, 10.0));
    for i in 1..6 {
        now += 100_000;
        acts.extend(a.handle(now, report(2, PlayerState::Ready, 0.1 * i as f64, 10.0)));
    }
    assert!(!acts.contains(&Action::Notice(Notice::Finished)), "a stale end state ended the film");
    assert_eq!(loads(&acts).len(), 0, "the film was loaded again ({} loads before)", before);
}

#[test]
fn f7_a_real_end_that_stands_is_still_believed_without_ever_being_seen_playing() {
    // A clip so short, or a cache so warm, that the first thing the player says is "ended".
    let mut a = authority_a();
    let mut now = S;
    a.handle(now, Event::Command(UserCommand::Load { kind: SourceKind::Url, source: link(1) }));
    let mut all = Vec::new();
    for _ in 0..8 {
        now += 100_000;
        all.extend(a.handle(now, report(1, PlayerState::Ended, 10.0, 10.0)));
    }
    assert!(all.contains(&Action::Notice(Notice::Finished)));
}

#[test]
fn f6_a_seek_made_against_the_previous_film_is_not_sent_to_the_next() {
    // B follows A. B pauses/seeks while film 1 plays; A moves to film 2 before the request is sent.
    let mut b = machine(B, 5, Faults::default());
    b.handle(0, cap(A, 1));
    b.handle(0, cap(B, 5));
    b.handle(0, qcap(A));
    let rec = |rev: u32, n: u32| Intent {
        rev,
        paused: false,
        live: false,
        rate_milli: 1000,
        position_ms: 9_000,
        ref_us: S,
        duration_ms: 10_000,
        kind: SourceKind::Url,
        source: link(n),
    };
    b.handle(0, Event::Playback { room: false, writer: k(A), value: rec(1, 1).encode() });
    // The request is queued while the authority link is unusable (no send yet), then the film changes.
    let mut all = b.handle(S, Event::Command(UserCommand::SeekTo(9.0)));
    b.handle(S + 1000, Event::Playback { room: false, writer: k(A), value: rec(2, 2).encode() });
    for i in 1..8 {
        all.extend(b.handle(S + i * 300_000, Event::Tick));
    }
    let seeks: Vec<_> = sends(&all)
        .into_iter()
        .filter(|c| matches!(c, Control::Request { body, .. } | Control::RequestFor { body, .. } if body.seek_ms.is_some()))
        .collect();
    // One send happens at the command itself (against film 1); none may follow the change.
    assert!(seeks.len() <= 1, "the seek was sent again after the film changed: {seeks:?}");
}

#[test]
fn f6_the_authority_drops_a_seek_made_against_another_film() {
    let mut a = authority_a();
    let mut now = S;
    a.handle(now, Event::Command(UserCommand::Load { kind: SourceKind::Url, source: link(2) }));
    now += S;
    let key = auth_key(&a);
    let tag1 = source_tag(SourceKind::Url, &link(1));
    let acts = a.handle(
        now,
        Event::Message {
            from: k(B),
            payload: Control::RequestFor { req_id: 1, key, tag: tag1, body: Body { seek_ms: Some(9_000), ..Default::default() } }.encode(),
        },
    );
    assert!(
        sends(&acts).iter().any(|c| matches!(c, Control::Reply { status: ReplyStatus::BadRequest, .. })),
        "a seek meant for film 1 was applied to film 2"
    );
    let tag2 = source_tag(SourceKind::Url, &link(2));
    let ok = a.handle(
        now + 1000,
        Event::Message {
            from: k(B),
            payload: Control::RequestFor { req_id: 2, key, tag: tag2, body: Body { seek_ms: Some(3_000), ..Default::default() } }.encode(),
        },
    );
    assert!(sends(&ok).iter().any(|c| matches!(c, Control::Reply { status: ReplyStatus::Applied, .. })));
}

// =============================================================================================
// Finding 8: replies come from the authority and carry sane numbers
// =============================================================================================

fn follower_b_with_pending() -> (Cowatch, u32) {
    let mut b = machine(B, 5, Faults::default());
    b.handle(0, cap(A, 1));
    b.handle(0, cap(B, 5));
    b.handle(0, qcap(A));
    b.handle(0, qev(false, A, &qrec(1, &[1])));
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

#[test]
fn f8_a_reply_from_somebody_else_does_not_answer_our_request() {
    let (mut b, req) = follower_b_with_pending();
    let forged = Control::QueueReply { req_id: req, status: QueueStatus::Applied, rev: 1, id: 0 }.encode();
    b.handle(2 * S, Event::Message { from: k(X), payload: forged });
    assert_eq!(b.queue_view().map(|v| v.pending.len()), Some(1), "a stranger answered our edit");
}

#[test]
fn f8_a_stale_reply_with_an_absurd_number_cannot_push_our_ids_to_the_ceiling() {
    let (mut b, req) = follower_b_with_pending();
    let stale = Control::QueueReply { req_id: req, status: QueueStatus::Stale, rev: 0xFFFF_FFFF, id: 0 }.encode();
    b.handle(2 * S, Event::Message { from: k(A), payload: stale });
    let acts = b.handle(3 * S, Event::Command(UserCommand::Queue(add_op(2))));
    let mut all = acts;
    all.extend(b.handle(4 * S, Event::Tick));
    for c in sends(&all) {
        if let Control::QueueRequest { req_id, .. } = c {
            assert!(req_id < HARD_LIMIT, "a request went out with id {req_id:#x}");
        }
    }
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

#[test]
fn f12_an_authority_does_not_start_the_queue_because_an_outside_film_ended_earlier() {
    let mut a = authority_a();
    let mut now = S;
    a.handle(now, Event::Command(UserCommand::Load { kind: SourceKind::Url, source: link(7) }));
    now += 500_000;
    a.handle(now, report(1, PlayerState::Ready, 0.0, 10.0));
    now += 11 * S;
    let mut all = Vec::new();
    for _ in 0..3 {
        now += 300_000;
        all.extend(a.handle(now, report(1, PlayerState::Ended, 10.0, 10.0)));
    }
    assert!(all.contains(&Action::Notice(Notice::Finished)));
    let mut later = a.handle(now + S, Event::Command(UserCommand::Queue(add_op(1))));
    for i in 1..8 {
        later.extend(a.handle(now + S + i * 300_000, Event::Tick));
    }
    assert!(loads(&later).is_empty(), "the first entry started by itself: {:?}", loads(&later));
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
fn f13_the_authority_does_not_queue_its_own_file_path() {
    let mut a = authority_a();
    let acts = a.handle(S, Event::Command(UserCommand::Queue(QueueOp::Add { kind: SourceKind::File, source: b"/home/x/film.mkv".to_vec(), next: false, play: false })));
    assert!(queue_writes(&acts).is_empty(), "a local path went into the room's queue");
    assert!(acts.contains(&Action::Notice(Notice::QueueRefused(Refusal::BadLink))));
}

#[test]
fn f14_the_queue_moves_on_when_the_authoritys_own_player_cannot_play_an_entry() {
    let mut a = authority_a();
    let mut now = S;
    let mut q = qrec(1, &[1, 2]);
    q.cur = 1;
    a.handle(now, qev(false, A, &q));
    // Play entry 1 through the queue.
    let acts = a.handle(now, Event::Command(UserCommand::Queue(QueueOp::PlayAt { id: 1 })));
    accept_all(&mut a, now, acts);
    let mut all = Vec::new();
    // The player errors on every load until the machine gives up.
    for i in 0..60u32 {
        now += 700_000;
        let _ = i;
        let t = a.debug_state();
        let token: u32 = t.split("token=").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|x| x.parse().ok()).unwrap_or(1);
        all.extend(a.handle(now, report(token, PlayerState::Error, 0.0, 0.0)));
        let acts = a.handle(now + 10_000, Event::Tick);
        accept_all(&mut a, now, acts.clone());
        all.extend(acts);
    }
    assert!(loads(&all).iter().any(|s| *s == link(2)), "the queue stalled on an entry this player cannot open");
}

#[test]
fn f16_an_authority_does_not_rebuild_over_a_record_it_cannot_read() {
    let mut a = authority_a();
    let mut v2 = qrec(9, &[1, 2]).encode();
    v2[0] = 2;
    a.handle(S, Event::Queue { room: false, writer: k(A), value: v2 });
    let acts = a.handle(2 * S, Event::Command(UserCommand::Queue(add_op(3))));
    assert!(queue_writes(&acts).is_empty(), "wrote a queue over one it could not read");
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
    // The doc says what the code does: the answer to a refused request is remembered per sender.
    let mut a = authority_a();
    let first = request(&mut a, S, B, 4, QueueOp::Remove { id: 99 });
    let again = request(&mut a, S + 300_000, B, 4, QueueOp::Remove { id: 99 });
    let status = |acts: &[Action]| {
        sends(acts).into_iter().find_map(|c| match c {
            Control::QueueReply { status, .. } => Some(status),
            _ => None,
        })
    };
    assert_eq!(status(&first), Some(QueueStatus::Refused(Refusal::NoSuchEntry)));
    assert_eq!(status(&again), status(&first));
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

/// A record in the exact bytes a version-1 build writes (frozen here), and one a later version writes.
#[test]
fn t18_a_frozen_version_1_record_still_reads_and_a_later_version_is_told_apart() {
    let mut v1 = vec![1u8];
    v1.extend_from_slice(&9u32.to_le_bytes()); // rev
    v1.push(1 | 4); // repeat all, shuffle
    v1.extend_from_slice(&3u32.to_le_bytes()); // next_id
    v1.extend_from_slice(&2u32.to_le_bytes()); // cur
    v1.extend_from_slice(&7u32.to_le_bytes()); // cur_rev
    v1.push(0); // no acks
    v1.extend_from_slice(&0u16.to_le_bytes()); // played
    v1.extend_from_slice(&2u16.to_le_bytes()); // entries
    for (id, url) in [(1u32, "https://a.test/1"), (2, "https://a.test/2")] {
        v1.extend_from_slice(&id.to_le_bytes());
        v1.push(1);
        v1.extend_from_slice(&(url.len() as u16).to_le_bytes());
        v1.extend_from_slice(url.as_bytes());
    }
    let q = QueueRec::decode(&v1).unwrap();
    assert_eq!((q.rev, q.cur, q.cur_rev, q.repeat, q.shuffle, q.entries.len()), (9, 2, 7, Repeat::All, true, 2));
    assert_eq!(q.encode(), v1, "the writer no longer produces the version-1 bytes");
    let mut v2 = v1.clone();
    v2[0] = 2;
    assert_eq!(QueueRec::decode(&v2), Err(DecodeError::Version));
}

// =============================================================================================
// Findings 7, 6, 14 and the old-authority path on the simulator (several members, real timing)
// =============================================================================================

fn room_of(n: usize, secs: f64, stale_end_ms: u64) -> World {
    let mut w = World::new(33, n, net(0, 10));
    w.shared_queue = true;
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
    w.shared_queue = true;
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
fn f4_an_edit_made_while_the_daemon_refuses_the_authoritys_writes_lands_once() {
    let mut w = room_of(3, 120.0, 0);
    let auth = (0..3).find(|&i| w.n(i).m.view(w.sim.now_us).is_authority).unwrap();
    let other = (auth + 1) % 3;
    w.refuse_queue.insert(auth);
    w.command(other, add_cmd(1));
    w.run(1_800); // retries at 250 ms, 500 ms, ... all land while writes are refused
    w.refuse_queue.clear();
    w.run(6_000);
    for i in 0..3 {
        let v = w.n(i).m.queue_view().expect("a queue");
        assert_eq!(v.entries.len(), 1, "member {i} holds {} entries", v.entries.len());
    }
}

#[test]
fn f16_an_older_authority_without_the_queue_is_never_sent_queue_requests() {
    let mut w = World::new(34, 2, net(0, 10));
    w.shared_queue = true;
    for i in 0..2 {
        if i == 0 {
            w.no_qcap.insert(0);
        }
        w.start(i, 120.0, 0.0, 1_000_000 * (i as i64 + 1) * 3, 0.0);
        w.run(100);
    }
    w.command(1, url("https://example.test/first.mp4"));
    w.run_until(8_000, |w| w.all_playing(&[0, 1]));
    w.run(3_000);
    w.command(1, add_cmd(1));
    w.run(4_000);
    // The playback still works through the old path, and the person is told the queue stays local.
    w.command(1, UserCommand::SeekTo(30.0));
    w.run(3_000);
    assert!(w.n(1).p.pos > 29.0, "plain playback control broke with an authority that predates the queue");
    assert!(w.n(1).notices.iter().any(|(_, n)| matches!(n, Notice::QueueUnavailable)));
}
