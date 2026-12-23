//! The room's shared queue: a durable record and the pure rules for editing it.
//!
//! One member at a time, the playback authority (`machine.rs`), owns the record. Everybody else
//! asks it to change the queue through [`QueueOp`] requests; it applies them in arrival order,
//! writes the record and answers. Nothing here knows about time, the daemon or the player.
//!
//! The record (`room/queue` while a coordinator is the authority, `member/<me>/queue` while an
//! acting leader is) is a complete snapshot: entries in order, which one is playing, the repeat and
//! shuffle modes and, so that a retry that crosses an authority change is still applied once, the
//! last request id applied from each recent sender. Wire format: `docs/VIDEO_QUEUE.md`.

use crate::wire::{DecodeError, Key, SourceKind, MAX_SOURCE};

/// Durable record name (`room/queue`, `member/<me>/queue`).
pub const NAME_QUEUE: &str = "queue";

/// Entries a queue may hold.
pub const MAX_ENTRIES: usize = 50;
/// Longest link a queue entry may carry. (Playing one directly may be longer: [`MAX_SOURCE`].)
pub const MAX_LINK: usize = 600;
/// The largest value the daemon takes for a durable record.
pub const MAX_RECORD: usize = 4096;
/// Ids, request ids and revisions at or above this are never written (they would leave no room to
/// count); a record carrying one is hostile or corrupt.
pub const ID_LIMIT: u32 = 0x8000_0000;
/// Senders whose last request id the record remembers; the least recently applied is forgotten first.
pub const MAX_ACKS: usize = 12;

/// Version 2 (2026-12-23): `cur_film` (u64, the playback record's film id) replaces `cur_rev`.
pub const QVER: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Assigned by the authority, never reused within a record's history.
    pub id: u32,
    pub kind: SourceKind,
    pub source: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Repeat {
    #[default]
    Off = 0,
    All = 1,
    One = 2,
}

/// The durable queue.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct QueueRec {
    /// Strictly increasing across writers: a new writer starts above the highest it has seen.
    pub rev: u32,
    pub repeat: Repeat,
    pub shuffle: bool,
    /// The id the next entry gets.
    pub next_id: u32,
    /// The playing entry, 0 when none of the queue is playing.
    pub cur: u32,
    /// The film id (`Intent::film`) that plays `cur`. The playback record is written right after this
    /// one; until it carries this film the queue's playing entry is not what plays.
    pub cur_film: u64,
    /// Entries already played this round when shuffling.
    pub played: Vec<u32>,
    /// Last request id applied per sender, most recent last.
    pub acks: Vec<(Key, u32)>,
    pub entries: Vec<Entry>,
}

/// What a person asks the queue to do. Ids are the record's entry ids, not positions, so a
/// request means the same thing whatever order other requests landed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueOp {
    /// Append (or, with `next`, insert after the playing entry); with `play`, start it at once.
    Add { kind: SourceKind, source: Vec<u8>, next: bool, play: bool },
    Remove { id: u32 },
    /// Put `id` right after `after` (0: first).
    Move { id: u32, after: u32 },
    /// Drop everything except the playing entry.
    Clear,
    /// Play this entry now.
    PlayAt { id: u32 },
    /// Skip to the next entry (repeat-one does not hold you).
    Next,
    Previous,
    SetMode { repeat: Option<Repeat>, shuffle: Option<bool> },
}

/// Why a request changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    /// The queue holds [`MAX_ENTRIES`].
    Full = 4,
    /// The record would not fit.
    TooLarge = 5,
    /// A link longer than [`MAX_LINK`], or empty.
    BadLink = 6,
    /// The entry is not (or no longer) in the queue.
    NoSuchEntry = 7,
    /// Nothing to do (skip with nothing after the playing entry, say).
    Nothing = 8,
}

/// What applying an op leaves for the machine to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// Start playing this (the queue's `cur` is already set to its entry, or 0).
    pub play: Option<(SourceKind, Vec<u8>)>,
    /// The entry an `Add` created.
    pub created: u32,
}

impl QueueRec {
    pub fn index_of(&self, id: u32) -> Option<usize> {
        self.entries.iter().position(|e| e.id == id)
    }

    pub fn current(&self) -> Option<&Entry> {
        (self.cur != 0).then(|| self.entries.iter().find(|e| e.id == self.cur)).flatten()
    }

    pub fn last_applied(&self, sender: &Key) -> Option<u32> {
        self.acks.iter().find(|a| a.0 == *sender).map(|a| a.1)
    }

