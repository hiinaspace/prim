//! Wire formats (version 1). Integers are little-endian and fixed width, decoders are
//! strict (exact lengths, reserved bits zero, unknown kinds rejected), like
//! `docs/room/CONTRACTS.md` section 0.
//!
//! | what | where |
//! |---|---|
//! | intent record (v2) | durable state `room/playback`, written only by the coordinator's arbiter |
//! | what a member sees | durable state `member/<me>/cowseen` ([`Seen`]) |
//! | requests, and probes to the arbiter | app channel [`CH_ARBITER`] |
//! | replies | app message channel [`CH_CONTROL`] (reliable) |
//! | probe answers to players | app datagram channel [`CH_PROBE`] |

use crate::queue::{QueueOp, Refusal};

pub type Key = [u8; 32];

/// App message channel carrying requests and replies. (Room chat uses 100.)
pub const CH_CONTROL: u16 = 101;
/// App datagram channel carrying clock probes.
pub const CH_PROBE: u16 = 102;
/// The arbiter's channel (2026-12-23): requests and clock pings to the coordinator's arbiter, and
/// the probes arbiters trade among themselves. Players send here and listen on [`CH_CONTROL`] and
/// [`CH_PROBE`]. A send that comes back `NoChannel` means the coordinator runs no arbiter: no one
/// orders the room's film, and the client says so.
pub const CH_ARBITER: u16 = 103;

pub const NAME_PLAYBACK: &str = "playback";
/// `member/<me>/cowseen`: what this member's player shows ([`Seen`]).
pub const NAME_SEEN: &str = "cowseen";

/// Longest source string. A durable record may hold 4096 B; the rest is header.
pub const MAX_SOURCE: usize = 3000;
const VER: u8 = 1;
/// The intent record's current version: version 1 plus `film` (2026-12-23). Version 1 still decodes (film 0).
const INTENT_VER: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Short,
    Trailing,
    Version,
    Kind,
    Field(&'static str),
}

struct R<'a>(&'a [u8]);
impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.0.len() < n {
            return Err(DecodeError::Short);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn key(&mut self) -> Result<Key, DecodeError> {
        Ok(self.take(32)?.try_into().unwrap())
    }
    fn bytes16(&mut self) -> Result<Vec<u8>, DecodeError> {
        let n = self.u16()? as usize;
        if n > MAX_SOURCE {
            return Err(DecodeError::Field("source length"));
        }
        Ok(self.take(n)?.to_vec())
    }
    fn end(&self) -> Result<(), DecodeError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::Trailing)
        }
    }
}

fn put_bytes16(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u16).to_le_bytes());
    out.extend_from_slice(b);
}

/// What the source string means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SourceKind {
    None = 0,
    Url = 1,
    /// A file name every member must have locally (no transfer in this crate).
    File = 2,
}

/// The coordinator epoch plus holder: the key every request, estimate and probe carries
/// (CONTRACTS.md section 2: "apps key on (generation, term, holder)").
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct AuthKey {
    pub generation: u32,
    pub term: u32,
    pub holder: Key,
}

impl AuthKey {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&self.term.to_le_bytes());
        out.extend_from_slice(&self.holder);
    }
    fn get(r: &mut R) -> Result<Self, DecodeError> {
        Ok(Self {
            generation: r.u32()?,
            term: r.u32()?,
            holder: r.key()?,
        })
    }
}

// ---------------------------------------------------------------------------
// Intent record
// ---------------------------------------------------------------------------

/// The durable playback intent. The position at `ref_us` is `position_ms`; the
/// reference time is in the *writer's* cowatch clock (microseconds, any origin).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    /// Revision, strictly increasing across writers: a new writer starts above the
    /// highest it has seen.
    pub rev: u32,
    pub paused: bool,
    /// Live source: no seeking and no sync, everyone follows the live edge.
    pub live: bool,
    /// Playback rate in thousandths (1000 = 1.0).
    pub rate_milli: u16,
    pub position_ms: u64,
    pub ref_us: u64,
    /// 0 when unknown.
    pub duration_ms: u64,
    pub kind: SourceKind,
    pub source: Vec<u8>,
    /// Which playing of a film this is: a fresh id per load, chosen by the coordinator that wrote the
    /// load (0: none, or a version-1 record). Members report the end of a film by this id, so a
    /// late or repeated report, or one about the same link played again, never ends the wrong one.
    pub film: u64,
    /// The last playback request id the arbiters applied from each recent sender, oldest first
    /// (at most [`crate::queue::MAX_ACKS`]). Carried by every rewrite, so a retry that crosses a
    /// coordinator change is answered "applied" by the next arbiter instead of applied again
    /// (version 2 only; empty for version 1).
    pub acks: Vec<(Key, u32)>,
    /// This write switched the room to the film most members watched before a heal (policy (d)):
    /// a member whose film it replaces is told. Flag bit 2; only on that one write.
    pub healed: bool,
}

