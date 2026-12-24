//! Round 2 rules: two tabs, pages instead of scrolling, a fixed panel, the mute that always
//! works, the meter's lease, the session's own phase. Each is red without its rule
//! (tools/ui-mockup/red-check.sh builds the mutant and requires the failure).

mod common;
use common::*;
use prim_view::layout::*;
use prim_view::*;

fn people(n: usize) -> Vec<Person> {
    (0..n).map(|i| Person { id: format!("p{i}"), name: format!("Person {i}"), speaking: i % 3 == 0 }).collect()
}

fn on(tab: Tab, page: u32) -> UiState {
    UiState { tab, page, ..Default::default() }
}

#[test]
fn rule_paging_no_state_needs_scrolling() {
    for n in 0..=25 {
        let mut r = ready();
        r.people = people(n);
        for tab in [Tab::Own, Tab::Volumes] {
            let pages = tree(&r, &on(tab, 0)).pages;
            assert!(pages >= 1);
            let mut seen: Vec<String> = vec![];
            for page in 0..pages {
                let t = tree(&r, &on(tab, page));
                assert_eq!((t.page, t.pages), (page, pages));
                let pg = node(&t, "voice.page");
                // The slot budget: exactly ROWS rows, no more, and every row inside the panel.
                assert_eq!(pg.children.len(), ROWS, "{n} people, {tab:?} page {page}: rows");
                let panel = t.root.rect;
                assert_eq!((panel.w, panel.h), (WIDTH, height()));
                for (i, row) in pg.children.iter().enumerate() {
                    assert_eq!(row.id, format!("row.{i}"));
                    assert!(panel.contains(&row.rect), "{n} people: row {i} leaves the panel: {:?}", row.rect);
                    for c in &row.children {
                        assert!(row.rect.contains(&c.rect), "{}: outside its row", c.id);
                    }
                    for (j, c) in row.children.iter().enumerate() {
                        for d in &row.children[j + 1..] {
                            assert!(!c.rect.overlaps(&d.rect), "{} overlaps {}", c.id, d.id);
                        }
                    }
                }
                t.root.walk(&mut |x| {
                    if let Some(p) = x.id.strip_prefix("person.").and_then(|s| s.strip_suffix(".name")) {
                        seen.push(p.to_string());
                    }
                });
            }
            if tab == Tab::Volumes {
                let mut want: Vec<String> = r.people.iter().map(|p| p.id.clone()).collect();
                seen.sort();
                want.sort();
                assert_eq!(seen, want, "{n} people: every person is on exactly one page");
            } else {
                assert_eq!(pages, 1, "your own voice fits one page whatever the room holds");
            }
        }
    }
}

#[test]
fn pages_hold_six_then_nine_people() {
    // (the first page also holds media, voice and the mute hint: six rows of people)
    assert_eq!(view::volume_pages(0), 1);
    assert_eq!(view::volume_pages(6), 1);
    assert_eq!(view::volume_pages(7), 2);
    assert_eq!(view::volume_pages(15), 2);
    assert_eq!(view::volume_pages(16), 3);
}

#[test]
fn the_pager_walks_pages_and_a_shrinking_room_clamps_it() {
    let mut r = ready();
    r.people = people(15); // 6 + 9: two pages
    let (ui, _) = click(UiState::default(), &r, "tab.volumes");
    assert_eq!((ui.tab, ui.page), (Tab::Volumes, 0));
    let t = tree(&r, &ui);
    assert!(!node(&t, "pager.prev").enabled && node(&t, "pager.next").enabled);
    assert_eq!(node(&t, "pager.prev").disabled_reason.as_deref(), Some("This is the first page."));
    let (ui, out) = click(ui, &r, "pager.next");
    assert!(out.is_empty(), "paging sends nothing to any owner");
    let t = tree(&r, &ui);
    assert_eq!((t.page, t.pages), (1, 2));
    assert_eq!(node(&t, "pager.label").text, "Page 2 of 2");
    assert!(node(&t, "pager.next").disabled_reason.is_some());
    // Pressing the disabled next does not run off the end.
    let (ui, _) = click(ui, &r, "pager.next");
    assert_eq!(tree(&r, &ui).page, 1);
    // Two people leave: the same ui state now shows page 1 of 1, nothing out of range.
    r.people = people(3);
    let t = tree(&r, &ui);
    assert_eq!((t.page, t.pages), (0, 1));
    assert!(t.find("person.p0.name").is_some());
    // Changing tab starts at the first page.
    r.people = people(15);
    let (ui, _) = click(ui, &r, "pager.next");
    let (ui, _) = click(ui, &r, "tab.own");
    assert_eq!((ui.tab, ui.page), (Tab::Own, 0));
}

#[test]
fn the_tab_is_in_the_tree_and_exactly_one_is_selected() {
    for tab in [Tab::Own, Tab::Volumes] {
        let t = tree(&ready(), &on(tab, 0));
        assert_eq!(t.tab, tab.name());
        let sel: Vec<_> = ["tab.own", "tab.volumes"].into_iter().filter(|id| node(&t, id).value == Value::Bool(true)).collect();
        assert_eq!(sel.len(), 1);
    }
    let own = tree(&ready(), &on(Tab::Own, 0));
    for id in ["voice.mic", "voice.deaf", "voice.meter", "voice.test", "voice.input", "voice.output"] {
        assert!(own.find(id).is_some(), "{id} lives on the first tab");
    }
    let vol = tree(&ready(), &on(Tab::Volumes, 0));
    for id in ["volume.media", "volume.voice"] {
        assert!(vol.find(id).is_some(), "{id} lives on the second tab");
    }
    assert_eq!(node(&vol, "volume.media").label, "Media volume");
    assert!(vol.nodes().iter().all(|n| !n.label.contains("Film") && !n.text.contains("Film")), "it is Media volume now");
}

#[test]
fn rule_mute_stays_usable_while_voice_is_unavailable() {
    // The session says voice is not answering (and it did answer before): the microphone may be live.
    let mut r = ready();
    r.voice = Some(VoiceState { phase: "unavailable".into(), audio_open: false, audio_error: "voice is not answering".into(), ..voice(true, false) });
    let t = tree(&r, &UiState::default());
    assert_eq!(t.phase, "unavailable");
    let mic = node(&t, "voice.mic");
    assert!(mic.enabled, "a live microphone can always be closed");
    assert_eq!(mic.value, Value::Unknown, "but its state is not claimed");
    assert!(!node(&t, "voice.deaf").enabled && !node(&t, "voice.test").enabled);
    // A press asks for mute, never for unmute, however often it is pressed.
    let (ui, out) = click(UiState::default(), &r, "voice.mic");
    assert!(matches!(out.as_slice(), [Intent::SetMic { on: false, .. }]), "{out:?}");
    let (ui, out) = click(ui, &r, "voice.mic");
    assert!(out.is_empty(), "the second press waits behind the first");
    let (_, out) = update(ui, &r, Event::Reply { control: Control::Mic, seq: 1, outcome: Outcome::Confirmed, reason: None });
    assert!(out.iter().all(|i| !matches!(i, Intent::SetMic { on: true, .. })), "never an unmute: {out:?}");
    // The same holds when the session itself is stale (our own staleness rule).
    let stale = at(ready(), T0 + 5000);
    assert!(node(&tree(&stale, &UiState::default()), "voice.mic").enabled);
    // No session answer at all: nothing to mute, so nothing offered.
    let mut none = ready();
    none.voice = None;
    none.voice_at_ms = None;
    assert!(node(&tree(&none, &UiState::default()), "voice.mic").enabled, "an unknown microphone may be live");
}

#[test]
fn a_dead_voice_has_no_live_microphone_to_close() {
    let mut r = ready();
    r.voice = Some(VoiceState { running: false, state: "failed".into(), detail: "could not start voice".into(), phase: "off".into(), ..voice(false, false) });
    let n = tree(&r, &UiState::default());
    assert!(!node(&n, "voice.mic").enabled, "nothing runs: nothing to mute or unmute");
}

