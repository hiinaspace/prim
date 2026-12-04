//! `prim voice` as a child of the session: kept running while a room is up, relaunched
//! when it loses its lease, replaced (for now) when mic or deafen change.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use prim_client::paths;
use prim_client::session::VoiceState;

use crate::procs;

pub struct Voice {
    /// The session starts voice by itself once a room is up.
    pub wanted: bool,
    pub mic: bool,
    pub deaf: bool,
    child: Option<Child>,
    /// A voice client left by an earlier session (we have no `Child`, only its pid).
    adopted: Option<i32>,
    state: &'static str,
    detail: String,
    starts: u32,
    restarts: VecDeque<Instant>,
    /// Private-sink mode for tests: a tone "microphone" and a null output, never real devices.
    test: bool,
    /// Where the running voice client publishes whether its devices are open.
    audio_status: Option<PathBuf>,
    /// The last reason audio was not open; kept while a retry starts so the menu does not blink.
    last_error: String,
    /// When to start voice again after a failed start (a device that was not there may be now).
    retry_at: Option<Instant>,
}

/// How long to wait before starting voice again when its devices would not open.
const RETRY_AFTER: Duration = Duration::from_secs(5);

impl Voice {
    pub fn new(auto: bool) -> Voice {
        Voice {
            wanted: auto,
            // The mic starts muted: being in the room without talking is the default.
            mic: false,
            deaf: false,
            child: None,
            adopted: None,
            state: "off",
            detail: String::new(),
            starts: 0,
            restarts: VecDeque::new(),
            test: std::env::var_os("PRIM_SESSION_VOICE_TEST").is_some()
                || std::env::var_os("PRIM_UI_VOICE_TEST").is_some(),
            audio_status: None,
            last_error: String::new(),
            retry_at: None,
        }
    }

    fn pid(&self) -> Option<i32> {
        self.child.as_ref().map(|c| c.id() as i32).or(self.adopted)
    }

    pub fn running(&self) -> bool {
        self.pid().is_some()
    }

    /// (devices open, why not) from the running client's own report. A report from another
    /// process (an earlier run's file) does not count.
    fn audio(&self) -> (bool, String) {
        let Some(pid) = self.pid() else { return (false, String::new()) };
        let reported = self
            .audio_status
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .filter(|v| v["pid"].as_i64() == Some(pid as i64));
        match reported {
            Some(v) => (
                v["open"].as_bool().unwrap_or(false),
                v["error"].as_str().unwrap_or("").to_string(),
            ),
            // Just started: nothing reported yet.
            None => (false, self.last_error.clone()),
        }
    }

    pub fn view(&self) -> VoiceState {
        let (audio_open, audio_error) = self.audio();
        VoiceState {
            audio_open,
            audio_error,
            running: self.running(),
            wanted: self.wanted,
            mic: self.mic,
            deaf: self.deaf,
            state: self.state.to_string(),
            detail: self.detail.clone(),
            pid: self.pid().map(|p| p as u32),
            starts: self.starts,
        }
    }

    fn args(&self, sock: &Path, takeover: bool) -> Vec<String> {
        let status = paths::voice_audio(sock);
        // A file from an earlier run must not read as this run's.
        let _ = std::fs::remove_file(&status);
        let capture = match (self.mic, self.test) {
            (false, _) => "none",
            (true, true) => "tone:auto",
            (true, false) => "device",
        };
        let output = if self.deaf || self.test { "null" } else { "device" };
        let mut a = vec![
            "voice".to_string(),
            format!("--rt-socket={}", paths::rt_socket(sock).display()),
            // Poses are read from the room daemon: say where it is instead of letting voice guess.
            format!("--room-socket={}", sock.display()),
            format!("--levels={}", paths::voice_levels(sock).display()),
            format!("--audio-status={}", status.display()),
            format!("--capture={capture}"),
            format!("--output={output}"),
        ];
        if takeover {
            a.push("--takeover".into());
        }
        a
    }

