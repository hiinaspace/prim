//! `update(ui, reports, event) -> (ui, intents)`: what a click does, and the request rules.
//!
//! Rules (each has a test that is red without it, see `rules.rs`):
//! - one request per control in flight; a click while one is out only records the wish;
//! - the latest wish wins: it goes out when the answer to the one in flight arrives;
//! - an answer for any request but the one in flight is dropped (stale);
//! - an unconfirmed unmute (and un-deafen) is withdrawn after 1.5 s, and the panel says so;
//! - a press on a microphone whose state is unknown (voice is not answering) only ever mutes;
//! - tabs and pager buttons are local: they change which page shows and send nothing;
//! - a disabled control, when pressed, explains itself in the notice slot instead of doing nothing.
//!
//! The shown value never moves on a click: only the owner's report moves it.

use crate::model::*;
use crate::rule;
use crate::rules::*;
use crate::tree::Value;
use crate::view::view;

pub fn update(mut ui: UiState, r: &Reports, ev: Event) -> (UiState, Vec<Intent>) {
    let mut out = vec![];
    match ev {
        Event::Activate { id } => activate(&mut ui, r, &id, &mut out),
        Event::SetValue { id, value } => set_value(&mut ui, r, &id, value, &mut out),
        Event::Select { id, option } => select(&mut ui, r, &id, option, &mut out),
        Event::Reply { control, seq, outcome, reason } => reply(&mut ui, r, control, seq, outcome, reason, &mut out),
        Event::Tick { now_ms } => tick(&mut ui, r, now_ms, &mut out),
        Event::Note { text } => explain(&mut ui, r, text),
        Event::SetText { id, text } => set_text(&mut ui, r, &id, text),
    }
    (ui, out)
}

fn explain(ui: &mut UiState, r: &Reports, text: String) {
    ui.notice = Some(Transient { text, until_ms: r.now_ms + NOTICE_MS });
}

fn set_text(ui: &mut UiState, r: &Reports, id: &str, text: String) {
    let t = view(r, ui);
    if t.find(id).is_some_and(|n| n.role == crate::tree::Role::Field && n.actions.contains(&crate::tree::Action::SetText)) {
        ui.fields.insert(id.to_string(), text);
    }
}

fn shown_bool(r: &Reports, c: Control) -> bool {
    let v = r.voice.clone().unwrap_or_default();
    match c {
        Control::Mic => v.mic,
        Control::Deaf => v.deaf,
        _ => false,
    }
}

fn intent_for(c: Control, seq: u64, w: &Want) -> Intent {
    match (c, w) {
        (Control::Mic, Want::Bool(on)) => Intent::SetMic { seq, on: *on },
        (Control::Deaf, Want::Bool(on)) => Intent::SetDeaf { seq, on: *on },
        (Control::Input, Want::Device(id)) => Intent::SetInput { seq, id: id.clone() },
        (Control::Output, Want::Device(id)) => Intent::SetOutput { seq, id: id.clone() },
        _ => unreachable!("control and wish kinds always agree"),
    }
}

/// The one place a request starts, and the place the one-in-flight and latest-wins rules live.
fn request(ui: &mut UiState, r: &Reports, c: Control, want: Want, out: &mut Vec<Intent>) {
    let busy = ui.slot(c).in_flight.is_some();
    if busy && rule!(inflight) {
        if rule!(latest) {
            ui.slots.entry(c).or_default().queued = Some(want);
        }
        return;
    }
    send(ui, r, c, want, out);
}

fn send(ui: &mut UiState, r: &Reports, c: Control, want: Want, out: &mut Vec<Intent>) {
    ui.seq += 1;
    let seq = ui.seq;
    let s = ui.slots.entry(c).or_default();
    s.in_flight = Some(InFlight { seq, want: want.clone(), sent_ms: r.now_ms });
    s.queued = None;
    out.push(intent_for(c, seq, &want));
}

fn go_tab(ui: &mut UiState, tab: Tab) {
    ui.quick = false;
    if ui.tab != tab {
        ui.tab = tab;
        ui.page = 0;
    }
    if matches!(tab, Tab::Own | Tab::Volumes | Tab::Fit) {
        ui.section = Some(tab);
    }
}

