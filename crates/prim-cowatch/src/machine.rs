//! The follower: a member's player kept on the room's film. See the crate docs.
//!
//! Roles (2026-12-23, "the coordinator is the only writer")
//! - **Arbiter** ([`crate::arbiter::Arbiter`]): runs beside the room daemon of every member and
//!   writes `room/playback` and `room/queue` while its node holds the coordinator claim. It is the
//!   only writer; the daemon fences room records by `(generation, term)`.
//! - **Follower** (this machine): every member's player, the coordinator's own included. It follows
//!   `room/playback` through the correction loop, sends the person's commands to the coordinator as
//!   requests, reports what it shows in `member/<me>/cowseen`, and works out whether everyone sees
//!   the same film ([`SyncView`]).
//!
//! There is no acting leader: with no coordinator, or one whose arbiter does not answer, nobody
//! writes; players keep following the last record and the person is told.

use std::collections::BTreeMap;

use crate::arbiter::film_tag;
use crate::clock::Estimator;
use crate::correct::{correct, target_position, Inputs, Params};
use crate::wire::*;

mod qmachine;
pub use qmachine::QueueView;
use qmachine::QState;
use crate::queue::{QueueOp, Refusal, ID_LIMIT};

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberState {
    Online,
    Offline,
    Unresponsive,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoordState {
    Live,
    Left,
    Unresponsive,
}

/// The daemon's coordinator, as `CoordinatorEvent`/`Status` report it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoordView {
    pub generation: u32,
    pub term: u32,
    pub holder: Key,
    pub state: CoordState,
}

/// What came back for a message we sent (`MessageResult`, or the `Reply` to `Send`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    Delivered,
    NoChannel,
    NotMember,
    TooLarge,
    Lost,
    Offline,
    NoCoordinator,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerState {
    Loading,
    Ready,
    Seeking,
    Buffering,
    /// End of file/stream, clean or not. The machine decides which.
    Ended,
    Error,
}

/// Longest sample age the machine projects across. mpv keeps playing while the host's main loop is
/// stalled (a covered window: seconds, then 60 fps again), which is the case the projection is for;
/// a sample older than this is no longer evidence of where the player is, so the position is
/// projected only this far and the resulting drift is allowed to show.
pub const PROJECT_MAX_AGE_US: u64 = 30_000_000;

/// Report the host sends on every tick (at least every 250 ms).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerReport {
    /// The token of the last `PlayerCmd::Load` the player has acted on.
    pub token: u32,
    pub state: PlayerState,
    pub position_s: f64,
    /// 0 when unknown (live, or not yet probed).
    pub duration_s: f64,
    pub paused: bool,
    /// When `position_s` was read, on the same clock as the machine's `now_us`; None when it
    /// was read at the moment of the report. A host that reports less often than it is polled
    /// (a window whose frames are stalled) gives it so the machine can bring the position up
    /// to the moment it compares it with the room's timeline.
    pub sample_us: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UserCommand {
    Load { kind: SourceKind, source: Vec<u8> },
    Play,
    Pause,
    Toggle,
    SeekTo(f64),
    SeekBy(f64),
    /// An edit of the shared queue (`crate::queue`).
    Queue(QueueOp),
}

