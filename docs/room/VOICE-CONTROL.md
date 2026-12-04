# Mic and deafen: one authority, one operation (wiring round 4)

The voice process (`prim voice`) is the only thing that decides whether the microphone is
live and whether the person is deafened. Everything else (the Godot menu, `prim ui`,
`prim ctl session`, `prim ctl voice`, a tray, the session supervisor) asks it with the same
operation and shows what it reports.

## The operation

Two independent fields, each with its own version:

| field | close (always applies) | open (compare-and-set) |
|---|---|---|
| mic | **Mute** | **Unmute** with `ver` = the `mic_ver` the sender saw |
| deafen | **Deafen** | **Undeafen** with `ver` = the `deaf_ver` the sender saw |

- A **Mute** or a **Deafen** always applies and takes a new version. A version is never
  reused, so every Unmute (or Undeafen) made before it is stale from then on.
- An **Unmute** applies only if `ver` equals voice's current `mic_ver`. Otherwise nothing
  changes and the reply says `refused: true` and carries the current state and versions.
  The same holds for an Undeafen against `deaf_ver`.
- A **mic command never carries deafen and a deafen command never carries mic.** Deafen
  does not touch the mic; a front end that wants "deafen also mutes" sends a Mute as well.
- **A retry is safe.** Resending the same Unmute after it applied names a version voice has
  moved past, so it is refused. Resending a Mute mutes again (it is already muted).
- `tray_live` has no version and always applies.
- A writer with no version to name (an old client, a script) cannot open anything: an
  Unmute or Undeafen without `ver` is refused at the session and at the daemon's local API
  and never reaches voice. A Mute or Deafen needs no version.

### Versions

`version = incarnation << 31 | n`, where `incarnation` is the voice process's stream
incarnation (`--incarnation`, fresh for every process the session starts) and `n` counts
from 1 in that process. So:

- A version from one process is never current in another: an Unmute meant for a voice
  process that died is refused by its replacement, with no fence anywhere else.
- `0` is never a version: a front end that has not seen voice's report yet cannot open the
  mic (its Unmute is refused; it shows the report it gets back and the person presses again).
- When `n` reaches `2^31 - 1` nothing that needs a version applies again in that process
  (Mutes and Deafens still do). That is 2 billion changes.

### Voice's own changes

- **A new voice process starts muted** (`--start-muted`; the session always passes it).
  Version `n = 1`.
- **The safety mute** (the tracking lease went from held to released and `tray_live` is
  off) is a Mute like any other: it bumps the mic version, so every Unmute made from a view
  older than the safety mute is refused.
- **Link loss.** When voice loses its link to the daemon (the daemon restarted, or voice
  stalled past its lease, as on a suspend) it mutes itself before it tries to reconnect:
  a Mute like any other, applied in queue order after every command read before the loss,
  sealed, and taking a new version even if the mic was already muted. Only then does it
  connect, so the handshake's flags and its Announce say muted. This is what makes the
  session's answer to a Mute during the gap honest: "no voice holds the lease, so nothing
  is sending" stays true when voice comes back. It applies whatever `tray_live` says. The
  person unmutes again from what voice then reports.

## What "applied" means on the wire

On a Mute the control thread stores "muted", waits (up to 100 ms) for the encoder to finish
the fade-out and the END marker, then takes the send lock, seals the send path and only then
sends its report. While sealed, `send_now` drops every frame (`drop_sealed`), so **no voice
frame follows the Mute's acknowledgement on the socket**, even if the encoder missed the
100 ms (`control_mute_sealed` counts that). On an Unmute it reports first, then unseals and
opens, so the daemon sees "live" before the first frame.

The daemon counts `VoiceOut` frames it accepted (`frames`) and those accepted while voice's
last report said muted (`frames_while_muted`, always 0 when this holds). Both are in
`voice_status`.

## Where it goes

```
menu / prim ui / prim ctl session --session.sock--> session --room.sock voice_control--> daemon --rt 0x87--> voice
prim ctl voice / PrimClient.voice_control ------------------room.sock voice_control--> daemon --rt 0x87--> voice
voice --rt 0x06 VoiceReport{ack, state, mic_ver, deaf_ver, refused}--> daemon --> the requester
```

