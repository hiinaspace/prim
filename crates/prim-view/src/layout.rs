//! Where everything sits. Each menu has one size and every slot has one rectangle, whatever the
//! owner's state: this is what "no reflow" means, and it is computed here once so every renderer
//! (Godot Controls, the mockup) only copies it.
//!
//! Two menus, in the split players know from VRChat and ChilloutVR:
//!
//! - The **Main Menu** (`UiTree::mode` "main"): a tab bar down the left (Room, Avatar, Worlds, Video,
//!   Settings) with the microphone button at its foot, and right of it the page: a header strip (the
//!   page's title, or the Settings sections Voice / Volumes / Advanced), `ROWS` row slots, two
//!   notices and the pager. A page never has more than `ROWS` rows: that is the slot budget, and why
//!   nothing scrolls.
//! - The **Quick Menu** ("quick"): two rows of big one-press tiles and a notice line. It is what Esc
//!   (desktop) or B/Y (headset, on that hand) opens; a tile that names a page opens the Main Menu there.
//!
//! Both use the same logical unit, so a renderer draws them at one scale (`UiTree::ref_height` is the
//! Main Menu's height in both); the headset draws each at its own metres per unit (ui/vr_menu.gd).

use crate::tree::*;

/// The Main Menu: 830 x 580 units, about the shape of Basis's menu panel (1500 x 1020) with a header.
pub const WIDTH: i32 = 830;
pub const PAD: i32 = 12;
pub const GAP: i32 = 6;
/// A notice line under the rows.
pub const NOTICE_H: i32 = 24;
/// A tab in the bar down the left, and the bar's width.
pub const TAB_H: i32 = 56;
pub const RAIL_W: i32 = 150;
/// The microphone button at the foot of the bar: tall enough to find without looking.
pub const MIC_H: i32 = 72;
/// The header strip over the rows: the page's title, or the Settings sections.
pub const HEAD_H: i32 = 40;
/// A row is 40 units. In the headset the Main Menu is 0.9 m across at 0.65 m (ui/vr_menu.gd): a row is
/// 43 mm, 3.8 degrees (the old menu's 32-unit row at 0.75 m and 0.6 m was 2.8 degrees).
pub const ROW_H: i32 = 40;
pub const PAGER_H: i32 = 36;
/// Rows per page.
pub const ROWS: usize = 9;
/// People on the first page of the volumes section (it also holds the media and voice volumes) and on
/// each later page.
pub const PEOPLE_FIRST_PAGE: usize = ROWS - 3;
pub const PEOPLE_PER_PAGE: usize = ROWS;

/// Where the page starts: right of the tab bar.
pub const CONTENT_X: i32 = PAD + RAIL_W + PAD;
/// The page's width.
pub const CONTENT_W: i32 = WIDTH - CONTENT_X - PAD;

/// The Quick Menu: 600 units wide, two rows of tiles 130 units tall and a notice line.
pub const QUICK_W: i32 = 600;
pub const QUICK_GAP: i32 = 8;
pub const TILE_H: i32 = 130;
pub const QUICK_NOTICE_H: i32 = 28;
/// Rows of tiles.
pub const QUICK_ROWS: usize = 2;

/// The Main Menu's height.
pub fn height() -> i32 {
    // pad, header, rows, notices, pager, pad, with gaps between
    PAD + HEAD_H + GAP + rows_h() + GAP + (2 * NOTICE_H + GAP) + GAP + PAGER_H + PAD
}

fn rows_h() -> i32 {
    ROWS as i32 * ROW_H + (ROWS as i32 - 1) * GAP
}

/// The Quick Menu's height.
pub fn quick_height() -> i32 {
    PAD + QUICK_ROWS as i32 * TILE_H + (QUICK_ROWS as i32 - 1) * QUICK_GAP + QUICK_GAP + QUICK_NOTICE_H + PAD
}

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}

/// Split `outer` side by side by the children's weights.
fn split_h(outer: Rect, kids: &mut [Node], gap: i32) {
    if kids.is_empty() {
        return;
    }
    let total: i32 = kids.iter().map(|k| k.weight.max(1) as i32).sum();
    let gaps = gap * (kids.len() as i32 - 1);
    let avail = outer.w - gaps;
    let mut x = outer.x;
    let n = kids.len();
    for (i, k) in kids.iter_mut().enumerate() {
        // The last one takes the rounding remainder, so the row always ends where it should.
        let w = if i + 1 == n { outer.x + outer.w - x } else { avail * k.weight.max(1) as i32 / total };
        k.rect = r(x, outer.y, w, outer.h);
        x += w + gap;
    }
}

