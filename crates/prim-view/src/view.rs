//! `view(reports, ui) -> UiTree`: the whole panel, a pure function.
//!
//! Layout is fixed. The slot list never depends on state: notices exist (empty) when there is
//! nothing to say, and say it in the space they already own.

use crate::model::*;
use crate::layout::*;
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

/// Classify the owner's answer. The session decides (`VoiceState::phase`, see `prim-session`'s
/// `phase_of`); this reads that word and adds only what the session cannot know: that its own
/// answer is old.
pub fn phase(r: &Reports) -> Phase {
    let Some(v) = &r.voice else {
        return Phase::Unavailable("waiting for the session".into());
    };
    let at = r.voice_at_ms.unwrap_or(0);
    if rule!(stale_snapshot) && (r.voice_at_ms.is_none() || r.now_ms.saturating_sub(at) > STALE_AFTER_MS) {
        return Phase::Unavailable("voice is not answering".into());
    }
    let why = [&v.detail, &v.audio_error]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| "not running".into());
    if !rule!(phase_field) {
        return legacy_phase(v, &why);
    }
    match v.phase.as_str() {
        "ready" => Phase::Ready,
        "starting" => Phase::Starting,
        "device_error" => Phase::DeviceError(short_reason(&why)),
        "unavailable" => Phase::Unavailable("voice is not answering".into()),
        "restarting" => Phase::Restarting(why),
        "busy" => Phase::Off("another program holds the voice lease".into()),
        "off" => Phase::Off(why),
        _ => Phase::Unavailable("this session does not say what voice is doing".into()),
    }
}

