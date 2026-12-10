//! `PrimMenu`: the voice and audio panel's brain, for the Godot Controls that draw it.
//!
//! All the rules live in `prim-view` (the same crate the mockup runs as WebAssembly): this
//! class owns the `Reports` and the `UiState`, calls `view` and `update`, and hands GDScript
//! the tree as JSON and the intents it must carry out as JSON. GDScript maps roles to Controls
//! and forwards events; it decides nothing. The microphone's smooth level is read here, from
//! the voice client's levels file, so the meter moves at the file's 20 Hz and not the 2 Hz poll.

use godot::prelude::*;
use prim_view::{dump, model::*, update, view};
use std::path::PathBuf;
use std::time::Instant;

#[derive(GodotClass)]
#[class(base=RefCounted)]
pub struct PrimMenu {
    base: Base<RefCounted>,
    reports: Reports,
    ui: UiState,
    t0: Instant,
    /// A fixed clock (ms) for tests; negative: the real one.
    fixed_ms: i64,
    levels: Option<PathBuf>,
    sock: Option<PathBuf>,
    open: bool,
    /// A test this panel started: (ms it was asked for, has it been seen running). Only such a
    /// test is renewed; another panel's recording is not this panel's to keep alive.
    mine: Option<(u64, bool)>,
}

#[godot_api]
impl IRefCounted for PrimMenu {
    fn init(base: Base<RefCounted>) -> Self {
        Self {
            base,
            reports: Reports::default(),
            ui: UiState::default(),
            t0: Instant::now(),
            fixed_ms: -1,
            levels: None,
            sock: None,
            open: true,
            mine: None,
        }
    }
}

fn parse<T: serde::de::DeserializeOwned + Default>(what: &str, s: &GString) -> T {
    if s.is_empty() {
        return T::default();
    }
    serde_json::from_str(&s.to_string()).unwrap_or_else(|e| {
        godot_error!("PrimMenu: bad {what}: {e}");
        T::default()
    })
}

impl PrimMenu {
    fn now(&self) -> u64 {
        if self.fixed_ms >= 0 {
            self.fixed_ms as u64
        } else {
            // An hour past zero: a report's age is subtracted from this and must not underflow.
            3_600_000 + self.t0.elapsed().as_millis() as u64
        }
    }

    fn read_level(&mut self) {
        let Some(p) = self.levels.as_ref() else { return };
        if let Some(r) = prim_client::levels::read(p).filter(|r| r.present) {
            self.reports.level = Some(MicLevel { rms_db: r.rms_db(), peak_db: r.peak_db() });
            self.reports.level_at_ms = Some(self.reports.now_ms);
        }
    }

    fn run(&mut self, ev: Event) -> GString {
        self.reports.now_ms = self.now();
        let (ui, intents) = update(std::mem::take(&mut self.ui), &self.reports, ev);
        self.ui = ui;
        if intents.iter().any(|i| matches!(i, Intent::MicTest { action: TestAction::Start })) {
            self.mine = Some((self.reports.now_ms, false));
        }
        serde_json::to_string(&intents).unwrap_or_else(|_| "[]".into()).as_str().into()
    }

    fn tree(&mut self) -> prim_view::UiTree {
        self.reports.now_ms = self.now();
        view(&self.reports, &self.ui)
    }
}

#[godot_api]
impl PrimMenu {
    /// The room socket the session listens on; the levels file sits beside it.
    #[func]
    fn set_socket(&mut self, path: GString) {
        let p = if path.is_empty() {
            prim_client::paths::room_socket()
        } else {
            PathBuf::from(path.to_string())
        };
        self.levels = Some(prim_client::paths::voice_levels(&p));
        self.sock = Some(p);
    }

    /// Give up a meter lease NOW and wait for the session to hear it (a panel that is being
    /// freed or the client quitting gets no later frame to do it in). Returns whether it was heard.
    #[func]
    fn release_monitor(&self, who: GString) -> bool {
        let sock = self.sock.clone().unwrap_or_else(prim_client::paths::room_socket);
        let req = prim_client::session::SessionRequest::VoiceMonitor { on: false, who: who.to_string() };
        prim_client::session::SessionClient::new(&sock).call(&req).is_ok()
    }