#[derive(Clone, Debug)]
pub enum Event {
    Tick,
    Coordinator(Option<CoordView>),
    Member {
        key: Key,
        state: MemberState,
    },
    /// A value of `room/playback`, with the version the daemon delivered it at.
    Playback {
        writer: Key,
        version: Ver,
        value: Vec<u8>,
    },
    PlaybackRemoved,
    /// The `room/playback` subscription restarted; a full snapshot follows.
    PlaybackReset,
    /// A value of `room/queue`.
    Queue {
        writer: Key,
        version: Ver,
        value: Vec<u8>,
    },
    QueueRemoved,
    QueueReset,
    /// `member/<writer>/cowseen`.
    Seen {
        writer: Key,
        value: Vec<u8>,
    },
    SeenRemoved {
        writer: Key,
    },
    SeenReset,
    /// The first snapshot of every subscription has been delivered. Until then user commands are
    /// held and nothing is loaded: this process may be the restart of an earlier one with the same
    /// member key, and our view is not the room's yet. Send it once per process, after the last
    /// `SnapshotDone`.
    Synced,
    Message {
        from: Key,
        payload: Vec<u8>,
    },
    Datagram {
        from: Key,
        payload: Vec<u8>,
    },
    SendResult {
        token: u64,
        outcome: SendOutcome,
    },
    WriteResult {
        token: u64,
        ok: bool,
    },
    Player(PlayerReport),
    Command(UserCommand),
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteScope {
    Room,
    Member,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dest {
    Coordinator,
    Member(Key),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerCmd {
    /// Load paused, then report with this token. `start_s` is a hint; the machine
    /// seeks to the room position once the report says the file is loaded.
    Load {
        token: u32,
        kind: SourceKind,
        source: Vec<u8>,
        start_s: f64,
    },
    Seek(f64),
    SetPaused(bool),
    SetSpeed(f64),
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Clean end of media.
    Finished,
    /// The stream ended early; reloading `attempt` of `of` in `in_ms`.
    Reloading { attempt: u32, of: u32, in_ms: u64 },
    /// Reloads exhausted.
    Failed,
    /// A request ran out of time without a coordinator that answered.
    ControlUnavailable,
    /// The room has no coordinator (or it is not answering): nobody can change the film.
    NoAuthority,
    /// A coordinator is back.
    AuthorityFound,
    /// The queue refused an edit of this member's (the record is untouched).
    QueueRefused(Refusal),
    /// The shared queue is off here, or the coordinator's does not take queue edits.
    QueueUnavailable,
    /// The room's queue was written by a newer version of Prim: this one leaves it alone.
    QueueNewer,
    /// The room's film record went back to an earlier version (the other side of a healed
    /// partition won): what this side did in the meantime is gone.
    Reconciled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Write a durable record (an empty value deletes). Answer with `Event::WriteResult { token }`.
    Write {
        token: u64,
        scope: WriteScope,
        name: &'static str,
        value: Vec<u8>,
    },
    /// Reliable app message on [`CH_CONTROL`]. Answer with `Event::SendResult { token }`.
    Send {
        token: u64,
        to: Dest,
        payload: Vec<u8>,
    },
    /// Unreliable app datagram on [`CH_PROBE`] to a member.
    Datagram {
        to: Key,
        payload: Vec<u8>,
    },
    Player(PlayerCmd),
    Notice(Notice),
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Test-only fault injection. Clients leave this at its default.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Faults {
    /// Estimates and probes ignore the (generation, term, holder) key.
    pub probe_ignores_epoch: bool,
    /// Every end of stream is treated as a dropped connection.
    pub always_reload: bool,
    /// Never tell the player to seek or change speed.
    pub no_correction: bool,
    /// An end state is believed the moment it is reported, whatever load it was read under.
    pub queue_ended_unsettled: bool,
    /// A seek or pause is sent untagged (applied whatever film it was made against).
    pub queue_stale_request: bool,
    /// Never say that someone sees something else, nor that the room's film service is gone
    /// unless a request bounced.
    pub sync_blind: bool,
    /// A pending request is not re-sent when the coordinator changes (only on its timer).
    pub no_reroute: bool,
    /// A reply is believed from anyone.
    pub reply_from_anyone: bool,
    /// Another claim's film is played the moment it arrives (no hold for the heal vote).
    pub no_heal_hold: bool,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub me: Key,
    /// Unix ms when this player started (seeds request ids).
    pub since_ms: u64,
    pub params: Params,
    /// An end of stream this far before the known duration is an early EOF.
    pub early_eof_slack_s: f64,
    pub reload_backoff_ms: Vec<u64>,
    pub request_ttl_ms: u64,
    pub probe_interval_ms: u64,
    pub correct_interval_ms: u64,
    /// A drift above this for `persist_after_ms` is corrected by a seek, not by speed.
    pub persist_drift_s: f64,
    pub persist_after_ms: u64,
    /// How long another member may show a different film (or the record an older epoch than the
    /// coordinator's) before [`SyncView`] says so.
    pub diverge_after_ms: u64,
    /// How long a film from another claim waits before it replaces ours (heal policy (d)): at a heal
    /// the winning claim's film arrives first, and its arbiter may switch the room back to the film
    /// most members (perhaps this side) were watching a moment later. Holding it spares this side a
    /// load of a film it would leave again.
    pub heal_hold_ms: u64,
    /// The room's shared queue (`crate::queue`). On by default (2026-12-23); `PRIM_SHARED_QUEUE=0` turns it off.
    pub shared_queue: bool,
    pub faults: Faults,
}

impl Config {
    pub fn new(me: Key, since_ms: u64) -> Self {
        Self {
            me,
            since_ms,
            params: Params::default(),
            early_eof_slack_s: 3.0,
            reload_backoff_ms: vec![500, 1_000, 2_000, 4_000, 8_000, 16_000],
            request_ttl_ms: 30_000,
            probe_interval_ms: 1_000,
            correct_interval_ms: 250,
            persist_drift_s: 0.25,
            persist_after_ms: 2_000,
            diverge_after_ms: 3_000,
            heal_hold_ms: 2_500,
            shared_queue: true,
            faults: Faults::default(),
        }
    }
}

/// The coordinator's epoch and holder (what requests are addressed to).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Auth {
    pub key: AuthKey,
}

/// Is everyone seeing the same film? What a UI shows when not.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SyncView {
    /// "ok", "no_coordinator" (none, or it left), "coordinator_unresponsive", "no_film_service" (its
    /// arbiter does not answer), "taking_over" (a new coordinator has not written the film yet).
    pub room: &'static str,
    /// Present members whose player shows another film than ours (for longer than a moment).
    pub different: Vec<Key>,
    /// Members in the room that are not answering (they may be seeing something else).
    pub unreachable: Vec<Key>,
    /// This player: "none" (nothing to show), "loading", "ok", "failed".
    pub own: &'static str,
}

impl SyncView {
    pub fn ok(&self) -> bool {
        self.room == "ok" && self.different.is_empty() && self.unreachable.is_empty() && self.own != "failed"
    }
}

/// Snapshot for UI and tests.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub authority: Option<Auth>,
    pub rev: Option<u32>,
    pub film: Option<u64>,
    pub drift_s: Option<f64>,
    pub clock_ready: bool,
    pub rtt_ms: Option<f64>,
    /// Estimated clock of the record's writer minus ours, microseconds.
    pub clock_offset_us: Option<i64>,
    pub loaded: bool,
    pub finished: bool,
    pub reload_attempts: u32,
    pub failed: bool,
    pub request_pending: bool,
    /// Queue edits go to the room's queue (the switch is on and there is a coordinator).
    pub queue_capable: bool,
    pub sync: SyncView,
}

// ---------------------------------------------------------------------------
// The machine
// ---------------------------------------------------------------------------

/// How long an `Ended` report under a load the player has not yet shown alive must stand.
const ENDED_SETTLE_US: u64 = 400_000;

struct Pending {
    body: Body,
    /// The film a seek or pause was made against (None: it carries its own source).
    tag: Option<u32>,
    req_id: u32,
    deadline_us: u64,
    next_try_us: u64,
    attempt: usize,
    /// The coordinator it was last sent to: a new one gets it at once.
    sent_to: Option<AuthKey>,
}

const REQ_BACKOFF_MS: [u64; 5] = [250, 500, 1_000, 2_000, 2_000];

pub struct Cowatch {
    cfg: Config,
    est: Estimator,

    coord: Option<CoordView>,
    members: BTreeMap<Key, MemberState>,
    room_rec: Option<(Key, Ver, Intent)>,
    /// Another claim's film, held for `heal_hold_ms` before it replaces ours: (writer, version,
    /// record, since).
    heal_hold: Option<(Key, Ver, Intent, u64)>,
    /// Others' `cowseen` (ours is `seen_written`).
    seen: BTreeMap<Key, Seen>,
    seen_written: Option<Seen>,
    seen_at_us: u64,
    seen_tokens: u64,
    /// Since when each member has shown another film than ours.
    differs_since: BTreeMap<Key, u64>,
    /// Since when the record's epoch has been older than the coordinator's.
    behind_since: Option<u64>,
    /// The coordinator's daemon answered `no_channel` (no arbiter registered) and nothing since.
    service_missing: bool,

    pending: Option<Pending>,
    next_req: u32,
    next_token: u64,
    in_flight: BTreeMap<u64, u32>,
    /// The shared queue (`qmachine.rs`).
    q: QState,

    next_probe_us: u64,
    burst_left: u8,
    probe_since_us: u64,