#[test]
fn rule_monitor_only_where_the_meter_shows() {
    let r = ready();
    assert!(tree(&r, &on(Tab::Own, 0)).monitor, "the meter is showing and the devices are open");
    assert!(!tree(&r, &on(Tab::Volumes, 0)).monitor, "no meter on the volumes tab: the microphone is not held open");
    let mut starting = ready();
    starting.voice = Some(not_open(false, "starting", "starting voice"));
    assert!(!tree(&starting, &on(Tab::Own, 0)).monitor, "no devices open, nothing to hold");
    let stale = at(ready(), T0 + 5000);
    assert!(!tree(&stale, &on(Tab::Own, 0)).monitor, "voice is not answering");
}

#[test]
fn rule_unwired_controls_say_so() {
    let mut r = ready();
    r.unwired = vec!["devices".into(), "voice_volume".into(), "person_volume".into()];
    let own = tree(&r, &on(Tab::Own, 0));
    for id in ["voice.input", "voice.output"] {
        let n = node(&own, id);
        assert!(!n.enabled, "{id}");
        assert_eq!(n.disabled_reason.as_deref(), Some("Not available in this version yet."));
    }
    assert!(node(&own, "voice.mic").enabled, "what is wired still works");
    let vol = tree(&r, &on(Tab::Volumes, 0));
    assert!(node(&vol, "volume.media").enabled, "media volume is wired here");
    assert!(!node(&vol, "volume.voice").enabled && !node(&vol, "person.a.volume").enabled && !node(&vol, "person.a.mute").enabled);
}

#[test]
fn rule_phase_is_the_sessions_word_not_the_text_of_an_error() {
    // The session says ready; a stray audio_error text must not argue with it.
    let mut r = ready();
    r.voice = Some(VoiceState { audio_open: false, audio_error: "something odd".into(), phase: "ready".into(), ..voice(false, false) });
    assert_eq!(tree(&r, &UiState::default()).phase, "ready");
    // And the session says device_error whatever the text.
    r.voice = Some(VoiceState { audio_open: true, audio_error: "starting voice".into(), phase: "device_error".into(), detail: "no usable audio output (speakers): x".into(), ..voice(false, false) });
    let t = tree(&r, &UiState::default());
    assert_eq!(t.phase, "device_error");
    assert!(node(&t, "notice.voice").text.contains("no usable audio output"), "{:?}", node(&t, "notice.voice").text);
    // A session that predates the field says nothing: the panel does not guess.
    r.voice = Some(VoiceState { phase: String::new(), ..voice(false, false) });
    assert_eq!(tree(&r, &UiState::default()).phase, "unavailable");
}

#[test]
fn the_real_reply_shapes_parse_and_show() {
    // `prim ctl session status --json` under `voice`, as the meter backend writes it.
    let j = r#"{"running":true,"wanted":true,"mic":false,"deaf":false,"state":"running","detail":"","pid":1,"starts":1,
        "audio_open":true,"audio_error":"","phase":"ready","mic_level":{"rms_db":-31.5,"peak_db":-12.25},
        "loopback":{"state":"playing","t":1.5,"of":4.0,"reason":"","refused":""}}"#;
    let v: VoiceState = serde_json::from_str(j).unwrap();
    let mut r = ready();
    r.voice = Some(v);
    let t = tree(&r, &UiState::default());
    assert_eq!(node(&t, "voice.meter").value, Value::Number(-31.5), "the coarse level shows when no smooth one is fresh");
    let test = node(&t, "voice.test");
    assert_eq!(test.label, "Stop test");
    assert!((test.secondary.unwrap() - (0.5 + 1.5 / 4.0 / 2.0)).abs() < 1e-9);
    for (state, label, note) in [("done", "Test mic", "Done."), ("unknown", "Test mic", "Records"), ("failed", "Test mic", "Test failed")] {
        let mut v = voice(false, false);
        v.loopback = Loopback { state: state.into(), reason: "r".into(), ..Default::default() };
        r.voice = Some(v);
        let t = tree(&r, &UiState::default());
        assert_eq!(node(&t, "voice.test").label, label);
        assert!(node(&t, "voice.test.note").text.starts_with(note), "{state}: {:?}", node(&t, "voice.test.note").text);
    }
    // The smooth level wins while fresh.
    let mut v = voice(false, false);
    v.mic_level = Some(MicLevel { rms_db: -40.0, peak_db: -30.0 });
    r.voice = Some(v);
    r.level = Some(MicLevel { rms_db: -20.0, peak_db: -10.0 });
    r.level_at_ms = Some(T0);
    assert_eq!(node(&tree(&r, &UiState::default()), "voice.meter").value, Value::Number(-20.0));
}

#[test]
fn the_dump_is_one_stable_line_per_node() {
    let t = tree(&ready(), &UiState::default());
    let d = dump::dump(&t);
    assert_eq!(d[0], format!("panel|{}x{}|own|1/1|bg=1.00", WIDTH, height()));
    assert_eq!(d.last().unwrap(), "hud|mute|0|0.00||", "the hint is the last line");
    assert_eq!(d.len(), 2 + t.nodes().len());
    assert!(d.iter().any(|l| l.starts_with("voice.mic|toggle|1|off|Mic: Muted|")), "{d:#?}");
    assert!(d.iter().any(|l| l.starts_with("voice.meter|meter|0|none|Microphone level|")), "{d:#?}");
    assert!(d.iter().any(|l| l.starts_with("tab.own|tab|1|selected|Voice|")), "the Settings section");
    assert!(d.iter().any(|l| l.starts_with("tab.settings|tab|1|selected|Settings|")), "and the tab bar's Settings, lit");
    // Every line has the same seven fields.
    for l in &d[1..d.len() - 1] {
        assert_eq!(l.split('|').count(), 7, "{l}");
    }
}

#[test]
fn the_dump_says_what_the_meter_and_a_pending_toggle_draw() {
    let mut r = ready();
    r.level = Some(MicLevel { rms_db: -30.0, peak_db: -6.0 });
    r.level_at_ms = Some(r.now_ms);
    let t = tree(&r, &UiState::default());
    let d = dump::dump(&t);
    let m = d.iter().find(|l| l.starts_with("voice.meter|")).unwrap();
    // -60..0 dB: -30 fills half, the peak at -6 is at 0.90, marks at -18 and -6
    assert!(m.ends_with("|fill=0.50;peak=0.90;marks=0.70,0.90"), "{m}");
    let (ui, _) = update(UiState::default(), &r, Event::Activate { id: "voice.mic".into() });
    let d = dump::dump(&tree(&r, &ui));
    assert!(d.iter().any(|l| l.starts_with("voice.mic|toggle|") && l.ends_with("|pending")), "{d:#?}");
}

#[test]
fn a_note_from_the_host_shows_in_the_notice_slot_and_goes() {
    let r = ready();
    let (ui, _) = update(UiState::default(), &r, Event::Note { text: "Test not started: a test is already running.".into() });
    assert!(node(&tree(&r, &ui), "notice.action").text.starts_with("Test not started"));
    assert!(node(&tree(&at(r, T0 + 4001), &ui), "notice.action").text.is_empty());
}

fn in_room(n: usize) -> Reports {
    let mut r = ready();
    r.room = RoomInfo {
        phase: "in_room".into(),
        lifecycle: "open".into(),
        name: "Ana".into(),
        my_id: "ab12".into(),
        members: (0..n).map(|i| Member { id: format!("m{i}"), name: format!("Person {i}"), me: i == 0, online: true, ..Default::default() }).collect(),
        ..Default::default()
    };
    r
}

fn at_tab(tab: Tab, page: u32) -> UiState {
    UiState { tab, page, ..Default::default() }
}

