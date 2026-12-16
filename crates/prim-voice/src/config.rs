//! Command-line surface: `prim voice [options]` and `prim voice track [options]`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};

use crate::seats::SeatSel;

/// What `prim` hands us after it has scanned the command line (`crate::Args` in the
/// binary): this crate has no access to that type, so it asks through a trait.
pub trait Flags {
    fn positional(&self) -> &[String];
    fn has(&self, name: &str) -> bool;
    fn value(&self, name: &str) -> Option<&str>;
    fn values(&self, name: &str) -> Vec<&str>;
}

/// The flags that take a value (the rest are booleans), for the caller's scanner.
pub const VALUED_FLAGS: &[&str] = &[
    "rt-socket",
    "room-socket",
    "capture",
    "output",
    "skew-ppm",
    "seat",
    "seat-index",
    "stats",
    "rate",
    "sweep",
    "duration",
    "incarnation",
    "arrival",
    "min-delay-ms",
    "test-drop-every",
    "test-drop-burst",
    "test-reorder",
    "input-device",
    "output-device",
    "gain-db",
    "volume",
    "levels",
    "visemes",
    "seconds",
    "yaw",
    "audio-state",
];

pub const HELP: &str = "\
prim voice [options]            the voice client (one per daemon)
prim voice track [options]      send head poses as the tracking source
prim voice devices              list microphones and speakers (JSON, opens nothing)
prim voice meter --levels PATH  publish the microphone level without joining a room
prim voice test [--seconds N]   record, send through Opus, play back through the receive path

options:
  --rt-socket PATH      realtime socket (default $XDG_RUNTIME_DIR/prim/rt.sock)
  --takeover            take the lease from a running client instead of failing
  --capture SRC         device (default input) | wav:PATH (looped) | tone:HZ | tone:auto | none
  --skew-ppm N          pace a wav/tone capture N ppm fast (negative: slow)
  --output SINK         device (default output) | wav:PATH | null
  --audio-state PATH    publish the device lists and gains there (the session reads it)
  --room-socket PATH    room daemon's local socket, for members' avatar poses (default: room.sock beside rt.sock)
  --seat-frame          legacy geometry: talkers on the fixed table around the listener's own seat frame, whatever
                        poses the room has (implied by --seat / --seat-index; the R0 harness)
  --seat KEYHEX=DEG     put a member at an azimuth (repeatable; a key prefix of 4+ hex digits works)
  --seat-index N=DEG    same, by index among the other members sorted by key
  --stats PATH          write JSON stats every second and at exit
  --stats-tone          per output second, the energy at each tone:auto frequency seen (in --stats)
  --min-delay-ms N      playout minimum delay (default 20, voice-core's)
  --no-dtx              send silence instead of using Opus DTX
  --test-drop-every N   TEST ONLY (harness oracle fault): drop every Nth outgoing media packet
  --test-drop-burst N,M TEST ONLY: of every N media packets drop M consecutive ones
  --test-reorder N,K    TEST ONLY: hold every Nth media packet and send it after K more (K=1 swaps)
  --test-no-idle-skip   TEST ONLY: mixer renders silent peers too (A/B for the idle skip)
  --test-flip-azimuth   TEST ONLY: mirror every talker left-right at the renderer (V1 oracle fault)
  --test-keep-last-pose TEST ONLY: a talker whose pose went stale stays where it was last seen (V1 oracle fault)
  --test-seat-shift     TEST ONLY: a talker with no pose is put on the next member's seat (V1 oracle fault)
  --test-no-fade        TEST ONLY: mute and unmute without the 10 ms fade (clicks)
  --start-muted         start with the microphone muted (change it with `prim ctl voice`)
  --supervised          a supervisor (`prim session`) owns the user's mute: start muted whatever else
                        is given, and mute when no controller has spoken for 3 s
  --start-deaf          start deafened (nothing is rendered; the outgoing stream is unaffected)
  --tray-stdin          the supervising session wrote this process's stdin as a pipe nobody else can
                        write: a byte 1 about once a second means its tray or window is live. Voice
                        counts it live only while the last byte was a 1 and arrived within 3 s; end
                        of file, an error, any other byte or silence means not live (the microphone
                        then needs a held tracking lease)
  --tray-live           (debug builds, tests only) count the tray as live without a pipe
  --input-device ID     microphone to use instead of the saved choice or the system default
  --output-device ID    speakers, likewise
  --gain-db N           microphone gain before the encoder and the meter
  --volume X            output volume (1.0 = unchanged)
                        (--gain-db, --volume, --no-agc and --denoise beat audio.json at start; editing that key in audio.json later wins)
  --levels PATH         publish the live mic level here (for the room window)
  --duration SECS       exit after this long (default: run until SIGINT/SIGTERM)
  SIGUSR1               reopen the audio devices on the current default

track options:
  --rate HZ             pose rate (default 90)
  --sweep DEG_PER_S     yaw sweep speed (default 30)
  --yaw DEG             hold this yaw instead of sweeping
";

#[derive(Clone, Debug)]
pub enum CaptureSpec {
    None,
    Device,
    Wav(PathBuf),
    Tone(f32),
    /// A frequency derived from the incarnation (`tone::auto_hz`).
    ToneAuto,
}

/// A shared sample buffer for in-process tests and probes.
pub type OutputBuffer = Arc<Mutex<Vec<f32>>>;

#[derive(Clone)]
pub enum OutputSpec {
    Null,
    Device,
    Wav(PathBuf),
    /// Interleaved stereo f32 appended here, paced like the other sinks.
    Capture(OutputBuffer),
}

/// How a packet's arrival time is given to the playout receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrivalPolicy {
    /// The daemon's `received_at_mono_us` stamp (R0 design: the receiver sees network jitter only).
    Stamp,
    /// The time this process read the message; for measuring what the stamp buys.
    ReadTime,
}

