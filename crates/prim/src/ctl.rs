//! `prim ctl <subcommand>`: a thin client of the daemon's local socket.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use prim_room::local::{self, b64, unb64, Client, Event, ReplyJson, Request, UpdateJson};

use crate::Args;

const HELP: &str = "\
prim ctl [--socket PATH] [--expect-pid PID] <subcommand>

  --expect-pid PID: connect only if the server is that process (checked on the connection
  used); for commands that stop something this program started and checked.

  status [--json]                      room, members, per-peer route (path, datagram size)
  invite [--expiry 1h]                 print an invite token
  grant member KEY [--expiry 1h]
  grant keyholder|inviter KEY --experimental-delegation   (delegated authority is unfinished: docs/room/CONTRACTS.md, section Known gaps (delegation))
  revoke KEY | retire KEY [--keep-all]
  close | reopen | leave
  write SCOPE NAME VALUE [--live] [--persistent]   scope: member or room
  sub PATTERN [--count N] [--timeout SECS]         print updates
  send TO CHANNEL TEXT [--reliable]                TO: all, coordinator or a member key
  listen CHANNEL [--count N] [--timeout SECS]      register the channel, print messages
  chat send TEXT...                    post a line to the room chat (channel 100; see docs/room/WINDOW.md)
  shutdown                             stop the room daemon (saves state; same as the supervisor's quit)
  session [status|ensure|create [NAME]|join TOKEN|resume ROOM|leave|cancel|voice on|off|mic on|off|deafen on|off|show|hide|quit]
                                       (create/join/resume: other --flags go to `prim room`, e.g. --relay=none)
                                       the session supervisor (`prim session`); the Godot menu's actions
  chat tail [--count N] [--timeout SECS]  print chat lines as they arrive (nothing from before you started)
  voice level [--once] [--json]        live microphone meter until Ctrl-C (RMS and peak in dBFS, also
                                       while muted); --once prints one reading; absent when no
                                       microphone stream is open (exit 1 with --once)
  voice test [--seconds N] [--cancel]  record N seconds (default 4, at most 10) from the microphone,
                                       then play it back through the speakers; nothing goes to the room
  voice mute|unmute|deafen|undeafen|tray-live|no-tray|status
                                       change or read the running voice client without restarting it;
                                       prints its own report as JSON (mic, muted, deaf, listening,
                                       tray_live, incarnation, voice_running, tracking_held). Fails
                                       with: voice not running, or: no ack, instead of remembering
";

/// `--expect-pid PID`: talk only to the process with that pid (the one the caller started and
/// checked); a different server that took the endpoint since is refused before a byte is sent.
static EXPECT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();

/// The `--expect-pid` given to this invocation, parsed once before dispatch; every connection
/// any subcommand makes (room, session, chat, voice) is bound to it.
fn expected() -> Option<u32> {
    EXPECT.get().copied().flatten()
}

/// A session client bound to `--expect-pid` if one was given.
fn session_client(socket: &std::path::Path) -> prim_client::session::SessionClient {
    let mut sc = prim_client::session::SessionClient::new(socket);
    sc.expect_pid = expected();
    sc
}

/// A room-daemon connection bound to `--expect-pid` if one was given.
async fn room_client(socket: &std::path::Path) -> std::io::Result<Client> {
    match expected() {
        Some(pid) => Client::connect_expecting(socket, pid).await,
        None => Client::connect(socket).await,
    }
}

/// A local transport bound to `--expect-pid` if one was given.
fn transport(socket: &std::path::Path) -> prim_client::transport::LocalTransport {
    let t = prim_client::transport::LocalTransport::new(socket);
    match expected() {
        Some(pid) => t.expecting(pid),
        None => t,
    }
}

fn expect_pid(args: &Args) -> Result<Option<u32>> {
    args.value("expect-pid")
        .map(|v| v.trim().parse::<u32>().with_context(|| format!("--expect-pid needs a process id, got {v:?}")))
        .transpose()
}

/// Delegated authority (keyholder and inviter grants) has known gaps, so the CLI refuses it
/// unless asked explicitly. This gates the user-facing command only: the room rules and the
/// local socket still interpret and accept such records exactly as before.
fn check_delegation(args: &Args) -> Result<()> {
    let p = &args.positional;
    let delegating = p.first().map(String::as_str) == Some("grant")
        && matches!(p.get(1).map(String::as_str), Some("keyholder" | "inviter"));
    if delegating && !args.has("experimental-delegation") {
        anyhow::bail!(
            "delegated authority (keyholder/inviter grants) has known gaps; see docs/room/CONTRACTS.md, \"Known gaps (delegation)\". Re-run with --experimental-delegation to proceed anyway"
        );
    }
    Ok(())
}

pub async fn run(args: Vec<String>) -> Result<ExitCode> {
    let args = Args::parse(args, &["socket", "expiry", "count", "timeout", "seconds", "expect-pid"])?;
    if args.has("help") || args.positional.is_empty() {
        eprint!("{HELP}");
        return Ok(ExitCode::from(2));
    }
    let socket = args
        .value("socket")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("PRIM_SOCKET").map(PathBuf::from))
        .unwrap_or_else(local::default_socket_path);
    let expect_pid = expect_pid(&args)?;
    let _ = EXPECT.set(expect_pid);
    if args.positional[0] == "voice" {
        return voice(&socket, &args).await;
    }
    if args.positional[0] == "chat" {
        return chat(&socket, &args);
    }
    if args.positional[0] == "session" {
        return session(&socket, &args, expect_pid);
    }
    check_delegation(&args)?;
    let mut c = room_client(&socket)
        .await
        .with_context(|| format!("connecting to {}", socket.display()))?;
    let p = &args.positional;
    let arg = |i: usize, what: &str| -> Result<String> {
        p.get(i).cloned().with_context(|| format!("missing {what}"))
    };
    match p[0].as_str() {
        "status" => {
            let r = c.call(|req| Request::Status { req }).await?;
            match r {
                ReplyJson::Status { status } => {
                    if args.has("json") {
                        println!("{}", serde_json::to_string_pretty(&status)?);
                    } else {
                        print_status(&status);
                    }
                    Ok(ExitCode::SUCCESS)
                }
                other => reply_result(other),
            }
        }
        "invite" => {
            let expiry_in_ms = expiry(&args)?;
            let r = c
                .call(|req| Request::CreateInvite {
                    req,
                    expiry_in_ms,
                    relays: vec![],
                })
                .await?;
            match r {
                ReplyJson::Invite { token } => {
                    println!("{token}");
                    Ok(ExitCode::SUCCESS)
                }
                other => reply_result(other),
            }
        }
        "grant" => {
            let kind = arg(1, "kind (keyholder, inviter, member)")?;
            let subject = arg(2, "member key")?;
            let expiry_in_ms = expiry(&args)?;
            let r = c
                .call(|req| Request::Grant {
                    req,
                    kind,
                    subject,
                    expiry_in_ms,
                })
                .await?;
            reply_result(r)
        }
        "revoke" => {
            let subject = arg(1, "member key")?;
            reply_result(c.call(|req| Request::Revoke { req, subject }).await?)
        }
        "retire" => {
            let subject = arg(1, "member key")?;
            let keep_all = args.has("keep-all");
            reply_result(
                c.call(|req| Request::Retire {
                    req,
                    subject,
                    keep_all,
                })
                .await?,
            )
        }
        "close" => reply_result(c.call(|req| Request::Close { req }).await?),
        "reopen" => reply_result(c.call(|req| Request::Reopen { req }).await?),
        "leave" => reply_result(c.call(|req| Request::Leave { req }).await?),
        "shutdown" => reply_result(c.call(|req| Request::Shutdown { req }).await?),
        "write" => {
            let scope = arg(1, "scope")?;
            let name = arg(2, "name")?;
            let value = arg(3, "value")?;
            let (live, persistent) = (args.has("live"), args.has("persistent"));
            reply_result(
                c.call(|req| Request::Write {
                    req,
                    scope,
                    name,
                    live,
                    persistent,
                    value: b64(value.as_bytes()),
                })
                .await?,
            )
        }
        "sub" => {
            let pattern = arg(1, "pattern")?;
            let r = c
                .call(|req| Request::Subscribe {
                    req,
                    sub: 1,
                    pattern,
                })
                .await?;
            if !matches!(r, ReplyJson::Ok) {
                return reply_result(r);
            }
            let want = count(&args)?;
            let mut seen = 0usize;
            stream(&mut c, &args, |ev| {
                if let Event::Updates { updates, .. } = ev {
                    for u in updates {
                        print_update(u);
                        if matches!(u, UpdateJson::Value { .. }) {
                            seen += 1;
                        }
                    }
                }
                want.is_some_and(|n| seen >= n)
            })
            .await?;
            Ok(if want.is_some_and(|n| seen < n) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
        "send" => {
            let to = arg(1, "target")?;
            let channel: u16 = arg(2, "channel")?.parse().context("channel")?;
            let text = arg(3, "text")?;
            let reliable = args.has("reliable");
            let r = c
                .call(|req| Request::Send {
                    req,
                    to,
                    channel,
                    reliable,
                    payload: b64(text.as_bytes()),
                })
                .await?;
            let (msg_id, targets) = match r {
                ReplyJson::Sending { msg_id, targets } => (msg_id, targets),
                other => return reply_result(other),
            };
            let mut pending = targets.len();
            let mut ok = true;
            let timeout = Duration::from_secs(
                args.value("timeout")
                    .map(str::parse)
                    .transpose()?
                    .unwrap_or(10),
            );
            let _ = tokio::time::timeout(timeout, async {
                while pending > 0 {
                    match c.next_event().await {
                        Ok(Some(Event::MessageResult {
                            msg_id: id,
                            to,
                            status,
                        })) if id == msg_id => {
                            println!("result to={to} status={status}");
                            ok &= status == "delivered";
                            pending -= 1;
                        }
                        Ok(Some(_)) => {}
                        _ => break,
                    }
                }
            })
            .await;
            Ok(if ok && pending == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        "dgram" => {
            // prim ctl dgram <to> <channel> <size> [--count N] [--max-age ms]
            let to = arg(1, "target")?;
            let channel: u16 = arg(2, "channel")?.parse().context("channel")?;
            let size: usize = arg(3, "size")?.parse().context("size")?;
            let n = count(&args)?.unwrap_or(1);
            let max_age_ms: u32 = args
                .value("max-age")
                .map(str::parse)
                .transpose()?
                .unwrap_or(2_000);
            for i in 0..n {
                let mut body = format!("dgram-{i}-").into_bytes();
                body.resize(size.max(body.len()), b'.');
                c.send(&Request::SendDatagram {
                    to: to.clone(),
                    channel,
                    payload: b64(&body),
                    max_age_ms,
                })
                .await?;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            println!("sent {n} datagrams of {size} B");
            Ok(ExitCode::SUCCESS)
        }
        "listen" => {
            let channel: u16 = arg(1, "channel")?.parse().context("channel")?;
            let r = c
                .call(|req| Request::RegisterChannel { req, channel })
                .await?;
            if !matches!(r, ReplyJson::Ok) {
                return reply_result(r);
            }
            let want = count(&args)?;
            let mut seen = 0usize;
            stream(&mut c, &args, |ev| {
                if let Event::Datagram {
                    from,
                    channel: ch,
                    payload,
                    age_ms,
                } = ev
                {
                    if *ch == channel {
                        println!(
                            "datagram from={from} channel={ch} bytes={} age_ms={age_ms}",
                            unb64(payload).map(|p| p.len()).unwrap_or(0)
                        );
                        seen += 1;
                    }
                }
                if let Event::Message {
                    from,
                    channel: ch,
                    payload,
                } = ev
                {
                    if *ch == channel {
                        println!(
                            "message from={from} channel={ch} text={}",
                            String::from_utf8_lossy(&unb64(payload).unwrap_or_default())
                        );
                        seen += 1;
                    }
                }
                want.is_some_and(|n| seen >= n)
            })
            .await?;
            Ok(if want.is_some_and(|n| seen < n) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
        other => bail!("unknown subcommand {other:?}; try --help"),
    }
}

fn count(args: &Args) -> Result<Option<usize>> {
    args.value("count")
        .map(str::parse)
        .transpose()
        .context("--count")
}

/// Read events until `f` returns true, the timeout passes, or the socket closes.
async fn stream(c: &mut Client, args: &Args, mut f: impl FnMut(&Event) -> bool) -> Result<()> {
    let timeout = args.value("timeout").map(str::parse::<u64>).transpose()?;
    let run = async {
        while let Some(ev) = c.next_event().await? {
            if f(&ev) {
                break;
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    match timeout {
        Some(s) => {
            let _ = tokio::time::timeout(Duration::from_secs(s), run).await;
            Ok(())
        }
        None => run.await,
    }
}

fn expiry(args: &Args) -> Result<u64> {
    match args.value("expiry") {
        None => Ok(0),
        Some(s) => parse_duration_ms(s),
    }
}

fn parse_duration_ms(s: &str) -> Result<u64> {
    let (num, unit) = s.split_at(s.len().saturating_sub(1));
    let n: u64 = num.parse().with_context(|| format!("bad duration {s:?}"))?;
    let mult = match unit {
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => bail!("bad duration {s:?} (use s, m, h or d)"),
    };
    Ok(n * mult)
}

/// What a `prim ctl voice <sub>` word asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum VoiceOp {
    Status,
    /// `level`: the meter (flags `--once`, `--json` are read by the caller).
    Level,
    /// `test`: the loopback test (flags `--seconds`, `--cancel`).
    Test,
    Control {
        mic: Option<bool>,
        deaf: Option<bool>,
        tray_live: Option<bool>,
    },
}

/// `mute`, `unmute`, `deafen`, `undeafen`, `tray-live`, `no-tray`, `status`. `mic: true` is a
/// live microphone.
pub fn parse_voice_op(p: &[String]) -> Result<VoiceOp, String> {
    let ctl = |mic, deaf, tray_live| VoiceOp::Control {
        mic,
        deaf,
        tray_live,
    };
    if p.len() > 2 {
        return Err(format!("voice: unexpected {:?}", p[2]));
    }
    match p.get(1).map(String::as_str) {
        Some("status") => Ok(VoiceOp::Status),
        Some("level") => Ok(VoiceOp::Level),
        Some("test") => Ok(VoiceOp::Test),
        Some("mute") => Ok(ctl(Some(false), None, None)),
        Some("unmute") => Ok(ctl(Some(true), None, None)),
        Some("deafen") => Ok(ctl(None, Some(true), None)),
        Some("undeafen") => Ok(ctl(None, Some(false), None)),
        Some("tray-live") => Ok(ctl(None, None, Some(true))),
        Some("no-tray") => Ok(ctl(None, None, Some(false))),
        Some(other) => Err(format!(
            "voice: unknown subcommand {other:?} (mute, unmute, deafen, undeafen, tray-live, no-tray, status, level, test)"
        )),
        None => Err("voice: missing subcommand (mute, unmute, deafen, undeafen, tray-live, no-tray, status, level, test)".into()),
    }
}

async fn voice(socket: &std::path::Path, args: &Args) -> Result<ExitCode> {
    if args.positional.get(1).is_some_and(|w| AUDIO_WORDS.contains(&w.as_str())) {
        return Ok(voice_audio(socket, args));
    }
    let op = match parse_voice_op(&args.positional) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("prim ctl: {e}");
            return Ok(ExitCode::from(2));
        }
    };
    match op {
        VoiceOp::Level => return voice_level(socket, args).await,
        VoiceOp::Test => return voice_test(socket, args),
        _ => {}
    }
    // Mic and deafen have one write path: the session that supervises voice (it remembers
    // what is wanted and re-applies it when voice is replaced). With no session answering,
    // the request goes straight to the voice client as before.
    let op = match op {
        VoiceOp::Control { mic, deaf, tray_live } if mic.is_some() || deaf.is_some() => {
            let session = session_client(socket);
            if session.alive() {
                use prim_client::session::SessionRequest;
                for req in mic
                    .map(|on| SessionRequest::SetMic { on })
                    .into_iter()
                    .chain(deaf.map(|on| SessionRequest::SetDeafen { on }))
                {
                    if let Err(e) = session.call(&req) {
                        eprintln!("prim ctl: the session did not take it: {e}");
                        return Ok(ExitCode::FAILURE);
                    }
                }
                // What is left (a tray flag) or, with nothing left, a question.
                VoiceOp::Control { mic: None, deaf: None, tray_live }
            } else {
                VoiceOp::Control { mic, deaf, tray_live }
            }
        }
        other => other,
    };
    let mut c = room_client(socket)
        .await
        .with_context(|| format!("connecting to {}", socket.display()))?;
    let r = c
        .call(|req| match op {
            VoiceOp::Status => Request::VoiceStatus { req },
            VoiceOp::Level | VoiceOp::Test => unreachable!("handled above"),
            VoiceOp::Control {
                mic,
                deaf,
                tray_live,
            } => Request::VoiceControl {
                req,
                mic,
                deaf,
                tray_live,
            },
        })
        .await?;
    match r {
        ReplyJson::Voice { voice } => {
            println!("{}", serde_json::to_string(&voice)?);
            Ok(ExitCode::SUCCESS)
        }
        ReplyJson::Error { code } => {
            eprintln!(
                "prim ctl: {}",
                match code.as_str() {
                    "voice_not_running" => "voice not running",
                    "voice_reconnecting" => "voice is reconnecting; retry in a moment (do not restart it)",
                    "voice_no_ack" => "voice did not acknowledge (no ack)",
                    other => other,
                }
            );
            Ok(ExitCode::FAILURE)
        }
        other => reply_result(other),
    }
}

/// The words that choose devices and volumes (through the session).
const AUDIO_WORDS: &[&str] = &["devices", "input", "output", "volume", "person-volume"];

/// Percent word to a slider position (0..=200).
fn parse_percent(s: &str) -> Result<u32, String> {
    let v: u32 = s.trim_end_matches('%').parse().map_err(|_| format!("{s:?} is not a number from 0 to {}", prim_client::audiostate::MAX_PERCENT))?;
    if v > prim_client::audiostate::MAX_PERCENT {
        return Err(format!("{v} is above the top of the slider ({})", prim_client::audiostate::MAX_PERCENT));
    }
    Ok(v)
}

/// `prim ctl voice devices | input ID|default | output ID|default | volume N | person-volume KEY N`
/// (N is the slider position, 0..=200: 100 is unity, 0 is off). Each goes through the session.
fn voice_audio(socket: &std::path::Path, args: &Args) -> ExitCode {
    use prim_client::session::{SessionClient, SessionRequest};
    let p = &args.positional;
    let word = p[1].as_str();
    let req = match (word, p.len()) {
        ("devices", 2) => None,
        ("input" | "output", 3) => Some(SessionRequest::VoiceSetting {
            what: word.to_string(),
            id: if p[2] == "default" { None } else { Some(p[2].clone()) },
            key: None,
            cdb: None,
        }),
        ("volume", 3) => match parse_percent(&p[2]) {
            Ok(v) => Some(SessionRequest::VoiceSetting {
                what: "voice_gain".into(),
                id: None,
                key: None,
                cdb: Some(prim_client::audiostate::percent_to_cdb(v)),
            }),
            Err(e) => {
                eprintln!("prim ctl: voice volume: {e}");
                return ExitCode::from(2);
            }
        },
        ("person-volume", 4) => match parse_percent(&p[3]) {
            Ok(v) => Some(SessionRequest::VoiceSetting {
                what: "person_gain".into(),
                id: None,
                key: Some(p[2].clone()),
                cdb: Some(prim_client::audiostate::percent_to_cdb(v)),
            }),
            Err(e) => {
                eprintln!("prim ctl: voice person-volume: {e}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("prim ctl: usage: voice devices | input ID|default | output ID|default | volume 0-200 | person-volume KEY 0-200");
            return ExitCode::from(2);
        }
    };
    let session = session_client(socket);
    if !session.alive() {
        eprintln!("prim ctl: no session on {} (start one: `prim session`)", socket.display());
        return ExitCode::FAILURE;
    }
    let st = match session.call(&req.unwrap_or(SessionRequest::Status)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("prim ctl: the session did not take it: {e}");
            return ExitCode::FAILURE;
        }
    };
    let Some(a) = st.voice.audio else {
        eprintln!("prim ctl: voice has not published its devices (is it running?)");
        return ExitCode::FAILURE;
    };
    if args.has("json") {
        println!("{}", serde_json::to_string(&a).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    let sel = |list: &[prim_client::audiostate::AudioDevice], c: &prim_client::audiostate::AudioChoice, what: &str| {
        println!("{what}: {} (using: {})", c.selected.as_deref().unwrap_or("system default"), if c.active.is_empty() { "-" } else { &c.active });
        for d in list {
            let mark = if c.selected.as_deref() == Some(d.id.as_str()) { "*" } else { " " };
            println!("  {mark} {}  {}{}", d.id, d.name, if d.default { "  (system default)" } else { "" });
        }
    };
    sel(&a.inputs, &a.input, "microphone");
    sel(&a.outputs, &a.output, "speakers");
    println!("voice volume: {}%", prim_client::audiostate::cdb_to_percent(a.voice_cdb));
    for (k, c) in &a.people {
        println!("person {k}: {}%", prim_client::audiostate::cdb_to_percent(*c));
    }
    if !a.notice.is_empty() {
        println!("notice: {}", a.notice);
    }
    ExitCode::SUCCESS
}

/// A meter line: a bar over -60..0 dBFS, then the numbers.
fn meter_line(rms_db: f32, peak_db: f32) -> String {
    const W: usize = 40;
    let fill = (((rms_db + 60.0) / 60.0).clamp(0.0, 1.0) * W as f32).round() as usize;
    let pk = (((peak_db + 60.0) / 60.0).clamp(0.0, 1.0) * (W - 1) as f32).round() as usize;
    let mut bar: Vec<char> = (0..W).map(|i| if i < fill { '#' } else { '.' }).collect();
    bar[pk] = '|';
    format!("[{}] rms {:6.1} dBFS  peak {:6.1} dBFS", bar.iter().collect::<String>(), rms_db, peak_db)
}

/// `prim ctl voice level`: hold a monitor lease on the session (renewed every second; the
/// lease lapses by itself if this process dies) and print the voice-owned levels file at 20 Hz.
/// The file counts only while it is fresh (`prim_client::levels`): the one rule for both modes.
async fn voice_level(socket: &std::path::Path, args: &Args) -> Result<ExitCode> {
    use prim_client::session::{SessionClient, SessionRequest};
    let (once, json) = (args.has("once"), args.has("json"));
    let session = session_client(socket);
    if !session.alive() {
        eprintln!("prim ctl: no session on {} (start one: `prim session`)", socket.display());
        return Ok(ExitCode::FAILURE);
    }
    let path = prim_client::paths::voice_levels(socket);
    let who = format!("ctl-level-{}", std::process::id());
    let lease = |on| session.call(&SessionRequest::VoiceMonitor { on, who: who.clone() });
    if let Err(e) = lease(true) {
        eprintln!("prim ctl: the session did not take it: {e}");
        return Ok(ExitCode::FAILURE);
    }
    let started = std::time::Instant::now();
    let mut last_lease = started;
    let mut first_present: Option<std::time::Instant> = None;
    let mut last_present = started;
    let mut last_seq = None;
    let mut absent_shown = false;
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    let code = loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break ExitCode::SUCCESS,
            _ = tick.tick() => {}
        }
        if last_lease.elapsed() >= Duration::from_secs(1) {
            let _ = lease(true);
            last_lease = std::time::Instant::now();
        }
        let r = prim_client::levels::read(&path).filter(|r| r.present);
        let now = std::time::Instant::now();
        match r {
            Some(r) => {
                first_present.get_or_insert(now);
                last_present = now;
                absent_shown = false;
                // A stream that just opened reads low for its first few windows (the device is
                // still filling): `--once` takes the first reading 0.4 s after the first one.
                if once {
                    if first_present.is_some_and(|t| t.elapsed() >= Duration::from_millis(400)) {
                        if json {
                            println!("{{\"present\":true,\"rms_db\":{:.1},\"peak_db\":{:.1}}}", r.rms_db(), r.peak_db());
                        } else {
                            println!("{}", meter_line(r.rms_db(), r.peak_db()));
                        }
                        break ExitCode::SUCCESS;
                    }
                } else if last_seq != Some(r.seq) {
                    last_seq = Some(r.seq);
                    if json {
                        println!("{{\"present\":true,\"rms_db\":{:.1},\"peak_db\":{:.1}}}", r.rms_db(), r.peak_db());
                    } else {
                        use std::io::Write;
                        print!("\r{}", meter_line(r.rms_db(), r.peak_db()));
                        let _ = std::io::stdout().flush();
                    }
                }
            }
            None => {
                // Never present for 2.5 s from the start, or gone for 1 s since: no stream.
                let gone = match first_present {
                    None => started.elapsed() > Duration::from_millis(2500),
                    Some(_) => now.duration_since(last_present) > Duration::from_millis(1000),
                };
                if once && gone {
                    if json {
                        println!("{{\"present\":false}}");
                    } else {
                        eprintln!("prim ctl: no microphone stream is open (no level)");
                    }
                    break ExitCode::FAILURE;
                }
                if !once && gone && !absent_shown {
                    if json {
                        println!("{{\"present\":false}}");
                    } else {
                        eprintln!("\nprim ctl: no microphone stream is open (waiting; Ctrl-C to stop)");
                    }
                    absent_shown = true;
                    last_seq = None;
                }
            }
        }
    };
    let _ = lease(false);
    if !json && !once {
        println!();
    }
    Ok(code)
}

/// What one look at the loopback state means for `voice test`.
#[derive(Debug, PartialEq, Eq)]
pub enum TestStep {
    Wait,
    /// Played back to its end: the only success.
    Done,
    /// It ended without playing to the end (cancelled from elsewhere, or the requester was lost).
    Cancelled,
    Failed(String),
}

/// `seen`: this process has seen the test recording or playing since it asked.
pub fn test_step(state: &str, seen: bool, reason: &str) -> TestStep {
    match state {
        "failed" => TestStep::Failed(reason.to_string()),
        "done" if seen => TestStep::Done,
        "idle" if seen => TestStep::Cancelled,
        // "unknown" (voice's report is stale), a "done" left from an earlier test before ours
        // began, or "idle" before it began: keep looking.
        _ => TestStep::Wait,
    }
}

/// `prim ctl voice test [--seconds N] [--cancel]`: start the loopback test and follow it to
/// its end. Exit 0 only when the playback finished; 1 when it was refused, cancelled or failed.
fn voice_test(socket: &std::path::Path, args: &Args) -> Result<ExitCode> {
    use prim_client::session::{SessionClient, SessionRequest};
    let session = session_client(socket);
    if !session.alive() {
        eprintln!("prim ctl: no session on {} (start one: `prim session`)", socket.display());
        return Ok(ExitCode::FAILURE);
    }
    let seconds: u8 = match args.value("seconds") {
        None => 0,
        Some(v) => match v.parse::<u8>() {
            Ok(n) if (1..=10).contains(&n) => n,
            _ => {
                eprintln!("prim ctl: --seconds takes 1 to 10");
                return Ok(ExitCode::from(2));
            }
        },
    };
    if args.has("cancel") {
        return match session.call(&SessionRequest::VoiceTest { seconds: 0, cancel: true, renew: false }) {
            Ok(_) => {
                println!("cancelled");
                Ok(ExitCode::SUCCESS)
            }
            Err(e) => {
                eprintln!("prim ctl: {e}");
                Ok(ExitCode::FAILURE)
            }
        };
    }
    let mut st = match session.call(&SessionRequest::VoiceTest { seconds, cancel: false, renew: false }) {
        Ok(st) => st,
        Err(e) => {
            eprintln!("prim ctl: the test was not started: {e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    let begun = std::time::Instant::now();
    let deadline = Duration::from_secs(u64::from(if seconds == 0 { 4 } else { seconds }) * 2 + 15);
    let mut seen = false;
    let mut last = String::new();
    let mut polls = 0u32;
    loop {
        let lb = st.voice.loopback.clone();
        let line = match lb.state.as_str() {
            "recording" => {
                seen = true;
                format!("recording {:.1}/{:.1} s (speak now)", lb.t, lb.of)
            }
            "playing" => {
                seen = true;
                format!("playing back {:.1}/{:.1} s", lb.t, lb.of)
            }
            _ => String::new(),
        };
        if !line.is_empty() && line != last {
            println!("{line}");
            last = line;
        }
        match test_step(&lb.state, seen, &lb.reason) {
            TestStep::Done => {
                println!("done");
                return Ok(ExitCode::SUCCESS);
            }
            TestStep::Cancelled => {
                eprintln!("prim ctl: the loopback test was cancelled before it played back");
                return Ok(ExitCode::FAILURE);
            }
            TestStep::Failed(why) => {
                eprintln!("prim ctl: loopback test failed: {why}");
                return Ok(ExitCode::FAILURE);
            }
            TestStep::Wait => {}
        }
        if begun.elapsed() > deadline {
            eprintln!("prim ctl: the loopback test did not finish in time (voice stopped answering?)");
            return Ok(ExitCode::FAILURE);
        }
        std::thread::sleep(Duration::from_millis(250));
        polls += 1;
        // The recording is held only while this process says it is still here: the test's own
        // lease, not a meter's.
        st = match if polls % 4 == 0 { session.call(&SessionRequest::VoiceTest { seconds: 0, cancel: false, renew: true }) } else { session.call(&SessionRequest::Status) } {
            Ok(st) => st,
            Err(e) => {
                eprintln!("prim ctl: {e}");
                return Ok(ExitCode::FAILURE);
            }
        };
    }
}

fn reply_result(r: ReplyJson) -> Result<ExitCode> {
    match r {
        ReplyJson::Ok => {
            println!("ok");
            Ok(ExitCode::SUCCESS)
        }
        ReplyJson::Error { code } => {
            eprintln!("error: {code}");
            Ok(ExitCode::FAILURE)
        }
        other => {
            println!("{}", serde_json::to_string(&other)?);
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn print_update(u: &UpdateJson) {
    match u {
        UpdateJson::Reset => println!("reset"),
        UpdateJson::Value {
            path,
            writer,
            version,
            class,
            value,
        } => println!(
            "value path={path} writer={} version={}.{}.{} class={class} text={}",
            &writer[..8.min(writer.len())],
            version.generation,
            version.term,
            version.seq,
            String::from_utf8_lossy(&unb64(value).unwrap_or_default())
        ),
        UpdateJson::Removed { path } => println!("removed path={path}"),
        UpdateJson::SnapshotDone => println!("snapshot_done"),
    }
}

fn print_status(s: &local::StatusJson) {
    println!(
        "room {} lifecycle={} generation={}",
        s.room.as_deref().unwrap_or("-"),
        s.lifecycle,
        s.generation
            .map(|g| g.to_string())
            .unwrap_or_else(|| "-".into())
    );
    println!("me {}", s.me);
    println!(
        "name {} join={}{}",
        s.name.as_deref().unwrap_or("-"),
        s.join,
        s.join_refused.as_deref().map(|w| format!(" refused={w}")).unwrap_or_default()
    );
    match &s.coordinator {
        Some(c) => println!("coordinator {} epoch={}.{}", c.holder, c.generation, c.term),
        None => println!("coordinator -"),
    }
    println!(
        "records {} durable_bytes_room={} durable_bytes_mine={}",
        s.records, s.durable_bytes_room, s.durable_bytes_mine
    );
    for m in &s.members {
        println!(
            "member {} keyholder={} inviter={} connected={} online={}",
            m.key, m.keyholder, m.inviter, m.connected, m.online
        );
    }
    for r in &s.routes {
        println!(
            "route peer={} path={} max_datagram_size={} rtt_ms={} outbound={} datagrams_sent={} dropped_age={} dropped_queue={} dropped_transport={} too_large={}",
            r.peer,
            r.path,
            r.max_datagram_size.map(|n| n.to_string()).unwrap_or_else(|| "none".into()),
            r.rtt_ms.map(|n| n.to_string()).unwrap_or_else(|| "-".into()),
            r.outbound,
            r.datagrams_sent,
            r.datagrams_dropped_age,
            r.datagrams_dropped_queue,
            r.datagrams_dropped_transport,
            r.datagrams_too_large,
        );
    }
    if let Some(rt) = &s.rt {
        let holders: Vec<String> = rt
            .holders
            .iter()
            .map(|h| {
                format!(
                    "{}:session={},incarnation={}",
                    h.role, h.session, h.incarnation
                )
            })
            .collect();
        println!(
            "rt holders=[{}] queue_depth={} sent={} datagrams_enqueued={} received={}",
            holders.join(" "),
            rt.queue_depth,
            rt.sent,
            rt.datagrams_enqueued,
            rt.received
        );
        let d = &rt.drops;
        println!(
            "rt stalls={}\nrt drops no_lease={} not_member={} decode={} queue_full={} per_sender={} age={} age_media={} age_media_tolerated={} rate={} stream_rate={} stale_incarnation={} out_age={} wrong_incarnation={} channel_full={} bad_role={} viseme={} pose_replaced={} pose_dropped={}",
            rt.stalls, d.no_lease, d.not_member, d.decode, d.queue_full, d.per_sender, d.age, d.age_media, d.age_media_tolerated, d.rate, d.stream_rate, d.stale_incarnation, d.out_age,
            d.wrong_incarnation, d.channel_full, d.bad_role, d.viseme, d.pose_replaced, d.pose_dropped
        );
        for (name, h) in [
            ("out_hop", &rt.out_hop),
            ("in_queue", &rt.in_queue),
            ("pose_hop", &rt.pose_hop),
        ] {
            println!(
                "rt {name} n={} p50_us={} p99_us={} p999_us={} max_us={}",
                h.count, h.p50_us, h.p99_us, h.p999_us, h.max_us
            );
        }
    }
}

/// `prim ctl chat send|tail`: room chat for scripts and agents. The same channel and
/// message format Godot uses (docs/room/WINDOW.md); the code is `prim_client::room`.
fn chat(socket: &std::path::Path, args: &Args) -> Result<ExitCode> {
    use prim_client::room::{send_chat_once, Handle, RoomOpts};
    let p = &args.positional;
    match p.get(1).map(String::as_str) {
        Some("send") => {
            let text = p[2..].join(" ");
            if text.trim().is_empty() {
                bail!("chat send needs some text");
            }
            let (ok, total, failed) =
                send_chat_once(transport(socket), &text, Duration::from_secs(5))
                    .with_context(|| format!("sending via {}", socket.display()))?;
            for (who, status) in &failed {
                eprintln!("not delivered to {} ({status})", &who[..8.min(who.len())]);
            }
            println!("delivered to {ok} of {total} other members");
            Ok(if failed.is_empty() && ok == total {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Some("tail") => {
            let h = Handle::attach(
                transport(socket),
                RoomOpts {
                    chat: true,
                    ..Default::default()
                },
            );
            h.wait_for(5, "the room daemon", |m| m.attached)
                .map_err(|e| anyhow::anyhow!("{e} at {}", socket.display()))?;
            let want = count(args)?;
            let timeout = args.value("timeout").map(str::parse::<u64>).transpose()?;
            let start = std::time::Instant::now();
            let mut printed = 0usize;
            let mut seen_id = 0u64;
            loop {
                let lines: Vec<_> = {
                    let m = h.lock();
                    if !m.attached {
                        break;
                    }
                    m.chat
                        .iter()
                        .filter(|l| l.id >= seen_id)
                        .map(|l| {
                            (
                                l.id,
                                l.at,
                                l.from.as_ref().map(|k| m.name_of(k)),
                                l.text.clone(),
                            )
                        })
                        .collect()
                };
                for (id, at, who, text) in lines {
                    seen_id = id + 1;
                    match who {
                        Some(w) => {
                            println!("[{}] {w}: {text}", prim_client::chat::clock(at, true));
                            printed += 1;
                        }
                        None => println!("[{}] * {text}", prim_client::chat::clock(at, true)),
                    }
                }
                if want.is_some_and(|n| printed >= n) {
                    return Ok(ExitCode::SUCCESS);
                }
                if timeout.is_some_and(|t| start.elapsed() >= Duration::from_secs(t)) {
                    return Ok(if want.is_some() { ExitCode::FAILURE } else { ExitCode::SUCCESS });
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(ExitCode::FAILURE)
        }
        _ => bail!("chat: use `chat send TEXT` or `chat tail`"),
    }
}

/// `prim ctl session ...`: the supervisor's control socket (`prim_client::session`).
/// Every action the Godot menu has is one of these.
fn session(socket: &std::path::Path, args: &Args, expect_pid: Option<u32>) -> Result<ExitCode> {
    use prim_client::session::{SessionClient, SessionRequest as R};
    let p = &args.positional;
    let mut sc = SessionClient::new(socket);
    sc.expect_pid = expect_pid;
    let onoff = |i: usize| -> Result<bool> {
        match p.get(i).map(String::as_str) {
            Some("on") => Ok(true),
            Some("off") => Ok(false),
            _ => bail!("session: say `on` or `off`"),
        }
    };
    // Flags other than --socket go to `prim room` (`create NAME --relay=none --bind=ADDR`).
    let flags = |_from: usize| -> Vec<String> {
        args.flags
            .iter()
            .filter(|(n, _)| n != "socket" && n != "expect-pid")
            .map(|(n, v)| match v {
                Some(v) => format!("--{n}={v}"),
                None => format!("--{n}"),
            })
            .collect()
    };
    let req = match p.get(1).map(String::as_str) {
        Some("ensure") => {
            let st = sc.ensure_running(socket)?;
            println!("{}", serde_json::to_string_pretty(&st)?);
            return Ok(ExitCode::SUCCESS);
        }
        Some("status") | None => R::Status,
        Some("create") => R::Create {
            name: p[2..].iter().cloned().collect::<Vec<_>>().join(" "),
            args: flags(2),
        },
        Some("join") => R::Join {
            token: p.get(2).cloned().context("session join needs an invite token")?,
            args: flags(3),
        },
        Some("resume") => R::Resume {
            room: p.get(2).cloned().context("session resume needs a room id")?,
            args: flags(3),
        },
        Some("leave") => R::Leave,
        Some("cancel") => R::Cancel,
        Some("voice") => R::Voice { on: onoff(2)? },
        Some("mic") => R::SetMic { on: onoff(2)? },
        Some("deafen") => R::SetDeafen { on: onoff(2)? },
        Some("show") => R::ShowWindow { launch: None },
        Some("hide") => R::HideWindow,
        Some("quit") => R::Quit,
        Some(other) => bail!("session: unknown action {other:?}"),
    };
    let st = sc
        .call(&req)
        .with_context(|| format!("no session on {} (start one: `prim session`)", sc.socket.display()))?;
    println!("{}", serde_json::to_string_pretty(&st)?);
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn delegation_grants_need_the_opt_in() {
        let parse = |w: &[&str]| Args::parse(p(w), &["socket", "expiry"]).unwrap();
        for kind in ["keyholder", "inviter"] {
            let refused = check_delegation(&parse(&["grant", kind, "ab"])).unwrap_err();
            assert!(refused.to_string().contains("Known gaps (delegation)"));
            assert!(check_delegation(&parse(&["grant", kind, "ab", "--experimental-delegation"])).is_ok());
        }
        assert!(check_delegation(&parse(&["grant", "member", "ab"])).is_ok());
        assert!(check_delegation(&parse(&["invite"])).is_ok());
    }

    #[test]
    fn a_test_is_a_success_only_when_it_played_to_its_end() {
        use TestStep::*;
        assert_eq!(test_step("done", true, ""), Done);
        assert_eq!(test_step("idle", true, ""), Cancelled, "idle after recording or playing is a cancel, not a success");
        assert_eq!(test_step("unknown", true, ""), Wait, "a lost report is not an end");
        assert_eq!(test_step("idle", false, ""), Wait);
        assert_eq!(test_step("done", false, ""), Wait, "a done left by an earlier test");
        assert_eq!(test_step("failed", false, "no mic"), Failed("no mic".into()));
    }

    #[test]
    fn voice_flags_and_meter_line() {
        let a = Args::parse(p(&["voice", "test", "--seconds", "6", "--cancel"]), &["seconds"]).unwrap();
        assert_eq!(a.value("seconds"), Some("6"));
        assert!(a.has("cancel"));
        let l = meter_line(-11.7, -8.7);
        assert!(l.contains("rms  -11.7 dBFS") && l.contains("peak   -8.7 dBFS"), "{l}");
        assert_eq!(meter_line(-100.0, -100.0).matches('#').count(), 0);
    }

    #[test]
    fn voice_words_map_to_requests() {
        use VoiceOp::*;
        let c = |mic, deaf, tray_live| Control {
            mic,
            deaf,
            tray_live,
        };
        assert_eq!(parse_voice_op(&p(&["voice", "status"])), Ok(Status));
        assert_eq!(parse_voice_op(&p(&["voice", "level"])), Ok(Level));
        assert_eq!(parse_voice_op(&p(&["voice", "test"])), Ok(Test));
        assert_eq!(parse_voice_op(&p(&["voice", "mute"])), Ok(c(Some(false), None, None)));
        assert_eq!(parse_voice_op(&p(&["voice", "unmute"])), Ok(c(Some(true), None, None)));
        assert_eq!(parse_voice_op(&p(&["voice", "deafen"])), Ok(c(None, Some(true), None)));
        assert_eq!(parse_voice_op(&p(&["voice", "undeafen"])), Ok(c(None, Some(false), None)));
        assert_eq!(parse_voice_op(&p(&["voice", "tray-live"])), Ok(c(None, None, Some(true))));
        assert_eq!(parse_voice_op(&p(&["voice", "no-tray"])), Ok(c(None, None, Some(false))));
    }

    #[test]
    fn bad_voice_arguments_are_refused_before_any_connection() {
        assert!(parse_voice_op(&p(&["voice"])).is_err());
        assert!(parse_voice_op(&p(&["voice", "silence"])).is_err());
        assert!(parse_voice_op(&p(&["voice", "mute", "now"])).is_err());
    }
}
