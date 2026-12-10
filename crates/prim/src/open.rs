//! `prim open`: ask the session to show the room window, starting the session first if none
//! runs. The session is the app root (S, 2026-12-06): it owns the tray, and the window client
//! is its child, so this is the same thing as clicking Show in the tray, and what `prim play`
//! and `prim-try` do instead of starting the engine themselves.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use prim_client::session::{ClientLaunch, SessionClient, SessionRequest};

use crate::Args;

const HELP: &str = "\
prim open [--socket PATH] [--client EXE [--client-arg A]... [--client-cwd DIR]] [--wait]

Shows the room window. If no session is running, starts one (detached; it lives until Quit in
its tray, or until the window is closed on a desktop with no tray) and has it start the window.
A running session shows its hidden window, or brings the open one to the front, or starts a
window if it has none and is told how with --client.

  --client EXE     the window's program (the Godot engine) and its arguments, for a session
                   that does not know yet; --client-arg A is repeatable
  --wait           stay until the session ends (a terminal that should hold the run). When
                   this call starts the session, the session is its child, not detached: if
                   this process dies, the session, room, voice and window go with it.
";

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    let args = Args::parse(args, &["socket", "client", "client-arg", "client-cwd"])?;
    if args.has("help") {
        eprint!("{HELP}");
        return Ok(ExitCode::from(2));
    }
    let socket = args.value("socket").map(PathBuf::from).unwrap_or_else(prim_client::paths::room_socket);
    // The supervisor and the window it starts (maybe in another directory) must name one socket.
    let socket = std::path::absolute(&socket).unwrap_or(socket);
    let launch = args.value("client").map(|exe| ClientLaunch {
        exe: PathBuf::from(exe),
        args: args.values("client-arg").into_iter().map(str::to_string).collect(),
        cwd: args.value("client-cwd").map(PathBuf::from),
    });
    if args.has("wait") && !SessionClient::new(&socket).alive() {
        if let Some(l) = launch {
            return run_foreground(&socket, l);
        }
    }
    open_window(&socket, launch)?;
    if args.has("wait") {
        wait_for_end(&socket);
    }
    Ok(ExitCode::SUCCESS)
}

/// `--wait` with no session running: the session is this process's child, not a detached
/// one. The launcher is the run (a terminal, prim-try, a test): if it dies, the session dies
/// with it (parent-death signal / Job Object) and takes the room, voice and window along, so
/// nothing is left orphaned. It returns when the session ends (Quit in the tray, or a close
/// with no tray).
fn run_foreground(socket: &std::path::Path, launch: ClientLaunch) -> Result<ExitCode> {
    use prim_sys::proc::{spawn_tied, Io, Spawn};
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(prim_client::paths::log_dir().join("session.log"))?;
    let s = Spawn::new(prim_client::paths::prim_exe())
        .arg("session")
        .arg(format!("--socket={}", socket.display()))
        .args(launch.session_args())
        .arg("--solo")
        .stdout(Io::File(log.try_clone()?))
        .stderr(Io::File(log));
    let mut child = spawn_tied(s)?;
    // Only the session this process started: its pid is checked on every connection.
    let mut sc = SessionClient::new(socket);
    sc.expect_pid = Some(child.id());
    let deadline = Instant::now() + Duration::from_secs(10);
    while sc.status().is_err() {
        if let Some(st) = child.try_wait()? {
            bail!("the Prim session ended before it started ({st}); see session.log");
        }
        if Instant::now() > deadline {
            bail!("the Prim session did not start");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Test hook (tests/tray.rs): the session dies between "ready" and "show the window".
    if prim_session::test_hook("PRIM_OPEN_TEST_KILL_SESSION").is_some_and(|v| v == "1") {
        let _ = child.kill();
        let _ = child.wait();
    }
    // From here no session is ever started by this process but the one it holds: if that one is
    // gone the call fails (and nothing detached replaces it); an error returns, and the session,
    // if still running, goes with this process.
    let st = match sc.call(&SessionRequest::ShowWindow { launch: Some(launch) }) {
        Ok(st) => st,
        Err(e) => bail!("the Prim session ended before its window was shown: {e}"),
    };
    println!("{}", started_line(&st));
    let _ = child.wait();
    Ok(ExitCode::SUCCESS)
}

fn started_line(st: &prim_client::session::SessionStatus) -> String {
    format!(
        "Prim is running (session {}){}.",
        st.pid,
        if st.tray_live { "; it stays in the tray when you close the window, Quit is in the tray menu" } else { "; closing the window quits it" }
    )
}

/// Start the session if none runs and have it show the window; prints one line about it.
pub fn open_window(socket: &std::path::Path, launch: Option<ClientLaunch>) -> Result<prim_client::session::SessionStatus> {
    let sc = SessionClient::new(socket);
    let was_up = sc.alive();
    if !was_up && launch.is_none() {
        // A session started with no way to start a window would sit detached with nothing to show.
        bail!("no Prim session is running, and no window program was given (--client EXE)");
    }
    // A session started for people to use keeps them in a private room of their own (`--solo`).
    let mut extra = launch.as_ref().map(|l| l.session_args()).unwrap_or_default();
    extra.push("--solo".into());
    sc.ensure_running_with(socket, &extra)?;
    let st = match sc.call(&SessionRequest::ShowWindow { launch }) {
        Ok(st) => st,
        Err(e) => {
            if !was_up {
                // We started it and it cannot show anything: leave nothing running, unless
                // another caller has since given it a window.
                let _ = sc.call(&SessionRequest::QuitIfWindowless);
            }
            bail!("{e}")
        }
    };
    println!("{}", started_line(&st));
    Ok(st)
}

/// Block until no session answers on `socket` (for two seconds running).
pub fn wait_for_end(socket: &std::path::Path) {
    let sc = SessionClient::new(socket);
    let mut gone = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if sc.alive() {
            gone = Instant::now();
        } else if gone.elapsed() > Duration::from_secs(2) {
            return;
        }
    }
}
