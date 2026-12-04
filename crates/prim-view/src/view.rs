//! `view(reports, ui) -> UiTree`: the whole panel, a pure function.
//!
//! Layout is fixed. The slot list never depends on state: notices exist (empty) when there is
//! nothing to say, and say it in the space they already own.

use crate::model::*;
use crate::rule;
use crate::rules::*;
use crate::tree::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// No fresh answer from the session or voice: nothing here can be trusted or used.
    Unavailable(String),
    /// Voice is not running (off, failed, another program holds the lease).
    Off(String),
    Restarting(String),
    /// Running; the audio devices are not open yet.
    Starting,
    /// Running; the devices are not open and voice says why.
    DeviceError(String),
    Ready,
}

impl Phase {
    pub fn name(&self) -> &'static str {
        match self {
            Phase::Unavailable(_) => "unavailable",
            Phase::Off(_) => "off",
            Phase::Restarting(_) => "restarting",
            Phase::Starting => "starting",
            Phase::DeviceError(_) => "device_error",
            Phase::Ready => "ready",
        }
    }
}

/// Classify the owner's answer. The strings are what `prim-session` writes into `audio_error`
/// when it has no fresh answer (see the Godot binding notes in the round report).
pub fn phase(r: &Reports) -> Phase {
    let Some(v) = &r.voice else {
        return Phase::Unavailable("waiting for the session".into());
    };
    let at = r.voice_at_ms.unwrap_or(0);
    if rule!(stale_snapshot) && (r.voice_at_ms.is_none() || r.now_ms.saturating_sub(at) > STALE_AFTER_MS) {
        return Phase::Unavailable("voice is not answering".into());
    }
    if !v.running {
        let why = [&v.detail, &v.audio_error]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| "not running".into());
        // A voice process that died because no device would open is a device problem, and the
        // fix (another device) is in this panel.
        if why.starts_with("no usable audio") || why.starts_with("the audio device") {
            return Phase::DeviceError(short_reason(&why));
        }
        return match v.state.as_str() {
            "restarting" => Phase::Restarting(why),
            "busy" => Phase::Off("another program holds the voice lease".into()),
            _ => Phase::Off(why),
        };
    }
    if v.audio_open {
        return Phase::Ready;
    }
    match v.audio_error.as_str() {
        "" | "starting voice" | "opening the audio devices" => Phase::Starting,
        "voice is not answering" => Phase::Unavailable("voice is not answering".into()),
        e => Phase::DeviceError(short_reason(e)),
    }
}

/// The session appends the OS error to the reason ("no usable audio output (speakers): audio
/// devices would not open: ..."); the panel shows the first clause.
pub fn short_reason(s: &str) -> String {
    s.split(": ").next().unwrap_or(s).trim().to_string()
}

fn sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Why owner-controlled things are unusable (None: usable). `needs_open`: the control needs
/// the audio devices open, not just a running voice process.
fn blocked(ph: &Phase, needs_open: bool, what: &str) -> Option<String> {
    match ph {
        Phase::Ready => None,
        Phase::Unavailable(_) => Some("Voice isn't answering right now.".into()),
        Phase::Off(w) => Some(format!("Voice is off: {w}.")),
        Phase::Restarting(_) => Some("Voice is restarting.".into()),
        Phase::Starting if needs_open => Some(format!("{what} needs the audio devices, which are still opening.")),
        Phase::DeviceError(e) if needs_open => Some(format!("{what} needs the audio devices: {e}.")),
        Phase::Starting | Phase::DeviceError(_) => None,
    }
}

fn disable(n: &mut Node, reason: Option<String>) {
    match reason {
        Some(r) => {
            n.enabled = false;
            n.disabled_reason = if rule!(reason) { Some(r) } else { None };
        }
        None => {
            n.enabled = true;
            n.disabled_reason = None;
        }
    }
}

fn toggle(id: &str, label: &str, on: Value, words: (&str, &str), slot: &Slot, ui_opt: bool) -> Node {
    let mut n = Node::new(id, Role::Toggle, label);
    n.actions = vec![Action::Activate];
    n.pending = slot.pending();
    n.target = slot.target().and_then(|w| match w {
        Want::Bool(b) => Some(Value::Bool(*b)),
        _ => None,
    });
    n.value = on;
    // The mutant draws what the person asked for as if it were the answer.
    if !rule!(optimistic) && ui_opt {
        if let Some(t) = &n.target {
            n.value = t.clone();
        }
    }
    n.text = match &n.value {
        Value::Bool(true) => words.0.into(),
        Value::Bool(false) => words.1.into(),
        _ => "Unknown".into(),
    };
    n
}

fn slider(id: &str, label: &str, v: f64, max: f64, notches: Vec<f64>) -> Node {
    let mut n = Node::new(id, Role::Slider, label);
    n.actions = vec![Action::SetValue];
    n.value = Value::Number(v);
    n.range = Some(Range { min: 0.0, max, step: 5.0, unit: "%".into(), notches });
    n.text = if v > 100.0 { format!("{}% boosted", v.round()) } else { format!("{}%", v.round()) };
    if v > 100.0 {
        n.tone = Tone::Warn;
    }
    n
}

