//! Wiring round 4: the voice process is the authority for mic and deafen. These tests talk
//! to a real voice client through a mock daemon.

mod common;

use std::time::Duration;

use common::*;
use prim_voice::{CaptureSpec, Client, Config};
use room_core::rt::RtMsg;

/// A Mute's acknowledgement is the last thing the encoder does before going quiet: no
/// frame (no fade tail, no end marker) reaches the wire after voice reports the Mute
/// applied, until an Unmute is accepted. Checked over several mute/unmute rounds, in the
/// order the daemon reads the socket.
#[test]
fn a_mute_ack_is_the_last_thing_on_the_wire() {
    let (mock, conn) = Mock::spawn(key(9), false);
    let c = Client::start(
        conn,
        Config {
            capture: CaptureSpec::ToneAuto,
            incarnation: Some(77),
            start_muted: true,
            ..Config::default()
        },
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let unmute = |req: u32| RtMsg::VoiceControl { req, mic: Some(true), deaf: None, tray_live: None };
    let mute = |req: u32| RtMsg::VoiceControl { req, mic: Some(false), deaf: None, tray_live: None };
    let mut log = Vec::new();
    for round in 0..5u32 {
        let (u, m) = (10 + 2 * round, 11 + 2 * round);
        mock.send(&unmute(u));
        std::thread::sleep(Duration::from_millis(300 + 37 * round as u64));
        mock.send(&mute(m));
        std::thread::sleep(Duration::from_millis(300));
        log.extend(mock.drain());
    }
    c.stop();
    let mut muted_at = None;
    let mut frames_live = 0;
    for (i, (_, msg)) in log.iter().enumerate() {
        match msg {
            RtMsg::VoiceReport { ack, .. } if *ack >= 10 && ack % 2 == 1 => muted_at = Some((*ack, i)),
            RtMsg::VoiceReport { ack, .. } if *ack >= 10 && ack % 2 == 0 => muted_at = None,
            RtMsg::VoiceOut { env, .. } => {
                assert!(
                    muted_at.is_none(),
                    "a frame (seq {}) reached the wire after voice acknowledged Mute {:?}",
                    env.seq,
                    muted_at
                );
                frames_live += 1;
            }
            _ => {}
        }
    }
    assert!(frames_live >= 5 * 10, "a live mic sends frames: {frames_live}");
}
