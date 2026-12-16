# The room's shared queue

The video panel's queue (`docs/VIDEO_PANEL.md`) is held by the room, next to the playback record, so everyone in the room
sees one list, edits it, and the room moves on to the next entry once when a film ends. Code: `crates/prim-cowatch/src/queue.rs`
(record, rules, wire), `crates/prim-cowatch/src/machine/qmachine.rs` (the machine's half), `native/src/cowatch.rs` (what GDScript
calls), `client/media/video_panel/playlist.gd` (the panel's view). Tests: `crates/prim-cowatch/tests/queue.rs`,
`tools/test-video-queue-view.gd`, and the real-film pair run in `tools/test-video-panel-film.py`.

## Shape

- One **record**, `room/queue` (written by the playback authority while it is the room coordinator) or `member/<authority>/queue`
  (while an acting leader is the authority): the same scope rule as `room/playback` / `member/<me>/playback`, and the same
  "highest revision wins, a room record beats an acting one at equal revisions, then the lowest writer key" rule.
- Edits are **requests** to the authority on app channel 101 (`CH_CONTROL`), the channel of playback requests. The authority
  applies them in arrival order, writes the record, and answers once the daemon has taken the write.
- Only the authority writes the record and only the authority advances it. Every member keeps a copy of the last record it saw,
  so that when the authority goes, the next one continues the same queue under its own scope.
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

Limits: 50 entries, 600 bytes per link, 3900 bytes for the whole record (a durable record may hold 4096). Entries must have
distinct non-zero ids below `next_id`; `cur` must name an entry. A record that breaks these is ignored.

## Requests (control channel, kind 3 and 4)

Control messages are `u8 (version 1 << 4 | kind)`. Kinds 1 and 2 are the playback request and reply; 3 and 4 are new.

```
kind 3  queue request   u32 req_id, AuthKey (u32 generation, u32 term, key[32] holder), op
kind 4  queue reply     u32 req_id, u8 status, u32 rev, u32 id

op:  u8 tag, then
  1 (| 0x80 next, | 0x40 play)  add:   u8 kind, u16 len, bytes     append (next: after the playing entry; play: and start it)
  2  remove: u32 id            3  move: u32 id, u32 after (0: first)     4  clear (all but the playing entry)
  5  play at: u32 id           7  next (skip)      8  previous
  9  set mode: u8 repeat (0,1,2 or 0xff leave), u8 shuffle (0,1 or 0xff leave)

status: 0 applied, 1 wrong authority, 2 bad request, 3 stale (rev = last id applied from you),
        4 full, 5 too large, 6 bad link, 7 no such entry, 8 nothing to do      (4..8: the queue is untouched)
```

Entries are named by id, never by position, so a request means the same whatever else landed before it. A move says "after this
entry", which is also what makes concurrent moves converge (every member sees the one order the authority produced).

## Invariants

1. **One writer.** Only the authority writes the record; followers only send requests. (Fault `queue_lww`: followers edit and write
   themselves; two concurrent adds then lose one.)
2. **Exactly-once per sender.** The authority applies a request only if its id is above the last applied from that sender (kept in the
   record, so a retry that crosses an authority change is still deduplicated). An equal id is answered "applied" and does nothing; a lower
   one is answered stale. A sender sends one request at a time and waits for the answer, so ids are applied in order. Refusals are not recorded in the
   record (the queue did not change), so a retry of a refused request is evaluated again.
3. **Answer after the write.** The reply goes out when the daemon took the record. If it refuses (the authority was not the coordinator
   after all) the change is undone locally and no reply is sent; the sender's retry reaches the authority the view settles on.
4. **Advance exactly once per end.** Only the authority advances, and only when the playback record that carries the playing entry
   (revision at least `cur_rev`) is the one that ended. Advancing writes the queue (new `cur`, `cur_rev` = the next playback revision) and
   then the playback record at exactly that revision. If an authority goes between the two, the next one sees a playing entry whose
   playback has not landed and writes it (before it writes anything about the old film), and does not advance again.
   A member that becomes the authority after the film ended acts on that end once.
5. **The queue is not lost with its authority.** Every member keeps the latest record; the new authority rewrites it under its own
   scope with a higher revision. If every holder leaves, the queue goes with them.
6. **Caps are refusals, not truncation.** A request that would exceed 50 entries, 600 bytes per link or 3900 bytes of record changes nothing and is answered
   "full", "bad link" or "too large"; the panel shows a message.
7. **A new film not from the queue takes the queue off the screen.** A playback request with a source other than the playing entry's
   (an older client's, or `prim watch`) clears `cur`; the entries stay.
8. **Views reconcile to the record.** The panel draws the record plus its own unanswered adds as dimmed rows; an answer or refusal removes them.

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
- **Request id seeding:** `next_req` starts from the process start time (10 ms units) so a restarted member's ids are above what the record remembers; if
  not, the answer is "stale" with the last applied id and the sender re-sends above it (same mechanism as playback requests).
- **Revision ceiling:** a queue record with `rev >= 0x8000_0000` is ignored (a hostile writer could otherwise freeze the room's queue).
- **Record trust:** the daemon only delivers room records valid for their epoch; acting records `member/<k>/queue` are accepted from whoever wrote them
  and the highest revision wins, as for playback. A member that is not the authority can write `member/<me>/queue` (it is its own scope) with a high
  revision and make others follow it until the authority writes a higher one. Mitigation not built: accept an acting queue record only from the member
  the current authority computation names.
- **Acks table:** 12 senders; a thirteenth pushes out the oldest, whose retry (only if its request crosses 12 other senders' applied requests) could be applied twice.
- **Sizes:** requests are bounded by the reliable-message limit; the record by `MAX_RECORD`.
- **Not covered by the wire tests:** a malicious authority; fuzzing of the decoders (tests cover truncation at every length, trailing bytes, version, duplicate ids).
