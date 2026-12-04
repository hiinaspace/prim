//! `prim ctl <subcommand>`: a thin client of the daemon's local socket.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use prim_room::local::{self, b64, unb64, Client, Event, ReplyJson, Request, UpdateJson};

use prim_client::client::VoiceSet;
use prim_room::rt::VoiceStatusJson as VoiceStatus;

use crate::Args;

const HELP: &str = "\
prim ctl [--socket PATH] <subcommand>

  status [--json]                      room, members, per-peer route (path, datagram size)
  invite [--expiry 1h]                 print an invite token
  grant keyholder|inviter|member KEY [--expiry 1h]
  revoke KEY | retire KEY [--keep-all]
  close | reopen | leave
  write SCOPE NAME VALUE [--live] [--persistent]   scope: member or room
  sub PATTERN [--count N] [--timeout SECS]         print updates
  send TO CHANNEL TEXT [--reliable]                TO: all, coordinator or a member key
  listen CHANNEL [--count N] [--timeout SECS]      register the channel, print messages
  chat send TEXT...                    post a line to the room chat (channel 100; see docs/room/WINDOW.md)
  shutdown                             stop the room daemon (saves state; same as the supervisor's quit)
  session [status|ensure|create [NAME]|join TOKEN|resume ROOM|leave|cancel|voice on|off|mic on|off|deafen on|off|quit]
                                       (create/join/resume: other --flags go to `prim room`, e.g. --relay=none)
                                       the session supervisor (`prim session`); the Godot menu's actions
  chat tail [--count N] [--timeout SECS]  print chat lines as they arrive (nothing from before you started)
  voice mute|unmute|deafen|undeafen|tray-live|no-tray|status
                                       change or read the running voice client without restarting it;
                                       prints its own report as JSON (mic, muted, deaf, listening,
                                       tray_live, incarnation, voice_running, tracking_held). Fails
                                       with: voice not running, or: no ack, instead of remembering
";

pub async fn run(args: Vec<String>) -> Result<ExitCode> {
    let args = Args::parse(args, &["socket", "expiry", "count", "timeout"])?;
    if args.has("help") || args.positional.is_empty() {
        eprint!("{HELP}");
        return Ok(ExitCode::from(2));
    }
    let socket = args
        .value("socket")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("PRIM_SOCKET").map(PathBuf::from))
        .unwrap_or_else(local::default_socket_path);
    if args.positional[0] == "voice" {
        return voice(&socket, &args).await;
    }
    if args.positional[0] == "chat" {
        return chat(&socket, &args);
    }
    if args.positional[0] == "session" {
        return session(&socket, &args);
    }
    let mut c = Client::connect(&socket)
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
    /// One change (docs/room/VOICE-CONTROL.md). `ver`: the version the person saw; an
    /// `unmute` / `undeafen` without one reads voice's current version first.
    Control(VoiceSet),
}

/// `mute`, `unmute [VER]`, `deafen`, `undeafen [VER]`, `tray-live`, `no-tray`, `status`.
pub fn parse_voice_op(p: &[String]) -> Result<VoiceOp, String> {
    if p.len() > 3 {
        return Err(format!("voice: unexpected {:?}", p[3]));
    }
    let ver = match p.get(2) {
        None => None,
        Some(v) => Some(v.parse::<u64>().map_err(|_| format!("voice: {v:?} is not a version"))?),
    };
    let op = match p.get(1).map(String::as_str) {
        Some("status") => VoiceOp::Status,
        Some("mute") => VoiceOp::Control(VoiceSet::Mic { live: false, ver }),
        Some("unmute") => VoiceOp::Control(VoiceSet::Mic { live: true, ver }),
        Some("deafen") => VoiceOp::Control(VoiceSet::Deaf { on: true, ver }),
        Some("undeafen") => VoiceOp::Control(VoiceSet::Deaf { on: false, ver }),
        Some("tray-live") => VoiceOp::Control(VoiceSet::TrayLive(true)),
        Some("no-tray") => VoiceOp::Control(VoiceSet::TrayLive(false)),
        Some(other) => {
            return Err(format!(
                "voice: unknown subcommand {other:?} (mute, unmute, deafen, undeafen, tray-live, no-tray, status)"
            ))
        }
        None => return Err("voice: missing subcommand (mute, unmute, deafen, undeafen, tray-live, no-tray, status)".into()),
    };
    if ver.is_some() && matches!(op, VoiceOp::Status | VoiceOp::Control(VoiceSet::TrayLive(_))) {
        return Err(format!("voice: unexpected {:?}", p[2]));
    }
    Ok(op)
}

/// An `unmute` / `undeafen` typed without a version names the one voice reports now: the
/// person is acting on what is true at the moment they run the command.
fn with_current_ver(set: VoiceSet, cur: &VoiceStatus) -> VoiceSet {
    match set {
        VoiceSet::Mic { live: true, ver: None } => VoiceSet::Mic { live: true, ver: Some(cur.mic_ver) },
        VoiceSet::Deaf { on: false, ver: None } => VoiceSet::Deaf { on: false, ver: Some(cur.deaf_ver) },
        s => s,
    }
}

