//! Machine-level tests with hand-fed events: requests (the arbiter's side and the follower's), probes,
//! takeover, early EOF, restarts, and the faults shown red.
use prim_cowatch::arbiter::*;
use prim_cowatch::queue::ID_LIMIT;
use prim_cowatch::wire::*;
use prim_cowatch::*;

fn k(b: u8) -> Key {
    [b; 32]
}
const A: u8 = 0xa;
const B: u8 = 0xb;
const C: u8 = 0xc;
const S: u64 = 1_000_000;

fn view(term: u32, who: u8) -> CoordView {
    CoordView { generation: 1, term, holder: k(who), state: CoordState::Live }
}
fn coord(term: u32, who: u8) -> Event {
    Event::Coordinator(Some(view(term, who)))
}
fn acoord(term: u32, who: u8) -> ArbEvent {
    ArbEvent::Coordinator(Some(view(term, who)))
}
/// A room record version of generation 1.
fn v(term: u32, seq: u64) -> Ver {
    Ver { generation: 1, term, seq }
}
fn machine(me: u8, since: u64, faults: Faults) -> Cowatch {
    let mut cfg = Config::new(k(me), since);
    cfg.faults = faults;
    let mut m = Cowatch::new(cfg, 0).0;
    m.handle(0, Event::Synced);
    m
}
fn intent(rev: u32, pos_s: u64, ref_us: u64) -> Intent {
    Intent {
        rev,
        paused: false,
        live: false,
        rate_milli: 1000,
        position_ms: pos_s * 1000,
        ref_us,
        duration_ms: 100_000,
        kind: SourceKind::Url,
        source: b"https://x.test/v".to_vec(),
        film: 1,
        acks: Vec::new(),
        healed: false,
    }
}
fn room_rec(who: u8, ver: Ver, i: &Intent) -> Event {
    Event::Playback { writer: k(who), version: ver, value: i.encode() }
}
fn arec(who: u8, ver: Ver, i: &Intent) -> ArbEvent {
    ArbEvent::Playback { writer: k(who), version: ver, value: i.encode() }
}
fn pings(acts: &[Action]) -> Vec<Probe> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Datagram { payload, .. } => Probe::decode(payload).ok(),
            _ => None,
        })
        .collect()
}
fn sends(acts: &[Action]) -> Vec<(u64, Dest, Control)> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Send { token, to, payload } => Some((*token, *to, Control::decode(payload).unwrap())),
            _ => None,
        })
        .collect()
}
fn writes(acts: &[Action]) -> Vec<(WriteScope, &'static str, Vec<u8>)> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Write { scope, name, value, .. } => Some((*scope, *name, value.clone())),
            _ => None,
        })
        .collect()
}
/// The room's film records written in `acts`, decoded.
fn playback_writes(acts: &[Action]) -> Vec<Intent> {
    writes(acts)
        .into_iter()
        .filter(|w| w.0 == WriteScope::Room && w.1 == NAME_PLAYBACK)
        .map(|w| Intent::decode(&w.2).unwrap())
        .collect()
}
fn has_notice(acts: &[Action], n: Notice) -> bool {
    acts.contains(&Action::Notice(n))
}
/// A playback request's id and body, tagged (kind 5) or not (kind 1).
fn req_of(c: &Control) -> (u32, Body) {
    match c {
        Control::Request { req_id, body, .. } | Control::RequestFor { req_id, body, .. } => (*req_id, body.clone()),
        o => panic!("not a playback request: {o:?}"),
    }
}
fn paused(p: bool) -> Body {
    Body { paused: Some(p), ..Default::default() }
}

// ---------------------------------------------------------------------------------
// Arbiter helpers
// ---------------------------------------------------------------------------------

