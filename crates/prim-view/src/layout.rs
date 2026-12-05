//! Where everything sits. The panel has one size and every slot has one rectangle, whatever
//! the state: this is what "no reflow" means, and it is computed here once so every renderer
//! (Godot Controls, the mockup) only copies it.
//!
//! Top to bottom: two notices, the tab bar, `ROWS` row slots, the pager. A page never has
//! more than `ROWS` rows: that is the slot budget, and why nothing scrolls.

use crate::tree::*;

/// 830 x 564 is the ratio of the menu panel Basis uses (1500 x 1020): the same shape fills about
/// three quarters of a desktop window's height and sits as 0.75 x 0.51 m in the headset.
pub const WIDTH: i32 = 830;
pub const PAD: i32 = 12;
pub const GAP: i32 = 6;
pub const NOTICE_H: i32 = 44;
pub const TAB_H: i32 = 48;
/// A row is 32 units: drawn at the 76%-of-the-window scale (about 1.45 at 1080p) that is about 48 px,
/// Basis's row.
pub const ROW_H: i32 = 32;
pub const PAGER_H: i32 = 44;
/// Rows per page.
pub const ROWS: usize = 9;
/// People on the first page of the volumes tab (it also holds the media and voice volumes) and on
/// each later page.
pub const PEOPLE_FIRST_PAGE: usize = ROWS - 3;
pub const PEOPLE_PER_PAGE: usize = ROWS;

pub fn height() -> i32 {
    // pad, notice, notice, tabs, rows, pager, pad, with gaps between
    PAD + NOTICE_H + GAP + NOTICE_H + GAP + TAB_H + GAP + (ROWS as i32 * ROW_H + (ROWS as i32 - 1) * GAP) + GAP + PAGER_H + PAD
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
    let inner = WIDTH - 2 * PAD;
    t.root.rect = r(0, 0, WIDTH, t.height);
    let mut y = PAD;
    for g in t.root.children.iter_mut() {
        match g.id.as_str() {
            "voice.status" => {
                let h = 2 * NOTICE_H + GAP;
                g.rect = r(PAD, y, inner, h);
                for (i, n) in g.children.iter_mut().enumerate() {
                    n.rect = r(PAD, y + i as i32 * (NOTICE_H + GAP), inner, NOTICE_H);
                }
                y += h + GAP;
            }
            "voice.tabs" => {
                g.rect = r(PAD, y, inner, TAB_H);
                split_h(g.rect, &mut g.children);
                y += TAB_H + GAP;
            }
            "voice.page" => {
                let h = ROWS as i32 * ROW_H + (ROWS as i32 - 1) * GAP;
                g.rect = r(PAD, y, inner, h);
                for (i, row) in g.children.iter_mut().enumerate() {
                    row.rect = r(PAD, y + i as i32 * (ROW_H + GAP), inner, ROW_H);
                    let outer = row.rect;
                    split_h(outer, &mut row.children);
                }
                y += h + GAP;
            }
            "voice.pager" => {
                g.rect = r(PAD, y, inner, PAGER_H);
                split_h(g.rect, &mut g.children);
                y += PAGER_H + GAP;
            }
            _ => {}
        }
    }
}