impl Intent {
    /// Note that `req_id` from `sender` is applied (replacing its earlier entry; the oldest of
    /// more than [`crate::queue::MAX_ACKS`] senders is forgotten).
    pub fn ack(&mut self, sender: Key, req_id: u32) {
        self.acks.retain(|a| a.0 != sender);
        self.acks.push((sender, req_id));
        while self.acks.len() > crate::queue::MAX_ACKS {
            self.acks.remove(0);
        }
    }

    pub fn last_applied(&self, sender: &Key) -> Option<u32> {
        self.acks.iter().find(|a| a.0 == *sender).map(|a| a.1)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut o = vec![INTENT_VER];
        o.extend_from_slice(&self.rev.to_le_bytes());
        o.push(self.paused as u8 | (self.live as u8) << 1 | (self.healed as u8) << 2);
        o.extend_from_slice(&self.rate_milli.to_le_bytes());
        o.extend_from_slice(&self.position_ms.to_le_bytes());
        o.extend_from_slice(&self.ref_us.to_le_bytes());
        o.extend_from_slice(&self.duration_ms.to_le_bytes());
        o.push(self.kind as u8);
        put_bytes16(&mut o, &self.source);
        o.extend_from_slice(&self.film.to_le_bytes());
        o.push(self.acks.len() as u8);
        for (k, id) in &self.acks {
            o.extend_from_slice(k);
            o.extend_from_slice(&id.to_le_bytes());
        }
        o
    }

    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = R(b);
        let ver = r.u8()?;
        if ver != VER && ver != INTENT_VER {
            return Err(DecodeError::Version);
        }
        let rev = r.u32()?;
        let flags = r.u8()?;
        if flags & !7 != 0 || (ver != INTENT_VER && flags & 4 != 0) {
            return Err(DecodeError::Field("flags"));
        }
        let rate_milli = r.u16()?;
        if rate_milli == 0 || rate_milli > 4000 {
            return Err(DecodeError::Field("rate"));
        }
        let position_ms = r.u64()?;
        let ref_us = r.u64()?;
        let duration_ms = r.u64()?;
        let kind = match r.u8()? {
            0 => SourceKind::None,
            1 => SourceKind::Url,
            2 => SourceKind::File,
            _ => return Err(DecodeError::Field("source kind")),
        };
        let source = r.bytes16()?;
        let film = if ver == INTENT_VER { r.u64()? } else { 0 };
        let mut acks: Vec<(Key, u32)> = Vec::new();
        if ver == INTENT_VER {
            let n = r.u8()? as usize;
            if n > crate::queue::MAX_ACKS {
                return Err(DecodeError::Field("acks"));
            }
            for _ in 0..n {
                let k = r.key()?;
                let id = r.u32()?;
                if id >= crate::queue::ID_LIMIT || acks.iter().any(|a| a.0 == k) {
                    return Err(DecodeError::Field("acks"));
                }
                acks.push((k, id));
            }
        }
        r.end()?;
        if (kind == SourceKind::None) != source.is_empty() {
            return Err(DecodeError::Field("source/kind"));
        }
        Ok(Self {
            film,
            acks,
            rev,
            paused: flags & 1 != 0,
            live: flags & 2 != 0,
            healed: flags & 4 != 0,
            rate_milli,
            position_ms,
            ref_us,
            duration_ms,
            kind,
            source,
        })
    }
}

// ---------------------------------------------------------------------------
// What a member sees (`member/<me>/cowseen`)
// ---------------------------------------------------------------------------

/// A room record's version as the daemon delivered it: `(generation, term, seq)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ver {
    pub generation: u32,
    pub term: u32,
    pub seq: u64,
}

impl Ver {
    /// The coordinator epoch that wrote it.
    pub fn epoch(&self) -> (u32, u32) {
        (self.generation, self.term)
    }
}

/// What this member's player shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SeenState {
    /// No player here (a member that only listens), or nothing loaded.
    Idle = 0,
    Loading = 1,
    /// Showing the room's film (playing or paused, following the record).
    Showing = 2,
    /// The film ended cleanly here.
    Ended = 3,
    /// This player gave up on the film (reloads used up).
    Failed = 4,
}