fn arbiter(me: u8, faults: ArbFaults) -> Arbiter {
    let mut cfg = ArbConfig::new(k(me), 1_000);
    cfg.faults = faults;
    Arbiter::new(cfg)
}
/// An arbiter whose node holds the claim (generation 1, term 0) and has its snapshot.
fn acting(me: u8, faults: ArbFaults) -> Arbiter {
    let mut a = arbiter(me, faults);
    a.handle(0, acoord(0, me));
    a.handle(0, ArbEvent::Synced);
    assert!(a.acting().is_some());
    a
}
fn amsg(from: u8, c: Control) -> ArbEvent {
    ArbEvent::Message { from: k(from), payload: c.encode() }
}
fn request(a: &Arbiter, id: u32, body: Body) -> Control {
    Control::Request { req_id: id, key: a.acting().unwrap(), body }
}
/// Tell the arbiter the daemon took every write in `acts` (and the ones that produces); returns
/// `acts` with everything that followed.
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
/// The playback replies in `acts`: (to, req_id, status, rev).
fn replies(acts: &[Action]) -> Vec<(Key, u32, ReplyStatus, u32)> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Send { to: Dest::Member(to), payload, .. } => match Control::decode(payload).ok()? {
                Control::Reply { req_id, status, rev } => Some((*to, req_id, status, rev)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}
fn reply_of(acts: &[Action]) -> (u32, ReplyStatus, u32) {
    let r = replies(acts);
    assert_eq!(r.len(), 1, "{acts:?}");
    (r[0].1, r[0].2, r[0].3)
}

/// A is the coordinator's arbiter with a film in force (loaded on C's request).
fn authority_with_record(faults: ArbFaults) -> Arbiter {
    let mut a = acting(A, faults);
    let load = Body { source: Some((SourceKind::Url, b"https://x.test/v".to_vec())), ..Default::default() };
    let acts = a.handle(S, amsg(C, request(&a, 1, load)));
    assert_eq!(playback_writes(&acts).len(), 1);
    commit(&mut a, S, acts);
    a
}

// ---------------------------------------------------------------------------------
// A takeover in the middle of a clock probe
// ---------------------------------------------------------------------------------

/// B follows A. A ping to A is in flight; A is replaced by C (a new coordinator term whose
/// clock is a thousand seconds away); only then does A's pong, generated before the
/// takeover, arrive. Returns the clock offset B ends up believing for C.
fn takeover_mid_probe(faults: Faults) -> (Option<i64>, Option<i64>) {
    let mut b = machine(B, 20, faults);
    b.handle(0, coord(0, A));
    b.handle(0, room_rec(A, v(0, 1), &intent(1, 10, 5 * S)));
    // B probes A.
    let acts = b.handle(S, Event::Tick);
    let Probe::Ping { id, key, t1_us } = pings(&acts)[0] else { panic!() };
    assert_eq!(key.holder, k(A));
    // Takeover: C becomes coordinator and its arbiter re-anchors the record in its own clock.
    b.handle(S + 10_000, coord(1, C));
    b.handle(S + 10_000, Event::Member { key: k(A), state: MemberState::Unresponsive });
    b.handle(S + 20_000, room_rec(C, v(1, 1), &intent(2, 11, 2_000 * S)));
    // A's old pong: A's clock reads ~1000 s ahead of B's, C's reads ~0 ahead.
    let pong = Probe::Pong { id, key, t1_us, t2_us: t1_us + 1000 * S + 20_000, t3_us: t1_us + 1000 * S + 20_001 };
    b.handle(S + 60_000, Event::Datagram { from: k(A), payload: pong.encode() });
    let stale = b.view(S + 60_000).clock_offset_us;
    // Then the real thing: C answers a ping addressed to C.
    let acts = b.handle(S + 200_000, Event::Tick);
    let ping = pings(&acts)
        .into_iter()
        .find(|p| matches!(p, Probe::Ping { key, .. } if key.holder == k(C)))
        .expect("a ping to C");
    let Probe::Ping { id, key, t1_us } = ping else { panic!() };
    assert_eq!((key.generation, key.term), (1, 1), "the ping names the record's own epoch");
    let pong = Probe::Pong { id, key, t1_us, t2_us: t1_us + 20_000, t3_us: t1_us + 20_001 };
    b.handle(S + 240_000, Event::Datagram { from: k(C), payload: pong.encode() });
    (stale, b.view(S + 240_000).clock_offset_us)
}

#[test]
fn a_pong_from_the_old_holder_never_becomes_an_estimate_for_the_new_one() {
    let (stale, good) = takeover_mid_probe(Faults::default());
    assert_eq!(stale, None, "an estimate appeared from the old epoch's pong");
    let off = good.expect("no estimate from C");
    assert!(off.abs() < 50_000, "offset to C should be tens of ms, got {off}");
}

#[test]
fn red_without_the_epoch_key_the_old_pong_poisons_the_estimate() {
    let (stale, _) = takeover_mid_probe(Faults { probe_ignores_epoch: true, ..Default::default() });
    let off = stale.expect("fault: the stale pong was accepted");
    assert!(off > 900 * S as i64, "the oracle must see a ~1000 s error, got {off}");
}

// ---------------------------------------------------------------------------------
// Requests: the arbiter's side
// ---------------------------------------------------------------------------------

#[test]
fn a_duplicate_request_is_answered_again_but_applied_once() {
    let mut a = authority_with_record(ArbFaults::default());
    let acts = a.handle(2 * S, amsg(B, request(&a, 7, paused(true))));
    assert_eq!(playback_writes(&acts).len(), 1);
    assert!(replies(&acts).is_empty(), "answered before the daemon took the write");
    // A retry while the write is in flight joins it: no second write, no answer yet.
    let retry = a.handle(2 * S + 250_000, amsg(B, request(&a, 7, paused(true))));
    assert!(writes(&retry).is_empty() && replies(&retry).is_empty(), "{retry:?}");
    let done = commit(&mut a, 2 * S + 300_000, acts);
    let r = replies(&done);
    assert_eq!(r.len(), 2, "the request and its retry are both answered: {r:?}");
    assert!(r.iter().all(|x| x.0 == k(B) && x.1 == 7 && x.2 == ReplyStatus::Applied));
    let rev = r.iter().map(|x| x.3).max().unwrap();
    // A retry after it landed: answered as before, not applied again.
    let acts = a.handle(3 * S, amsg(B, request(&a, 7, paused(true))));
    assert!(writes(&acts).is_empty(), "applied twice");
    assert_eq!(reply_of(&acts), (7, ReplyStatus::Applied, rev));
}

#[test]
fn red_without_dedupe_a_retry_is_applied_again() {
    let mut a = authority_with_record(ArbFaults { no_dedupe: true, ..Default::default() });
    let acts = a.handle(2 * S, amsg(B, request(&a, 7, paused(true))));
    commit(&mut a, 2 * S, acts);
    let acts = a.handle(3 * S, amsg(B, request(&a, 7, paused(true))));
    assert!(!writes(&acts).is_empty(), "the oracle must see the retry written again");
}

#[test]
fn a_reordered_older_request_is_stale() {
    let mut a = authority_with_record(ArbFaults::default());
    let acts = a.handle(2 * S, amsg(B, request(&a, 9, paused(true))));
    commit(&mut a, 2 * S, acts);
    let acts = a.handle(3 * S, amsg(B, request(&a, 8, paused(false))));
    assert!(writes(&acts).is_empty());
    assert_eq!(reply_of(&acts), (8, ReplyStatus::Stale, 9));
}

fn wrong_epoch(faults: ArbFaults) -> Vec<Action> {
    let mut a = authority_with_record(faults);
    let mut key = a.acting().unwrap();
    key.term += 1;
    a.handle(2 * S, amsg(B, Control::Request { req_id: 1, key, body: paused(true) }))
}

#[test]
fn requests_for_another_epoch_or_holder_or_nothing_are_refused() {
    let acts = wrong_epoch(ArbFaults::default());
    assert_eq!(reply_of(&acts).1, ReplyStatus::WrongAuthority);
    assert!(writes(&acts).is_empty());
    let mut a = authority_with_record(ArbFaults::default());
    let mut key = a.acting().unwrap();
    key.holder = k(C);
    let acts = a.handle(2 * S, amsg(B, Control::Request { req_id: 1, key, body: paused(true) }));
    assert_eq!(reply_of(&acts).1, ReplyStatus::WrongAuthority);
    assert!(writes(&acts).is_empty());
    // An empty body, and an id at the limit, are bad requests.
    let acts = a.handle(2 * S, amsg(B, request(&a, 2, Body::default())));
    assert_eq!(reply_of(&acts).1, ReplyStatus::BadRequest);
    let acts = a.handle(2 * S, amsg(B, request(&a, ID_LIMIT, paused(true))));
    assert_eq!(reply_of(&acts).1, ReplyStatus::BadRequest);
    assert!(writes(&acts).is_empty());
    // Garbage on the channel is dropped without a reply.
    let acts = a.handle(2 * S, ArbEvent::Message { from: k(B), payload: vec![0xff, 1, 2] });
    assert!(sends(&acts).is_empty() && writes(&acts).is_empty());
}

#[test]
fn red_ignoring_the_request_epoch_applies_a_request_meant_for_another_term() {
    let acts = wrong_epoch(ArbFaults { ignore_request_epoch: true, ..Default::default() });
    assert!(!playback_writes(&acts).is_empty(), "the oracle must see the request applied");
}

#[test]
fn an_arbiter_without_the_claim_or_before_its_snapshot_applies_nothing() {
    // B's arbiter while A holds the claim.
    let mut b = arbiter(B, ArbFaults::default());
    b.handle(0, acoord(0, A));
    b.handle(0, ArbEvent::Synced);
    assert!(b.acting().is_none());
    let key = AuthKey { generation: 1, term: 0, holder: k(A) };
    let acts = b.handle(S, amsg(C, Control::Request { req_id: 1, key, body: paused(true) }));
    assert!(writes(&acts).is_empty());
    assert_eq!(reply_of(&acts).1, ReplyStatus::WrongAuthority);
    // A's arbiter holding the claim, before its first snapshots.
    let mut a = arbiter(A, ArbFaults::default());
    a.handle(0, acoord(0, A));
    assert!(a.acting().is_none(), "acting before the snapshot");
    let key = AuthKey { generation: 1, term: 0, holder: k(A) };
    let acts = a.handle(S, amsg(C, Control::Request { req_id: 1, key, body: paused(true) }));
    assert!(writes(&acts).is_empty());
}

// ---------------------------------------------------------------------------------
// Requests: the follower's side
// ---------------------------------------------------------------------------------

/// B follows A (A is the coordinator; the record is A's arbiter's).
fn follower_with_record(faults: Faults) -> Cowatch {
    let mut b = machine(B, 20, faults);
    b.handle(0, coord(0, A));
    b.handle(0, room_rec(A, v(0, 1), &intent(1, 10, 5 * S)));
    b
}

#[test]
fn a_follower_retries_on_no_coordinator_and_lost_then_stops_on_the_reply() {
    let mut b = follower_with_record(Faults::default());
    let acts = b.handle(S, Event::Command(UserCommand::Pause));
    let s1 = sends(&acts);
    assert_eq!(s1.len(), 1);
    assert_eq!(s1[0].1, Dest::Coordinator);
    assert!(matches!(s1[0].2, Control::RequestFor { .. }), "a pause names the film it was made against");
    let (req_id, _) = req_of(&s1[0].2);
    // The daemon says there is no coordinator; the request is not dropped.
    b.handle(S, Event::SendResult { token: s1[0].0, outcome: SendOutcome::NoCoordinator });
    let acts = b.handle(S + 200_000, Event::Tick);
    let s2 = sends(&acts);
    assert_eq!(s2.len(), 1, "no retry after NoCoordinator");
    b.handle(S + 200_000, Event::SendResult { token: s2[0].0, outcome: SendOutcome::Lost });
    let acts = b.handle(S + 600_000, Event::Tick);
    let s3 = sends(&acts);
    assert_eq!(s3.len(), 1, "no retry after Lost");
    // Delivered, but the application never answers: it retries after the reply timeout.
    b.handle(S + 600_000, Event::SendResult { token: s3[0].0, outcome: SendOutcome::Delivered });
    let acts = b.handle(S + 600_000 + 3_000_000, Event::Tick);
    let s4 = sends(&acts);
    assert_eq!(s4.len(), 1);
    assert_eq!(req_of(&s4[0].2).0, req_id, "a retry keeps its id so the arbiter can dedupe");
    b.handle(S + 4_000_000, Event::Message { from: k(A), payload: Control::Reply { req_id, status: ReplyStatus::Applied, rev: 2 }.encode() });
    assert!(!b.view(S + 4_000_000).request_pending);
    assert!(sends(&b.handle(S + 20_000_000, Event::Tick)).is_empty());
}

#[test]
fn no_channel_says_the_film_service_is_missing_and_nobody_else_writes_the_room() {
    // A is the coordinator but runs no arbiter: B's request comes back NoChannel. B does not take
    // over (there is no acting leader): it keeps asking, writes nothing to the room, and says why.
    let mut b = follower_with_record(Faults::default());
    let mut acts = b.handle(S, Event::Command(UserCommand::Pause));
    let mut all = Vec::new();
    let mut t = S;
    while t < 10 * S {
        for (token, _, _) in sends(&acts) {
            all.extend(b.handle(t, Event::SendResult { token, outcome: SendOutcome::NoChannel }));
        }
        all.extend(acts);
        t += 250_000;
        acts = b.handle(t, Event::Tick);
    }
    all.extend(acts);
    let v = b.view(t);
    assert_eq!(v.sync.room, "no_film_service", "{:?}", v.sync);
    assert!(!v.sync.ok());
    assert!(!b.is_authority());
    assert!(v.request_pending, "the request is still waiting (its ttl is 30 s)");
    assert!(sends(&all).len() >= 3, "it kept asking");
    assert!(writes(&all).iter().all(|w| w.0 == WriteScope::Member && w.1 == NAME_SEEN), "the follower wrote something else: {:?}", writes(&all));
    // A new claim (the coordinator changed) clears it.
    b.handle(t, coord(1, C));
    assert_eq!(b.view(t).sync.room, "ok");
}

#[test]
fn queued_requests_merge_into_one_with_a_newer_id() {
    let mut b = follower_with_record(Faults::default());
    // No clock yet, so SeekTo needs the record's own position: still allowed.
    let a1 = b.handle(S, Event::Command(UserCommand::Pause));
    let a2 = b.handle(S + 1, Event::Command(UserCommand::SeekTo(50.0)));
    let first = req_of(&sends(&a1)[0].2).0;
    // The second command re-sends immediately with both fields and a newer id.
    let s = sends(&a2);
    assert_eq!(s.len(), 1);
    let (id, body) = req_of(&s[0].2);
    assert!(id > first);
    assert_eq!(body.paused, Some(true));
    assert_eq!(body.seek_ms, Some(50_000));
}

#[test]
fn a_request_with_nobody_to_ask_expires_with_a_notice() {
    // Alone, nothing loaded: a pause means nothing and nothing is asked.
    let mut b = machine(B, 20, Faults::default());
    let acts = b.handle(S, Event::Command(UserCommand::Pause));
    assert!(sends(&acts).is_empty() && !b.view(S).request_pending, "{acts:?}");
    // A coordinator whose arbiter never answers, and a room with no coordinator at all: the
    // request lapses after its ttl, with a notice.
    for with_coordinator in [true, false] {
        let mut b = machine(B, 20, Faults::default());
        if with_coordinator {
            b.handle(0, coord(0, A));
        }
        b.handle(0, room_rec(A, v(0, 1), &intent(1, 10, 5 * S)));
        b.handle(S, Event::Command(UserCommand::Pause));
        assert!(b.view(S).request_pending);
        let mut seen = false;
        let mut t = S;
        while t < 40 * S {
            t += 250_000;
            let acts = b.handle(t, Event::Tick);
            for s in sends(&acts) {
                b.handle(t, Event::SendResult { token: s.0, outcome: SendOutcome::Delivered });
            }
            seen |= has_notice(&acts, Notice::ControlUnavailable);
            if !b.view(t).request_pending {
                break;
            }
        }
        assert!(seen, "coordinator {with_coordinator}: no ControlUnavailable notice");
        assert!(!b.view(t).request_pending);
        assert!(t >= 30 * S, "ended before its ttl: {t}");
    }
}

/// B's pause goes to A (term 0); the claim moves to C (term 1) before A answers.
fn reroute(faults: Faults) -> (u32, Vec<(u64, Dest, Control)>, Cowatch) {
    let mut b = follower_with_record(faults);
    let acts = b.handle(S, Event::Command(UserCommand::Pause));
    let s = sends(&acts);
    b.handle(S, Event::SendResult { token: s[0].0, outcome: SendOutcome::Delivered });
    let id = req_of(&s[0].2).0;
    // 50 ms later, well inside the 250 ms backoff.
    let acts = b.handle(S + 50_000, coord(1, C));
    (id, sends(&acts), b)
}

#[test]
fn a_pending_request_follows_a_new_coordinator_at_once_with_the_same_id() {
    let (id, s, mut b) = reroute(Faults::default());
    assert_eq!(s.len(), 1, "not re-sent on the new claim");
    let Control::RequestFor { req_id, key, .. } = s[0].2 else { panic!("{:?}", s[0].2) };
    assert_eq!(req_id, id, "the new arbiter dedupes by the same id");
    assert_eq!((key.term, key.holder), (1, k(C)), "addressed to the new claim");
    // The old holder's late answer does not end it; the new one's does.
    let late = Control::Reply { req_id: id, status: ReplyStatus::Applied, rev: 2 }.encode();
    b.handle(S + 60_000, Event::Message { from: k(A), payload: late.clone() });
    assert!(b.view(S + 60_000).request_pending, "an answer from the old holder was believed");
    b.handle(S + 70_000, Event::Message { from: k(C), payload: late });
    assert!(!b.view(S + 70_000).request_pending);
}

#[test]
fn red_without_reroute_the_request_waits_for_its_timer() {
    let (_, s, _) = reroute(Faults { no_reroute: true, ..Default::default() });
    assert!(s.is_empty(), "the oracle must see no re-send on the claim change: {s:?}");
}

#[test]
fn red_a_reply_believed_from_anyone_ends_the_request() {
    let (id, _, mut b) = reroute(Faults { reply_from_anyone: true, ..Default::default() });
    let late = Control::Reply { req_id: id, status: ReplyStatus::Applied, rev: 2 }.encode();
    b.handle(S + 60_000, Event::Message { from: k(A), payload: late });
    assert!(!b.view(S + 60_000).request_pending, "the oracle must see the stranger's answer believed");
}

// ---------------------------------------------------------------------------------
// Early end of file
// ---------------------------------------------------------------------------------

/// A follows its own arbiter's record (paused at 0, no duration in the record); the player is
/// loaded and Ready at 0 of 100 s. Returns the machine and the load token.
fn playing_alone(faults: Faults) -> (Cowatch, u32) {
    playing_alone_at(faults, 0)
}

fn playing_alone_at(faults: Faults, room_pos_ms: u64) -> (Cowatch, u32) {
    let mut a = machine(A, 1, faults);
    a.handle(0, coord(0, A));
    let rec = Intent { paused: true, position_ms: room_pos_ms, ref_us: S, duration_ms: 0, ..intent(1, 0, S) };
    let acts = a.handle(S, room_rec(A, v(0, 1), &rec));
    let token = acts
        .iter()
        .find_map(|x| if let Action::Player(PlayerCmd::Load { token, .. }) = x { Some(*token) } else { None })
        .expect("no load");
    let r = PlayerReport { token, state: PlayerState::Ready, position_s: 0.0, duration_s: 100.0, paused: true, sample_us: None };
    a.handle(S + 400_000, Event::Player(r));
    (a, token)
}

fn end_at(a: &mut Cowatch, token: u32, pos: f64, dur: f64, t: u64) -> Vec<Action> {
    a.handle(t, Event::Player(PlayerReport { token, state: PlayerState::Ended, position_s: pos, duration_s: dur, paused: false, sample_us: None }))
}

fn load_token(acts: &[Action]) -> Option<u32> {
    acts.iter().find_map(|x| if let Action::Player(PlayerCmd::Load { token, .. }) = x { Some(*token) } else { None })
}

#[test]
fn an_end_more_than_three_seconds_early_reloads_with_backoff_and_never_finishes() {
    let (mut a, token) = playing_alone(Faults::default());
    let acts = end_at(&mut a, token, 50.0, 100.0, 10 * S);
    assert!(!has_notice(&acts, Notice::Finished));
    assert!(has_notice(&acts, Notice::Reloading { attempt: 1, of: 6, in_ms: 500 }), "{acts:?}");
    // Not before the backoff, then exactly one Load.
    let acts = a.handle(10 * S + 400_000, Event::Tick);
    assert!(load_token(&acts).is_none());
    let acts = a.handle(10 * S + 500_000, Event::Tick);
    assert_eq!(acts.iter().filter(|x| matches!(x, Action::Player(PlayerCmd::Load { .. }))).count(), 1);
    // The reload fails the same way: backoff doubles, up to the cap, then Failed.
    let mut tok = token + 1;
    let mut t = 11 * S;
    let mut delays = vec![500];
    for _ in 0..8 {
        let acts = a.handle(t, Event::Player(PlayerReport { token: tok, state: PlayerState::Error, position_s: 0.0, duration_s: 0.0, paused: true, sample_us: None }));
        if has_notice(&acts, Notice::Failed) {
            break;
        }
        let d = acts.iter().find_map(|x| if let Action::Notice(Notice::Reloading { in_ms, .. }) = x { Some(*in_ms) } else { None }).unwrap();
        delays.push(d);
        t += d * 1000;
        let acts = a.handle(t, Event::Tick);
        tok = load_token(&acts).expect("reload");
        t += 1000;
    }
    assert_eq!(delays, vec![500, 1000, 2000, 4000, 8000, 16000]);
    assert!(a.view(t).failed, "{delays:?}");
    assert_eq!(a.view(t).sync.own, "failed");
}

#[test]
fn the_boundary_is_three_seconds_and_a_clean_end_finishes_promptly() {
    let (mut a, token) = playing_alone(Faults::default());
    let acts = end_at(&mut a, token, 97.0, 100.0, 10 * S);
    assert!(has_notice(&acts, Notice::Finished), "exactly 3.0 s early is a clean end: {acts:?}");
    let (mut a, token) = playing_alone(Faults::default());
    let acts = end_at(&mut a, token, 96.99, 100.0, 10 * S);
    assert!(!has_notice(&acts, Notice::Finished) && acts.iter().any(|x| matches!(x, Action::Notice(Notice::Reloading { .. }))));
    // An end with no known duration cannot be called clean.
    let (mut a, token) = playing_alone(Faults::default());
    let acts = end_at(&mut a, token, 99.9, 0.0, 10 * S);
    // The report carries no duration and the record has none, so it is not called clean.
    assert!(!has_notice(&acts, Notice::Finished), "{acts:?}");
}

#[test]
fn a_clean_end_goes_to_the_arbiter_in_cowseen_at_once() {
    // The room's timeline is at the end too (paused at 99 s), so the player stays ended.
    let (mut a, token) = playing_alone_at(Faults::default(), 99_000);
    let acts = end_at(&mut a, token, 100.0, 100.0, 10 * S);
    assert!(has_notice(&acts, Notice::Finished));
    let seen: Vec<Seen> = writes(&acts).into_iter().filter(|w| w.1 == NAME_SEEN).map(|w| Seen::decode(&w.2).unwrap()).collect();
    assert_eq!(seen.last().map(|s| (s.state, s.film, s.duration_ms, s.playback)), Some((SeenState::Ended, 1, 100_000, v(0, 1))), "{seen:?}");
    // If the room's timeline is not at the end (a member seeked back), the player follows it again.
    let (mut a, token) = playing_alone(Faults::default());
    let acts = end_at(&mut a, token, 100.0, 100.0, 10 * S);
    assert!(load_token(&acts).is_some(), "the finished player did not follow the room back");
}

#[test]
fn red_always_reload_turns_a_clean_end_into_a_reload() {
    let (mut a, token) = playing_alone(Faults { always_reload: true, ..Default::default() });
    let acts = end_at(&mut a, token, 100.0, 100.0, 10 * S);
    assert!(!has_notice(&acts, Notice::Finished));
}

#[test]
fn stale_reports_from_a_previous_load_are_ignored() {
    let (mut a, token) = playing_alone(Faults::default());
    end_at(&mut a, token, 50.0, 100.0, 10 * S);
    a.handle(10 * S + 500_000, Event::Tick); // reload: new token
    let acts = end_at(&mut a, token, 50.0, 100.0, 11 * S); // the old player instance again
    assert!(acts.iter().all(|x| !matches!(x, Action::Notice(_))));
}

// ---------------------------------------------------------------------------------
// Takeover: the next arbiter continues the timeline
// ---------------------------------------------------------------------------------

#[test]
fn a_new_arbiter_continues_the_timeline_and_keeps_the_film() {
    // B's arbiter follows A's record, learns A's clock, then gets the claim.
    let mut b = arbiter(B, ArbFaults::default());
    b.handle(0, acoord(0, A));
    b.handle(0, ArbEvent::Synced);
    let acts = b.handle(S, arec(A, v(0, 5), &intent(4, 10, 5 * S)));
    let Probe::Ping { id, key, t1_us } = pings(&acts)[0] else { panic!("{acts:?}") };
    assert_eq!(key, AuthKey { generation: 1, term: 0, holder: k(A) });
    // A's clock is exactly B's + 2 s; 20 ms each way.
    let t4 = t1_us + 40_000;
    let pong = Probe::Pong { id, key, t1_us, t2_us: t1_us + 20_000 + 2 * S, t3_us: t1_us + 20_000 + 2 * S };
    b.handle(t4, ArbEvent::Datagram { from: k(A), payload: pong.encode() });
    // At B-time 4 s, A-time is 6 s: the room is at 10 + (6-5) = 11 s. B gets the claim.
    let acts = b.handle(4 * S, acoord(1, B));
    let w = playback_writes(&acts);
    assert_eq!(w.len(), 1, "{acts:?}");
    let rec = &w[0];
    assert_eq!(rec.rev, 5, "revision label continues");
    assert!((rec.position_ms as i64 - 11_000).abs() < 30, "continues at the room position: {}", rec.position_ms);
    assert_eq!(rec.ref_us, 4 * S);
    assert_eq!((rec.film, rec.source.clone(), rec.paused), (1, b"https://x.test/v".to_vec(), false), "the same playing of the same film");
}

#[test]
fn a_new_arbiter_without_a_clock_carries_the_film_on_from_when_it_heard_the_record() {
    let mut b = arbiter(B, ArbFaults::default());
    b.handle(0, acoord(0, A));
    b.handle(0, ArbEvent::Synced);
    // A live update: the room was at 10 s, playing, when it reached B (B-time 0).
    b.handle(0, arec(A, v(0, 5), &intent(4, 10, 5 * S)));
    // No pong ever comes. B gets the claim at 1 s: it goes on from 11 s, playing, at once
    // (it used to rewind to 10 s and pause).
    let acts = b.handle(S, acoord(1, B));
    let w = playback_writes(&acts);
    assert_eq!(w.len(), 1, "{acts:?}");
    assert!((w[0].position_ms as i64 - 11_000).abs() < 30, "{}", w[0].position_ms);
    assert_eq!((w[0].paused, w[0].film), (false, 1));
}

#[test]
fn a_new_arbiter_with_only_a_snapshot_waits_then_holds_the_film_paused_where_it_was() {
    let mut b = arbiter(B, ArbFaults::default());
    b.handle(0, acoord(0, A));
    // The record came in the first snapshot (before Synced): it may be old, so no projection.
    b.handle(0, arec(A, v(0, 5), &intent(4, 10, 5 * S)));
    b.handle(0, ArbEvent::Synced);
    let mut early = b.handle(S, acoord(1, B));
    early.extend(b.handle(S + 2_900_000, ArbEvent::Tick));
    assert!(writes(&early).is_empty(), "wrote before the clock wait: {early:?}");
    let acts = b.handle(S + 3_100_000, ArbEvent::Tick);
    let w = playback_writes(&acts);
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].position_ms, w[0].paused, w[0].film), (10_000, true, 1));
}

