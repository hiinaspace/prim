//! `prim`: a multi-call binary. `prim room ...` runs the room daemon, `prim ctl ...`
//! talks to its local socket, `prim voice ...` is the voice client. Invoked as
//! `prim-room`, `prim-ctl` or `prim-voice` it dispatches on its own name.

mod ctl;
// The installed-copy pieces (the launcher, the self-updater, the window registry) are unix-only for now.
#[cfg(unix)]
mod play;
#[cfg(unix)]
mod update;

/// The package version as an exact, NUL-terminated marker the packers look for in the binary.
#[used]
static VERSION_MARKER: &str = concat!(env!("PRIM_VERSION_MARKER"), "\0");
mod open;
mod room;
mod session;
mod voice;
mod watch;
#[cfg(unix)]
mod windows;

use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage: prim room found|join <token>|resume <room-hex> [options]\n       \
         prim ctl [--socket PATH] <status|invite|grant|revoke|retire|close|reopen|leave|write|sub|send|listen> ...\n\
         prim voice [track] [options]\n       \
         prim watch [URL-or-file]   cowatch a video in mpv\n\
         prim cowatch-arbiter [--socket PATH]   the film's writer beside a daemon with no session (tests)\n\
         prim session [--socket PATH] [--no-voice]   the supervisor: keeps the room daemon and voice running\n\
         prim open [--client EXE ...]   show the room window (starting the session if needed)
         prim play [--xr] [--profile NAME] [--no-update] [-- client args]   start the room client from an installed copy\n\
         prim update [--check]      look for a newer version of this install and apply it\n\
         prim --version\n\
         prim ui                    the room window (dev tool)\n\
         \n\
         run `prim room --help`, `prim ctl --help` or `prim voice --help` for the options"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().collect();
    let prog = std::path::Path::new(&args[0])
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let which = match prog.as_str() {
        "prim-room" => Some("room".to_string()),
        "prim-ctl" => Some("ctl".to_string()),
        "prim-voice" => Some("voice".to_string()),
        "prim-watch" => Some("watch".to_string()),
        _ => None,
    };
    let (which, rest): (String, Vec<String>) = match which {
        Some(w) => (w, args.drain(1..).collect()),
        None => {
            if args.len() < 2 {
                return usage();
            }
            if matches!(args[1].as_str(), "--version" | "-V" | "version") {
                println!("prim {}", prim_client::PACKAGE_VERSION);
                return ExitCode::SUCCESS;
            }
            (args[1].clone(), args[2..].to_vec())
        }
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = match which.as_str() {
        "room" => rt.block_on(room::run(rest)),
        "ctl" => rt.block_on(ctl::run(rest)),
        "voice" => voice::run(rest),
        "watch" => watch::run(rest),
        "cowatch-arbiter" => watch::run_arbiter(rest),
        "session" => session::run(rest),
        "open" => open::run(rest),
        #[cfg(unix)]
        "play" => play::run(rest),
        #[cfg(unix)]
        "update" => update::run(rest),
        #[cfg(not(unix))]
        "play" | "update" => {
            eprintln!("prim {which}: not available on Windows yet");
            return ExitCode::from(2);
        }
        "ui" => run_ui(rest),
        _ => return usage(),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("prim {which}: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(feature = "ui")]
fn run_ui(args: Vec<String>) -> anyhow::Result<ExitCode> {
    prim_ui::run(args)
}

#[cfg(not(feature = "ui"))]
fn run_ui(_args: Vec<String>) -> anyhow::Result<ExitCode> {
    anyhow::bail!("this build has no window (built without the `ui` feature)")
}

/// The daemon's own argument scanner (`prim_room::args`), wrapped so this crate can implement
/// its own traits for it.
pub struct Args(pub prim_room::args::Args);

impl std::ops::Deref for Args {
    type Target = prim_room::args::Args;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Args {
    pub fn parse(args: Vec<String>, valued: &[&str]) -> anyhow::Result<Args> {
        prim_room::args::Args::parse(args, valued).map(Args)
    }
    pub fn has(&self, name: &str) -> bool {
        self.0.has(name)
    }
    pub fn value(&self, name: &str) -> Option<&str> {
        self.0.value(name)
    }
    pub fn values(&self, name: &str) -> Vec<&str> {
        self.0.values(name)
    }
}
