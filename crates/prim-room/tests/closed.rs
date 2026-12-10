//! A closed transport (a room of one that nobody can find yet): loopback only, nothing dialled
//! out, nothing published, until it is made reachable. The relay here is a listener of ours on
//! loopback, so the test sees a connection attempt without touching the internet.

use std::time::Duration;

use prim_room::transport::iroh::{IrohConfig, IrohTransport, RelaySetting};
use prim_room::transport::Transport;

fn cfg(relay_port: u16) -> IrohConfig {
    IrohConfig {
        relay: RelaySetting::Custom(vec![format!("http://127.0.0.1:{relay_port}")]),
        // Loopback, so that opening it never leaves the machine and the portmapper stays off.
        bind: Some("127.0.0.1:0".parse().unwrap()),
        online_timeout: Duration::from_millis(300),
        ..Default::default()
    }
}

/// The sockets this process holds (so not the rest of the machine's: /proc/self/net lists the
/// whole network namespace) that are bound to something other than loopback: a wildcard or a
/// routable address. A portmapper or net-report probe opens an unspecified-address socket to
/// talk to a gateway or relay.
fn non_loopback_sockets() -> Vec<String> {
    let mut mine = std::collections::HashSet::new();
    for e in std::fs::read_dir("/proc/self/fd").unwrap().flatten() {
        if let Ok(t) = std::fs::read_link(e.path()) {
            if let Some(i) = t.to_str().and_then(|t| t.strip_prefix("socket:[")).and_then(|t| t.strip_suffix(']')) {
                mine.insert(i.to_string());
            }
        }
    }
    let mut out = vec![];
    for f in ["udp", "udp6", "tcp", "tcp6"] {
        let Ok(t) = std::fs::read_to_string(format!("/proc/self/net/{f}")) else { continue };
        for line in t.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 || !mine.contains(cols[9]) {
                continue;
            }
            let Some((addr, _port)) = cols[1].split_once(':') else { continue };
            // 127.0.0.1 is 0100007F; ::1 is 00000000000000000000000001000000.
            if addr != "0100007F" && addr != "00000000000000000000000001000000" {
                out.push(format!("{f} {}", cols[1]));
            }
        }
    }
    out
}

/// Everything this process holds beyond loopback at any moment of `window` (a probe socket can be
/// short-lived, so one look at the end proves nothing), and whether `relay` was contacted.
async fn watch_window(window: Duration, relay: &tokio::net::TcpListener) -> (Vec<String>, bool) {
    let end = tokio::time::Instant::now() + window;
    let mut stray = std::collections::BTreeSet::new();
    let mut contacted = false;
    while tokio::time::Instant::now() < end {
        stray.extend(non_loopback_sockets());
        if tokio::time::timeout(Duration::from_millis(20), relay.accept()).await.is_ok() {
            contacted = true;
        }
    }
    (stray.into_iter().collect(), contacted)
}

/// The tests share one process, and so its sockets: one at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Which way the "closed means closed" check is made: the builder disables the portmapper (UPnP /
/// PCP / NAT-PMP), the net-report probes, the relay and the address lookup (see `bind_endpoint`),
/// and this test asserts it from outside by reading the process's sockets in /proc. A network
/// namespace holding only `lo` was considered and not used: an unprivileged `unshare -rn` has no
/// gateway, so a probe would have nothing to leave through and the test would pass vacuously.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_transport_stays_on_loopback_and_dials_nothing_until_made_reachable() {
    let _one = SERIAL.lock().await;
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = relay.local_addr().unwrap().port();
    let t = IrohTransport::bind_closed([7u8; 32], cfg(port)).await.unwrap();
    let key = t.local_key();
    assert!(!t.is_reachable());
    let socks = t.bound_sockets();
    assert!(!socks.is_empty() && socks.iter().all(|a| a.ip().is_loopback()), "bound beyond loopback: {socks:?}");
    // Long enough for an endpoint that was going to home on its relay to have done so.
    let (stray, contacted) = watch_window(Duration::from_secs(3), &relay).await;
    assert!(!contacted, "a closed transport connected to its relay");
    assert!(stray.is_empty(), "a closed transport held sockets beyond loopback: {stray:?}");

    // The relay never answers (it only accepts), so the room cannot be opened: the attempt
    // contacts it, fails, and leaves the closed endpoint running with the same key.
    let err = t.make_reachable().await.unwrap_err();
    assert!(err.to_string().contains("relay"), "{err}");
    tokio::time::timeout(Duration::from_secs(10), relay.accept())
        .await
        .expect("the attempt never contacted the relay")
        .unwrap();
    assert!(!t.is_reachable());
    assert_eq!(t.local_key(), key);
    let socks = t.bound_sockets();
    assert!(!socks.is_empty() && socks.iter().all(|a| a.ip().is_loopback()), "a failed opening left {socks:?}");
    t.shutdown().await;
    // A shut-down transport never reports success.
    assert!(t.make_reachable().await.is_err());
    assert!(!t.is_reachable());
}

