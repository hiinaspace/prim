//! `prim session`: the supervisor (crate `prim-session`).

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;

use crate::Args;

const HELP: &str = "\
prim session [--socket PATH] [--no-voice] [--solo]

Runs the supervisor: starts and keeps `prim room` and `prim voice`, and answers
create/join/leave/voice requests on session.sock (beside the room socket). A second
`prim session` finds the first and exits. Drive it with `prim ctl session ...`.

  --socket PATH   the room daemon's local socket (default $PRIM_SOCKET, else
                  $XDG_RUNTIME_DIR/prim/room.sock)
  --no-voice      do not start voice by itself when a room comes up
  --solo          keep you in a private room of your own whenever you are in no other: found one
                  at start (loopback only, nothing published) and again after Leave or a failed
                  join; Invite opens it to the network. `prim open` starts sessions this way.
  --client EXE    the room window's program (Godot). With it the session starts the window
                  when asked to show it, and the window is its child: it ends with the session.
  --client-arg A  an argument for it (repeat); --client-cwd DIR runs it there
";

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    let args = Args::parse(args, &["socket", "client", "client-arg", "client-cwd"])?;
    if args.has("help") {
        eprint!("{HELP}");
        return Ok(ExitCode::from(2));
    }
    prim_session::run(prim_session::Options {
        room_socket: args
            .value("socket")
            .map(PathBuf::from)
            .unwrap_or_else(prim_client::paths::room_socket),
        voice: !args.has("no-voice"),
        solo: args.has("solo"),
        client: args.value("client").map(|exe| prim_client::session::ClientLaunch {
            exe: PathBuf::from(exe),
            args: args.values("client-arg").into_iter().map(str::to_string).collect(),
            cwd: args.value("client-cwd").map(PathBuf::from),
        }),
    })?;
    Ok(ExitCode::SUCCESS)
}
