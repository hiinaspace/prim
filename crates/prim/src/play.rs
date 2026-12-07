//! `prim play`: start the room client from an installed copy, the way `prim-try` starts one
//! from a CI bundle. The installed tree is
//!
//! ```text
//! prim                 this executable (the Velopack main exe)
//! engine/prim-engine   the patched Godot engine; engine/lib holds the libraries it brings
//! client/prim.pck      the room client
//! ```
//!
//! The client starts or adopts `prim session` itself (it spawns this same executable through
//! $PRIM_BIN). Flags match `prim-try`: `--xr`, `--profile NAME`, and everything after `--` goes
//! to the client. What `prim play` adds around the engine:
//!
//! - an update check before anything starts (see `update.rs`; `--no-update` skips it)
//! - a check that the host libraries this package expects are there, with a plain message
//! - `prim-try`'s other-build check: a session on our socket that belongs to another version is
//!   refused, not attached to
//! - it stays the engine's parent, registers as one window of the session, and when the engine
//!   exits for any reason (including SIGKILL) and no other window of this profile is left, it
//!   leaves the room and stops the session, the room daemon and voice

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

const HELP: &str = "\
prim play [--xr] [--profile NAME] [--headless] [-- client args]

Starts the room client (desktop by default) and, through it, the session. Closing the last
window of a profile leaves the room and stops the session and your voice; a second window of the
same profile (another `prim play`) keeps it running until it too is closed.

  --xr            start in VR instead of on the desktop
  --profile NAME  a separate person on this machine: its own identity, rooms, sockets and
                  audio settings (letters, digits, - and _), e.g. to join a room as a second client
  --headless      no window (engine --headless); for checks
  --no-update     start this version without looking for a newer one
  --engine PATH   use another engine binary (also $PRIM_GODOT)
  -- ...          arguments for the client, e.g. -- --verify --hold 6 --report FILE
";

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    let (ours, rest) = match args.iter().position(|a| a == "--") {
        Some(i) => (args[..i].to_vec(), args[i + 1..].to_vec()),
        None => (args, Vec::new()),
    };
    let all_args: Vec<String> = ours.iter().cloned().chain(if rest.is_empty() { None } else { Some("--".to_string()) }).chain(rest.iter().cloned()).collect();
    let (mut xr, mut headless, mut no_update) = (false, false, false);
    let (mut profile, mut engine_override): (Option<String>, Option<PathBuf>) = (None, None);
    let mut it = ours.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => {
                eprint!("{HELP}");
                return Ok(ExitCode::from(2));
            }
            "--xr" => xr = true,
            "--headless" => headless = true,
            "--no-update" => no_update = true,
            "--profile" => profile = Some(it.next().context("--profile needs a name")?),
            "--engine" => engine_override = Some(it.next().context("--engine needs a path")?.into()),
            s if s.starts_with("--profile=") => profile = Some(s["--profile=".len()..].to_string()),
            s if s.starts_with("--engine=") => engine_override = Some(s["--engine=".len()..].into()),
            other => bail!("unknown option {other}\n\n{HELP}"),
        }
    }
    if let Some(p) = &profile {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            bail!("a profile name is letters, digits, - and _");
        }
    }
    if !no_update {
        crate::update::on_start(&all_args);
    }
    let me = std::env::current_exe()?.canonicalize()?;
    let root = me.parent().context("no install directory")?.to_path_buf();
    let engine = engine_override
        .or_else(|| std::env::var_os("PRIM_GODOT").filter(|v| !v.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| root.join("engine/prim-engine"));
    let pack = root.join("client/prim.pck");
    for (what, p) in [("engine", &engine), ("client", &pack)] {
        if !p.exists() {
            bail!("no {what} at {}; `prim play` runs from an installed copy (a dev checkout uses tools/run-client)", p.display());
        }
    }
    let mut cmd = Command::new(&engine);
    cmd.current_dir(&root);
    if headless {
        cmd.arg("--headless");
    }
    cmd.arg("--main-pack").arg(&pack).arg("--");
    if !xr {
        cmd.arg("--desktop");
    }
    cmd.args(&rest);
    cmd.env("PRIM_BIN", &me);
    if let Some(name) = &profile {
        profile_env(&mut cmd, name)?;
    }
    if std::env::var_os("DISPLAY").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
        && Path::new("/tmp/.X11-unix/X0").exists()
    {
        cmd.env("DISPLAY", ":0");
    }
    // The libraries we ship look for CA certificates in a directory that only exists on the build
    // machine; point them at the system's bundle (https media) unless the caller chose one.
    if std::env::var_os("SSL_CERT_FILE").is_none() {
        for c in ["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt", "/etc/ssl/cert.pem"] {
            if Path::new(c).exists() {
                cmd.env("SSL_CERT_FILE", c);
                break;
            }
        }
    }
    // The keyboard-layout library we ship cannot find the system's layout data by itself.
    if std::env::var_os("XKB_CONFIG_ROOT").is_none() && Path::new("/usr/share/X11/xkb").is_dir() {
        cmd.env("XKB_CONFIG_ROOT", "/usr/share/X11/xkb");
    }
    check_host(&root)?;
    // The socket this window's client will use, the way the client and `prim session` find it.
    let sock = match &profile {
        Some(name) => profile_socket(name),
        None => prim_client::paths::room_socket(),
    };
    refuse_other_version(&sock)?;
    // The wrapper, not the client's close handler, decides when the session ends: a window that
    // closes while another window still uses the session must not take it down.
    let keep = std::env::var("PRIM_CLOSE_KEEPS_SESSION").is_ok_and(|v| v == "1") || rest.iter().any(|a| a == "--keep-session");
    cmd.env("PRIM_CLOSE_KEEPS_SESSION", "1");
    // SAFETY: prctl and nothing else between fork and exec; the engine dies if we are killed.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let reg = Registry::join(&sock);
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic.
        unsafe { libc::signal(sig, on_signal as extern "C" fn(i32) as libc::sighandler_t) };
    }
    let mut child = cmd.spawn().with_context(|| format!("could not start {}", engine.display()))?;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if STOP.load(Ordering::Relaxed) {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if keep {
        reg.close(|| {}); // deregister only
    } else {
        reg.close(|| stop_session(&sock));
    }
    use std::os::unix::process::ExitStatusExt;
    Ok(match (status.code(), status.signal()) {
        (Some(c), _) => ExitCode::from(c.clamp(0, 255) as u8),
        (None, Some(sig)) => ExitCode::from((128 + sig).clamp(0, 255) as u8),
        _ => ExitCode::FAILURE,
    })
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    STOP.store(true, Ordering::Relaxed);
}

