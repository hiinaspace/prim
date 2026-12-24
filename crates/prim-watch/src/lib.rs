//! `prim watch`: a standalone mpv that cowatches through the room daemon.
//!
//! The pieces: [`mpv`] (child process and JSON IPC), [`player`] (mpv as a cowatch
//! player), and this host loop, which carries `prim-client` events into
//! `prim_cowatch::Cowatch` and its actions back out. Single thread; 10 ms granularity,
//! a report and tick every 100 ms.

pub mod arbiter;
pub mod host;
pub mod mpv;
pub mod player;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use prim_client::transport::LocalTransport;
use prim_client::wire::{ReplyJson, Request};
use prim_client::{Client, ClientEvent};
use prim_cowatch::{Config, Cowatch, Event, Notice, PlayerCmd, UserCommand};

use host::{hex_key, mono_us, now_ms, status_coord, Host, Sink};

impl Sink for player::Player {
    fn apply(&mut self, cmd: &PlayerCmd) {
        player::Player::apply(self, cmd);
    }

    fn notice(&mut self, n: Notice) {
        if let Some(text) = host::notice_text(n) {
            self.mpv.show_text(&text, 3000);
        }
    }
}

pub const VALUED_FLAGS: &[&str] = &["socket", "mpv", "mpv-arg", "ipc", "tick-ms"];

const HELP: &str = "\
prim watch [options] [URL-or-file]

Plays the same video as everyone else in the room, in mpv. With a URL or file, loads
it for the room; without, joins whatever the room is watching. Pause, seek and the
mpv window's own keys change it for everyone. Close mpv or press ctrl-C to leave.

options:
  --socket PATH    room daemon socket (default $PRIM_SOCKET or $XDG_RUNTIME_DIR/prim/room.sock)
  --mpv PATH       mpv program (default $PRIM_MPV or mpv from PATH)
  --mpv-arg ARG    extra mpv argument (repeatable; also $PRIM_WATCH_MPV_ARGS, space separated)
  --ipc PATH       where mpv's JSON IPC socket goes (default beside the room socket)
";

pub trait Flags {
    fn positional(&self) -> &[String];
    fn has(&self, name: &str) -> bool;
    fn value(&self, name: &str) -> Option<&str>;
    fn values(&self, name: &str) -> Vec<&str>;
}

static STOP: AtomicBool = AtomicBool::new(false);