/// With no relay to wait for (peers dial direct addresses) the opening succeeds, keeps the key
/// and binds the configured address.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_without_a_relay_succeeds_and_keeps_the_key() {
    let _one = SERIAL.lock().await;
    let cfg = IrohConfig { relay: RelaySetting::Disabled, bind: Some("127.0.0.1:0".parse().unwrap()), ..Default::default() };
    let t = IrohTransport::bind_closed([5u8; 32], cfg).await.unwrap();
    let key = t.local_key();
    t.make_reachable().await.unwrap();
    assert!(t.is_reachable());
    assert_eq!(t.local_key(), key);
    t.make_reachable().await.unwrap(); // idempotent
    t.shutdown().await;
    assert!(!t.is_reachable());
    assert!(t.make_reachable().await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transport_bound_open_is_reachable_at_once() {
    let _one = SERIAL.lock().await;
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = relay.local_addr().unwrap().port();
    let t = IrohTransport::bind([9u8; 32], cfg(port)).await.unwrap();
    assert!(t.is_reachable());
    tokio::time::timeout(Duration::from_secs(10), relay.accept()).await.expect("no relay contact").unwrap();
    t.shutdown().await;
}

/// A closed room's daemon, its local socket, and the closed transport with a relay that is a
/// listener of ours (a connection attempt is visible, and nothing leaves the machine).
async fn closed_daemon(
    dir: &std::path::Path,
    relay_port: u16,
) -> (prim_room::daemon::Daemon, IrohTransport, std::path::PathBuf) {
    closed_daemon_with(dir, cfg(relay_port), Net::Open).await
}

/// What the opening does (the net switch of a closed room), with no network involved.
#[derive(Clone, Copy)]
enum Net {
    /// The transport's own `make_reachable`.
    Open,
    /// Fails at once (an offline relay).
    Fail,
    /// Never returns (a relay that never answers, until the daemon shuts down).
    Hang,
    /// Openings are made one at a time; the first waits 300 ms and fails, the rest succeed.
    FirstFailsSlowly,
}

/// As `closed_daemon`, with the transport's configuration and what the opening does. The state
/// home is always a scratch one under `dir` (a test daemon that promotes never writes into the
/// user's own).
async fn closed_daemon_with(
    dir: &std::path::Path,
    tcfg: IrohConfig,
    net: Net,
) -> (prim_room::daemon::Daemon, IrohTransport, std::path::PathBuf) {
    use prim_room::daemon::{Daemon, DaemonOpts, Start};
    with_state_home(&dir.join("xdg-state"));
    let gate = std::sync::Arc::new(tokio::sync::Mutex::new(0usize));
    let slot: std::sync::Arc<std::sync::Mutex<Option<IrohTransport>>> = Default::default();
    let slot2 = slot.clone();
    let socket = dir.join("room.sock");
    let opts = DaemonOpts {
        state_dir: Some(dir.join("state")),
        socket: Some(socket.clone()),
        net: Some(std::sync::Arc::new(move || {
            let t = slot2.lock().unwrap().clone();
            let gate = gate.clone();
            Box::pin(async move {
                match net {
                    Net::Fail => return Err("relay offline".to_string()),
                    Net::Hang => std::future::pending::<()>().await,
                    Net::FirstFailsSlowly => {
                        let mut n = gate.lock().await;
                        *n += 1;
                        if *n == 1 {
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            return Err("relay offline".to_string());
                        }
                    }
                    Net::Open => {}
                }
                match t {
                    Some(t) => t.make_reachable().await.map_err(|e| e.to_string()),
                    None => Err("no transport".to_string()),
                }
            })
        })),
        ..Default::default()
    };
    let slot3 = slot.clone();
    let daemon = Daemon::start(opts, Start::Found { meta: vec![] }, move |id| async move {
        let t = IrohTransport::bind_closed(id.secret(), tcfg).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        *slot3.lock().unwrap() = Some(t.clone());
        Ok(t)
    })
    .await
    .unwrap();
    let t = slot.lock().unwrap().clone().unwrap();
    (daemon, t, socket)
}

/// The invite check is the core's own (`Room::check_invite`), asked before the endpoint is touched:
/// an invite with three relay hints (the core allows two) is refused with `too_large` and the room
/// is still closed: not reachable, no relay contacted, no socket beyond loopback. An acceptable one
/// does start the opening (it contacts the relay, which here never answers, so the reply is
/// `network`), so the check is not what keeps the room closed in general.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_the_core_would_refuse_leaves_the_room_closed() {
    use prim_room::local::{Client, ReplyJson, Request};
    let _one = SERIAL.lock().await;
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = relay.local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("prim-closed-invite-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (daemon, t, socket) = closed_daemon(&dir, port).await;
    let mut c = Client::connect(&socket).await.unwrap();

    let three: Vec<String> = (0..3).map(|i| format!("http://127.0.0.1:{}", 1000 + i)).collect();
    let r = c.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: three }).await.unwrap();
    assert!(matches!(&r, ReplyJson::Error { code } if code == "too_large"), "{r:?}");
    assert!(!t.is_reachable(), "a refused invite opened the endpoint");
    let (stray, contacted) = watch_window(Duration::from_millis(1500), &relay).await;
    assert!(!contacted, "a refused invite contacted the relay");
    assert!(stray.is_empty(), "a refused invite left sockets beyond loopback: {stray:?}");

    let r = c.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }).await.unwrap();
    assert!(matches!(&r, ReplyJson::Error { code } if code == "network"), "{r:?}");
    tokio::time::timeout(Duration::from_secs(10), relay.accept()).await.expect("an acceptable invite never began to open").unwrap();
    assert!(!t.is_reachable(), "the relay never answered, so the room stays closed");
    // Nothing during any of it was bound beyond loopback (the opening binds the configured address).
    let (stray, _) = watch_window(Duration::from_millis(500), &relay).await;
    assert!(stray.is_empty(), "an opening that failed left sockets beyond loopback: {stray:?}");

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}


