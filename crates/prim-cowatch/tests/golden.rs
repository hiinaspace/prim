//! Golden vectors for the wire formats. Each vector is assembled by hand from the layout
//! documented in `wire.rs`, not by calling `encode`, so a change to the layout fails here.
use prim_cowatch::wire::*;

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}
const HOLDER: [u8; 32] = [0xab; 32];
// generation 1, term 2 (u32 LE each), then the 32-byte holder key.
fn key_bytes() -> Vec<u8> {
    cat(&[&[1, 0, 0, 0], &[2, 0, 0, 0], &HOLDER])
}
fn key() -> AuthKey {
    AuthKey {
        generation: 1,
        term: 2,
        holder: HOLDER,
    }
}

#[test]
fn channel_numbers_are_fixed() {
    assert_eq!((CH_CONTROL, CH_PROBE, CH_ARBITER), (101, 102, 103));
    assert_eq!((NAME_PLAYBACK, NAME_SEEN), ("playback", "cowseen"));
}

fn intent_body() -> Vec<u8> {
    cat(&[
        &[3, 0, 0, 0],                      // rev
        &[0b01],                            // flags: paused
        &[0xe8, 0x03],                      // rate 1000
        &[0x90, 0x5f, 1, 0, 0, 0, 0, 0],    // 90_000 = 0x015f90
        &[0x40, 0x4b, 0x4c, 0, 0, 0, 0, 0], // 5_000_000 = 0x4c4b40
        &[0x80, 0xee, 0x36, 0, 0, 0, 0, 0], // 3_600_000 = 0x36ee80
        &[1],                               // kind url
        &[2, 0, b'a', b'b'],                // source, u16 length
    ])
}

fn intent(film: u64) -> Intent {
    Intent {
        rev: 3,
        paused: true,
        live: false,
        rate_milli: 1000,
        position_ms: 90_000,
        ref_us: 5_000_000,
        duration_ms: 3_600_000,
        kind: SourceKind::Url,
        source: b"ab".to_vec(),
        film,
        acks: Vec::new(),
        healed: false,
    }
}

#[test]
fn intent_v2() {
    let i = intent(0x0102_0304_0506_0708);
    let want = cat(&[
        &[2], // version
        &intent_body(),
        &[8, 7, 6, 5, 4, 3, 2, 1], // film, u64
        &[0],                      // n_acks
    ]);
    assert_eq!(i.encode(), want);
    assert_eq!(Intent::decode(&want).unwrap(), i);
}

#[test]
fn intent_v2_acks() {
    let mut i = intent(1);
    i.ack([7; 32], 0x0102_0304);
    i.ack([9; 32], 5);
    i.ack([7; 32], 0x0102_0305); // replaces 7's entry and moves it last
    let want = cat(&[
        &[2],
        &intent_body(),
        &[1, 0, 0, 0, 0, 0, 0, 0],
        &[2],
        &[9; 32], &[5, 0, 0, 0],
        &[7; 32], &[5, 3, 2, 1],
    ]);
    assert_eq!(i.encode(), want);
    assert_eq!(Intent::decode(&want).unwrap(), i);
    assert_eq!(i.last_applied(&[7; 32]), Some(0x0102_0305));
    // Strict: an id at the ceiling, a repeated sender, more than 12, a short table.
    let mut b = want.clone();
    let n = b.len();
    b[n - 1] = 0x80;
    assert!(Intent::decode(&b).is_err(), "id at the ceiling");
    let mut b = want.clone();
    let at = b.len() - 36;
    b[at..at + 32].copy_from_slice(&[9; 32]);
    assert!(Intent::decode(&b).is_err(), "repeated sender");
    let mut b = want.clone();
    let at = b.len() - 73;
    b[at] = 13;
    assert!(Intent::decode(&b).is_err(), "more than 12");
    assert!(Intent::decode(&want[..want.len() - 1]).is_err(), "short");
    for k in 0..20u8 {
        i.ack([k; 32], k as u32);
    }
    assert_eq!(i.acks.len(), 12, "the oldest senders are forgotten");
}

#[test]
fn intent_v1_still_decodes_with_film_zero() {
    let v1 = cat(&[&[1], &intent_body()]);
    assert_eq!(Intent::decode(&v1).unwrap(), intent(0));
    // A version-1 record with the film appended is not version 1.
    let mut long = v1.clone();
    long.extend_from_slice(&[0; 8]);
    assert_eq!(Intent::decode(&long), Err(DecodeError::Trailing));
    // ... and a version-2 record without it is short.
    let mut short = v1.clone();
    short[0] = 2;
    assert_eq!(Intent::decode(&short), Err(DecodeError::Short));
}

fn seen() -> Seen {
    Seen {
        film: 0x1122_3344_5566_7788,
        playback: Ver { generation: 1, term: 2, seq: 3 },
        queue: Ver { generation: 1, term: 2, seq: 0x0405 },
        state: SeenState::Ended,
        duration_ms: 10_000,
    }
}

