extends RefCounted
## Design tokens for Prim's panels: one table of spacing, radius, border, type size and colour values, in the panel's own
## units (the video panel is 1 unit = 1 mm at its default width). `PanelTheme` (panel_theme.gd) turns them into one Theme;
## layout then comes from containers and that Theme, not from coordinates or per-node overrides.
##
## Where the numbers come from: VizVid's Default UI (Unity, 1 canvas unit = 1 mm at scale 0.001): control height 60 in a bar
## 150 tall (the bar's padding is 30 above and below: 0.2 of the bar), 20 between neighbours; queue entries 50 units at scale
## 0.002 = 100 mm with a 10 mm gap; colours 37424F body, 080D0C wells at 60 %, 87E2E5 accent. We keep the ratios and snap
## them to a 4-unit grid.

## The spacing scale. Every gap between siblings and every inner padding is one of these (the grid test asserts it).
const SP_1 := 4
const SP_2 := 8
const SP_3 := 12
const SP_4 := 16
const SP_5 := 24
const SP_6 := 32
const SPACING := [SP_1, SP_2, SP_3, SP_4, SP_5, SP_6]

## The queue's scroll bar is drawn over the right edge of its content: rows keep a gap and the bar's own width clear.
const SCROLLBAR := SP_6
const LIST_INSET_RIGHT := SP_4 + SCROLLBAR

## One corner radius per level; "pill" is a fully round end (half the control's height, clamped by Godot).
const R_SM := 16 # fields, wells, buttons
const R_MD := 32 # panels
const R_PILL := 999
const RADII := [0, R_SM, R_MD, R_PILL]

## One border width.
const BORDER := 4
const BORDERS := [0, BORDER]

## Control heights: the icon button, the queue row, the seek track's hit area.
const H_BUTTON := 88
const H_ROW := 100 # the title pill (VizVid: 100 mm); the buttons beside it are H_BUTTON, centred in the row
const H_FIELD := 88
const H_SEEK := 40
const SEEK_TRACK := 20

## Type sizes (the default font is Comfortaa).
const T_CAPTION := 28
const T_BODY := 36
const T_ROW := 44
const T_HEADING := 48

const C_BODY := Color("37424f")
const C_WELL := Color(0.031, 0.051, 0.047, 0.6)
const C_WELL_DEEP := Color("080d0c")
const C_ACCENT := Color("87e2e5")
const C_TEXT := Color.WHITE
const C_DIM := Color(1, 1, 1, 0.5)
const C_ERR := Color("ff9a8f")
const C_HOVER := Color(1, 1, 1, 0.14)
const C_PRESS := Color(1, 1, 1, 0.26)