// ---- Promotion: the room stops being disposable the moment its first invite succeeds. ----

fn loopback_cfg() -> IrohConfig {
    IrohConfig { relay: RelaySetting::Disabled, bind: Some("127.0.0.1:0".parse().unwrap()), ..Default::default() }
}

/// Run `f` with `XDG_STATE_HOME` at `state_home` (the tests are serialised by `SERIAL`, which the
/// caller holds).
fn with_state_home(state_home: &std::path::Path) {
    // SAFETY: only called while holding SERIAL, and no other test thread reads the environment.
    unsafe { std::env::set_var("XDG_STATE_HOME", state_home) };
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("prim-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn status(c: &mut prim_room::local::Client) -> prim_room::local::StatusJson {
    use prim_room::local::{ReplyJson, Request};
    match c.call(|req| Request::Status { req }).await.unwrap() {
        ReplyJson::Status { status } => status,
        r => panic!("{r:?}"),
    }
}

fn entries(p: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(p)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// The first successful invite persists the room under the normal rooms directory (full state, the
/// same place a `found` without `--closed` uses) and status says so; quitting and resuming it
/// brings back the same room with the same keyholder authority, and the minted token still decodes
/// to that room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_invite_persists_the_room_and_it_resumes_with_the_same_authority() {
    use prim_room::daemon::{Daemon, DaemonOpts, Start};
    use prim_room::local::{Client, ReplyJson, Request};
    let _one = SERIAL.lock().await;
    let dir = scratch("promote");
    let (daemon, _t, socket) = closed_daemon_with(&dir, loopback_cfg(), Net::Open).await;
    let mut c = Client::connect(&socket).await.unwrap();
    let before = status(&mut c).await;
    assert!(!before.promoted);
    let room = before.room.clone().unwrap();
    assert!(entries(&dir.join("xdg-state")).is_empty(), "nothing is kept outside the solo dir before an invite");

    let r = c.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }).await.unwrap();
    let ReplyJson::Invite { token } = r else { panic!("{r:?}") };
    let after = status(&mut c).await;
    assert!(after.promoted, "status does not say the room was promoted");
    let kept = dir.join("xdg-state/prim/rooms").join(&room);
    assert!(kept.join("room.bin").is_file() && kept.join("identity.key").is_file(), "{:?}", entries(&kept));
    assert_eq!(entries(&dir.join("xdg-state/prim/rooms")), vec![room.clone()]);
    let id = room_core::ids::RoomId::from_hex(&room).unwrap();
    assert_eq!(prim_room::state::room_dir(&id), kept);
    daemon.shutdown().await;

    // Resume from the normal location by room id.
    let again = Daemon::start(
        DaemonOpts { resume_room: Some(id), socket: Some(dir.join("again.sock")), ..Default::default() },
        Start::Resume,
        |id| async move {
            IrohTransport::bind(id.secret(), loopback_cfg()).await.map_err(|e| anyhow::anyhow!("{e}"))
        },
    )
    .await
    .unwrap();
    let mut c2 = Client::connect(&dir.join("again.sock")).await.unwrap();
    let st = status(&mut c2).await;
    assert_eq!(st.room.as_deref(), Some(room.as_str()));
    assert_eq!(st.me, before.me, "the resumed room is a different member");
    assert!(st.members.iter().any(|m| m.key == st.me && m.keyholder), "the keyholder lost authority: {st:?}");
    assert!(!token.is_empty());
    // And it can still invite: the authority is real, not just displayed.
    let r = c2.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }).await.unwrap();
    assert!(matches!(r, ReplyJson::Invite { .. }), "{r:?}");
    again.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A persist that cannot be done fails the invite (`persist`) and leaves the room closed and
