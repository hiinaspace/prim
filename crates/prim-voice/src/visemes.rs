//! Lip sync for the local avatar: the viseme evaluator over the samples the microphone is
//! sending, published as `voice.visemes` (`prim_client::visemes`) for the window to read.
//!
//! The encoder thread hands each pass of captured samples to [`VisemeSink::feed`] only while the
//! microphone is live (past the mute gate); while it is not, [`VisemeSink::reset`] closes the
//! mouth once. The evaluator itself runs on its own thread, so a slow pass costs the encoder
//! nothing: a full queue drops samples (and the stream resynchronises on the next hop).

use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::thread::JoinHandle;

use prim_client::visemes::{encode, COUNT};
use prim_viseme::stream::{embedded_model, Analyzer};

enum Msg {
    Pcm(u32, Vec<f32>),
    Reset,
}

pub struct VisemeSink {
    tx: Option<SyncSender<Msg>>,
    worker: Option<JoinHandle<()>>,
    closed: bool,
}

impl VisemeSink {
    /// Start the worker, publishing to `path`. The weights are parsed on the worker, not here.
    pub fn start(path: PathBuf) -> VisemeSink {
        VisemeSink::start_logged(path, None)
    }

    /// As `start`, and the worker also adds every hop's weights to the level log's window.
    pub fn start_logged(path: PathBuf, log: Option<std::sync::Arc<crate::levellog::Windows>>) -> VisemeSink {
        let (tx, rx) = sync_channel::<Msg>(64);
        let worker = std::thread::Builder::new()
            .name("voice-visemes".into())
            .spawn(move || run(path, rx, log))
            .ok();
        VisemeSink { tx: Some(tx), worker, closed: true }
    }

    /// Samples of the live microphone (mono, `rate` Hz).
    pub fn feed(&mut self, rate: u32, pcm: &[f32]) {
        if pcm.is_empty() {
            return;
        }
        self.closed = false;
        if let Some(tx) = &self.tx {
            if let Err(TrySendError::Disconnected(_)) = tx.try_send(Msg::Pcm(rate, pcm.to_vec())) {
                self.tx = None;
            }
        }
    }

    /// The microphone is not live: close the mouth and forget the speaker. Cheap to call every pass.
    pub fn reset(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        if let Some(tx) = &self.tx {
            // A full queue cannot take the message, so wait for room: a reset must not be lost.
            let _ = tx.send(Msg::Reset);
        }
    }
}

impl Drop for VisemeSink {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn run(path: PathBuf, rx: Receiver<Msg>, log: Option<std::sync::Arc<crate::levellog::Windows>>) {
    let file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&path).ok();
    let mut seq = 0u32;
    let mut publish = |live: bool, w: &[f32; COUNT]| {
        if let Some(f) = &file {
            seq = seq.wrapping_add(1);
            let _ = prim_sys::fs::write_all_at(f, &encode(seq, live, w), 0);
        }
    };
    publish(false, &[0.0; COUNT]);
    let mut model = None;
    let mut analyzer = Analyzer::new();
    let mut warned = false;
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Reset => {
                analyzer.reset();
                publish(false, &[0.0; COUNT]);
            }
            Msg::Pcm(rate, pcm) => {
                if model.is_none() {
                    match embedded_model() {
                        Ok(m) => model = Some(m),
                        Err(e) => {
                            if !warned {
                                warned = true;
                                eprintln!("prim voice: lip sync is unavailable ({e:?}); the mouth stays closed");
                            }
                            continue;
                        }
                    }
                }
                let mut last = None;
                let mut win = crate::levellog::VisWin::default();
                analyzer.push(model.as_ref().unwrap(), &pcm, rate, |w| {
                    last = Some(w);
                    win.add(&w);
                });
                if let (Some(l), true) = (&log, win.hops > 0) {
                    l.vis.lock().unwrap_or_else(|e| e.into_inner()).merge(&win);
                }
                if let Some(w) = last {
                    publish(true, &w);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(path: &std::path::Path, what: &str, mut ok: impl FnMut(&prim_client::visemes::Reading) -> bool) -> prim_client::visemes::Reading {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(r) = prim_client::visemes::read(path) {
                if ok(&r) {
                    return r;
                }
            }
            assert!(Instant::now() < end, "timed out waiting for: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 48 kHz speech-like noise bursts: not a real voice, only something that is not silence.
    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                ((s >> 8) as f32 / 8_388_608.0 - 1.0) * 0.3
            })
            .collect()
    }

    #[test]
    fn live_samples_publish_live_weights_and_a_reset_closes_the_mouth() {
        let dir = std::env::temp_dir().join(format!("prim-voice-visemes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("voice.visemes");
        let mut sink = VisemeSink::start(p.clone());
        wait_for(&p, "the first (closed) write", |r| !r.live);
        for i in 0..20 {
            sink.feed(48_000, &noise(960, i));
        }
        let r = wait_for(&p, "live weights", |r| r.live);
        assert!(r.weights.iter().all(|w| (0.0..=1.0).contains(w)));
        assert!(r.weights.iter().any(|w| *w > 0.0), "something non-zero: {:?}", r.weights);
        sink.reset();
        let r = wait_for(&p, "a closed mouth after the reset", |r| !r.live);
        assert_eq!(r.weights, [0.0; COUNT]);
        drop(sink);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The recorded speech fixture (tools/fetch-viseme-fixture.py; set PRIM_VISEME_SPEECH to its
    /// 16 kHz mono f32le file): the published mouth must move, not sit on one value.
    #[test]
    #[ignore = "needs the speech fixture: PRIM_VISEME_SPEECH=.local/viseme/speech-16000.f32"]
    fn speech_moves_the_published_mouth() {
        let path = std::env::var("PRIM_VISEME_SPEECH").expect("PRIM_VISEME_SPEECH");
        let bytes = std::fs::read(path).unwrap();
        let pcm: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        let dir = std::env::temp_dir().join(format!("prim-voice-visemes-speech-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("voice.visemes");
        let mut sink = VisemeSink::start(p.clone());
        let mut seen = std::collections::BTreeSet::new();
        let mut vowel_max = 0f32;
        // Real time, 20 ms at a time, the way the encoder thread delivers it.
        for chunk in pcm.chunks(320) {
            sink.feed(16_000, chunk);
            std::thread::sleep(Duration::from_millis(20));
            if let Some(r) = prim_client::visemes::read(&p) {
                if r.live {
                    seen.insert((r.weights[10] * 20.0).round() as i32);
                    vowel_max = vowel_max.max(r.weights[10..].iter().cloned().fold(0.0, f32::max));
                }
            }
        }
        assert!(seen.len() >= 4, "the aa weight took only {seen:?}: the mouth did not move");
        assert!(vowel_max > 0.3, "no vowel above 0.3: {vowel_max}");
        drop(sink);
        std::fs::remove_dir_all(&dir).ok();
    }
}