    /// Keep this a single place: how a start is made.
    fn start(&mut self, sock: &Path, takeover: bool) {
        self.audio_status = Some(paths::voice_audio(sock));
        self.retry_at = None;
        let args = self.args(sock, takeover);
        match procs::spawn(&args, "voice.log") {
            Ok(c) => {
                self.child = Some(c);
                self.adopted = None;
                self.state = "running";
                self.detail.clear();
                self.starts += 1;
            }
            Err(e) => {
                self.state = "failed";
                self.detail = e.to_string();
            }
        }
    }

    fn kill_running(&mut self, sock: &Path) {
        if let Some(mut c) = self.child.take() {
            procs::terminate(c.id() as i32);
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
        if let Some(p) = self.adopted.take() {
            procs::terminate(p);
        }
        // Any other voice client on this room (a stray from an older window).
        for (pid, _) in procs::find("voice", "rt-socket", &[paths::rt_socket(sock)], false) {
            procs::terminate(pid);
        }
    }

    pub fn stop(&mut self) {
        let sock = std::env::var_os("PRIM_SOCKET")
            .map(PathBuf::from)
            .unwrap_or_else(paths::room_socket);
        self.stop_at(&sock);
    }

    pub fn stop_at(&mut self, sock: &Path) {
        self.kill_running(sock);
        self.state = "off";
        self.detail.clear();
        // Next time voice is turned on it starts muted and hearing, as documented.
        self.mic = false;
        self.deaf = false;
    }

    /// Someone turned voice on. If another program held the lease (or voice kept
    /// failing), this is the person saying "take it": start with `--takeover`.
    pub fn turn_on(&mut self, room_up: bool, sock: &Path) {
        self.wanted = true;
        if !self.running() && matches!(self.state, "busy" | "failed") {
            self.restarts.clear();
            self.retry_at = None;
            self.state = "off";
            self.detail.clear();
            if room_up {
                self.start(sock, true);
            }
        }
    }

    /// Round VC replaces the body of this with a request to the running client.
    pub fn set_state(&mut self, mic: bool, deaf: bool, room_up: bool, sock: &Path) {
        let changed = (mic, deaf) != (self.mic, self.deaf);
        self.mic = mic;
        self.deaf = deaf;
        if !self.running() {
            if self.wanted && room_up {
                self.start(sock, true);
            }
            return;
        }
        if changed {
            self.kill_running(sock);
            self.child = None;
            self.start(sock, true);
        }
    }

    /// Find a voice client for this room that is already running and treat it as ours.
    /// Its mic and deafen state is read from its own command line.
    pub fn adopt(&mut self, sock: &Path) {
        let found = procs::find("voice", "rt-socket", &[paths::rt_socket(sock)], false);
        if let Some((pid, argv)) = found.into_iter().next() {
            self.mic = procs::flag_value(&argv, "capture").is_some_and(|c| c != "none");
            self.deaf = procs::flag_value(&argv, "output").is_some_and(|o| o == "null") && !self.test;
            self.adopted = Some(pid);
            self.audio_status = Some(paths::voice_audio(sock));
            self.state = "running";
            self.wanted = true;
        }
    }

    pub fn poll(&mut self, room_up: bool, sock: &Path) {
        if let Some(c) = &mut self.child {
            if let Ok(Some(st)) = c.try_wait() {
                self.child = None;
                match st.code() {
                    Some(0) | None => self.state = "off",
                    Some(3) => {
                        self.state = "busy";
                        self.detail = "another program holds the voice lease".into();
                    }
                    Some(5) => {
                        self.state = "off";
                        self.detail = "the room daemon went away".into();
                    }
                    Some(4) => {
                        let now = Instant::now();
                        self.restarts.retain(|t| now.duration_since(*t) < Duration::from_secs(30));
                        if self.restarts.len() >= 5 {
                            self.state = "failed";
                            self.detail = "keeps stopping; not restarting".into();
                        } else {
                            self.restarts.push_back(now);
                            self.state = "restarting";
                            self.detail = "lost its lease; restarting".into();
                            self.start(sock, true);
                        }
                    }
                    Some(n) => {
                        self.state = "failed";
                        self.detail = explain_exit(n, &procs::last_run_log("voice.log"));
                        // Devices come and go (a USB headset plugged in, the sound server
                        // restarted): try again by itself, the message stays up meanwhile.
                        self.last_error = self.detail.clone();
                        self.retry_at = Some(Instant::now() + RETRY_AFTER);
                    }
                }
            }
        }
        if let Some(p) = self.adopted {
            if !procs::pid_alive(p) {
                self.adopted = None;
                self.state = "off";
            }
        }
        if !self.last_error.is_empty() && self.running() && self.audio().0 {
            self.last_error.clear();
        }
        if self.wanted
            && room_up
            && !self.running()
            && self.state == "failed"
            && self.retry_at.is_some_and(|t| Instant::now() >= t)
        {
            self.start(sock, false);
        }
        // Voice follows the room: start it when a room is up, drop it when the room is gone.
        if self.wanted && room_up && !self.running() && self.state == "off" {
            self.start(sock, false);
        }
        if !room_up && self.running() && self.child.is_some() {
            // Voice exits by itself (code 5) when the daemon is gone; nothing to do.
        }
    }
}

/// One line for the room menu from a failed voice client's last run: which device it could
/// not open and the cause, without the sound libraries' own chatter (`ALSA lib ...`).
fn explain_exit(code: i32, log: &str) -> String {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("---") && !l.starts_with("ALSA lib"))
        .collect();
    let cause = lines.last().copied().unwrap_or("no message");
    let cause = cause.strip_prefix("prim voice: ").unwrap_or(cause);
    let what = if log.contains("output stream") {
        "no usable audio output (speakers)"
    } else if log.contains("input stream") || log.contains("input config") || log.contains("default input") {
        "no usable audio input (microphone)"
    } else if log.contains("default output") {
        "no usable audio output (speakers)"
    } else {
        return format!("exited with {code}: {cause}");
    };
    format!("{what}: {cause}")
}

