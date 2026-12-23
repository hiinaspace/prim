//! Where everything sits. The panel has one size and every slot has one rectangle, whatever
//! the state: this is what "no reflow" means, and it is computed here once so every renderer
//! (Godot Controls, the mockup) only copies it.
//!
//! Top to bottom: two notices, the tab bar, `ROWS` row slots, the pager. A page never has
//! more than `ROWS` rows: that is the slot budget, and why nothing scrolls.

use crate::tree::*;

/// 830 x 534: about the ratio of the menu panel Basis uses (1500 x 1020), a little wider. Sketch B: a tab bar down the left
/// that is always there (Room, Avatar, Worlds, Film, Settings) with the microphone button under it, then the page.
pub const WIDTH: i32 = 830;
pub const PAD: i32 = 12;
pub const GAP: i32 = 6;
pub const NOTICE_H: i32 = 22;
/// A tab in the bar down the left, and the bar's width.
pub const TAB_H: i32 = 56;
pub const RAIL_W: i32 = 150;
/// The microphone button under the tabs: tall enough to find without looking.
pub const MIC_H: i32 = 72;
/// A row is 40 units: at 0.9 m across the headset quad that is 43 mm (3.8 degrees at 0.65 m), 1.4 times the old 32.
pub const ROW_H: i32 = 40;
pub const PAGER_H: i32 = 40;
/// Rows per page.
pub const ROWS: usize = 9;
/// People on the first page of the volumes section (it also holds the media and voice volumes) and on
/// each later page.
pub const PEOPLE_FIRST_PAGE: usize = ROWS - 3;
pub const PEOPLE_PER_PAGE: usize = ROWS;

/// Where the page starts: right of the tab bar.
pub const CONTENT_X: i32 = PAD + RAIL_W + PAD;

pub fn height() -> i32 {
    // pad, rows, notices, pager, pad, with gaps between
    PAD + (ROWS as i32 * ROW_H + (ROWS as i32 - 1) * GAP) + GAP + (2 * NOTICE_H + GAP) + GAP + PAGER_H + PAD
}

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}

/// Split `outer` side by side by the children's weights.
fn split_h(outer: Rect, kids: &mut [Node]) {
    if kids.is_empty() {
        return;
    }
    let total: i32 = kids.iter().map(|k| k.weight.max(1) as i32).sum();
    let gaps = GAP * (kids.len() as i32 - 1);
    let avail = outer.w - gaps;
    let mut x = outer.x;
    let n = kids.len();
    for (i, k) in kids.iter_mut().enumerate() {
        // The last one takes the rounding remainder, so the row always ends where it should.
        let w = if i + 1 == n { outer.x + outer.w - x } else { avail * k.weight.max(1) as i32 / total };
        k.rect = r(x, outer.y, w, outer.h);
        x += w + GAP;
    }
}

/// Give every node in the tree its rectangle.
pub fn apply(t: &mut UiTree) {
    t.width = WIDTH;
    t.height = height();
    let cw = WIDTH - CONTENT_X - PAD;
    t.root.rect = r(0, 0, WIDTH, t.height);
    let mut y = PAD;
    for g in t.root.children.iter_mut() {
        match g.id.as_str() {
            "voice.tabs" => {
                g.rect = r(PAD, PAD, RAIL_W, t.height - 2 * PAD - MIC_H - GAP);
                for (i, n) in g.children.iter_mut().enumerate() {
                    n.rect = r(PAD, PAD + i as i32 * (TAB_H + GAP), RAIL_W, TAB_H);
                }
            }
            "voice.mic" => {
                g.rect = r(PAD, t.height - PAD - MIC_H, RAIL_W, MIC_H);
                for n in g.children.iter_mut() {
                    n.rect = g.rect;
                }
            }
            "voice.page" => {
                let h = ROWS as i32 * ROW_H + (ROWS as i32 - 1) * GAP;
                g.rect = r(CONTENT_X, y, cw, h);
                for (i, row) in g.children.iter_mut().enumerate() {
                    row.rect = r(CONTENT_X, y + i as i32 * (ROW_H + GAP), cw, ROW_H);
                    let outer = row.rect;
                    split_h(outer, &mut row.children);
                }
                y += h + GAP;
            }
            "voice.status" => {
                let h = 2 * NOTICE_H + GAP;
                g.rect = r(CONTENT_X, y, cw, h);
                for (i, n) in g.children.iter_mut().enumerate() {
                    n.rect = r(CONTENT_X, y + i as i32 * (NOTICE_H + GAP), cw, NOTICE_H);
                }
                y += h + GAP;
            }
            "voice.pager" => {
                g.rect = r(CONTENT_X, y, cw, PAGER_H);
                split_h(g.rect, &mut g.children);
                y += PAGER_H + GAP;
            }
            _ => {}
        }
    }
}
