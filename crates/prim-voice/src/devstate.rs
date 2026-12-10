// SPDX-License-Identifier: Unlicense
//! Live device changes and what the session shows of them.
//!
//! [`Switch`] is the hand-off between the control thread (which takes a "use this microphone"
//! request) and the device manager (which owns the streams and reopens them). The
//! [`spawn`]ed writer publishes the device lists, the selection, the gains and the latest
//! notice to `--audio-state` (an `audio-state.json` the session reads for the menu).

use crate::audio::DeviceRef;
use crate::clock::mono_us;
use crate::shared::Shared;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Deliberate faults for the red-before-green runs of `tools/test-voice-devices.py`: a comma
/// separated list in `PRIM_VOICE_TEST_FAULT`. `ignore-switch` (a device switch changes nothing
/// that plays), `no-persist` (choices are not written down), `no-gain` (the gains do nothing),
/// `open-on-switch` (switching the microphone while muted opens it), `no-rollback` (a switch
/// that fails keeps the device that would not open). Never set in product use.
pub fn fault(name: &str) -> bool {
    static F: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    F.get_or_init(|| std::env::var("PRIM_VOICE_TEST_FAULT").unwrap_or_default().split(',').map(str::to_string).collect())
        .iter()
        .any(|f| f == name)
}

pub const IN: usize = 0;
pub const OUT: usize = 1;

#[derive(Default)]
pub(crate) struct Inner {
    /// A switch asked for and not yet taken by the device manager: the selection before it.
    pending: [Option<Option<DeviceRef>>; 2],
    /// Why the latest switch failed ("" when it worked).
    err: String,
    /// What the menu should say about the devices (a failed switch, a saved device that is
    /// not connected); empty when there is nothing to say.
    notice: String,
    /// Display name of the device each direction is really using.
    active: [String; 2],
    /// The device lists as last enumerated (listing talks to the sound server, so a gain change
    /// that only needs to republish does not repeat it).
    lists: Option<(Vec<Value>, Vec<Value>)>,
}

#[derive(Default)]
pub struct Switch {
    inner: Mutex<Inner>,
    /// Bumped each time a switch settles (worked or failed).
    pub seq: AtomicU32,
    /// The writer should republish now.
    pub dirty: AtomicBool,
}