// ---------------------------------------------------------------------------------
// Found by the independent review of 728753d
// ---------------------------------------------------------------------------------

#[test]
fn a_restarted_requester_whose_ids_are_behind_is_not_ignored() {
    let mut a = authority_with_record(ArbFaults::default());
    // The old process got to id 9.
    let acts = a.handle(2 * S, amsg(B, request(&a, 9, paused(true))));
    commit(&mut a, 2 * S, acts);
    // The new process starts at 1: the arbiter says stale and names its last id ...
    let acts = a.handle(3 * S, amsg(B, request(&a, 1, paused(false))));
    assert_eq!(reply_of(&acts), (1, ReplyStatus::Stale, 9));
    // ... and a requester that gets that answer re-sends with a higher id, once.
    let mut b = follower_with_record(Faults::default());
    let acts = b.handle(S, Event::Command(UserCommand::Pause));
    let (req_id, _) = req_of(&sends(&acts)[0].2);
    let acts = b.handle(S + 1, Event::Message { from: k(A), payload: Control::Reply { req_id, status: ReplyStatus::Stale, rev: 9 }.encode() });
    assert!(b.view(S + 1).request_pending, "dropped on Stale");
    let s = sends(&acts);
    assert_eq!(s.len(), 1);
    let (again, body) = req_of(&s[0].2);
    assert!(again > 9, "{again}");
    assert_eq!(body.paused, Some(true));
}

