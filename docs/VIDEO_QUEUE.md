# The room's shared queue

The video panel's queue (`docs/VIDEO_PANEL.md`) is held by the room, next to the playback record, so everyone in the room
sees one list, edits it, and the room moves on to the next entry once when a film ends. Code: `crates/prim-cowatch/src/queue.rs`
(record, rules, wire), `crates/prim-cowatch/src/machine/qmachine.rs` (the machine's half), `native/src/cowatch.rs` (what GDScript
calls), `client/media/video_panel/playlist.gd` (the panel's view). Tests: `crates/prim-cowatch/tests/queue.rs`,
`crates/prim-cowatch/tests/queue_check1.rs` (one test per finding of the outside check, with the finding's number), `crates/prim-cowatch/tests/faults.rs` (coordinator loss, split brain, hostile members),
`tools/test-video-queue-view.gd`, and the real-film solo and pair runs in `tools/test-video-panel-film.py`.

## The switch (on by default since 2026-12-23)

The shared queue is **on**. `PRIM_SHARED_QUEUE=0` (or `false`) in the environment, or a line `shared_queue = false` in
`<config dir>/prim/experiments.conf`, turns it off; the environment variable, when set, wins. Code: `prim_watch::host::shared_queue_enabled`,
`Config::shared_queue`, `ArbConfig::shared_queue`. With it off a client sends no queue request, its panel keeps a local list (only the client
that loaded the current film advances it), and its arbiter answers any queue request with "bad request". Test: `tests/queue_gate.rs`.

It was off by default until the coordinator became the only writer (S, queue item cowatch-authority-design): the earlier design let a
member with a player act as the leader when the coordinator had none, and its records could roll the room back (finding P1).

## Shape (2026-12-23: the coordinator's arbiter is the only writer)

- One **record**, `room/queue`, written only by the coordinator's **arbiter** (`crates/prim-cowatch/src/arbiter.rs`), the process that
  `prim session` runs beside every daemon whether or not it plays anything (`docs/room/WATCH.md`, "Who writes the film"). The room
  key is fenced by (generation, term) and survives a coordinator handoff; the new arbiter rewrites it under its own epoch. There
  are no member-scope queue or playback records, no acting leader, no ghosts and no capability records any more.
- Edits are **requests** to the coordinator's arbiter on app channel 103 (`CH_ARBITER`), bound to its (generation, term, holder). The
  arbiter applies them in arrival order, writes the record, and answers on channel 101 once the daemon has taken the write. A pending
  request is re-sent at once, with the same id, when the coordinator changes.
- Anyone in the room may edit. There is no owner and no host-only switch yet.
- Each player writes `member/<me>/cowseen` (film id, the record versions it applied, its state). The arbiter advances on these
  reports; every client compares them to see who shows another film.

## Record (`queue`, version 2)

All integers little-endian, decoders strict (exact length, unknown bits and kinds rejected, trailing bytes rejected).

```
u8   version = 2      (version 1 had `u32 cur_rev` where `cur_film` is)
u32  rev            queue revision: strictly increasing across writers (a new writer starts above the highest it has seen)
u8   flags          bits 0-1 repeat (0 off, 1 all, 2 one; 3 invalid), bit 2 shuffle, others zero
u32  next_id        the id the next entry gets (ids are never reused within a record's history)
u32  cur            the playing entry's id, 0 when none of the queue is playing
u64  cur_film       the film id of the playback record that carries `cur` (see Advance; 0 when none)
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
above it is hostile or corrupt and is ignored; an add that would reach it is refused as "full"). A record of a version other than 2 is not
read (see "Newer records").

## Requests (control channel, kind 3 and 4)

Control messages are `u8 (version 1 << 4 | kind)`. Kinds 1 and 2 are the playback request and reply; 3 and 4 are new.

```
kind 3  queue request   u32 req_id, AuthKey (u32 generation, u32 term, key[32] holder), op
kind 4  queue reply     u32 req_id, u8 status, u32 rev, u32 id
kind 5  playback request for a film: like kind 1 with `u32 tag` after the AuthKey, a seek and/or pause only (never a source).
        `tag` = FNV-1a of the film's kind and source (`wire::source_tag`). The authority answers BadRequest and applies nothing when
        the film now playing has another tag (the film id names the playing, so a replay of the same link is another film).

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

1. **One writer.** Only the coordinator's arbiter writes the record; players only send requests.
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
4. **Advance exactly once per end.** Only the arbiter advances, once per film id, and only when a present member reports `Ended`
   for the film the playback record carries (its `cowseen`), the queue's `cur_film` is that film, and the room's projected position is
   within 4 s of the length (a lying or stale report early in the film moves nothing; a late report for the previous film moves nothing). An `Ended` report is
   believed once the player has shown a live state under its load token, or once it has stood for 400 ms (so a state the previous film
   left in mpv's observed properties, read under the new token for a frame or two, is not the new film's end; the client also holds
   "ended" back for 3 frames after "file loaded" and ignores an end-of-file event that arrives while a load is pending). Advancing mints a new film id, writes the queue (new `cur`, `cur_film`) and
   then the playback record with that film id. If an authority goes between the two, the next one sees a playing entry whose
   playback has not landed and writes it (before it writes anything about the old film), and does not advance again.
   A member that becomes the authority after the film ended acts on that end once.
5. **The queue is not lost with its coordinator.** The room record is fenced by (generation, term) and stays in the room across a
   handoff; the new arbiter continues from the greatest record and rewrites it under its epoch. After a **partition heals**, the
   winning claim's records win whole: the losing side's edits, even ones its members were told "applied", are lost, and while the
   room was split every client said so (`View::sync`; `tests/faults.rs`). Nothing merges them.
6. **Caps are refusals, not truncation.** A request that would exceed 50 entries, 600 bytes per link or the worst-case record size changes nothing and is answered
   "full", "bad link" or "too large"; the panel shows a message.
7. **A new film not from the queue takes the queue off the screen.** A playback request with a source other than the playing entry's
   (an older client's, or `prim watch`) clears `cur`; the entries stay.
8. **Views reconcile to the record.** The panel draws the record plus its own unanswered adds as dimmed rows; an answer or refusal removes them.
   A reply counts only when it comes from the member the request was sent to (the current authority) and carries numbers below `0x8000_0000`.
9. **A film that ends after the round is over does not restart the round.** With every entry played and repeat not "all", an advance
   starts nothing; a film that was loaded from outside the queue and ends does not replay the queue from the top.
10. **The queue does not stall behind one player.** The arbiter also advances when every present player on the film reports it failed
    (reloads used up). One player that cannot open a link does not skip it for the others.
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

The 2026-12-23 change is not wire-compatible with earlier builds (intent version 2, queue version 2, requests on channel 103).
A room should run one build; an older client in the room sees records it cannot read and keeps its own view.

## For a protocol or security reviewer

- **Any member can change the queue and make every member's player open a link.** That was already true of playback requests; the queue
  adds persistence (a link stays until removed) and volume (50 links). The receiving side does not filter URL schemes beyond the existing
  `prim_watch::player` normalisation; links go to mpv/yt-dlp unchanged. File sources (`kind 2`) are refused in queue adds (BadRequest):
  a file name means something else on every machine. Playback requests with `kind 2` still pass as before.
- **The sender is the authenticated transport sender**, never a field in the request, so a member cannot spoof another sender's request ids.
- **Request ids and numbers:** the decoder rejects `next_id`, acks and revisions at or above `0x8000_0000`; `Add` refuses before an id could overflow.
- **Request id seeding:** `next_req` starts from the process start time (10 ms units) so a restarted member's ids are above what the record remembers; if
  not, the answer is "stale" with the last applied id and the sender re-sends above it (same mechanism as playback requests).
- **Revision ceiling:** a queue record with `rev >= 0x8000_0000` is ignored (a hostile writer could otherwise freeze the room's queue).
- **Record trust:** the daemon only delivers room records valid for their epoch, and only the claim's holder writes them; members
  write only their own `cowseen`. A hostile coordinator can still do anything to the queue.
- **Acks table:** 12 senders; a thirteenth pushes out the oldest, whose retry (only if its request crosses 12 other senders' applied requests) could be applied twice.
- **Sizes:** requests are bounded by the reliable-message limit; the record by the worst-case rule above.
- **Replies:** only from the coordinator a request was sent to, for playback and queue requests alike.
- **Not covered by the wire tests:** a malicious authority; fuzzing of the decoders (tests cover truncation at every length, trailing bytes, version, duplicate ids).
