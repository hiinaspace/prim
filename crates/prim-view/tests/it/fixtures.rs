//! Replay recorded owner-report sequences (fixtures/*.json) through `view` and check the
//! panel's invariants at every frame, and that each recording passes through the phases it claims.

mod common;
use common::*;
use prim_view::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Frame {
    t_ms: u64,
    #[serde(default = "yes")]
    ok: bool,
    voice: Option<VoiceState>,
}
fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct Fixture {
    name: String,
    #[allow(dead_code)]
    title: String,
    source: String,
    frames: Vec<Frame>,
    /// The phases the replay must visit, in order (repeats collapsed).
    phases: Vec<String>,
}

fn load() -> Vec<Fixture> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut v: Vec<Fixture> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap_or_else(|er| panic!("{:?}: {er}", e.path())))
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

#[test]
fn every_state_the_task_names_has_a_fixture() {
    let names: Vec<String> = load().into_iter().map(|f| f.name).collect();
    for want in ["starting", "live", "muted", "deafened", "no_device", "device_error", "voice_restart", "owner_unavailable"] {
        assert!(names.iter().any(|n| n == want), "missing fixture {want}; have {names:?}");
    }
}

#[test]
fn replay_keeps_every_invariant_and_visits_the_claimed_phases() {
    let base = tree(&ready(), &UiState::default()).slot_signature();
    for f in load() {
        assert!(!f.source.is_empty(), "{}: say how it was captured", f.name);
        let mut r = ready();
        r.voice = None;
        r.voice_at_ms = None;
        let mut seen: Vec<String> = vec![];
        for fr in &f.frames {
            r.now_ms = fr.t_ms;
            if fr.ok {
                if let Some(v) = &fr.voice {
                    r.voice = Some(v.clone());
                    r.voice_at_ms = Some(fr.t_ms);
                }
            }
            let t = tree(&r, &UiState::default());
            assert_eq!(t.slot_signature(), base, "{}: layout moved at {} ms", f.name, fr.t_ms);
            for n in t.nodes() {
                assert_eq!(n.enabled, n.disabled_reason.is_none(), "{}: {} at {} ms", f.name, n.id, fr.t_ms);
            }
            let v = r.voice.clone();
            if let Some(v) = v {
                if node(&t, "voice.mic").value == Value::Bool(true) {
                    assert!(v.mic, "{}: mic shown live though the report says muted at {} ms", f.name, fr.t_ms);
                }
            }
            if seen.last() != Some(&t.phase) {
                seen.push(t.phase.clone());
            }
        }
        if std::env::var_os("PRIM_VIEW_PRINT_PHASES").is_some() {
            println!("PHASES {} {}", f.name, serde_json::to_string(&seen).unwrap());
            continue;
        }
        assert_eq!(seen, f.phases, "{}: phases visited", f.name);
    }
}