    // player
    player: Option<PlayerReport>,
    player_src: Option<(SourceKind, Vec<u8>)>,
    /// The film id the player was loaded for.
    player_film: u64,
    load_token: u32,
    loaded: bool,
    loaded_at_us: u64,
    awaiting_seek: bool,
    was_buffering: bool,
    cmd_speed: Option<f64>,
    cmd_paused: Option<bool>,
    seek_hold_until_us: u64,
    last_correct_us: u64,
    drift_s: Option<f64>,
    seen_rev: Option<u32>,
    finished: bool,
    /// A report under the current load token showed the player in a live state (not loading, not
    /// ended, not failed): from then on an `Ended` is the film's own.
    armed: bool,
    /// Since when `Ended` has been reported without the token being armed (a stale end state read
    /// under a fresh token vanishes within a report or two; a short film that really ended stays).
    ended_since_us: Option<u64>,
    reload_attempts: u32,
    reload_at: Option<(u64, f64)>,
    failed: bool,
    notice_no_auth: bool,
    force_next: bool,
    seek_started_us: Option<u64>,
    seen_seeking: bool,
    seek_lead_s: f64,
    /// Where the last seek command aimed, and when it was issued (to tell a pre-seek sample from a landed one).
    seek_target_s: f64,
    last_seek_cmd_us: u64,
    /// What the last seek was decided from (a trace aid).
    pub last_seek_why: String,
    drift_over_since_us: Option<u64>,
    now_us: u64,
    synced: bool,
    /// Commands from the person that arrived before [`Event::Synced`].
    held: Vec<UserCommand>,
}

impl Cowatch {
    /// Create the machine. The returned actions say what this player shows (nothing yet).
    pub fn new(cfg: Config, now_us: u64) -> (Self, Vec<Action>) {
        let seed = ((cfg.since_ms / 10) as u32 & 0x3fff_ffff).max(1);
        let mut est = Estimator::default();
        est.ignore_epoch = cfg.faults.probe_ignores_epoch;
        let m = Self {
            est,
            coord: None,
            members: BTreeMap::new(),
            room_rec: None,
            heal_hold: None,
            seen: BTreeMap::new(),
            seen_written: None,
            seen_at_us: 0,
            seen_tokens: 0,
            differs_since: BTreeMap::new(),
            behind_since: None,
            service_missing: false,
            pending: None,
            // Request ids must not repeat across restarts of the same member key: the coordinator
            // dedupes by (sender, id). Seed from the start time (10 ms units), below the id limit.
            next_req: seed,
            next_token: 1,
            in_flight: BTreeMap::new(),
            q: QState { next_req: seed, ..Default::default() },
            next_probe_us: now_us,
            burst_left: 0,
            probe_since_us: now_us,
            player: None,
            player_src: None,
            player_film: 0,
            load_token: 0,
            loaded: false,
            loaded_at_us: 0,
            awaiting_seek: false,
            was_buffering: false,
            cmd_speed: None,
            cmd_paused: None,
            seek_hold_until_us: 0,
            last_correct_us: 0,
            drift_s: None,
            seen_rev: None,
            finished: false,
            armed: false,
            ended_since_us: None,
            reload_attempts: 0,
            reload_at: None,
            failed: false,
            notice_no_auth: false,
            force_next: false,
            seek_started_us: None,
            seen_seeking: false,
            seek_lead_s: 0.0,
            seek_target_s: 0.0,
            last_seek_cmd_us: 0,
            last_seek_why: String::new(),
            drift_over_since_us: None,
            now_us,
            synced: false,
            held: Vec::new(),
            cfg,
        };
        (m, Vec::new())
    }

    /// Clean exit: say this player shows nothing any more.
    pub fn stop(&mut self) -> Vec<Action> {
        let token = self.token();
        vec![
            Action::Write { token, scope: WriteScope::Member, name: NAME_SEEN, value: Vec::new() },
            Action::Player(PlayerCmd::Stop),
        ]
    }

    fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    pub fn view(&self, now_us: u64) -> View {
        View {
            authority: self.auth(),
            rev: self.usable().map(|i| i.rev),
            film: self.usable().map(|i| i.film),
            drift_s: self.drift_s,
            clock_ready: self.host_now(now_us).is_some(),
            rtt_ms: self.est.best_rtt_us(now_us).map(|r| r as f64 / 1000.0),
            clock_offset_us: self.est.offset_us(now_us),
            loaded: self.loaded,
            finished: self.finished,
            reload_attempts: self.reload_attempts,
            failed: self.failed,
            request_pending: self.pending.is_some(),
            queue_capable: self.queue_capable(),
            sync: self.sync_view(now_us),
        }
    }

    /// The room's coordinator, while it is live: where requests go.
    /// The id of the playback request waiting for an answer (tests forge replies to it).
    #[doc(hidden)]
    pub fn pending_request_id(&self) -> Option<u32> {
        self.pending.as_ref().map(|p| p.req_id)
    }

    pub fn auth(&self) -> Option<Auth> {
        let c = self.coord?;
        (c.state == CoordState::Live).then_some(Auth { key: AuthKey { generation: c.generation, term: c.term, holder: c.holder } })
    }

    /// Whether this member's node holds the claim (its arbiter writes the room's film).
    pub fn is_authority(&self) -> bool {
        self.auth().is_some_and(|a| a.key.holder == self.cfg.me)
    }

    // ----- event entry -----------------------------------------------------

    /// Take a player report in without deciding anything. A host whose frames stalled has client
    /// events queued that the machine has not seen yet (a peer's seek, say): the fresh report
    /// belongs in before they run, but a decision on it alone would be made against the old room
    /// and seek the wrong way. Returns false for the reports that need actions (Error, Ended);
    /// feed those as an ordinary event.
    pub fn note_player(&mut self, now_us: u64, r: PlayerReport) -> bool {
        if matches!(r.state, PlayerState::Error | PlayerState::Ended) {
            return false;
        }
        self.now_us = now_us;
        let mut out = Vec::new();
        self.on_player(now_us, r, &mut out);
        debug_assert!(out.is_empty());
        true
    }