#[test]
fn rule_the_menu_background_is_opaque() {
    let t = tree(&ready(), &UiState::default());
    assert_eq!(t.background, 1.0);
    assert!(dump::dump(&t)[0].ends_with("|bg=1.00"));
}

#[test]
fn rule_the_room_lists_its_members_on_pages() {
    // 1 action page + ceil(n / ROWS) member pages (none when you are the only one); every page has the same slots
    assert_eq!(tree(&in_room(1), &at_tab(Tab::Room, 0)).pages, 1, "a list of only you is not a page");
    for (n, pages) in [(2, 2), (9, 2), (10, 3), (19, 4)] {
        let r = in_room(n);
        let t = tree(&r, &at_tab(Tab::Room, 0));
        assert_eq!(t.pages as usize, pages, "{n} members");
        let last = tree(&r, &at_tab(Tab::Room, pages as u32 - 1));
        let shown = last.nodes().iter().filter(|x| x.id.starts_with("member.")).count();
        assert_eq!(shown, n - (pages - 2) * ROWS, "{n} members, last page");
        assert_eq!(last.root.find("voice.page").unwrap().children.len(), ROWS);
    }
}

#[test]
fn the_room_page_follows_the_room_phase() {
    let mut r = ready();
    for (phase, has, hasnt) in [
        ("choose", Some("room.host"), "room.leave"),
        ("pending", Some("room.cancel"), "room.host"),
        ("in_room", Some("room.invite"), "room.host"),
        ("connecting", None, "room.host"),
    ] {
        r.room.phase = phase.into();
        let t = tree(&r, &at_tab(Tab::Room, 0));
        if let Some(has) = has {
            assert!(t.find(has).is_some(), "{phase}: {has}");
        }
        assert!(t.find(hasnt).is_none(), "{phase}: not {hasnt}");
        // the panel keeps its size and slots whatever the phase says
        assert_eq!((t.width, t.height), (WIDTH, height()));
        assert_eq!(t.root.find("voice.page").unwrap().children.len(), ROWS);
    }
}

#[test]
fn typing_and_pressing_on_the_room_page_make_the_hosts_requests() {
    let mut r = ready();
    r.room.phase = "choose".into();
    let ui = at_tab(Tab::Room, 0);
    let (ui, _) = update(ui, &r, Event::SetText { id: "room.name".into(), text: "Hiina".into() });
    let (ui, _) = update(ui, &r, Event::SetText { id: "room.token".into(), text: "prim1abc ".into() });
    // join is off until there is something to join with, and says why
    let t = tree(&r, &at_tab(Tab::Room, 0));
    assert!(!t.find("room.join").unwrap().enabled && t.find("room.join").unwrap().disabled_reason.is_some());
    let (_, out) = update(ui.clone(), &r, Event::Activate { id: "room.join".into() });
    assert_eq!(out, vec![Intent::RoomJoin { token: "prim1abc".into(), name: "Hiina".into() }]);
    let (_, out) = update(ui, &r, Event::Activate { id: "room.host".into() });
    assert_eq!(out, vec![Intent::RoomHost { name: "Hiina".into() }]);
    // a read-only field takes no typing
    let mut r2 = in_room(1);
    r2.room.invite = "prim1zzz".into();
    let (ui2, _) = update(at_tab(Tab::Room, 0), &r2, Event::SetText { id: "room.invitetext".into(), text: "other".into() });
    assert!(ui2.fields.is_empty());
    let d = dump::dump(&tree(&r2, &at_tab(Tab::Room, 0)));
    assert!(d.iter().any(|l| l.starts_with("room.invitetext|field|1|prim1zzz|") && l.ends_with("|readonly")), "{d:#?}");
}

#[test]
fn the_theater_page_exists_only_with_video() {
    let mut r = in_room(1);
    assert!(tree(&r, &UiState::default()).find("tab.theater").is_none());
    // an old "theater" tab on a client with no video falls back to the room page
    assert_eq!(tree(&r, &at_tab(Tab::Theater, 0)).tab, "room");
    r.watch = Some(WatchInfo { status: "Nothing loaded.".into(), spatial: true });
    let t = tree(&r, &at_tab(Tab::Theater, 0));
    assert_eq!(t.tab, "theater");
    assert!(t.find("theater.play").is_some() && t.find("theater.spatial").is_some());
    let (_, out) = update(at_tab(Tab::Theater, 0), &r, Event::Activate { id: "theater.back30".into() });
    assert_eq!(out, vec![Intent::WatchSeek { secs: -30.0 }]);
    let (_, out) = update(at_tab(Tab::Theater, 0), &r, Event::Activate { id: "theater.spatial".into() });
    assert_eq!(out, vec![Intent::WatchSpatial { on: false }]);
}

#[test]
fn a_room_error_shows_in_the_notice_and_the_voice_notice_stays_on_the_voice_pages() {
    let mut r = in_room(1);
    r.room.error = "the invite was refused".into();
    let t = tree(&r, &at_tab(Tab::Room, 0));
    assert_eq!(t.find("notice.action").unwrap().text, "the invite was refused");
    let t = tree(&r, &at_tab(Tab::Own, 0));
    assert_eq!(t.find("notice.action").unwrap().text, "");
}

fn fit_info() -> FitInfo {
    FitInfo {
        mirror: false,
        overlay: false,
        source: "default".into(),
        left: FitHand { side: "left".into(), tracked: true, pos_cm: 2.04, rot_deg: 11.6, probe: String::new() },
        right: FitHand { side: "right".into(), tracked: false, ..Default::default() },
        eye_tracked_m: Some(1.62),
        eye_avatar_m: Some(1.60),
        ..Default::default()
    }
}

fn worlds_info(current: &str, loading: &str, status: &str) -> WorldsInfo {
    let e = |id: &str, name: &str, detail: &str| WorldEntry { id: id.into(), name: name.into(), detail: detail.into() };
    WorldsInfo {
        entries: vec![e("greybox", "Greybox (default)", "plain room"), e("r3", "Rock R3", "125k tris"), e("a8", "Theater 8A", "130k tris")],
        current: current.into(),
        loading: loading.into(),
        status: status.into(),
        folder: "/data/prim/worlds".into(),
    }
}