/// implicit: not reachable, `promoted` false, nothing on disk outside the runtime dir.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_persist_fails_the_invite_and_leaves_the_room_closed_and_implicit() {
    use prim_room::local::{Client, ReplyJson, Request};
    let _one = SERIAL.lock().await;
    let dir = scratch("promote-persist");
    // A *file* where the state home should be: no rooms directory can be made under it.
    let blocked = dir.join("not-a-dir");
    std::fs::write(&blocked, b"x").unwrap();
    let (daemon, t, socket) = closed_daemon_with(&dir, loopback_cfg(), Net::Open).await;
    with_state_home(&blocked);
    let mut c = Client::connect(&socket).await.unwrap();
    let r = c.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }).await.unwrap();
    assert!(matches!(&r, ReplyJson::Error { code } if code == "persist"), "{r:?}");
    assert!(!t.is_reachable(), "a failed persist opened the endpoint");
    assert!(!status(&mut c).await.promoted);
    assert_eq!(std::fs::read(&blocked).unwrap(), b"x", "something else was written there");
    assert_eq!(entries(&dir), vec!["not-a-dir".to_string(), "room.sock".to_string(), "state".to_string()]);
    // No member was minted: the room is still alone and no token exists.
    assert_eq!(status(&mut c).await.members.len(), 1);
    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// An opening that fails (relay offline) leaves no half state: the room is still closed, still
