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
   prim session           the app root: single instance, detached from whoever started it
     |-- prim room        child: daemon, one room (room.sock, rt.sock)
     `-- prim voice       child: kept running, relaunched on lease loss
```

- **Endpoints** sit beside `room.sock` (`$PRIM_SOCKET`, else `$XDG_RUNTIME_DIR/prim/`):
  `session.sock` (mode 0600). On Windows an endpoint is an owner-only named pipe
  (`\\.\pipe\prim-<user>-<path hash>`), not a file: no secret, nothing left behind, and
  the pipe's first instance is the single-instance lock. Logs: `$XDG_STATE_HOME/prim/session/{session,room,voice}.log`.
- **Single instance**: a second `prim session` finds the first and exits; every client
  calls `ensure` (start one if none answers, else use it). The session is the only Prim
  process that outlives whoever started it (a front end closing or crashing leaves the call
  up). Everything else is the session's child and dies with it, however it dies: the room
  daemon and the voice client are created tied to the session (Linux: parent-death signal;
  Windows: created inside one kill-on-close Job Object), as are helpers like `prim watch`'s
  mpv. Helpers a window starts (`prim watch`) are given the session's pid
  (`PRIM_DIE_WITH_PID`) and end when it does. A session that dies therefore drops the call;
  the next one starts clean. It never adopts or stops a daemon it did not start (one run by
  hand is reported as "a room daemon this session did not start" and left alone).
- **Requests** (`{"op": ...}`): `status`, `create{name,args}`, `join{token,args}`,
  `resume{room,args}`, `leave`, `cancel`, `voice{on}`, `set_mic{on}`, `set_deafen{on}`,
  `quit`. The control surface is "set mic on/off, set deafen on/off, read the state":
  today a change replaces the voice client with `--takeover` (one function,
  `Control::set_voice_state`); round VC changes its body to a request to the running client.
- **Status**: `{pid, room: none|starting|up|failed, kind: found|join|resume, room_pid,
  error, voice: {running, wanted, mic, deaf, state, detail, pid, starts}}`.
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