#[test]
fn rapid_relative_controls_stack_on_the_pending_request() {
    // No clock yet: the base is the record's own 10 s. The last request on the wire carries
    // 40 s, not 20 s.
    let mut b = follower_with_record(Faults::default());
    let mut last = None;
    for n in 0..3 {
        let acts = b.handle(S + n * 50_000, Event::Command(UserCommand::SeekBy(10.0)));
        if let Some(x) = sends(&acts).pop() {
            last = Some(x.2);
        }
    }
    assert_eq!(req_of(&last.unwrap()).1.seek_ms, Some(40_000));
    // Two toggles inside one round trip cancel out.
    let mut b = follower_with_record(Faults::default());
    b.handle(S, Event::Command(UserCommand::Toggle));
    let acts = b.handle(S + 10_000, Event::Command(UserCommand::Toggle));
    assert_eq!(req_of(&sends(&acts)[0].2).1.paused, Some(false));
}

#[test]
fn hostile_values_neither_panic_nor_freeze_the_room() {
    let mut b = follower_with_record(Faults::default());
    // A revision label at the top of the range is just a label: the next version replaces it.
    b.handle(S, room_rec(A, v(0, 2), &intent(u32::MAX, 10, 5 * S)));
    assert_eq!(b.view(S).rev, Some(u32::MAX));
    b.handle(S, room_rec(A, v(0, 3), &Intent { film: 2, ..intent(1, 10, 5 * S) }));
    assert_eq!((b.view(S).rev, b.view(S).film), (Some(1), Some(2)), "a high revision froze the record");
    // An arbiter that takes over such a record keeps writing below the id limit.
    let mut a = arbiter(A, ArbFaults::default());
    a.handle(0, acoord(0, B));
    a.handle(0, ArbEvent::Synced);
    a.handle(0, arec(B, v(0, 2), &intent(u32::MAX, 10, 5 * S)));
    let mut acts = a.handle(S, acoord(1, A));
    for t in 1..5 {
        acts.extend(a.handle(S + t * S, ArbEvent::Tick));
    }
    let w = playback_writes(&acts);
    assert!(!w.is_empty() && w.iter().all(|i| i.rev < ID_LIMIT), "{:?}", w.iter().map(|i| i.rev).collect::<Vec<_>>());
    // A pong from the writer with absurd timestamps is dropped.
    let acts = b.handle(S + 2_000_000, Event::Tick);
    let ps = pings(&acts);
    assert!(!ps.is_empty(), "{acts:?}");
    let Probe::Ping { id, key, t1_us } = ps[0] else { panic!() };
    let pong = Probe::Pong { id, key, t1_us, t2_us: 1 << 63, t3_us: 1 << 63 };
    b.handle(t1_us + 1000, Event::Datagram { from: k(A), payload: pong.encode() });
    assert_eq!(b.view(t1_us + 1000).clock_offset_us, None);
    // A host clock that steps backwards does not panic (follower or arbiter).
    b.handle(10, Event::Tick);
    a.handle(10, ArbEvent::Tick);
}