    /// The encoded size this record could grow to without any entry being added: every ack slot
    /// filled and every entry marked played. An add is only accepted if even that fits, so a write
    /// the daemon would refuse can never be caused by later, unrelated requests.
    pub fn worst_len(&self) -> usize {
        let acks = MAX_ACKS.saturating_sub(self.acks.len());
        let played = self.entries.len().saturating_sub(self.played.len());
        self.encode().len() + 36 * acks + 4 * played
    }

    pub fn ack(&mut self, sender: Key, req_id: u32) {
        self.acks.retain(|a| a.0 != sender);
        self.acks.push((sender, req_id));
        while self.acks.len() > MAX_ACKS {
            self.acks.remove(0);
        }
    }

    /// The entry that follows the playing one when it ends or is skipped, or None when the queue
    /// is over. `skip`: repeat-one does not hold the person on the entry.
    pub fn next_after(&self, skip: bool) -> Option<u32> {
        let n = self.entries.len();
        if n == 0 {
            return None;
        }
        let cur_i = self.index_of(self.cur);
        if !skip && self.repeat == Repeat::One && cur_i.is_some() {
            return Some(self.cur);
        }
        if self.shuffle {
            let mut left: Vec<u32> = self
                .entries
                .iter()
                .map(|e| e.id)
                .filter(|id| *id != self.cur && !self.played.contains(id))
                .collect();
            if left.is_empty() {
                if self.repeat != Repeat::All {
                    return None;
                }
                left = self.entries.iter().map(|e| e.id).filter(|id| *id != self.cur).collect();
                if left.is_empty() {
                    return Some(self.cur);
                }
            }
            // Deterministic: every member that replays the log picks the same entry.
            let h = (self.rev as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (self.cur as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
            return Some(left[(h >> 17) as usize % left.len()]);
        }
        let i = match cur_i {
            Some(i) => i + 1,
            None => self.resume_next()?,
        };
        if i < n {
            Some(self.entries[i].id)
        } else if self.repeat == Repeat::All {
            Some(self.entries[0].id)
        } else {
            None
        }
    }

    /// Where an advance continues when nothing of the queue is playing: after the entries that
    /// have been played, i.e. the first entry not in `played`; the front when none has.
    fn resume_index(&self) -> usize {
        self.entries.iter().position(|e| !self.played.contains(&e.id)).unwrap_or(0)
    }

    /// Where an advance goes when nothing of the queue is playing: None when the round is over
    /// (every entry played) and repeat-all does not start another.
    fn resume_next(&self) -> Option<usize> {
        match self.entries.iter().position(|e| !self.played.contains(&e.id)) {
            Some(i) => Some(i),
            None if self.repeat == Repeat::All && !self.entries.is_empty() => Some(0),
            None => None,
        }
    }

    fn start(&mut self, id: u32, out: &mut Effect) {
        self.cur = id;
        if let Some(e) = self.entries.iter().find(|e| e.id == id) {
            if !self.played.contains(&id) {
                self.played.push(id);
            }
            out.play = Some((e.kind, e.source.clone()));
        }
    }

    /// The playing entry ended: move to the next. Returns the effect, or None when the queue is over.
    pub fn advance(&mut self) -> Option<Effect> {
        let next = self.next_after(false)?;
        let mut eff = Effect::default();
        if self.shuffle && self.repeat == Repeat::All && self.entries.iter().all(|e| e.id == self.cur || self.played.contains(&e.id)) {
            self.played.clear();
        }
        self.start(next, &mut eff);
        Some(eff)
    }

    /// Apply one request of `sender`. The caller has already dropped duplicates (`last_applied`)
    /// and records the ack on success; a refusal leaves the queue untouched.
    pub fn apply(&mut self, op: &QueueOp) -> Result<Effect, Refusal> {
        self.apply_with(op, true)
    }

    /// `limits: false` is the seeded fault of the tests: no entry or size cap.
    #[doc(hidden)]
    pub fn apply_with(&mut self, op: &QueueOp, limits: bool) -> Result<Effect, Refusal> {
        let mut eff = Effect::default();
        match op {
            QueueOp::Add { kind, source, next, play } => {
                if source.is_empty() || source.len() > MAX_LINK || *kind == SourceKind::None {
                    return Err(Refusal::BadLink);
                }
                if limits && self.entries.len() >= MAX_ENTRIES {
                    return Err(Refusal::Full);
                }
                let id = self.next_id.max(1);
                if id >= ID_LIMIT - 1 {
                    return Err(Refusal::Full);
                }
                let at = if *next {
                    self.index_of(self.cur).map_or_else(|| self.resume_index().min(self.entries.len()), |i| i + 1)
                } else {
                    self.entries.len()
                };
                let mut t = self.clone();
                t.next_id = id + 1;
                t.entries.insert(at, Entry { id, kind: *kind, source: source.clone() });
                if limits && t.worst_len() > MAX_RECORD {
                    return Err(Refusal::TooLarge);
                }
                *self = t;
                eff.created = id;
                if *play {
                    self.start(id, &mut eff);
                }
            }
            QueueOp::Remove { id } => {
                let i = self.index_of(*id).ok_or(Refusal::NoSuchEntry)?;
                self.entries.remove(i);
                self.played.retain(|p| p != id);
                if self.cur == *id {
                    // The film goes on; it is no longer one of the queue's. What follows it is next.
                    self.cur = 0;
                    self.cur_film = 0;
                }
            }
            QueueOp::Move { id, after } => {
                let i = self.index_of(*id).ok_or(Refusal::NoSuchEntry)?;
                if *after == *id {
                    return Err(Refusal::Nothing);
                }
                let e = self.entries.remove(i);
                let at = if *after == 0 {
                    0
                } else {
                    match self.index_of(*after) {
                        Some(j) => j + 1,
                        None => {
                            self.entries.insert(i, e);
                            return Err(Refusal::NoSuchEntry);
                        }
                    }
                };
                self.entries.insert(at, e);
            }
            QueueOp::Clear => {
                let keep = self.current().cloned();
                if self.entries.is_empty() || (self.entries.len() == 1 && keep.is_some()) {
                    return Err(Refusal::Nothing);
                }
                self.entries = keep.into_iter().collect();
                self.played.retain(|p| self.cur == *p);
            }
            QueueOp::PlayAt { id } => {
                self.index_of(*id).ok_or(Refusal::NoSuchEntry)?;
                self.start(*id, &mut eff);
            }
            QueueOp::Next => {
                let next = self.next_after(true).ok_or(Refusal::Nothing)?;
                self.start(next, &mut eff);
            }
            QueueOp::Previous => {
                let i = self.index_of(self.cur).ok_or(Refusal::Nothing)?;
                if i == 0 {
                    return Err(Refusal::Nothing);
                }
                let id = self.entries[i - 1].id;
                self.start(id, &mut eff);
            }
            QueueOp::SetMode { repeat, shuffle } => {
                let mut changed = false;
                if let Some(r) = repeat {
                    changed |= self.repeat != *r;
                    self.repeat = *r;
                }
                if let Some(s) = shuffle {
                    if self.shuffle != *s {
                        changed = true;
                        self.shuffle = *s;
                        self.played = self.current().map(|e| e.id).into_iter().collect();
                    }
                }
                if !changed {
                    return Err(Refusal::Nothing);
                }
            }
        }
        Ok(eff)
    }

    // ----- wire ----------------------------------------------------------------

    pub fn encode(&self) -> Vec<u8> {
        let mut o = vec![QVER];
        o.extend_from_slice(&self.rev.to_le_bytes());
        o.push(self.repeat as u8 | (self.shuffle as u8) << 2);
        o.extend_from_slice(&self.next_id.to_le_bytes());
        o.extend_from_slice(&self.cur.to_le_bytes());
        o.extend_from_slice(&self.cur_film.to_le_bytes());
        o.push(self.acks.len() as u8);
        for (k, r) in &self.acks {
            o.extend_from_slice(k);
            o.extend_from_slice(&r.to_le_bytes());
        }
        o.extend_from_slice(&(self.played.len() as u16).to_le_bytes());
        for p in &self.played {
            o.extend_from_slice(&p.to_le_bytes());
        }
        o.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        for e in &self.entries {
            o.extend_from_slice(&e.id.to_le_bytes());
            o.push(e.kind as u8);
            o.extend_from_slice(&(e.source.len() as u16).to_le_bytes());
            o.extend_from_slice(&e.source);
        }
        o
    }

    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Rd(b);
        if r.u8()? != QVER {
            return Err(DecodeError::Version);
        }
        let rev = r.u32()?;
        let flags = r.u8()?;
        if flags & !0b111 != 0 || flags & 3 > 2 {
            return Err(DecodeError::Field("flags"));
        }
        let repeat = match flags & 3 {
            0 => Repeat::Off,
            1 => Repeat::All,
            _ => Repeat::One,
        };
        let shuffle = flags & 4 != 0;
        let next_id = r.u32()?;
        if next_id > ID_LIMIT {
            return Err(DecodeError::Field("next id"));
        }
        let cur = r.u32()?;
        let cur_film = r.u64()?;
        let n_acks = r.u8()? as usize;
        if n_acks > MAX_ACKS {
            return Err(DecodeError::Field("acks"));
        }
        let mut acks = Vec::with_capacity(n_acks);
        for _ in 0..n_acks {
            let (k, id) = (r.key()?, r.u32()?);
            if id >= ID_LIMIT {
                return Err(DecodeError::Field("ack"));
            }
            acks.push((k, id));
        }
        let n_played = r.u16()? as usize;
        if n_played > MAX_ENTRIES {
            return Err(DecodeError::Field("played"));
        }
        let mut played = Vec::with_capacity(n_played);
        for _ in 0..n_played {
            played.push(r.u32()?);
        }
        let n = r.u16()? as usize;
        if n > MAX_ENTRIES {
            return Err(DecodeError::Field("entries"));
        }
        let mut entries: Vec<Entry> = Vec::with_capacity(n);
        for _ in 0..n {
            let id = r.u32()?;
            let kind = match r.u8()? {
                1 => SourceKind::Url,
                2 => SourceKind::File,
                _ => return Err(DecodeError::Field("source kind")),
            };
            let len = r.u16()? as usize;
            if len == 0 || len > MAX_LINK {
                return Err(DecodeError::Field("source length"));
            }
            if id == 0 || id >= next_id || entries.iter().any(|e| e.id == id) {
                return Err(DecodeError::Field("entry id"));
            }
            entries.push(Entry { id, kind, source: r.take(len)?.to_vec() });
        }
        r.end()?;
        if cur != 0 && !entries.iter().any(|e| e.id == cur) {
            return Err(DecodeError::Field("playing entry"));
        }
        Ok(Self { rev, repeat, shuffle, next_id, cur, cur_film, played, acks, entries })
    }
}

struct Rd<'a>(&'a [u8]);
impl<'a> Rd<'a> {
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
    fn end(&self) -> Result<(), DecodeError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::Trailing)
        }
    }
}

