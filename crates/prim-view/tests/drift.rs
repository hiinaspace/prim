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
        phase: "ready".into(),
        mic_level: Some(prim_client::wire::MicLevel { rms_db: -20.5, peak_db: -6.0 }),
        loopback: prim_client::wire::Loopback { state: "done".into(), t: 1.5, of: 4.0, reason: "r".into(), refused: String::new() },
        audio: Some(prim_client::audiostate::AudioState {
            inputs: vec![prim_client::audiostate::AudioDevice { id: "i".into(), name: "In".into(), default: true }],
            outputs: vec![prim_client::audiostate::AudioDevice { id: "o".into(), name: "Out".into(), default: false }],
            input: prim_client::audiostate::AudioChoice { selected: Some("i".into()), active: "In".into() },
            output: prim_client::audiostate::AudioChoice { selected: None, active: "Out".into() },
            voice_cdb: -602,
            people: [("ab".to_string(), 300)].into(),
            notice: "n".into(),
            seq: 4,
        }),
    };
    let json = serde_json::to_value(&theirs).unwrap();
    let mine: VoiceState = serde_json::from_value(json.clone()).unwrap();
    let back = serde_json::to_value(&mine).unwrap();
    assert_eq!(json, back, "a field was added, renamed or dropped on one side");
}

#[test]
fn the_slider_curve_is_the_clients() {
    for p in 0..=250u32 {
        assert_eq!(prim_view::curve::percent_to_cdb(p), prim_client::audiostate::percent_to_cdb(p), "{p}");
    }
    for c in (-5000..=800).step_by(7) {
        assert_eq!(prim_view::curve::cdb_to_percent(c), prim_client::audiostate::cdb_to_percent(c), "{c}");
    }
    assert_eq!(prim_view::curve::SILENT, prim_client::audiostate::SILENT);
}