#[derive(Clone)]
pub struct Config {
    pub takeover: bool,
    pub capture: CaptureSpec,
    pub skew_ppm: f64,
    pub output: OutputSpec,
    pub seats: Vec<(SeatSel, f32)>,
    pub stats_path: Option<PathBuf>,
    pub stats_tone: bool,
    pub dtx: bool,
    pub arrival: ArrivalPolicy,
    /// playout minimum delay (None: voice-core's default of 20 ms).
    pub min_delay_ms: Option<u32>,
    /// Tests: fix the incarnation instead of drawing one.
    pub incarnation: Option<u32>,
    /// Test-only fault for the R0 oracle harness: drop every Nth outgoing media packet
    /// (non-empty payload) before it reaches the daemon. Never set in product use.
    pub test_drop_every: Option<u64>,
    /// Test-only: of every N media packets drop M consecutive ones.
    pub test_drop_burst: Option<(u64, u64)>,
    /// Test-only: hold every Nth media packet and release it after K more.
    pub test_reorder: Option<(u64, u64)>,
    /// Test-only: the mixer pulls and renders idle peers too (the pre-skip behaviour).
    pub test_no_idle_skip: bool,
    /// Test-only: mute and unmute without the fade.
    pub test_no_fade: bool,
    /// V1: talkers are placed where their avatars are (`member/*/pose` records read over
    /// `room_socket`), the listener pose is in the same room frame, and a member with no fresh
    /// pose sits on a fixed seat of a table at the room origin. False: the R0 geometry (fixed seats
    /// in the listener's own seat frame). The command line sets it unless `--seat-frame` or an
    /// explicit seat is given; library tests keep the default (false).
    pub room_frame: bool,
    /// The room daemon's local API socket (poses are read from it).
    pub room_socket: Option<PathBuf>,
    /// Test-only fault: mirror every talker left-right at the renderer.
    pub test_flip_azimuth: bool,
    /// Test-only fault: never expire a talker's last known position to the seat.
    pub test_keep_last_pose: bool,
    /// Test-only fault: seat a pose-less talker one place along the table.
    pub test_seat_shift: bool,
    /// Start with the microphone muted / the output deafened.
    pub start_muted: bool,
    pub start_deaf: bool,
    /// A supervisor owns the user's mute: the microphone starts muted whatever else is
    /// given, and a controller that goes quiet for [`crate::control::LINK_GRACE_US`] mutes it.
    pub supervised: bool,
    /// Test-only (debug builds): count the control surface as live without a pipe.
    pub tray_live: bool,
    /// The daemon's rt socket, so the reader can connect again after a lost lease.
    /// None (library tests with a socket pair): a lost lease ends the client.
    pub rt_socket: Option<PathBuf>,
    /// Per-computer audio settings, gain and meter (None in library tests).
    pub audio: Option<Arc<crate::audio::Audio>>,
    /// Where to publish the device lists and gains for the session (`audio-state.json`).
    pub audio_state: Option<PathBuf>,
    /// The supervising session's pipe is this process's stdin (`--tray-stdin`).
    pub tray_stdin: bool,
    /// Where to publish the microphone's viseme weights for the local avatar's mouth
    /// (`voice.visemes`, `prim_client::visemes`). None: no lip sync analysis runs.
    pub visemes_path: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            takeover: false,
            capture: CaptureSpec::None,
            skew_ppm: 0.0,
            output: OutputSpec::Null,
            seats: vec![],
            stats_path: None,
            stats_tone: false,
            dtx: true,
            arrival: ArrivalPolicy::Stamp,
            min_delay_ms: None,
            incarnation: None,
            test_drop_every: None,
            test_drop_burst: None,
            test_reorder: None,
            test_no_idle_skip: false,
            test_no_fade: false,
            room_frame: false,
            room_socket: None,
            test_flip_azimuth: false,
            test_keep_last_pose: false,
            test_seat_shift: false,
            start_muted: false,
            start_deaf: false,
            supervised: false,
            tray_live: false,
            rt_socket: None,
            audio: None,
            audio_state: None,
            tray_stdin: false,
            visemes_path: None,
        }
    }
}