pub fn run(args: &dyn Flags) -> Result<ExitCode> {
    if args.has("help") {
        eprint!("{HELP}");
        return Ok(ExitCode::from(2));
    }
    let socket: PathBuf = args
        .value("socket")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("PRIM_SOCKET").filter(|v| !v.is_empty()).map(PathBuf::from))
        .unwrap_or_else(prim_room::local::default_socket_path);
    let mpv_exe = args
        .value("mpv")
        .map(str::to_string)
        .or_else(|| std::env::var("PRIM_MPV").ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "mpv".into());
    let mut mpv_args: Vec<String> = std::env::var("PRIM_WATCH_MPV_ARGS")
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    mpv_args.extend(args.values("mpv-arg").into_iter().map(str::to_string));
    let ipc = args
        .value("ipc")
        .map(PathBuf::from)
        .unwrap_or_else(|| prim_sys::mpv_ipc::endpoint(socket.parent().unwrap_or(std::path::Path::new(".")), std::process::id()));
    let source = args
        .positional()
        .first()
        .cloned()
        .filter(|s| !s.trim().is_empty())
        .map(|s| player::normalize_source(&s));
    let verbose = std::env::var_os("PRIM_WATCH_DEBUG").is_some();

    prim_sys::signals::install_stop(&STOP)?;
    // A helper the window starts lives exactly as long as the session, not as long as the
    // window: the session's pid arrives in the environment and its end ends this process.
    prim_sys::proc::die_with_session(|| {
        STOP.store(true, Ordering::SeqCst);
        // The main loop notices `STOP` and closes mpv; if it is stuck, do not linger.
        std::thread::sleep(Duration::from_secs(3));
        std::process::exit(0);
    });

    // The room's film is written by the coordinator's arbiter. `prim session` runs one beside its
    // daemon; a bare `prim room` has none, so a watcher offers one too. The lock beside the socket
    // keeps it to one per daemon: this thread waits while another holds it, and its lock goes
    // with the process.
    if std::env::var("PRIM_COWATCH_ARBITER").as_deref() != Ok("0") {
        arbiter::spawn(socket.clone(), std::sync::Arc::new(AtomicBool::new(false)));
    }

    let client = Client::start(LocalTransport::new(&socket));
    let t0 = Instant::now();
    loop {
        match client.recv_timeout(Duration::from_millis(100)) {
            Some(ClientEvent::Connected) => break,
            _ if t0.elapsed() > Duration::from_secs(10) => {
                bail!("no room daemon answering on {} (start `prim room` first)", socket.display())
            }
            _ => {}
        }
    }
    let status = match client.call(|req| Request::Status { req }, Duration::from_secs(5))? {
        ReplyJson::Status { status } => status,
        other => bail!("status: {other:?}"),
    };
    let me = status
        .get("me")
        .and_then(|v| v.as_str())
        .and_then(hex_key)
        .context("daemon status has no member key")?;

    let mpv = mpv::Mpv::spawn(&mpv_exe, &ipc, &mpv_args)?;
    let player = player::Player::new(mpv);

    let shared_queue = host::shared_queue_enabled();
    let subs = host::attach(&client, shared_queue)?;

    let mut cfg = Config::new(me, now_ms());
    cfg.shared_queue = shared_queue;
    // Test hook: the correction loop off, to show the oracles can see an offset.
    if std::env::var("PRIM_WATCH_FAULT").as_deref() == Ok("no_correction") {
        cfg.faults.no_correction = true;
    }
    let (cw, boot) = Cowatch::new(cfg, mono_us());
    let mut host = Host::new(client, cw, subs, player, verbose);
    let mut q = vec![];
    host.exec(boot, &mut q);
    for ev in q {
        host.feed(ev);
    }
    host.feed(Event::Coordinator(status_coord(&status)));
    if let Some(src) = source {
        host.feed(Event::Command(UserCommand::Load {
            kind: player::kind_of(&src),
            source: src.into_bytes(),
        }));
    }
    eprintln!("prim watch: ready (mpv ipc {})", ipc.display());

    let tick = Duration::from_millis(
        args.value("tick-ms").and_then(|v| v.parse().ok()).unwrap_or(100),
    );
    let mut last_tick = Instant::now() - tick;
    let mut last_view = Instant::now();
    let result: Result<()> = 'main: loop {
        if STOP.load(Ordering::Relaxed) {
            break Ok(());
        }
        let mut idle = true;
        while let Some(e) = host.client.try_recv() {
            idle = false;
            if let Err(e) = host.client_event(e) {
                break 'main Err(e);
            }
        }
        let (cmds, gone) = host.player.poll();
        if gone {
            break Ok(());
        }
        for c in cmds {
            idle = false;
            if verbose {
                eprintln!("prim watch: person {c:?}");
            }
            host.feed(Event::Command(c));
        }
        if verbose && last_view.elapsed() >= Duration::from_secs(2) {
            last_view = Instant::now();
            eprintln!("prim watch: t={}ms state {}", host.now_us() / 1000, host.cw.debug_state());
        }
        if last_tick.elapsed() >= tick {
            last_tick = Instant::now();
            if host.player.has_src() {
                let rep = host.player.report();
                host.feed(Event::Player(rep));
            }
            host.feed(Event::Tick);
        } else if idle {
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // Retract the capability record so a restart under the same key is not outranked by it.
    let acts = host.cw.stop();
    let mut q = vec![];
    host.exec(acts, &mut q);
    std::thread::sleep(Duration::from_millis(150));
    host.player.mpv.quit();
    result?;
    Ok(ExitCode::SUCCESS)
}