async fn voice(socket: &std::path::Path, args: &Args) -> Result<ExitCode> {
    let op = match parse_voice_op(&args.positional) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("prim ctl: {e}");
            return Ok(ExitCode::from(2));
        }
    };
    let mut c = Client::connect(socket)
        .await
        .with_context(|| format!("connecting to {}", socket.display()))?;
    let op = match op {
        VoiceOp::Control(set @ (VoiceSet::Mic { live: true, ver: None } | VoiceSet::Deaf { on: false, ver: None })) => {
            match c.call(|req| Request::VoiceStatus { req }).await? {
                ReplyJson::Voice { voice } => VoiceOp::Control(with_current_ver(set, &voice)),
                // Not running (or an error): send it as typed and let voice / the daemon say so.
                _ => VoiceOp::Control(set),
            }
        }
        op => op,
    };
    let r = c
        .call(|req| match op {
            VoiceOp::Status => Request::VoiceStatus { req },
            VoiceOp::Control(set) => {
                let (mic, deaf, tray_live, ver) = match set {
                    VoiceSet::Mic { live, ver } => (Some(live), None, None, ver),
                    VoiceSet::Deaf { on, ver } => (None, Some(on), None, ver),
                    VoiceSet::TrayLive(t) => (None, None, Some(t), None),
                };
                Request::VoiceControl { req, mic, deaf, tray_live, ver }
            }
        })
        .await?;
    match r {
        ReplyJson::Voice { voice } => {
            println!("{}", serde_json::to_string(&voice)?);
            if voice.refused {
                eprintln!(
                    "prim ctl: refused: the state changed since that version; voice is now {} and {} (mic_ver {}, deaf_ver {})",
                    if voice.muted { "muted" } else { "live" },
                    if voice.deaf { "deafened" } else { "hearing" },
                    voice.mic_ver,
                    voice.deaf_ver
                );
                return Ok(ExitCode::FAILURE);
            }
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
    use prim_client::transport::UnixTransport;
    let p = &args.positional;
    match p.get(1).map(String::as_str) {
        Some("send") => {
            let text = p[2..].join(" ");
            if text.trim().is_empty() {
                bail!("chat send needs some text");
            }
            let (ok, total, failed) =
                send_chat_once(UnixTransport::new(socket), &text, Duration::from_secs(5))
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
                UnixTransport::new(socket),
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
fn session(socket: &std::path::Path, args: &Args) -> Result<ExitCode> {
    use prim_client::session::{SessionClient, SessionRequest as R};
    let p = &args.positional;
    let sc = SessionClient::new(socket);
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
            .filter(|(n, _)| n != "socket")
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
        // A press here (docs/room/VOICE-CONTROL.md): `mic on [VER]` / `deafen off [VER]`
        // name the version the person saw; without one, the version the session shows now.
        Some(w @ ("mic" | "deafen")) => {
            let on = onoff(2)?;
            let ver = match p.get(3) {
                Some(v) => Some(v.parse::<u64>().with_context(|| format!("session: {v:?} is not a version"))?),
                None if (w == "mic") == on => {
                    let v = sc
                        .status()
                        .with_context(|| format!("no session on {} (start one: `prim session`)", sc.socket.display()))?
                        .voice;
                    Some(if w == "mic" { v.mic_ver } else { v.deaf_ver })
                }
                None => None,
            };
            if w == "mic" { R::SetMic { on, ver } } else { R::SetDeafen { on, ver } }
        }
        Some("quit") => R::Quit,
        Some(other) => bail!("session: unknown action {other:?}"),
    };
    let st = sc
        .call(&req)
        .with_context(|| format!("no session on {} (start one: `prim session`)", sc.socket.display()))?;
    println!("{}", serde_json::to_string_pretty(&st)?);
    if st.voice.refused {
        eprintln!(
            "prim ctl: refused: the state changed since that version; voice is now {} and {} (mic_ver {}, deaf_ver {})",
            if st.voice.mic { "live" } else { "muted" },
            if st.voice.deaf { "deafened" } else { "hearing" },
            st.voice.mic_ver,
            st.voice.deaf_ver
        );
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn voice_words_map_to_requests() {
        use VoiceOp::*;
        let mic = |live, ver| Control(VoiceSet::Mic { live, ver });
        let deaf = |on, ver| Control(VoiceSet::Deaf { on, ver });
        assert_eq!(parse_voice_op(&p(&["voice", "status"])), Ok(Status));
        assert_eq!(parse_voice_op(&p(&["voice", "mute"])), Ok(mic(false, None)));
        assert_eq!(parse_voice_op(&p(&["voice", "unmute"])), Ok(mic(true, None)));
        assert_eq!(parse_voice_op(&p(&["voice", "unmute", "42"])), Ok(mic(true, Some(42))));
        assert_eq!(parse_voice_op(&p(&["voice", "deafen"])), Ok(deaf(true, None)));
        assert_eq!(parse_voice_op(&p(&["voice", "undeafen", "7"])), Ok(deaf(false, Some(7))));
        assert_eq!(parse_voice_op(&p(&["voice", "tray-live"])), Ok(Control(VoiceSet::TrayLive(true))));
        assert_eq!(parse_voice_op(&p(&["voice", "no-tray"])), Ok(Control(VoiceSet::TrayLive(false))));
        let cur = VoiceStatus { mic_ver: 9, deaf_ver: 4, ..Default::default() };
        assert_eq!(with_current_ver(VoiceSet::Mic { live: true, ver: None }, &cur), VoiceSet::Mic { live: true, ver: Some(9) });
        assert_eq!(with_current_ver(VoiceSet::Mic { live: true, ver: Some(3) }, &cur), VoiceSet::Mic { live: true, ver: Some(3) });
        assert_eq!(with_current_ver(VoiceSet::Mic { live: false, ver: None }, &cur), VoiceSet::Mic { live: false, ver: None });
    }

    #[test]
    fn bad_voice_arguments_are_refused_before_any_connection() {
        assert!(parse_voice_op(&p(&["voice"])).is_err());
        assert!(parse_voice_op(&p(&["voice", "silence"])).is_err());
        assert!(parse_voice_op(&p(&["voice", "mute", "now"])).is_err());
        assert!(parse_voice_op(&p(&["voice", "status", "3"])).is_err());
        assert!(parse_voice_op(&p(&["voice", "unmute", "3", "4"])).is_err());
    }
}