fn activate(ui: &mut UiState, r: &Reports, id: &str, out: &mut Vec<Intent>) {
    match id {
        "tab.room" => return go_tab(ui, Tab::Room),
        "tab.theater" => return go_tab(ui, Tab::Theater),
        "tab.fit" => return go_tab(ui, Tab::Fit),
        "tab.worlds" => return go_tab(ui, Tab::Worlds),
        "tab.avatars" => return go_tab(ui, Tab::Avatars),
        "tab.own" => return go_tab(ui, Tab::Own),
        "tab.volumes" => return go_tab(ui, Tab::Volumes),
        "tab.settings" => return go_tab(ui, ui.section.unwrap_or(Tab::Own)),
        // The host opens the menus by these (Esc, B/Y): the Quick Menu, or the Main Menu where it was.
        "menu.quick" => {
            ui.quick = true;
            return;
        }
        "menu.main" => {
            ui.quick = false;
            return;
        }
        // "Join a friend" found no invite on the clipboard: the Room page's join row, and what to do.
        "menu.join" => {
            go_tab(ui, Tab::Room);
            explain(ui, r, "Copy the invite your friend sent you, then press Paste.".into());
            return;
        }
        // The Quick Menu's page tiles open the Main Menu there.
        "quick.avatars" => return go_tab(ui, Tab::Avatars),
        "quick.worlds" => return go_tab(ui, Tab::Worlds),
        "quick.film" => return go_tab(ui, Tab::Theater),
        "quick.settings" => return go_tab(ui, ui.section.unwrap_or(Tab::Own)),
        // The debug text (F3 too, from anywhere): a setting of this menu, saved with the others.
        "settings.debug" => {
            ui.settings.debug_text = !ui.settings.debug_text;
            out.push(Intent::SetDebugText { on: ui.settings.debug_text });
            return;
        }
        "pager.prev" | "pager.next" => {
            let t = view(r, ui);
            let node = t.find(id);
            if node.is_some_and(|n| n.enabled) {
                ui.page = if id == "pager.prev" { t.page.saturating_sub(1) } else { (t.page + 1).min(t.pages - 1) };
            }
            return;
        }
        _ => {}
    }
    // The microphone toggle works from any page (a controller button presses it with another page
    // showing), so its node is looked up as the Your voice page lays it out.
    let tree = if id == "voice.mic" { view(r, &UiState { tab: Tab::Own, ..ui.clone() }) } else { view(r, ui) };
    let Some(node) = tree.find(id) else { return };
    if !node.enabled {
        let why = node.disabled_reason.clone().unwrap_or_else(|| "That isn't available right now.".into());
        explain(ui, r, why);
        return;
    }
    match id {
        "voice.mic" | "voice.deaf" => {
            let c = if id == "voice.mic" { Control::Mic } else { Control::Deaf };
            // When the owner's state is not known (it is not answering) the microphone may be
            // live: a press means mute, the safe way, never unmute.
            if c == Control::Mic && matches!(node.value, Value::Unknown) {
                request(ui, r, c, Want::Bool(false), out);
                return;
            }
            let base = match ui.slot(c).target() {
                Some(Want::Bool(b)) => *b,
                _ => shown_bool(r, c),
            };
            request(ui, r, c, Want::Bool(!base), out);
        }
        "volume.hint" => {
            ui.settings.mute_hint = !ui.settings.mute_hint;
            out.push(Intent::SetMuteHint { on: ui.settings.mute_hint });
        }
        "voice.test" => {
            let active = r.voice.as_ref().is_some_and(|v| matches!(v.loopback.state.as_str(), "recording" | "playing"));
            out.push(Intent::MicTest { action: if active { TestAction::Cancel } else { TestAction::Start } });
        }
        "room.setname" | "room.host" | "room.join" | "room.cancel" | "room.invite" | "room.copy" | "room.paste" | "room.leave" | "room.quit" => {
            let name = ui.fields.get("room.name").cloned().unwrap_or_else(|| r.room.name.clone()).trim().to_string();
            out.push(match id {
                "room.setname" => Intent::RoomSetName { name },
                "room.host" => Intent::RoomHost { name },
                "room.join" => Intent::RoomJoin { token: ui.fields.get("room.token").cloned().unwrap_or_default().trim().to_string(), name },
                "room.cancel" => Intent::RoomCancel,
                "room.invite" => Intent::RoomInviteCopy,
                "room.copy" => Intent::RoomCopyInvite { text: r.room.invite.clone() },
                "room.paste" => Intent::RoomPaste,
                "room.leave" => Intent::RoomLeave,
                _ => Intent::RoomQuit,
            });
        }
        "quick.invite" => out.push(Intent::RoomInviteCopy),
        "quick.join" => out.push(Intent::RoomPasteJoin),
        "quick.host" => out.push(Intent::RoomHost { name: ui.fields.get("room.name").cloned().unwrap_or_else(|| r.room.name.clone()).trim().to_string() }),
        "quick.cancel" => out.push(Intent::RoomCancel),
        "quick.leave" => out.push(Intent::RoomLeave),
        "theater.load" => out.push(Intent::WatchLoad { source: ui.fields.get("theater.source").cloned().unwrap_or_default() }),
        "theater.back30" => out.push(Intent::WatchSeek { secs: -30.0 }),
        "theater.back10" => out.push(Intent::WatchSeek { secs: -10.0 }),
        "theater.fwd10" => out.push(Intent::WatchSeek { secs: 10.0 }),
        "theater.fwd30" => out.push(Intent::WatchSeek { secs: 30.0 }),
        "theater.play" => out.push(Intent::WatchToggle),
        "theater.spatial" => out.push(Intent::WatchSpatial { on: !r.watch.as_ref().is_some_and(|w| w.spatial) }),
        "fit.mirror" => out.push(Intent::FitMirror { on: !r.fit.as_ref().is_some_and(|f| f.mirror) }),
        "fit.overlay" => out.push(Intent::FitOverlay { on: !r.fit.as_ref().is_some_and(|f| f.overlay) }),
        "fit.probe" => out.push(Intent::FitProbe { on: !r.fit.as_ref().is_some_and(|f| f.probe_next) }),
        "fit.handview" => out.push(Intent::FitHandView { on: !r.fit.as_ref().is_some_and(|f| f.hand_view) }),
        "fit.link" => out.push(Intent::FitLink { on: !r.fit.as_ref().is_some_and(|f| f.link) }),
        "fit.reset" => out.push(Intent::FitReset),
        // Measure now is one deliberate press, not a drag: it applies at once, and drops a pending slider value it replaces.
        "fit.measure" => {
            ui.fit_pending = None;
            out.push(Intent::FitMeasure)
        }
        "fit.apply" => {
            if let Some(cm) = crate::view::fit_pending_cm(ui, &r.fit.clone().unwrap_or_default()) {
                out.push(Intent::FitHeight { cm }); // the pending value stays until the report shows the new height (no flicker back)
            }
        }
        "fit.revert" => ui.fit_pending = None,
        "fit.armfit" => out.push(Intent::FitArmFit { on: !r.fit.as_ref().is_some_and(|f| f.arm_fit) }),
        "fit.edit.left" => out.push(Intent::FitEditSide { side: "left".into() }),
        "fit.edit.right" => out.push(Intent::FitEditSide { side: "right".into() }),
        _ if id.starts_with("fit.source.") => out.push(Intent::FitSource { source: id["fit.source.".len()..].to_string() }),
        "worlds.open_folder" => out.push(Intent::WorldsOpenFolder),
        "avatars.open_folder" => out.push(Intent::AvatarsOpenFolder),
        "avatar.wear" => out.push(Intent::AvatarWear { id: r.avatars.as_ref().map(|a| a.selected.clone()).unwrap_or_default() }),
        _ if id.starts_with("avatar.pick.") => out.push(Intent::AvatarSelect { id: id["avatar.pick.".len()..].to_string() }),
        _ if id.starts_with("world.pick.") => out.push(Intent::WorldChoose { id: id["world.pick.".len()..].to_string() }),
        _ => {
            if let Some(pid) = id.strip_prefix("person.").and_then(|s| s.strip_suffix(".mute")) {
                let e = ui.settings.people.entry(pid.to_string()).or_insert(PersonVol { vol: 100.0, premute: None });
                if e.vol > 0.0 {
                    e.premute = Some(e.vol);
                    e.vol = 0.0;
                } else {
                    e.vol = e.premute.take().filter(|p| *p > 0.0).unwrap_or(100.0);
                }
                ui.gain_edit_ms = Some(r.now_ms);
                out.push(person_intent(pid, e.vol));
            }
        }
    }
}

