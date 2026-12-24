//! The host of the cowatch arbiter (`prim_cowatch::arbiter`): connects to the room daemon, carries its
//! events in and the arbiter's writes, replies and probes out. Runs wherever the daemon runs: a thread
//! of `prim session` ([`spawn`]), or `prim cowatch-arbiter` beside a bare daemon. One per daemon: a
//! lock file beside the room socket keeps a second from acting (it waits and takes over if the first
//! goes).

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use data_encoding::{BASE64, HEXLOWER};
use prim_client::transport::LocalTransport;
use prim_client::wire::{Event as W, ReplyJson, Request};
use prim_client::{Client, ClientEvent};
use prim_cowatch::arbiter::{ArbConfig, ArbEvent, Arbiter};
use prim_cowatch::wire::CH_ARBITER;
use prim_cowatch::{Action, CoordState, CoordView, Dest, MemberState};

use crate::host::{hex_key, mono_us, now_ms, rec_of, status_coord, Rec};

/// The lock that makes one arbiter per daemon: `<room socket>.arbiter.lock`.
pub fn lock_path(socket: &Path) -> PathBuf {
    // One lock per daemon however its socket was named (relative, through a symlink).
    // The directory, not the socket: the socket may not exist yet when a process starts.
    let socket = match (socket.parent().map(|d| if d.as_os_str().is_empty() { Path::new(".") } else { d }), socket.file_name()) {
        (Some(d), Some(f)) => d.canonicalize().map(|d| d.join(f)).unwrap_or_else(|_| socket.to_path_buf()),
        _ => socket.to_path_buf(),
    };
    let mut p = socket.as_os_str().to_owned();
    p.push(".arbiter.lock");
    PathBuf::from(p)
}