#[test]
fn the_record_vanishing_does_not_stop_the_player() {
    // B plays A's record; the record is removed (a new generation, say). The player keeps what it
    // shows until a record says otherwise, and a new record is followed.
    let mut b = machine(B, 20, Faults::default());
    b.handle(0, coord(0, A));
    let acts = b.handle(0, room_rec(A, v(0, 1), &intent(1, 10, 5 * S)));
    let token = load_token(&acts).expect("loaded");
    b.handle(400_000, Event::Player(PlayerReport { token, state: PlayerState::Ready, position_s: 0.0, duration_s: 100.0, paused: true, sample_us: None }));
    let mut all = b.handle(S, Event::PlaybackRemoved);
    for t in 1..20 {
        all.extend(b.handle(S + t * 250_000, Event::Tick));
    }
    assert!(!all.iter().any(|x| matches!(x, Action::Player(PlayerCmd::Stop | PlayerCmd::Load { .. }))), "{all:?}");
    let acts = b.handle(10 * S, room_rec(A, v(0, 2), &Intent { film: 2, source: b"https://x.test/w".to_vec(), ..intent(2, 0, 9 * S) }));
    assert!(load_token(&acts).is_some(), "the next record was not followed");
}

// ---------------------------------------------------------------------------------
// A restarted process with the same member key
// ---------------------------------------------------------------------------------

