//! A `prim voice` process holds a small constant number of PulseAudio-protocol connections however
//! often devices are listed, picked or streams reopened, and releases all of them when it exits.
//!
//! The server is a private PulseAudio started in a temporary directory and addressed only through
//! `PULSE_SERVER`; no desktop sound server is ever touched. The audio work runs in a child process
//! (this test binary re-executed), so the server's client count can be read while it is alive, then
//! again after it has exited.
//!
//! Needs `pulseaudio` and `pactl` on PATH (the nix dev shell has them); without them the test fails
//! loudly rather than skipping, so CI cannot pass without having measured.

#![cfg(all(feature = "device", target_os = "linux"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const CHILD_ENV: &str = "PRIM_TEST_PULSE_CHILD_CYCLES";
const RESTART_ENV: &str = "PRIM_TEST_PULSE_CHILD_RESTART";
const RESTART_TEST: &str = "lists_again_after_the_sound_server_restarts";
const TEST_NAME: &str = "connections_stay_bounded_and_are_released_on_exit";

/// The private server. Dropping it kills and reaps it, also when an assertion failed.
struct Server {
    child: Child,
    dir: PathBuf,
    url: String,
}

impl Server {
    fn start() -> Server {
        let dir = std::env::temp_dir().join(format!("prim-pulse-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("unix:{}", dir.join("pulse.sock").display());
        let child = Self::spawn(&dir);
        let mut s = Server { child, dir, url };
        s.wait_up();
        s
    }

    fn spawn(dir: &PathBuf) -> Child {
        let sock = dir.join("pulse.sock");
        Command::new("pulseaudio")
            .args(["-n", "--daemonize=no", "--exit-idle-time=-1", "--use-pid-file=no", "--log-target=stderr"])
            .arg("--load=module-null-sink")
            .arg(format!("--load=module-native-protocol-unix socket={} auth-anonymous=1", sock.display()))
            .env("XDG_RUNTIME_DIR", dir)
            .env("HOME", dir)
            .env("PULSE_RUNTIME_PATH", dir)
            .env("PULSE_STATE_PATH", dir)
            .env("PULSE_CONFIG_PATH", dir)
            .env_remove("PULSE_SERVER")
            // Never register on a desktop's message bus (it would fight the real server for its name).
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.join("server.log")).unwrap())
            .spawn()
            .expect("start a private pulseaudio (is it on PATH?)")
    }

