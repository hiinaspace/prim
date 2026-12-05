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
//! $PRIM_BIN), so there is nothing else to start here. Flags match `prim-try`: `--xr`,
//! `--profile NAME`, and everything after `--` goes to the client.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{bail, Context, Result};

const HELP: &str = "\
prim play [--xr] [--profile NAME] [--headless] [-- client args]

Starts the room client (desktop by default) and, through it, the session. Closing the
window leaves the session and your voice running; run `prim play` again to come back.

  --xr            start in VR instead of on the desktop
  --profile NAME  a separate person on this machine: its own identity, rooms, sockets and
                  audio settings (letters, digits, - and _), e.g. to join a room as a second client
  --headless      no window (engine --headless); for checks
  --engine PATH   use another engine binary (also $PRIM_GODOT)
  -- ...          arguments for the client, e.g. -- --verify --hold 6 --report FILE
";

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    let (ours, rest) = match args.iter().position(|a| a == "--") {
        Some(i) => (args[..i].to_vec(), args[i + 1..].to_vec()),
        None => (args, Vec::new()),
    };
    let (mut xr, mut headless) = (false, false);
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
    let err = cmd.exec();
    bail!("could not start {}: {err}", engine.display())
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
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/prim-{}", unsafe { libc_uid() })));
    let sock_dir = runtime.join("prim/profiles").join(name);
    std::fs::create_dir_all(&sock_dir)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&sock_dir, std::fs::Permissions::from_mode(0o700))?;
    cmd.env("PRIM_SOCKET", sock_dir.join("room.sock"));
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
