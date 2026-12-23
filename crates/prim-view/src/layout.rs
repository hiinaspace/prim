//! Where everything sits. The panel has one size and every slot has one rectangle, whatever
//! the state: this is what "no reflow" means, and it is computed here once so every renderer
//! (Godot Controls, the mockup) only copies it.
//!
//! Top to bottom: two notices, the tab bar, `ROWS` row slots, the pager. A page never has
//! more than `ROWS` rows: that is the slot budget, and why nothing scrolls.
//!
//! (sketch C) A left rail and a content column, with a quick bar on top.
//!
//! ```text
//!   +-----------------------------------------------+
//!   | title ............................ [ Mic: Live ]|   quick bar (always there)
//!   +--------+--------------------------------------+
//!   | Home   | notice / notice                      |
//!   | Avatars| row x9 (44 units)                    |
//!   | Worlds | ...                                  |
//!   | Film   | pager                                |
//!   | ...    |                                      |
//!   +--------+--------------------------------------+
//! ```
//! 900 units wide: 0.9 m in the headset, so a unit is a millimetre and a 44 unit row is 44 mm,
//! 3.9 degrees tall at 0.65 m.

use crate::tree::*;


pub const WIDTH: i32 = 900;
pub const PAD: i32 = 12;
pub const GAP: i32 = 6;
pub const RAIL_W: i32 = 184;
pub const QUICK_H: i32 = 60;
pub const NOTICE_H: i32 = 36;
pub const TAB_H: i32 = 52;
pub const ROW_H: i32 = 44;
pub const PAGER_H: i32 = 48;
/// Rows per page.
pub const ROWS: usize = 9;
pub const PEOPLE_FIRST_PAGE: usize = ROWS - 3;
pub const PEOPLE_PER_PAGE: usize = ROWS;

fn content_h() -> i32 {
    2 * NOTICE_H + GAP + GAP + (ROWS as i32 * ROW_H + (ROWS as i32 - 1) * GAP) + GAP + PAGER_H
}

pub fn height() -> i32 {
    PAD + QUICK_H + GAP + content_h() + PAD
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
    t.root.rect = r(0, 0, WIDTH, t.height);
    let cx = PAD + RAIL_W + GAP; // the content column
    let cw = WIDTH - PAD - cx;
    let body_y = PAD + QUICK_H + GAP;
    let mut y = body_y;
    for g in t.root.children.iter_mut() {
        match g.id.as_str() {
            "voice.quick" => {
                g.rect = r(PAD, PAD, WIDTH - 2 * PAD, QUICK_H);
                split_h(g.rect, &mut g.children);
            }
            "voice.status" => {
                let h = 2 * NOTICE_H + GAP;
                g.rect = r(cx, y, cw, h);
                for (i, n) in g.children.iter_mut().enumerate() {
                    n.rect = r(cx, y + i as i32 * (NOTICE_H + GAP), cw, NOTICE_H);
                }
                y += h + GAP;
            }
            "voice.tabs" => {
                // the rail: one button under another
                let h = content_h();
                g.rect = r(PAD, body_y, RAIL_W, h);
                for (i, n) in g.children.iter_mut().enumerate() {
                    n.rect = r(PAD, body_y + i as i32 * (TAB_H + GAP), RAIL_W, TAB_H);
                }
            }
            "voice.page" => {
                let h = ROWS as i32 * ROW_H + (ROWS as i32 - 1) * GAP;
                g.rect = r(cx, y, cw, h);
                for (i, row) in g.children.iter_mut().enumerate() {
                    row.rect = r(cx, y + i as i32 * (ROW_H + GAP), cw, ROW_H);
                    let outer = row.rect;
                    split_h(outer, &mut row.children);
                }
                y += h + GAP;
            }
            "voice.pager" => {
                g.rect = r(cx, y, cw, PAGER_H);
                split_h(g.rect, &mut g.children);
                y += PAGER_H + GAP;
            }
            _ => {}
        }
    }
}