fn person_intent(id: &str, percent: f64) -> Intent {
    Intent::SetPersonVolume { id: id.to_string(), percent, cdb: crate::curve::percent_to_cdb(percent.round() as u32) }
}

/// Take voice's own word for the gains: the sliders show what voice keeps (its file survives a
/// restart; a change made from `prim ctl` shows up). Not while a volume was just moved here,
/// and only when voice's report changed, so a slider is never dragged back by an old report.
pub fn adopt(ui: &mut UiState, r: &Reports) {
    use crate::curve::{cdb_to_percent, percent_to_cdb};
    let Some(a) = r.voice.as_ref().and_then(|v| v.audio.as_ref()) else { return };
    let seen = (a.voice_cdb, a.people.clone());
    if ui.gains_seen.as_ref() == Some(&seen) {
        return;
    }
    if rule!(adopt_hold) && ui.gain_edit_ms.is_some_and(|t| r.now_ms.saturating_sub(t) < GAIN_HOLD_MS) {
        return;
    }
    ui.gains_seen = Some(seen);
    if percent_to_cdb(ui.settings.voice.round() as u32) != a.voice_cdb {
        ui.settings.voice = cdb_to_percent(a.voice_cdb) as f64;
    }
    for (id, pv) in ui.settings.people.iter_mut() {
        let want = a.people.get(id).copied().unwrap_or(0);
        if percent_to_cdb(pv.vol.round() as u32) != want {
            pv.vol = cdb_to_percent(want) as f64;
            pv.premute = None;
        }
    }
    for (id, c) in &a.people {
        ui.settings.people.entry(id.clone()).or_insert(PersonVol { vol: cdb_to_percent(*c) as f64, premute: None });
    }
}

