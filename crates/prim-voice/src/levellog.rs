//! A line of numbers every few seconds while the microphone is live: how loud the room and the voice are
//! (from the AGC's frame analysis) and what the viseme analyzer made of it. Numbers only: no audio, no names.
//!
//! The audio thread only accumulates into small plain windows ([`AgcWin`] in `agc.rs`'s frame loop,
//! [`VisWin`] in the viseme worker); this module's thread merges and formats them, so nothing is formatted or
//! allocated on the capture side.
//!
//! ```text
//! levels 5.0s: floor -61.2 dBFS | speech p50 -28.1 p90 -21.3 dBFS, 34% of frames | agc gain +14.2 dB | mouth mean 0.21 peak 0.88, silence wins 58% (500 hops)
//! ```

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// How often a line is written (a window is this long).
pub const PERIOD: Duration = Duration::from_secs(5);
const BINS: usize = 101; // 1 dB bins from -100 to 0 dBFS

/// The AGC's view of one window of 10 ms frames.
#[derive(Clone, Debug)]
pub struct AgcWin {
    pub frames: u32,
    pub speech: u32,
    hist: [u32; BINS],
    /// The newest noise floor estimate and gain (dB), and whether the gain was being applied.
    pub floor_db: f32,
    pub gain_db: f32,
    pub applied: bool,
    /// The samples were denoised before this analysis.
    pub denoised: bool,
}

impl Default for AgcWin {
    fn default() -> Self {
        AgcWin { frames: 0, speech: 0, hist: [0; BINS], floor_db: -100.0, gain_db: 0.0, applied: false, denoised: false }
    }
}

impl AgcWin {
    /// One frame: its level, whether it was judged speech, and the state after it.
    pub fn add(&mut self, level_db: f32, speech: bool, floor_db: f32, gain_db: f32, applied: bool) {
        self.frames += 1;
        if speech {
            self.speech += 1;
            self.hist[(level_db.clamp(-100.0, 0.0) + 100.0).round() as usize] += 1;
        }
        self.floor_db = floor_db;
        self.gain_db = gain_db;
        self.applied = applied;
    }

    /// The `p` quantile (0..1) of the speech frame levels, dBFS; `None` without speech frames.
    pub fn speech_quantile(&self, p: f32) -> Option<f32> {
        if self.speech == 0 {
            return None;
        }
        let want = ((self.speech as f32 - 1.0) * p).round() as u32;
        let mut seen = 0;
        for (i, c) in self.hist.iter().enumerate() {
            seen += c;
            if seen > want {
                return Some(i as f32 - 100.0);
            }
        }
        None
    }
}

/// The viseme analyzer's view of one window of hops.
#[derive(Clone, Copy, Debug, Default)]
pub struct VisWin {
    pub hops: u32,
    pub sum_open: f64,
    pub peak_open: f32,
    pub sil_wins: u32,
}

impl VisWin {
    pub fn add(&mut self, weights: &[f32; 15]) {
        let open = prim_viseme::mouth_open(weights);
        self.hops += 1;
        self.sum_open += open as f64;
        self.peak_open = self.peak_open.max(open);
        let top = weights.iter().cloned().enumerate().fold((0, -1.0f32), |b, (i, w)| if w > b.1 { (i, w) } else { b });
        if top.0 == 0 {
            self.sil_wins += 1;
        }
    }

    pub fn merge(&mut self, o: &VisWin) {
        self.hops += o.hops;
        self.sum_open += o.sum_open;
        self.peak_open = self.peak_open.max(o.peak_open);
        self.sil_wins += o.sil_wins;
    }
}

/// The line for one window, or `None` when the microphone was not live in it (no frames, no hops).
pub fn summarize(secs: f32, a: &AgcWin, v: &VisWin) -> Option<String> {
    if a.frames == 0 && v.hops == 0 {
        return None;
    }
    let mut s = format!("levels {secs:.1}s:");
    if a.frames > 0 {
        s += if a.denoised { " denoise on |" } else { " denoise off |" };
        s += &format!(" floor {:.1} dBFS |", a.floor_db);
        match (a.speech_quantile(0.5), a.speech_quantile(0.9)) {
            (Some(p50), Some(p90)) => s += &format!(" speech p50 {p50:.1} p90 {p90:.1} dBFS, {:.0}% of frames |", 100.0 * a.speech as f32 / a.frames as f32),
            _ => s += " speech none, 0% of frames |",
        }
        if a.applied {
            s += &format!(" agc gain {:+.1} dB |", a.gain_db);
        } else {
            s += " agc off |";
        }
    }
    if v.hops > 0 {
        s += &format!(
            " mouth mean {:.2} peak {:.2}, silence wins {:.0}% ({} hops)",
            v.sum_open / v.hops as f64,
            v.peak_open,
            100.0 * v.sil_wins as f32 / v.hops as f32,
            v.hops
        );
    }
    Some(s.trim_end_matches(" |").to_string())
}