    pub fn handle(&mut self, now_us: u64, ev: Event) -> Vec<Action> {
        let mut out = Vec::new();
        self.now_us = now_us;
        match ev {
            Event::Tick => {}
            Event::Synced => {
                if !self.synced {
                    self.synced = true;
                    for c in std::mem::take(&mut self.held) {
                        self.on_command(now_us, c, &mut out);
                    }
                }
            }
            Event::Coordinator(c) => {
                self.coord = c;
                self.service_missing = false;
            }
            Event::Member { key, state } => {
                self.members.insert(key, state);
            }
            Event::Playback { writer, version, value } => {
                if let Ok(i) = Intent::decode(&value) {
                    // Another claim's film (a heal, or a takeover that started the next film): hold
                    // it for `heal_hold_ms` in case the heal vote switches the room back to ours.
                    let other_film = self
                        .room_rec
                        .as_ref()
                        .is_some_and(|(_, old, oi)| version.epoch() != old.epoch() && oi.film != i.film && oi.kind != SourceKind::None && !i.healed);
                    if other_film && !self.cfg.faults.no_heal_hold && self.cfg.heal_hold_ms > 0 {
                        let since = self.heal_hold.as_ref().map_or(now_us, |h| h.3);
                        self.heal_hold = Some((writer, version, i, since));
                    } else {
                        self.heal_hold = None;
                        self.take_record(writer, version, i, &mut out);
                    }
                }
            }
            Event::PlaybackRemoved | Event::PlaybackReset => {
                // A removal is the room's (a new generation, or a fallback with nothing under it);
                // the player keeps what it shows until a record says otherwise.
                self.room_rec = None;
                self.heal_hold = None;
            }
            Event::Queue { .. } | Event::QueueRemoved | Event::QueueReset if !self.cfg.shared_queue => {}
            Event::Queue { writer, version, value } => self.store_queue(writer, version, &value),
            Event::QueueRemoved | Event::QueueReset => {
                self.q.room = None;
                self.q.newer = false;
            }
            Event::Seen { writer, value } => {
                if writer != self.cfg.me {
                    if let Ok(s) = Seen::decode(&value) {
                        self.seen.insert(writer, s);
                    }
                }
            }
            Event::SeenRemoved { writer } => {
                self.seen.remove(&writer);
            }
            Event::SeenReset => self.seen.clear(),
            Event::Message { from, payload } => self.on_message(now_us, from, &payload, &mut out),
            Event::Datagram { from, payload } => self.on_datagram(now_us, from, &payload),
            Event::SendResult { token, outcome } => self.on_send_result(now_us, token, outcome),
            Event::WriteResult { .. } => {}
            Event::Player(r) => self.on_player(now_us, r, &mut out),
            Event::Command(c) => {
                if self.synced {
                    self.on_command(now_us, c, &mut out);
                } else if self.held.len() < 32 {
                    self.held.push(c);
                }
            }
        }
        if self.heal_hold.as_ref().is_some_and(|h| now_us.saturating_sub(h.3) >= self.cfg.heal_hold_ms * 1000) {
            let (w, v, i, _) = self.heal_hold.take().unwrap();
            self.take_record(w, v, i, &mut out);
        }
        self.run(now_us, &mut out);
        out
    }

    /// A room record this player now follows.
    fn take_record(&mut self, writer: Key, version: Ver, i: Intent, out: &mut Vec<Action>) {
        if let Some((_, old, oi)) = &self.room_rec {
            // Another claim's film replaced ours: a heal, or a fallback to an older epoch's record.
            // Whichever way the versions went, the person is told the film is what the other side
            // chose (a takeover keeps the film id, so it says nothing). A heal vote's switch (policy
            // (d)) comes under the winner's epoch, which this side may already follow: the record
            // says so itself.
            let other_claim = version.epoch() != old.epoch() || i.healed;
            if other_claim && oi.film != i.film && oi.kind != SourceKind::None && !self.cfg.faults.sync_blind {
                out.push(Action::Notice(Notice::Reconciled));
            }
        }
        self.room_rec = Some((writer, version, i));
    }

    /// The record every player follows.
    fn usable(&self) -> Option<&Intent> {
        self.room_rec.as_ref().map(|(_, _, i)| i)
    }

    /// Whose clock the record is in, as a probe key: its writer under the record's own epoch (a
    /// new claim does not change the writer's clock, so a takeover keeps the samples).
    fn clock_key(&self) -> Option<AuthKey> {
        let (w, v, _) = self.room_rec.as_ref()?;
        if *w == self.cfg.me {
            return None; // our own arbiter: the same host clock
        }
        Some(AuthKey { generation: v.generation, term: v.term, holder: *w })
    }

    fn sync_clock(&mut self, now_us: u64) {
        let key = self.clock_key();
        if self.est.set_key(key) {
            self.probe_since_us = now_us;
            self.burst_left = if key.is_some() { 3 } else { 0 };
            self.next_probe_us = now_us;
        }
    }

    // ----- what this member sees, and what others see ------------------------------------

    fn own_seen(&self) -> Seen {
        let rec = self.room_rec.as_ref();
        let pv = rec.map(|r| r.1).unwrap_or_default();
        let qv = self.q.room.as_ref().map(|q| q.1).unwrap_or_default();
        let on_film = rec.is_some_and(|(_, _, i)| i.kind != SourceKind::None && self.player_src.is_some() && i.film == self.player_film);
        let state = if !on_film {
            if rec.is_some_and(|(_, _, i)| i.kind != SourceKind::None) { SeenState::Loading } else { SeenState::Idle }
        } else if self.failed {
            SeenState::Failed
        } else if self.finished {
            SeenState::Ended
        } else if self.loaded {
            SeenState::Showing
        } else {
            SeenState::Loading
        };
        let dur = self.player.filter(|_| on_film && self.loaded).map_or(0, |p| (p.duration_s.max(0.0) * 1000.0) as u64);
        Seen { film: if on_film { self.player_film } else { 0 }, playback: pv, queue: qv, state, duration_ms: dur }
    }

    fn write_seen(&mut self, now_us: u64, out: &mut Vec<Action>) {
        let s = self.own_seen();
        let same = self.seen_written.is_some_and(|w| w == s);
        // Ends and failures go out at once; the rest at most every 250 ms (a seek storm is one write).
        let urgent = matches!(s.state, SeenState::Ended | SeenState::Failed);
        if same || (!urgent && now_us.saturating_sub(self.seen_at_us) < 250_000) {
            return;
        }
        self.seen_written = Some(s);
        self.seen_at_us = now_us;
        self.seen_tokens += 1;
        let token = self.token();
        out.push(Action::Write { token, scope: WriteScope::Member, name: NAME_SEEN, value: s.encode() });
    }