    fn wait_up(&mut self) {
        let t = Instant::now();
        while self.try_count().is_none() {
            if let Ok(Some(st)) = self.child.try_wait() {
                panic!("the private pulseaudio exited ({st}): {}", std::fs::read_to_string(self.dir.join("server.log")).unwrap_or_default());
            }
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "the private pulseaudio did not come up: {}",
                std::fs::read_to_string(self.dir.join("server.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Stop the server and start a new one on the same socket (every client is cut off).
    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.child = Self::spawn(&self.dir);
        self.wait_up();
    }

    fn try_count(&self) -> Option<usize> {
        let out = Command::new("pactl")
            .args(["--server", &self.url, "list", "short", "clients"])
            .env_remove("PULSE_SERVER")
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.trim().is_empty()).count())
    }

    /// Clients now, counting the `pactl` that asks (the same one at every reading).
    fn count(&self) -> usize {
        self.try_count().expect("pactl could not list the clients")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The audio child. Dropping it kills and reaps it.
struct Kid(Child);

impl Drop for Kid {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What a long-running voice process does with the sound server, compressed: list devices (the
/// state writer does it every 2 s), pick the default and named devices, and open and close streams
/// (a device switch or a mute does).
fn child_body(cycles: usize) {
    use cpal::traits::{DeviceTrait, StreamTrait};
    use prim_voice::audio::dev;
    for _ in 0..cycles {
        let l = dev::list().expect("list");
        assert!(!l.outputs.is_empty(), "the null sink is listed");
        let (inp, _) = dev::pick(true, &l.inputs.first().cloned()).expect("pick input");
        let (out, _) = dev::pick(false, &l.outputs.first().cloned()).expect("pick output");
        let cin = inp.default_input_config().expect("input config");
        let sin = inp
            .build_input_stream(cin.into(), |_: &[f32], _: &cpal::InputCallbackInfo| {}, |_| {}, None)
            .expect("input stream");
        let cfg = cpal::StreamConfig { channels: 2, sample_rate: 48_000, buffer_size: cpal::BufferSize::Default };
        let sout = out
            .build_output_stream(cfg, |d: &mut [f32], _: &cpal::OutputCallbackInfo| d.fill(0.0), |_| {}, None)
            .expect("output stream");
        sin.play().unwrap();
        sout.play().unwrap();
        drop((sin, sout));
    }
    // The state writer lists the devices every 2 s for as long as the process lives.
    for _ in 0..200 {
        dev::list().expect("list");
    }
    println!("READY");
    // Stay alive, holding whatever the process holds, until the parent closes our stdin.
    let mut sink = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut sink);
}

#[test]
fn connections_stay_bounded_and_are_released_on_exit() {
    if let Ok(n) = std::env::var(CHILD_ENV) {
        child_body(n.parse().unwrap());
        return;
    }
    let server = Server::start();
    let baseline = server.count();
    let mut ready_counts = Vec::new();
    for cycles in [2usize, 12] {
        let mut kid = Kid(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
                .env(CHILD_ENV, cycles.to_string())
                .env("PULSE_SERVER", &server.url)
                .env("PRIM_AUDIO_HOST", "pulse")
                .env("XDG_RUNTIME_DIR", &server.dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        );
        let mut lines = BufReader::new(kid.0.stdout.take().unwrap()).lines();
        let t = Instant::now();
        loop {
            let l = lines.next().expect("the audio child ended before it was ready").unwrap();
            if l.trim().ends_with("READY") {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(120), "the audio child never became ready");
        }
        let held = server.count() - baseline;
        eprintln!("after {cycles} cycles the process holds {held} connection(s)");
        ready_counts.push(held);
        drop(kid.0.stdin.take()); // EOF: the child exits normally
        let status = kid.0.wait().unwrap();
        assert!(status.success(), "the audio child failed: {status}");
        // All of them are released when the process exits.
        let t = Instant::now();
        while server.count() != baseline && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(server.count(), baseline, "connections outlive the process that opened them");
    }
    for held in &ready_counts {
        assert!(*held <= 3, "a process holds a small constant number of connections, not {held} (counts per run: {ready_counts:?})");
    }
}

/// The one shared connection is replaced when the sound server restarts (pipewire-pulse is restarted
/// by a desktop session more often than a voice process is).
#[test]
fn lists_again_after_the_sound_server_restarts() {
    if std::env::var(RESTART_ENV).is_ok() {
        use prim_voice::audio::dev;
        let before = dev::list().expect("list before");
        assert!(!before.outputs.is_empty());
        println!("READY");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        // The first listing after the restart may meet the dead connection; one more must not.
        let _ = dev::list();
        let after = dev::list().expect("list after the restart");
        assert!(!after.outputs.is_empty());
        println!("RELISTED");
        return;
    }
    let mut server = Server::start();
    let mut kid = Kid(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", RESTART_TEST, "--nocapture", "--test-threads=1"])
            .env(RESTART_ENV, "1")
            .env("PULSE_SERVER", &server.url)
            .env("PRIM_AUDIO_HOST", "pulse")
            .env("XDG_RUNTIME_DIR", &server.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut out = BufReader::new(kid.0.stdout.take().unwrap());
    let mut wait_for = |what: &str| {
        let mut l = String::new();
        loop {
            l.clear();
            assert!(out.read_line(&mut l).unwrap() > 0, "the audio child ended before {what}");
            if l.trim().ends_with(what) {
                return;
            }
        }
    };
    wait_for("READY");
    server.restart();
    kid.0.stdin.as_mut().unwrap().write_all(b"go\n").unwrap();
    wait_for("RELISTED");
    drop(kid.0.stdin.take());
    assert!(kid.0.wait().unwrap().success());
}
