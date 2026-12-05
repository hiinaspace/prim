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

pub const IN: usize = 0;
pub const OUT: usize = 1;

#[derive(Default)]
struct Inner {
    /// A switch asked for and not yet taken by the device manager: the selection before it.
    pending: [Option<Option<DeviceRef>>; 2],
    /// Why the latest switch failed ("" when it worked).
    err: String,
    /// What the menu should say about the devices (a failed switch, a saved device that is
    /// not connected); empty when there is nothing to say.
    notice: String,
    /// Display name of the device each direction is really using.
    active: [String; 2],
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
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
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
                    g.notice.clear();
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

/// The published state, as JSON.
pub fn state_json(sh: &Shared) -> Value {
    let (mut ins, mut outs) = (vec![], vec![]);
    #[cfg(feature = "device")]
    if let Ok(l) = crate::audio::dev::list() {
        let mark = |v: &[DeviceRef], def: &Option<DeviceRef>| -> Vec<Value> {
            v.iter().map(|d| dev_json(d, def.as_ref().is_some_and(|x| x.id == d.id))).collect()
        };
        ins = mark(&l.inputs, &l.default_input);
        outs = mark(&l.outputs, &l.default_output);
    }
    let a = sh.cfg.audio.as_ref();
    let sel = |d: Option<DeviceRef>| d.map(|d| Value::String(d.id)).unwrap_or(Value::Null);
    json!({
        "v": 1,
        "seq": sh.gen.switch.seq.load(Ordering::SeqCst),
        "at_us": mono_us(),
        "inputs": ins,
        "outputs": outs,
        "input": {"selected": sel(a.and_then(|a| a.input())), "active": sh.gen.switch.active(IN)},
        "output": {"selected": sel(a.and_then(|a| a.output())), "active": sh.gen.switch.active(OUT)},
        "voice_cdb": a.map(|a| a.gains.voice_cdb()).unwrap_or(0),
        "people": a.map(|a| a.gains.people_cdb()).unwrap_or_default(),
        "notice": sh.gen.switch.notice(),
    })
}

pub fn write_state(sh: &Shared, path: &std::path::Path) {
    let tmp = path.with_extension("json.tmp");
    let Ok(bytes) = serde_json::to_vec(&state_json(sh)) else { return };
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
            if sh.gen.switch.dirty.swap(false, Ordering::SeqCst) || now >= next {
                write_state(&sh, &path);
                next = mono_us() + 2_000_000;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let _ = std::fs::remove_file(&path);
    })
}