fn profile_socket(name: &str) -> PathBuf {
    runtime_dir().join("prim/profiles").join(name).join("room.sock")
}

/// Where sockets live: `$XDG_RUNTIME_DIR`, or the predictable per-user fallback. Either must be a
/// directory only we can use; an unsafe one is refused rather than used.
fn runtime_dir() -> PathBuf {
    let d = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/prim-{}", unsafe { libc_uid() })));
    if let Err(e) = crate::update::private_dir(&d) {
        eprintln!("prim play: the runtime directory is not safe to use: {e:#}");
        std::process::exit(1);
    }
    d
}

/// A session already on our socket from another version is not ours to attach to (`prim-try`
/// refuses the same way): its room, voice and protocol belong to that build.
fn refuse_other_version(sock: &Path) -> Result<()> {
    if let Ok(st) = prim_client::session::SessionClient::new(sock).status() {
        if st.version != prim_client::PACKAGE_VERSION {
            let shown = if st.version.is_empty() { "an older version".to_string() } else { format!("version {}", st.version) };
            bail!(
                "a Prim session from {shown} is already running on {} (this is {}).\n\
                 Close its window, or stop it with:  prim ctl --socket {} session quit\n\
                 then run `prim play` again. Another profile (--profile NAME) has its own session.",
                sock.display(),
                prim_client::PACKAGE_VERSION,
                sock.display()
            );
        }
    }
    Ok(())
}

/// Leave the room (friends see it), then stop the supervisor, which stops the room daemon and voice.
fn stop_session(sock: &Path) {
    use prim_client::session::{SessionClient, SessionRequest};
    let mut c = SessionClient::new(sock);
    c.timeout = Duration::from_secs(10);
    match c.status() {
        Ok(st) if st.tray_live => return, // a tray keeps it running on purpose
        Ok(_) => {}
        Err(_) => return, // nothing there
    }
    let _ = c.call(&SessionRequest::Leave);
    let _ = c.call(&SessionRequest::Quit);
    let end = Instant::now() + Duration::from_secs(10);
    while c.alive() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The windows (`prim play` processes) using one session: a directory (owner-only) of one file per
/// live window, named by pid and holding that process's start time (so a reused pid is not taken
/// for the window that had it). A lock is held across "was I the last window" and stopping the
/// session, so a window starting meanwhile waits and then starts its own session. Any trouble with
/// the registry means "do not stop a session that may be in use", and says so.
struct Registry {
    dir: Option<PathBuf>,
}

fn start_time(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // pid (comm) state ... : the command name may hold spaces and parentheses, so split after the last ')'
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19).map(str::to_string) // field 22, starttime
}

impl Registry {
    fn join(sock: &Path) -> Registry {
        let r = (|| -> Result<PathBuf> {
            let dir = crate::update::private_dir(&sock.parent().context("socket has no directory")?.join("play-clients"))?;
            let _g = lock_dir(&dir)?;
            let me = std::process::id();
            std::fs::write(dir.join(me.to_string()), start_time(me).context("no start time for this process")?)?;
            Ok(dir)
        })();
        match r {
            Ok(dir) => Registry { dir: Some(dir) },
            Err(e) => {
                eprintln!("prim: cannot track this window's session ({e:#}); it will not be stopped when this window closes");
                Registry { dir: None }
            }
        }
    }

