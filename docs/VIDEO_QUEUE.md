# The room's shared queue

The video panel's queue (`docs/VIDEO_PANEL.md`) is held by the room, next to the playback record, so everyone in the room
sees one list, edits it, and the room moves on to the next entry once when a film ends. Code: `crates/prim-cowatch/src/queue.rs`
(record, rules, wire), `crates/prim-cowatch/src/machine/qmachine.rs` (the machine's half), `native/src/cowatch.rs` (what GDScript
calls), `client/media/video_panel/playlist.gd` (the panel's view). Tests: `crates/prim-cowatch/tests/queue.rs`,
`crates/prim-cowatch/tests/queue_check1.rs` (one test per finding of the outside check, with the finding's number),
`tools/test-video-queue-view.gd`, and the real-film solo and pair runs in `tools/test-video-panel-film.py`.

## The switch (off by default)

The shared queue is **experimental and off**. A client turns it on with `PRIM_SHARED_QUEUE=1` in its environment, or a line
`shared_queue = true` in `<config dir>/prim/experiments.conf` (`~/.config/prim/experiments.conf`); the environment variable, when set, wins
(`PRIM_SHARED_QUEUE=0` forces it off). Code: `prim_watch::host::shared_queue_enabled`, `Config::shared_queue`. There is no UI.

With it **off** the client speaks exactly the playback protocol of main before the queue: it publishes no `cowqueue`, writes no
`room/queue` or `member/<me>/queue`, does not subscribe to the queue's records, sends no kind 3 request and no kind 5 tagged request,
ignores kinds 3, 4 and 5 and any queue record, reports `queue_capable() == false`, and the panel keeps its local list (a person's
queue edit that reaches the machine is answered with "The shared queue is off here ... the queue stays on this computer."). In a local
list only the client that loaded the current film advances to its next entry. Test: `tests/queue_gate.rs` runs a scripted two-client session in the
simulator and compares the set of records written and control kinds sent with main's (`write:member:cowatch`, `write:room:playback`,
`send:1`, `send:2`, measured on main 8d1cbf1 with the same logging); a seeded fault that publishes `cowqueue` with the switch off is caught.

Check-1 changes that stay active with the switch off, and why each is safe for playback alone: (a) the machine believes an `Ended` report only
after the player showed a live state under that load token or the report has stood 400 ms: local interpretation of the player's reports, no
wire change, delays a real end by at most 400 ms in the one case where the player never showed a live state; (b) the client holds "ended"
back for 3 frames after "file loaded" and ignores an end-of-file event that arrives while a load is pending, and the 100 ms same-file load
fold is gone: all inside `room_video.gd`, local; (c) `on_reply`/`on_request` were split out of `on_message` without a change of behaviour.
Everything else of the check-1 round (trust, ghost, size, tagged requests, failure advance, newer-version refusal, sender-side drop of stale
seeks) sits behind the switch.

## Shape

- One **record**, `room/queue` (written by the playback authority while it is the room coordinator) or `member/<authority>/queue`
  (while an acting leader is the authority): the same scope rule as `room/playback` / `member/<me>/playback`, and the same
  "highest revision wins, a room record beats an acting one at equal revisions, then the lowest writer key" rule.
- Edits are **requests** to the authority on app channel 101 (`CH_CONTROL`), the channel of playback requests. The authority
  applies them in arrival order, writes the record, and answers once the daemon has taken the write.
- Only the authority writes the record and only the authority advances it. Every member keeps a copy of the last record it saw,
  so that when the authority goes, the next one continues the same queue under its own scope.
- **Whose record counts.** A room record is whatever the daemon delivers (only the coordinator can write it). An acting record
  `member/<k>/queue` counts only when `k` is this member itself or a member this view has computed as the authority at some time;
  the record of anybody else is held and ignored (it counts the moment `k` becomes the authority). A member that stops being the
  acting authority writes an empty `member/<me>/queue` (retracts it) so it cannot return as a stale copy. The playback record has no such
  rule yet: see finding P1 in the check-1 section of the report.
- Anyone in the room may edit. There is no owner and no host-only switch yet.
- A `member/<me>/cowqueue` record (one byte, `1`) says "my player understands the queue". The panel uses the shared queue only
  while the authority's key has published one; otherwise it keeps its own local list (see "Older clients").

## Record (`queue`, version 1)

All integers little-endian, decoders strict (exact length, unknown bits and kinds rejected, trailing bytes rejected).

```
u8   version = 1
u32  rev            queue revision: strictly increasing across writers (a new writer starts above the highest it has seen)
u8   flags          bits 0-1 repeat (0 off, 1 all, 2 one; 3 invalid), bit 2 shuffle, others zero
u32  next_id        the id the next entry gets (ids are never reused within a record's history)
u32  cur            the playing entry's id, 0 when none of the queue is playing
u32  cur_rev        the playback revision that carries `cur` (see Advance)
u8   n_acks         0..12
     n_acks * { key[32], u32 last_req_id }   the last request id applied from each recent sender, oldest first
u16  n_played       0..50
     n_played * u32 entry id                 entries already played this round (shuffle, and where an advance resumes)
u16  n_entries      0..50
     n_entries * { u32 id, u8 kind (1 url, 2 file), u16 len (1..600), bytes[len] }
```

Limits: 50 entries, 600 bytes per link, and a record whose **worst case** fits the 4096 bytes a durable record may hold: an add is accepted
only if the encoded record plus 36 bytes for every ack slot not yet used (12 senders) plus 4 bytes for every entry not yet in `played`
still fits. Later requests only fill those slots, so no sequence of requests can make the daemon refuse the write. Entries must have
distinct non-zero ids below `next_id`; `cur` must name an entry. `next_id`, every ack and `rev` must be below `0x8000_0000` (a record with one at or
above it is hostile or corrupt and is ignored; an add that would reach it is refused as "full"). A record of a version other than 1 is not
read (see "Newer records").

## Requests (control channel, kind 3 and 4)

Control messages are `u8 (version 1 << 4 | kind)`. Kinds 1 and 2 are the playback request and reply; 3 and 4 are new.

```
kind 3  queue request   u32 req_id, AuthKey (u32 generation, u32 term, key[32] holder), op
kind 4  queue reply     u32 req_id, u8 status, u32 rev, u32 id
kind 5  playback request for a film: like kind 1 with `u32 tag` after the AuthKey, a seek and/or pause only (never a source).
        `tag` = FNV-1a of the film's kind and source (`wire::source_tag`). The authority answers BadRequest and applies nothing when
        the film now playing has another tag. Sent only to an authority that has published `cowqueue` (it knows the kind); older
        authorities get the plain kind-1 request as before.

op:  u8 tag, then
  1 (| 0x80 next, | 0x40 play)  add:   u8 kind, u16 len, bytes     append (next: after the playing entry; play: and start it)
  2  remove: u32 id            3  move: u32 id, u32 after (0: first)     4  clear (all but the playing entry)
  5  play at: u32 id           7  next (skip)      8  previous
  9  set mode: u8 repeat (0,1,2 or 0xff leave), u8 shuffle (0,1 or 0xff leave)

status: 0 applied, 1 wrong authority, 2 bad request, 3 stale (rev = last id applied from you),
        4 full, 5 too large, 6 bad link, 7 no such entry, 8 nothing to do      (4..8: the queue is untouched)
        9 newer (the record in the room is of a version this authority cannot read; nothing was changed)
```

Entries are named by id, never by position, so a request means the same whatever else landed before it. A move says "after this
entry", which is also what makes concurrent moves converge (every member sees the one order the authority produced).

## Invariants

1. **One writer.** Only the authority writes the record; followers only send requests. (Fault `queue_lww`: followers edit and write
   themselves; two concurrent adds then lose one.)
2. **Exactly-once per sender.** The authority applies a request only if its id is above the last applied from that sender (kept in the
   record, so a retry that crosses an authority change is still deduplicated). An equal id is answered "applied" and does nothing; a lower
   one is answered stale. A sender sends one request at a time and waits for the answer, so ids are applied in order. A refused request (the queue
   did not change) is not in the record; the authority remembers its answer per sender (`seen`), so a retry of it is answered the same way
   without being evaluated again, until that sender's next request id.
3. **Answer after the write.** The reply goes out when the daemon took the record, never from an uncommitted record: a retry of a request
   whose write is still with the daemon is attached to that write and answered with it. If the daemon refuses (the authority was not the
   coordinator after all) the change is undone locally, together with every later write built on it (the oldest refused write's
   predecessor is restored, and each of the authority's own edits in that chain is queued again once, in order); no reply is sent, and the
   senders' retries reach the authority the view settles on.
4. **Advance exactly once per end.** Only the authority advances, and only when the playback record that carries the playing entry
   (revision at least `cur_rev`) is the one that ended and the player's source is the queue's playing entry. An `Ended` report is
   believed once the player has shown a live state under its load token, or once it has stood for 400 ms (so a state the previous film
   left in mpv's observed properties, read under the new token for a frame or two, is not the new film's end; the client also holds
   "ended" back for 3 frames after "file loaded" and ignores an end-of-file event that arrives while a load is pending). Advancing writes the queue (new `cur`, `cur_rev` = the next playback revision) and
   then the playback record at exactly that revision. If an authority goes between the two, the next one sees a playing entry whose
   playback has not landed and writes it (before it writes anything about the old film), and does not advance again.
   A member that becomes the authority after the film ended acts on that end once.
5. **The queue is not lost with its authority.** Every member keeps the latest record; the new authority rewrites it under its own
   scope with a higher revision. The record that was in force when its writer's copy vanished is kept as a "ghost" and takes part in the
   highest-revision choice until a record at or above its revision arrives, so a lower-revision acting record cannot take its place.
   A resubscribe (the daemon's `Reset`) keeps the record in force as the ghost too, and the machine is not "synced" until the queue's
   snapshots have arrived, so an edit never starts from an empty queue by accident. If every holder leaves, the queue goes with them.
   After a **partition heals**, records are whole snapshots and the higher revision wins: the losing side's edits, even ones its members were
   told "applied", are lost. Nothing merges them (the same holds for forks while a handover propagates).
6. **Caps are refusals, not truncation.** A request that would exceed 50 entries, 600 bytes per link or the worst-case record size changes nothing and is answered
   "full", "bad link" or "too large"; the panel shows a message.
7. **A new film not from the queue takes the queue off the screen.** A playback request with a source other than the playing entry's
   (an older client's, or `prim watch`) clears `cur`; the entries stay.
8. **Views reconcile to the record.** The panel draws the record plus its own unanswered adds as dimmed rows; an answer or refusal removes them.
   A reply counts only when it comes from the member the request was sent to (the current authority) and carries numbers below `0x8000_0000`.
9. **A film that ends after the round is over does not restart the round.** With every entry played and repeat not "all", an advance
   starts nothing; a film that was loaded from outside the queue and ends does not replay the queue from the top.
10. **The queue does not stall behind one player.** The authority advances when its own player ends the entry cleanly **or has given up on
    it** (its reloads are used up: `Notice::Failed`). Followers do not report to the authority, so the rule is the authority's alone: a link
    that only the authority's host cannot open (a yt-dlp or codec problem there) is skipped after the reload attempts, which also cuts short
    those who were watching it. The alternative (a quorum of members' clean ends) needs a new message and was not built.
11. **A seek or pause belongs to its film.** Followers send kind 5 requests tagged with the film they looked at; a pending one is dropped when
    the film changes, and the authority drops one that arrives for another film.

## Newer records

A version-1 build that finds a `queue` record of another version in the room does not read it and does not act on the queue: the
authority refuses edits (reply status 9, panel message "The room's queue was saved by a newer version of Prim; update to change it.")
instead of starting from an empty queue and overwriting it. The refusal ends when that record is gone.

## Behaviour differences from VizVid, on purpose

- One queue per room, editable by everyone (VizVid's is last-writer-wins per whole list and loses concurrent adds).
- Entries are named by id; moves are "after this entry".
- The queue keeps played entries (dimmed) so previous, repeat and shuffle work; shuffle plays each entry once per round and is chosen
  by the authority (deterministically from the revision), so every member sees the same order.
- Skipping with nothing after the playing entry, with repeat off, is a quiet "nothing to do".
- Adding to a queue whose last film has ended does not restart it by itself; press next or play.

## Older clients

A client from before the queue ignores kinds 3 and 4 (its decoder rejects the unknown kind), never subscribes to `queue` or `cowqueue`
records, and keeps working on the playback record exactly as before. In a room where the authority is an older client the new clients
see no `cowqueue` record for it: their panels keep a local list and send plain playback requests (`load`), as before, and say so once
("The queue stays on this computer"). When a newer client becomes the authority the panels switch to its record. A playback request from an
older client to a newer authority is applied and detaches the queue (invariant 7).

## For a protocol or security reviewer

- **Any member can change the queue and make every member's player open a link.** That was already true of playback requests; the queue
  adds persistence (a link stays until removed) and volume (50 links). The receiving side does not filter URL schemes beyond the existing
  `prim_watch::player` normalisation; links go to mpv/yt-dlp unchanged. File sources (`kind 2`) are refused in queue adds (BadRequest):
  a file name means something else on every machine. Playback requests with `kind 2` still pass as before.
- **The sender is the authenticated transport sender**, never a field in the request, so a member cannot spoof another sender's request ids.
- **Request ids and numbers:** the decoder rejects `next_id`, acks and revisions at or above `0x8000_0000`; an acting record whose revision is
  more than 2^20 above what a member holds is not taken; `Add` refuses before an id could overflow.
- **Request id seeding:** `next_req` starts from the process start time (10 ms units) so a restarted member's ids are above what the record remembers; if
  not, the answer is "stale" with the last applied id and the sender re-sends above it (same mechanism as playback requests).
- **Revision ceiling:** a queue record with `rev >= 0x8000_0000` is ignored (a hostile writer could otherwise freeze the room's queue).
- **Record trust:** the daemon only delivers room records valid for their epoch. An acting record counts only from a member this view has named
  the authority (see "Shape"); a forged `member/<me>/queue` is held and ignored, so it cannot be laundered into `room/queue`, carry forged
  acks, push the revision to the ceiling or set the playing entry. The **playback record has the same hole** (any member's
  `member/<me>/playback` is a candidate, and a stale one outranks the ghost after a coordinator leaves); not changed here: finding P1 in the report,
  with a failing (ignored) test, `p1_playback_does_not_roll_back_when_the_coordinator_leaves`. A hostile member that really is the authority
  (it published `cowatch` with the lowest start time) can still do anything to the queue.
- **Acks table:** 12 senders; a thirteenth pushes out the oldest, whose retry (only if its request crosses 12 other senders' applied requests) could be applied twice.
- **Sizes:** requests are bounded by the reliable-message limit; the record by the worst-case rule above.
- **Replies:** only from the authority a request was sent to; the playback `Reply` path has the same gap (finding P2, not changed here).
- **Not covered by the wire tests:** a malicious authority; fuzzing of the decoders (tests cover truncation at every length, trailing bytes, version, duplicate ids).