fn load_body(src: &str) -> Body {
    Body { source: Some((SourceKind::Url, src.as_bytes().to_vec())), ..Default::default() }
}

fn load_cmd(src: &str) -> Event {
    Event::Command(UserCommand::Load { kind: SourceKind::Url, source: src.as_bytes().to_vec() })
}

fn load_sources(acts: &[Action]) -> Vec<Vec<u8>> {
    acts.iter()
        .filter_map(|a| match a {
            Action::Player(PlayerCmd::Load { source, .. }) => Some(source.clone()),
            _ => None,
        })
        .collect()
}

fn unsynced(me: u8) -> Cowatch {
    let (mut a, _) = Cowatch::new(Config::new(k(me), 50), 0);
    a.handle(0, coord(0, A));
    a
}

/// A `Load` given before the snapshot is held and asked for once the view is synced; a restarted
/// arbiter writes above its previous run's record.
#[test]
fn a_load_before_the_snapshot_waits_and_lands_above_the_previous_runs_record() {
    let mut b = unsynced(B);
    let acts = b.handle(10_000, load_cmd("https://x.test/b"));
    assert!(sends(&acts).is_empty() && load_sources(&acts).is_empty(), "held");
    let acts = b.handle(30_000, Event::Synced);
    let s = sends(&acts);
    assert_eq!(s.len(), 1, "{acts:?}");
    assert_eq!(req_of(&s[0].2).1.source, Some((SourceKind::Url, b"https://x.test/b".to_vec())));
    // A's arbiter restarted: the previous run's record (same key, revision 7) is in the snapshot.
    let mut a = arbiter(A, ArbFaults::default());
    a.handle(0, acoord(0, A));
    a.handle(10_000, arec(A, v(0, 7), &intent(7, 30, 0)));
    let key = AuthKey { generation: 1, term: 0, holder: k(A) };
    let early = a.handle(15_000, amsg(B, Control::Request { req_id: 3, key, body: load_body("https://x.test/b") }));
    assert!(writes(&early).is_empty(), "applied before its snapshot");
    let mut acts = a.handle(30_000, ArbEvent::Synced);
    acts = commit(&mut a, 30_000, acts);
    let more = a.handle(40_000, amsg(B, Control::Request { req_id: 3, key, body: load_body("https://x.test/b") }));
    acts.extend(commit(&mut a, 40_000, more));
    let w = playback_writes(&acts);
    assert!(w.iter().all(|i| i.rev > 7), "written below the old run's revision: {:?}", w.iter().map(|i| i.rev).collect::<Vec<_>>());
    assert_eq!(w.last().unwrap().source, b"https://x.test/b".to_vec());
    assert_eq!(a.playback().unwrap().source, b"https://x.test/b".to_vec());
}


