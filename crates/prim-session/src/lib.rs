//! The session supervisor behind `prim session`.
//!
//! One process per user (per room socket) that starts and keeps the programs a Prim
//! client needs, so no GUI has to: `prim room` (the daemon) and `prim voice`. It answers a
//! small control protocol on `session.sock` (`prim_client::session`):
//! create/join/resume/leave/cancel, voice on/off, mic and deafen, status, quit.
//!
//! - A second `prim session` finds the socket answering and just prints the first one's
//!   status (single instance), so "start one if none is running" is safe from anywhere.
//! - The session is the app root: the room daemon, voice and the window client (Godot, when
//!   the session started it, see `window`) are its children and die with it. It owns the tray
//!   (`tray`); Quit, from the tray or the socket, ends all of them.
//! - Mic and deafen are owned by the voice client; [`Control::set_voice_state`] is the one
//!   function that changes them, by asking it.

// The mutant-* features break a property on purpose so a test can be seen red. They must not
// exist in a build anyone runs (the same guard as prim-sys's own mutants). Every `mutant-*` feature
// of Cargo.toml must be listed here: `tests/test_hooks.rs` reads both and fails on a gap.
#[cfg(all(
    not(debug_assertions),
    any(
        feature = "mutant-tray-quit-noop",
        feature = "mutant-hide-leaves-room",
        feature = "mutant-window-death-quits",
        feature = "mutant-hide-from-anyone"
    )
))]
compile_error!("a mutant-* feature of prim-session is on in a build without debug assertions; these features are for tests only");

/// The value of a test-only environment hook (a fake live tray, a private tray bus, hiding from any
/// caller). Only a build with debug assertions honours it: in a release build it is always `None`,
/// so setting the variable on a shipped binary does nothing. Every such hook is read through this
/// function; `tests/test_hooks.rs` fails on a raw read.
pub fn test_hook(name: &str) -> Option<std::ffi::OsString> {
    if cfg!(debug_assertions) {
        std::env::var_os(name)
    } else {
        None
    }
}

mod daemon;
mod lifecycle;
mod procs;
mod solo;
pub mod tray;
mod voice;
mod window;

