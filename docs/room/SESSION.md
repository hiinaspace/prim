# The session (round A1, 2026-11-19)

`prim session` is the one process that owns "being in a room" on this machine. Godot,
`prim ctl`, the dev window (`prim ui`) and a later tray only send it requests, so closing
or killing any of them changes nothing: the room daemon, voice and your identity keep
going. Property: kill Godot mid-call and your friends keep hearing you; reopen it and you
are the same person in the same room with the same mute state
(`tools/test-session-survive.py`).

```
Godot / prim ctl / prim ui / tray     (clients; any may come and go)
        |  session.sock  (one JSON request, one reply per connection)
   prim session           supervisor: single instance, own process group
     |-- prim room        daemon, one room (room.sock, rt.sock)
     `-- prim voice       kept running; reconnects itself on lease loss
```

- **Sockets** sit beside `room.sock` (`$PRIM_SOCKET`, else `$XDG_RUNTIME_DIR/prim/`):
  `session.sock` (mode 0600). Logs: `$XDG_STATE_HOME/prim/session/{session,room,voice}.log`.
- **Single instance**: a second `prim session` finds the first and exits; every client
  calls `ensure` (start one if none answers, else use it). The children are spawned in their
  own process group, so a session that is killed leaves them running, and the next session
  **adopts** the live daemon and the live voice client (mic/deafen are read from its `voice_status` report)
  without restarting either.
- **Requests** (`{"op": ...}`): `status`, `create{name,args}`, `join{token,args}`,
  `resume{room,args}`, `leave`, `cancel`, `voice{on}`, `set_mic{on,ver?}`,
  `set_deafen{on,ver?}`, `quit`.
  **Mic and deafen (wiring round 4): voice decides, the session relays.** See
  [VOICE-CONTROL.md](VOICE-CONTROL.md). A Mute / Deafen always applies; an Unmute / Undeafen
  applies only with `ver` equal to voice's current `mic_ver` / `deaf_ver` (the one the sender
  saw), else the reply has `voice.refused` and the current state. An Unmute / Undeafen
  without `ver` is refused by the session itself. The session relays each request on its own
  thread, without its state lock, and keeps **no desired mic or deafen state**: it never
  sends an Unmute of its own and has nothing to resend. `status.voice.mic/deaf/mic_ver/deaf_ver`
  are voice's last report, folded in version order (a relay's reply, or the supervisor's
  once-a-second read, which is how voice's own safety mute shows up); `voice.pending` is "a
  relay is in flight". Nothing restarts: same process, same incarnation, peers' receivers do
  not reset. A toggle never starts voice or takes the lease (only `voice on` and the room
  coming up do).
  **Fail-safe:** every start the session makes (first start, relaunch, session restart) is
  `--start-muted`, with `--start-deaf` if voice last reported deafened, and a fresh
  `--incarnation`; versions are per incarnation, so an Unmute meant for an earlier process is
  refused by the new one. Exit 4 (takeover or policy) is not fought: state `busy` until the
  person turns voice on (which takes the lease over). The session never talks to the voice
  client while holding its state lock. (The room-daemon calls for leave/cancel/quit in
  `daemon.rs` still run under it; they are short and not changed here.)
  The voice client mutes itself if Godot's tracking lease goes away and `tray_live` is false.
- **Status**: `{pid, room: none|starting|up|failed, kind: found|join|resume|attached,
  error, voice: {running, wanted, mic, deaf, state, detail, pid, starts, pending, mic_ver,
  deaf_ver, incarnation, refused}}`.
- **Joining**: `join` returns once the daemon is up; whether the room answers is read from
  `status.join` (ROOM.md). The session never gives up by itself; `cancel` does.
- **Voice** starts muted and hearing when a room comes up. "Voice on" while another program
  holds the lease takes it over.
- **`tray_live`** in the status is false until T1. A front end that is asked to close while it is
  false must leave the room and quit (no live microphone with nothing visible); Godot does
  this, unless `PRIM_CLOSE_KEEPS_SESSION=1` or `--keep-session` is given.
- **Tray**: `crates/prim-session/src/tray.rs` is the place (a stub); it gets a `Control`.
- **Test mode**: `PRIM_SESSION_VOICE_TEST=1` gives voice a tone source and a null sink.

The client-side model (status, names, chat on channel 100, the pending-request table, the
default-name rule) lives in `prim-client` (`room::Room`/`Handle`, `chat`), so Godot
(`PrimClient`), `prim ctl` and the dev window share one implementation.