#[test]
fn the_fit_page_shows_the_tools_and_each_control_asks_for_its_change() {
    let mut r = in_room(1);
    // no fit tools on this client: Advanced (the "fit" section) is one page with the debug text and no fit control
    let t = tree(&r, &at_tab(Tab::Fit, 1));
    assert_eq!((t.tab.as_str(), t.page, t.pages), ("fit", 0, 1));
    assert!(t.find("fit.mirror").is_none() && t.find("fit.height").is_none() && t.find("settings.debug").is_some());
    let mut bound = fit_info();
    bound.bound = true;
    r.fit = Some(bound);
    let t = tree(&r, &at_tab(Tab::Fit, 1));
    assert_eq!(t.tab, "fit");
    assert!(t.find("tab.fit").is_some());
    // the numbers the person judges by, in words
    assert_eq!(t.find("fit.left").unwrap().text, "Left hand: 2.0 cm off, 12 deg");
    assert_eq!(t.find("fit.right").unwrap().text, "Right hand: no controller pose");
    assert_eq!(t.find("fit.eye").unwrap().text, "Eye height now: you 1.62 m, avatar 1.60 m (world scale 1.00)");
    // a toggle is shown as "label: state": the state alone, not the label twice (seen in a rendered picture)
    assert_eq!(prim_view::dump::text_of(t.find("fit.mirror").unwrap()), "Mirror: off");
    assert_eq!(prim_view::dump::text_of(t.find("fit.probe").unwrap()), "Hand probe (next start): off");
    // one notice slot, not an empty one above it (seen in a rendered picture); the other pages keep both
    assert!(t.find("notice.voice").is_none() && t.find("notice.action").is_some());
    assert!(tree(&r, &at_tab(Tab::Room, 0)).find("notice.voice").is_some());
    // today's wrist source is the one marked (a tab-style button that looks pressed); the others can be chosen
    assert_eq!(t.find("fit.source.default").unwrap().role, Role::Tab);
    assert_eq!(t.find("fit.source.default").unwrap().value, Value::Bool(true));
    assert_eq!(t.find("fit.source.aim").unwrap().value, Value::Bool(false));
    let ask = |id: &str, r: &Reports| update(at_tab(Tab::Fit, 1), r, Event::Activate { id: id.into() }).1;
    assert_eq!(ask("fit.mirror", &r), vec![Intent::FitMirror { on: true }]);
    assert_eq!(ask("fit.overlay", &r), vec![Intent::FitOverlay { on: true }]);
    assert_eq!(ask("fit.probe", &r), vec![Intent::FitProbe { on: true }]);
    for s in ["grip", "aim", "palm", "default"] {
        assert_eq!(ask(&format!("fit.source.{s}"), &r), vec![Intent::FitSource { source: s.into() }]);
    }
    // each toggle asks for the opposite of what is on
    let mut on = fit_info();
    on.mirror = true;
    on.overlay = true;
    on.probe_next = true;
    on.source = "palm".into();
    on.bound = true;
    r.fit = Some(on);
    assert_eq!(ask("fit.mirror", &r), vec![Intent::FitMirror { on: false }]);
    assert_eq!(ask("fit.overlay", &r), vec![Intent::FitOverlay { on: false }]);
    assert_eq!(ask("fit.probe", &r), vec![Intent::FitProbe { on: false }]);
    let t = tree(&r, &at_tab(Tab::Fit, 1));
    assert_eq!(t.find("fit.source.palm").unwrap().value, Value::Bool(true));
    assert_eq!(t.find("fit.source.default").unwrap().value, Value::Bool(false));
    // the tab is reachable from another tab
    let (ui, _) = update(at_tab(Tab::Room, 0), &r, Event::Activate { id: "tab.fit".into() });
    assert_eq!(ui.tab, Tab::Fit);
}

#[test]
fn the_fit_offset_controls_show_the_edited_hand_and_ask_for_each_change() {
    let mut r = in_room(1);
    let mut f = fit_info();
    f.edit_side = "right".into();
    f.link = true;
    f.bound = true;
    f.profile = "Valve Index controller".into();
    f.roll_deg = -12.0;
    f.along_cm = 1.5;
    f.across_cm = -0.5;
    f.out_cm = 0.0;
    r.fit = Some(f);
    let p2 = || at_tab(Tab::Fit, 2);
    let t = tree(&r, &p2());
    assert_eq!(t.pages, 3, "the height on the first page, the tools on the second, the offsets on the third");
    assert!(tree(&r, &at_tab(Tab::Fit, 1)).find("fit.roll").is_none(), "no offset control on the tools page");
    assert_eq!(t.find("fit.edit.right").unwrap().value, Value::Bool(true));
    assert_eq!(t.find("fit.edit.left").unwrap().value, Value::Bool(false));
    assert_eq!(prim_view::dump::text_of(t.find("fit.link").unwrap()), "Mirror to other hand: on");
    // the numeric readout is the slider's own text
    assert_eq!(t.find("fit.roll").unwrap().text, "-12 deg");
    assert_eq!(t.find("fit.nudge.along").unwrap().text, "+1.5 cm");
    assert_eq!(t.find("fit.nudge.across").unwrap().text, "-0.5 cm");
    assert_eq!(t.find("fit.nudge.out").unwrap().text, "+0.0 cm");
    assert_eq!(t.find("fit.profile").unwrap().text, "Controller: Valve Index controller");
    let g = t.find("fit.roll").unwrap().range.clone().unwrap();
    assert_eq!((g.min, g.max, g.step), (-45.0, 45.0, 1.0));
    let g = t.find("fit.nudge.out").unwrap().range.clone().unwrap();
    assert_eq!((g.min, g.max, g.step), (-5.0, 5.0, 0.5));
    // each control asks for its own change; values are clamped to the range and snapped to the step (negative included)
    let set = |id: &str, v: f64| update(p2(), &r, Event::SetValue { id: id.into(), value: v }).1;
    assert_eq!(set("fit.roll", -30.4), vec![Intent::FitRoll { deg: -30.0 }]);
    assert_eq!(set("fit.roll", 99.0), vec![Intent::FitRoll { deg: 45.0 }]);
    assert_eq!(set("fit.nudge.along", 1.26), vec![Intent::FitNudge { axis: "along".into(), cm: 1.5 }]);
    assert_eq!(set("fit.nudge.out", -9.0), vec![Intent::FitNudge { axis: "out".into(), cm: -5.0 }]);
    // NaN and infinity are no value: nothing is emitted (it would serialize as null)
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for id in ["fit.roll", "fit.nudge.along", "fit.nudge.across", "fit.nudge.out"] {
            assert_eq!(set(id, bad), vec![], "{id} {bad}");
        }
    }
    let ask = |id: &str| update(p2(), &r, Event::Activate { id: id.into() }).1;
    assert_eq!(ask("fit.reset"), vec![Intent::FitReset]);
    assert_eq!(ask("fit.link"), vec![Intent::FitLink { on: false }]);
    assert_eq!(ask("fit.edit.left"), vec![Intent::FitEditSide { side: "left".into() }]);
    // the controls stay in their slots whatever the numbers say
    let mut g2 = fit_info();
    g2.roll_deg = 45.0;
    g2.along_cm = -5.0;
    g2.bound = true;
    let a = tree(&r, &p2());
    r.fit = Some(g2);
    let b = tree(&r, &p2());
    let ids = ["fit.edit.left", "fit.link", "fit.roll", "fit.reset", "fit.nudge.along", "fit.nudge.across", "fit.nudge.out", "fit.profile"];
    for id in ids {
        assert_eq!(a.find(id).unwrap().rect, b.find(id).unwrap().rect, "{id} moved");
    }
    // no control's rectangle overlaps another's, and the sliders each have a whole row
    for (i, x) in ids.iter().enumerate() {
        for y in &ids[i + 1..] {
            let (p, q) = (a.find(x).unwrap().rect, a.find(y).unwrap().rect);
            let apart = p.x + p.w <= q.x || q.x + q.w <= p.x || p.y + p.h <= q.y || q.y + q.h <= p.y;
            assert!(apart, "{x} overlaps {y}");
        }
    }
    for id in ["fit.roll", "fit.nudge.along", "fit.nudge.across", "fit.nudge.out"] {
        assert_eq!(a.find(id).unwrap().rect.w, CONTENT_W, "{id} has a full-width row");
    }
    // other pages carry no fit control
    assert!(tree(&r, &at_tab(Tab::Own, 0)).find("fit.roll").is_none());
    // a volume slider still snaps to 5 (the fit branch does not leak)
    let (_, out) = update(at_tab(Tab::Volumes, 0), &r, Event::SetValue { id: "volume.media".into(), value: 47.0 });
    assert_eq!(out, vec![Intent::SetMediaVolume { percent: 45.0 }]);
}