/// `member/<me>/cowseen` (presence-bound, written on change): the room records this member's player
/// follows and what it shows. The coordinator's arbiter reads it for ends of films; every client
/// reads it to tell people when someone sees something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub film: u64,
    /// The `room/playback` version applied (all zero: none).
    pub playback: Ver,
    /// The `room/queue` version applied (all zero: none).
    pub queue: Ver,
    pub state: SeenState,
    /// What this player found the film's duration to be (0 unknown).
    pub duration_ms: u64,
}

impl Seen {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = vec![VER];
        o.extend_from_slice(&self.film.to_le_bytes());
        for v in [self.playback, self.queue] {
            o.extend_from_slice(&v.generation.to_le_bytes());
            o.extend_from_slice(&v.term.to_le_bytes());
            o.extend_from_slice(&v.seq.to_le_bytes());
        }
        o.push(self.state as u8);
        o.extend_from_slice(&self.duration_ms.to_le_bytes());
        o
    }

    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = R(b);
        if r.u8()? != VER {
            return Err(DecodeError::Version);
        }
        let film = r.u64()?;
        let mut ver = || -> Result<Ver, DecodeError> { Ok(Ver { generation: r.u32()?, term: r.u32()?, seq: r.u64()? }) };
        let playback = ver()?;
        let queue = ver()?;
        let state = match r.u8()? {
            0 => SeenState::Idle,
            1 => SeenState::Loading,
            2 => SeenState::Showing,
            3 => SeenState::Ended,
            4 => SeenState::Failed,
            _ => return Err(DecodeError::Field("seen state")),
        };
        let duration_ms = r.u64()?;
        r.end()?;
        Ok(Self { film, playback, queue, state, duration_ms })
    }
}

// ---------------------------------------------------------------------------
// Control channel (reliable messages)
// ---------------------------------------------------------------------------

/// What a request asks for. Absolute, never relative, so a retry is idempotent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Body {
    /// Load this source (and start at `seek_ms`, default 0, playing unless `paused`).
    pub source: Option<(SourceKind, Vec<u8>)>,
    pub paused: Option<bool>,
    pub seek_ms: Option<u64>,
}

impl Body {
    pub fn is_empty(&self) -> bool {
        self.source.is_none() && self.paused.is_none() && self.seek_ms.is_none()
    }
    /// A later body overrides fields of an earlier one; a new source discards an
    /// earlier seek (it belonged to the previous media).
    pub fn merge(&mut self, later: Body) {
        if later.source.is_some() {
            self.source = later.source;
            self.paused = None;
            self.seek_ms = None;
        }
        if later.paused.is_some() {
            self.paused = later.paused;
        }
        if later.seek_ms.is_some() {
            self.seek_ms = later.seek_ms;
        }
    }
}

/// A short name for a film, to say which one a seek or pause was meant for (FNV-1a).
pub fn source_tag(kind: SourceKind, source: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5 ^ kind as u32;
    for b in source {
        h = (h ^ *b as u32).wrapping_mul(0x0100_0193);
    }
    h
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ReplyStatus {
    Applied = 0,
    /// The receiver is not the authority the request named.
    WrongAuthority = 1,
    BadRequest = 2,
    /// `req_id` is older than one already applied from this sender.
    Stale = 3,
}

/// The answer to a queue request. The first four values are [`ReplyStatus`]'s; 4..=8 are a
/// [`crate::queue::Refusal`] (the queue is untouched).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueStatus {
    Applied,
    WrongAuthority,
    BadRequest,
    /// `req_id` is not above the last applied from this sender; `rev` carries that one.
    Stale,
    Refused(Refusal),
    /// The record in the room is of a newer version than this authority reads; it changed nothing.
    Newer,
}

