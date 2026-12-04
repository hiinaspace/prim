//! Spawning children of the session: detached (the room daemon) or tied to it (voice).

use std::fs::File;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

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

/// Run `prim <args>` in its own process group with output to `log`: closing or killing the
/// session does not touch it.
pub fn spawn(args: &[String], log: &str) -> std::io::Result<Child> {
    spawn_with(args, log, false)
}

type Job = (Vec<String>, String, std::sync::mpsc::Sender<std::io::Result<Child>>);

/// Like [`spawn`], but the child dies with this session (Linux parent-death signal, SIGTERM),
/// so a voice client can never outlive the program that decides whether its microphone may
/// be live. The signal fires when the *thread* that forked exits, so the fork is done by one
/// thread that lives as long as the process. (On Windows the same rule is a Job Object with
/// kill-on-close; see docs/room/VOICE.md.)
pub fn spawn_tied(args: &[String], log: &str) -> std::io::Result<Child> {
    use std::sync::{mpsc, Mutex, OnceLock};
    static TX: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("spawner".into())
            .spawn(move || {
                for (args, log, reply) in rx {
                    let _ = reply.send(spawn_with(&args, &log, true));
                }
            })
            .expect("spawn the spawner thread");
        Mutex::new(tx)
    });
    let (rtx, rrx) = mpsc::channel();
    tx.lock()
        .unwrap_or_else(|e| e.into_inner())
        .send((args.to_vec(), log.to_string(), rtx))
        .map_err(|_| std::io::Error::other("the spawner thread is gone"))?;
    rrx.recv().map_err(|_| std::io::Error::other("the spawner thread is gone"))?
}

fn spawn_with(args: &[String], log: &str, tied: bool) -> std::io::Result<Child> {
    let mut c = Command::new(paths::prim_exe());
    c.args(args)
        .stdin(Stdio::null())
        .stdout(log_file(log)?)
        .stderr(log_file(log)?);
    // SAFETY: setsid is async-signal-safe; own session so nothing that happens to the
    // launcher (its terminal, scope or process group) reaches this process.
    let parent = unsafe { libc::getpid() };
    unsafe {
        c.pre_exec(move || {
            libc::setsid();
            if tied {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong);
                // The parent may have died before the signal was armed.
                if libc::getppid() != parent {
                    libc::_exit(1);
                }
            }
            Ok(())
        });
    }
    c.spawn()
}

pub fn terminate(pid: i32) {
    // SAFETY: plain signal to a pid this process spawned or verified from /proc.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
}