#[test]
fn the_fit_offset_controls_are_off_until_the_controller_is_bound() {
    let mut r = in_room(1);
    r.fit = Some(fit_info()); // bound: false
    let t = tree(&r, &at_tab(Tab::Fit, 2));
    for id in ["fit.roll", "fit.nudge.along", "fit.nudge.across", "fit.nudge.out", "fit.reset"] {
        let n = t.find(id).unwrap();
        assert!(!n.enabled, "{id} is off");
        assert_eq!(n.disabled_reason.as_deref(), Some("Pick up the controller to adjust."));
    }
    assert_eq!(t.find("fit.profile").unwrap().text, "Pick up the controller to adjust");
    // the source buttons (page 2) and the mirror switch are off too: a choice made now would have no controller to be saved under
    let link = t.find("fit.link").unwrap();
    assert!(!link.enabled, "mirror is off");
    assert_eq!(link.disabled_reason.as_deref(), Some("Pick up the controller to adjust."));
    let t0 = tree(&r, &at_tab(Tab::Fit, 1));
    for id in ["fit.source.default", "fit.source.grip", "fit.source.aim", "fit.source.palm"] {
        let n = t0.find(id).unwrap();
        assert!(!n.enabled, "{id} is off");
        assert_eq!(n.disabled_reason.as_deref(), Some("Pick up the controller to adjust."));
    }
    // the tools that need no controller stay on
    assert!(t0.find("fit.mirror").unwrap().enabled && t0.find("fit.overlay").unwrap().enabled);
    // and a value sent anyway (a stale caller) emits no intent
    let (_, out) = update(at_tab(Tab::Fit, 2), &r, Event::SetValue { id: "fit.roll".into(), value: 10.0 });
    assert_eq!(out, vec![]);
    let mut f = fit_info();
    f.bound = true;
    r.fit = Some(f);
    let t1 = tree(&r, &at_tab(Tab::Fit, 2));
    assert!(t1.find("fit.roll").unwrap().enabled && t1.find("fit.link").unwrap().enabled);
    assert!(tree(&r, &at_tab(Tab::Fit, 1)).find("fit.source.grip").unwrap().enabled);
}

#[test]
fn the_fit_page_has_two_pages_in_fixed_slots_and_reads_the_probe() {
    let mut r = in_room(1);
    r.fit = Some(fit_info());
    let a = tree(&r, &at_tab(Tab::Fit, 1));
    assert_eq!(a.pages, 3);
    assert_eq!(node(&a, "voice.page").children.len(), ROWS);
    assert_eq!(a.find("fit.probe.state").unwrap().text, "Hand-data probe off");
    let mut f = fit_info();
    f.probe_next = true;
    r.fit = Some(f.clone());
    assert_eq!(tree(&r, &at_tab(Tab::Fit, 1)).find("fit.probe.state").unwrap().text, "Hand-data probe starts at the next launch");
    f.probe_now = true;
    f.left.probe = "controller, 26 joints".into();
    f.right.probe = "no tracker".into();
    f.status = "Triads: long aim, medium grip, short palm, thick avatar bone.".into();
    r.fit = Some(f);
    let b = tree(&r, &at_tab(Tab::Fit, 1));
    assert_eq!(b.find("fit.probe.state").unwrap().text, "Probe L: controller, 26 joints   R: no tracker");
    assert!(b.find("notice.action").unwrap().text.starts_with("Triads:"));
    // nothing moved between the two states
    for id in ["fit.mirror", "fit.overlay", "fit.source.grip", "fit.left", "fit.eye", "fit.probe", "fit.probe.state", "notice.action", "tab.fit"] {
        assert_eq!(a.find(id).unwrap().rect, b.find(id).unwrap().rect, "{id} moved");
    }
    // the Fit page has one notice slot (its own line), not an empty voice one above it
    assert!(a.find("notice.voice").is_none() && a.find("notice.action").is_some());
    assert!(tree(&r, &at_tab(Tab::Room, 0)).find("notice.voice").is_some());
}

#[test]
fn the_fit_tools_page_has_the_hand_data_view_switch() {
    let mut r = in_room(1);
    r.fit = Some(fit_info());
    let a = tree(&r, &at_tab(Tab::Fit, 1));
    assert_eq!(prim_view::dump::text_of(a.find("fit.handview").unwrap()), "Hand data view: off");
    assert_eq!(a.find("fit.handview.state").unwrap().text, "Hand data view off (F4, or both sticks held)");
    assert!(a.find("fit.handview").unwrap().enabled, "needs no controller");
    let ask = |id: &str, r: &Reports| update(at_tab(Tab::Fit, 1), r, Event::Activate { id: id.into() }).1;
    assert_eq!(ask("fit.handview", &r), vec![Intent::FitHandView { on: true }]);
    let mut f = fit_info();
    f.hand_view = true;
    f.hand_view_text = "L: controller (emulated), 26 joints   R: no hand tracker (hand probe off at start)".into();
    r.fit = Some(f);
    assert_eq!(ask("fit.handview", &r), vec![Intent::FitHandView { on: false }]);
    let b = tree(&r, &at_tab(Tab::Fit, 1));
    assert_eq!(b.find("fit.handview.state").unwrap().text, "L: controller (emulated), 26 joints   R: no hand tracker (hand probe off at start)");
    assert_eq!(node(&b, "voice.page").children.len(), ROWS);
    for id in ["fit.mirror", "fit.probe", "fit.handview", "fit.handview.state"] {
        assert_eq!(a.find(id).unwrap().rect, b.find(id).unwrap().rect, "{id} moved");
    }
    // the intent is what the client's voice_panel.gd reads: {"t": "fit_hand_view", "on": ...}
    assert_eq!(serde_json::to_value(Intent::FitHandView { on: true }).unwrap(), serde_json::json!({"t": "fit_hand_view", "on": true}));
}

#[test]
fn the_worlds_page_lists_worlds_and_picking_one_asks_for_it() {
    let mut r = in_room(1);
    // no world list on this client: no tab, and a stale "worlds" tab falls back to the room page
    assert!(tree(&r, &UiState::default()).find("tab.worlds").is_none());
    assert_eq!(tree(&r, &at_tab(Tab::Worlds, 0)).tab, "room");
    r.worlds = Some(worlds_info("greybox", "", ""));
    let t = tree(&r, &at_tab(Tab::Worlds, 0));
    assert_eq!(t.tab, "worlds");
    assert!(t.find("tab.worlds").is_some());
    // the world on screen cannot be picked again; the others can
    assert!(!t.find("world.pick.greybox").unwrap().enabled);
    assert_eq!(t.find("world.state.greybox").unwrap().text, "Here now");
    assert!(t.find("world.pick.r3").unwrap().enabled);
    assert_eq!(t.find("world.state.r3").unwrap().text, "125k tris");
    let (_, out) = update(at_tab(Tab::Worlds, 0), &r, Event::Activate { id: "world.pick.r3".into() });
    assert_eq!(out, vec![Intent::WorldChoose { id: "r3".into() }]);
    let (_, out) = update(at_tab(Tab::Worlds, 0), &r, Event::Activate { id: "world.pick.greybox".into() });
    assert!(out.is_empty());
    // the tab is reachable from another tab
    let (ui, _) = update(at_tab(Tab::Room, 0), &r, Event::Activate { id: "tab.worlds".into() });
    assert_eq!(ui.tab, Tab::Worlds);
}

#[test]
fn the_worlds_page_shows_a_load_and_a_failure_without_moving_anything() {
    let mut r = in_room(1);
    r.worlds = Some(worlds_info("greybox", "r3", "Loading Rock R3... 4 s"));
    let loading = tree(&r, &at_tab(Tab::Worlds, 0));
    assert_eq!(loading.find("world.state.r3").unwrap().text, "Loading...");
    assert_eq!(loading.find("notice.action").unwrap().text, "Loading Rock R3... 4 s");
    // another world can be asked for while one loads (the newest wish wins)
    assert!(loading.find("world.pick.a8").unwrap().enabled);
    r.worlds = Some(worlds_info("greybox", "", "Could not load Rock R3: the world file was not found (r3.glb). Still in Greybox (default)."));
    let failed = tree(&r, &at_tab(Tab::Worlds, 0));
    assert_eq!(failed.find("notice.action").unwrap().tone, Tone::Error);
    assert!(failed.find("notice.action").unwrap().text.contains("not found"));
    // every rectangle is where it was in the loading state
    for id in ["world.pick.greybox", "world.pick.r3", "notice.action", "tab.worlds"] {
        assert_eq!(loading.find(id).unwrap().rect, failed.find(id).unwrap().rect, "{id} moved");
    }
}