impl QueueStatus {
    pub fn code(self) -> u8 {
        match self {
            QueueStatus::Applied => 0,
            QueueStatus::WrongAuthority => 1,
            QueueStatus::BadRequest => 2,
            QueueStatus::Stale => 3,
            QueueStatus::Refused(r) => r as u8,
            QueueStatus::Newer => 9,
        }
    }
    pub fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            0 => QueueStatus::Applied,
            1 => QueueStatus::WrongAuthority,
            2 => QueueStatus::BadRequest,
            3 => QueueStatus::Stale,
            4 => QueueStatus::Refused(Refusal::Full),
            5 => QueueStatus::Refused(Refusal::TooLarge),
            6 => QueueStatus::Refused(Refusal::BadLink),
            7 => QueueStatus::Refused(Refusal::NoSuchEntry),
            8 => QueueStatus::Refused(Refusal::Nothing),
            9 => QueueStatus::Newer,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Request {
        req_id: u32,
        key: AuthKey,
        body: Body,
    },
    Reply {
        req_id: u32,
        status: ReplyStatus,
        rev: u32,
    },
    /// Kind 5: a request that changes nothing about which film plays (a seek, a pause), made against
    /// the film `tag` names ([`source_tag`]). The authority drops it when another film plays by now.
    /// Only sent to an authority that publishes `cowqueue` (it knows the kind).
    RequestFor {
        req_id: u32,
        key: AuthKey,
        tag: u32,
        body: Body,
    },
    /// Kind 3: an edit of the shared queue (`queue.rs`). A client that predates the queue rejects
    /// the unknown kind and ignores the message; it never sends one.
    QueueRequest {
        req_id: u32,
        key: AuthKey,
        op: QueueOp,
    },
    /// Kind 4: the answer. `id` is the entry an add created (else 0), `rev` the queue revision
    /// after the request (for `Stale`: the last request id applied from this sender).
    QueueReply {
        req_id: u32,
        status: QueueStatus,
        rev: u32,
        id: u32,
    },
    /// Kind 6, arbiter to arbiter on [`CH_ARBITER`] (heal policy (d), 2026-12-23): sent by an arbiter
    /// whose claim `key` was overtaken while it was acting, to the new holder. `film` is the
    /// playback record it last wrote (an encoded [`Intent`], its position projected to the moment of
    /// sending), and `members` the members it saw watching that film. The new holder switches the
    /// room to it if more members were watching it than its own film.
    Branch {
        key: AuthKey,
        film: Vec<u8>,
        members: Vec<Key>,
    },
}

/// Most members a [`Control::Branch`] names.
pub const MAX_BRANCH_MEMBERS: usize = 64;

/// The app channel an arbiter's message goes out on: a [`Control::Branch`] goes to the other
/// arbiter's [`CH_ARBITER`]; replies go to the player's [`CH_CONTROL`].
pub fn message_channel(payload: &[u8]) -> u16 {
    if payload.first().is_some_and(|h| h & 15 == 6) {
        CH_ARBITER
    } else {
        CH_CONTROL
    }
}

