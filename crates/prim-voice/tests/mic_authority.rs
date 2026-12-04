//! Wiring round 4: the voice process is the authority for mic and deafen. These tests talk
//! to a real voice client through a mock daemon.

mod common;

use std::time::Duration;

use common::*;
use prim_voice::{CaptureSpec, Client, Config};
use room_core::rt::RtMsg;

/// The control messages, as built at the commit under test.
mod fe {
    use room_core::rt::{RtMsg, VoiceCmd};

    /// The mic version the last report carried (the first: a fresh muted process).
    pub fn mic_ver(log: &[(u64, RtMsg)]) -> u64 {
        log.iter()
            .rev()
            .find_map(|(_, m)| match m {
                RtMsg::VoiceReport { mic_ver, .. } => Some(*mic_ver),
                _ => None,
            })
            .unwrap_or(prim_voice::control::version(77, 1))
    }

    pub fn unmute(req: u32, ver: u64) -> RtMsg {
        RtMsg::VoiceControl { req, cmd: VoiceCmd::Mic { live: true, expect: ver } }
    }

    pub fn mute(req: u32) -> RtMsg {
        RtMsg::VoiceControl { req, cmd: VoiceCmd::Mic { live: false, expect: 0 } }
    }
}

/// A Mute's acknowledgement is the last thing the encoder does before going quiet: no
/// frame (no fade tail, no end marker) reaches the wire after voice reports the Mute
/// applied, until an Unmute is accepted. Checked over several mute/unmute rounds, in the
/// order the daemon reads the socket.
#[test]
fn a_mute_ack_is_the_last_thing_on_the_wire() {
    let (mock, conn) = Mock::spawn(key(9), false);
    let c = Client::start(
        conn,
        Config {
            capture: CaptureSpec::ToneAuto,
            incarnation: Some(77),
            start_muted: true,
            ..Config::default()
        },
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let mut log: Vec<(u64, RtMsg)> = Vec::new();
    for round in 0..5u32 {
        let (u, m) = (10 + 2 * round, 11 + 2 * round);
        log.extend(mock.drain());
        mock.send(&fe::unmute(u, fe::mic_ver(&log)));
        std::thread::sleep(Duration::from_millis(300 + 37 * round as u64));
        mock.send(&fe::mute(m));
        std::thread::sleep(Duration::from_millis(300));
        log.extend(mock.drain());
    }
    c.stop();
    let mut muted_at = None;
    let mut frames_live = 0;
    for (i, (_, msg)) in log.iter().enumerate() {
        match msg {
            RtMsg::VoiceReport { ack, .. } if *ack >= 10 && ack % 2 == 1 => muted_at = Some((*ack, i)),
            RtMsg::VoiceReport { ack, .. } if *ack >= 10 && ack % 2 == 0 => muted_at = None,
            RtMsg::VoiceOut { env, .. } => {
                assert!(
                    muted_at.is_none(),
                    "a frame (seq {}) reached the wire after voice acknowledged Mute {:?}",
                    env.seq,
                    muted_at
                );
                frames_live += 1;
            }
            _ => {}
        }
    }
    assert!(frames_live >= 5 * 10, "a live mic sends frames: {frames_live}");
}

// ---- seeded many-writer interleavings at the control handler ---------------------------
//
// Several senders (the Godot menu, `prim ui`, `prim ctl`, a stale CLI) send Mute, Unmute,
// Deafen and Undeafen, each built from the version they last saw, at random times. The
// network delays, reorders and duplicates them; voice's own safety mute and voice restarts
// (a fresh process, fresh incarnation, muted) happen in between, and a message for a dead
// process reaches its successor. Ground truth is kept beside the handler: each sender
// remembers which process and which point of its mic history it saw. Invariant: whenever
// the encoder would send (the mic is live), the last applied mic command in this process
// was an Unmute whose sender's view was still current when it was applied.
//
// The checker is shown to catch the designs that were rejected (last write wins, no
// compare-and-set, a safety mute that keeps the version, versions without the incarnation)
// before its pass on the real handler is trusted.

use prim_voice::control::{version, Authority, Verdict};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

/// A mic/deafen decision rule, as voice runs it.
trait Handler {
    fn mic(&mut self, live: bool, expect: u64) -> bool;
    fn deafen(&mut self, on: bool, expect: u64) -> bool;
    fn safety_mute(&mut self) -> bool;
    /// Voice lost its link to the daemon. `true` when that closed a live mic.
    fn link_lost(&mut self) -> bool;
    fn mic_ver(&self) -> u64;
    fn deaf_ver(&self) -> u64;
    fn mic_live(&self) -> bool;
}

/// The real one.
struct Real(Authority);

impl Handler for Real {
    fn mic(&mut self, live: bool, expect: u64) -> bool {
        self.0.mic(live, expect) == Verdict::Applied
    }
    fn deafen(&mut self, on: bool, expect: u64) -> bool {
        self.0.deafen(on, expect) == Verdict::Applied
    }
    fn safety_mute(&mut self) -> bool {
        self.0.safety_mute()
    }
    fn link_lost(&mut self) -> bool {
        // 0f514d5: losing the link changes nothing; voice reconnects with its old state.
        false
    }
    fn mic_ver(&self) -> u64 {
        self.0.mic_ver()
    }
    fn deaf_ver(&self) -> u64 {
        self.0.deaf_ver()
    }
    fn mic_live(&self) -> bool {
        self.0.mic_live
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    /// a942bf1's shape at the handler: every command applies.
    LastWriteWins,
    /// Versions are kept but an Unmute is accepted from any version not newer than now.
    NoCompareAndSet,
    /// The safety mute changes the state without taking a new version.
    SafetyKeepsVersion,
    /// The counter alone: a new process starts again at 1.
    NoIncarnation,
    /// Losing the daemon link leaves the mic as it was (voice comes back live).
    NoLinkLossMute,
}

struct Faulty {
    fault: Fault,
    inc: u32,
    n: u64,
    dn: u64,
    live: bool,
    deaf: bool,
}

impl Faulty {
    fn ver(&self, n: u64) -> u64 {
        if self.fault == Fault::NoIncarnation {
            n
        } else {
            version(self.inc, n)
        }
    }
}

impl Handler for Faulty {
    fn mic(&mut self, live: bool, expect: u64) -> bool {
        let ok = match self.fault {
            Fault::LastWriteWins => true,
            Fault::NoCompareAndSet => !live || expect <= self.mic_ver(),
            _ => !live || expect == self.mic_ver(),
        };
        if ok {
            self.live = live;
            self.n += 1;
        }
        ok
    }
    fn deafen(&mut self, on: bool, expect: u64) -> bool {
        let ok = on || expect == self.deaf_ver() || self.fault == Fault::LastWriteWins;
        if ok {
            self.deaf = on;
            self.dn += 1;
        }
        ok
    }
    fn safety_mute(&mut self) -> bool {
        if !self.live {
            return false;
        }
        self.live = false;
        if self.fault != Fault::SafetyKeepsVersion {
            self.n += 1;
        }
        true
    }
    fn link_lost(&mut self) -> bool {
        let was = self.live;
        if self.fault != Fault::NoLinkLossMute {
            self.live = false;
            self.n += 1;
        }
        was && !self.live
    }
    fn mic_ver(&self) -> u64 {
        self.ver(self.n)
    }
    fn deaf_ver(&self) -> u64 {
        self.ver(self.dn)
    }
    fn mic_live(&self) -> bool {
        self.live
    }
}

/// Where in the world a sender's view was taken: (process, mic history length).
type Truth = (u32, u32);

#[derive(Clone, Copy, Debug)]
enum Op {
    Mic(bool),
    Deaf(bool),
}

#[derive(Clone, Copy, Debug)]
struct Msg {
    at: u64,
    op: Op,
    expect: u64,
    truth: Truth,
    from: usize,
}

#[derive(Clone, Copy, Debug, Default)]
struct View {
    mic_ver: u64,
    deaf_ver: u64,
    truth: Truth,
}

/// One seeded run. `Err` names the first violation.
fn run(seed: u64, make: &dyn Fn(u32) -> Box<dyn Handler>) -> Result<RunStats, String> {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut proc_id: u32 = 0;
    let inc = |rng: &mut Rng| (rng.next() as u32).max(1);
    let mut h = make(inc(&mut rng));
    let mut hist: u32 = 0;
    // The last applied mic command in this process: (live, its sender's view was current).
    let mut last: Option<(bool, bool)> = None;
    let senders = 2 + rng.below(4) as usize;
    let mut views = vec![View { mic_ver: h.mic_ver(), deaf_ver: h.deaf_ver(), truth: (0, 0) }; senders];
    let mut net: Vec<Msg> = Vec::new();
    let mut st = RunStats::default();
    // Voice's link to the daemon is down until this step. While it is down a press reaches
    // no voice: the session answers a Mute "nothing is sending" (accepted) and refuses an
    // Unmute.
    let mut link_down_until: Option<u64> = None;
    let steps = 200 + rng.below(400);
    for now in 0..steps {
        match rng.below(100) {
            // a sender refreshes its view (a status poll, a reply); with the link down the
            // session has nothing newer to show
            0..=24 if link_down_until.is_none() => {
                let s = rng.below(senders as u64) as usize;
                views[s] = View { mic_ver: h.mic_ver(), deaf_ver: h.deaf_ver(), truth: (proc_id, hist) };
            }
            // a sender presses something, built from its view, delivered later
            25..=64 => {
                let s = rng.below(senders as u64) as usize;
                let v = views[s];
                let (op, expect) = match rng.below(10) {
                    0..=3 => (Op::Mic(false), 0),
                    4..=7 => (Op::Mic(true), v.mic_ver),
                    8 => (Op::Deaf(true), 0),
                    _ => (Op::Deaf(false), v.deaf_ver),
                };
                let m = Msg { at: now + rng.below(40), op, expect, truth: v.truth, from: s };
                net.push(m);
                if rng.chance(15) {
                    // a retry of the same request
                    net.push(Msg { at: m.at + 1 + rng.below(30), ..m });
                }
            }
            // voice's own safety mute
            65..=69 => {
                if h.safety_mute() {
                    hist += 1;
                    last = Some((false, true));
                    st.safety += 1;
                }
            }
            // the voice process is replaced: a fresh one, muted
            70 => {
                proc_id += 1;
                h = make(inc(&mut rng));
                hist = 0;
                last = None;
                link_down_until = None;
                st.restarts += 1;
            }
            // voice loses its link to the daemon (a daemon restart, a stall past the lease)
            71..=72 if link_down_until.is_none() => {
                link_down_until = Some(now + 1 + rng.below(20));
                st.link_losses += 1;
                if h.link_lost() {
                    hist += 1;
                    last = Some((false, true));
                }
            }
            _ => {}
        }
        if link_down_until.is_some_and(|t| t <= now) {
            link_down_until = None;
        }
        // deliver what is due, in random order (reordering)
        let mut due: Vec<Msg> = Vec::new();
        net.retain(|m| {
            if m.at <= now {
                due.push(*m);
                false
            } else {
                true
            }
        });
        while !due.is_empty() {
            let m = due.swap_remove(rng.below(due.len() as u64) as usize);
            if link_down_until.is_some() {
                // Nothing reached voice. An accepted Mute is part of what the person did.
                if let Op::Mic(false) = m.op {
                    hist += 1;
                    last = Some((false, true));
                    st.lost_mutes += 1;
                }
                continue;
            }
            match m.op {
                Op::Mic(live) => {
                    let mic_before = h.mic_live();
                    if h.mic(live, m.expect) {
                        let fresh = m.truth == (proc_id, hist);
                        hist += 1;
                        last = Some((live, fresh));
                        if live {
                            st.unmutes += 1;
                            if !fresh {
                                return Err(format!(
                                    "step {now}: an Unmute from sender {} made at {:?} was applied at {:?} \
                                     (mic was live: {mic_before})",
                                    m.from,
                                    m.truth,
                                    (proc_id, hist - 1)
                                ));
                            }
                        }
                    } else {
                        st.refused += 1;
                    }
                }
                Op::Deaf(on) => {
                    let (l, v) = (h.mic_live(), h.mic_ver());
                    h.deafen(on, m.expect);
                    if (h.mic_live(), h.mic_ver()) != (l, v) {
                        return Err(format!("step {now}: a deafen command changed the mic"));
                    }
                }
            }
        }
        // whenever the encoder would send
        if h.mic_live() && last != Some((true, true)) {
            return Err(format!("step {now}: the mic is live but the last mic command was {last:?}"));
        }
    }
    Ok(st)
}

#[derive(Default, Debug)]
struct RunStats {
    unmutes: u64,
    refused: u64,
    safety: u64,
    restarts: u64,
    link_losses: u64,
    lost_mutes: u64,
}

fn real(inc: u32) -> Box<dyn Handler> {
    Box::new(Real(Authority::new(inc, false, false)))
}

fn faulty(fault: Fault) -> impl Fn(u32) -> Box<dyn Handler> {
    move |inc| Box::new(Faulty { fault, inc, n: 1, dn: 1, live: false, deaf: false })
}

#[test]
fn many_writers_never_open_the_mic_from_a_stale_view() {
    let mut total = RunStats::default();
    for seed in 0..3000 {
        let st = run(seed, &real).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        total.unmutes += st.unmutes;
        total.refused += st.refused;
        total.safety += st.safety;
        total.restarts += st.restarts;
        total.link_losses += st.link_losses;
        total.lost_mutes += st.lost_mutes;
    }
    // Not vacuous: the runs opened the mic, refused stale presses, safety-muted, restarted.
    assert!(
        total.unmutes > 5_000 && total.refused > 10_000 && total.safety > 1_000 && total.restarts > 1_000
            && total.link_losses > 1_000
            && total.lost_mutes > 1_000,
        "{total:?}"
    );
}

#[test]
fn the_checker_catches_each_rejected_design() {
    for fault in [Fault::LastWriteWins, Fault::NoCompareAndSet, Fault::SafetyKeepsVersion, Fault::NoIncarnation, Fault::NoLinkLossMute] {
        let make = faulty(fault);
        let caught = (0..3000).filter(|s| run(*s, &make).is_err()).count();
        assert!(caught > 0, "{fault:?} was never caught");
        eprintln!("{fault:?}: caught in {caught} of 3000 seeds");
    }
}