#[test]
fn more_worlds_than_rows_page() {
    let mut r = in_room(1);
    let mut w = worlds_info("greybox", "", "");
    for i in 0..7 {
        w.entries.push(WorldEntry { id: format!("w{i}"), name: format!("World {i}"), detail: String::new() });
    }
    r.worlds = Some(w);
    let t0 = tree(&r, &at_tab(Tab::Worlds, 0));
    assert_eq!(t0.pages, 2); // 10 entries, 8 a page (the last row is the folder row)
    assert!(t0.find("world.pick.w4").is_some() && t0.find("world.pick.w5").is_none());
    let t1 = tree(&r, &at_tab(Tab::Worlds, 1));
    assert!(t1.find("world.pick.w5").is_some() && t1.find("world.pick.greybox").is_none());
    assert!(t0.find("worlds.open_folder").is_some() && t1.find("worlds.open_folder").is_some());
    assert_eq!(t0.find("worlds.open_folder").unwrap().rect, t1.find("worlds.open_folder").unwrap().rect);
}

#[test]
fn the_worlds_page_shows_its_folder_and_open_folder_asks_for_it() {
    let mut r = in_room(1);
    r.worlds = Some(worlds_info("greybox", "", ""));
    let t = tree(&r, &at_tab(Tab::Worlds, 0));
    assert_eq!(t.find("worlds.folder").unwrap().text, "/data/prim/worlds");
    assert!(t.find("worlds.open_folder").unwrap().enabled);
    assert_eq!(node(&t, "voice.page").children.len(), ROWS);
    let (_, out) = update(at_tab(Tab::Worlds, 0), &r, Event::Activate { id: "worlds.open_folder".into() });
    assert_eq!(out, vec![Intent::WorldsOpenFolder]);
    // the intent's wire name is the one the client reads
    assert_eq!(serde_json::to_value(&Intent::WorldsOpenFolder).unwrap()["t"], "worlds_open_folder");
    // a fresh install has only the default world: the page is still there to reach the folder
    let mut only = worlds_info("greybox", "", "");
    only.entries.truncate(1);
    r.worlds = Some(only);
    assert!(tree(&r, &UiState::default()).find("tab.worlds").is_some());
    // a client with no folder to show keeps the tab hidden when there is nothing else to pick
    let mut none = worlds_info("greybox", "", "");
    none.entries.truncate(1);
    none.folder = String::new();
    r.worlds = Some(none);
    assert!(tree(&r, &UiState::default()).find("tab.worlds").is_none());
}

#[test]
fn the_avatars_page_shows_its_folder_and_open_folder_asks_for_it() {
    let mut r = in_room(1);
    r.avatars = Some(avatars_info("", "default", "", ""));
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t.find("avatars.folder").unwrap().text, "/data/prim/avatars");
    assert!(t.find("avatars.open_folder").unwrap().enabled);
    let (_, out) = update(at_tab(Tab::Avatars, 0), &r, Event::Activate { id: "avatars.open_folder".into() });
    assert_eq!(out, vec![Intent::AvatarsOpenFolder]);
    assert_eq!(serde_json::to_value(&Intent::AvatarsOpenFolder).unwrap()["t"], "avatars_open_folder");
    let mut none = avatars_info("", "default", "", "");
    none.folder = String::new();
    r.avatars = Some(none);
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert!(!t.find("avatars.open_folder").unwrap().enabled);
}

fn avatars_info(selected: &str, worn: &str, state: &str, status: &str) -> AvatarsInfo {
    let e = |id: &str, name: &str, detail: &str, st: &str| AvatarEntry { id: id.into(), name: name.into(), detail: detail.into(), state: st.into() };
    AvatarsInfo {
        entries: vec![
            e("default", "Sample avatar (default)", "built in", ""),
            e("mine", "Mine", "7.5 MB", if selected == "mine" { state } else { "" }),
            e("other", "Other", "12.0 MB, with materials", if selected == "other" { state } else { "" }),
        ],
        selected: selected.into(),
        worn: worn.into(),
        status: status.into(),
        hint: String::new(),
        folder: "/data/prim/avatars".into(),
    }
}

#[test]
fn the_avatars_page_lists_selects_and_wears() {
    let mut r = in_room(1);
    // no avatar list on this client: no tab, and a stale "avatars" tab falls back to the room page
    assert!(tree(&r, &UiState::default()).find("tab.avatars").is_none());
    assert_eq!(tree(&r, &at_tab(Tab::Avatars, 0)).tab, "room");
    r.avatars = Some(avatars_info("", "default", "", ""));
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t.tab, "avatars");
    assert!(t.find("tab.avatars").is_some());
    // the worn one is marked, the others show their detail
    assert_eq!(t.find("avatar.state.default").unwrap().text, "Wearing");
    assert_eq!(t.find("avatar.state.mine").unwrap().text, "7.5 MB");
    // nothing selected: Wear cannot be pressed and says why
    let w = t.find("avatar.wear").unwrap();
    assert!(!w.enabled);
    assert_eq!(w.disabled_reason.as_deref(), Some("Select an avatar first."));
    // selecting asks for a preview and nothing else
    let (_, out) = update(at_tab(Tab::Avatars, 0), &r, Event::Activate { id: "avatar.pick.mine".into() });
    assert_eq!(out, vec![Intent::AvatarSelect { id: "mine".into() }]);
    // loading: Wear waits
    r.avatars = Some(avatars_info("mine", "default", "loading", "Loading Mine... 1 s"));
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t.find("avatar.state.mine").unwrap().text, "Loading...");
    assert_eq!(t.find("notice.action").unwrap().text, "Loading Mine... 1 s");
    assert!(!t.find("avatar.wear").unwrap().enabled);
    let (ui, out) = update(at_tab(Tab::Avatars, 0), &r, Event::Activate { id: "avatar.wear".into() });
    assert!(out.is_empty());
    assert_eq!(ui.notice.unwrap().text, "Its preview is still loading.");
    // ready: Wear asks for exactly the selected one
    r.avatars = Some(avatars_info("mine", "default", "ready", ""));
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t.find("avatar.state.mine").unwrap().text, "On the pedestal");
    assert!(t.find("avatar.wear").unwrap().enabled);
    let (_, out) = update(at_tab(Tab::Avatars, 0), &r, Event::Activate { id: "avatar.wear".into() });
    assert_eq!(out, vec![Intent::AvatarWear { id: "mine".into() }]);
    // once worn, it cannot be worn again
    r.avatars = Some(avatars_info("mine", "mine", "ready", ""));
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t.find("avatar.state.mine").unwrap().text, "Wearing");
    assert!(!t.find("avatar.wear").unwrap().enabled);
    // the tab is reachable from another tab
    let (ui, _) = update(at_tab(Tab::Room, 0), &r, Event::Activate { id: "tab.avatars".into() });
    assert_eq!(ui.tab, Tab::Avatars);
}

#[test]
fn an_avatar_that_failed_shows_the_reason_and_cannot_be_worn() {
    let mut r = in_room(1);
    let reason = "Could not load Other: the avatar file is not a binary glTF. Still wearing the sample avatar.";
    r.avatars = Some(avatars_info("other", "default", "failed", reason));
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t.find("avatar.state.other").unwrap().text, "Could not load");
    assert_eq!(t.find("avatar.state.other").unwrap().tone, Tone::Error);
    assert_eq!(t.find("notice.action").unwrap().text, reason);
    assert_eq!(t.find("notice.action").unwrap().tone, Tone::Error);
    let w = t.find("avatar.wear").unwrap();
    assert!(!w.enabled);
    assert_eq!(w.disabled_reason.as_deref(), Some("That avatar could not be loaded."));
    // a failed entry can be selected again (and tried again)
    let (_, out) = update(at_tab(Tab::Avatars, 0), &r, Event::Activate { id: "avatar.pick.other".into() });
    assert_eq!(out, vec![Intent::AvatarSelect { id: "other".into() }]);
}

