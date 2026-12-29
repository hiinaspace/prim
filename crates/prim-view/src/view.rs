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

/// A slider with its own range, step and unit (the Fit page's offsets); 0 is marked.
fn range_slider(id: &str, label: &str, v: f64, min: f64, max: f64, step: f64, unit: &str, decimals: usize) -> Node {
    let mut n = Node::new(id, Role::Slider, label);
    n.actions = vec![Action::SetValue];
    n.value = Value::Number(v);
    n.range = Some(Range { min, max, step, unit: unit.into(), notches: vec![0.0] });
    n.text = format!("{:+.*} {}", decimals, v, unit);
    n
}

/// The devices the panel offers: voice's own list when it has published one, else what the host
/// found.
pub fn devices_of(r: &Reports) -> Devices {
    match r.voice.as_ref().and_then(|v| v.audio.as_ref()) {
        Some(a) => Devices {
            inputs: a.inputs.iter().map(|d| Device { id: d.id.clone(), name: d.name.clone() }).collect(),
            outputs: a.outputs.iter().map(|d| Device { id: d.id.clone(), name: d.name.clone() }).collect(),
            input: a.input.selected.clone().filter(|s| !s.is_empty()),
            output: a.output.selected.clone().filter(|s| !s.is_empty()),
        },
        None => r.devices.clone(),
    }
}

/// A name that fits the select's line: the start of it and an ellipsis.
pub fn clip(name: &str) -> String {
    if !rule!(clip) || name.chars().count() <= NAME_MAX {
        return name.to_string();
    }
    let head: String = name.chars().take(NAME_MAX - 1).collect();
    format!("{}\u{2026}", head.trim_end())
}