    /// Is everyone seeing the same film? Computed from the replicated records only (`cowseen`,
    /// presence, the claim), so every member reaches the same answer about the same room.
    fn sync_view(&self, now_us: u64) -> SyncView {
        let room = match self.coord {
            None => "no_coordinator",
            Some(c) if c.state == CoordState::Left => "no_coordinator",
            Some(c) if c.state == CoordState::Unresponsive => "coordinator_unresponsive",
            Some(_) if self.service_missing => "no_film_service",
            // The record's writer is the coordinator, yet its arbiter has not answered a probe for
            // 6 s: its film service is gone (the record goes on, but nobody orders the room).
            Some(c) if !self.cfg.faults.sync_blind && self.room_rec.as_ref().is_some_and(|r| r.0 == c.holder && r.0 != self.cfg.me)
                && now_us.saturating_sub(self.probe_since_us) >= 6_000_000 => "no_film_service",
            Some(_) if self.behind_since.is_some_and(|t| now_us.saturating_sub(t) >= self.cfg.diverge_after_ms * 1000) => "taking_over",
            Some(_) => "ok",
        };
        let after = self.cfg.diverge_after_ms * 1000;
        let different = if self.cfg.faults.sync_blind {
            Vec::new()
        } else {
            self.differs_since.iter().filter(|(_, t)| now_us.saturating_sub(**t) >= after).map(|(k, _)| *k).collect()
        };
        let unreachable = if self.cfg.faults.sync_blind {
            Vec::new()
        } else {
            self.members.iter().filter(|(k, s)| **k != self.cfg.me && **s == MemberState::Unresponsive).map(|(k, _)| *k).collect()
        };
        let own = match self.own_seen().state {
            SeenState::Idle => "none",
            SeenState::Loading => "loading",
            SeenState::Failed => "failed",
            _ => "ok",
        };
        SyncView { room, different, unreachable, own }
    }

    /// Track who has shown another film than ours, and for how long.
    fn track_divergence(&mut self, now_us: u64) {
        let mine = self.usable().map_or(0, |i| i.film);
        let mine_epoch = self.room_rec.as_ref().map(|r| r.1.epoch());
        let present = |k: &Key| matches!(self.members.get(k), None | Some(MemberState::Online));
        let differing: Vec<Key> = self
            .seen
            .iter()
            .filter(|(k, s)| present(k) && s.state != SeenState::Idle)
            .filter(|(_, s)| {
                let film = if s.film != 0 { s.film } else { 0 };
                // Loading counts as "on its way to" the room's film when it follows the same record.
                let same_rec = Some(s.playback.epoch()) == mine_epoch || s.playback == Ver::default();
                if s.state == SeenState::Loading {
                    !same_rec
                } else {
                    film != mine
                }
            })
            .map(|(k, _)| *k)
            .collect();
        self.differs_since.retain(|k, _| differing.contains(k));
        for k in differing {
            self.differs_since.entry(k).or_insert(now_us);
        }
        let behind = match (self.coord, self.room_rec.as_ref()) {
            (Some(c), Some((_, v, _))) if c.state == CoordState::Live => (v.generation, v.term) < (c.generation, c.term),
            _ => false,
        };
        if behind {
            self.behind_since.get_or_insert(now_us);
        } else {
            self.behind_since = None;
        }
    }

    // ----- user commands --------------------------------------------------------

    fn on_command(&mut self, now_us: u64, c: UserCommand, out: &mut Vec<Action>) {
        let view = self.target(now_us).map(|(p, pa, _)| (p, pa));
        let dur = self.duration_s();
        let body = match c {
            UserCommand::Queue(op) => {
                self.queue_command(now_us, op, out);
                return;
            }
            UserCommand::Load { kind, source } => {
                if source.is_empty() || source.len() > MAX_SOURCE || kind == SourceKind::None {
                    return;
                }
                Body { source: Some((kind, source)), ..Default::default() }
            }
            UserCommand::Play | UserCommand::Pause | UserCommand::Toggle => {
                let cur = self
                    .pending
                    .as_ref()
                    .and_then(|p| p.body.paused)
                    .or_else(|| view.map(|v| v.1))
                    .or_else(|| self.usable().map(|i| i.paused));
                let Some(cur) = cur else { return };
                let paused = match c {
                    UserCommand::Play => false,
                    UserCommand::Pause => true,
                    _ => !cur,
                };
                Body { paused: Some(paused), ..Default::default() }
            }
            UserCommand::SeekTo(_) | UserCommand::SeekBy(_) => {
                let cur = self
                    .pending
                    .as_ref()
                    .and_then(|p| p.body.seek_ms)
                    .map(|ms| ms as f64 / 1000.0)
                    .or_else(|| view.map(|v| v.0))
                    .or_else(|| self.usable().map(|i| i.position_ms as f64 / 1000.0));
                let Some(cur) = cur else { return };
                let mut t = match c {
                    UserCommand::SeekTo(v) => v,
                    UserCommand::SeekBy(d) => cur + d.clamp(-3600.0, 3600.0),
                    _ => unreachable!(),
                };
                if !t.is_finite() {
                    return;
                }
                t = t.max(0.0);
                if dur > 0.0 {
                    t = t.min(dur);
                }
                Body { seek_ms: Some((t * 1000.0).round() as u64), ..Default::default() }
            }
        };
        self.enqueue(now_us, body);
    }

    // ----- requests -------------------------------------------------------------------

    fn enqueue(&mut self, now_us: u64, body: Body) {
        let req_id = self.next_req;
        self.next_req = (self.next_req + 1).min(ID_LIMIT - 1);
        let deadline = now_us + self.cfg.request_ttl_ms * 1000;
        let tag_now = self.usable().filter(|_| !self.cfg.faults.queue_stale_request).map(film_tag);
        match &mut self.pending {
            Some(p) => {
                let was_load = p.body.source.is_some();
                p.body.merge(body);
                // A merged seek or pause belongs to the film playing now (finding E: retag on merge).
                p.tag = if p.body.source.is_some() { None } else if was_load { None } else { tag_now };
                p.req_id = req_id;
                p.deadline_us = deadline;
                p.attempt = 0;
                p.next_try_us = now_us;
                p.sent_to = None;
            }
            None => {
                let tag = if body.source.is_some() { None } else { tag_now };
                self.pending = Some(Pending { body, tag, req_id, deadline_us: deadline, next_try_us: now_us, attempt: 0, sent_to: None });
            }
        }
    }

