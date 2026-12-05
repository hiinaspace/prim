//! The voice client: handshake, then the reader, encoder, capture, mixer, output,
//! device-manager and stats threads.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use room_core::rt::Role;
use serde_json::Value;

use crate::capture;
use crate::clock::mono_us;
use crate::config::Config;
use crate::control::Control;
use crate::ring::Ring;
use crate::rtio::{handshake, Link, RtConn};
use crate::seats::Seats;
use crate::shared::{ExitReason, GenSync, Senders, Shared, Stats, SAMPLE_RATE};

/// The audio devices the settings need would not open at start (exit code 6).
#[derive(Debug)]
pub struct DeviceOpenError(pub String);

impl std::fmt::Display for DeviceOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for DeviceOpenError {}

pub struct Client {
    sh: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

fn random_incarnation() -> Result<u32> {
    loop {
        let mut b = [0u8; 4];
        getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("entropy: {e}"))?;
        let n = u32::from_le_bytes(b);
        if n != 0 {
            return Ok(n);
        }
    }
}

impl Client {
    /// Take the `voice` lease over `conn` and start rendering and sending.
    pub fn start(conn: RtConn, cfg: Config) -> Result<Client> {
        let incarnation = match cfg.incarnation {
            Some(i) => i,
            None => random_incarnation()?,
        };
        let ctl = Control::new(&cfg);
        let flags = ctl.wire_flags(&cfg);
        let lease = handshake(&conn, Role::Voice, cfg.takeover, incarnation, flags)
            .map_err(anyhow::Error::new)
            .context("voice lease")?;
        let generator = capture::generator(&cfg.capture, incarnation)?;
        let seats = Seats::new(lease.self_key, cfg.seats.clone());
        let (ctl_tx, ctl_rx) = std::sync::mpsc::channel();
        let sh = Arc::new(Shared {
            link: Link::new(conn),
            ctl,
            ctl_tx: Mutex::new(ctl_tx),
            self_key: lease.self_key,
            incarnation,
            start_us: mono_us(),
            stats: Stats::new(),
            senders: Mutex::new(Senders::default()),
            seats: Mutex::new(seats),
            poses: crate::poses::PoseBook::default(),
            listener: Mutex::new(None),
            tones: Mutex::new(Vec::new()),
            shutdown: AtomicBool::new(false),
            exit: Mutex::new(None),
            out_ring: Ring::new(SAMPLE_RATE as usize), // 0.5 s of stereo
            cap_ring: Ring::new(SAMPLE_RATE as usize * 2),
            gen: GenSync {
                device_gen: AtomicU32::new(0),
                ack: AtomicU32::new(0),
                capture_rate: AtomicU32::new(SAMPLE_RATE),
                reopen: AtomicBool::new(false),
                out_cb_us: AtomicU64::new(0),
                in_cb_us: AtomicU64::new(0),
                last_error: Mutex::new(String::new()),
                switch: Default::default(),
            },
            primed: AtomicBool::new(false),
            out_burst: AtomicUsize::new(0),
            last_send_us: AtomicU64::new(mono_us()),
            loopback: crate::loopback::Loopback::new(std::env::var_os("PRIM_VOICE_TEST_LEAK_LOOPBACK").is_some()),
            cfg,
        });

        let mut threads = Vec::new();
        // Devices first: they decide the capture rate the encoder starts with.
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        {
            let sh2 = sh.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("voice-devices".into())
                    .spawn(move || device_manager(sh2, ready_tx))?,
            );
        }
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                sh.stop(ExitReason::Stopped);
                for t in threads {
                    let _ = t.join();
                }
                return Err(anyhow::Error::new(DeviceOpenError(e)));
            }
            Err(_) => {
                sh.stop(ExitReason::Stopped);
                anyhow::bail!("audio devices did not open within 10 s");
            }
        }
        if let Some(g) = generator {
            threads.push(capture::spawn_synthetic(sh.clone(), g));
        }
        threads.push(crate::control::spawn(sh.clone(), ctl_rx));
        sh.send_cmd(crate::control::Cmd::Announce);
        threads.push(crate::send::spawn(sh.clone()));
        threads.push(crate::recv::spawn(sh.clone()));
        if let Some(path) = sh.cfg.room_socket.clone().filter(|_| sh.cfg.room_frame) {
            sh.poses.set_keep_last(sh.cfg.test_keep_last_pose);
            threads.push(crate::poses::spawn(sh.clone(), path)?);
        }
        threads.push(crate::mixer::spawn(sh.clone()));
        if let Some(path) = sh.cfg.audio_state.clone() {
            threads.push(crate::devstate::spawn(sh.clone(), path)?);
        }
        if crate::output::needs_pacer(&sh.cfg.output) {
            threads.push(crate::output::spawn_pacer(sh.clone())?);
        }
        if let Some(path) = sh.cfg.stats_path.clone() {
            let sh2 = sh.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("voice-stats".into())
                    .spawn(move || {
                        let mut next = mono_us() + 1_000_000;
                        while !sh2.is_shutdown() {
                            std::thread::sleep(Duration::from_millis(50));
                            if mono_us() >= next {
                                crate::stats::write(&sh2, &path);
                                next += 1_000_000;
                            }
                        }
                    })?,
            );
        }
        Ok(Client { sh, threads })
    }

    pub fn incarnation(&self) -> u32 {
        self.sh.incarnation
    }

    pub fn self_key(&self) -> room_core::ids::Key {
        self.sh.self_key
    }

    /// Reopen the audio devices (SIGUSR1's job); also flushes the capture path.
    pub fn request_device_change(&self) {
        self.sh.gen.reopen.store(true, Ordering::SeqCst);
    }

    /// Why the client is stopping, once it is.
    pub fn exit_reason(&self) -> Option<ExitReason> {
        *self.sh.exit.lock().unwrap()
    }

    /// The current stats document (what `--stats` writes).
    pub fn stats(&self) -> Value {
        crate::stats::snapshot(&self.sh)
    }

    /// A named counter (`drop_age`, `clock_mismatch`, `fence_stale`, ...).
    pub fn counter(&self, name: &str) -> u64 {
        self.sh.stats.counter(name)
    }

    /// Test and probe access: one peer's playout receiver statistics.
    pub fn peer_receiver_stats(
        &self,
        key: &room_core::ids::Key,
    ) -> Option<voice_core::PlayoutStats> {
        let arc = self.sh.senders.lock().unwrap().map.get(key)?.clone();
        let p = arc.lock().unwrap();
        p.receiver.as_ref().map(|r| r.stats())
    }

    pub fn listener_age_p50_us(&self) -> Option<u64> {
        self.sh
            .stats
            .inner
            .lock()
            .unwrap()
            .listener_age_us
            .percentile(50.0)
    }

    /// Stop everything, write the final stats, and return them.
    pub fn stop(self) -> Value {
        let mut this = self;
        this.sh.stop(ExitReason::Stopped);
        let sh = this.sh.clone();
        for t in std::mem::take(&mut this.threads) {
            let _ = t.join();
        }
        if let Some(p) = &sh.cfg.stats_path {
            crate::stats::write(&sh, p);
        }
        crate::stats::snapshot(&sh)
    }
}