/// implicit, the directory the attempt created is gone again and the solo dir still holds the
/// room, and a later invite that can open works and promotes then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_opening_leaves_no_half_state() {
    use prim_room::local::{Client, ReplyJson, Request};
    let _one = SERIAL.lock().await;
    let dir = scratch("promote-open");
    let home = dir.join("xdg-state");
    // A neighbour room that is not ours: it must survive untouched.
    let neighbour = home.join("prim/rooms/aaaa");
    std::fs::create_dir_all(&neighbour).unwrap();
    std::fs::write(neighbour.join("room.bin"), b"theirs").unwrap();
    let (daemon, t, socket) = closed_daemon_with(&dir, loopback_cfg(), Net::Fail).await;
    let mut c = Client::connect(&socket).await.unwrap();
    let r = c.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }).await.unwrap();
    assert!(matches!(&r, ReplyJson::Error { code } if code == "network"), "{r:?}");
    assert!(!t.is_reachable());
    assert!(!status(&mut c).await.promoted);
    assert_eq!(entries(&home.join("prim/rooms")), vec!["aaaa".to_string()], "the attempt left a directory");
    assert_eq!(std::fs::read(neighbour.join("room.bin")).unwrap(), b"theirs");
    assert!(dir.join("state/room.bin").is_file(), "the solo dir lost the room");
    assert_eq!(status(&mut c).await.members.len(), 1);
    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two Invites at once, the first opening failing after a wait and the second succeeding: the
/// Invites are one at a time through promote, open, commit and mint, so one fails and undoes its
/// promotion and the other promotes afresh and succeeds. Whenever a token is returned the room is
/// in the rooms directory and status says promoted; no token is out for a room that is not saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_invites_at_once_never_mint_for_an_unsaved_room() {
    use prim_room::local::{Client, ReplyJson, Request};
    let _one = SERIAL.lock().await;
    let dir = scratch("promote-two");
    let (daemon, _t, socket) = closed_daemon_with(&dir, loopback_cfg(), Net::FirstFailsSlowly).await;
    let mut a = Client::connect(&socket).await.unwrap();
    let mut b = Client::connect(&socket).await.unwrap();
    let mut probe = Client::connect(&socket).await.unwrap();
    let room = status(&mut probe).await.room.unwrap();
    let (ra, rb) = tokio::join!(
        a.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }),
        b.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }),
    );
    let replies = [ra.unwrap(), rb.unwrap()];
    let tokens = replies.iter().filter(|r| matches!(r, ReplyJson::Invite { .. })).count();
    let kept = dir.join("xdg-state/prim/rooms").join(&room).join("room.bin");
    if tokens > 0 {
        assert!(kept.is_file(), "a token was returned for a room that is not saved: {replies:?}");
        assert!(status(&mut probe).await.promoted, "a token was returned for a room not marked promoted: {replies:?}");
    }
    assert_eq!(tokens, 1, "one invite fails with the relay, the other must succeed: {replies:?}");
    assert!(replies.iter().any(|r| matches!(r, ReplyJson::Error { code } if code == "network")), "{replies:?}");
    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A graceful shutdown while an Invite is still opening (nothing committed, so no token exists)
/// puts the room back where it was: the rooms directory holds nothing of it and the solo state
/// still does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutting_down_mid_invite_undoes_the_uncommitted_promotion() {
    use prim_room::local::{Client, Request};
    let _one = SERIAL.lock().await;
    let dir = scratch("promote-shutdown");
    let (daemon, _t, socket) = closed_daemon_with(&dir, loopback_cfg(), Net::Hang).await;
    let mut c = Client::connect(&socket).await.unwrap();
    let mut inviter = Client::connect(&socket).await.unwrap();
    let room = status(&mut c).await.room.unwrap();
    let hung = tokio::spawn(async move {
        let _ = inviter.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }).await;
    });
    let kept = dir.join("xdg-state/prim/rooms").join(&room);
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while !kept.join("room.bin").is_file() {
        assert!(tokio::time::Instant::now() < end, "the invite never promoted");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!status(&mut c).await.promoted, "promoted before the opening finished");
    daemon.shutdown().await;
    hung.abort();
    assert!(!kept.exists(), "an uncommitted promotion outlived the shutdown: {:?}", entries(&dir.join("xdg-state/prim/rooms")));
    assert!(dir.join("state/room.bin").is_file(), "the solo state was lost");
    let _ = std::fs::remove_dir_all(&dir);
}