    /// The panel is on screen (or not). A closed panel holds no microphone lease.
    #[func]
    fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Feed what the session last said: `voice_json` is `status.voice` ("" when none yet),
    /// `age_ms` how long ago it arrived, `people_json` `[{id,name,speaking}]`, `unwired_json`
    /// `["devices", ...]`. Reads the smooth level file too.
    #[func]
    fn sync(&mut self, voice_json: GString, age_ms: i64, people_json: GString, unwired_json: GString) {
        let now = self.now();
        self.reports.now_ms = now;
        self.reports.voice = (!voice_json.is_empty()).then(|| parse::<VoiceState>("voice", &voice_json));
        self.reports.voice_at_ms = self.reports.voice.as_ref().map(|_| now.saturating_sub(age_ms.max(0) as u64));
        self.reports.people = parse("people", &people_json);
        self.reports.unwired = parse("unwired", &unwired_json);
        // The sliders show the gains voice keeps (its file survives a restart).
        prim_view::adopt(&mut self.ui, &self.reports);
        self.read_level();
    }

    /// The room session's report and the theater's (`watch_json` empty: this client cannot play
    /// video, so the theater page is absent).
    #[func]
    fn sync_room(&mut self, room_json: GString, watch_json: GString) {
        self.reports.room = parse("room", &room_json);
        self.reports.watch = if watch_json.is_empty() { None } else { Some(parse("watch", &watch_json)) };
    }

    /// The client's avatar fit tools (`fit_json` is prim-view's `FitInfo`; empty: none, the Fit page is absent).
    #[func]
    fn sync_fit(&mut self, fit_json: GString) {
        self.reports.fit = if fit_json.is_empty() { None } else { Some(parse("fit", &fit_json)) };
    }

    /// The client's world list and what loading is doing (`worlds_json` is prim-view's `WorldsInfo`).
    #[func]
    fn sync_worlds(&mut self, worlds_json: GString) {
        self.reports.worlds = if worlds_json.is_empty() { None } else { Some(parse("worlds", &worlds_json)) };
    }

    /// The client's avatar list, the one on the pedestal and the one worn (`avatars_json` is prim-view's `AvatarsInfo`).
    #[func]
    fn sync_avatars(&mut self, avatars_json: GString) {
        self.reports.avatars = if avatars_json.is_empty() { None } else { Some(parse("avatars", &avatars_json)) };
    }

    /// Replace every report at once and freeze the clock at the reports' own time: the headless
    /// tests' way to show one fixture state.
    #[func]
    fn inject_reports(&mut self, reports_json: GString) {
        self.reports = parse("reports", &reports_json);
        self.fixed_ms = self.reports.now_ms as i64;
        // As `sync` does: the sliders show the gains voice reports.
        prim_view::adopt(&mut self.ui, &self.reports);
    }

    #[func]
    fn set_ui(&mut self, ui_json: GString) {
        // The saved settings (volumes, the mute hint) are not part of a screen state: a state that
        // does not carry its own `settings` keeps the ones already loaded. (The desktop shell's
        // first call sets only the tab; it must not put the defaults back over the saved ones.)
        let has_settings = serde_json::from_str::<serde_json::Value>(&ui_json.to_string()).ok().is_some_and(|v| v.get("settings").is_some());
        let keep = self.ui.settings.clone();
        self.ui = parse("ui", &ui_json);
        if !has_settings {
            self.ui.settings = keep;
        }
    }

    /// The session refused the test this panel asked for (another requester's is running): it is
    /// not this panel's to keep alive.
    #[func]
    fn test_refused(&mut self) {
        self.mine = None;
    }

    /// Move the frozen clock (tests); a negative value returns to the real one.
    #[func]
    fn set_clock(&mut self, ms: i64) {
        self.fixed_ms = ms;
    }