/// One direction's stream and its watchdog state.
struct Dir {
    streams: Option<crate::device::Streams>,
    /// Set by the first callback after opening (the stream is then really open).
    opened_us: u64,
    /// Earliest time to try opening again after a failure.
    retry_us: u64,
}

impl Dir {
    fn new() -> Dir {
        Dir { streams: None, opened_us: 0, retry_us: 0 }
    }
}

/// The capture stream should be open: see `Control::wants_capture_stream` and the loopback test.
fn want_capture(sh: &Shared) -> bool {
    sh.ctl.wants_capture_stream() || sh.loopback.recording()
}

const STALL_US: u64 = 300_000;
const FIRST_US: u64 = 1_500_000;
const TICK_GAP_US: u64 = 150_000;
const RETRY_US: u64 = 250_000;

/// Owns the cpal streams (which aren't `Send`). The output stream is open whenever the
/// speakers are wanted; the input stream is open only while the microphone is live, so a
/// muted person has no capture stream. Each direction's state is published to `Control`
/// (and so to the session in every report). A failed open is retried every 250 ms without
/// blocking the loop; a stream error or device-change request reopens whatever is open.
fn device_manager(sh: Arc<Shared>, ready: std::sync::mpsc::Sender<Result<(), String>>) {
    use crate::control::dev;
    let mut out = Dir::new();
    let mut inp = Dir::new();
    // Startup: a device that is wanted and will not open at all ends the process (the
    // supervisor retries with a back-off and shows the reason).
    if sh.ctl.wants_output() {
        match crate::device::open_output(&sh) {
            Ok(s) => {
                out.streams = Some(s);
                out.opened_us = mono_us();
                sh.ctl.audio_out.store(dev::OPENING, Ordering::SeqCst);
            }
            Err(e) => {
                let _ = ready.send(Err(format!("{e:#}")));
                return;
            }
        }
    }
    if sh.ctl.wants_input() {
        match crate::device::open_input(&sh) {
            Ok(s) => {
                inp.streams = Some(s);
                inp.opened_us = mono_us();
                sh.ctl.audio_in.store(dev::OPENING, Ordering::SeqCst);
            }
            Err(e) => {
                let _ = ready.send(Err(format!("{e:#}")));
                return;
            }
        }
    }
    let _ = ready.send(Ok(()));
    let mut last_tick = mono_us();
    // A live device switch in flight: what the selection was before it (put back if the new
    // device will not open).
    let mut trial: [Option<Option<crate::audio::DeviceRef>>; 2] = [None, None];
    // The `open-on-switch` fault's stream (see `devstate::fault`).
    let mut leaked: Option<crate::device::Streams> = None;
    while !sh.is_shutdown() {
        std::thread::sleep(Duration::from_millis(20));
        let now = mono_us();
        // If this thread itself was stopped (SIGSTOP, a stalled host) the callbacks can't
        // be blamed: the baselines restart.
        let starved = now.saturating_sub(last_tick) > TICK_GAP_US;
        last_tick = now;
        if starved {
            out.opened_us = now;
            inp.opened_us = now;
            sh.gen.out_cb_us.store(0, Ordering::Relaxed);
            sh.gen.in_cb_us.store(0, Ordering::Relaxed);
        }
        let before = (sh.ctl.audio_out.load(Ordering::SeqCst), sh.ctl.audio_in.load(Ordering::SeqCst));
        let mut flush = false;
        let mut reopen = sh.gen.reopen.swap(false, Ordering::SeqCst);
        // Watchdog: an open stream that stops calling back is reopened.
        let stuck = |d: &Dir, cb: u64| {
            d.streams.is_some()
                && if cb == 0 {
                    now.saturating_sub(d.opened_us) > FIRST_US
                } else {
                    now.saturating_sub(cb) > STALL_US
                }
        };
        if !starved
            && (stuck(&out, sh.gen.out_cb_us.load(Ordering::Relaxed))
                || stuck(&inp, sh.gen.in_cb_us.load(Ordering::Relaxed)))
        {
            sh.stats.bump("device_stall_reopen");
            *sh.gen.last_error.lock().unwrap() = "the audio device stopped responding".into();
            reopen = true;
        }
        if reopen {
            // Close the old streams first so nothing stale is produced or consumed; the
            // encoder flushes and acknowledges before new samples can arrive.
            let lost = |d: &Dir| d.streams.is_some();
            if lost(&out) {
                sh.ctl.audio_out.store(dev::LOST, Ordering::SeqCst);
            }
            if lost(&inp) {
                sh.ctl.audio_in.store(dev::LOST, Ordering::SeqCst);
            }
            out.streams = None;
            inp.streams = None;
            out.retry_us = 0;
            inp.retry_us = 0;
            flush = true;
        }
        // A device switch asked for by the menu: close that direction's stream, so the open
        // below picks the new selection.
        if let Some(prev) = sh.gen.switch.take_pending(crate::devstate::OUT) {
            if crate::devstate::fault("ignore-switch") {
                settle_switch(&sh, None);
                continue;
            }
            out.streams = None;
            out.retry_us = 0;
            if sh.ctl.wants_output() {
                sh.ctl.audio_out.store(dev::OPENING, Ordering::SeqCst);
                trial[1] = Some(prev);
            } else {
                settle_switch(&sh, None);
            }
        }
        if let Some(prev) = sh.gen.switch.take_pending(crate::devstate::IN) {
            if crate::devstate::fault("ignore-switch") {
                settle_switch(&sh, None);
                continue;
            }
            let was = inp.streams.take().is_some();
            inp.retry_us = 0;
            if want_capture(&sh) {
                if was {
                    sh.ctl.audio_in.store(dev::OPENING, Ordering::SeqCst);
                    flush = true;
                }
                trial[0] = Some(prev);
            } else {
                // Nothing is open (muted, no meter): the new choice is used when it next opens,
                // and no capture stream is made for the sake of a menu.
                if crate::devstate::fault("open-on-switch") {
                    leaked = crate::device::open_input(&sh).ok();
                    std::hint::black_box(&leaked);
                }
                settle_switch(&sh, None);
            }
        }
        // Output.
        if sh.ctl.wants_output() {
            if out.streams.is_none() && now >= out.retry_us {
                if flush {
                    wait_flush(&sh);
                    flush = false;
                }
                sh.out_ring.clear();
                sh.gen.out_cb_us.store(0, Ordering::Relaxed);
                match crate::device::open_output(&sh) {
                    Ok(s) => {
                        out.streams = Some(s);
                        out.opened_us = now;
                        // Until it calls back, the reason it was lost still stands.
                        if sh.ctl.audio_out.load(Ordering::SeqCst) != dev::LOST {
                            sh.ctl.audio_out.store(dev::OPENING, Ordering::SeqCst);
                        }
                        if trial[1].take().is_some() {
                            settle_switch(&sh, None);
                        }
                    }
                    Err(e) => {
                        if let Some(prev) = trial[1].take() {
                            if let Some(a) = &sh.cfg.audio {
                                let bad = a.output();
                                if !crate::devstate::fault("no-rollback") {
                                    a.set_output(prev);
                                }
                                settle_switch(&sh, Some(format!("could not use the speakers {}: {e:#}; kept the previous ones", bad.map(|d| d.name).unwrap_or_default())));
                            }
                            out.retry_us = 0;
                            continue;
                        }
                        // A device chosen while its stream was closed is only tried now. One that will
                        // not open must not wedge voice: use the system default and say so.
                        if let Some(a) = &sh.cfg.audio {
                            if let Some(bad) = a.output() {
                                a.set_output(None);
                                sh.gen.switch.set_notice(format!("could not use the speakers {}: {e:#}; using the system default speakers", bad.name));
                                if let Err(pe) = a.persist() {
                                    eprintln!("prim voice: could not save the audio choices: {pe:#}");
                                }
                                out.retry_us = 0;
                                continue;
                            }
                        }
                        sh.stats.bump("device_open_failures");
                        *sh.gen.last_error.lock().unwrap() = format!("{e:#}");
                        sh.ctl.audio_out.store(dev::FAILED, Ordering::SeqCst);
                        out.retry_us = now + RETRY_US;
                    }
                }
            }
            if out.streams.is_some() && sh.gen.out_cb_us.load(Ordering::Relaxed) != 0 {
                sh.ctl.audio_out.store(dev::OPEN, Ordering::SeqCst);
            }
        } else if out.streams.take().is_some() {
            sh.ctl.audio_out.store(dev::CLOSED, Ordering::SeqCst);
        }
        // Input: only while the microphone is live, a level meter is watching it, or the
        // loopback test records from it.
        if want_capture(&sh) {
            if inp.streams.is_none() && now >= inp.retry_us {
                // Stale samples from before are dropped by the generation change.
                bump_gen(&sh);
                sh.gen.in_cb_us.store(0, Ordering::Relaxed);
                match crate::device::open_input(&sh) {
                    Ok(s) => {
                        inp.streams = Some(s);
                        inp.opened_us = now;
                        if sh.ctl.audio_in.load(Ordering::SeqCst) != dev::LOST {
                            sh.ctl.audio_in.store(dev::OPENING, Ordering::SeqCst);
                        }
                        if trial[0].take().is_some() {
                            settle_switch(&sh, None);
                        }
                    }
                    Err(e) => {
                        if let Some(prev) = trial[0].take() {
                            if let Some(a) = &sh.cfg.audio {
                                let bad = a.input();
                                if !crate::devstate::fault("no-rollback") {
                                    a.set_input(prev);
                                }
                                settle_switch(&sh, Some(format!("could not use the microphone {}: {e:#}; kept the previous one", bad.map(|d| d.name).unwrap_or_default())));
                            }
                            inp.retry_us = 0;
                            continue;
                        }
                        if let Some(a) = &sh.cfg.audio {
                            if let Some(bad) = a.input() {
                                a.set_input(None);
                                sh.gen.switch.set_notice(format!("could not use the microphone {}: {e:#}; using the system default microphone", bad.name));
                                if let Err(pe) = a.persist() {
                                    eprintln!("prim voice: could not save the audio choices: {pe:#}");
                                }
                                inp.retry_us = 0;
                                continue;
                            }
                        }
                        sh.stats.bump("device_open_failures");
                        *sh.gen.last_error.lock().unwrap() = format!("{e:#}");
                        sh.ctl.audio_in.store(dev::FAILED, Ordering::SeqCst);
                        inp.retry_us = now + RETRY_US;
                    }
                }
                flush = false;
            }
            if inp.streams.is_some() && sh.gen.in_cb_us.load(Ordering::Relaxed) != 0 {
                sh.ctl.audio_in.store(dev::OPEN, Ordering::SeqCst);
            }
        } else if inp.streams.take().is_some() {
            sh.ctl.audio_in.store(dev::CLOSED, Ordering::SeqCst);
            flush = true;
        } else if sh.ctl.audio_in.load(Ordering::SeqCst) != dev::CLOSED {
            sh.ctl.audio_in.store(dev::CLOSED, Ordering::SeqCst);
        }
        if flush {
            wait_flush(&sh);
        }
        let after = (sh.ctl.audio_out.load(Ordering::SeqCst), sh.ctl.audio_in.load(Ordering::SeqCst));
        if after.0 == dev::OPEN && after.1 != dev::FAILED {
            sh.gen.last_error.lock().unwrap().clear();
        }
        if before != after {
            sh.send_cmd(crate::control::Cmd::Announce);
        }
    }
}

/// A live device switch is over: keep the new choice (write it down) or, on `Some(why)`, the
/// manager has already put the old one back; either way the menu is told.
fn settle_switch(sh: &Shared, err: Option<String>) {
    if err.is_none() {
        if let Some(a) = &sh.cfg.audio {
            if let Err(e) = a.persist() {
                eprintln!("prim voice: could not save the audio choices: {e:#}");
                // The switch worked; what could not be kept is the choice for next time.
                sh.gen.switch.settle(None);
                sh.gen.switch.set_notice(format!("could not save the audio choices: {e:#}"));
                return;
            }
        }
    }
    sh.gen.switch.settle(err);
}

fn bump_gen(sh: &Shared) -> u32 {
    sh.gen.device_gen.fetch_add(1, Ordering::SeqCst) + 1
}

/// Bump the device generation and wait (briefly) for the encoder to flush and acknowledge.
fn wait_flush(sh: &Shared) {
    let g = bump_gen(sh);
    let deadline = mono_us() + 500_000;
    while sh.gen.ack.load(Ordering::SeqCst) != g && mono_us() < deadline && !sh.is_shutdown() {
        std::thread::sleep(Duration::from_millis(2));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.sh.stop(ExitReason::Stopped);
    }
}