impl Control {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::new();
        match self {
            Control::Request { req_id, key, body } | Control::RequestFor { req_id, key, body, .. } => {
                let tag = if let Control::RequestFor { tag, .. } = self { Some(*tag) } else { None };
                o.push(VER << 4 | if tag.is_some() { 5 } else { 1 });
                o.extend_from_slice(&req_id.to_le_bytes());
                key.put(&mut o);
                if let Some(t) = tag {
                    o.extend_from_slice(&t.to_le_bytes());
                }
                let flags = u8::from(body.source.is_some())
                    | (u8::from(body.paused.is_some()) << 1)
                    | (u8::from(body.paused == Some(true)) << 2)
                    | (u8::from(body.seek_ms.is_some()) << 3);
                o.push(flags);
                if let Some(s) = body.seek_ms {
                    o.extend_from_slice(&s.to_le_bytes());
                }
                if let Some((k, s)) = &body.source {
                    o.push(*k as u8);
                    put_bytes16(&mut o, s);
                }
            }
            Control::Reply {
                req_id,
                status,
                rev,
            } => {
                o.push(VER << 4 | 2);
                o.extend_from_slice(&req_id.to_le_bytes());
                o.push(*status as u8);
                o.extend_from_slice(&rev.to_le_bytes());
            }
            Control::QueueRequest { req_id, key, op } => {
                o.push(VER << 4 | 3);
                o.extend_from_slice(&req_id.to_le_bytes());
                key.put(&mut o);
                op.encode(&mut o);
            }
            Control::QueueReply { req_id, status, rev, id } => {
                o.push(VER << 4 | 4);
                o.extend_from_slice(&req_id.to_le_bytes());
                o.push(status.code());
                o.extend_from_slice(&rev.to_le_bytes());
                o.extend_from_slice(&id.to_le_bytes());
            }
            Control::Branch { key, film, members } => {
                o.push(VER << 4 | 6);
                key.put(&mut o);
                put_bytes16(&mut o, film);
                let n = members.len().min(MAX_BRANCH_MEMBERS);
                o.push(n as u8);
                for m in &members[..n] {
                    o.extend_from_slice(m);
                }
            }
        }
        o
    }

    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = R(b);
        let h = r.u8()?;
        if h >> 4 != VER {
            return Err(DecodeError::Version);
        }
        let v = match h & 15 {
            k @ (1 | 5) => {
                let req_id = r.u32()?;
                let key = AuthKey::get(&mut r)?;
                let tag = if k == 5 { Some(r.u32()?) } else { None };
                let flags = r.u8()?;
                if flags & !0xf != 0 || (flags & 4 != 0 && flags & 2 == 0) {
                    return Err(DecodeError::Field("flags"));
                }
                let seek_ms = if flags & 8 != 0 { Some(r.u64()?) } else { None };
                let source = if flags & 1 != 0 {
                    let kind = match r.u8()? {
                        1 => SourceKind::Url,
                        2 => SourceKind::File,
                        _ => return Err(DecodeError::Field("source kind")),
                    };
                    let s = r.bytes16()?;
                    if s.is_empty() {
                        return Err(DecodeError::Field("source"));
                    }
                    Some((kind, s))
                } else {
                    None
                };
                let paused = (flags & 2 != 0).then_some(flags & 4 != 0);
                let body = Body {
                    source,
                    paused,
                    seek_ms,
                };
                match tag {
                    Some(tag) if body.source.is_none() => Control::RequestFor { req_id, key, tag, body },
                    Some(_) => return Err(DecodeError::Field("tagged load")),
                    None => Control::Request { req_id, key, body },
                }
            }
            2 => {
                let req_id = r.u32()?;
                let status = match r.u8()? {
                    0 => ReplyStatus::Applied,
                    1 => ReplyStatus::WrongAuthority,
                    2 => ReplyStatus::BadRequest,
                    3 => ReplyStatus::Stale,
                    _ => return Err(DecodeError::Field("status")),
                };
                Control::Reply {
                    req_id,
                    status,
                    rev: r.u32()?,
                }
            }
            3 => {
                let req_id = r.u32()?;
                let key = AuthKey::get(&mut r)?;
                let op = QueueOp::decode_from(r.0)?;
                r.0 = &[];
                Control::QueueRequest { req_id, key, op }
            }
            4 => {
                let req_id = r.u32()?;
                let status = QueueStatus::from_code(r.u8()?).ok_or(DecodeError::Field("status"))?;
                Control::QueueReply { req_id, status, rev: r.u32()?, id: r.u32()? }
            }
            6 => {
                let key = AuthKey::get(&mut r)?;
                let film = r.bytes16()?;
                let n = r.u8()? as usize;
                if n > MAX_BRANCH_MEMBERS {
                    return Err(DecodeError::Field("members"));
                }
                let members = (0..n).map(|_| r.key()).collect::<Result<Vec<_>, _>>()?;
                Control::Branch { key, film, members }
            }
            _ => return Err(DecodeError::Kind),
        };
        r.end()?;
        Ok(v)
    }
}

// ---------------------------------------------------------------------------
// Probe channel (datagrams)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// `t1_us` is the requester's clock at send.
    Ping { id: u32, key: AuthKey, t1_us: u64 },
    /// Echo of the ping plus the authority's clock at receive (`t2`) and at send (`t3`).
    Pong {
        id: u32,
        key: AuthKey,
        t1_us: u64,
        t2_us: u64,
        t3_us: u64,
    },
}

impl Probe {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::new();
        match self {
            Probe::Ping { id, key, t1_us } => {
                o.push(VER << 4 | 1);
                o.extend_from_slice(&id.to_le_bytes());
                key.put(&mut o);
                o.extend_from_slice(&t1_us.to_le_bytes());
            }
            Probe::Pong {
                id,
                key,
                t1_us,
                t2_us,
                t3_us,
            } => {
                o.push(VER << 4 | 2);
                o.extend_from_slice(&id.to_le_bytes());
                key.put(&mut o);
                for t in [t1_us, t2_us, t3_us] {
                    o.extend_from_slice(&t.to_le_bytes());
                }
            }
        }
        o
    }

    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = R(b);
        let h = r.u8()?;
        if h >> 4 != VER {
            return Err(DecodeError::Version);
        }
        let v = match h & 15 {
            1 => Probe::Ping {
                id: r.u32()?,
                key: AuthKey::get(&mut r)?,
                t1_us: r.u64()?,
            },
            2 => Probe::Pong {
                id: r.u32()?,
                key: AuthKey::get(&mut r)?,
                t1_us: r.u64()?,
                t2_us: r.u64()?,
                t3_us: r.u64()?,
            },
            _ => return Err(DecodeError::Kind),
        };
        r.end()?;
        Ok(v)
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