    /// The tree for the current reports and state, as JSON.
    #[func]
    fn tree_json(&mut self) -> GString {
        let t = self.tree();
        serde_json::to_string(&t).unwrap_or_default().as_str().into()
    }

    /// The expected text dump (see prim-view `dump`), one line per node.
    #[func]
    fn expected_dump(&mut self) -> PackedStringArray {
        let t = self.tree();
        dump::dump(&t).iter().map(|l| GString::from(l.as_str())).collect()
    }

    /// Whether the microphone's level should be held open for the meter right now.
    #[func]
    fn monitor(&mut self) -> bool {
        self.open && self.tree().monitor
    }

    /// The mute hint (prim-view `Hud`) as JSON: drawn with the menu closed.
    #[func]
    fn hud_json(&mut self) -> GString {
        let h = self.tree().hud;
        serde_json::to_string(&h).unwrap_or_default().as_str().into()
    }

    /// Does the hint need the microphone level right now (muted, devices open, hint enabled)?
    /// Independent of whether the menu is open: it is what makes the hint work with it closed.
    #[func]
    fn hud_monitor(&mut self) -> bool {
        self.tree().hud.monitor
    }

    /// Is a test running (recording or playing) that the panel must keep renewing?
    #[func]
    fn test_running(&mut self) -> bool {
        let running = self.reports.voice.as_ref().is_some_and(|v| matches!(v.loopback.state.as_str(), "recording" | "playing"));
        let now = self.now();
        if let Some((since, seen)) = self.mine {
            if running {
                self.mine = Some((since, true));
            } else if seen || now.saturating_sub(since) > 5000 {
                self.mine = None; // it ended (or never began): nothing left to keep alive
            }
        }
        self.open && running && self.mine.is_some()
    }

    /// Apply an event given as JSON; returns the intents as JSON.
    #[func]
    fn event(&mut self, event_json: GString) -> GString {
        match serde_json::from_str::<Event>(&event_json.to_string()) {
            Ok(ev) => self.run(ev),
            Err(e) => {
                godot_error!("PrimMenu: bad event: {e}");
                "[]".into()
            }
        }
    }

    #[func]
    fn activate(&mut self, id: GString) -> GString {
        self.run(Event::Activate { id: id.to_string() })
    }

    #[func]
    fn set_value(&mut self, id: GString, value: f64) -> GString {
        self.run(Event::SetValue { id: id.to_string(), value })
    }

    #[func]
    fn select(&mut self, id: GString, option: GString) -> GString {
        self.run(Event::Select { id: id.to_string(), option: option.to_string() })
    }

    /// Something to say in the notice slot (a request that failed, a refused test).
    #[func]
    fn note(&mut self, text: GString) {
        self.run(Event::Note { text: text.to_string() });
    }

    /// The owner answered request `seq` of `control` ("mic", "deaf", "input", "output").
    #[func]
    fn reply(&mut self, control: GString, seq: i64, confirmed: bool, reason: GString) -> GString {
        let c = match control.to_string().as_str() {
            "mic" => prim_view::Control::Mic,
            "deaf" => prim_view::Control::Deaf,
            "input" => prim_view::Control::Input,
            _ => prim_view::Control::Output,
        };
        self.run(Event::Reply {
            control: c,
            seq: seq.max(0) as u64,
            outcome: if confirmed { Outcome::Confirmed } else { Outcome::Refused },
            reason: (!reason.is_empty()).then(|| reason.to_string()),
        })
    }

    /// The host's clock tick (about 10 Hz): ages the in-flight requests and the notice.
    #[func]
    fn tick(&mut self) -> GString {
        self.reports.now_ms = self.now();
        self.read_level();
        let now = self.now();
        self.run(Event::Tick { now_ms: now })
    }

    /// Volumes (local settings) as JSON, to save; and back.
    #[func]
    fn settings_json(&self) -> GString {
        serde_json::to_string(&self.ui.settings).unwrap_or_default().as_str().into()
    }

    #[func]
    fn load_settings(&mut self, json: GString) {
        self.ui.settings = parse("settings", &json);
    }
}