// ---------------------------------------------------------------------------
// Request bodies on the control channel
// ---------------------------------------------------------------------------

impl QueueOp {
    pub fn encode(&self, o: &mut Vec<u8>) {
        fn src(o: &mut Vec<u8>, kind: SourceKind, s: &[u8]) {
            o.push(kind as u8);
            o.extend_from_slice(&(s.len() as u16).to_le_bytes());
            o.extend_from_slice(s);
        }
        match self {
            QueueOp::Add { kind, source, next, play } => {
                o.push(1 | (*next as u8) << 7 | (*play as u8) << 6);
                src(o, *kind, source);
            }
            QueueOp::Remove { id } => {
                o.push(2);
                o.extend_from_slice(&id.to_le_bytes());
            }
            QueueOp::Move { id, after } => {
                o.push(3);
                o.extend_from_slice(&id.to_le_bytes());
                o.extend_from_slice(&after.to_le_bytes());
            }
            QueueOp::Clear => o.push(4),
            QueueOp::PlayAt { id } => {
                o.push(5);
                o.extend_from_slice(&id.to_le_bytes());
            }
            QueueOp::Next => o.push(7),
            QueueOp::Previous => o.push(8),
            QueueOp::SetMode { repeat, shuffle } => {
                o.push(9);
                o.push(repeat.map_or(0xff, |r| r as u8));
                o.push(shuffle.map_or(0xff, |s| s as u8));
            }
        }
    }