fn select(id: &str, label: &str, opts: &[Device], sel: &Option<String>, slot: &Slot) -> Node {
    let mut n = Node::new(id, Role::Select, label);
    n.actions = vec![Action::Select];
    n.options = opts.iter().map(|d| OptionItem { id: d.id.clone(), label: d.name.clone() }).collect();
    n.value = match sel {
        Some(s) => Value::Text(s.clone()),
        None => Value::Text(String::new()),
    };
    n.pending = slot.pending();
    n.target = slot.target().and_then(|w| match w {
        Want::Device(d) => Some(Value::Text(d.clone())),
        _ => None,
    });
    n.text = sel
        .as_ref()
        .and_then(|s| opts.iter().find(|d| &d.id == s))
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "System default".into());
    n
}

fn group(id: &str, label: &str, children: Vec<Node>) -> Node {
    let mut g = Node::new(id, Role::Group, label);
    g.children = children;
    g
}

fn notice(id: &str, text: &str, tone: Tone, lines: u8) -> Node {
    let mut n = Node::new(id, Role::Notice, "");
    n.text = text.into();
    n.tone = tone;
    n.reserved_lines = lines;
    n
}

pub fn view(r: &Reports, ui: &UiState) -> UiTree {
    let ph = phase(r);
    let unavailable = matches!(ph, Phase::Unavailable(_));
    let v = r.voice.clone().unwrap_or_default();

    // status
    let (text, tone) = match &ph {
        Phase::Ready => (String::new(), Tone::Normal),
        Phase::Starting => ("Opening audio devices...".into(), Tone::Info),
        Phase::DeviceError(e) => (format!("Audio device problem: {}.", e.trim_end_matches('.')), Tone::Error),
        Phase::Unavailable(_) => ("Voice unavailable: it is not answering. Controls are off until it does.".into(), Tone::Warn),
        Phase::Off(w) => (format!("Voice is off: {}.", w.trim_end_matches('.')), Tone::Warn),
        Phase::Restarting(_) => ("Voice is restarting...".into(), Tone::Info),
    };
    let action_note = match &ui.notice {
        Some(t) if r.now_ms < t.until_ms => t.text.clone(),
        _ => String::new(),
    };
    let status = group(
        "voice.status",
        "Status",
        vec![
            notice("notice.voice", &text, tone, 2),
            notice("notice.action", &action_note, if action_note.is_empty() { Tone::Normal } else { Tone::Info }, 2),
        ],
    );

    // toggles
    let mic_slot = ui.slot(Control::Mic);
    let deaf_slot = ui.slot(Control::Deaf);
    let mic_value = if unavailable { Value::Unknown } else { Value::Bool(v.mic) };
    let mut mic = toggle("voice.mic", "Microphone", mic_value, ("Live", "Muted"), &mic_slot, true);
    if matches!(mic.value, Value::Bool(true)) {
        mic.tone = Tone::Live;
    }
    // Mute stays offered while the microphone is live, whatever the devices are doing;
    // unmuting needs the devices open.
    let mic_block = if v.mic && !unavailable && ph != Phase::Ready && !matches!(ph, Phase::Off(_) | Phase::Restarting(_)) {
        None
    } else {
        blocked(&ph, true, "The microphone")
    };
    disable(&mut mic, mic_block);
    let deaf_value = if unavailable { Value::Unknown } else { Value::Bool(v.deaf) };
    let mut deaf = toggle("voice.deaf", "Deafen", deaf_value, ("Deafened", "Hearing"), &deaf_slot, true);
    disable(&mut deaf, blocked(&ph, true, "Hearing people"));
    let toggles = group("voice.toggles", "Mute and deafen", vec![mic, deaf]);

    // level and test
    let mut meter = Node::new("voice.meter", Role::Meter, "Microphone level");
    meter.range = Some(Range { min: -60.0, max: 0.0, step: 1.0, unit: "dB".into(), notches: vec![-18.0, -6.0] });
    let level = match (&r.mic_level, r.mic_level_at_ms) {
        (Some(l), Some(at)) if r.now_ms.saturating_sub(at) <= LEVEL_FRESH_MS && !unavailable => Some(*l),
        _ => None,
    };
    match level {
        Some(l) => {
            meter.value = Value::Number(l.rms_db);
            meter.secondary = Some(l.peak_db);
            meter.text = format!("{:.0} dB", l.rms_db);
            meter.tone = if l.peak_db > -3.0 { Tone::Warn } else { Tone::Live };
            disable(&mut meter, None);
        }
        None => {
            meter.value = Value::None;
            let why = if unavailable {
                "Voice isn't answering right now."
            } else if matches!(ph, Phase::Ready) && !v.mic && matches!(r.mic_test, MicTest::Idle | MicTest::Failed { .. }) {
                "Muted, so the microphone is closed. Test mic shows your level."
            } else {
                "No level yet."
            };
            disable(&mut meter, Some(why.into()));
        }
    }
    let mut test = Node::new("voice.test", Role::Button, "Test mic");
    test.actions = vec![Action::Activate];
    let (label, note, prog, active) = match &r.mic_test {
        MicTest::Idle => ("Test mic", "Records a few seconds, then plays them back.".to_string(), None, false),
        MicTest::Recording { elapsed_ms, total_ms } => (
            "Stop test",
            format!("Recording... {:.1} of {:.0} s", *elapsed_ms as f64 / 1000.0, *total_ms as f64 / 1000.0),
            Some(*elapsed_ms as f64 / (*total_ms).max(1) as f64 / 2.0),
            true,
        ),
        MicTest::Playing { elapsed_ms, total_ms } => (
            "Stop test",
            "Playing it back...".to_string(),
            Some(0.5 + *elapsed_ms as f64 / (*total_ms).max(1) as f64 / 2.0),
            true,
        ),
        MicTest::Failed { reason } => ("Test mic", format!("Test failed: {}.", reason.trim_end_matches('.')), None, false),
    };
    test.label = label.into();
    test.value = Value::Bool(active);
    test.secondary = prog;
    test.tone = if matches!(r.mic_test, MicTest::Failed { .. }) { Tone::Error } else if active { Tone::Live } else { Tone::Normal };
    let test_block = if active && !unavailable { None } else { blocked(&ph, true, "The test") };
    disable(&mut test, test_block);
    let mut test_note = notice("voice.test.note", &note, test.tone, 2);
    if test_note.tone == Tone::Live {
        test_note.tone = Tone::Info;
    }
    let levelg = group("voice.level", "Level and test", vec![meter, test, test_note]);

    // devices
    let in_slot = ui.slot(Control::Input);
    let out_slot = ui.slot(Control::Output);
    let dev_block = match &ph {
        Phase::Ready | Phase::Starting | Phase::DeviceError(_) => None,
        other => blocked(other, false, "Devices"),
    };
    let mut input = select("voice.input", "Microphone device", &r.devices.inputs, &r.devices.input, &in_slot);
    let mut output = select("voice.output", "Speakers", &r.devices.outputs, &r.devices.output, &out_slot);
    disable(&mut input, dev_block.clone().or_else(|| r.devices.inputs.is_empty().then(|| "No microphones found.".to_string())));
    disable(&mut output, dev_block.clone().or_else(|| r.devices.outputs.is_empty().then(|| "No speakers found.".to_string())));
    let devices = group("voice.devices", "Devices", vec![input, output]);

    // volumes
    let mut film = slider("volume.film", "Film volume", ui.settings.film, 100.0, vec![]);
    disable(&mut film, None);
    let mut voice_vol = slider("volume.voice", "Voices volume", ui.settings.voice, 100.0, vec![]);
    disable(&mut voice_vol, dev_block.clone());
    let volumes = group("voice.volumes", "Volume", vec![film, voice_vol]);

    // people
    let mut rows = vec![];
    for p in &r.people {
        let pv = ui.settings.people.get(&p.id).cloned().unwrap_or(PersonVol { vol: 100.0, premute: None });
        let mut vs = slider(&format!("person.{}.volume", p.id), &format!("{} volume", p.name), pv.vol, 200.0, vec![100.0]);
        disable(&mut vs, dev_block.clone());
        let mut m = Node::new(&format!("person.{}.mute", p.id), Role::Toggle, &format!("Mute {}", p.name));
        m.actions = vec![Action::Activate];
        m.value = Value::Bool(pv.vol == 0.0);
        m.text = if pv.vol == 0.0 { "Muted".into() } else { "Heard".into() };
        disable(&mut m, dev_block.clone());
        let mut row = group(&format!("person.{}", p.id), &p.name, vec![vs, m]);
        if p.speaking {
            row.tone = Tone::Live;
            row.text = "Speaking".into();
        }
        rows.push(row);
    }
    let people_note = if r.people.is_empty() { "Nobody else is here yet." } else { "" };
    let mut pchildren = vec![notice("people.note", people_note, Tone::Normal, 1)];
    pchildren.extend(rows);
    let people = group("voice.people", "People", pchildren);

    let mut slots = vec![status, toggles, levelg, devices, volumes, people];
    if !rule!(slots) {
        // The mutant drops empty notices, so the layout moves with the state.
        for s in &mut slots {
            s.children.retain(|c| !(c.role == Role::Notice && c.text.is_empty()));
        }
    }
    UiTree { schema: 1, phase: ph.name().into(), root: group("voice", "Voice and audio", slots) }
}

/// For callers that want a sentence for the notice text of a phase.
pub fn describe(ph: &Phase) -> String {
    sentence(&match ph {
        Phase::Unavailable(w) | Phase::Off(w) | Phase::Restarting(w) | Phase::DeviceError(w) => w.clone(),
        Phase::Starting => "opening the audio devices".into(),
        Phase::Ready => "ready".into(),
    })
}
