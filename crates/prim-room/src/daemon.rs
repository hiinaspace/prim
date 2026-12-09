//! Glue: state dir + identity + transport + `Room` + driver + local socket.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use room_core::api::{Config, Timing};
use room_core::frame::caps;
use room_core::ids::{Identity, Key, Now, RoomId};
use room_core::room::{Persisted, Room};
use room_core::token::InviteToken;
use tokio::task::JoinHandle;

use crate::driver::{Driver, DriverConfig, DriverHandle};
use crate::local;
use crate::rt::{self, RtLane, RtOptions, RtShared};
use crate::state::{self, StateDir};
use crate::transport::Transport;

pub enum Start {
    /// Found a new room; `meta` is the genesis metadata (a petname hint).
    Found { meta: Vec<u8> },
    /// Join with an invite token (text form).
    Join(String),
    /// Resume the room in the state dir.
    Resume,
}

/// What can be known about a start before anything is created or any room given up: a bad token,
/// a state dir that already holds a room (join, found: "use resume"), a resume with no saved room.
/// Nothing here depends on another peer. `Daemon::start` runs it, and so does the session before
/// it lets a join or resume replace the implicit room, so the two cannot disagree.
pub fn preflight(start: &Start, state_dir: Option<&Path>, resume_room: Option<RoomId>) -> Result<()> {
    let token = match start {
        Start::Join(t) => Some(InviteToken::decode(t).map_err(|e| anyhow::anyhow!("bad invite token: {e}"))?),
        _ => None,
    };
    let dir: Option<PathBuf> = match (state_dir, start) {
        (Some(p), _) => Some(p.to_path_buf()),
        (None, Start::Found { .. }) => None, // a fresh staging dir
        (None, Start::Join(_)) => token.as_ref().map(|t| state::room_dir(&t.room)),
        (None, Start::Resume) => match resume_room {
            Some(r) => Some(state::room_dir(&r)),
            None => bail!("resume needs a state dir or a room id"),
        },
    };
    let room_bin = dir.as_ref().map(|d| d.join("room.bin"));
    let stored = room_bin.as_ref().is_some_and(|p| p.is_file());
    match start {
        Start::Found { .. } | Start::Join(_) if stored => {
            bail!("{} already holds a room; use resume", dir.unwrap().display())
        }
        Start::Resume if !stored => bail!("nothing to resume: no room.bin in the state dir"),
        Start::Resume => {
            // The daemon decodes the saved room next: one that does not decode cannot be resumed.
            let room_bin = room_bin.unwrap();
            let bytes = std::fs::read(&room_bin).context("room.bin")?;
            let p = Persisted::decode(&bytes).map_err(|e| anyhow::anyhow!("room.bin: {e}"))?;
            // The same files the daemon reads before it builds the room: a key that is not 32
            // bytes or a counter that is not 4 cannot be resumed from.
            let sibling = |n: &str| room_bin.with_file_name(n);
            let secret = match std::fs::read(sibling("identity.key")) {
                Ok(b) => <[u8; 32]>::try_from(b.as_slice()).map_err(|_| anyhow::anyhow!("identity.key is not 32 bytes"))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => [1u8; 32], // the daemon makes one
                Err(e) => return Err(anyhow::Error::new(e).context("identity.key")),
            };
            let incarnation = match std::fs::read(sibling("incarnation")) {
                Ok(b) => u32::from_le_bytes(<[u8; 4]>::try_from(b.as_slice()).map_err(|_| anyhow::anyhow!("incarnation is not 4 bytes"))?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => return Err(anyhow::Error::new(e).context("incarnation")),
            };
            // And the room itself, built the way `Room::resume` will build it (genesis, records,
            // state), on a throwaway configuration.
            let config = Config {
                identity: Identity::from_secret(secret),
                member_incarnation: incarnation.saturating_add(1),
                daemon_incarnation: 1,
                entropy_seed: [0u8; 32],
                timing: Timing::default(),
                caps: caps::R0,
            };
            Room::resume(config, p, now()).map_err(|e| anyhow::anyhow!("room.bin: {e}"))?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The flags of `prim room` that take a value (the rest are booleans).
pub const ROOM_VALUED: &[&str] =
    &["state-dir", "socket", "rt-socket", "rt-clock-offset-us", "relay", "bind", "peer-addr", "meta", "dns"];

/// What a `prim room` argument list (`found|join|resume ...`) asks to start, and where its state
/// is: parsed once, here, for the daemon and for anyone who must predict what the daemon will say.
pub struct Target {
    pub start: Start,
    pub state_dir: Option<PathBuf>,
    pub resume_room: Option<RoomId>,
}

pub fn target_from_args(args: &crate::args::Args) -> Result<Target> {
    let state_dir = args.value("state-dir").map(PathBuf::from);
    let mut resume_room = None;
    let start = match args.positional.first().map(String::as_str) {
        Some("found") => Start::Found { meta: args.value("meta").unwrap_or("").as_bytes().to_vec() },
        Some("join") => Start::Join(args.positional.get(1).context("join needs an invite token")?.clone()),
        Some("resume") => {
            if state_dir.is_none() {
                let hex = args.positional.get(1).context("resume needs a room id (hex)")?;
                resume_room = Some(RoomId::from_hex(hex).context("bad room id")?);
            }
            Start::Resume
        }
        Some(other) => bail!("unknown mode {other:?} (found, join or resume)"),
        None => bail!("no mode (found, join or resume)"),
    };
    Ok(Target { start, state_dir, resume_room })
}

/// [`preflight`] for a `prim room` argument list, read the way the daemon reads it.
pub fn preflight_args(args: Vec<String>) -> Result<()> {
    let a = crate::args::Args::parse(args, ROOM_VALUED)?;
    let t = target_from_args(&a)?;
    preflight(&t.start, t.state_dir.as_deref(), t.resume_room)
}

pub struct DaemonOpts {
    /// Explicit state dir. Otherwise `$XDG_STATE_HOME/prim/rooms/<room-hex>/`.
    pub state_dir: Option<PathBuf>,
    /// Room to resume when `state_dir` is not given.
    pub resume_room: Option<RoomId>,
    /// Local API socket. `None` runs without one (tests drive the handle directly).
    pub socket: Option<PathBuf>,
    pub timing: Timing,
    pub persist_debounce: Duration,
    /// Realtime voice socket (`rt.sock`). `None` runs without the voice lane.
    pub rt_socket: Option<PathBuf>,
    /// Fault hook: added to every `received_at_mono_us` the lane hands out.
    pub rt_clock_offset_us: i64,
    /// Called before an invite is minted, to open a room that listens on loopback only to the
    /// network. `None`: the transport is reachable from the start.
    pub net: Option<local::NetSwitch>,
}

impl Default for DaemonOpts {
    fn default() -> Self {
        Self {
            state_dir: None,
            resume_room: None,
            socket: None,
            timing: Timing::default(),
            persist_debounce: Duration::from_millis(500),
            rt_socket: None,
            rt_clock_offset_us: 0,
            net: None,
        }
    }
}

pub struct Daemon {
    pub handle: DriverHandle,
    pub key: Key,
    /// `RoomId::ZERO` never occurs: for a join it comes from the token.
    pub room: RoomId,
    pub state_dir: PathBuf,
    pub socket: Option<PathBuf>,
    pub incarnation: u32,
    /// The voice lane's shared half (statistics); `None` without `rt_socket`.
    pub rt: Option<RtShared>,
    rt_lane: Option<RtLane>,
    /// Notified when a local client sends `Shutdown`; `prim room` exits when it fires.
    pub quit: std::sync::Arc<tokio::sync::Notify>,
    task: JoinHandle<()>,
    api_task: Option<JoinHandle<()>>,
}

fn now() -> Now {
    use std::time::{SystemTime, UNIX_EPOCH};
    // The driver's monotonic clock starts at 0 right after this.
    Now {
        mono_us: 0,
        unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    }
}

impl Daemon {
    /// Start a daemon. `make_transport` gets the member identity (its public key must
    /// be the transport's endpoint id) and binds the network side.
    pub async fn start<T, F, Fut>(
        opts: DaemonOpts,
        start: Start,
        make_transport: F,
    ) -> Result<Daemon>
    where
        T: Transport,
        F: FnOnce(Identity) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        // Everything knowable without creating anything, first.
        preflight(&start, opts.state_dir.as_deref(), opts.resume_room)?;
        // Parse the token: it names the room, hence the default state dir.
        let token = match &start {
            Start::Join(t) => {
                Some(InviteToken::decode(t).map_err(|e| anyhow::anyhow!("bad invite token: {e}"))?)
            }
            _ => None,
        };
        let (mut dir, relocate) = match (&opts.state_dir, &start) {
            (Some(p), _) => (StateDir::open(p)?, false),
            (None, Start::Found { .. }) => (StateDir::open(state::staging_dir()?)?, true),
            (None, Start::Join(_)) => (
                StateDir::open(state::room_dir(&token.as_ref().unwrap().room))?,
                false,
            ),
            (None, Start::Resume) => match opts.resume_room {
                Some(r) => (StateDir::open(state::room_dir(&r))?, false),
                None => bail!("resume needs a state dir or a room id"),
            },
        };
        let identity = dir.load_or_create_identity().context("identity.key")?;
        let key = identity.key();
        // Bump before the Room exists: it is the term of every record we write.
        let incarnation = dir.bump_incarnation().context("incarnation")?;
        let transport = make_transport(identity.clone()).await?;
        if transport.local_key() != key {
            bail!("transport key does not match the member identity");
        }
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("entropy: {e}"))?;
        let mut daemon_incarnation = [0u8; 8];
        getrandom::fill(&mut daemon_incarnation).map_err(|e| anyhow::anyhow!("entropy: {e}"))?;
        let config = Config {
            identity,
            member_incarnation: incarnation,
            daemon_incarnation: u64::from_le_bytes(daemon_incarnation),
            entropy_seed: seed,
            timing: opts.timing.clone(),
            caps: caps::R0,
        };
        let stored = dir.read_room().context("room.bin")?;
        let had_stored = stored.is_some();
        let room = match start {
            Start::Found { meta } => {
                if stored.is_some() {
                    bail!("{} already holds a room; use resume", dir.path.display());
                }
                Room::found(config, now(), &meta)
            }
            Start::Join(_) => {
                if stored.is_some() {
                    bail!("{} already holds a room; use resume", dir.path.display());
                }
                Room::join(config, token.unwrap(), now())
            }
            Start::Resume => {
                let bytes = stored.context("nothing to resume: no room.bin in the state dir")?;
                let p = Persisted::decode(&bytes).map_err(|e| anyhow::anyhow!("room.bin: {e}"))?;
                Room::resume(config, p, now()).map_err(|e| anyhow::anyhow!("room.bin: {e}"))?
            }
        };
        let room_id = room.room_id();
        if relocate {
            let to = state::room_dir(&room_id);
            dir.relocate(to)?;
        }
        if !had_stored && !is_join_pending(&room) {
            // A newly founded room is saved at once: a crash right after must not lose it.
            state::atomic_write(&dir.room_path(), &room.persist().encode(), 0o600)?;
        }
        let rt_shared = opts
            .rt_socket
            .as_ref()
            .map(|_| RtShared::new(opts.rt_clock_offset_us));
        let (handle, task) = Driver::spawn(
            room,
            transport,
            DriverConfig {
                persist_path: Some(dir.room_path()),
                persist_debounce: opts.persist_debounce,
                rt: rt_shared.clone(),
                ..Default::default()
            },
        );
        let rt_lane = match (&opts.rt_socket, &rt_shared) {
            (Some(path), Some(shared)) => Some(
                rt::start(
                    shared.clone(),
                    handle.clone(),
                    RtOptions::new(path.clone(), key),
                )
                .with_context(|| path.display().to_string())?,
            ),
            _ => None,
        };
        let quit = std::sync::Arc::new(tokio::sync::Notify::new());
        let api_task = match &opts.socket {
            Some(path) => {
                let listener = local::bind(path)
                    .await
                    .with_context(|| path.display().to_string())?;
                Some(tokio::spawn(local::serve(listener, handle.clone(), rt_shared.clone(), quit.clone(), opts.net.clone())))
            }
            None => None,
        };
        Ok(Daemon {
            handle,
            key,
            room: room_id,
            state_dir: dir.path.clone(),
            socket: opts.socket,
            incarnation,
            rt: rt_shared,
            rt_lane,
            quit,
            task,
            api_task,
        })
    }

    /// Resolves when the driver has stopped.
    pub async fn wait(&mut self) {
        let _ = (&mut self.task).await;
    }

    pub async fn shutdown(mut self) {
        self.handle.shutdown().await;
        let _ = (&mut self.task).await;
        if let Some(t) = self.api_task.take() {
            t.abort();
        }
        if let Some(mut l) = self.rt_lane.take() {
            l.stop();
        }
        if let Some(p) = &self.socket {
            let _ = prim_sys::ipc::unlink(p);
        }
    }
}

/// A joiner has no genesis yet, so there is nothing to persist until the first records
/// arrive (the driver saves on `PersistDirty`).
fn is_join_pending(room: &Room) -> bool {
    room.grants().is_none()
}