pub(crate) fn parse_capture(s: &str) -> Result<CaptureSpec> {
    Ok(match s {
        "none" => CaptureSpec::None,
        "device" => CaptureSpec::Device,
        "tone:auto" => CaptureSpec::ToneAuto,
        _ => {
            if let Some(p) = s.strip_prefix("wav:") {
                CaptureSpec::Wav(p.into())
            } else if let Some(h) = s.strip_prefix("tone:") {
                CaptureSpec::Tone(h.parse().with_context(|| format!("tone frequency {h:?}"))?)
            } else {
                bail!("--capture {s:?}: expected device, wav:PATH, tone:HZ, tone:auto or none")
            }
        }
    })
}

fn parse_output(s: &str) -> Result<OutputSpec> {
    Ok(match s {
        "null" => OutputSpec::Null,
        "device" => OutputSpec::Device,
        _ => match s.strip_prefix("wav:") {
            Some(p) => OutputSpec::Wav(p.into()),
            None => bail!("--output {s:?}: expected device, wav:PATH or null"),
        },
    })
}

/// `N,M` with both nonzero.
fn parse_pair(flag: &str, v: &str) -> Result<(u64, u64)> {
    let (a, b) = v
        .split_once(',')
        .with_context(|| format!("--{flag} {v:?}: expected N,M"))?;
    let a: u64 = a.parse().with_context(|| format!("--{flag} {v:?}"))?;
    let b: u64 = b.parse().with_context(|| format!("--{flag} {v:?}"))?;
    if a == 0 || b == 0 {
        bail!("--{flag} values must be nonzero");
    }
    Ok((a, b))
}

fn parse_seat(s: &str, by_index: bool) -> Result<(SeatSel, f32)> {
    let (k, az) = s
        .split_once('=')
        .with_context(|| format!("seat {s:?}: expected NAME=DEGREES"))?;
    let az: f32 = az.parse().with_context(|| format!("azimuth {az:?}"))?;
    let sel = if by_index {
        SeatSel::Index(k.parse().with_context(|| format!("seat index {k:?}"))?)
    } else {
        if k.len() < 4 || !k.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("seat key {k:?}: expected at least 4 hex digits");
        }
        SeatSel::KeyPrefix(k.to_ascii_lowercase())
    };
    Ok((sel, az))
}