/// The arbiter's own older echoes (behind what it has written since) change nothing.
#[test]
fn an_older_echo_of_our_own_record_does_not_win() {
    let mut a = acting(A, ArbFaults::default());
    let acts = a.handle(10_000, amsg(B, request(&a, 1, load_body("https://x.test/b"))));
    let first = playback_writes(&acts)[0].clone();
    commit(&mut a, 10_000, acts);
    let acts = a.handle(20_000, amsg(B, request(&a, 2, paused(true))));
    let second = playback_writes(&acts)[0].clone();
    commit(&mut a, 20_000, acts);
    assert!(second.rev > first.rev);
    // The echo of the first write arrives late.
    let acts = a.handle(25_000, arec(A, v(0, 1), &first));
    assert!(writes(&acts).is_empty(), "our own old echo changed something");
    assert_eq!(a.playback().unwrap().rev, second.rev);
    assert!(a.playback().unwrap().paused);
    // The echo of our newest is taken as it is.
    let acts = a.handle(30_000, arec(A, v(0, 2), &second));
    assert!(writes(&acts).is_empty());
    assert_eq!(a.playback().unwrap(), &second);
}

/// Request ids differ between restarts of the same key.
#[test]
fn request_ids_are_seeded_from_the_start_time() {
    let ids = |since: u64| -> u32 {
        let (mut b, _) = Cowatch::new(Config::new(k(B), since), 0);
        b.handle(0, Event::Synced);
        b.handle(0, coord(0, A));
        let acts = b.handle(S, load_cmd("https://x.test/b"));
        req_of(&sends(&acts)[0].2).0
    };
    assert!(ids(5_000) < ids(65_000));
    assert!(ids(1_800_000_000_000) != ids(1_800_000_060_000));
}

/// A live twin with the same key (a second arbiter process) writes a newer record: it is taken,
/// not restated over, so two twins cannot flip the room back and forth.
#[test]
fn a_live_twins_record_is_not_restated_over() {
    let mut a = acting(A, ArbFaults::default());
    let acts = a.handle(10_000, amsg(B, request(&a, 1, load_body("https://x.test/b"))));
    commit(&mut a, 10_000, acts);
    let mut acts = a.handle(20_000, arec(A, v(0, 9), &intent(9, 30, 5 * S)));
    for t in 1..10 {
        acts.extend(a.handle(20_000 + t * 500_000, ArbEvent::Tick));
    }
    assert!(writes(&acts).is_empty(), "{acts:?}");
    assert_eq!(a.playback().unwrap().rev, 9);
}

/// Before the first snapshots the player is not told to load what the previous run left; then it
/// loads the room's record (a held Load is a request, not a local load).
#[test]
fn the_player_is_not_driven_before_synced() {
    let mut a = unsynced(A);
    let acts = a.handle(10_000, room_rec(A, v(0, 7), &intent(7, 30, 0)));
    assert!(load_sources(&acts).is_empty());
    let acts = a.handle(20_000, load_cmd("https://x.test/b"));
    assert!(load_sources(&acts).is_empty());
    let acts = a.handle(30_000, Event::Synced);
    assert_eq!(load_sources(&acts), vec![b"https://x.test/v".to_vec()]);
    let s = sends(&acts);
    assert_eq!(s.len(), 1);
    assert_eq!(req_of(&s[0].2).1.source, Some((SourceKind::Url, b"https://x.test/b".to_vec())));
}

// ---------------------------------------------------------------------------------
// Reports with a sample time (a host whose frames stall reports a position read earlier)
// ---------------------------------------------------------------------------------

fn sampled(state: PlayerState, pos: f64, paused: bool, sample_us: Option<u64>) -> PlayerReport {
    PlayerReport { token: 1, state, position_s: pos, duration_s: 100.0, paused, sample_us }
}

#[test]
fn a_playing_sample_is_brought_up_to_now() {
    let p = sampled(PlayerState::Ready, 1.0, false, Some(2_000_000));
    // 8 s old: mpv kept playing while the host's frames stalled
    assert!((project_report(p, 10_000_000, 1.0, 0).position_s - 9.0).abs() < 1e-9);
}

#[test]
fn projection_follows_the_commanded_speed() {
    let p = sampled(PlayerState::Ready, 1.0, false, Some(2_000_000));
    assert!((project_report(p, 10_000_000, 1.03, 0).position_s - (1.0 + 8.0 * 1.03)).abs() < 1e-9);
}

#[test]
fn a_paused_buffering_or_seeking_report_is_not_moved() {
    for (state, paused) in [(PlayerState::Ready, true), (PlayerState::Buffering, false), (PlayerState::Seeking, false), (PlayerState::Loading, false)] {
        let p = sampled(state, 5.0, paused, Some(2_000_000));
        assert_eq!(project_report(p, 10_000_000, 1.0, 0).position_s, 5.0, "{state:?} paused={paused}");
    }
}

#[test]
fn a_sample_from_before_a_seek_is_never_carried_across_it() {
    let before = sampled(PlayerState::Ready, 5.0, false, Some(2_000_000));
    assert_eq!(project_report(before, 10_000_000, 1.0, 6_000_000).position_s, 5.0);
    assert_eq!(project_report(before, 10_000_000, 1.0, 2_000_000).position_s, 5.0, "at the command time counts as before");
    let after = sampled(PlayerState::Ready, 20.0, false, Some(7_000_000));
    assert!((project_report(after, 10_000_000, 1.0, 6_000_000).position_s - 23.0).abs() < 1e-9);
}

