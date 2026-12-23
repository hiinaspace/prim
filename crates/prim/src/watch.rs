//! `prim watch`: the standalone mpv player that cowatches through the room daemon.
//! All the work is in `prim-watch`.

use std::process::ExitCode;

use anyhow::Result;
use prim_watch::Flags;

use crate::Args;

impl Flags for Args {
    fn positional(&self) -> &[String] {
        &self.positional
    }
    fn has(&self, name: &str) -> bool {
        Args::has(self, name)
    }
    fn value(&self, name: &str) -> Option<&str> {
        Args::value(self, name)
    }
    fn values(&self, name: &str) -> Vec<&str> {
        Args::values(self, name)
    }
}

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    let args = Args::parse(args, prim_watch::VALUED_FLAGS)?;
    prim_watch::run(&args)
}

static ARB_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `prim cowatch-arbiter [--socket PATH]`: the cowatch arbiter for a daemon that has no `prim session`
/// (which runs one itself). One per daemon; a second waits on the first's lock.
pub fn run_arbiter(args: Vec<String>) -> Result<ExitCode> {
    let args = Args::parse(args, &["socket"])?;
    let socket = args
        .value("socket")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("PRIM_SOCKET").filter(|v| !v.is_empty()).map(std::path::PathBuf::from))
        .unwrap_or_else(prim_room::local::default_socket_path);
    prim_sys::signals::install_stop(&ARB_STOP)?;
    prim_sys::proc::die_with_session(|| std::process::exit(0));
    prim_watch::arbiter::run_cli(socket, &ARB_STOP)?;
    Ok(ExitCode::SUCCESS)
}