use prim_sys::ipc::{Listener, Stream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use prim_client::paths;
use prim_client::session::{
    read_request, write_reply, SessionClient, SessionReply, SessionRequest, SessionStatus, WindowStatus,
};

use daemon::{Room, RoomKind};
use voice::Voice;
pub use prim_client::session::ClientLaunch;
use lifecycle::{Effect, Event};
use window::{Applied, Window};

pub struct Options {
    pub room_socket: PathBuf,
    /// Start voice automatically once there is a room (muted). Off for headless boxes.
    pub voice: bool,
    /// How to start the room window's client (Godot). With it, Show can start one and the
    /// client is this session's child; without it a window is only ever one that started
    /// itself and reports in.
    pub client: Option<ClientLaunch>,
    /// Keep you in a room of your own: found a private one at start, and found it again whenever
    /// you are in none (after Leave, Cancel, or a join that failed). The solo room listens on
    /// loopback only and is opened to the network by the first invite (`prim room found --closed`).
    pub solo: bool,
}

pub(crate) struct State {
    pub room_socket: PathBuf,
    pub room: Room,
    pub voice: Voice,
    pub window: Window,
    pub quit: bool,
    /// A quit has been decided, though its effects may not all have run yet (the room is left on a
    /// thread of its own first). Set under the same lock as the decision, before the lock is
    /// dropped or anything is dispatched, so nothing started after that point can outlive it: the
    /// refound path checks this, not only `quit`.
    pub quit_wanted: bool,
    /// The state directory of the implicit room, made by this process in this run and removed by
    /// it (at the next refound, when a join replaces it, and at exit). Never a computed path.
    pub solo_dir: Option<solo::Dir>,
    /// See [`Options::solo`]: the session keeps you in a room. A property of the SESSION.
    pub solo: bool,
    /// The room running now is the implicit one this session founded for you (closed until the
    /// first invite). A property of the CURRENT ROOM: false once you are in any other room, and
    /// false while there is none.
    pub implicit: bool,
    /// When the implicit room is next founded, and how long to wait after the next attempt.
    pub refound: Refound,
    /// Why the last room joined from the implicit room was refused (kept so a window that was
    /// hidden at the time can still say so); cleared when another room starts.
    pub refusal: String,
}

/// The one backoff every refound path goes through (spawn error, occupied socket, a daemon that
/// dies at once, a refused join): 0.4 s, doubling to 5 s; back to 0.4 s after a room has been up
/// 10 s. The very first founding has no wait.
pub(crate) struct Refound {
    delay: Duration,
    next_at: Option<Instant>,
    up_since: Option<Instant>,
}

const REFOUND_BASE: Duration = Duration::from_millis(400);
const REFOUND_CAP: Duration = Duration::from_secs(5);
const REFOUND_STABLE: Duration = Duration::from_secs(10);

impl Refound {
    pub(crate) fn new() -> Refound {
        Refound { delay: Duration::ZERO, next_at: None, up_since: None }
    }
    /// The next wait after an attempt.
    fn grow(&mut self) {
        self.delay = if self.delay.is_zero() { REFOUND_BASE } else { (self.delay * 2).min(REFOUND_CAP) };
    }
}

/// The handle the control socket, the tray and tests share.
#[derive(Clone)]
pub struct Control {
    state: Arc<Mutex<State>>,
}

impl Control {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> SessionStatus {
        let s = self.lock();
        status_of(&s)
    }

    /// Start a room daemon (`kind`) and wait for its socket. Errors if one is running.
    pub fn start_room(&self, kind: RoomKind, args: Vec<String>) -> Result<SessionStatus, String> {
        {
            let mut s = self.lock();
            let sock = s.room_socket.clone();
            let mut start = true;
            // An Invite may have been sent (by this window or another client) that the supervise
            // tick has not seen yet: ask the daemon, so a request never replaces an invited room.
            if s.solo && s.implicit && matches!(s.room.phase(), "starting" | "up") && s.room.sync_promoted(&sock) {
                forget_implicit(&mut s);
            }
            if s.solo && s.implicit && matches!(s.room.phase(), "starting" | "up") {
                // The room running is the implicit one, which nobody asked for.
                match &kind {
                    // Hosting a room is what it already is: wait for that one.
                    RoomKind::Found { .. } => start = false,
                    // Joining or resuming replaces it, but only a target that can be joined is
                    // allowed to cost it: a malformed token or an unknown room changes nothing.
                    RoomKind::Join(_) | RoomKind::Resume(_) => {
                        solo::check_target(&kind, &args)?;
                        s.room.leave_and_stop(&sock);
                        s.voice.stop_at(&sock);
                        s.implicit = false;
                        if let Some(d) = s.solo_dir.take() {
                            d.remove();
                        }
                    }
                }
            } else if s.solo && s.implicit {
                // The implicit room failed to start or has gone: whatever is asked replaces it.
                if matches!(kind, RoomKind::Join(_) | RoomKind::Resume(_)) {
                    solo::check_target(&kind, &args)?;
                }
                s.implicit = false;
            }
            if start {
                s.refusal.clear();
            }
            if start {
                s.room.start(kind, args, &sock)?;
            }
        }
        let deadline = Instant::now() + Duration::from_secs(26);
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let mut s = self.lock();
            tick(&mut s);
            match s.room.phase() {
                "up" => return Ok(status_of(&s)),
                "failed" => return Err(s.room.error().to_string()),
                "none" => return Err("the room daemon stopped".into()),
                _ if Instant::now() > deadline => {
                    s.room.abort();
                    return Err("the room daemon did not start in time".into());
                }
                _ => {}
            }
        }
    }

    pub fn leave(&self) -> Result<SessionStatus, String> {
        let mut s = self.lock();
        let sock = s.room_socket.clone();
        s.room.leave_and_stop(&sock);
        { let sock = s.room_socket.clone(); s.voice.stop_at(&sock); }
        Ok(status_of(&s))
    }

    pub fn cancel(&self) -> Result<SessionStatus, String> {
        let mut s = self.lock();
        let sock = s.room_socket.clone();
        s.room.stop(&sock);
        { let sock = s.room_socket.clone(); s.voice.stop_at(&sock); }
        Ok(status_of(&s))
    }

    pub fn set_voice_wanted(&self, on: bool) -> Result<SessionStatus, String> {
        let mut s = self.lock();
        let (room_up, sock) = (s.room.phase() == "up", s.room_socket.clone());
        sync_surface(&mut s);
        if on {
            s.voice.turn_on(room_up, &sock);
        } else {
            s.voice.wanted = false;
            { let sock = s.room_socket.clone(); s.voice.stop_at(&sock); }
        }
        tick(&mut s);
        Ok(status_of(&s))
    }

    /// The one place mic and deafen change: it records what is wanted and pushes it to the
    /// running voice client, which alone owns the real state (see `voice`).
    pub fn set_voice_state(&self, mic: Option<bool>, deaf: Option<bool>) -> Result<SessionStatus, String> {
        let owner = {
            let mut s = self.lock();
            if mic == Some(true) || deaf.is_some() {
                s.voice.wanted = true;
            }
            let room_up = s.room.phase() == "up";
            let sock = s.room_socket.clone();
            sync_surface(&mut s);
            s.voice.ensure_running(room_up, &sock);
            s.voice.owner.clone()
        };
        // Record the change and wait for voice to confirm it, without holding the lock the
        // supervisor needs.
        owner.set(mic, deaf);
        Ok(self.status())
    }

    /// Ask the running voice client to hold its microphone open for a meter (`monitor`) or to
    /// start or cancel the loopback test. Voice owns the answer: a refusal comes back as the
    /// error. Nothing is remembered, so a voice that is not running just fails.
    pub fn voice_audio(
        &self,
        monitor: Option<bool>,
        test: Option<&'static str>,
        seconds: Option<u8>,
    ) -> Result<SessionStatus, String> {
        let owner = self.lock().voice.owner.clone();
        // A cancel carries no length.
        let seconds = if matches!(test, Some("cancel" | "renew")) { None } else { seconds };
        owner.audio(monitor, test, seconds)?;
        Ok(self.status())
    }

    /// A watcher of the microphone level renews or lets go of its own lease. Voice hears of it
    /// only when that changes whether anybody is watching.
    pub fn voice_monitor(&self, who: &str, on: bool) -> Result<SessionStatus, String> {
        let owner = self.lock().voice.owner.clone();
        match owner.meter_request(who, on) {
            Some(m) => self.voice_audio(Some(m), None, None),
            None => Ok(self.status()),
        }
    }

    /// A device or gain choice for the voice client (see `SessionRequest::VoiceSetting`).
    pub fn voice_setting(&self, op: &str, id: Option<String>, key: Option<String>, cdb: Option<i32>) -> Result<SessionStatus, String> {
        let owner = self.lock().voice.owner.clone();
        owner.setting(op, id, key, cdb)?;
        Ok(self.status())
    }

    /// Show the room window: start the client when none runs and the session knows how, else
    /// raise the one that is up. A second Show while one is starting does not start another.
    pub fn show_window(&self, launch: Option<ClientLaunch>) -> Result<SessionStatus, String> {
        let mut s = self.lock();
        sync_room_hint(&mut s);
        s.window.set_launch(launch);
        let can_launch = s.window.can_launch();
        // Reap first: a window process that has already ended is replaced, never "raised".
        let (_, mut out) = s.window.poll();
        out.merge(s.window.apply(Event::Show { can_launch }));
        finish(&mut s, out)
    }

    /// The window's own close request (the engine's `hide_window`). With a live tray the engine
    /// is going to exit and the session keeps everything else (S, 2026-12-08: hide ends the
    /// engine; Show starts a new one that rejoins). With no tray this is a quit: the room is left
    /// first, on the session's own thread, so the closing window is not what the shutdown waits on.
    ///
    /// Only the window process this session started may ask: the caller is identified by the
    /// kernel (the peer of the socket), not by anything it says or inherited. A second engine
    /// that copied a session window's environment is therefore not a hideable window; its close
    /// quits. `PRIM_SESSION_HIDE_FROM_ANY=1` (tests of the session alone, debug builds only) lifts
    /// the check. A refused caller gets an error reply. The reply says whether the hide is in
    /// effect (`tray_live`, `want_visible` false). The window process exits on any reply: the
    /// session alone decides what its close meant, so a late reply cannot turn into a quit.
    pub fn hide_window(&self, peer: Option<u32>) -> Result<SessionStatus, String> {
        if cfg!(feature = "mutant-hide-leaves-room") {
            let _ = self.leave();
        }
        let mut s = self.lock();
        // A caller the platform cannot name (Windows pipes give no peer) is not a window this
        // session can recognise: refused, never guessed at. Its engine just exits, the session sees
        // its child end with no tray, and the quit follows by the same rule as any window that ends.
        let allowed = test_hook("PRIM_SESSION_HIDE_FROM_ANY").is_some_and(|v| v == "1")
            || cfg!(feature = "mutant-hide-from-anyone")
            || peer.is_some_and(|p| s.window.is_child(p));
        if !allowed {
            // An error, not a status: a caller that is not the window must not be able to read
            // anything in the reply as permission to hide.
            return Err("hide refused: only the window process this session started may hide itself".into());
        }
        sync_room_hint(&mut s);
        // The tray's pending reports are applied before the close, inside `apply`.
        let out = s.window.apply(Event::Close);
        sync_surface(&mut s);
        if out.rest.contains(&Effect::LeaveRoom) {
            // A close with no tray: say so now, finish on our own thread. The quit is decided
            // here, under this lock: nothing may be founded between now and the worker's turn.
            s.quit_wanted = true;
            let st = status_of(&s);
            println!("window closed with no tray; leaving the room and quitting");
            drop(s);
            self.later_perform(out.rest);
            return Ok(st);
        }
        finish(&mut s, out)
    }

    /// Perform effects that include leaving the room on a thread of the session's own.
    fn later_perform(&self, rest: Vec<Effect>) {
        let c = self.clone();
        let rest2 = rest.clone();
        if std::thread::Builder::new().name("leave-quit".into()).spawn(move || perform(&mut c.lock(), &rest)).is_err() {
            perform(&mut self.lock(), &rest2);
        }
    }

    /// The tray reported something (or the session wants to look): the lifecycle applies what the
    /// tray reported, in order, and voice is told the surface at once.
    pub fn tray_changed(&self) {
        let mut s = self.lock();
        sync_room_hint(&mut s);
        let out = s.window.apply_pending();
        perform(&mut s, &out.rest);
        sync_surface(&mut s);
    }

    /// Where the tray reports its events (see `tray::push`).
    pub fn tray_queue(&self) -> tray::TrayQueue {
        self.lock().window.tray_queue()
    }

    /// The client's report of its own window (see `window`).
    pub fn window_report(&self, visible: bool, peer: Option<u32>) -> SessionStatus {
        let mut s = self.lock();
        // A queued tray loss can start a recovery window here: it needs the current room hint.
        sync_room_hint(&mut s);
        let out = s.window.report(visible, peer);
        perform(&mut s, &out.rest);
        status_of(&s)
    }

    /// Stop everything: the client, voice, the room daemon, then the session ends. The room is
    /// not "left" first (see `leave`; the tray does both).
    pub fn quit(&self) -> SessionStatus {
        let mut s = self.lock();
        let out = s.window.apply(Event::Quit);
        perform(&mut s, &out.rest);
        status_of(&s)
    }

    /// Quit only if no window runs or is reported right now. The check and the quit happen
    /// under one lock, so a caller that failed to start a window cannot end a session another
    /// caller has just given one.
    pub fn quit_if_windowless(&self) -> SessionStatus {
        let mut s = self.lock();
        tick_window(&mut s);
        if !s.window.client_alive() {
            let out = s.window.apply(Event::Quit);
            perform(&mut s, &out.rest);
        }
        status_of(&s)
    }

    /// Leave and quit on the session's own thread and answer at once: a front end that is about
    /// to exit (window closed, no tray) must not be what the shutdown waits on.
    pub fn leave_and_quit_later(&self) -> SessionStatus {
        // The reply is built first: the worker holds the state lock for the whole leave. The quit
        // is decided in the same locked step, so no tick can start a room before the worker runs.
        let st = {
            let mut s = self.lock();
            s.quit_wanted = true;
            status_of(&s)
        };
        println!("window or tray asked to leave and quit");
        let c = self.clone();
        match std::thread::Builder::new().name("leave-quit".into()).spawn(move || {
            c.leave_and_quit();
        }) {
            Ok(_) => st,
            // No thread: do it here rather than tell the front end all is well and keep running.
            Err(_) => self.leave_and_quit(),
        }
    }

    /// Leave the room (so friends see it) and then quit: what a person means by Quit.
    pub fn leave_and_quit(&self) -> SessionStatus {
        let mut s = self.lock();
        let out = s.window.apply(Event::LeaveQuit);
        perform(&mut s, &out.rest);
        status_of(&s)
    }
}