#[test]
fn projection_stops_at_the_longest_age_and_unstamped_reports_are_as_they_were() {
    let old = sampled(PlayerState::Ready, 1.0, false, Some(1));
    let moved = project_report(old, 1_000_000_000, 1.0, 0).position_s;
    assert!((moved - (1.0 + PROJECT_MAX_AGE_US as f64 / 1e6)).abs() < 1e-9, "{moved}");
    let none = sampled(PlayerState::Ready, 1.0, false, None);
    assert_eq!(project_report(none, 1_000_000_000, 1.0, 0).position_s, 1.0);
}

/// One exchange of the playing member A, `behind` s behind the room: the seek it issues, then the
/// reports a host with `frame` us between frames sends while mpv takes `took` s to land (a
/// Seeking report one frame after the command, a Ready report one frame later, the sample
/// saying where the player was when read). Returns every seek the machine issued, as the time
/// it was issued and where it aimed.
fn one_seek(a: &mut Cowatch, token: u32, t: u64, play_at: u64, behind: f64, frame: u64, took: f64) -> Vec<(u64, f64)> {
    let feed = |a: &mut Cowatch, at: u64, ev: Event| -> Vec<(u64, f64)> {
        a.handle(at, ev)
            .into_iter()
            .filter_map(|x| if let Action::Player(PlayerCmd::Seek(to)) = x { Some((at, to)) } else { None })
            .collect()
    };
    let now_pos = (t - play_at) as f64 / 1e6;
    let mut seeks = feed(a, t, Event::Player(sampled_tok(token, PlayerState::Ready, (now_pos - behind).max(0.0), false, Some(t))));
    seeks.extend(feed(a, t + 100_000, Event::Tick));
    let to = seeks.first().expect("a seek").1;
    let mut u = t + frame;
    seeks.extend(feed(a, u, Event::Player(sampled_tok(token, PlayerState::Seeking, to, false, Some(u)))));
    u += frame;
    let played = ((u - t) as f64 / 1e6 - took).max(0.0);
    seeks.extend(feed(a, u, Event::Player(sampled_tok(token, PlayerState::Ready, to + played, false, Some(u)))));
    seeks.extend(feed(a, u + 100_000, Event::Tick));
    seeks
}

fn sampled_tok(token: u32, state: PlayerState, pos: f64, paused: bool, sample_us: Option<u64>) -> PlayerReport {
    PlayerReport { token, ..sampled(state, pos, paused, sample_us) }
}

/// A plays its own arbiter's record, which says: playing from 0 at `play_at`.
fn playing_alone_from(play_at: u64) -> (Cowatch, u32) {
    let (mut a, token) = playing_alone(Faults::default());
    let rec = Intent { rev: 2, paused: false, position_ms: 0, ref_us: play_at, duration_ms: 0, ..intent(2, 0, play_at) };
    a.handle(play_at, room_rec(A, v(0, 2), &rec));
    (a, token)
}

#[test]
fn the_learned_seek_lead_is_how_long_mpv_took_not_how_often_the_host_looked() {
    // mpv lands in 0.2 s; the host's frames are 1 s or 2 s apart (a 1 fps or stalled window).
    // The first seeks have little learned yet (the lead moves halfway to what was measured each
    // time) and may need a correction; from the fourth on each exchange is one seek aimed 0.1-0.2 s
    // ahead of the room, not a frame period.
    for frame in [1_000_000u64, 2_000_000] {
        let play_at = S + 1_000_000;
        let (mut a, token) = playing_alone_from(play_at);
        let mut t = play_at + 10_000_000;
        let mut base = None;
        let mut leads = vec![];
        for i in 0..7 {
            let seeks = one_seek(&mut a, token, t, play_at, 3.0, frame, 0.2);
            let (at0, to0) = seeks[0];
            let b = *base.get_or_insert(to0 - (at0 - play_at) as f64 / 1e6); // the first aims with no lead
            if i > 0 {
                if i >= 4 {
                    assert_eq!(seeks.len(), 1, "frame {frame}, exchange {i}: {seeks:?}");
                }
                leads.push(to0 - (at0 - play_at) as f64 / 1e6 - b);
            }
            t += 10_000_000;
        }
        assert!(leads.iter().all(|l| *l > -0.05 && *l < 0.3), "frame {frame}: leads {leads:?}");
    }
}

#[test]
fn red_a_report_without_a_sample_teaches_the_frame_period_as_the_seek_time() {
    let play_at = S + 1_000_000;
    let (mut a, token) = playing_alone_from(play_at);
    let mut t = play_at + 10_000_000;
    let mut extra = 0;
    for _ in 0..5 {
        // the same exchange, but the host gives no sample times
        let mut seeks = 0;
        let mut feed = |a: &mut Cowatch, at: u64, ev: Event| -> Option<f64> {
            let mut to = None;
            for x in a.handle(at, ev) {
                if let Action::Player(PlayerCmd::Seek(v)) = x {
                    seeks += 1;
                    to = Some(v);
                }
            }
            to
        };
        let now_pos = (t - play_at) as f64 / 1e6;
        let to = feed(&mut a, t, Event::Player(sampled_tok(token, PlayerState::Ready, now_pos - 3.0, false, None)))
            .or(feed(&mut a, t + 100_000, Event::Tick))
            .expect("a seek");
        feed(&mut a, t + 1_000_000, Event::Player(sampled_tok(token, PlayerState::Seeking, to, false, None)));
        feed(&mut a, t + 2_000_000, Event::Player(sampled_tok(token, PlayerState::Ready, to + 1.8, false, None)));
        feed(&mut a, t + 2_100_000, Event::Tick);
        extra += seeks - 1;
        t += 10_000_000;
    }
    assert!(extra >= 3, "without samples the lead grows to the frame period and the landing is overshot: {extra} extra seeks");
}

#[test]
fn noting_a_report_decides_nothing_and_is_seen_by_the_next_event() {
    // After a stall the fresh report goes in first; a decision on it alone would be made against
    // the room as it was before the queued events, and seek the wrong way.
    let play_at = S + 1_000_000;
    let (mut a, token) = playing_alone_from(play_at);
    let t = play_at + 20_000_000;
    let behind = sampled_tok(token, PlayerState::Ready, 1.0, false, Some(t));
    assert!(a.note_player(t, behind), "an ordinary report is only noted");
    // the tick that follows decides, with that report in hand
    let seeks = a.handle(t + 100_000, Event::Tick).into_iter().filter(|x| matches!(x, Action::Player(PlayerCmd::Seek(_)))).count();
    assert_eq!(seeks, 1);
    // Ended needs actions: it goes through the ordinary path
    let ended = sampled_tok(token, PlayerState::Ended, 1.0, false, Some(t));
    assert!(!a.note_player(t, ended));
}