    fn pump_request(&mut self, now_us: u64, out: &mut Vec<Action>) {
        let Some(p) = &self.pending else { return };
        if now_us >= p.deadline_us {
            self.pending = None;
            out.push(Action::Notice(Notice::ControlUnavailable));
            return;
        }
        let Some(auth) = self.auth() else { return };
        // Re-route: a new claim gets the request at once (same id: the new arbiter dedupes).
        let rerouted = p.sent_to.is_some_and(|k| k != auth.key) && !self.cfg.faults.no_reroute;
        if now_us < p.next_try_us && !rerouted {
            return;
        }
        // A seek or pause made against a film that is no longer the one playing is not for this one.
        if let Some(tag) = p.tag {
            if self.usable().is_some_and(|i| film_tag(i) != tag) {
                self.pending = None;
                out.push(Action::Notice(Notice::ControlUnavailable));
                return;
            }
        }
        let p = self.pending.as_mut().unwrap();
        let backoff = REQ_BACKOFF_MS[p.attempt.min(REQ_BACKOFF_MS.len() - 1)];
        p.attempt += 1;
        p.next_try_us = now_us + backoff * 1000;
        p.sent_to = Some(auth.key);
        let req_id = p.req_id;
        let payload = match p.tag {
            Some(tag) if p.body.source.is_none() => Control::RequestFor { req_id, key: auth.key, tag, body: p.body.clone() },
            _ => Control::Request { req_id, key: auth.key, body: p.body.clone() },
        }
        .encode();
        let token = self.token();
        self.in_flight.insert(token, req_id);
        out.push(Action::Send { token, to: Dest::Coordinator, payload });
    }

    fn on_send_result(&mut self, now_us: u64, token: u64, outcome: SendOutcome) {
        if self.queue_on_send_result(now_us, token, outcome) {
            return;
        }
        let Some(req_id) = self.in_flight.remove(&token) else { return };
        self.note_outcome(outcome);
        if self.pending.as_ref().is_none_or(|p| p.req_id != req_id) {
            return;
        }
        if outcome != SendOutcome::Delivered {
            if let Some(p) = self.pending.as_mut() {
                // Retry sooner than the reply timeout; the attempt counter keeps backing off.
                let b = REQ_BACKOFF_MS[p.attempt.saturating_sub(1).min(REQ_BACKOFF_MS.len() - 1)];
                p.next_try_us = now_us + b * 1000 / 2;
            }
        }
    }

    /// `no_channel` from the coordinator's daemon: nothing there takes requests (no arbiter).
    fn note_outcome(&mut self, outcome: SendOutcome) {
        match outcome {
            SendOutcome::NoChannel => self.service_missing = true,
            SendOutcome::Delivered => {}
            _ => {}
        }
    }

    // ----- messages --------------------------------------------------------------

    fn on_message(&mut self, now_us: u64, from: Key, payload: &[u8], out: &mut Vec<Action>) {
        let Ok(c) = Control::decode(payload) else { return };
        // Only the coordinator we asked answers (request ids are guessable).
        let from_auth = self.auth().is_some_and(|a| a.key.holder == from) || self.cfg.faults.reply_from_anyone;
        match c {
            Control::Reply { req_id, status, rev } if from_auth => {
                self.service_missing = false;
                self.on_reply(now_us, req_id, status, rev)
            }
            Control::QueueReply { req_id, status, rev, .. } if from_auth && self.cfg.shared_queue => {
                self.service_missing = false;
                self.on_queue_reply(now_us, req_id, status, rev, out)
            }
            _ => {}
        }
    }

    fn on_reply(&mut self, now_us: u64, req_id: u32, status: ReplyStatus, rev: u32) {
        if self.pending.as_ref().is_none_or(|p| p.req_id != req_id) {
            return;
        }
        match status {
            ReplyStatus::Applied | ReplyStatus::BadRequest => self.pending = None,
            ReplyStatus::Stale => {
                // Our ids are behind what the coordinator has applied from us (we restarted): this
                // request is the newest we have, so re-send it above. An absurd value is not ours.
                if rev >= ID_LIMIT - 1 {
                    self.pending = None;
                } else if rev >= req_id {
                    self.next_req = self.next_req.max(rev + 1);
                    let id = self.next_req;
                    self.next_req = (id + 1).min(ID_LIMIT - 1);
                    let p = self.pending.as_mut().unwrap();
                    p.req_id = id;
                    p.next_try_us = now_us;
                } else {
                    self.pending = None;
                }
            }
            ReplyStatus::WrongAuthority => {
                self.pending.as_mut().unwrap().next_try_us = now_us + 500_000;
            }
        }
    }

