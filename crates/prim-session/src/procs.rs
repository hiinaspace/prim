//! Spawning children of the session. All of them are tied to it: the session is the app
//! root and nothing it starts outlives it.

use std::fs::File;
use prim_sys::proc::{self, Child, Io, Spawn};

use prim_client::paths;

/// A log past this size is moved to `<name>.1` (replacing the previous one) when the next
/// run opens it, so a program that fails every minute cannot fill the disk.
const LOG_MAX: u64 = 512 * 1024;

fn log_file(name: &str) -> std::io::Result<File> {
    let path = paths::log_dir().join(name);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    use std::io::Write;
    let _ = writeln!(f, "--- {:?} ---", std::time::SystemTime::now());
    Ok(f)
}

/// The end of a log (what the latest run wrote is at the end; the whole file is not read).
fn log_tail(name: &str) -> String {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 8 * 1024;
    let Ok(mut f) = File::open(paths::log_dir().join(name)) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(TAIL)));
    let mut b = Vec::new();
    let _ = f.read_to_end(&mut b);
    String::from_utf8_lossy(&b).into_owned()
}

pub fn last_log_line(name: &str) -> String {
    log_tail(name)
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty() && !l.starts_with("---"))
        .map(str::to_string)
        .unwrap_or_default()
}

/// What the child's latest run wrote: the log after its last `---` start marker.
pub fn last_run_log(name: &str) -> String {
    let all = log_tail(name);
    match all.rfind("\n--- ") {
        Some(i) => all[i + 1..].to_string(),
        None => all,
    }
}

type Job = (Box<dyn FnOnce() -> std::io::Result<Child> + Send>, std::sync::mpsc::Sender<std::io::Result<Child>>);

/// Run `prim <args>` with output to `log`, as a child that dies with this session: the
/// room daemon and the voice client are the session's, never anyone else's (Linux
/// parent-death signal, SIGTERM so they can leave cleanly; a kill-on-close Job Object on
/// Windows, in which the child is created). So a voice client can never outlive the program
/// that decides whether its microphone may be live, and a daemon never outlives the call's
/// owner. The Linux signal fires when the *thread* that forked exits, so the fork is done by
/// one thread that lives as long as the process (the Job Object has no such rule).
pub fn spawn_tied(args: &[String], log: &str) -> std::io::Result<Child> {
    let (args, log) = (args.to_vec(), log.to_string());
    on_spawner(Box::new(move || spawn_with(&args, &log, false)))
}

/// The same, with the child's stdin a pipe whose write end only this session holds
/// (`Child::stdin`): the one way the voice client learns the tray is live.
pub fn spawn_tied_with_pipe(args: &[String], log: &str) -> std::io::Result<Child> {
    let (args, log) = (args.to_vec(), log.to_string());
    on_spawner(Box::new(move || spawn_with(&args, &log, true)))
}

/// Start the room window's client (`exe args` in `cwd`), tied to this session the same way,
/// with its output in `client.log`. Hard parent-death kill: nothing a window client does
/// needs a clean stop, and it must never be left holding a window or a device.
pub fn spawn_client(exe: &std::path::Path, args: &[String], cwd: Option<&std::path::Path>, room_socket: &std::path::Path, room_up: bool) -> std::io::Result<Child> {
    let (exe, args, cwd, sock) = (exe.to_path_buf(), args.to_vec(), cwd.map(|c| c.to_path_buf()), room_socket.to_path_buf());
    on_spawner(Box::new(move || {
        let mut s = Spawn::new(&exe)
            .args(&args)
            .env("PRIM_SESSION_CLIENT", "1")
            // The window attaches to this session and no other, and never starts one.
            .env("PRIM_SESSION_PID", std::process::id().to_string())
            // The window and this session serve one room socket (`prim open --socket X`).
            .env("PRIM_SOCKET", &sock)
            // A room is up (or starting) in this session: the window shows it as pending until its
            // own snapshot arrives and never offers host/join on a timer.
            .env("PRIM_SESSION_ROOM_UP", if room_up { "1" } else { "0" })
            .stdout(Io::File(log_file("client.log")?))
            .stderr(Io::File(log_file("client.log")?));
        if let Some(c) = cwd {
            s = s.current_dir(c);
        }
        proc::spawn_tied(s)
    }))
}

fn on_spawner(job: Box<dyn FnOnce() -> std::io::Result<Child> + Send>) -> std::io::Result<Child> {
    use std::sync::{mpsc, Mutex, OnceLock};
    static TX: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("spawner".into())
            .spawn(move || {
                for (job, reply) in rx {
                    let _ = reply.send(job());
                }
            })
            .expect("spawn the spawner thread");
        Mutex::new(tx)
    });
    let (rtx, rrx) = mpsc::channel();
    tx.lock()
        .unwrap_or_else(|e| e.into_inner())
        .send((job, rtx))
        .map_err(|_| std::io::Error::other("the spawner thread is gone"))?;
    rrx.recv().map_err(|_| std::io::Error::other("the spawner thread is gone"))?
}

fn spawn_with(args: &[String], log: &str, stdin_pipe: bool) -> std::io::Result<Child> {
    // Own session/console, so nothing that happens to the launcher (its terminal, scope or
    // process group) reaches this process; tied to the session, so nothing outlives it.
    proc::spawn_tied(
        Spawn::new(paths::prim_exe())
            .args(args)
            .stdin(if stdin_pipe { Io::PipeIn } else { Io::Null })
            .stdout(Io::File(log_file(log)?))
            .stderr(Io::File(log_file(log)?))
            .soft()
            .new_session(),
    )
}

pub fn terminate(pid: i32) {
    prim_sys::proc::terminate(pid as u32);
}