    pub(crate) fn decode_from(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Rd(b);
        let h = r.u8()?;
        let source = |r: &mut Rd| -> Result<(SourceKind, Vec<u8>), DecodeError> {
            let kind = match r.u8()? {
                1 => SourceKind::Url,
                2 => SourceKind::File,
                _ => return Err(DecodeError::Field("source kind")),
            };
            let n = r.u16()? as usize;
            if n == 0 || n > MAX_SOURCE {
                return Err(DecodeError::Field("source length"));
            }
            Ok((kind, r.take(n)?.to_vec()))
        };
        let op = match h & 0x3f {
            1 => {
                let (kind, source) = source(&mut r)?;
                QueueOp::Add { kind, source, next: h & 0x80 != 0, play: h & 0x40 != 0 }
            }
            2 if h == 2 => QueueOp::Remove { id: r.u32()? },
            3 if h == 3 => QueueOp::Move { id: r.u32()?, after: r.u32()? },
            4 if h == 4 => QueueOp::Clear,
            5 if h == 5 => QueueOp::PlayAt { id: r.u32()? },
            7 if h == 7 => QueueOp::Next,
            8 if h == 8 => QueueOp::Previous,
            9 if h == 9 => {
                let rep = match r.u8()? {
                    0xff => None,
                    0 => Some(Repeat::Off),
                    1 => Some(Repeat::All),
                    2 => Some(Repeat::One),
                    _ => return Err(DecodeError::Field("repeat")),
                };
                let sh = match r.u8()? {
                    0xff => None,
                    0 => Some(false),
                    1 => Some(true),
                    _ => return Err(DecodeError::Field("shuffle")),
                };
                QueueOp::SetMode { repeat: rep, shuffle: sh }
            }
            _ => return Err(DecodeError::Kind),
        };
        r.end()?;
        Ok(op)
    }
}
