//! The mirrored report type must read exactly what the session writes.

use prim_view::VoiceState;

#[test]
fn voice_state_matches_the_sessions() {
    let theirs = prim_client::session::VoiceState {
        running: true,
        wanted: true,
        mic: true,
        deaf: true,
        state: "running".into(),
        detail: "d".into(),
        pid: Some(7),
        starts: 3,
        audio_open: true,
        audio_error: "e".into(),
    };
    let json = serde_json::to_value(&theirs).unwrap();
    let mine: VoiceState = serde_json::from_value(json.clone()).unwrap();
    let back = serde_json::to_value(&mine).unwrap();
    assert_eq!(json, back, "a field was added, renamed or dropped on one side");
}
