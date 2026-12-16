# Video panel

A world-space control panel for the room's film, in the style of VizVid's separated control panel: a URL field, play/pause,
a seek bar with elapsed and total time, the title, a volume slider and a queue with reorder and skip. Code is under
`client/media/video_panel/` and is separable: `video_panel.gd` is the Control (it only needs an object shaped like
`RoomVideo`), `playlist.gd` the queue model, `panel_host.gd` the quad, placement and mouse path.

The queue is local to each client for now (see "Playlist sync" below).

## Where it appears

- A world marks the spot with a `video_panel` node (`docs/PRIM_WORLD.md`): the node is the panel's centre, +Z faces the
  people using it, `width` in metres (default 2.0, height follows at 1090/2000).
- A world with a screen and no marker gets the panel behind the audience, 1.5 times the spawn-to-screen distance back, turned
  to face the screen, its lower edge 0.55 m off the floor (VizVid's own height under the screen).
- A world with neither (no screen) has no panel.
- The shipped test world "Video panel test" (Menu, Worlds) is the greybox room with a marker on the left wall.

## Input

One pointer system. In the headset the panel is a "world surface" of `ui/vr_menu.gd` (`add_world_surface`): the same two
lasers, trigger hysteresis, one-hand-owns-a-press rule and keyboard as the menu, whether the menu is open or not. The URL field is
read-only there and asks for the keyboard (`request_text`, then `commit_field`). On the desktop the mouse cursor is cast
through the camera onto the quad and becomes mouse events in the panel's viewport; the left button is free (right-drag looks).
While the URL field has focus the keys go to it and the walking keys stand down (group `menu_open`); Esc or a click elsewhere
gives them back.

## Queue behaviour

- Adding: type or paste a link, then pick one of three buttons: play now, play next, add to the end. Desktop Enter adds
  (and plays when nothing is playing). In the headset Enter on the keyboard only fills the field; the buttons choose.
- When nothing is playing, a new link plays at once whichever button.
- Click an entry to play it. Per entry: move up, move down, remove. Header: repeat (off, all, one), shuffle, clear, page up and down.
- At end of file the next entry loads, once, and only on the client that loaded the ended entry. If somebody else loads
  something into the room the panel stops claiming the playing entry (nothing advances on their end).
- Limits: 200 entries; titles come from the file name or YouTube id.

## Differences from VizVid, and why

| VizVid | Here | Why |
| --- | --- | --- |
| Separate main bar, gear panel and playlist panel, three canvases | One panel: queue above, bar below | One placement marker and one laser target; the gear's contents are mostly not Prim's to have |
| Enter in the field does nothing when the confirm buttons exist | Desktop Enter adds; VR Enter fills the field | Typing then Enter is what a desktop user expects; in VR the keyboard's Enter has no other job |
| No queue reorder | Up/down per entry | Asked for in this round |
| Entries leave the queue when played | The queue keeps played entries (dimmed) with a current marker | Previous, repeat and shuffle need them |
| Stop, Re-Sync, AB loop, speed, sync delay, language, history, auto volume | Not built | Prim's cowatch owns sync; there is no unload or rate user command |
| Synced queue, owner last-writer-wins | Local queue | Needs a protocol decision (below) |
| Comfortaa font, SDF rounded sprites | Default font, StyleBoxFlat | Asset reuse needs S's call (the font is OFL, would add a file); everything else is colour-matched (37424F body, 87E2E5 accent) |
| 2.8 m x 0.15 m bar, 10 cm entries | 2.0 m x 1.09 m panel, 10 cm entries, 1 unit = 1 mm | One quad; entry height and the 2 cm seek track match |

## Playlist sync: the design question

The film itself is shared through prim-cowatch: durable records `room/playback` and `member/<me>/playback`, and absolute,
idempotent requests on channel 101 (`{source?, paused?, seek_ms?}`). A shared queue needs operations that are not idempotent
(append, remove, move), so it is not one more field on those requests.

Options:

1. Keep it local (this round). Cheap and safe; two people in a room each see their own list, and only the client that
   loaded an entry advances it.
2. A durable `room/queue` record (ordered entries, each with an id, url and who added it, capped at about 4 KiB) edited by new
   `QueueOp` requests (append, remove, move, clear) that the room authority serialises, deduplicated by `(sender, req_id)`.
   The authority alone advances at end of file (exactly once, by the ended `rev`), by writing `room/playback` for the next entry.
3. Last-writer-wins whole-list writes from any member (VizVid's model). Simple, but concurrent edits silently lose entries.

Recommendation: option 2, with edit rights open to every member at first and a host-only switch later. It matches how
playback is already authoritative, keeps advance-once in one place, and makes the UI above unchanged; the panel's
`playlist.gd` becomes a view of the record.