fn select(id: &str, label: &str, opts: &[Device], sel: &Option<String>, slot: &Slot) -> Node {
    let mut n = Node::new(id, Role::Select, label);
    n.actions = vec![Action::Select];
    // "System default" is a choice of its own (id ""): it follows the system's.
    n.options = std::iter::once(OptionItem { id: String::new(), label: "System default".into() })
        .chain(opts.iter().map(|d| OptionItem { id: d.id.clone(), label: d.name.clone() }))
        .collect();
    n.value = match sel {
        Some(s) => Value::Text(s.clone()),
        None => Value::Text(String::new()),
    };
    n.pending = slot.pending();
    n.target = slot.target().and_then(|w| match w {
        Want::Device(d) => Some(Value::Text(d.clone())),
        _ => None,
    });
    n.text = match sel {
        None => "System default".into(),
        Some(s) => match opts.iter().find(|d| &d.id == s) {
            Some(d) => clip(&d.name),
            // Chosen before and not connected now: voice is using the system default instead.
            None => "Not connected (using the default)".into(),
        },
    };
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

/// Members on each page of the room tab after its first page (which holds the actions).
pub const MEMBERS_PER_PAGE: usize = ROWS;

pub fn pages_of(tab: Tab, r: &Reports) -> usize {
    match tab {
        Tab::Own => 1,
        Tab::Volumes => volume_pages(r.people.len()),
        Tab::Theater => 1,
        // Settings > Advanced. Page 1: the debug text and (with the fit tools) standing height and scale; page 2: the tools and
        // readouts; page 3: the wrist offsets. A client without the fit tools has page 1 only.
        Tab::Fit => if r.fit.is_some() { 3 } else { 1 },
        Tab::Worlds => r.worlds.as_ref().map_or(1, |w| w.entries.len().div_ceil(WORLDS_PER_PAGE).max(1)),
        Tab::Avatars => r.avatars.as_ref().map_or(1, |a| a.entries.len().div_ceil(AVATARS_PER_PAGE).max(1)),
        Tab::Room => {
            // Who is here, from page 2: only when there is someone besides you.
            if r.room.phase == "in_room" && r.room.members.len() > 1 && rule!(room_pages) {
                1 + r.room.members.len().div_ceil(MEMBERS_PER_PAGE)
            } else {
                1
            }
        }
    }
}

fn button(id: &str, label: &str) -> Node {
    let mut n = Node::new(id, Role::Button, label);
    n.actions = vec![Action::Activate];
    n.label = label.into();
    n
}

fn field(id: &str, placeholder: &str, text: String, editable: bool) -> Node {
    let mut n = Node::new(id, Role::Field, placeholder);
    n.value = Value::Text(text);
    if editable {
        n.actions = vec![Action::SetText];
    }
    n
}

fn label_node(id: &str, text: &str, tone: Tone) -> Node {
    let mut n = Node::new(id, Role::Label, "");
    n.text = text.into();
    n.tone = tone;
    n
}

fn typed(ui: &UiState, id: &str, default: &str) -> String {
    ui.fields.get(id).cloned().unwrap_or_else(|| default.to_string())
}

/// The room page: what you can do about the room right now (first page), then who is here.
fn room_rows(r: &Reports, ui: &UiState, page: usize) -> Vec<Node> {
    let room = &r.room;
    let mut rows: Vec<Node> = vec![];
    let name_row = |i: usize| {
        let f = field("room.name", "Your name", typed(ui, "room.name", &room.name), true);
        row(i, vec![(f, 5), (button("room.setname", "Set name"), 2)])
    };
    // The way in: paste what a friend sent, press Join. The first row whenever you are not with anyone.
    let join_row = |i: usize| {
        let token = typed(ui, "room.token", "");
        let mut join = button("room.join", "Join a friend");
        join.tone = Tone::Live;
        disable(&mut join, token.trim().is_empty().then(|| "Paste the invite your friend sent first.".to_string()));
        if !join.enabled {
            join.tone = Tone::Normal;
        }
        row(i, vec![(field("room.token", "Paste your friend's invite", token, true), 5), (button("room.paste", "Paste"), 2), (join, 3)])
    };
    match room.phase.as_str() {
        "choose" | "removed" if page == 0 => {
            rows.push(join_row(0));
            rows.push(row(1, vec![(button("room.host", "Start a room"), 1)]));
            rows.push(empty_row(2));
            rows.push(name_row(3));
        }
        "pending" if page == 0 => {
            rows.push(row(0, vec![(button("room.cancel", "Cancel"), 1)]));
        }
        "in_room" if page == 0 => {
            let mut inv = button("room.invite", "Invite a friend");
            disable(&mut inv, (room.lifecycle != "open").then(|| "The room is not open for invites right now.".to_string()));
            let mut copy = button("room.copy", "Copy");
            disable(&mut copy, room.invite.is_empty().then(|| "Make an invite first.".to_string()));
            let alone = room.implicit && room.members.len() <= 1;
            // Alone in the room you start in: nothing to leave, a friend to join. Joining leaves this room; if it does not
            // work out you are back in one of your own.
            let mut i = 0;
            if alone {
                rows.push(join_row(i));
                i += 1;
            }
            rows.push(row(i, vec![(inv, 1)]));
            rows.push(row(i + 1, vec![(field("room.invitetext", "Your invite appears here", room.invite.clone(), false), 5), (copy, 2)]));
            i += 2;
            if !alone {
                rows.push(row(i, vec![(button("room.leave", "Leave room"), 1)]));
                i += 1;
            }
            rows.push(empty_row(i));
            rows.push(name_row(i + 1));
        }
        "in_room" => {
            let from = (page - 1) * MEMBERS_PER_PAGE;
            for (i, m) in room.members.iter().skip(from).take(MEMBERS_PER_PAGE).enumerate() {
                let who = if m.name.is_empty() { "unnamed".to_string() } else { m.name.clone() };
                // A dropped connection is marked apart from a clean leave (S, 2026-12-23: "did they
                // disconnect? let's pause until they come back"). The wording is a placeholder for S.
                let (state, tone) = match m.presence() {
                    "online" => ("online", Tone::Live),
                    "dropped" => ("connection lost", Tone::Warn),
                    _ => ("offline", Tone::Normal),
                };
                let text = format!("{who}{}   {state}", if m.me { " (you)" } else { "" });
                rows.push(row(i, vec![(label_node(&format!("member.{}", m.id), &text, tone), 1)]));
            }
        }
        _ => {
            // connecting (or a session that never answered): nothing to do yet
        }
    }
    rows
}

fn theater_rows(r: &Reports, ui: &UiState) -> Vec<Node> {
    let w = r.watch.clone().unwrap_or_default();
    let mut rows = vec![];
    rows.push(row(0, vec![(field("theater.source", "Video link or file", typed(ui, "theater.source", ""), true), 5), (button("theater.load", "Play for everyone"), 3)]));
    rows.push(row(
        1,
        vec![
            (button("theater.back30", "-30s"), 1),
            (button("theater.back10", "-10s"), 1),
            (button("theater.play", "Play / Pause"), 2),
            (button("theater.fwd10", "+10s"), 1),
            (button("theater.fwd30", "+30s"), 1),
        ],
    ));
    let mut sp = Node::new("theater.spatial", Role::Toggle, "Sound from the room's speakers");
    sp.actions = vec![Action::Activate];
    sp.label = "Room speakers".into();
    sp.value = Value::Bool(w.spatial);
    sp.text = if w.spatial { "On".into() } else { "Off".into() };
    rows.push(row(2, vec![(sp, 1)]));
    rows.push(row(3, vec![(label_node("theater.status", &w.status, Tone::Info), 1)]));
    rows
}

/// The eye height waiting for Apply, when there is one for the height committed now (see `FitPending`).
pub fn fit_pending_cm(ui: &UiState, f: &FitInfo) -> Option<f64> {
    let committed = if f.height_cm > 0.0 { f.height_cm } else { FIT_HEIGHT_DEFAULT };
    ui.fit_pending.filter(|p| p.base_cm == f.height_cm && (p.cm != committed || !f.height_set)).map(|p| p.cm)
}

/// The world scale an eye height of `cm` would give: the avatar's eye height over it (the avatar's own height is read
/// back from the scale and height in force when the report does not carry it).
fn fit_scale_for(f: &FitInfo, cm: f64) -> f64 {
    let committed = if f.height_cm > 0.0 { f.height_cm } else { FIT_HEIGHT_DEFAULT };
    let k = if f.world_scale > 0.0 { f.world_scale } else { 1.0 };
    let avatar = f.eye_avatar_m.filter(|a| *a > 0.0).unwrap_or(k * committed / 100.0);
    (avatar / (cm / 100.0)).clamp(FIT_K_MIN, FIT_K_MAX)
}

/// The Fit page's first page: the standing eye height (set it, or measure it), the world scale that follows from it, and the arm fit.
/// The slider only proposes a height; Apply commits it, so the world is rescaled once and never under a drag.
fn fit_height_rows(f: &FitInfo, ui: &UiState) -> Vec<Node> {
    let mut rows = vec![];
    let committed = if f.height_cm > 0.0 { f.height_cm } else { FIT_HEIGHT_DEFAULT };
    let pending = fit_pending_cm(ui, f);
    let cm = pending.unwrap_or(committed);
    let mut h = range_slider("fit.height", "Eye height", cm, FIT_HEIGHT_MIN, FIT_HEIGHT_MAX, 1.0, "cm", 0);
    h.text = if pending.is_some() { format!("{:.0} cm, not applied", cm) } else { format!("{:.0} cm", cm) }; // a height has no sign
    if pending.is_some() {
        h.tone = Tone::Info;
    }
    if let Some(g) = h.range.as_mut() {
        g.notches = vec![FIT_HEIGHT_DEFAULT];
    }
    rows.push(row(0, vec![(h, 1)]));
    let mut apply = button("fit.apply", "Apply");
    let mut revert = button("fit.revert", "Revert");
    if pending.is_none() {
        disable(&mut apply, Some("Move the eye height first.".to_string()));
        disable(&mut revert, Some("Nothing to revert.".to_string()));
    } else {
        apply.tone = Tone::Live;
    }
    rows.push(row(1, vec![(apply, 1), (revert, 1)]));
    let mut measure = button("fit.measure", if f.measuring { "Measuring..." } else { "Measure now" });
    if f.measuring {
        disable(&mut measure, Some("Hold still: it is measuring.".to_string()));
    } else if !f.can_measure {
        disable(&mut measure, Some("Needs a headset on and tracking.".to_string()));
    }
    let mut arm = on_off("fit.armfit", "Arm fit", f.arm_fit, Tone::Live);
    arm.tone = if f.arm_fit { Tone::Live } else { Tone::Normal };
    rows.push(row(2, vec![(measure, 1), (arm, 1)]));
    let k = if f.world_scale > 0.0 { f.world_scale } else { 1.0 };
    let (scale, tone) = if let Some(p) = pending {
        (format!("{:.0} cm would give world scale {:.2} (now {:.2}). Press Apply to rescale the room once, or Revert.", p, fit_scale_for(f, p), k), Tone::Info)
    } else if !f.height_set {
        if f.can_measure {
            (format!("Height not set: using {:.0} cm. Stand up and press Measure now, or set it above.", FIT_HEIGHT_DEFAULT), Tone::Warn)
        } else {
            (format!("Height not set: using {:.0} cm. Set it above.", FIT_HEIGHT_DEFAULT), Tone::Warn)
        }
    } else if k < 0.98 {
        (format!("World scale {:.2}: a shorter avatar than you, so the room looks bigger.", k), Tone::Normal)
    } else if k > 1.02 {
        (format!("World scale {:.2}: a taller avatar than you, so the room looks smaller.", k), Tone::Normal)
    } else {
        (format!("World scale {:.2}: the avatar and you are the same size.", k), Tone::Normal)
    };
    rows.push(row(3, vec![(label_node("fit.scale", &scale, tone), 1)]));
    let idle = if f.can_measure { "Measure while standing straight and looking ahead (100 to 220 cm)." } else { "Measure now needs a headset on and tracking. Set the height above." };
    let note = if f.measure_note.is_empty() { idle.to_string() } else { f.measure_note.clone() };
    rows.push(row(4, vec![(label_node("fit.measure.note", &note, if f.measuring { Tone::Info } else { Tone::Normal }), 1)]));
    let armtxt = if f.arm_fit { format!("Arms x{:.2} (0.90 to 1.10): the hands reach the controllers.", if f.arm_scale > 0.0 { f.arm_scale } else { 1.0 }) } else { "Arm fit off: the avatar's arms keep their own length.".to_string() };
    rows.push(row(5, vec![(label_node("fit.arms", &armtxt, Tone::Normal), 1)]));
    rows
}

/// The wrist-source choices, in the order they are offered: id suffix and label.
pub const FIT_SOURCES: [(&str, &str); 4] = [("default", "Old (aim)"), ("grip", "Grip"), ("aim", "Aim"), ("palm", "Palm")];

fn on_off(id: &str, label: &str, on: bool, tone_on: Tone) -> Node {
    let mut n = Node::new(id, Role::Toggle, label);
    n.actions = vec![Action::Activate];
    n.label = label.into();
    n.value = Value::Bool(on);
    n.text = if on { "on".into() } else { "off".into() }; // shown as "label: text"
    if on {
        n.tone = tone_on;
    }
    n
}

fn hand_line(h: &FitHand, name: &str) -> (String, Tone) {
    if !h.tracked {
        return (format!("{name}: no controller pose"), Tone::Warn);
    }
    let tone = if h.pos_cm > 5.0 || h.rot_deg > 25.0 { Tone::Warn } else { Tone::Normal };
    (format!("{name}: {:.1} cm off, {:.0} deg", h.pos_cm, h.rot_deg), tone)
}

/// The Fit page: the mirror and the triads, which pose drives the wrists, how far each avatar hand
/// is from it, the eye height, and the hand-data probe.
fn fit_rows(r: &Reports, ui: &UiState, page: usize) -> Vec<Node> {
    let f = r.fit.clone().unwrap_or_default();
    let mut rows = vec![];
    if page == 0 {
        return fit_height_rows(&f, ui);
    }
    let page = page - 1; // the tools and the offsets keep their own numbering below
    if page == 0 {
        rows.push(row(0, vec![(on_off("fit.mirror", "Mirror", f.mirror, Tone::Live), 1), (on_off("fit.overlay", "Pose triads", f.overlay, Tone::Live), 1)]));
        let mut srcs = vec![];
        // A source is saved under the selected hand's controller profile: with no controller bound there is nothing to save it under.
        let src_why = (!f.bound).then(|| "Pick up the controller to adjust.".to_string());
        for (id, label) in FIT_SOURCES {
            let mut b = button(&format!("fit.source.{id}"), label);
            disable(&mut b, src_why.clone());
            b.role = Role::Tab; // a pressed-looking button: the source in use
            let cur = f.source == id || (f.source.is_empty() && id == "default");
            b.value = Value::Bool(cur);
            if cur {
                b.tone = Tone::Live;
            }
            srcs.push((b, 1));
        }
        rows.push(row(1, srcs));
        let (l, lt) = hand_line(&f.left, "Left hand");
        let (rt_text, rt) = hand_line(&f.right, "Right hand");
        rows.push(row(2, vec![(label_node("fit.left", &l, lt), 1), (label_node("fit.right", &rt_text, rt), 1)]));
        let eye = match (f.eye_tracked_m, f.eye_avatar_m) {
            (Some(t), Some(a)) => (format!("Eye height now: you {:.2} m, avatar {:.2} m (world scale {:.2})", t, a, if f.world_scale > 0.0 { f.world_scale } else { 1.0 }), Tone::Normal),
            _ => ("Eye height: no head yet".to_string(), Tone::Normal),
        };
        rows.push(row(3, vec![(label_node("fit.eye", &eye.0, eye.1), 1)]));
        let probe_text = if f.probe_now {
            format!("Probe L: {}   R: {}", if f.left.probe.is_empty() { "-" } else { &f.left.probe }, if f.right.probe.is_empty() { "-" } else { &f.right.probe })
        } else if f.probe_next {
            "Hand-data probe starts at the next launch".to_string()
        } else {
            "Hand-data probe off".to_string()
        };
        rows.push(row(4, vec![(on_off("fit.probe", "Hand probe (next start)", f.probe_next, Tone::Info), 1), (label_node("fit.probe.state", &probe_text, if f.probe_now { Tone::Info } else { Tone::Normal }), 1)]));
        // The hand-data view: the runtime's joints (with the probe on at start) over the avatar's hand, labelled per hand.
        let hv_text = if f.hand_view_text.is_empty() { "Hand data view off (F4, or both sticks held)".to_string() } else { f.hand_view_text.clone() };
        rows.push(row(5, vec![(on_off("fit.handview", "Hand data view", f.hand_view, Tone::Live), 1), (label_node("fit.handview.state", &hv_text, Tone::Normal), 1)]));
        return rows;
    }
    // Page 2, wrist offsets: which hand, linked or not, the roll and the three nudges (one full-width row each, so no
    // control touches another), and back to the defaults. Off until the hand's controller is bound: an edit has no
    // profile to be saved under before that.
    let left = f.edit_side != "right";
    let mut hl = button("fit.edit.left", "Left hand");
    hl.role = Role::Tab;
    hl.value = Value::Bool(left);
    let mut hr = button("fit.edit.right", "Right hand");
    hr.role = Role::Tab;
    hr.value = Value::Bool(!left);
    if left { hl.tone = Tone::Live } else { hr.tone = Tone::Live }
    let why = (!f.bound).then(|| "Pick up the controller to adjust.".to_string());
    let mut link = on_off("fit.link", "Mirror to other hand", f.link, Tone::Live);
    disable(&mut link, why.clone());
    rows.push(row(0, vec![(hl, 1), (hr, 1), (link, 2)]));
    let mut roll = range_slider("fit.roll", "Wrist roll", f.roll_deg, -FIT_ROLL_MAX, FIT_ROLL_MAX, 1.0, "deg", 0);
    disable(&mut roll, why.clone());
    rows.push(row(1, vec![(roll, 1)]));
    for (i, (axis, label, v)) in [("along", "Forward", f.along_cm), ("across", "Thumb side", f.across_cm), ("out", "Palm side", f.out_cm)].into_iter().enumerate() {
        let mut n = range_slider(&format!("fit.nudge.{axis}"), label, v, -FIT_NUDGE_MAX, FIT_NUDGE_MAX, 0.5, "cm", 1);
        disable(&mut n, why.clone());
        rows.push(row(2 + i, vec![(n, 1)]));
    }
    let mut reset = button("fit.reset", "Reset to default");
    disable(&mut reset, why.clone());
    rows.push(row(5, vec![(reset, 1)]));
    let prof = if !f.bound { "Pick up the controller to adjust".to_string() } else if f.profile.is_empty() { "Controller: unknown".to_string() } else { format!("Controller: {}", f.profile) };
    rows.push(row(6, vec![(label_node("fit.profile", &prof, if f.bound { Tone::Normal } else { Tone::Warn }), 1)]));
    rows
}

/// World entries on a page: the last row is the folder row (its path and the Open folder button), on every page.
pub const WORLDS_PER_PAGE: usize = ROWS - 1;

/// The folder row both list pages end with: the Open folder button and, beside it, the folder's path as text (which is
/// what a headset wearer reads: the file manager is on the desktop).
fn folder_row(slot: usize, button_id: &str, label_id: &str, folder: &str) -> Node {
    let mut open = button(button_id, "Open folder");
    if folder.is_empty() {
        open.enabled = false;
        open.disabled_reason = Some("This computer has no place for it.".into());
    }
    row(slot, vec![(open, 3), (label_node(label_id, folder, Tone::Normal), 5)])
}

/// The worlds page: one row per world on this page, its name to press and, beside it, where it stands
/// ("Here now", "Loading...") or what distinguishes it. What a load is doing is in the action notice.
fn worlds_rows(r: &Reports, page: usize) -> Vec<Node> {
    let w = r.worlds.clone().unwrap_or_default();
    let mut rows = vec![];
    for (i, e) in w.entries.iter().skip(page * WORLDS_PER_PAGE).take(WORLDS_PER_PAGE).enumerate() {
        let here = e.id == w.current;
        let loading = e.id == w.loading;
        let mut b = button(&format!("world.pick.{}", e.id), &e.name);
        if here {
            b.value = Value::Bool(true);
            b.tone = Tone::Live;
            b.enabled = false;
            b.disabled_reason = Some("You are already in this world.".into());
        }
        if loading {
            b.tone = Tone::Info;
        }
        let (text, tone) = if loading {
            ("Loading...".to_string(), Tone::Info)
        } else if here {
            ("Here now".to_string(), Tone::Live)
        } else {
            (e.detail.clone(), Tone::Normal)
        };
        rows.push(row(i, vec![(b, 4), (label_node(&format!("world.state.{}", e.id), &text, tone), 3)]));
    }
    while rows.len() < WORLDS_PER_PAGE {
        rows.push(empty_row(rows.len()));
    }
    rows.push(folder_row(WORLDS_PER_PAGE, "worlds.open_folder", "worlds.folder", &w.folder));
    rows
}

/// Avatar entries on a page: the last three rows are the hint line, the folder row and the Wear row, on every page.
pub const AVATARS_PER_PAGE: usize = ROWS - 3;

/// The avatars page: one row per avatar (its name to select, and beside it where it stands), then a line
/// of hint and the Wear row for the selected one. Selecting only shows it on the pedestal; Wear is the press that changes the body.
fn avatars_rows(r: &Reports, page: usize) -> Vec<Node> {
    let a = r.avatars.clone().unwrap_or_default();
    let mut rows = vec![];
    for (i, e) in a.entries.iter().skip(page * AVATARS_PER_PAGE).take(AVATARS_PER_PAGE).enumerate() {
        let worn = e.id == a.worn;
        let selected = e.id == a.selected;
        let mut b = button(&format!("avatar.pick.{}", e.id), &e.name);
        if selected {
            b.value = Value::Bool(true);
            b.tone = Tone::Info;
        }
        if worn {
            b.tone = Tone::Live;
        }
        let (text, tone) = if worn {
            ("Wearing".to_string(), Tone::Live)
        } else if e.state == "loading" {
            ("Loading...".to_string(), Tone::Info)
        } else if e.state == "failed" {
            ("Could not load".to_string(), Tone::Error)
        } else if selected && e.state == "ready" {
            ("On the pedestal".to_string(), Tone::Info)
        } else {
            (e.detail.clone(), Tone::Normal)
        };
        rows.push(row(i, vec![(b, 4), (label_node(&format!("avatar.state.{}", e.id), &text, tone), 3)]));
    }
    while rows.len() < AVATARS_PER_PAGE {
        rows.push(empty_row(rows.len()));
    }
    rows.push(row(AVATARS_PER_PAGE, vec![(label_node("avatar.hint", &a.hint, Tone::Normal), 1)]));
    rows.push(folder_row(AVATARS_PER_PAGE + 1, "avatars.open_folder", "avatars.folder", &a.folder));
    let sel = a.entries.iter().find(|e| e.id == a.selected);
    let mut wear = button("avatar.wear", "Wear");
    let why = match sel {
        None => Some("Select an avatar first."),
        Some(e) if e.id == a.worn => Some("You are already wearing this avatar."),
        Some(e) if e.state == "loading" => Some("Its preview is still loading."),
        Some(e) if e.state == "failed" => Some("That avatar could not be loaded."),
        Some(e) if e.state != "ready" => Some("Its preview is not ready yet."),
        _ => None,
    };
    if let Some(w) = why {
        wear.enabled = false;
        wear.disabled_reason = Some(w.into());
    } else {
        wear.tone = Tone::Live;
    }
    let who = sel.map(|e| e.name.clone()).unwrap_or_default();
    rows.push(row(AVATARS_PER_PAGE + 2, vec![(wear, 4), (label_node("avatar.wear.state", &who, Tone::Normal), 3)]));
    rows
}

/// The worlds page is offered when there is a choice to make (or a folder to put worlds in).
fn has_worlds(r: &Reports) -> bool {
    r.worlds.as_ref().is_some_and(|w| w.entries.len() > 1 || !w.folder.is_empty())
}

/// The microphone button: in the Main Menu's tab bar and on the Quick Menu, one press on every page.
fn mic_node(r: &Reports, ui: &UiState, ph: &Phase) -> Node {
    let unavailable = matches!(ph, Phase::Unavailable(_));
    let v = r.voice.clone().unwrap_or_default();
    let mic_slot = ui.slot(Control::Mic);
    let mic_value = if unavailable { Value::Unknown } else { Value::Bool(v.mic) };
    let mut mic = toggle("voice.mic", "Mic", mic_value, ("Live", "Muted"), &mic_slot, true);
    if matches!(mic.value, Value::Bool(true)) {
        mic.tone = Tone::Live;
    }
    // A live microphone can always be closed, and one whose state is not known may be
    // live: muting stays offered then. Opening it needs the devices.
    let mic_block = if rule!(mute_unavailable) && unavailable {
        None
    } else if v.mic && !unavailable && *ph != Phase::Ready && !matches!(ph, Phase::Off(_) | Phase::Restarting(_)) {
        None
    } else {
        blocked(ph, true, "The microphone")
    };
    disable(&mut mic, mic_block);
    mic
}

fn tile(id: &str, label: &str) -> Node {
    button(id, label)
}

/// The Quick Menu: big one-press tiles. Alone (or in no room) the top row is the two ways to get together with a
/// friend, as two wide tiles; with people here it is the microphone and the room's actions. The bottom row opens
/// the Main Menu on a page.
fn quick_view(r: &Reports, ui: &UiState, ph: &Phase) -> (Node, Node) {
    let room = &r.room;
    let in_room = room.phase == "in_room";
    // Alone: the room you start in, or one you made an invite for and nobody has come yet. The layout depends only
    // on whether anyone else is here, so pressing Invite never moves the tile under your finger.
    let alone = !in_room || room.members.len() <= 1;
    // The daemon joins only from the room you start in (a room you invited from or joined is kept: a Join there is
    // refused), so in any other room the first tile is Leave.
    let can_join = !in_room || room.implicit;
    let mut join = tile("quick.join", "Join a friend");
    join.tone = Tone::Live;
    let mut second = if in_room {
        let mut inv = tile("quick.invite", "Invite a friend");
        disable(&mut inv, (room.lifecycle != "open").then(|| "The room is not open for invites right now.".to_string()));
        inv
    } else if room.phase == "pending" {
        tile("quick.cancel", "Cancel")
    } else {
        tile("quick.host", "Start a room")
    };
    if room.phase == "pending" {
        disable(&mut join, Some("Already joining: wait, or press Cancel.".into()));
    } else if !matches!(room.phase.as_str(), "in_room" | "choose" | "removed") {
        disable(&mut join, Some("Prim is still starting.".into()));
        disable(&mut second, Some("Prim is still starting.".into()));
    }
    if !join.enabled {
        join.tone = Tone::Normal;
    }
    let mut pages = vec![];
    if r.avatars.is_some() {
        pages.push(tile("quick.avatars", "Avatar"));
    }
    if has_worlds(r) {
        pages.push(tile("quick.worlds", "Worlds"));
    }
    if r.watch.is_some() {
        pages.push(tile("quick.film", "Video"));
    }
    pages.push(tile("quick.settings", "Settings"));
    let mic = mic_node(r, ui, ph);
    let mut leave = tile("quick.leave", "Leave");
    leave.tone = Tone::Warn;
    let (top, bottom) = if alone {
        let mut bottom = vec![(mic, 1)];
        bottom.extend(pages.into_iter().map(|p| (p, 1)));
        (vec![(if can_join { join } else { leave }, 1), (second, 1)], bottom)
    } else {
        (vec![(mic, 1), (second, 1), (leave, 1)], pages.into_iter().map(|p| (p, 1)).collect())
    };
    let tiles = group("quick.tiles", "Tiles", vec![row(0, top), row(1, bottom)]);
    // One line: what the last press did, or what went wrong.
    let (text, tone) = if !room.error.is_empty() {
        (room.error.clone(), Tone::Error)
    } else {
        match &ui.notice {
            Some(t) if r.now_ms < t.until_ms => (t.text.clone(), Tone::Info),
            _ if room.phase == "pending" && room.joining => ("Joining your friend's room...".into(), Tone::Info),
            _ if room.phase == "pending" => ("Starting the room...".into(), Tone::Info),
            _ => match ph {
                Phase::DeviceError(e) => (format!("Audio device problem: {}.", e.trim_end_matches('.')), Tone::Error),
                Phase::Unavailable(_) => ("Voice is not answering. You can still mute.".into(), Tone::Warn),
                _ => (String::new(), Tone::Normal),
            },
        }
    };
    let status = group("quick.status", "Status", vec![notice("notice.action", &text, tone, 1)]);
    (tiles, status)
}

pub fn view(r: &Reports, ui: &UiState) -> UiTree {
    let ph = phase(r);
    if ui.quick {
        let (tiles, status) = quick_view(r, ui, &ph);
        let mut t = UiTree {
            schema: 3,
            phase: ph.name().into(),
            tab: "quick".into(),
            page: 0,
            pages: 1,
            monitor: !rule!(monitor),
            mode: "quick".into(),
            width: 0,
            height: 0,
            ref_width: 0,
            ref_height: 0,
            background: if rule!(opaque) { 1.0 } else { 0.85 },
            hud: crate::hud::view(r, ui),
            root: group("voice", "Quick Menu", vec![tiles, status]),
        };
        crate::layout::apply(&mut t);
        return t;
    }
    let unavailable = matches!(ph, Phase::Unavailable(_));
    let v = r.voice.clone().unwrap_or_default();
    let tab = match ui.tab {
        Tab::Theater if r.watch.is_none() => Tab::Room,
        Tab::Worlds if r.worlds.is_none() => Tab::Room,
        Tab::Avatars if r.avatars.is_none() => Tab::Room,
        t => t,
    };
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
        // What voice itself says about the devices (a switch that failed, one that went away).
        _ => v.audio.as_ref().map(|a| a.notice.clone()).unwrap_or_default(),
    };
    // On the room page the two notices speak of the room (where it stands; what went wrong).
    let (text, tone, action_note, action_tone) = if tab == Tab::Room {
        let room = &r.room;
        let (t, tn) = match room.phase.as_str() {
            "choose" => (String::new(), Tone::Normal),
            "pending" if room.joining => ("Joining your friend's room... Cancel stops waiting.".to_string(), Tone::Info),
            "pending" => ("Starting the room...".to_string(), Tone::Info),
            "in_room" => (String::new(), Tone::Normal),
            "removed" => ("You are not in a room.".to_string(), Tone::Warn),
            _ => ("Looking for a running room...".to_string(), Tone::Info),
        };
        if !room.error.is_empty() {
            (t, tn, room.error.clone(), Tone::Error)
        } else {
            (t, tn, action_note.clone(), if action_note.is_empty() { Tone::Normal } else { Tone::Info })
        }
    } else if tab == Tab::Fit {
        // The one line this page has to say: what the triads mean, or why a switch did not take.
        let st = r.fit.as_ref().map(|f| f.status.clone()).unwrap_or_default();
        let tn = if st.starts_with("Could not") { Tone::Error } else if st.is_empty() { Tone::Normal } else { Tone::Info };
        (String::new(), Tone::Normal, st, tn)
    } else if tab == Tab::Worlds {
        // What a load is doing (or why the last one failed) is the one thing this page has to say.
        let st = r.worlds.as_ref().map(|w| w.status.clone()).unwrap_or_default();
        let tn = if st.starts_with("Could not") { Tone::Error } else if st.is_empty() { Tone::Normal } else { Tone::Info };
        (String::new(), Tone::Normal, st, tn)
    } else if tab == Tab::Avatars {
        // What a preview load is doing, or why a load or a swap failed, is the one thing this page has to say.
        let st = r.avatars.as_ref().map(|a| a.status.clone()).unwrap_or_default();
        let tn = if st.starts_with("Could not") { Tone::Error } else if st.is_empty() { Tone::Normal } else { Tone::Info };
        (String::new(), Tone::Normal, st, tn)
    } else if tab == Tab::Own || tab == Tab::Volumes {
        (text, tone, action_note.clone(), if action_note.is_empty() { Tone::Normal } else { Tone::Info })
    } else {
        (String::new(), Tone::Normal, action_note.clone(), if action_note.is_empty() { Tone::Normal } else { Tone::Info })
    };
    // The Fit page has one line to say, so it has one notice slot (not an empty one above it).
    let status = group(
        "voice.status",
        "Status",
        if tab == Tab::Fit {
            vec![notice("notice.action", &action_note, action_tone, 1)]
        } else {
            vec![notice("notice.voice", &text, tone, 2), notice("notice.action", &action_note, action_tone, 2)]
        },
    );

    // The tab bar down the left. Settings stands for its three sections (Voice, Volumes, Advanced), which are the
    // tabs of the header strip while it is lit.
    let settings = matches!(tab, Tab::Own | Tab::Volumes | Tab::Fit);
    let tab_node = |id: &str, label: &str, on: bool| {
        let mut n = Node::new(id, Role::Tab, label);
        n.actions = vec![Action::Activate];
        n.value = Value::Bool(on);
        n.tone = if on { Tone::Info } else { Tone::Normal };
        n
    };
    let mut tab_nodes = vec![tab_node("tab.room", "Room", tab == Tab::Room)];
    if r.avatars.is_some() {
        tab_nodes.push(tab_node("tab.avatars", "Avatar", tab == Tab::Avatars));
    }
    if has_worlds(r) {
        tab_nodes.push(tab_node("tab.worlds", "Worlds", tab == Tab::Worlds));
    }
    if r.watch.is_some() {
        tab_nodes.push(tab_node("tab.theater", "Video", tab == Tab::Theater));
    }
    tab_nodes.push(tab_node("tab.settings", "Settings", settings));
    let tabs = group("voice.tabs", "Tabs", tab_nodes);
    let micbar = group("voice.micbar", "Microphone", vec![mic_node(r, ui, &ph)]);
    // The header strip: the Settings sections, or the page's title.
    let head = if settings {
        group(
            "voice.head",
            "Sections",
            vec![tab_node("tab.own", "Voice", tab == Tab::Own), tab_node("tab.volumes", "Volumes", tab == Tab::Volumes), tab_node("tab.fit", "Advanced", tab == Tab::Fit)],
        )
    } else {
        let title = match tab {
            Tab::Room => "Room",
            Tab::Avatars => "Avatar",
            Tab::Worlds => "Worlds",
            Tab::Theater => "Video player",
            _ => "",
        };
        let mut l = label_node("page.title", title, Tone::Normal);
        l.role = Role::Label;
        group("voice.head", "Title", vec![l])
    };

    // the dev block shared by the volume and device controls
    let dev_block = match &ph {
        Phase::Ready | Phase::Starting | Phase::DeviceError(_) => None,
        other => blocked(other, false, "Devices"),
    };

    // rows
    let mut rows: Vec<Node> = vec![];
    match tab {
        Tab::Room => rows = room_rows(r, ui, page),
        Tab::Theater => rows = theater_rows(r, ui),
        Tab::Fit => {
            rows = if r.fit.is_some() { fit_rows(r, ui, page) } else { vec![] };
            if page == 0 {
                // The developer's text in the room, on the first page of Advanced, in the last row.
                while rows.len() < ROWS - 1 {
                    rows.push(empty_row(rows.len()));
                }
                rows.push(row(ROWS - 1, vec![(on_off("settings.debug", "Debug text", ui.settings.debug_text, Tone::Info), 1)]));
            }
        }
        Tab::Worlds => rows = worlds_rows(r, page),
        Tab::Avatars => rows = avatars_rows(r, page),
        Tab::Own => {
            // the microphone itself is in the tab bar, on every page
            let deaf_slot = ui.slot(Control::Deaf);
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
            let devs = devices_of(r);
            let mut input = select("voice.input", "Microphone device", &devs.inputs, &devs.input, &in_slot);
            let mut output = select("voice.output", "Speakers", &devs.outputs, &devs.output, &out_slot);
            let unw = unwired(r, "devices");
            disable(&mut input, unw.clone().or(dev_block.clone()).or_else(|| devs.inputs.is_empty().then(|| "No microphones found.".to_string())));
            disable(&mut output, unw.or(dev_block.clone()).or_else(|| devs.outputs.is_empty().then(|| "No speakers found.".to_string())));

            rows.push(row(0, vec![(deaf, 1)]));
            rows.push(row(1, vec![(meter, 1)]));
            rows.push(row(2, vec![(test, 2), (test_note, 3)]));
            rows.push(row(3, vec![(input, 1)]));
            rows.push(row(4, vec![(output, 1)]));
            while rows.len() < ROWS - 1 {
                rows.push(empty_row(rows.len()));
            }
            rows.push(row(ROWS - 1, vec![(button("room.quit", "Quit Prim"), 1)]));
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
                let mut voice_vol = slider("volume.voice", "Voices volume", ui.settings.voice, 200.0, vec![100.0]);
                disable(&mut voice_vol, unwired(r, "voice_volume").or(dev_block.clone()));
                rows.push(row(0, vec![(media, 1)]));
                rows.push(row(1, vec![(voice_vol, 1)]));
                // The hint that says "you are muted" when speech is heard: on unless turned off here.
                let mut hint = Node::new("volume.hint", Role::Toggle, "Mute hint");
                hint.actions = vec![Action::Activate];
                hint.value = Value::Bool(ui.settings.mute_hint);
                hint.text = if ui.settings.mute_hint { "on".into() } else { "off".into() }; // shown as "label: text"
                hint.label = "Mute hint".into();
                rows.push(row(2, vec![(hint, 1)]));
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

    let mut slots = vec![tabs, micbar, head, pg, status, pager];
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
        schema: 3,
        phase: ph.name().into(),
        tab: tab.name().into(),
        page: page as u32,
        pages: pages as u32,
        monitor,
        mode: "main".into(),
        width: 0,
        height: 0,
        ref_width: 0,
        ref_height: 0,
        background: if rule!(opaque) { 1.0 } else { 0.85 },
        hud: crate::hud::view(r, ui),
        root: group("voice", "Menu", slots),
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