/// How long a quitting session keeps answering so every client sees `window.quitting`.
const QUIT_LINGER: Duration = Duration::from_millis(2500);

/// The reply to a request that fed the lifecycle: perform what is left, then the status, or the
/// reason the request was refused.
fn finish(s: &mut State, out: Applied) -> Result<SessionStatus, String> {
    perform(s, &out.rest);
    match out.error {
        Some(e) => Err(e),
        None => Ok(status_of(s)),
    }
}

/// Do what a lifecycle step asked of the session itself, in order.
fn perform(s: &mut State, effects: &[Effect]) {
    for e in effects {
        match e {
            Effect::LeaveRoom => {
                let sock = s.room_socket.clone();
                s.room.leave_and_stop(&sock);
                s.voice.stop_at(&sock);
            }
            Effect::StopAll => quit_locked(s),
            // The window's own effects are performed by `Window::apply`.
            Effect::SpawnWindow | Effect::KillWindow | Effect::ArmHideGrace | Effect::Reject(_) => {}
        }
    }
}

fn quit_locked(s: &mut State) {
    let sock = s.room_socket.clone();
    s.window.stop();
    s.voice.stop_at(&sock);
    s.room.stop(&sock);
    s.quit = true;
    s.quit_wanted = true;
}

fn status_of(s: &State) -> SessionStatus {
    SessionStatus {
        pid: std::process::id(),
        room: s.room.phase().to_string(),
        kind: s.room.kind_name().to_string(),
        room_pid: s.room.pid(),
        start: prim_sys::proc::own_start_token(),
        error: s.room.error().to_string(),
        room_socket: s.room_socket.display().to_string(),
        voice: s.voice.view(),
        tray_live: s.window.life().tray,
        window: WindowStatus { quitting: s.quit, ..s.window.status() },
        version: prim_client::PACKAGE_VERSION.to_string(),
        solo: s.implicit && matches!(s.room.phase(), "starting" | "up"),
        solo_mode: s.solo,
        refusal: s.refusal.clone(),
    }
}