#[test]
fn the_avatars_page_shows_the_hint_and_keeps_every_rectangle_in_place() {
    let mut r = in_room(1);
    let mut a = avatars_info("", "default", "", "");
    a.entries.truncate(1);
    a.hint = "No avatars found. Put one folder per avatar (or a .vrm file) in the folder PRIM_AVATAR names.".into();
    r.avatars = Some(a);
    let t = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t.find("avatar.hint").unwrap().text, "No avatars found. Put one folder per avatar (or a .vrm file) in the folder PRIM_AVATAR names.");
    assert_eq!(node(&t, "voice.page").children.len(), ROWS);
    // the hint row, the folder row and the wear row sit in the last slots whatever the list holds
    let full = {
        let mut r2 = in_room(1);
        r2.avatars = Some(avatars_info("mine", "default", "ready", ""));
        tree(&r2, &at_tab(Tab::Avatars, 0))
    };
    for id in ["avatar.hint", "avatars.open_folder", "avatars.folder", "avatar.wear", "notice.action", "tab.avatars", "avatar.pick.default"] {
        assert_eq!(t.find(id).unwrap().rect, full.find(id).unwrap().rect, "{id} moved");
    }
}

#[test]
fn more_avatars_than_rows_page_and_wear_stays_on_every_page() {
    let mut r = in_room(1);
    let mut a = avatars_info("", "default", "", "");
    for i in 0..9 {
        a.entries.push(AvatarEntry { id: format!("a{i}"), name: format!("Avatar {i}"), detail: String::new(), state: String::new() });
    }
    r.avatars = Some(a);
    let t0 = tree(&r, &at_tab(Tab::Avatars, 0));
    assert_eq!(t0.pages, 2); // 12 entries, 6 a page (the last three rows are the hint, the folder and Wear)
    assert!(t0.find("avatar.pick.a2").is_some() && t0.find("avatar.pick.a3").is_none());
    let t1 = tree(&r, &at_tab(Tab::Avatars, 1));
    assert!(t1.find("avatar.pick.a3").is_some() && t1.find("avatar.pick.default").is_none());
    assert_eq!(t0.find("avatars.open_folder").unwrap().rect, t1.find("avatars.open_folder").unwrap().rect);
    assert!(t1.find("avatar.wear").is_some());
    assert_eq!(node(&t1, "voice.page").children.len(), ROWS);
    assert_eq!(t0.find("avatar.wear").unwrap().rect, t1.find("avatar.wear").unwrap().rect);
}

#[test]
fn the_microphone_toggles_from_any_page() {
    // A controller button presses "voice.mic" with the Room (or Volumes) page showing: it still
    // asks voice for the opposite of what the microphone is now.
    let r = ready(); // muted
    for tab in [Tab::Room, Tab::Volumes, Tab::Own] {
        let (_, out) = update(at_tab(tab, 0), &r, Event::Activate { id: "voice.mic".into() });
        assert!(matches!(out.as_slice(), [Intent::SetMic { on: true, .. }]), "{tab:?}: {out:?}");
    }
    let mut live = ready();
    live.voice = Some(voice(true, false));
    let (_, out) = update(at_tab(Tab::Room, 0), &live, Event::Activate { id: "voice.mic".into() });
    assert!(matches!(out.as_slice(), [Intent::SetMic { on: false, .. }]), "{out:?}");
    // Still the tab's own state: pressing it does not change the page.
    let (ui, _) = update(at_tab(Tab::Room, 0), &r, Event::Activate { id: "voice.mic".into() });
    assert_eq!(ui.tab, Tab::Room);
}

#[test]
fn the_main_menu_has_the_shape_of_a_wide_menu() {
    // 830 x 580: Basis's 1500 : 1020 with a header strip; wider than tall, and it fits a 16:10 window at 76% of its height.
    let ratio = WIDTH as f64 / height() as f64;
    assert!((1.35..1.5).contains(&ratio), "ratio {ratio}");
    assert!(0.76 * 900.0 / height() as f64 * WIDTH as f64 <= 1440.0 * 0.95, "fits 1440 x 900");
}

#[test]
fn a_row_on_the_desktop_is_bigger_than_the_old_48_px() {
    // at 1080p the Main Menu is 76% of the window's height; a row comes out near 57 px (the old menu's was 48)
    let scale = 0.76 * 1080.0 / height() as f64;
    let row = ROW_H as f64 * scale;
    assert!((52.0..62.0).contains(&row), "row {row} px at 1080p");
    assert!(ROWS >= 9, "about nine rows per page");
}


#[test]
fn the_fit_height_page_sets_the_height_measures_and_toggles_the_arm_fit() {
    let mut r = in_room(1);
    let mut f = fit_info();
    f.height_cm = 172.0;
    f.height_set = true;
    f.arm_fit = true;
    f.can_measure = true;
    f.world_scale = 0.8;
    f.arm_scale = 1.07;
    r.fit = Some(f);
    let p1 = || at_tab(Tab::Fit, 0);
    let t = tree(&r, &p1());
    assert_eq!((t.page, t.pages), (0, 3), "the height is the first page of Fit");
    let h = t.find("fit.height").unwrap();
    assert_eq!(h.text, "172 cm");
    let g = h.range.clone().unwrap();
    assert_eq!((g.min, g.max, g.step), (100.0, 220.0, 1.0));
    assert!(t.find("fit.mirror").is_none() && t.find("fit.roll").is_none(), "tools and offsets are on the other pages");
    assert_eq!(t.find("fit.scale").unwrap().text, "World scale 0.80: a shorter avatar than you, so the room looks bigger.");
    assert_eq!(t.find("fit.arms").unwrap().text, "Arms x1.07 (0.90 to 1.10): the hands reach the controllers.");
    assert_eq!(prim_view::dump::text_of(t.find("fit.armfit").unwrap()), "Arm fit: on");
    // the slider only proposes a height (snapped to whole centimetres, clamped): nothing is sent until Apply
    let set = |ui: UiState, v: f64| update(ui, &r, Event::SetValue { id: "fit.height".into(), value: v });
    let (ui1, out) = set(p1(), 171.4);
    assert_eq!(out, vec![], "a drag changes nothing in the world");
    assert_eq!(ui1.fit_pending.map(|p| p.cm), Some(171.0));
    assert_eq!(set(p1(), 300.0).0.fit_pending.map(|p| p.cm), Some(220.0));
    assert_eq!(set(p1(), 3.0).0.fit_pending.map(|p| p.cm), Some(100.0));
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let (u, out) = set(p1(), bad);
        assert_eq!((out, u.fit_pending), (vec![], None), "{bad}");
    }
    let ask = |id: &str, r: &Reports| update(p1(), r, Event::Activate { id: id.into() }).1;
    assert_eq!(ask("fit.measure", &r), vec![Intent::FitMeasure]);
    assert_eq!(ask("fit.armfit", &r), vec![Intent::FitArmFit { on: false }]);
    // an install that never set a height says so, and offers the default
    let mut u = fit_info();
    u.height_cm = 160.0;
    u.world_scale = 1.0;
    r.fit = Some(u);
    let t = tree(&r, &p1());
    assert_eq!(t.find("fit.scale").unwrap().text, "Height not set: using 160 cm. Set it above.", "no headset: no \"press Measure now\"");
    assert_eq!(ask("fit.armfit", &r), vec![Intent::FitArmFit { on: true }]);
    // no headset on and tracking (the desktop): the button is off and a press asks for nothing
    let t = tree(&r, &p1());
    assert!(!t.find("fit.measure").unwrap().enabled, "Measure now is off without a tracked headset");
    assert_eq!(ask("fit.measure", &r), vec![], "a press on the disabled button asks for nothing");
    assert!(t.find("fit.measure.note").unwrap().text.contains("headset"));
    // while it measures the button says so and refuses a second press
    let mut m = fit_info();
    m.height_cm = 160.0;
    m.measuring = true;
    m.can_measure = true;
    r.fit = Some(m);
    let t = tree(&r, &p1());
    assert!(!t.find("fit.measure").unwrap().enabled);
    // every control keeps a rectangle of its own
    let ids = ["fit.height", "fit.apply", "fit.revert", "fit.measure", "fit.armfit", "fit.scale", "fit.measure.note", "fit.arms"];
    for (i, x) in ids.iter().enumerate() {
        for y in &ids[i + 1..] {
            let (p, q) = (t.find(x).unwrap().rect, t.find(y).unwrap().rect);
            let apart = p.x + p.w <= q.x || q.x + q.w <= p.x || p.y + p.h <= q.y || q.y + q.h <= p.y;
            assert!(apart, "{x} overlaps {y}");
        }
    }
}

