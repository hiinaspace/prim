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
    pub root: Node,
}

impl UiTree {
    pub fn find(&self, id: &str) -> Option<&Node> {
        self.root.find(id)
    }

    /// The layout: every node id in order, except the per-person rows (the room's membership
    /// changes those, never the voice state). Identical across all states by rule.
    pub fn slot_signature(&self) -> Vec<String> {
        let mut out = vec![];
        self.root.walk(&mut |n| {
            if !n.id.starts_with("person.") {
                out.push(format!("{}:{:?}", n.id, n.role));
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