    fn on_datagram(&mut self, now_us: u64, from: Key, payload: &[u8]) {
        let Ok(p) = Probe::decode(payload) else { return };
        // Pings are the arbiter's to answer (it shares this node's clock).
        if let Probe::Pong { .. } = p {
            if Some(from) != self.est.key().map(|k| k.holder) && !self.cfg.faults.probe_ignores_epoch {
                return;
            }
            let first = !self.est.has_samples();
            if self.est.pong(now_us, &p) {
                self.probe_since_us = now_us; // heard from the writer's arbiter
                // The first estimate after a rekey is the moment to jump to the room.
                self.force_next |= first;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Time, target and the player
// ---------------------------------------------------------------------------

impl Cowatch {
    /// The authority's clock now, in microseconds, if known.
    fn host_now(&self, now_us: u64) -> Option<u64> {
        let (w, _, _) = self.room_rec.as_ref()?;
        let w = *w;
        if w == self.cfg.me {
            return Some(now_us);
        }
        if self.est.key().map(|k| k.holder) != Some(w) {
            return None;
        }
        let off = self.est.offset_us(now_us)?;
        Some((now_us as i64).saturating_add(off).max(0) as u64)
    }

    fn duration_s(&self) -> f64 {
        if let Some(p) = &self.player {
            if self.loaded && p.duration_s > 0.0 {
                return p.duration_s;
            }
        }
        self.usable().map_or(0.0, |i| i.duration_ms as f64 / 1000.0)
    }

    /// The player's last report with its position brought up to `now_us` (see
    /// `PlayerReport::sample_us`).
    fn player_now(&self, now_us: u64) -> Option<PlayerReport> {
        Some(project_report(self.player?, now_us, self.cmd_speed.unwrap_or(1.0), self.last_seek_cmd_us))
    }

    /// Where the room is now: (position s, paused, rate). None without a usable record
    /// or without a clock estimate.
    fn target(&self, now_us: u64) -> Option<(f64, bool, f64)> {
        let rec = self.usable()?;
        if rec.kind == SourceKind::None {
            return None;
        }
        let host = self.host_now(now_us)?;
        let rate = rec.rate_milli as f64 / 1000.0;
        let mut pos = target_position(
            rec.position_ms as f64 / 1000.0,
            rec.ref_us as f64 / 1e6,
            host as f64 / 1e6,
            rec.paused,
            rate,
        );
        let dur = self.duration_s();
        if dur > 0.0 {
            pos = pos.min(dur);
        }
        Some((pos, rec.paused, rate))
    }

    fn on_player(&mut self, now_us: u64, r: PlayerReport, out: &mut Vec<Action>) {
        if r.token != self.load_token {
            return;
        }
        self.player = Some(r);
        if let Some(t0) = self.seek_started_us {
            if r.state == PlayerState::Seeking {
                self.seen_seeking = true;
            } else if self.seen_seeking
                || (now_us.saturating_sub(t0) > 1_000_000 && r.sample_us.is_none_or(|t| t > t0))
            {
                // The seek has landed: learn how long it takes, and check the landing. How long
                // mpv took, not how often the host looked: a host with 1 s between frames sees
                // the landing up to a frame late. The sample says where the player was when it was
                // read, so playback resumed about (position - target) / speed before that.
                // (A landing the host never reported as in flight teaches nothing: a host at
                // 1 fps can miss the whole seek between two frames.)
                if self.seen_seeking {
                    let took = if let Some(ts) = r.sample_us {
                        let played = ((r.position_s - self.seek_target_s) / self.cmd_speed.unwrap_or(1.0)).max(0.0);
                        ((ts as f64 / 1e6 - played) - t0 as f64 / 1e6).clamp(0.0, 2.0)
                    } else {
                        now_us.saturating_sub(t0) as f64 / 1e6
                    };
                    self.seek_lead_s = (0.5 * self.seek_lead_s + 0.5 * took).min(1.0);
                }
                self.seek_started_us = None;
                self.seen_seeking = false;
                self.force_next = true;
            }
        }
        match r.state {
            PlayerState::Loading => self.ended_since_us = None,
            PlayerState::Error => {
                self.ended_since_us = None;
                if self.reload_at.is_none() && !self.failed {
                    self.loaded = true;
                    self.schedule_reload(now_us, r.position_s, out);
                }
            }
            PlayerState::Ended => {
                if !self.loaded {
                    self.loaded = true;
                    self.loaded_at_us = now_us;
                }
                // An end state under a token the player has not yet shown alive may be what the
                // previous film left in the player's observed properties: believe it only once
                // it has stood for a moment.
                let since = *self.ended_since_us.get_or_insert(now_us);
                let settled = self.armed
                    || self.cfg.faults.queue_ended_unsettled
                    || now_us.saturating_sub(since) >= ENDED_SETTLE_US;
                if settled && !self.finished && self.reload_at.is_none() && !self.failed {
                    self.on_ended(now_us, r, out);
                }
            }
            _ => {
                self.ended_since_us = None;
                self.armed = true;
                if !self.loaded {
                    self.loaded = true;
                    self.loaded_at_us = now_us;
                }
            }
        }
    }

    fn on_ended(&mut self, now_us: u64, r: PlayerReport, out: &mut Vec<Action>) {
        let live = self.usable().is_some_and(|i| i.live);
        let dur = if r.duration_s > 0.0 {
            r.duration_s
        } else {
            self.duration_s()
        };
        let clean = !self.cfg.faults.always_reload
            && !live
            && dur > 0.0
            && r.position_s >= dur - self.cfg.early_eof_slack_s;
        if clean {
            // The end goes to the coordinator's arbiter through `cowseen` (written this pass).
            self.finished = true;
            out.push(Action::Notice(Notice::Finished));
        } else {
            self.schedule_reload(now_us, r.position_s, out);
        }
    }

    fn schedule_reload(&mut self, now_us: u64, last_pos: f64, out: &mut Vec<Action>) {
        let n = self.cfg.reload_backoff_ms.len() as u32;
        if self.reload_attempts >= n {
            self.failed = true;
            out.push(Action::Notice(Notice::Failed));
            return;
        }
        let delay = self.cfg.reload_backoff_ms[self.reload_attempts as usize];
        self.reload_attempts += 1;
        self.reload_at = Some((now_us + delay * 1000, last_pos));
        out.push(Action::Notice(Notice::Reloading {
            attempt: self.reload_attempts,
            of: n,
            in_ms: delay,
        }));
    }

    fn load_player(&mut self, now_us: u64, start_s: f64, out: &mut Vec<Action>) {
        let Some((kind, source)) = self.player_src.clone() else {
            return;
        };
        self.load_token += 1;
        self.loaded = false;
        self.player = None;
        self.awaiting_seek = true;
        self.was_buffering = false;
        self.finished = false;
        self.armed = false;
        self.ended_since_us = None;
        self.cmd_speed = None;
        self.cmd_paused = None;
        self.seek_hold_until_us = 0;
        self.drift_s = None;
        self.reload_at = None;
        self.last_correct_us = 0;
        self.seek_started_us = None;
        self.seen_seeking = false;
        let _ = now_us;
        out.push(Action::Player(PlayerCmd::Load {
            token: self.load_token,
            kind,
            source,
            start_s,
        }));
    }


    // ----- periodic work ----------------------------------------------------------

    fn run(&mut self, now_us: u64, out: &mut Vec<Action>) {
        match (self.auth(), self.notice_no_auth) {
            (None, false) if self.synced => {
                self.notice_no_auth = true;
                out.push(Action::Notice(Notice::NoAuthority));
            }
            (Some(_), true) => {
                self.notice_no_auth = false;
                out.push(Action::Notice(Notice::AuthorityFound));
            }
            _ => {}
        }
        self.sync_clock(now_us);
        // clock probes to the record's writer
        if let Some(k) = self.est.key() {
            if now_us >= self.next_probe_us {
                if let Some(p) = self.est.ping(now_us) {
                    out.push(Action::Datagram { to: k.holder, payload: p.encode() });
                }
                self.next_probe_us = now_us + if self.burst_left > 0 { 150_000 } else { self.cfg.probe_interval_ms * 1000 };
                self.burst_left = self.burst_left.saturating_sub(1);
            }
        }
        if self.synced {
            self.pump_request(now_us, out);
            self.queue_pump(now_us, out);
        }
        if let Some((at, pos)) = self.reload_at {
            if now_us >= at {
                let start = self.target(now_us).map_or(pos, |t| t.0);
                self.load_player(now_us, start, out);
            }
        }
        // Before the first snapshots our view of the room is not the room: loading what the
        // previous run left would only be replaced.
        if self.synced {
            self.drive(now_us, out);
            self.write_seen(now_us, out);
        }
        self.track_divergence(now_us);
    }

    fn drive(&mut self, now_us: u64, out: &mut Vec<Action>) {
        let Some(rec) = self.usable().cloned() else {
            return;
        };
        if rec.kind == SourceKind::None {
            if self.player_src.take().is_some() {
                self.loaded = false;
                self.player = None;
                out.push(Action::Player(PlayerCmd::Stop));
            }
            return;
        }
        let src = (rec.kind, rec.source.clone());
        // Another source, or the same link as a new film (played again, repeat-one): load it.
        if self.player_src.as_ref() != Some(&src) || (rec.film != 0 && rec.film != self.player_film) {
            self.player_src = Some(src);
            self.player_film = rec.film;
            self.reload_attempts = 0;
            self.failed = false;
            self.seen_rev = None;
            let start = self.target(now_us).map_or(0.0, |t| t.0);
            self.load_player(now_us, start, out);
            return;
        }
        if self.seen_rev != Some(rec.rev) {
            self.seen_rev = Some(rec.rev);
            self.force_next = true;
            if self.failed {
                // A new revision is the user asking again: start over.
                self.failed = false;
                self.reload_attempts = 0;
                self.reload_at = Some((now_us, 0.0));
            }
        }
        if !self.loaded || self.reload_at.is_some() || self.failed {
            return;
        }
        let Some(p) = self.player_now(now_us) else { return };
        if self.reload_attempts > 0 && now_us.saturating_sub(self.loaded_at_us) > 10_000_000 {
            self.reload_attempts = 0;
        }
        if rec.live {
            self.awaiting_seek = false;
            self.drift_s = Some(0.0);
            self.set_speed(1.0, out);
            self.set_paused(false, out);
            return;
        }
        let Some((tpos, paused, rate)) = self.target(now_us) else {
            return;
        };
        let dur = self.duration_s();
        if self.finished {
            if dur > 0.0 && tpos < dur - self.cfg.early_eof_slack_s {
                self.load_player(now_us, tpos, out);
            }
            return;
        }
        if p.state == PlayerState::Ended {
            return;
        }
        let due =
            now_us.saturating_sub(self.last_correct_us) >= self.cfg.correct_interval_ms * 1000;
        if !due && !self.force_next {
            return;
        }
        match p.state {
            PlayerState::Buffering => {
                self.was_buffering = true;
                return;
            }
            PlayerState::Seeking | PlayerState::Loading => return,
            _ => {}
        }
        if now_us < self.seek_hold_until_us {
            return;
        }
        self.last_correct_us = now_us;
        let mut force = self.force_next;
        self.force_next = false;
        if self.was_buffering {
            force = true;
            self.was_buffering = false;
        }
        // Not in the old code: a drift the speed nudge cannot remove in reasonable time (it
        // closes 20 ms per second at most) becomes a seek after it has persisted.
        let current = (tpos - p.position_s).abs();
        if current > self.cfg.persist_drift_s {
            let since = *self.drift_over_since_us.get_or_insert(now_us);
            if now_us.saturating_sub(since) >= self.cfg.persist_after_ms * 1000 {
                force = true;
            }
        } else {
            self.drift_over_since_us = None;
        }
        let d = correct(
            &self.cfg.params,
            &Inputs {
                target_s: tpos,
                position_s: p.position_s,
                rate,
                desired_paused: paused,
                force,
                awaiting_seek: self.awaiting_seek,
            },
        );
        self.drift_s = Some(d.drift_s);
        if self.cfg.faults.no_correction {
            self.set_paused(d.paused, out);
            return;
        }
        if let Some(to) = d.seek_to_s {
            // The room keeps moving while the seek is in flight: aim ahead by what the last
            // seeks took (not in the old code; the pure decision above is unchanged).
            let lead = if paused { 0.0 } else { self.seek_lead_s * rate };
            let to = if dur > 0.0 {
                (to + lead).min(dur)
            } else {
                to + lead
            };
            out.push(Action::Player(PlayerCmd::Seek(to)));
            self.seek_started_us = Some(now_us);
            self.seek_target_s = to;
            self.last_seek_cmd_us = now_us;
            self.last_seek_why = format!("now={now_us} target={tpos:.3} pos={:.3} sample={:?} to={to:.3} lead={lead:.3} force={force} rate={rate:.3}", p.position_s, p.sample_us);
            self.seen_seeking = false;
            self.drift_over_since_us = None;
            self.awaiting_seek = false;
            self.seek_hold_until_us = now_us + 400_000;
        }
        self.set_speed(d.speed, out);
        self.set_paused(d.paused, out);
    }

    fn set_speed(&mut self, s: f64, out: &mut Vec<Action>) {
        if self.cmd_speed.is_none_or(|c| (c - s).abs() > 1e-9) {
            self.cmd_speed = Some(s);
            out.push(Action::Player(PlayerCmd::SetSpeed(s)));
        }
    }

    fn set_paused(&mut self, p: bool, out: &mut Vec<Action>) {
        if self.cmd_paused != Some(p) {
            self.cmd_paused = Some(p);
            out.push(Action::Player(PlayerCmd::SetPaused(p)));
        }
    }
}

impl Cowatch {
    #[doc(hidden)]
    pub fn debug_state(&self) -> String {
        format!(
            "src={:?} token={} loaded={} player={:?} reload_at={:?} failed={} finished={} usable={} seek_lead_s={:.3} speed={:?}",
            self.player_src.as_ref().map(|s| s.1.len()),
            self.load_token,
            self.loaded,
            self.player,
            self.reload_at,
            self.failed,
            self.finished,
            self.usable().is_some(),
            self.seek_lead_s,
            self.cmd_speed
        )
    }
}

/// `p` with its position brought up from `p.sample_us` to `now_us`, at `speed`. Only a playing
/// report is moved: not a paused one, not buffering (the position does not advance there), not a
/// seek in flight, and not a sample taken at or before `last_seek_cmd_us` (it describes the
/// timeline from before the discontinuity and must never be carried across it).
#[doc(hidden)]
pub fn project_report(mut p: PlayerReport, now_us: u64, speed: f64, last_seek_cmd_us: u64) -> PlayerReport {
    if let Some(t) = p.sample_us {
        if !p.paused && p.state == PlayerState::Ready && t > last_seek_cmd_us {
            let age = now_us.saturating_sub(t).min(PROJECT_MAX_AGE_US);
            p.position_s += age as f64 / 1e6 * speed;
        }
    }
    p
}