impl Switch {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The control thread: a switch of direction `dir` was applied to the selection; `prev` is
    /// what it was.
    pub fn begin(&self, dir: usize, prev: Option<DeviceRef>) {
        self.lock().pending[dir] = Some(prev);
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// The device manager: take a pending switch.
    pub fn take_pending(&self, dir: usize) -> Option<Option<DeviceRef>> {
        self.lock().pending[dir].take()
    }

    /// The device manager: the switch settled. `Some(why)`: it failed and the old device is back.
    pub fn settle(&self, err: Option<String>) {
        {
            let mut g = self.lock();
            match &err {
                None => {
                    g.err.clear();
                    // "Not connected, using the default" is still true after the open that used
                    // the default; it ends when the device is back or another is chosen.
                    if !g.notice.contains("system default") {
                        g.notice.clear();
                    }
                }
                Some(why) => {
                    g.err = why.clone();
                    g.notice = why.clone();
                }
            }
        }
        self.seq.fetch_add(1, Ordering::SeqCst);
        self.dirty.store(true, Ordering::SeqCst);
    }

    pub fn last_err(&self) -> String {
        self.lock().err.clone()
    }

    pub fn set_notice(&self, n: String) {
        let mut g = self.lock();
        if g.notice != n {
            g.notice = n;
            drop(g);
            self.dirty.store(true, Ordering::SeqCst);
        }
    }

    /// The device a "not connected" notice was about opened. Only that notice ends: a fallback
    /// notice ("could not use X; using the system default") says what happened to the choice and
    /// stays until another is made.
    pub fn clear_missing_notice(&self, what: &str) {
        let n = self.notice();
        if n.contains("is not connected;") && n.ends_with(&format!("system default {what}")) {
            self.clear_notice();
        }
    }

    pub fn clear_notice(&self) {
        self.set_notice(String::new());
    }

    pub fn notice(&self) -> String {
        self.lock().notice.clone()
    }

    pub fn set_active(&self, dir: usize, name: &str) {
        let mut g = self.lock();
        if g.active[dir] != name {
            g.active[dir] = name.to_string();
            drop(g);
            self.dirty.store(true, Ordering::SeqCst);
        }
    }

    pub fn active(&self, dir: usize) -> String {
        self.lock().active[dir].clone()
    }
}

fn dev_json(d: &DeviceRef, default: bool) -> Value {
    json!({"id": d.id, "name": d.name, "default": default})
}

/// The published state, as JSON. `relist`: enumerate the devices again (else the last listing).
pub fn state_json(sh: &Shared, relist: bool) -> Value {
    #[allow(unused_mut)]
    let mut lists = sh.gen.switch.lock().lists.clone();
    #[cfg(feature = "device")]
    if relist || lists.is_none() {
        if let Ok(l) = crate::audio::dev::list() {
            let mark = |v: &[DeviceRef], def: &Option<DeviceRef>| -> Vec<Value> {
                v.iter().map(|d| dev_json(d, def.as_ref().is_some_and(|x| x.id == d.id))).collect()
            };
            let fresh = (mark(&l.inputs, &l.default_input), mark(&l.outputs, &l.default_output));
            sh.gen.switch.lock().lists = Some(fresh.clone());
            lists = Some(fresh);
        }
    }
    let _ = relist;
    let (ins, outs) = lists.unwrap_or_default();
    let a = sh.cfg.audio.as_ref();
    // The id shown as chosen is the listed device the saved choice resolves to (as the open does).
    let refs = |v: &[Value]| -> Vec<DeviceRef> {
        v.iter()
            .filter_map(|x| Some(DeviceRef { id: x.get("id")?.as_str()?.into(), name: x.get("name")?.as_str()?.into() }))
            .collect()
    };
    let (ins_ref, outs_ref) = (refs(&ins), refs(&outs));
    let sel = |d: Option<DeviceRef>, avail: &[DeviceRef]| selected_id(&d, avail).map(Value::String).unwrap_or(Value::Null);
    let mut notice = sh.gen.switch.notice();
    if notice.is_empty() {
        notice = a.map(|a| a.file_notice()).unwrap_or_default();
    }
    json!({
        "v": 1,
        "seq": sh.gen.switch.seq.load(Ordering::SeqCst),
        "at_us": mono_us(),
        "inputs": ins,
        "outputs": outs,
        "input": {"selected": sel(a.and_then(|a| a.input()), &ins_ref), "active": sh.gen.switch.active(IN)},
        "output": {"selected": sel(a.and_then(|a| a.output()), &outs_ref), "active": sh.gen.switch.active(OUT)},
        "voice_cdb": a.map(|a| a.gains.voice_cdb()).unwrap_or(0),
        "people": a.map(|a| a.gains.people_cdb()).unwrap_or_default(),
        "notice": notice,
    })
}

pub fn write_state(sh: &Shared, path: &std::path::Path, relist: bool) {
    let tmp = path.with_extension("json.tmp");
    let Ok(bytes) = serde_json::to_vec(&state_json(sh, relist)) else { return };
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// The writer thread: republishes when something changed, and every 2 s (the device lists
/// change when a headset is plugged in).
pub fn spawn(sh: Arc<Shared>, path: std::path::PathBuf) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("voice-devstate".into()).spawn(move || {
        let mut next = 0u64;
        while !sh.is_shutdown() {
            let now = mono_us();
            let dirty = sh.gen.switch.dirty.swap(false, Ordering::SeqCst);
            if dirty || now >= next {
                // The lists are looked at again every 2 s (a headset may be plugged in).
                write_state(&sh, &path, now >= next);
                next = mono_us() + 2_000_000;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let _ = std::fs::remove_file(&path);
    })
}

/// The id the panel should show as chosen: the listed device the saved choice resolves to
/// (by id, then by a unique name, as the open does), else the saved id (not connected).
pub fn selected_id(want: &Option<DeviceRef>, avail: &[DeviceRef]) -> Option<String> {
    match crate::audio::resolve(want, avail) {
        crate::audio::Resolved::Named(i) => Some(avail[i].id.clone()),
        _ => want.as_ref().map(|d| d.id.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str, name: &str) -> DeviceRef {
        DeviceRef { id: id.into(), name: name.into() }
    }

    #[test]
    fn a_fallback_notice_is_not_ended_by_the_default_opening() {
        let s = Switch::default();
        s.set_notice("could not use the microphone X: boom; using the system default microphone".into());
        s.clear_missing_notice("microphone");
        assert!(s.notice().contains("could not use the microphone"), "{:?}", s.notice());
        s.set_notice("Mic is not connected; using the system default microphone".into());
        s.clear_missing_notice("microphone");
        assert_eq!(s.notice(), "", "a missing device that is back ends its notice");
    }

    #[test]
    fn a_missing_device_notice_survives_the_settle_of_the_open_that_fell_back() {
        let s = Switch::default();
        s.set_notice("Headset is not connected; using the system default speakers".into());
        s.settle(None);
        assert!(s.notice().contains("system default"), "the open used the default: {:?}", s.notice());
        // An ordinary failed-switch notice is still ended by the next success.
        s.settle(Some("could not use the speakers X: no; kept the previous ones".into()));
        s.settle(None);
        assert_eq!(s.notice(), "");
    }

    #[test]
    fn the_panel_is_told_the_listed_id_a_saved_device_resolves_to() {
        let avail = vec![d("pulseaudio:new", "Headset"), d("pulseaudio:other", "Speakers")];
        // Saved under another id, unique name: audio opens the listed one, so the panel shows it.
        assert_eq!(selected_id(&Some(d("pulseaudio:old", "Headset")), &avail).as_deref(), Some("pulseaudio:new"));
        assert_eq!(selected_id(&Some(d("pulseaudio:other", "x")), &avail).as_deref(), Some("pulseaudio:other"));
        // Gone: the saved id stays, the panel says it is not connected.
        assert_eq!(selected_id(&Some(d("pulseaudio:gone", "Gone")), &avail).as_deref(), Some("pulseaudio:gone"));
        assert_eq!(selected_id(&None, &avail), None);
    }
}