- **rt** (RT_PROTO 2): `VoiceControl` 0x87 `req u32 (≠0), kind u8 (1 mic, 2 deafen, 3
  tray_live), value u8 (0/1), expect u64 LE` (`expect` is 0 for tray_live). `VoiceReport`
  0x06 `ack u32, state u8 (1 muted, 2 deaf, 4 tray_live), mic_ver u64, deaf_ver u64,
  refused u8`. Both decode strictly (unknown kinds, bits or bytes are errors).
- **Local API** (`room.sock`): `voice_control {req, mic? | deaf? | tray_live?, ver?}` with
  exactly one of the three fields. Reply: `voice_status`'s shape plus `refused`, `mic_ver`,
  `deaf_ver`, `frames`, `frames_while_muted`.
- **Session** (`session.sock`): `set_mic {on, ver?}`, `set_deafen {on, ver?}`. The session
  relays each one to the daemon unchanged, on the request's own thread, without its state
  lock; the reply is voice's report (`voice.refused` set when voice refused). It keeps **no
  desired mic or deafen state and never sends an Unmute of its own.** `status.voice.mic/deaf`
  and `mic_ver/deaf_ver` are voice's last report, folded in version order (a late reply or
  a stale once-a-second read never replaces a newer one). `voice.pending` is "a relay is in
  flight". Retries on `voice_reconnecting` / no ack for up to 3 s; a Mute or Deafen while
  the voice process is between leases waits up to 5 s for it to come back. With no room up,
  a Mute / Deafen is answered at once (nothing can be sending) and an Unmute / Undeafen is
  refused.
- **`prim ctl session mic on|off [VER]`**, **`deafen on|off [VER]`** and
  **`prim ctl voice mute|unmute [VER]|deafen|undeafen [VER]`**: without `VER`, an
  Unmute / Undeafen names the version shown at the moment the command runs (the session's
  status, or voice's report for `prim ctl voice`): the person acts on what is true now.

## Front ends

- **Godot menu** (`room_session.gd`, `room_menu.gd`): the switches show voice's report. A
  press sends the change with the version on screen and shows the switch where it was
  pressed, marked "(applying…)", until the reply arrives; then the switch shows voice's
  state, refused or not. If the session is down, it brings one back (which adopts the
  running voice) and sends the same press once more.
- **`prim ui`**: the Mic and Deafen buttons send `set_mic` / `set_deafen` with the versions
  of the status it shows, and then show voice's reply. When voice refused the press the
  window says "changed elsewhere: press again" for a few seconds. "Deafen also mutes" is
  two commands (Deafen, then Mute). Its `PRIM_UI_DEMO=voice,mic` screenshot hook presses
  only in voice test mode (tone microphone, null speakers).
- **`prim ctl`**: a refused Unmute / Undeafen prints the reply and a `refused:` line with
  the current state, and exits 1.

What a person sees: a quick Unmute right after a Mute, pressed before the Mute's reply came
back, can be refused (it was made from a view the Mute has since changed). The switch then
shows muted, and the next press works. After a daemon blip (or a suspend) voice is back
muted.

Known and accepted:
- A Mute whose reply was lost, then an Unmute, then the Mute's retry: ends muted (the
  retry applies; it fails closed).
- The fade-out of audio captured before the Mute can still leave the daemon for peers just
  after the ack; nothing captured after the press is sent.

## Tests

- `crates/prim-voice/tests/mic_authority.rs`: the rule under a seeded many-writer
  simulation (3000 seeds: delays, reordering, duplicates, safety mutes, restarts, link loss), with the
  rejected designs as faults the checker must catch; and "no frame after a Mute's ack" on the
  socket.
- `crates/prim/tests/voice_press.rs`: every writer through the real processes, zero frames
  from the instant voice acknowledges a Mute (`frames_while_muted` is read off the ack's own
  socket order); each case names the hole it covers, including link loss and `prim ctl`'s
  exit code on a refusal.
- `client/net/voice_press_test.gd` (`tools/test-voice-press.py`): the same through the Godot
  menu.