/// One supervision step: notice exits, relaunch what should run.
pub(crate) fn tick(s: &mut State) {
    if s.quit {
        return; // winding down: nothing is restarted
    }
    let sock = s.room_socket.clone();
    s.room.poll(&sock);
    solo_tick(s);
    let room_up = s.room.phase() == "up";
    sync_surface(s);
    s.voice.poll(room_up, &sock);
    let died = tick_window(s);
    if cfg!(feature = "mutant-window-death-quits") && died {
        std::process::exit(0);
    }
}

/// Let the window notice its process, its clocks and the tray. True when its process ended.
/// Tell the window what it should know when it is started: whether a room is up.
fn sync_room_hint(s: &mut State) {
    let up = matches!(s.room.phase(), "up" | "starting");
    s.window.set_room_up(up);
}

fn tick_window(s: &mut State) -> bool {
    sync_room_hint(s);
    let (died, out) = s.window.poll();
    perform(s, &out.rest);
    sync_surface(s);
    died
}

/// Tell voice whether a control surface exists. Judged from the lifecycle's own state under the
/// state lock, the only place the tray's liveness lives.
fn sync_surface(s: &mut State) {
    let surface = s.window.surface() && !s.quit;
    s.voice.set_surface(surface);
}

/// Run the supervisor until `Quit`. If another session already answers on the socket,
/// print its status and return (single instance).
pub fn run(opts: Options) -> Result<()> {
    let ctl_path = paths::session_socket(&opts.room_socket);
    if let Ok(st) = SessionClient::new(&opts.room_socket).status() {
        println!("session already running (pid {}), room {}", st.pid, st.room);
        return Ok(());
    }
    // One session per socket even when two start at once. Linux: whoever holds the lock
    // file binds. Windows: the first pipe instance is the lock, so `bind` itself refuses
    // the second (`AddrInUse`) and no file is involved.
    let Some(_lock) = lock_single(&ctl_path) else {
        // Lost the race; the winner is binding. Report it if it answers.
        if report_running(&opts, Duration::from_secs(3)) {
            return Ok(());
        }
        anyhow::bail!("another session holds {}.lock but does not answer", ctl_path.display());
    };
    let listener = match bind(&ctl_path) {
        Ok(l) => l,
        Err(e) if is_addr_in_use(&e) => {
            if report_running(&opts, Duration::from_secs(3)) {
                return Ok(());
            }
            anyhow::bail!("something already serves the session endpoint {} but does not answer as a session", ctl_path.display());
        }
        Err(e) => return Err(e),
    };
    // Test-only (debug builds): end this session when the test runner that started it ends, however
    // it ends (`pid:start-token`; `prim open` starts sessions detached, so nothing else ties them).
    if let Some(v) = test_hook("PRIM_SESSION_TEST_DIE_WITH") {
        if let Some((pid, token)) = v.to_string_lossy().split_once(':').and_then(|(p, t)| Some((p.parse::<u32>().ok()?, t.to_string()))) {
            prim_sys::proc::die_with_exact(pid, &token, || std::process::exit(1));
        }
    }
    let mut room = Room::new();
    let voice = Voice::new(opts.voice);
    // Nothing is adopted: the room daemon and voice are this session's children and die
    // with it. A daemon or voice an older session left is not taken over.
    {
        let (owner, sock) = (voice.owner.clone(), opts.room_socket.clone());
        std::thread::Builder::new().name("voice-link".into()).spawn(move || owner.run_link(sock))?;
    }
    let state = Arc::new(Mutex::new(State {
        room_socket: opts.room_socket.clone(),
        room,
        voice,
        // A session started with a window program owns its windows; one started without is
        // serving windows that come from elsewhere (`prim play`, run-client, pair, tests).
        window: Window::new(opts.client.clone(), opts.room_socket.clone(), opts.client.is_none()),
        quit: false,
        quit_wanted: false,
        solo_dir: None,
        solo: opts.solo,
        implicit: false,
        refound: Refound::new(),
        refusal: String::new(),
    }));
    if opts.solo {
        // The room is starting before anyone can ask whether there is one (the window is told
        // "a room is up" while it starts, so it never shows a host/join screen).
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        solo_tick(&mut s);
    }
    // The film's writer (cowatch arbiter) runs wherever the daemon runs, with or without a window or a
    // player, so a coordinator with no film open still orders the room's film and queue. It follows
    // the daemon through restarts (it reconnects); `PRIM_COWATCH_ARBITER=0` leaves it out.
    if std::env::var("PRIM_COWATCH_ARBITER").as_deref() != Ok("0") {
        let _ = prim_watch::arbiter::spawn(opts.room_socket.clone(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
    }
    let control = Control { state: state.clone() };
    println!("session {} on {}", std::process::id(), ctl_path.display());
    {
        let c = control.clone();
        std::thread::Builder::new()
            .name("supervise".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_millis(250));
                let mut s = c.lock();
                tick(&mut s);
            })?;
    }
    tray::start(control.clone());
    listener.set_nonblocking(true)?;
    let mut quit_at: Option<std::time::Instant> = None;
    loop {
        if control.lock().quit {
            // Keep answering for a moment: a window this session did not start learns from the
            // status (`window.quitting`) that it should end, instead of finding the session
            // gone and starting another. Its reports come at least once a second.
            let t = *quit_at.get_or_insert_with(|| {
                tray::stop();
                std::time::Instant::now()
            });
            if t.elapsed() > QUIT_LINGER {
                break;
            }
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let c = control.clone();
                std::thread::spawn(move || {
                    let _ = serve_one(stream, &c);
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(30))
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    tray::stop();
    let _ = prim_sys::ipc::unlink(&ctl_path);
    // The solo room's daemon has been stopped by now; its state is not kept. Only the directory
    // this run made is removed.
    if let Some(d) = control.lock().solo_dir.take() {
        d.remove();
    }
    Ok(())
}

/// Print the session that answers on the socket, if one does within `wait`.
fn report_running(opts: &Options, wait: Duration) -> bool {
    let end = std::time::Instant::now() + wait;
    loop {
        if let Ok(st) = SessionClient::new(&opts.room_socket).status() {
            println!("session already running (pid {}), room {}", st.pid, st.room);
            return true;
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn is_addr_in_use(e: &anyhow::Error) -> bool {
    e.chain().filter_map(|c| c.downcast_ref::<std::io::Error>()).any(|e| e.kind() == std::io::ErrorKind::AddrInUse)
}

/// Linux: an exclusive lock on `<session.sock>.lock`, held for the life of the process.
#[cfg(unix)]
fn lock_single(ctl: &Path) -> Option<std::fs::File> {
    prim_sys::fs::lock_exclusive(&ctl.with_extension("sock.lock"))
}

/// Windows: the pipe's first instance is the lock; there is nothing to take here.
#[cfg(windows)]
fn lock_single(_: &Path) -> Option<()> {
    Some(())
}

fn bind(path: &Path) -> Result<Listener> {
    if let Some(dir) = path.parent() {
        prim_sys::fs::private_dir(dir)?;
    }
    #[cfg(unix)]
    if path.exists() {
        // Only here when nobody answered a status request: the file is stale.
        if prim_sys::ipc::connect(path).is_ok() {
            anyhow::bail!("something already listens on {}", path.display());
        }
        prim_sys::ipc::unlink(path)?;
    }
    Ok(prim_sys::ipc::bind(path).with_context(|| path.display().to_string())?)
}

fn serve_one(mut stream: Stream, c: &Control) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let Some(req) = read_request(&mut stream)? else {
        return Ok(());
    };
    let result = handle(c, req, prim_sys::ipc::peer_pid(&stream));
    let reply = match result {
        Ok(status) => SessionReply::Ok { status },
        Err(message) => SessionReply::Error { message },
    };
    write_reply(&mut stream, &reply)
}

fn handle(c: &Control, req: SessionRequest, peer: Option<u32>) -> Result<SessionStatus, String> {
    use SessionRequest::*;
    match req {
        Status => Ok(c.status()),
        Create { name, args } => c.start_room(RoomKind::Found { name }, args),
        Join { token, args } => {
            if !token.trim().starts_with("prim1") {
                return Err("That is not an invite (it should start with prim1).".into());
            }
            c.start_room(RoomKind::Join(token.trim().to_string()), args)
        }
        Resume { room, args } => c.start_room(RoomKind::Resume(room), args),
        Leave => c.leave(),
        Cancel => c.cancel(),
        Voice { on } => c.set_voice_wanted(on),
        SetMic { on } => c.set_voice_state(Some(on), None),
        SetDeafen { on } => c.set_voice_state(None, Some(on)),
        VoiceMonitor { on, who } => c.voice_monitor(&who, on),
        VoiceTest { renew: true, .. } => c.voice_audio(None, Some("renew"), None),
        VoiceTest { seconds, cancel, .. } => {
            c.voice_audio(None, Some(if cancel { "cancel" } else { "start" }), Some(seconds))
        }
        VoiceSetting { what, id, key, cdb } => c.voice_setting(&what, id, key, cdb),
        ShowWindow { launch } => c.show_window(launch),
        HideWindow => c.hide_window(peer),
        WindowReport { visible } => Ok(c.window_report(visible, peer)),
        Quit => Ok(c.quit()),
        LeaveQuit => Ok(c.leave_and_quit_later()),
        QuitIfWindowless => Ok(c.quit_if_windowless()),
    }
}

/// The room running stops being the disposable implicit one (it was invited from and is kept):
/// the session behaves as on main for it, and the runtime directory it made is no longer used.
fn forget_implicit(s: &mut State) {
    s.implicit = false;
    if let Some(d) = s.solo_dir.take() {
        d.remove();
    }
}

/// A solo session is never without a room: found the implicit one when there is none and none is
/// starting. Every path that finds the session roomless (first start, Leave, Cancel, a failed or
/// refused join, a daemon that died, a spawn error) comes through here and waits the same backoff.
fn solo_tick(s: &mut State) {
    if !s.solo || s.quit || s.quit_wanted {
        return;
    }
    let now = Instant::now();
    match s.room.phase() {
        "starting" | "up" => {
            // The daemon says the room was invited from: it is kept like any room from now on.
            // Learnt from its status, not from who sent the Invite.
            if s.implicit && s.room.promoted() {
                forget_implicit(s);
            }
            // A join that its inviter refused: the supervisor returns to the implicit room itself,
            // so it happens with the window hidden too. The window gets a moment to read why.
            if s.room.kind_name() == "join" && !s.implicit {
                if let Some(why) = s.room.refused() {
                    if s.room.refused_for() >= Duration::from_millis(1500) {
                        s.refusal = why;
                        let sock = s.room_socket.clone();
                        s.room.stop(&sock);
                        s.voice.stop_at(&sock);
                        return;
                    }
                }
            }
            s.refound.next_at = None;
            if s.room.phase() == "up" {
                let since = *s.refound.up_since.get_or_insert(now);
                if now.duration_since(since) >= REFOUND_STABLE {
                    s.refound.delay = REFOUND_BASE;
                }
            }
            return;
        }
        _ => {}
    }
    s.implicit = false;
    s.refound.up_since = None;
    let at = *s.refound.next_at.get_or_insert(now + s.refound.delay);
    if now < at {
        return;
    }
    s.refound.next_at = None;
    s.refound.grow();
    let sock = s.room_socket.clone();
    // The previous implicit room's directory is released before another is made.
    if let Some(d) = s.solo_dir.take() {
        d.remove();
    }
    let dir = match solo::create() {
        Ok(d) => d,
        Err(e) => {
            // No private directory, no room: it is tried again after the backoff.
            eprintln!("session: could not make a state directory for a solo room: {e}");
            return;
        }
    };
    let args = vec!["--closed".to_string(), format!("--state-dir={}", dir.path().display())];
    match s.room.start(RoomKind::Found { name: String::new() }, args, &sock) {
        Ok(()) => {
            s.implicit = true;
            s.solo_dir = Some(dir);
        }
        Err(e) => {
            eprintln!("session: could not found a solo room: {e}");
            dir.remove();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A solo session with nothing running and a founding that is due now: the state a supervise
    /// tick finds between "a quit was decided" and "the worker performs it".
    fn due_control() -> Control {
        let sock = std::env::temp_dir().join(format!("prim-session-test-{}.sock", std::process::id()));
        Control {
            state: Arc::new(Mutex::new(State {
                room_socket: sock.clone(),
                room: Room::new(),
                voice: Voice::new(false),
                window: Window::new(None, sock, true),
                quit: false,
                quit_wanted: false,
                solo_dir: None,
                solo: true,
                implicit: false,
                refound: Refound::new(),
                refusal: String::new(),
            })),
        }
    }

    /// A tick at this instant would found a room if it were allowed to. It is not, so nothing is
    /// made: no daemon starts and no directory is created.
    fn assert_no_refound(c: &Control) {
        let mut s = c.lock();
        s.refound.next_at = Some(Instant::now() - Duration::from_secs(1));
        solo_tick(&mut s);
        assert_eq!(s.room.phase(), "none", "a room was founded after the quit was requested");
        assert!(s.solo_dir.is_none(), "a state directory was made after the quit was requested");
    }

    #[test]
    fn a_tick_in_a_quit_that_has_been_decided_founds_nothing() {
        let c = due_control();
        c.lock().quit_wanted = true;
        assert_no_refound(&c);
    }

    #[test]
    fn leave_and_quit_decides_the_quit_before_its_worker_runs() {
        let c = due_control();
        // The call returns with the decision already made under the lock; the worker (which may
        // not have run yet, or may hold the lock) is not what the decision waits on.
        let _ = c.leave_and_quit_later();
        assert!(c.lock().quit_wanted);
        assert_no_refound(&c);
    }

    #[test]
    fn a_close_with_no_tray_decides_the_quit_before_the_lock_is_dropped() {
        std::env::set_var("PRIM_SESSION_HIDE_FROM_ANY", "1");
        let c = due_control();
        c.hide_window(None).unwrap();
        assert!(c.lock().quit_wanted);
        assert_no_refound(&c);
    }
}