/// Where the encoder thread and the viseme worker leave their windows.
#[derive(Default)]
pub struct Windows {
    pub agc: Mutex<AgcWin>,
    pub vis: Mutex<VisWin>,
}

pub struct LevelLog {
    pub windows: Arc<Windows>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LevelLog {
    /// Start the writer thread; `emit` gets each line (the voice client passes `eprintln`).
    pub fn start(period: Duration, emit: impl Fn(&str) + Send + 'static) -> LevelLog {
        let windows = Arc::new(Windows::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (w, s) = (windows.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("voice-levels-log".into())
            .spawn(move || {
                let mut waited = Duration::ZERO;
                while !s.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(50));
                    waited += Duration::from_millis(50);
                    if waited < period {
                        continue;
                    }
                    waited = Duration::ZERO;
                    let a = std::mem::take(&mut *w.agc.lock().unwrap_or_else(|e| e.into_inner()));
                    let v = std::mem::take(&mut *w.vis.lock().unwrap_or_else(|e| e.into_inner()));
                    if let Some(line) = summarize(period.as_secs_f32(), &a, &v) {
                        emit(&line);
                    }
                }
            })
            .ok();
        LevelLog { windows, stop, thread }
    }
}

impl Drop for LevelLog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_quantiles_and_fraction() {
        let mut w = AgcWin::default();
        for i in 0..100 {
            // 100 speech frames at -40..-31 dBFS (ten each), 100 non-speech
            w.add(-40.0 + (i / 10) as f32, true, -60.0, 12.0, true);
            w.add(-62.0, false, -60.0, 12.0, true);
        }
        assert_eq!((w.frames, w.speech), (200, 100));
        assert_eq!(w.speech_quantile(0.0), Some(-40.0));
        assert_eq!(w.speech_quantile(0.5), Some(-35.0));
        assert_eq!(w.speech_quantile(0.9), Some(-32.0));
        assert_eq!(AgcWin::default().speech_quantile(0.5), None);
        let line = summarize(5.0, &w, &VisWin::default()).unwrap();
        assert!(line.contains("floor -60.0 dBFS") && line.contains("p50 -35.0") && line.contains("p90 -32.0") && line.contains("50% of frames") && line.contains("agc gain +12.0 dB"), "{line}");
        assert!(!line.contains("mouth"), "{line}");
    }

    #[test]
    fn mouth_stats_over_a_window() {
        let mut v = VisWin::default();
        let mut sil = [0.0f32; 15];
        sil[0] = 0.95;
        let mut aa = [0.0f32; 15];
        aa[10] = 0.9;
        for _ in 0..3 {
            v.add(&sil);
        }
        v.add(&aa);
        assert_eq!((v.hops, v.sil_wins), (4, 3));
        assert!((v.peak_open - 0.9).abs() < 1e-5);
        assert!((v.sum_open / 4.0 - 0.225).abs() < 1e-5);
        let mut m = VisWin::default();
        m.merge(&v);
        m.merge(&v);
        assert_eq!((m.hops, m.sil_wins), (8, 6));
        let line = summarize(5.0, &AgcWin::default(), &m).unwrap();
        assert!(line.contains("mouth mean 0.22") && line.contains("peak 0.90") && line.contains("silence wins 75%") && line.contains("(8 hops)"), "{line}");
    }

    #[test]
    fn a_window_without_a_live_microphone_writes_nothing() {
        assert!(summarize(5.0, &AgcWin::default(), &VisWin::default()).is_none());
    }

    #[test]
    fn the_writer_emits_a_line_per_period_and_stops() {
        use std::sync::mpsc::channel;
        let (tx, rx) = channel();
        let log = LevelLog::start(Duration::from_millis(200), move |l| {
            let _ = tx.send(l.to_string());
        });
        log.windows.agc.lock().unwrap().add(-30.0, true, -60.0, 3.0, true);
        let line = rx.recv_timeout(Duration::from_secs(3)).expect("a line");
        assert!(line.starts_with("levels "), "{line}");
        // The window was taken: an idle period writes nothing more.
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        drop(log);
    }
}