fn seen_bytes() -> Vec<u8> {
    cat(&[
        &[1],                                              // version
        &[0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11], // film
        &[1, 0, 0, 0], &[2, 0, 0, 0], &[3, 0, 0, 0, 0, 0, 0, 0], // playback (g, t, seq)
        &[1, 0, 0, 0], &[2, 0, 0, 0], &[5, 4, 0, 0, 0, 0, 0, 0], // queue (g, t, seq)
        &[3],                                              // state: ended
        &[0x10, 0x27, 0, 0, 0, 0, 0, 0],                   // duration 10_000
    ])
}

#[test]
fn seen_v1() {
    let want = seen_bytes();
    assert_eq!(want.len(), 50);
    assert_eq!(seen().encode(), want);
    assert_eq!(Seen::decode(&want).unwrap(), seen());
    for (code, st) in [(0, SeenState::Idle), (1, SeenState::Loading), (2, SeenState::Showing), (3, SeenState::Ended), (4, SeenState::Failed)] {
        let mut b = want.clone();
        b[41] = code;
        assert_eq!(Seen::decode(&b).unwrap().state, st);
    }
}

#[test]
fn seen_decoder_is_strict() {
    let good = seen_bytes();
    for n in 0..good.len() {
        assert!(Seen::decode(&good[..n]).is_err(), "prefix {n}");
    }
    let mut t = good.clone();
    t.push(0);
    assert_eq!(Seen::decode(&t), Err(DecodeError::Trailing));
    let mut v = good.clone();
    v[0] = 2;
    assert_eq!(Seen::decode(&v), Err(DecodeError::Version));
    let mut s = good.clone();
    s[41] = 5;
    assert!(Seen::decode(&s).is_err(), "unknown state");
}

#[test]
fn control_request_v1() {
    // seek to 2 s, pause, and a source: every field present.
    let c = Control::Request {
        req_id: 0x0102_0304,
        key: key(),
        body: Body {
            source: Some((SourceKind::File, b"x".to_vec())),
            paused: Some(true),
            seek_ms: Some(2000),
        },
    };
    let want = cat(&[
        &[0x11],       // version 1, kind 1
        &[4, 3, 2, 1], // req_id
        &key_bytes(),
        &[0b1111], // flags: source | has-paused | paused | has-seek
        &[0xd0, 0x07, 0, 0, 0, 0, 0, 0],
        &[2, 1, 0, b'x'], // kind file, u16 length, bytes
    ]);
    assert_eq!(c.encode(), want);
    assert_eq!(Control::decode(&want).unwrap(), c);
    // Only "resume": has-paused set, paused clear.
    let c = Control::Request {
        req_id: 1,
        key: key(),
        body: Body {
            paused: Some(false),
            ..Default::default()
        },
    };
    let want = cat(&[&[0x11], &[1, 0, 0, 0], &key_bytes(), &[0b10]]);
    assert_eq!(c.encode(), want);
    assert_eq!(Control::decode(&want).unwrap(), c);
}

#[test]
fn control_reply_v1() {
    let c = Control::Reply {
        req_id: 9,
        status: ReplyStatus::Stale,
        rev: 0x0a0b,
    };
    let want = cat(&[&[0x12], &[9, 0, 0, 0], &[3], &[0x0b, 0x0a, 0, 0]]);
    assert_eq!(c.encode(), want);
    assert_eq!(Control::decode(&want).unwrap(), c);
}

#[test]
fn probe_v1() {
    let ping = Probe::Ping {
        id: 7,
        key: key(),
        t1_us: 0x0102,
    };
    let want = cat(&[
        &[0x11],
        &[7, 0, 0, 0],
        &key_bytes(),
        &[2, 1, 0, 0, 0, 0, 0, 0],
    ]);
    assert_eq!(ping.encode(), want);
    assert_eq!(Probe::decode(&want).unwrap(), ping);
    let pong = Probe::Pong {
        id: 7,
        key: key(),
        t1_us: 1,
        t2_us: 2,
        t3_us: 3,
    };
    let want = cat(&[
        &[0x12],
        &[7, 0, 0, 0],
        &key_bytes(),
        &[1, 0, 0, 0, 0, 0, 0, 0],
        &[2, 0, 0, 0, 0, 0, 0, 0],
        &[3, 0, 0, 0, 0, 0, 0, 0],
    ]);
    assert_eq!(pong.encode(), want);
    assert_eq!(Probe::decode(&want).unwrap(), pong);
}

