//! The session supervisor's control protocol, and a blocking client for it.
//!
//! `prim session` (crate `prim-session`) is the one background process that starts and
//! keeps `prim room` and `prim voice`. Godot (through `PrimClient`), `prim ctl session`
//! and a later tray only send it requests over `session.sock`: `u32 LE length || JSON`
//! each way, one request then one reply per connection.
//!
//! This file is the protocol; the server lives in `crates/prim-session`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::wire::{read_raw, write_msg};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SessionRequest {
    /// Where things stand. Never changes anything.
    Status,
    /// Found a room (starting `prim room found`). `name` is the room's readable name.
    Create {
        #[serde(default)]
        name: String,
        /// Extra `prim room` arguments (--relay, --bind, --peer-addr ...).
        #[serde(default)]
        args: Vec<String>,
    },
    /// Join with an invite token (starting `prim room join`).
    Join {
        token: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Resume a saved room (hex id).
    Resume {
        room: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Leave the room and stop its daemon. Voice stops too.
    Leave,
    /// Give up on a start that has not produced a room (a join nobody answers).
    Cancel,
    /// Turn the voice client on or off. On starts it muted and hearing.
    Voice { on: bool },
    /// Microphone on/off. Starts voice if it is wanted but not running.
    SetMic { on: bool },
    /// Silence what you hear on/off.
    SetDeafen { on: bool },
    /// Hold the microphone open for a level meter while it is muted. A lease of a few
    /// seconds: send `on` about once a second while watching, `off` when done. The mute
    /// gate is untouched, so nothing is sent to the room. The smooth meter is the levels
    /// file (`prim_client::levels`); the status carries the same reading at the poll rate.
    ///
    /// Every requester holds its own lease, named by `who` (a short word that is the same
    /// on every call of one watcher: "menu", "ctl-level-1234"): one watcher ending or
    /// dying never closes the microphone under another. Empty `who` is one shared name.
    VoiceMonitor {
        on: bool,
        #[serde(default)]
        who: String,
    },
    /// The loopback test: record `seconds` (0: the default 4, at most 10) from the
    /// microphone, then play it back through the speakers. Nothing goes to the room and
    /// the mute state is unchanged. `cancel` stops a running test. An error reply says why
    /// the request was not taken (a test already runs).
    ///
    /// The requester keeps the test with `renew: true` about once a second (its own lease,
    /// apart from every meter's): a requester that stops lets a recording go within about
    /// three seconds. `renew` starts and cancels nothing.
    VoiceTest {
        #[serde(default)]
        seconds: u8,
        #[serde(default)]
        cancel: bool,
        #[serde(default)]
        renew: bool,
    },
    /// A device or gain choice in the voice client. `what`: `input` or `output` (`id` the
    /// device, absent: the system default), `voice_gain`, `person_gain` (`key`, a member's key
    /// in hex) or `rescan`. `cdb`: hundredths of a dB, absent for silence. An error reply says why
    /// the choice was not taken (a device that is not connected, one that would not open).
    VoiceSetting {
        what: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        cdb: Option<i32>,
    },
    /// Show the room window: the session starts the client (when it was told how, see
    /// `prim session --client`) if none is running, or asks the one that runs to raise itself.
    /// This is what the tray's Show does and what `prim play` / `prim-try` send.
    ShowWindow {
        /// How to start the client if none runs and the session does not know yet. A session
        /// that already knows keeps its own.
        #[serde(default)]
        launch: Option<ClientLaunch>,
    },
    /// The window's own close request, from the process the session started: with a live tray the
    /// session expects that client to exit (it keeps the room and voice; Show starts a new one),
    /// with none it leaves the room and quits. The reply says which (`tray_live`, `want_visible`).
    HideWindow,
    /// Leave the room and end the session, on the session's own time: answered at once.
    LeaveQuit,
    /// Quit unless a window runs now (one atomic check). For a caller that started the
    /// session only to show a window and failed.
    QuitIfWindowless,
    /// The client says whether its window is showing, and by asking proves it is alive. The
    /// reply carries `window.raise_seq`, which is how a running client learns of a Show.
    WindowReport { visible: bool },
    /// Stop voice, the room daemon, the client and the session itself.
    Quit,
}

/// How to start the room window's client (Godot): `prim session --client EXE --client-arg A ...`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct ClientLaunch {
    pub exe: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

impl ClientLaunch {
    /// The `prim session` flags that carry this launch.
    pub fn session_args(&self) -> Vec<String> {
        let mut v = vec![format!("--client={}", self.exe.display())];
        v.extend(self.args.iter().map(|a| format!("--client-arg={a}")));
        if let Some(c) = &self.cwd {
            v.push(format!("--client-cwd={}", c.display()));
        }
        v
    }
}

/// The room window as the session sees it (the client is Godot).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct WindowStatus {
    /// False while the window is closed to the tray (no client runs, Show starts one); true
    /// otherwise, also before the first Show and after a crash.
    pub want_visible: bool,
    /// What the client last reported.
    pub visible: bool,
    /// A client is running: the one this session started, or one that reported lately.
    pub client_alive: bool,
    /// The client this session started and holds (it dies with the session).
    #[serde(default)]
    pub client_pid: Option<u32>,
    /// The session was told how to start a client, so Show can start one.
    pub can_launch: bool,
    /// Counts Show requests that found the window already up: a client that sees it change
    /// brings its window to the front.
    #[serde(default)]
    pub raise_seq: u32,
    /// The session is quitting (it answers for a moment longer). A client that sees this ends
    /// itself and must not start another session: this is how a window the session did not
    /// start is told to go.
    #[serde(default)]
    pub quitting: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct VoiceState {
    /// A voice client process is running (not necessarily answering: see `audio_error`).
    pub running: bool,
    /// Someone asked for voice (it runs once there is a room).
    pub wanted: bool,
    pub mic: bool,
    pub deaf: bool,
    /// "off", "running", "restarting", "busy" (another program holds the lease) or "failed".
    pub state: String,
    /// What went wrong, for "failed" and "restarting".
    #[serde(default)]
    pub detail: String,
    /// Process id of the voice client; it changes only when the process is restarted after it stopped.
    #[serde(default)]
    pub pid: Option<u32>,
    /// How many voice clients this session has started.
    pub starts: u32,
    /// The client has its speakers (and microphone, when unmuted) open right now. A client
    /// that is starting, or lost its device, reports false; `audio_error` says why.
    #[serde(default)]
    pub audio_open: bool,
    /// The latest reason the devices are not open; empty once they are.
    #[serde(default)]
    pub audio_error: String,
    /// What a front end should treat voice as, decided here and nowhere else:
    /// "ready" (devices open), "starting", "device_error" (`audio_error`/`detail` say why),
    /// "unavailable" (running but not answering), "restarting", "busy" (another program holds
    /// the lease) or "off". Front ends read this, never `audio_error` text.
    #[serde(default)]
    pub phase: String,
    /// The microphone level in dBFS over voice's last ~50 ms, measured before the mute gate;
    /// `None` (absent, not zero) when no microphone stream is delivering samples, and
    /// whenever voice's answer is not fresh. Coarse here (the 0.5 s poll): see
    /// `prim_client::levels` for the smooth stream.
    #[serde(default)]
    pub mic_level: Option<crate::wire::MicLevel>,
    /// The loopback test as voice reports it (idle while voice does not answer).
    #[serde(default)]
    pub loopback: crate::wire::Loopback,
    /// The device lists, the selection and the gains, as voice publishes them; `None` while
    /// voice is not running or has not published yet.
    #[serde(default)]
    pub audio: Option<crate::audiostate::AudioState>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct SessionStatus {
    pub pid: u32,
    /// "none" (no daemon), "starting", "up" or "failed" (see `error`).
    pub room: String,
    /// What the pending start is doing: "found", "join" or "resume". (The session never
    /// takes over a daemon it did not start.)
    pub kind: String,
    /// Process id of the room daemon this session started; it dies with the session.
    #[serde(default)]
    pub room_pid: Option<u32>,
    /// The session's own start token (`prim_sys::proc::start_token`), so a helper can tell
    /// that this pid still names this session.
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub error: String,
    pub room_socket: String,
    pub voice: VoiceState,
    /// A tray icon is live in the session process (round T1: the StatusNotifierItem is registered with a host that is there now).
    /// When false, a front end that closes must leave and quit rather than leave a live
    /// microphone with nothing visible.
    #[serde(default)]
    pub tray_live: bool,
    /// The room window (round T1).
    #[serde(default)]
    pub window: WindowStatus,
    /// The package version of the binary running this supervisor ("" from one that predates it).
    #[serde(default)]
    pub version: String,
    /// The room running now is the implicit private room of one that a `--solo` session founds
    /// (closed until the first invite). False in any other room, while there is none, from a
    /// session started without `--solo`, and from one that predates the field.
    #[serde(default)]
    pub solo: bool,
    /// The session keeps you in a room (started with `--solo`), whichever room you are in now.
    #[serde(default)]
    pub solo_mode: bool,
    /// Why the last room joined from the implicit room was refused, once the supervisor has put
    /// you back in the implicit one; empty otherwise.
    #[serde(default)]
    pub refusal: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum SessionReply {
    Ok { status: SessionStatus },
    Error { message: String },
}

fn io_err(m: impl ToString) -> std::io::Error {
    std::io::Error::other(m.to_string())
}

/// Blocking client for one session socket.
#[derive(Clone, Debug)]
pub struct SessionClient {
    pub socket: PathBuf,
    pub timeout: Duration,
    /// If set, only a session that is this process is talked to (the connection is refused
    /// before a byte is sent otherwise): for commands meant for a session this program started.
    pub expect_pid: Option<u32>,
}

impl SessionClient {
    pub fn new(room_socket: &Path) -> Self {
        Self {
            socket: crate::paths::session_socket(room_socket),
            timeout: Duration::from_secs(40),
            expect_pid: None,
        }
    }

    /// Is a session answering?
    pub fn alive(&self) -> bool {
        self.call(&SessionRequest::Status).is_ok()
    }

    pub fn call(&self, req: &SessionRequest) -> std::io::Result<SessionStatus> {
        let mut s = match self.expect_pid {
            Some(pid) => prim_sys::ipc::connect_expecting(&self.socket, pid)?,
            None => prim_sys::ipc::connect(&self.socket)?,
        };
        s.set_read_timeout(Some(self.timeout))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        write_msg(&mut s, req)?;
        let body = read_raw(&mut s)?.ok_or_else(|| io_err("session closed the connection"))?;
        match serde_json::from_slice::<SessionReply>(&body).map_err(io_err)? {
            SessionReply::Ok { status } => Ok(status),
            SessionReply::Error { message } => Err(io_err(message)),
        }
    }

    pub fn status(&self) -> std::io::Result<SessionStatus> {
        self.call(&SessionRequest::Status)
    }

    /// Make sure a session is running: attach to the one that is, else start `prim session`
    /// detached (its own process group, output to the session log) and wait for its
    /// socket. A second caller therefore adopts the first one's session.
    pub fn ensure_running(&self, room_socket: &Path) -> std::io::Result<SessionStatus> {
        self.ensure_running_with(room_socket, &[])
    }

    /// As [`ensure_running`](Self::ensure_running), passing `extra` flags to a session it starts
    /// (`ClientLaunch::session_args`).
    pub fn ensure_running_with(&self, room_socket: &Path, extra: &[String]) -> std::io::Result<SessionStatus> {
        if let Ok(st) = self.status() {
            return Ok(st);
        }
        spawn_session(room_socket, extra)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.status() {
                Ok(st) => return Ok(st),
                Err(e) if Instant::now() > deadline => {
                    return Err(io_err(format!("the session did not start: {e}")))
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

/// Start `prim session --socket ...` detached. Does not wait.
pub fn spawn_session(room_socket: &Path, extra: &[String]) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::paths::log_dir().join("session.log"))?;
    let mut c = Command::new(crate::paths::prim_exe());
    c.arg("session")
        .arg(format!("--socket={}", room_socket.display()))
        .args(extra)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // Own session, so nothing that happens to the launcher (its terminal, scope or process
    // group) reaches the session.
    prim_sys::proc::survive_parent(&mut c);
    let mut child = c.spawn()?;
    // Reap it when it exits so a failed start does not leave a zombie in this process.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

// Re-exported so callers need only this module for the byte-level helpers the server uses.
pub fn read_request<R: Read>(r: &mut R) -> std::io::Result<Option<SessionRequest>> {
    match read_raw(r)? {
        None => Ok(None),
        Some(b) => serde_json::from_slice(&b).map(Some).map_err(io_err),
    }
}

pub fn write_reply<W: Write>(w: &mut W, reply: &SessionReply) -> std::io::Result<()> {
    write_msg(w, reply)
}
