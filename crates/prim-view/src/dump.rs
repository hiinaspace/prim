//! A plain-text dump of a `UiTree`, one line per node: what a person would see and could press.
//!
//! The Godot binder dumps the real Control tree in the same format (`client/ui/voice_panel.gd`,
//! `dump()`), and the headless test requires the two to be equal. The rules here are the
//! contract between the two: each side computes them on its own from its own data (the tree's
//! fields here, the Controls' own text, state and rectangle there).
//!
//!   id | role | enabled(1/0) | value | text | x,y,w,h | draw
//!
//! `value` is the state word or number a Control holds; `text` is the text it shows; `draw` is
//! what the Control paints beyond that, so a renderer that gets it wrong cannot pass on the
//! numbers alone: a meter's fill, peak and mark positions as fractions of its bar (two decimals),
//! and `pending` on a toggle whose request is outstanding.

use crate::tree::*;

pub fn role_name(r: Role) -> &'static str {
    match r {
        Role::Group => "group",
        Role::Label => "label",
        Role::Notice => "notice",
        Role::Button => "button",
        Role::Toggle => "toggle",
        Role::Slider => "slider",
        Role::Meter => "meter",
        Role::Tab => "tab",
        Role::Select => "select",
        Role::Field => "field",
    }
}

fn clean(s: &str) -> String {
    s.replace(['|', '\n'], " ")
}

pub fn value_of(n: &Node) -> String {
    match (n.role, &n.value) {
        (Role::Toggle, Value::Bool(true)) => "on".into(),
        (Role::Toggle, Value::Bool(false)) => "off".into(),
        (Role::Toggle, Value::Unknown) => "unknown".into(),
        (Role::Tab, Value::Bool(true)) => "selected".into(),
        (Role::Slider, Value::Number(v)) => format!("{}", v.round() as i64),
        // what the bar holds: a reading below the scale sits at its floor
        (Role::Meter, Value::Number(v)) => match &n.range {
            Some(r) => format!("{:.1}", v.clamp(r.min, r.max)),
            None => format!("{v:.1}"),
        },
        (Role::Meter, _) => "none".into(),
        (Role::Select, Value::Text(s)) => s.clone(),
        (Role::Field, Value::Text(s)) => s.clone(),
        _ => String::new(),
    }
}

pub fn text_of(n: &Node) -> String {
    match n.role {
        Role::Notice | Role::Label => n.text.clone(),
        Role::Toggle | Role::Select => format!("{}: {}", n.label, n.text),
        Role::Button | Role::Tab | Role::Field => n.label.clone(),
        Role::Slider => format!("{} {}", n.label, n.text),
        Role::Meter => format!("{} {}", n.label, n.text).trim().to_string(),
        Role::Group => String::new(),
    }
}

fn frac(r: &Range, v: f64) -> String {
    format!("{:.2}", ((v - r.min) / (r.max - r.min)).clamp(0.0, 1.0))
}

pub fn draw_of(n: &Node) -> String {
    match n.role {
        Role::Toggle if n.pending => "pending".into(),
        Role::Field if !n.actions.contains(&Action::SetText) => "readonly".into(),
        Role::Meter => {
            let Some(r) = &n.range else { return String::new() };
            let fill = match &n.value {
                Value::Number(v) => frac(r, *v),
                _ => "none".into(),
            };
            let peak = match (&n.value, n.secondary) {
                (Value::Number(_), Some(p)) => frac(r, p),
                _ => "none".into(),
            };
            let marks: Vec<String> = r.notches.iter().map(|m| frac(r, *m)).collect();
            format!("fill={fill};peak={peak};marks={}", marks.join(","))
        }
        _ => String::new(),
    }
}

pub fn line(n: &Node) -> String {
    format!(
        "{}|{}|{}|{}|{}|{},{},{},{}|{}",
        n.id,
        role_name(n.role),
        n.enabled as u8,
        clean(&value_of(n)),
        clean(&text_of(n)),
        n.rect.x,
        n.rect.y,
        n.rect.w,
        n.rect.h,
        draw_of(n)
    )
}

/// The first line is the panel: size, tab, page and page count.
pub fn dump(t: &UiTree) -> Vec<String> {
    let mut out = vec![format!("panel|{}x{}|{}|{}/{}|bg={:.2}", t.width, t.height, t.tab, t.page + 1, t.pages, t.background)];
    t.root.walk(&mut |n| out.push(line(n)));
    out.push(hud_line(&t.hud));
    out
}

/// `hud|kind|visible|opacity|reason|text`: what the hint draws (opacity to two decimals).
pub fn hud_line(h: &Hud) -> String {
    format!("hud|{}|{}|{:.2}|{}|{}", h.kind, h.visible as u8, h.opacity, h.reason, clean(&h.text))
}
