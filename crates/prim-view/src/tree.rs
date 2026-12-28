//! The UI as plain data. A renderer (Godot Controls, the mockup's React) draws this and sends
//! back `Event`s; it never decides what is enabled, pending or shown as live.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Group,
    Label,
    /// Text that owns reserved space: it may be empty but its lines are always laid out.
    Notice,
    Button,
    Toggle,
    Slider,
    Meter,
    /// A tab header: `value` is Bool(selected).
    Tab,
    /// A text box: `value` is Text(what it holds), `label` its placeholder; it is read-only
    /// unless the node has `Action::SetText`.
    Field,
    /// One of several options. Renderers choose the idiom (radios, stepper); VR has no dropdowns.
    Select,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", content = "v", rename_all = "snake_case")]
pub enum Value {
    None,
    /// The owner is not answering, so the value is not known (never drawn as on).
    Unknown,
    Bool(bool),
    Number(f64),
    Text(String),
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Normal,
    Info,
    Warn,
    Error,
    /// Something is live (open microphone, someone speaking).
    Live,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Press a button or toggle. On a disabled node it asks for the reason to be shown.
    Activate,
    SetValue,
    Select,
    SetText,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub unit: String,
    /// Values a renderer marks (100 % on a boost slider).
    pub notches: Vec<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OptionItem {
    pub id: String,
    pub label: String,
}

/// Where a node sits in the panel, in panel units (the top left is 0,0). The renderer puts the
/// control exactly here: nothing is laid out by the renderer, so nothing reflows.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn contains(&self, o: &Rect) -> bool {
        o.x >= self.x && o.y >= self.y && o.x + o.w <= self.x + self.w && o.y + o.h <= self.y + self.h
    }
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Node {
    /// Stable across states and renders: the key for events, tests and the Godot binding.
    pub id: String,
    pub role: Role,
    pub label: String,
    /// Content for labels and notices, the state word for toggles ("Live", "Muted").
    pub text: String,
    pub enabled: bool,
    /// Some(non-empty) exactly when `enabled` is false.
    pub disabled_reason: Option<String>,
    /// What the owner reports. A pending request never changes it.
    pub value: Value,
    /// What a pending request is asking for.
    pub target: Option<Value>,
    pub pending: bool,
    pub range: Option<Range>,
    pub options: Vec<OptionItem>,
    pub actions: Vec<Action>,
    pub tone: Tone,
    /// Lines of text space a notice keeps even when empty.
    pub reserved_lines: u8,
    /// Meter peak, test progress 0..1.
    pub secondary: Option<f64>,
    /// Share of its row's width, among siblings laid side by side.
    pub weight: u8,
    pub rect: Rect,
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(id: &str, role: Role, label: &str) -> Node {
        Node {
            id: id.into(),
            role,
            label: label.into(),
            text: String::new(),
            enabled: true,
            disabled_reason: None,
            value: Value::None,
            target: None,
            pending: false,
            range: None,
            options: vec![],
            actions: vec![],
            tone: Tone::Normal,
            reserved_lines: 0,
            secondary: None,
            weight: 1,
            rect: Rect::default(),
            children: vec![],
        }
    }

    pub fn find(&self, id: &str) -> Option<&Node> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(id))
    }

    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Node)) {
        f(self);
        for c in &self.children {
            c.walk(f);
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct UiTree {
    pub schema: u32,
    /// "ready", "starting", "device_error", "restarting", "off" or "unavailable".
    pub phase: String,
    /// Which tab is showing ("own" or "volumes"), which page of it (0-based) and how many
    /// pages it has. Pages are what replaces scrolling: no state needs more than one screen.
    pub tab: String,
    pub page: u32,
    pub pages: u32,
    /// The panel wants the microphone held open for its meter (it is showing, on the page
    /// with the meter, and the devices are open). The host renews a lease while this is true.
    pub monitor: bool,
    /// "main" (the Main Menu: tabs down the left, pages) or "quick" (the Quick Menu: big tiles).
    pub mode: String,
    pub width: i32,
    pub height: i32,
    /// The Main Menu's size, in both modes: a renderer works its scale out from this, so both menus
    /// are drawn at one size per unit (the Quick Menu's tiles do not grow because it is smaller).
    pub ref_width: i32,
    pub ref_height: i32,
    /// How opaque the panel's background is (1.0: nothing of the room shows through).
    pub background: f64,
    /// The mute hint, drawn with the menu closed (see `hud.rs`).
    pub hud: Hud,
    pub root: Node,
}

/// A small non-interactive indicator that outlives the menu. `opacity` is what it draws at the
/// time of the reports; the renderer copies it (no animation of its own to get wrong).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Hud {
    /// "mute" (later: "knock", "invite").
    pub kind: String,
    pub visible: bool,
    pub opacity: f64,
    /// "speaking_muted", "muted" or "unmuted" while visible.
    pub reason: String,
    pub text: String,
    /// The hint needs the microphone level while the menu is closed: the host holds a capture
    /// lease of its own for it (one requester id, apart from the menu's meter).
    pub monitor: bool,
}

impl UiTree {
    pub fn find(&self, id: &str) -> Option<&Node> {
        self.root.find(id)
    }

    /// The layout of this tab and page: every node id with its role and rectangle, in order,
    /// except the per-person content (the room's membership changes those, never the voice
    /// state). Identical across all owner states by rule.
    pub fn slot_signature(&self) -> Vec<String> {
        let mut out = vec![];
        self.root.walk(&mut |n| {
            if !n.id.starts_with("person.") && !n.id.starts_with("people.") {
                out.push(format!("{}:{:?}:{},{},{},{}", n.id, n.role, n.rect.x, n.rect.y, n.rect.w, n.rect.h));
            }
        });
        out
    }

    pub fn nodes(&self) -> Vec<&Node> {
        let mut v = vec![];
        self.root.walk(&mut |n| v.push(n));
        v
    }
}