impl Config {
    pub fn from_flags(f: &dyn Flags) -> Result<Config> {
        let mut c = Config::default();
        let device = cfg!(feature = "device");
        c.capture =
            parse_capture(
                f.value("capture")
                    .unwrap_or(if device { "device" } else { "none" }),
            )?;
        c.output =
            parse_output(
                f.value("output")
                    .unwrap_or(if device { "device" } else { "null" }),
            )?;
        if !device
            && (matches!(c.capture, CaptureSpec::Device) || matches!(c.output, OutputSpec::Device))
        {
            bail!("this build has no audio devices (feature `device` is off)");
        }
        c.takeover = f.has("takeover");
        if let Some(v) = f.value("skew-ppm") {
            c.skew_ppm = v.parse().with_context(|| format!("--skew-ppm {v:?}"))?;
        }
        for s in f.values("seat") {
            c.seats.push(parse_seat(s, false)?);
        }
        for s in f.values("seat-index") {
            c.seats.push(parse_seat(s, true)?);
        }
        c.room_frame = !f.has("seat-frame") && c.seats.is_empty();
        c.room_socket = f.value("room-socket").map(PathBuf::from);
        c.test_flip_azimuth = f.has("test-flip-azimuth");
        c.test_keep_last_pose = f.has("test-keep-last-pose");
        c.test_seat_shift = f.has("test-seat-shift");
        c.stats_path = f.value("stats").map(PathBuf::from);
        c.audio_state = f.value("audio-state").map(PathBuf::from);
        c.tray_stdin = f.has("tray-stdin");
        c.visemes_path = f.value("visemes").map(PathBuf::from);
        c.stats_tone = f.has("stats-tone");
        c.dtx = !f.has("no-dtx");
        if let Some(v) = f.value("incarnation") {
            let n: u32 = v.parse().with_context(|| format!("--incarnation {v:?}"))?;
            if n == 0 {
                bail!("--incarnation must be nonzero");
            }
            c.incarnation = Some(n);
        }
        if let Some(v) = f.value("test-drop-every") {
            let n: u64 = v
                .parse()
                .with_context(|| format!("--test-drop-every {v:?}"))?;
            if n == 0 {
                bail!("--test-drop-every must be nonzero");
            }
            c.test_drop_every = Some(n);
        }
        if let Some(v) = f.value("test-drop-burst") {
            c.test_drop_burst = Some(parse_pair("test-drop-burst", v)?);
        }
        if let Some(v) = f.value("test-reorder") {
            c.test_reorder = Some(parse_pair("test-reorder", v)?);
        }
        c.test_no_idle_skip = f.has("test-no-idle-skip");
        c.test_no_fade = f.has("test-no-fade");
        c.start_muted = f.has("start-muted");
        c.start_deaf = f.has("start-deaf");
        c.supervised = f.has("supervised");
        c.tray_live = f.has("tray-live");
        if c.tray_live && !cfg!(debug_assertions) {
            bail!("--tray-live is for tests and is not available in this build");
        }
        if let Some(v) = f.value("min-delay-ms") {
            c.min_delay_ms = Some(v.parse().with_context(|| format!("--min-delay-ms {v:?}"))?);
        }
        c.arrival = match f.value("arrival") {
            None | Some("stamp") => ArrivalPolicy::Stamp,
            Some("read") => ArrivalPolicy::ReadTime,
            Some(o) => bail!("--arrival {o:?}: expected stamp or read"),
        };
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_parse() {
        assert!(matches!(parse_capture("tone:440").unwrap(), CaptureSpec::Tone(f) if f == 440.0));
        assert!(matches!(
            parse_capture("tone:auto").unwrap(),
            CaptureSpec::ToneAuto
        ));
        assert!(parse_capture("tone:x").is_err());
        assert!(matches!(
            parse_output("wav:/tmp/x.wav").unwrap(),
            OutputSpec::Wav(_)
        ));
        let (s, az) = parse_seat("0A0b=-45", false).unwrap();
        assert_eq!(s, SeatSel::KeyPrefix("0a0b".into()));
        assert_eq!(az, -45.0);
        assert_eq!(parse_seat("2=90", true).unwrap().0, SeatSel::Index(2));
        assert!(parse_seat("zz=1", false).is_err());
        assert_eq!(parse_pair("x", "50,2").unwrap(), (50, 2));
        assert!(parse_pair("x", "50").is_err());
        assert!(parse_pair("x", "0,1").is_err());
    }
}