/// What round 1 did: read the words in `audio_error`. Only the red check builds this.
fn legacy_phase(v: &VoiceState, why: &str) -> Phase {
    if !v.running {
        return match v.state.as_str() {
            "restarting" => Phase::Restarting(why.into()),
            "busy" => Phase::Off("another program holds the voice lease".into()),
            _ => Phase::Off(why.into()),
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

/// The loopback test as the panel shows it: button label, the note under it, progress, whether it
/// is running (so the button stops it) and whether it failed.
struct TestView {
    label: &'static str,
    note: String,
    progress: Option<f64>,
    active: bool,
    failed: bool,
}

fn test_view(v: &VoiceState) -> TestView {
    let lb = &v.loopback;
    let frac = |t: f32, of: f32| (t as f64 / (of as f64).max(0.1)).clamp(0.0, 1.0);
    match lb.state.as_str() {
        "recording" => TestView {
            label: "Stop test",
            note: format!("Recording... {:.1} of {:.0} s", lb.t, lb.of),
            progress: Some(frac(lb.t, lb.of) / 2.0),
            active: true,
            failed: false,
        },
        "playing" => TestView {
            label: "Stop test",
            note: "Playing it back...".into(),
            progress: Some(0.5 + frac(lb.t, lb.of) / 2.0),
            active: true,
            failed: false,
        },
        "done" => TestView { label: "Test mic", note: "Done. Press again to repeat.".into(), progress: None, active: false, failed: false },
        "failed" => TestView {
            label: "Test mic",
            note: format!("Test failed: {}.", lb.reason.trim_end_matches('.')),
            progress: None,
            active: false,
            failed: true,
        },
        _ => TestView { label: "Test mic", note: "Records a few seconds, then plays them back.".into(), progress: None, active: false, failed: false },
    }
}

fn empty_row(i: usize) -> Node {
    group(&format!("row.{i}"), "", vec![])
}

fn row(i: usize, kids: Vec<(Node, u8)>) -> Node {
    let mut g = empty_row(i);
    g.children = kids
        .into_iter()
        .map(|(mut n, w)| {
            n.weight = w;
            n
        })
        .collect();
    g
}

fn unwired(r: &Reports, what: &str) -> Option<String> {
    (rule!(unwired) && r.unwired.iter().any(|u| u == what)).then(|| "Not available in this version yet.".to_string())
}

/// How many pages the volumes tab needs for this many people.
pub fn volume_pages(people: usize) -> usize {
    if !rule!(paging) || people <= PEOPLE_FIRST_PAGE {
        1
    } else {
        1 + (people - PEOPLE_FIRST_PAGE).div_ceil(PEOPLE_PER_PAGE)
    }
}

pub fn pages_of(tab: Tab, r: &Reports) -> usize {
    match tab {
        Tab::Own => 1,
        Tab::Volumes => volume_pages(r.people.len()),
    }
}

pub fn view(r: &Reports, ui: &UiState) -> UiTree {
    let ph = phase(r);
    let unavailable = matches!(ph, Phase::Unavailable(_));
    let v = r.voice.clone().unwrap_or_default();
    let tab = ui.tab;
    let pages = pages_of(tab, r);
    let page = (ui.page as usize).min(pages - 1);

    // status: two notices, always there
    let (text, tone) = match &ph {
        Phase::Ready => (String::new(), Tone::Normal),
        Phase::Starting => ("Opening audio devices...".into(), Tone::Info),
        Phase::DeviceError(e) => (format!("Audio device problem: {}.", e.trim_end_matches('.')), Tone::Error),
        Phase::Unavailable(_) => ("Voice unavailable: it is not answering. You can still mute.".into(), Tone::Warn),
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

    // tabs
    let tab_node = |id: &str, label: &str, me: Tab| {
        let mut n = Node::new(id, Role::Tab, label);
        n.actions = vec![Action::Activate];
        n.value = Value::Bool(tab == me);
        n.tone = if tab == me { Tone::Info } else { Tone::Normal };
        n
    };
    let tabs = group("voice.tabs", "Tabs", vec![tab_node("tab.own", "Your voice", Tab::Own), tab_node("tab.volumes", "Volumes", Tab::Volumes)]);

    // the dev block shared by the volume and device controls
    let dev_block = match &ph {
        Phase::Ready | Phase::Starting | Phase::DeviceError(_) => None,
        other => blocked(other, false, "Devices"),
    };

    // rows
    let mut rows: Vec<Node> = vec![];
    match tab {
        Tab::Own => {
            // mic
            let mic_slot = ui.slot(Control::Mic);
            let deaf_slot = ui.slot(Control::Deaf);
            let mic_value = if unavailable { Value::Unknown } else { Value::Bool(v.mic) };
            let mut mic = toggle("voice.mic", "Microphone", mic_value, ("Live", "Muted"), &mic_slot, true);
            if matches!(mic.value, Value::Bool(true)) {
                mic.tone = Tone::Live;
            }
            // A live microphone can always be closed, and one whose state is not known may be
            // live: muting stays offered then. Opening it needs the devices.
            let mic_block = if rule!(mute_unavailable) && unavailable {
                None
            } else if v.mic && !unavailable && ph != Phase::Ready && !matches!(ph, Phase::Off(_) | Phase::Restarting(_)) {
                None
            } else {
                blocked(&ph, true, "The microphone")
            };
            disable(&mut mic, mic_block);
            let deaf_value = if unavailable { Value::Unknown } else { Value::Bool(v.deaf) };
            let mut deaf = toggle("voice.deaf", "Deafen", deaf_value, ("Deafened", "Hearing"), &deaf_slot, true);
            disable(&mut deaf, blocked(&ph, true, "Hearing people"));

            // meter
            let mut meter = Node::new("voice.meter", Role::Meter, "Microphone level");
            meter.range = Some(Range { min: -60.0, max: 0.0, step: 1.0, unit: "dB".into(), notches: vec![-18.0, -6.0] });
            let smooth = match (&r.level, r.level_at_ms) {
                (Some(l), Some(at)) if r.now_ms.saturating_sub(at) <= LEVEL_FRESH_MS => Some(*l),
                _ => None,
            };
            let level = if unavailable { None } else { smooth.or(v.mic_level) };
            let tv = test_view(&v);
            match level {
                Some(l) => {
                    meter.value = Value::Number(l.rms_db as f64);
                    meter.secondary = Some(l.peak_db as f64);
                    meter.text = format!("{:.0} dB", l.rms_db);
                    meter.tone = if l.peak_db > -3.0 { Tone::Warn } else { Tone::Live };
                    disable(&mut meter, None);
                }
                None => {
                    meter.value = Value::None;
                    let why = if unavailable {
                        "Voice isn't answering right now."
                    } else if matches!(ph, Phase::Ready) {
                        "No level yet."
                    } else {
                        "No microphone is open."
                    };
                    disable(&mut meter, Some(why.into()));
                }
            }

            // test
            let mut test = Node::new("voice.test", Role::Button, "Test mic");
            test.actions = vec![Action::Activate];
            test.label = tv.label.into();
            test.value = Value::Bool(tv.active);
            test.secondary = tv.progress;
            test.tone = if tv.failed { Tone::Error } else if tv.active { Tone::Live } else { Tone::Normal };
            let test_block = if tv.active && !unavailable { None } else { blocked(&ph, true, "The test") };
            disable(&mut test, test_block);
            let mut test_note = notice("voice.test.note", &tv.note, test.tone, 2);
            if test_note.tone == Tone::Live {
                test_note.tone = Tone::Info;
            }

            // devices
            let in_slot = ui.slot(Control::Input);
            let out_slot = ui.slot(Control::Output);
            let mut input = select("voice.input", "Microphone device", &r.devices.inputs, &r.devices.input, &in_slot);
            let mut output = select("voice.output", "Speakers", &r.devices.outputs, &r.devices.output, &out_slot);
            let unw = unwired(r, "devices");
            disable(&mut input, unw.clone().or(dev_block.clone()).or_else(|| r.devices.inputs.is_empty().then(|| "No microphones found.".to_string())));
            disable(&mut output, unw.or(dev_block.clone()).or_else(|| r.devices.outputs.is_empty().then(|| "No speakers found.".to_string())));

            rows.push(row(0, vec![(mic, 1)]));
            rows.push(row(1, vec![(deaf, 1)]));
            rows.push(row(2, vec![(meter, 1)]));
            rows.push(row(3, vec![(test, 2), (test_note, 3)]));
            rows.push(row(4, vec![(input, 1)]));
            rows.push(row(5, vec![(output, 1)]));
        }
        Tab::Volumes => {
            let mut people_slice: &[Person] = &r.people;
            if rule!(paging) {
                let (from, to) = if page == 0 {
                    (0, PEOPLE_FIRST_PAGE.min(r.people.len()))
                } else {
                    let from = PEOPLE_FIRST_PAGE + (page - 1) * PEOPLE_PER_PAGE;
                    (from, (from + PEOPLE_PER_PAGE).min(r.people.len()))
                };
                people_slice = &r.people[from.min(r.people.len())..to];
            }
            if page == 0 {
                let mut media = slider("volume.media", "Media volume", ui.settings.media, 100.0, vec![]);
                disable(&mut media, unwired(r, "media_volume"));
                let mut voice_vol = slider("volume.voice", "Voices volume", ui.settings.voice, 100.0, vec![]);
                disable(&mut voice_vol, unwired(r, "voice_volume").or(dev_block.clone()));
                rows.push(row(0, vec![(media, 1)]));
                rows.push(row(1, vec![(voice_vol, 1)]));
            }
            if page == 0 && r.people.is_empty() {
                let mut note = Node::new("people.note", Role::Label, "");
                note.text = "Nobody else is here yet.".into();
                rows.push(row(rows.len(), vec![(note, 1)]));
            }
            for p in people_slice {
                let pv = ui.settings.people.get(&p.id).cloned().unwrap_or(PersonVol { vol: 100.0, premute: None });
                let block = unwired(r, "person_volume").or(dev_block.clone());
                let mut name = Node::new(&format!("person.{}.name", p.id), Role::Label, &p.name);
                name.text = p.name.clone();
                if p.speaking {
                    name.tone = Tone::Live;
                }
                let mut vs = slider(&format!("person.{}.volume", p.id), &format!("{} volume", p.name), pv.vol, 200.0, vec![100.0]);
                disable(&mut vs, block.clone());
                vs.label = "Volume".into();
                let mut m = Node::new(&format!("person.{}.mute", p.id), Role::Toggle, &format!("Mute {}", p.name));
                m.actions = vec![Action::Activate];
                m.value = Value::Bool(pv.vol == 0.0);
                m.text = if pv.vol == 0.0 { "Muted".into() } else { "Heard".into() };
                m.label = "Mute".into();
                disable(&mut m, block);
                rows.push(row(rows.len(), vec![(name, 3), (vs, 5), (m, 3)]));
            }
        }
    }
    // Every page has exactly the slot budget: unused slots are empty, never absent.
    let mut i = rows.len();
    while rule!(paging) && i < ROWS {
        rows.push(empty_row(i));
        i += 1;
    }
    let mut pg = group("voice.page", "Page", rows);
    pg.value = Value::Number(page as f64);
    pg.text = format!("Page {} of {}", page + 1, pages);

    // pager
    let mut prev = Node::new("pager.prev", Role::Button, "Previous page");
    prev.actions = vec![Action::Activate];
    disable(&mut prev, (page == 0).then(|| "This is the first page.".to_string()));
    let mut lab = Node::new("pager.label", Role::Label, "Page");
    lab.text = format!("Page {} of {}", page + 1, pages);
    let mut next = Node::new("pager.next", Role::Button, "Next page");
    next.actions = vec![Action::Activate];
    disable(&mut next, (page + 1 >= pages).then(|| "This is the last page.".to_string()));
    let mut pager = group("voice.pager", "Pages", vec![]);
    pager.children = vec![prev, lab, next];
    pager.children[0].weight = 2;
    pager.children[1].weight = 3;
    pager.children[2].weight = 2;

    let mut slots = vec![status, tabs, pg, pager];
    if !rule!(slots) {
        // The mutant drops what is empty, so the layout moves with the state.
        for s in &mut slots {
            s.children.retain(|c| !(c.role == Role::Notice && c.text.is_empty()));
        }
        if pages == 1 {
            slots.pop();
        }
    }
    let monitor = !rule!(monitor) || (tab == Tab::Own && matches!(ph, Phase::Ready));
    let mut t = UiTree {
        schema: 2,
        phase: ph.name().into(),
        tab: tab.name().into(),
        page: page as u32,
        pages: pages as u32,
        monitor,
        width: 0,
        height: 0,
        root: group("voice", "Voice and audio", slots),
    };
    crate::layout::apply(&mut t);
    t
}

/// For callers that want a sentence for the notice text of a phase.
pub fn describe(ph: &Phase) -> String {
    sentence(&match ph {
        Phase::Unavailable(w) | Phase::Off(w) | Phase::Restarting(w) | Phase::DeviceError(w) => w.clone(),
        Phase::Starting => "opening the audio devices".into(),
        Phase::Ready => "ready".into(),
    })
}