#[test]
fn decoders_are_strict() {
    let good = Control::Reply {
        req_id: 1,
        status: ReplyStatus::Applied,
        rev: 1,
    }
    .encode();
    // Every truncation fails; trailing bytes fail; a future version and unknown kinds fail.
    for n in 0..good.len() {
        assert!(Control::decode(&good[..n]).is_err(), "prefix {n}");
    }
    let mut t = good.clone();
    t.push(0);
    assert_eq!(Control::decode(&t), Err(DecodeError::Trailing));
    let mut v = good.clone();
    v[0] = 0x22;
    assert_eq!(Control::decode(&v), Err(DecodeError::Version));
    let mut k = good.clone();
    k[0] = 0x1f;
    assert_eq!(Control::decode(&k), Err(DecodeError::Kind));
    let mut s = good.clone();
    s[5] = 9;
    assert!(Control::decode(&s).is_err());
    // Intent: bad version, reserved flag bits, zero rate, kind/source mismatch.
    let i = Intent {
        rev: 1,
        paused: false,
        live: false,
        rate_milli: 1000,
        position_ms: 0,
        ref_us: 0,
        duration_ms: 0,
        kind: SourceKind::None,
        source: vec![],
        film: 0,
        acks: Vec::new(),
        healed: false,
    }
    .encode();
    assert!(Intent::decode(&i).is_ok());
    for v in [0u8, 3] {
        let mut b = i.clone();
        b[0] = v;
        assert_eq!(Intent::decode(&b), Err(DecodeError::Version), "version {v}");
    }
    let mut b = i.clone();
    b[5] = 8;
    assert!(Intent::decode(&b).is_err());
    let mut b = i.clone();
    b[6] = 0;
    b[7] = 0;
    assert!(Intent::decode(&b).is_err(), "zero rate");
    let mut b = i.clone();
    // version 1, rev 4, flags 1, rate 2, position 8, ref 8, duration 8: the kind is byte 32.
    b[32] = 1; // kind url with an empty source
    assert_eq!(Intent::decode(&b), Err(DecodeError::Field("source/kind")));
    for n in 0..i.len() {
        assert!(Intent::decode(&i[..n]).is_err(), "intent prefix {n}");
    }
    // A paused flag without "has paused" is not a request.
    let r = cat(&[&[0x11], &[1, 0, 0, 0], &key_bytes(), &[0b100]]);
    assert!(Control::decode(&r).is_err());
}

#[test]
fn control_request_for_v1() {
    // Kind 5: a seek made against the film tagged 0x0a0b0c0d.
    let c = Control::RequestFor {
        req_id: 2,
        key: key(),
        tag: 0x0a0b_0c0d,
        body: Body { seek_ms: Some(1000), ..Default::default() },
    };
    let want = cat(&[
        &[0x15],
        &[2, 0, 0, 0],
        &key_bytes(),
        &[0x0d, 0x0c, 0x0b, 0x0a],
        &[0b1000],
        &[0xe8, 0x03, 0, 0, 0, 0, 0, 0],
    ]);
    assert_eq!(c.encode(), want);
    assert_eq!(Control::decode(&want).unwrap(), c);
    // A tagged request never carries a source (a load names its own film).
    let mut load = cat(&[&[0x15], &[2, 0, 0, 0], &key_bytes(), &[0, 0, 0, 0], &[0b0001]]);
    load.extend_from_slice(&[1, 1, 0, b'x']);
    assert_eq!(Control::decode(&load), Err(DecodeError::Field("tagged load")));
}

#[test]
fn intent_v2_healed_flag() {
    // Flag bit 2: the write that switched the room to the film most members watched before a heal.
    let i = Intent { healed: true, ..intent(0x0102_0304_0506_0708) };
    let mut body = intent_body();
    body[4] = 0b101; // flags: paused | healed
    let want = cat(&[&[2], &body, &[8, 7, 6, 5, 4, 3, 2, 1], &[0]]);
    assert_eq!(i.encode(), want);
    assert_eq!(Intent::decode(&want).unwrap(), i);
    // A version-1 record has no such flag.
    let v1 = cat(&[&[1], &body]);
    assert_eq!(Intent::decode(&v1), Err(DecodeError::Field("flags")));
}

#[test]
fn control_branch_v1() {
    // Kind 6, arbiter to arbiter: the overtaken claim, its film record, the members watching it.
    let film = intent(7).encode();
    let m1 = [0x11; 32];
    let m2 = [0x22; 32];
    let c = Control::Branch { key: key(), film: film.clone(), members: vec![m1, m2] };
    let len = (film.len() as u16).to_le_bytes();
    let want = cat(&[&[0x16], &key_bytes(), &len, &film, &[2], &m1, &m2]);
    assert_eq!(c.encode(), want);
    assert_eq!(Control::decode(&want).unwrap(), c);
    assert_eq!(message_channel(&want), CH_ARBITER);
    assert_eq!(message_channel(&Control::Reply { req_id: 1, status: ReplyStatus::Applied, rev: 0 }.encode()), CH_CONTROL);
    for n in 0..want.len() {
        assert!(Control::decode(&want[..n]).is_err(), "branch prefix {n}");
    }
    let mut long = want.clone();
    long.push(0);
    assert!(Control::decode(&long).is_err(), "trailing byte");
    let mut many = cat(&[&[0x16], &key_bytes(), &len, &film, &[(MAX_BRANCH_MEMBERS + 1) as u8]]);
    for _ in 0..=MAX_BRANCH_MEMBERS {
        many.extend_from_slice(&m1);
    }
    assert_eq!(Control::decode(&many), Err(DecodeError::Field("members")));
}