/// Give every node in the tree its rectangle.
pub fn apply(t: &mut UiTree) {
    t.ref_width = WIDTH;
    t.ref_height = height();
    if t.mode == "quick" {
        return apply_quick(t);
    }
    t.width = WIDTH;
    t.height = height();
    t.root.rect = r(0, 0, WIDTH, t.height);
    let mut y = PAD;
    let h = t.height;
    for g in t.root.children.iter_mut() {
        match g.id.as_str() {
            "voice.tabs" => {
                g.rect = r(PAD, PAD, RAIL_W, h - 2 * PAD - MIC_H - GAP);
                for (i, n) in g.children.iter_mut().enumerate() {
                    n.rect = r(PAD, PAD + i as i32 * (TAB_H + GAP), RAIL_W, TAB_H);
                }
            }
            "voice.micbar" => {
                g.rect = r(PAD, h - PAD - MIC_H, RAIL_W, MIC_H);
                for n in g.children.iter_mut() {
                    n.rect = g.rect;
                }
            }
            "voice.head" => {
                g.rect = r(CONTENT_X, y, CONTENT_W, HEAD_H);
                split_h(g.rect, &mut g.children, GAP);
                y += HEAD_H + GAP;
            }
            "voice.page" => {
                g.rect = r(CONTENT_X, y, CONTENT_W, rows_h());
                for (i, row) in g.children.iter_mut().enumerate() {
                    row.rect = r(CONTENT_X, y + i as i32 * (ROW_H + GAP), CONTENT_W, ROW_H);
                    let outer = row.rect;
                    split_h(outer, &mut row.children, GAP);
                }
                y += rows_h() + GAP;
            }
            "voice.status" => {
                let nh = 2 * NOTICE_H + GAP;
                g.rect = r(CONTENT_X, y, CONTENT_W, nh);
                let one = g.children.len() == 1;
                for (i, n) in g.children.iter_mut().enumerate() {
                    // A page with one thing to say (Advanced) gives it both lines.
                    n.rect = if one { g.rect } else { r(CONTENT_X, y + i as i32 * (NOTICE_H + GAP), CONTENT_W, NOTICE_H) };
                }
                y += nh + GAP;
            }
            "voice.pager" => {
                g.rect = r(CONTENT_X, y, CONTENT_W, PAGER_H);
                split_h(g.rect, &mut g.children, GAP);
                y += PAGER_H + GAP;
            }
            _ => {}
        }
    }
}

fn apply_quick(t: &mut UiTree) {
    t.width = QUICK_W;
    t.height = quick_height();
    t.root.rect = r(0, 0, QUICK_W, t.height);
    let inner = QUICK_W - 2 * PAD;
    let mut y = PAD;
    for g in t.root.children.iter_mut() {
        match g.id.as_str() {
            "quick.tiles" => {
                let h = QUICK_ROWS as i32 * TILE_H + (QUICK_ROWS as i32 - 1) * QUICK_GAP;
                g.rect = r(PAD, y, inner, h);
                for (i, row) in g.children.iter_mut().enumerate() {
                    row.rect = r(PAD, y + i as i32 * (TILE_H + QUICK_GAP), inner, TILE_H);
                    let outer = row.rect;
                    split_h(outer, &mut row.children, QUICK_GAP);
                }
                y += h + QUICK_GAP;
            }
            "quick.status" => {
                g.rect = r(PAD, y, inner, QUICK_NOTICE_H);
                for n in g.children.iter_mut() {
                    n.rect = g.rect;
                }
                y += QUICK_NOTICE_H + QUICK_GAP;
            }
            _ => {}
        }
    }
}

/// The headset's sizes (ui/vr_menu.gd draws with the same numbers): the Main Menu is `VR_MAIN_WIDTH_M` across,
/// opened `VR_MAIN_DIST_M` ahead of the head; the Quick Menu is `VR_QUICK_WIDTH_M` across, held about
/// `VR_QUICK_DIST_M` from the eyes (a forearm raised to look at it).
pub const VR_MAIN_WIDTH_M: f64 = 0.9;
pub const VR_MAIN_DIST_M: f64 = 0.65;
pub const VR_QUICK_WIDTH_M: f64 = 0.36;
pub const VR_QUICK_DIST_M: f64 = 0.45;

/// The angle in degrees `units` of a menu `width_units` wide subtends when the menu is `width_m` across at `dist_m`.
pub fn vr_degrees(units: i32, width_units: i32, width_m: f64, dist_m: f64) -> f64 {
    let m = units as f64 * width_m / width_units as f64;
    2.0 * (m / 2.0 / dist_m).atan().to_degrees()
}
