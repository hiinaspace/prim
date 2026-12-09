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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_transport_stays_on_loopback_and_dials_nothing_until_made_reachable() {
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

    t.make_reachable().await.unwrap();
    assert!(t.is_reachable());
    assert_eq!(t.local_key(), key, "the member key changed when the room opened");
    tokio::time::timeout(Duration::from_secs(10), relay.accept())
        .await
        .expect("the opened transport never contacted its relay")
        .unwrap();
    // Idempotent.
    t.make_reachable().await.unwrap();
    t.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transport_bound_open_is_reachable_at_once() {
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = relay.local_addr().unwrap().port();
    let t = IrohTransport::bind([9u8; 32], cfg(port)).await.unwrap();
    assert!(t.is_reachable());
    tokio::time::timeout(Duration::from_secs(10), relay.accept()).await.expect("no relay contact").unwrap();
    t.shutdown().await;
}
