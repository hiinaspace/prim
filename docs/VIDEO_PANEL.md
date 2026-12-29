# Video panel

A world-space control panel for the room's film, in the style of VizVid's separated control panel: a URL field, play/pause,
a seek bar with elapsed and total time, the title, a volume slider and a queue with reorder and skip. Code is under
`client/media/video_panel/` and is separable: `video_panel.gd` is the Control (it only needs an object shaped like
`RoomVideo`), `playlist.gd` the queue model, `panel_host.gd` the quad, placement and mouse path.

The queue is the room's: `docs/VIDEO_QUEUE.md` has the record, the requests and the invariants. Against a playback host that
predates the queue the panel keeps its own list, as before.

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
- At end of file the room moves to the next entry, once, for everyone: the coordinator's arbiter advances the room's queue on the members' end reports (`docs/room/WATCH.md`, "Who writes the film"). (With
  a local list, only the client that loaded the ended entry advances.) If a film is loaded that is not the playing entry, the
  queue stops claiming it.
- The room's shared queue is on by default since 2026-12-23 (`PRIM_SHARED_QUEUE=0` turns it off; see VIDEO_QUEUE.md, "The switch"). With it off the panel keeps its own list and only the client that loaded the film advances it.
- When members see different films, or nobody runs the room's film, the warning ("2 people see a different video", "No one is running the queue") takes the title's place (`room_video.gd` `sync_text`). Plain first version; its look is S's call.
- Limits: 50 entries and 4096 bytes (worst case, see VIDEO_QUEUE.md) in the room's queue (a refusal is shown in the panel); the local list stops at the same 50. Titles come from the
  file name or YouTube id.

## Differences from VizVid, and why

| VizVid | Here | Why |
| --- | --- | --- |
| Separate main bar, gear panel and playlist panel, three canvases | One panel: queue above, bar below | One placement marker and one laser target; the gear's contents are mostly not Prim's to have |
| Enter in the field does nothing when the confirm buttons exist | Desktop Enter adds; VR Enter fills the field | Typing then Enter is what a desktop user expects; in VR the keyboard's Enter has no other job |
| No queue reorder | Up/down per entry | Asked for in this round |
| Entries leave the queue when played | The queue keeps played entries (dimmed) with a current marker | Previous, repeat and shuffle need them |
| Stop, Re-Sync, AB loop, speed, sync delay, language, history, auto volume | Not built | Prim's cowatch owns sync; there is no unload or rate user command |
| Synced queue, owner last-writer-wins | A room-held queue, edits serialised by the playback authority, anyone may edit | `docs/VIDEO_QUEUE.md` |
| Comfortaa font, SDF rounded sprites | Comfortaa (SIL OFL 1.1, bundled in `fonts/`), StyleBoxFlat and drawn glyphs | No VizVid sprites; colours and metrics measured from the reference (37424F body, 87E2E5 accent) |
| 2.8 m x 0.15 m bar, 10 cm entries | 2.0 m x 1.09 m panel, 10 cm entries, 1 unit = 1 mm | One quad; entry height and the seek track match |

## Layout, theme and tokens

The panel is built from containers and one `Theme` (`client/ui/theme/`): `tokens.gd` is the single table of values (spacing scale
4/8/12/16/24/32, radii 16/32/pill, border 4, control heights 88/100, type sizes 28/36/44/48, palette), `panel_theme.gd` builds the
Theme from it with one type variation per role (`Heading`, `Row`, `RowCurrent`, `IconButton`, `Field`, ...). Nodes name a role
(`theme_type_variation`) and containers place them; there are no per-node overrides except where a comment says why. The unit is
1 panel pixel = 1 mm at the default width, so a token is also a physical size.

`tools/test-video-panel-grid.gd` walks the control tree and asserts that every separation, margin and radius in use is a token,
that siblings in a row share a height and a vertical centre, that the queue panel and the bar share their inner left and right
edges, and that nothing touches the panel edge. `PRIM_GRID_FAULT=offgrid` puts an off-grid margin in and the test goes red.
`debug_grid.gd` draws the same boxes over the panel (`show_grid(true)`), see `review/video-panel/spacing-overlay.webp`.

Why the old layout looked inconsistent: the first panel was drawn from absolute rectangles and about 40 per-node `add_theme_*_override`
calls and hand-built `StyleBoxFlat`s with their own numbers, so no two places shared a value except by copying it. The existing
menus do not have this problem only because they have almost no layout of their own: `vr_menu.gd`, `room_menu.gd` and `mute_hud.gd` draw
through the native `PrimMenu`/quad path (no Control layout at all), `voice_panel.gd` is one native menu with one Theme and a few
overrides, and `vr_keyboard.gd` has about 18 overrides. None use containers.

Converting `VrMenu` pages and the room window would mean: moving the menu's colours, font sizes and paddings into `tokens.gd`
(the palette there is the video panel's, so the menus would need their own palette block or a shared one), building their pages from
`VBoxContainer`/`HBoxContainer` with type variations instead of native rows, and teaching the native `PrimMenu` to take a Theme or
replacing it by Controls in a SubViewport (the video panel's route). The VR laser path (`add_world_surface`) already takes a Control, so the
panel route works for them; the native route would not use the Theme at all.