fn set_value(ui: &mut UiState, r: &Reports, id: &str, value: f64, out: &mut Vec<Intent>) {
    // NaN or infinity (a broken pointer, a bad caller) is no value: it would clamp to nothing sensible and serialize as null.
    if rule!(finite) && !value.is_finite() {
        return;
    }
    // The microphone toggle works from any page (a controller button presses it with another page
    // showing), so its node is looked up as the Your voice page lays it out.
    let tree = if id == "voice.mic" { view(r, &UiState { tab: Tab::Own, ..ui.clone() }) } else { view(r, ui) };
    let Some(node) = tree.find(id) else { return };
    if !node.enabled {
        let why = node.disabled_reason.clone().unwrap_or_default();
        explain(ui, r, why);
        return;
    }
    // The Fit page's offset sliders have their own ranges (negative too) and steps.
    if let Some(g) = node.range.as_ref().filter(|_| id.starts_with("fit.")) {
        let v = (value.clamp(g.min, g.max) / g.step).round() * g.step;
        match id {
            "fit.roll" => out.push(Intent::FitRoll { deg: v }),
            // The height is only proposed here: the world scale changes once, on Apply (a live change moves the menu under the laser).
            "fit.height" if rule!(fit_height_waits) => {
                let f = r.fit.clone().unwrap_or_default();
                ui.fit_pending = Some(FitPending { cm: v, base_cm: f.height_cm });
            }
            "fit.height" => out.push(Intent::FitHeight { cm: v }),
            _ => {
                if let Some(axis) = id.strip_prefix("fit.nudge.") {
                    out.push(Intent::FitNudge { axis: axis.to_string(), cm: v });
                }
            }
        }
        return;
    }
    let max = node.range.as_ref().map_or(100.0, |g| g.max);
    let v = (value.clamp(0.0, max) / 5.0).round() * 5.0;
    match id {
        "volume.media" => {
            ui.settings.media = v;
            out.push(Intent::SetMediaVolume { percent: v });
        }
        "volume.voice" => {
            ui.settings.voice = v;
            ui.gain_edit_ms = Some(r.now_ms);
            out.push(Intent::SetVoiceVolume { percent: v, cdb: crate::curve::percent_to_cdb(v.round() as u32) });
        }
        _ => {
            if let Some(pid) = id.strip_prefix("person.").and_then(|s| s.strip_suffix(".volume")) {
                let e = ui.settings.people.entry(pid.to_string()).or_insert(PersonVol { vol: 100.0, premute: None });
                e.vol = v;
                // Moving the slider is a new choice: the old pre-mute value no longer applies.
                e.premute = None;
                ui.gain_edit_ms = Some(r.now_ms);
                out.push(person_intent(pid, v));
            }
        }
    }
}