/// Take the per-daemon lock, waiting while another arbiter holds it. None when stopped meanwhile.
fn take_lock(socket: &Path, stop: &AtomicBool) -> Option<File> {
    let path = lock_path(socket);
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if let Ok(f) = File::options().create(true).truncate(false).write(true).open(&path) {
            if f.try_lock().is_ok() {
                return Some(f);
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Run the arbiter for the daemon at `socket` on a thread, reconnecting whenever the daemon goes
/// and comes back, until `stop` is set.
pub fn spawn(socket: PathBuf, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("cowatch-arbiter".into())
        .spawn(move || {
            let Some(_lock) = take_lock(&socket, &stop) else { return };
            while !stop.load(Ordering::Relaxed) {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_once(&socket, &stop)));
                match r {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => eprintln!("cowatch arbiter: {e:#}"),
                    Err(_) => eprintln!("cowatch arbiter: panicked; starting again"),
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        })
        .expect("spawn the cowatch arbiter thread")
}

/// `prim cowatch-arbiter [--socket PATH]`: the arbiter in the foreground (tests, bare daemons).
pub fn run_cli(socket: PathBuf, stop: &'static AtomicBool) -> Result<()> {
    let Some(_lock) = take_lock(&socket, stop) else { return Ok(()) };
    eprintln!("cowatch arbiter: holding {}", lock_path(&socket).display());
    while !stop.load(Ordering::Relaxed) {
        if let Err(e) = run_once(&socket, stop) {
            eprintln!("cowatch arbiter: {e:#}");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Pending {
    Write(u64),
    Status,
    SyncPoll,
}

/// One connection's life: until the daemon goes away (Ok) or `stop`.
fn run_once(socket: &Path, stop: &AtomicBool) -> Result<()> {
    let client = Client::start(LocalTransport::new(socket));
    let t0 = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        match client.recv_timeout(Duration::from_millis(200)) {
            Some(ClientEvent::Connected) => break,
            _ if t0.elapsed() > Duration::from_secs(5) => return Ok(()), // no daemon yet; the caller retries
            _ => {}
        }
    }
    let status = match client.call(|req| Request::Status { req }, Duration::from_secs(5))? {
        ReplyJson::Status { status } => status,
        other => bail!("status: {other:?}"),
    };
    let me = status.get("me").and_then(|v| v.as_str()).and_then(hex_key).context("daemon status has no member key")?;
    client.register_channel(CH_ARBITER)?;
    let mut subs: HashMap<u32, &'static str> = HashMap::new();
    for (pat, kind) in [("room/playback", "room"), ("room/queue", "qroom"), ("member/*/cowseen", "seen")] {
        subs.insert(client.subscribe(pat)?, kind);
    }
    let mut cfg = ArbConfig::new(me, now_ms());
    cfg.shared_queue = crate::host::shared_queue_enabled();
    let mut h = ArbHost { client, arb: Arbiter::new(cfg), pending: HashMap::new(), subs, snaps: Default::default(), synced: false };
    h.feed(ArbEvent::Coordinator(status_coord(&status)));
    h.feed(ArbEvent::DaemonSynced(status.get("synced").and_then(|v| v.as_bool()).unwrap_or(true)));
    let mut last_tick = Instant::now();
    let mut last_status = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut idle = true;
        while let Some(e) = h.client.try_recv() {
            idle = false;
            match e {
                ClientEvent::Disconnected => return Ok(()),
                ClientEvent::Connected => {
                    if let Ok(req) = h.client.status() {
                        h.pending.insert(req, Pending::Status);
                    }
                }
                ClientEvent::Unknown(_) => {}
                ClientEvent::Event(ev) => h.daemon_event(ev)?,
            }
        }
        // The daemon's sync with its peers changes without an event: ask once a second.
        if last_status.elapsed() >= Duration::from_secs(1) {
            last_status = Instant::now();
            if let Ok(req) = h.client.status() {
                h.pending.insert(req, Pending::SyncPoll);
            }
        }
        if last_tick.elapsed() >= Duration::from_millis(100) {
            last_tick = Instant::now();
            h.feed(ArbEvent::Tick);
        } else if idle {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

struct ArbHost {
    client: Client,
    arb: Arbiter,
    pending: HashMap<u64, Pending>,
    subs: HashMap<u32, &'static str>,
    snaps: std::collections::HashSet<&'static str>,
    synced: bool,
}

impl ArbHost {
    fn feed(&mut self, ev: ArbEvent) {
        let mut q = vec![ev];
        while let Some(ev) = q.pop() {
            let acts = self.arb.handle(mono_us(), ev);
            for a in acts {
                match a {
                    Action::Write { token, name, value, .. } => match self.client.write("room", name, false, false, &value) {
                        Ok(req) => {
                            self.pending.insert(req, Pending::Write(token));
                        }
                        Err(_) => q.push(ArbEvent::WriteResult { token, ok: false }),
                    },
                    Action::Send { to, payload, .. } => {
                        let to = match to {
                            Dest::Coordinator => "coordinator".to_string(),
                            Dest::Member(k) => HEXLOWER.encode(&k),
                        };
                        let _ = self.client.send(&to, prim_cowatch::wire::message_channel(&payload), true, &payload);
                    }
                    Action::Datagram { to, payload } => {
                        let ch = prim_cowatch::arbiter::datagram_channel(&payload);
                        let _ = self.client.send_datagram(&HEXLOWER.encode(&to), ch, &payload, 500);
                    }
                    Action::Player(_) | Action::Notice(_) => {}
                }
            }
        }
    }

    fn daemon_event(&mut self, ev: W) -> Result<()> {
        match ev {
            W::Reply { req, reply } => match (self.pending.remove(&req), reply) {
                (Some(Pending::Write(token)), r) => self.feed(ArbEvent::WriteResult { token, ok: r == ReplyJson::Ok }),
                (Some(Pending::Status), ReplyJson::Status { status }) => {
                    self.feed(ArbEvent::DaemonSynced(status.get("synced").and_then(|v| v.as_bool()).unwrap_or(true)));
                    self.feed(ArbEvent::Coordinator(status_coord(&status)));
                }
                (Some(Pending::SyncPoll), ReplyJson::Status { status }) => {
                    self.feed(ArbEvent::DaemonSynced(status.get("synced").and_then(|v| v.as_bool()).unwrap_or(true)));
                }
                _ => {}
            },
            W::Message { from, channel, payload } if channel == CH_ARBITER => {
                if let (Some(from), Ok(payload)) = (hex_key(&from), BASE64.decode(payload.as_bytes())) {
                    self.feed(ArbEvent::Message { from, payload });
                }
            }
            W::Datagram { from, channel, payload, .. } if channel == CH_ARBITER => {
                if let (Some(from), Ok(payload)) = (hex_key(&from), BASE64.decode(payload.as_bytes())) {
                    self.feed(ArbEvent::Datagram { from, payload });
                }
            }
            W::Member { key, what } => {
                if let Some(key) = hex_key(&key) {
                    let state = match what.as_str() {
                        "joined" | "online" => MemberState::Online,
                        "offline" => MemberState::Offline,
                        "unresponsive" => MemberState::Unresponsive,
                        _ => MemberState::Removed,
                    };
                    self.feed(ArbEvent::Member { key, state });
                }
            }
            W::Coordinator { change, generation, term, holder } => {
                if let Some(holder) = hex_key(&holder) {
                    let state = match change.as_str() {
                        "left" => CoordState::Left,
                        "unresponsive" => CoordState::Unresponsive,
                        _ => CoordState::Live,
                    };
                    self.feed(ArbEvent::Coordinator(Some(CoordView { generation, term, holder, state })));
                }
            }
            W::Updates { sub, updates } => {
                let Some(kind) = self.subs.get(&sub).copied() else { return Ok(()) };
                for u in updates {
                    let Some(r) = rec_of(kind, u) else { continue };
                    let ev = match r {
                        Rec::SnapshotDone(k) => {
                            self.snaps.insert(k);
                            if !self.synced && self.subs.values().all(|k| self.snaps.contains(k)) {
                                self.synced = true;
                                ArbEvent::Synced
                            } else {
                                continue;
                            }
                        }
                        Rec::Reset("room") => ArbEvent::PlaybackReset,
                        Rec::Reset("qroom") => ArbEvent::QueueReset,
                        Rec::Reset(_) => ArbEvent::SeenReset,
                        Rec::Value { kind: "room", writer, version, value } => ArbEvent::Playback { writer, version, value },
                        Rec::Value { kind: "qroom", writer, version, value } => ArbEvent::Queue { writer, version, value },
                        Rec::Value { writer, value, .. } => ArbEvent::Seen { writer, value },
                        Rec::Removed { kind: "room", .. } => ArbEvent::PlaybackRemoved,
                        Rec::Removed { kind: "qroom", .. } => ArbEvent::QueueRemoved,
                        Rec::Removed { writer: Some(writer), .. } => ArbEvent::SeenRemoved { writer },
                        Rec::Removed { .. } => continue,
                    };
                    self.feed(ev);
                }
            }
            W::Removed => bail!("this computer was removed from the room"),
            _ => {}
        }
        Ok(())
    }
}