#[cfg(test)]
mod tests {
    use super::{explain_exit, Voice};

    #[test]
    fn audio_readiness_comes_from_the_running_clients_own_report() {
        let dir = std::env::temp_dir().join(format!("prim-voice-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("voice.audio.json");
        let mut v = Voice::new(false);
        v.audio_status = Some(file.clone());
        assert_eq!(v.audio(), (false, String::new()), "nothing runs");
        v.adopted = Some(std::process::id() as i32);
        v.last_error = "no speakers".into();
        assert_eq!(v.audio(), (false, "no speakers".into()), "started, nothing reported yet");
        let me = std::process::id();
        std::fs::write(&file, format!(r#"{{"pid":{},"open":false,"error":"gone"}}"#, me + 1)).unwrap();
        assert_eq!(v.audio().0, false, "another process's file does not count");
        std::fs::write(&file, format!(r#"{{"pid":{me},"open":false,"error":"gone"}}"#)).unwrap();
        assert_eq!(v.audio(), (false, "gone".into()));
        std::fs::write(&file, format!(r#"{{"pid":{me},"open":true,"error":""}}"#)).unwrap();
        assert_eq!(v.audio(), (true, String::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_device_is_named_without_alsa_chatter() {
        let log = "--- t ---\nALSA lib dlmisc.c:339:(x) Cannot open shared library libasound_module_pcm_pipewire.so\n\
Error: opening the output stream (48 kHz stereo f32)\n\nCaused by:\n    ALSA function 'snd_pcm_open' failed with error 'No such device or address (6)'\n";
        assert_eq!(
            explain_exit(1, log),
            "no usable audio output (speakers): ALSA function 'snd_pcm_open' failed with error 'No such device or address (6)'"
        );
        let mic = "Error: input config\n\nCaused by:\n    no default input device\n";
        assert!(explain_exit(1, mic).starts_with("no usable audio input (microphone): "));
        // The client's own one-line form of the same failure.
        let one = "prim voice: opening the output stream (48 kHz stereo f32): ALSA function 'snd_pcm_open' failed\n";
        assert_eq!(
            explain_exit(1, one),
            "no usable audio output (speakers): opening the output stream (48 kHz stereo f32): ALSA function 'snd_pcm_open' failed"
        );
        assert_eq!(explain_exit(2, "usage: prim voice\n"), "exited with 2: usage: prim voice");
    }
}