#[test]
fn alone_in_a_room_the_page_offers_invite_and_join_not_leave() {
    // The room you start in has nobody else: there is nothing to leave, but another room to join.
    let mut r = in_room(1);
    r.room.implicit = true;
    let t = tree(&r, &at_tab(Tab::Room, 0));
    assert!(t.find("room.invite").is_some_and(|n| n.label == "Invite a friend"));
    // the way in comes first
    assert_eq!(t.find("room.join").unwrap().rect.y, t.find("voice.page").unwrap().rect.y, "Join a friend is the top row");
    assert!(t.find("room.join").is_some() && t.find("room.token").is_some() && t.find("room.paste").is_some());
    assert!(t.find("room.leave").is_none() && t.find("room.host").is_none());
    // Join is off until an invite is pasted, then it joins with what was pasted.
    assert!(!t.find("room.join").unwrap().enabled);
    let (ui, _) = update(at_tab(Tab::Room, 0), &r, Event::SetText { id: "room.token".into(), text: " prim1abc ".into() });
    let (_, out) = update(ui, &r, Event::Activate { id: "room.join".into() });
    assert_eq!(out, vec![Intent::RoomJoin { token: "prim1abc".into(), name: "Ana".into() }]);
    // With company the page offers Leave instead.
    let mut two = in_room(2);
    two.room.implicit = true;
    let t = tree(&two, &at_tab(Tab::Room, 0));
    assert!(t.find("room.leave").is_some() && t.find("room.join").is_none());
}

#[test]
fn an_ordinary_room_of_one_keeps_leave_and_offers_no_join() {
    // A room you made or joined, with nobody else in it yet: Leave as ever, and no Join (the
    // daemon would refuse it, there is a room already).
    let r = in_room(1);
    assert!(!r.room.implicit);
    let t = tree(&r, &at_tab(Tab::Room, 0));
    assert!(t.find("room.leave").is_some() && t.find("room.join").is_none() && t.find("room.token").is_none());
    assert!(t.find("room.invite").is_some());
}

/// The owner's property: dragging the eye height slider never moves the world or the menu; one press of Apply rescales once.
#[test]
fn rule_fit_height_waits_for_apply() {
    let mut r = in_room(1);
    let mut f = fit_info();
    f.height_cm = 172.0;
    f.height_set = true;
    f.world_scale = 0.8; // avatar 1.376 m eye height over 1.72 m
    f.eye_avatar_m = Some(1.376);
    f.can_measure = true;
    r.fit = Some(f.clone());
    let p0 = || at_tab(Tab::Fit, 0);
    let drag = |r: &Reports, ui: UiState, v: f64| {
        let (u, out) = update(ui, r, Event::SetValue { id: "fit.height".into(), value: v });
        assert!(out.iter().all(|i| !matches!(i, Intent::FitHeight { .. })), "a drag to {v} must not ask for a new height: {out:?}");
        u
    };
    // nothing pending: Apply and Revert are off, with a reason, and a press asks for nothing
    let t = tree(&r, &p0());
    for id in ["fit.apply", "fit.revert"] {
        let n = t.find(id).unwrap();
        assert!(!n.enabled && n.disabled_reason.is_some(), "{id} is off with nothing pending");
    }
    assert_eq!(update(p0(), &r, Event::Activate { id: "fit.apply".into() }).1, vec![]);
    // a drag through many values: no height intent at any step, the row follows the finger, the world scale shown is the pending one
    let mut ui = p0();
    for v in [173.0, 176.0, 181.0, 190.0, 186.0] {
        ui = drag(&r, ui, v);
    }
    let t = tree(&r, &ui);
    assert_eq!(t.find("fit.height").unwrap().text, "186 cm, not applied");
    assert!(t.find("fit.scale").unwrap().text.starts_with("186 cm would give world scale 0.74 (now 0.80)"), "{}", t.find("fit.scale").unwrap().text);
    assert!(t.find("fit.apply").unwrap().enabled && t.find("fit.revert").unwrap().enabled);
    // the layout does not move while it is pending (the menu stays under the laser)
    let before = tree(&r, &p0());
    for id in ["fit.height", "fit.apply", "fit.revert", "fit.measure", "fit.armfit", "fit.scale", "fit.measure.note", "fit.arms"] {
        assert_eq!(before.find(id).unwrap().rect, t.find(id).unwrap().rect, "{id} moved");
    }
    // one press of Apply: exactly one height intent, with the pending value
    let (ui2, out) = update(ui.clone(), &r, Event::Activate { id: "fit.apply".into() });
    assert_eq!(out, vec![Intent::FitHeight { cm: 186.0 }]);
    // until the report shows the new height the row keeps showing it (no jump back), and once it does, nothing is pending
    assert_eq!(tree(&r, &ui2).find("fit.height").unwrap().text, "186 cm, not applied");
    let mut done = f.clone();
    done.height_cm = 186.0;
    done.world_scale = 0.74;
    r.fit = Some(done);
    let t = tree(&r, &ui2);
    assert_eq!(t.find("fit.height").unwrap().text, "186 cm");
    assert!(!t.find("fit.apply").unwrap().enabled, "nothing left to apply");
    assert_eq!(update(ui2, &r, Event::Activate { id: "fit.apply".into() }).1, vec![], "a second press asks for nothing");
    // Revert drops it without a word to the world
    r.fit = Some(f.clone());
    let (ui3, out) = update(drag(&r, p0(), 150.0), &r, Event::Activate { id: "fit.revert".into() });
    assert_eq!((out, tree(&r, &ui3).find("fit.height").unwrap().text.clone()), (vec![], "172 cm".to_string()));
    // a measurement that lands while a value is pending wins: the stale pending value is not shown
    let ui4 = drag(&r, p0(), 150.0);
    let mut measured = f.clone();
    measured.height_cm = 168.0;
    r.fit = Some(measured);
    assert_eq!(tree(&r, &ui4).find("fit.height").unwrap().text, "168 cm");
    // Measure now stays a direct, single action (and drops what was pending)
    let (ui5, out) = update(drag(&r, p0(), 150.0), &r, Event::Activate { id: "fit.measure".into() });
    assert_eq!(out, vec![Intent::FitMeasure]);
    assert!(ui5.fit_pending.is_none());
}

#[test]
fn a_dropped_member_is_marked_apart_from_one_who_left() {
    let mut r = in_room(4);
    r.room.members[1].presence = "dropped".into();
    r.room.members[1].online = false;
    r.room.members[2].presence = "offline".into();
    r.room.members[2].online = false;
    // An older host that sends no presence: `online` decides.
    r.room.members[3].online = true;
    let t = tree(&r, &at_tab(Tab::Room, 1));
    let row = |id: &str| t.find(id).unwrap_or_else(|| panic!("{id}")).clone();
    let (m0, m1, m2, m3) = (row("member.m0"), row("member.m1"), row("member.m2"), row("member.m3"));
    assert!(m1.text.ends_with("connection lost") && m1.tone == Tone::Warn, "{:?} {:?}", m1.text, m1.tone);
    assert!(m2.text.ends_with("offline") && m2.tone == Tone::Normal, "{:?}", m2.text);
    assert!(m3.text.ends_with("online") && m3.tone == Tone::Live, "{:?}", m3.text);
    assert!(m0.text.contains("(you)") && m0.text.ends_with("online"));
}