    /// Deregister this window and, when no other live window is registered, run `stop` while the
    /// lock is still held. On any registry problem `stop` is not run.
    fn close(&self, stop: impl FnOnce()) {
        let Some(dir) = &self.dir else {
            eprintln!("prim: leaving the session running (this window could not be tracked)");
            return;
        };
        let r = (|| -> Result<bool> {
            let _g = lock_dir(dir)?;
            let me = std::process::id();
            let _ = std::fs::remove_file(dir.join(me.to_string()));
            let mut others = false;
            for e in std::fs::read_dir(dir)? {
                let e = e?;
                let n = e.file_name().to_string_lossy().to_string();
                let Ok(pid) = n.parse::<u32>() else { continue };
                let recorded = std::fs::read_to_string(e.path()).unwrap_or_default();
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                if comm.trim() == "prim" && start_time(pid).is_some_and(|t| t == recorded.trim()) {
                    others = true;
                } else {
                    let _ = std::fs::remove_file(e.path()); // died without cleaning up, or the pid was reused
                }
            }
            if !others {
                stop();
            }
            Ok(!others)
        })();
        if let Err(e) = r {
            eprintln!("prim: could not tell whether other windows use this session ({e:#}); leaving it running");
        }
    }
}

fn lock_dir(dir: &Path) -> Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(dir.join(".lock"))?;
    // SAFETY: plain flock on an fd we own; released when the file drops.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        bail!("cannot lock the window registry: {}", std::io::Error::last_os_error());
    }
    Ok(f)
}

/// The libraries and glibc this package takes from the system (`package-info.json`), checked by
/// opening them the way the engine will, so the message names what is really missing.
fn check_host(root: &Path) -> Result<()> {
    let Ok(text) = std::fs::read_to_string(root.join("package-info.json")) else { return Ok(()) };
    let Ok(info) = serde_json::from_str::<serde_json::Value>(&text) else { return Ok(()) };
    let mut missing = Vec::new();
    for lib in info["host_libraries"].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
        let c = std::ffi::CString::new(lib)?;
        // SAFETY: loads a system library and drops it again; the libraries are the ones the
        // engine loads next. Constructors of these (libX11, libpulse, ...) are harmless to run here.
        let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_LAZY) };
        if h.is_null() {
            missing.push(lib.to_string());
        } else {
            unsafe { libc::dlclose(h) };
        }
    }
    let mut problems = Vec::new();
    if !missing.is_empty() {
        problems.push(format!("these system libraries are missing: {}", missing.join(", ")));
    }
    if let Some(min) = info["min_host_glibc"].as_str() {
        let have = unsafe { std::ffi::CStr::from_ptr(gnu_get_libc_version()) }.to_string_lossy().to_string();
        let key = |v: &str| v.split('.').filter_map(|p| p.parse::<u32>().ok()).collect::<Vec<_>>();
        if key(&have) < key(min) {
            problems.push(format!("this system's C library is glibc {have}, this Prim needs {min} or newer"));
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    bail!(
        "this system is missing what Prim {} needs:\n  {}\nInstall the packages that provide them (on Debian/Ubuntu: libasound2 libpulse0 libx11-6 \
         libxcursor1 libxi6 libxrandr2 libxinerama1 libxext6 libxrender1 libxss1 libxtst6 libfontconfig1 libegl1 libgbm1 libdrm2 \
         libdbus-1-3 libudev1 libsystemd0 libpipewire-0.3-0) and run `prim play` again.",
        prim_client::PACKAGE_VERSION,
        problems.join("\n  ")
    )
}

extern "C" {
    fn gnu_get_libc_version() -> *const std::ffi::c_char;
}

/// Everything Prim keeps per person moves under the profile, as in `prim-try`. Only Prim's own
/// paths move: the display, PipeWire and Vulkan are found through XDG_RUNTIME_DIR and friends.
fn profile_env(cmd: &mut Command, name: &str) -> Result<()> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .context("no HOME or XDG_STATE_HOME")?;
    let home = state.join("prim/profiles").join(name);
    std::fs::create_dir_all(home.join("state"))?;
    let sock_dir = profile_socket(name).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&sock_dir)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&sock_dir, std::fs::Permissions::from_mode(0o700))?;
    cmd.env("PRIM_SOCKET", profile_socket(name));
    cmd.env("XDG_STATE_HOME", home.join("state"));
    cmd.env("PRIM_AUDIO_SETTINGS", home.join("audio.json"));
    cmd.env("PRIM_EVENT_LOG", home.join("events.jsonl"));
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    let host = host.trim();
    let base = std::env::var("PRIM_NAME").ok().filter(|v| !v.is_empty());
    cmd.env(
        "PRIM_NAME",
        match base {
            Some(b) => format!("{b}-{name}"),
            None => format!("{}-{name}", if host.is_empty() { "prim" } else { host }),
        },
    );
    Ok(())
}

unsafe fn libc_uid() -> u32 {
    extern "C" {
        fn getuid() -> u32;
    }
    getuid()
}
