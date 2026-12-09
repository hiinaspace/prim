//! A closed transport (a room of one that nobody can find yet): loopback only, nothing dialled
//! out, nothing published, until it is made reachable. The relay here is a listener of ours on
//! loopback, so the test sees a connection attempt without touching the internet.

use std::time::Duration;

use prim_room::transport::iroh::{IrohConfig, IrohTransport, RelaySetting};
use prim_room::transport::Transport;

fn cfg(relay_port: u16) -> IrohConfig {
    IrohConfig {
        relay: RelaySetting::Custom(vec![format!("http://127.0.0.1:{relay_port}")]),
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
    let quiet = tokio::time::timeout(Duration::from_secs(3), relay.accept()).await;
    assert!(quiet.is_err(), "a closed transport connected to its relay");
    let stray = non_loopback_sockets();
    assert!(stray.is_empty(), "a closed transport holds sockets beyond loopback: {stray:?}");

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
    use prim_room::daemon::{Daemon, DaemonOpts, Start};
    let slot: std::sync::Arc<std::sync::Mutex<Option<IrohTransport>>> = Default::default();
    let slot2 = slot.clone();
    let socket = dir.join("room.sock");
    let opts = DaemonOpts {
        state_dir: Some(dir.join("state")),
        socket: Some(socket.clone()),
        net: Some(std::sync::Arc::new(move || {
            let t = slot2.lock().unwrap().clone();
            Box::pin(async move {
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
        let t = IrohTransport::bind_closed(id.secret(), cfg(relay_port)).await.map_err(|e| anyhow::anyhow!("{e}"))?;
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
    let quiet = tokio::time::timeout(Duration::from_millis(800), relay.accept()).await;
    assert!(quiet.is_err(), "a refused invite contacted the relay");
    let stray = non_loopback_sockets();
    assert!(stray.is_empty(), "a refused invite left sockets beyond loopback: {stray:?}");

    let r = c.call(|req| Request::CreateInvite { req, expiry_in_ms: 0, relays: vec![] }).await.unwrap();
    assert!(matches!(&r, ReplyJson::Error { code } if code == "network"), "{r:?}");
    tokio::time::timeout(Duration::from_secs(10), relay.accept()).await.expect("an acceptable invite never began to open").unwrap();
    assert!(!t.is_reachable(), "the relay never answered, so the room stays closed");

    daemon.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