fn select(ui: &mut UiState, r: &Reports, id: &str, option: String, out: &mut Vec<Intent>) {
    // The microphone toggle works from any page (a controller button presses it with another page
    // showing), so its node is looked up as the Your voice page lays it out.
    let tree = if id == "voice.mic" { view(r, &UiState { tab: Tab::Own, ..ui.clone() }) } else { view(r, ui) };
    let Some(node) = tree.find(id) else { return };
    if !node.enabled {
        let why = node.disabled_reason.clone().unwrap_or_default();
        explain(ui, r, why);
        return;
    }
    if !node.options.iter().any(|o| o.id == option) {
        return;
    }
    let c = if id == "voice.input" { Control::Input } else if id == "voice.output" { Control::Output } else { return };
    request(ui, r, c, Want::Device(option), out);
}

fn reply(ui: &mut UiState, r: &Reports, c: Control, seq: u64, outcome: Outcome, reason: Option<String>, out: &mut Vec<Intent>) {
    let cur = ui.slot(c).in_flight.as_ref().map(|f| f.seq);
    // A late answer to a request that was withdrawn or replaced must not touch the current one.
    if rule!(stale_reply) && cur != Some(seq) {
        return;
    }
    let slot = ui.slots.entry(c).or_default();
    let flight = slot.in_flight.take();
    let queued = slot.queued.take();
    if outcome == Outcome::Refused {
        let name = match c {
            Control::Mic => "Microphone",
            Control::Deaf => "Deafen",
            Control::Input => "Microphone device",
            Control::Output => "Speakers",
        };
        let why = reason.unwrap_or_else(|| "voice refused".into());
        explain(ui, r, format!("{name} unchanged: {}.", why.trim_end_matches('.')));
        return;
    }
    let _ = flight;
    if let Some(w) = queued {
        // Latest wish, if it still differs from what the owner now reports.
        let differs = match (&w, c) {
            (Want::Bool(b), Control::Mic | Control::Deaf) => *b != shown_bool(r, c),
            (Want::Device(d), Control::Input) => crate::view::devices_of(r).input.as_deref().unwrap_or("") != d.as_str(),
            (Want::Device(d), Control::Output) => crate::view::devices_of(r).output.as_deref().unwrap_or("") != d.as_str(),
            _ => true,
        };
        if differs {
            send(ui, r, c, w, out);
        }
    }
}

/// Time passes: withdraw what was not confirmed in time, on the unsafe side only.
fn tick(ui: &mut UiState, r: &Reports, now_ms: u64, out: &mut Vec<Intent>) {
    crate::hud::tick(ui, r, now_ms);
    if !rule!(withdraw) {
        return;
    }
    for (c, words) in [
        (Control::Mic, "Unmute wasn't confirmed, so your microphone is still muted."),
        (Control::Deaf, "Un-deafen wasn't confirmed, so you are still deafened."),
    ] {
        let Some(f) = ui.slot(c).in_flight else { continue };
        // Unmuting and un-deafening are the directions that must not fire late.
        let unsafe_dir = matches!((c, &f.want), (Control::Mic, Want::Bool(true)) | (Control::Deaf, Want::Bool(false)));
        if unsafe_dir && now_ms.saturating_sub(f.sent_ms) >= WITHDRAW_AFTER_MS {
            ui.slots.entry(c).or_default().queued = None;
            ui.slots.entry(c).or_default().in_flight = None;
            ui.notice = Some(Transient { text: words.into(), until_ms: now_ms + NOTICE_MS });
            // Say the safe thing again, as a request of its own with its own number.
            let safe = Want::Bool(c == Control::Deaf);
            let mut rr = r.clone();
            rr.now_ms = now_ms;
            send(ui, &rr, c, safe, out);
        }
    }
}
