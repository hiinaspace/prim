//! The two menus (S, 2026-12-24: "the same split as vrchat or chilloutvr with quick menu attached to the hand that
//! activates it + the bigger menu with the tabs to the left side"): the Quick Menu's tiles, the Main Menu's tab bar
//! with the microphone at its foot and the Settings sections, and how one leads to the other.

mod common;
use common::*;
use prim_view::layout::*;
use prim_view::*;

fn room(n: usize, implicit: bool) -> Reports {
    let mut r = ready();
    r.room = RoomInfo {
        phase: "in_room".into(),
        lifecycle: "open".into(),
        implicit,
        name: "Ana".into(),
        my_id: "ab12".into(),
        members: (0..n).map(|i| Member { id: format!("m{i}"), name: format!("Person {i}"), me: i == 0, online: true, ..Default::default() }).collect(),
        ..Default::default()
    };
    r
}

/// A client with every page: avatars, worlds to choose from, video.
fn full(mut r: Reports) -> Reports {
    r.avatars = Some(AvatarsInfo::default());
    r.worlds = Some(WorldsInfo { entries: vec![WorldEntry { id: "a".into(), name: "A".into(), ..Default::default() }, WorldEntry { id: "b".into(), name: "B".into(), ..Default::default() }], ..Default::default() });
    r.watch = Some(WatchInfo::default());
    r
}

fn quick() -> UiState {
    UiState { quick: true, ..Default::default() }
}

fn ids_in(n: &Node) -> Vec<String> {
    n.children.iter().map(|c| c.id.clone()).collect()
}

/// Every node inside the panel and inside its parent; siblings never overlap.
fn assert_tidy(t: &UiTree) {
    let panel = t.root.rect;
    assert_eq!((panel.w, panel.h), (t.width, t.height));
    t.root.walk(&mut |n| {
        assert!(panel.contains(&n.rect), "{} leaves the panel: {:?}", n.id, n.rect);
        for c in &n.children {
            if n.id != "voice" && n.role == Role::Group && !n.children.is_empty() && n.rect != Rect::default() {
                assert!(n.rect.contains(&c.rect), "{} is outside {}", c.id, n.id);
            }
        }
        for (i, a) in n.children.iter().enumerate() {
            for b in &n.children[i + 1..] {
                assert!(!a.rect.overlaps(&b.rect), "{} overlaps {}", a.id, b.id);
            }
        }
    });
}

#[test]
fn alone_the_quick_menu_leads_with_join_a_friend_and_invite_a_friend() {
    // First run: alone in the room you start in. Two wide tiles on top, the microphone and the pages under them.
    let r = full(room(1, true));
    let t = tree(&r, &quick());
    assert_eq!(t.mode, "quick");
    let tiles = node(&t, "quick.tiles");
    assert_eq!(ids_in(&tiles.children[0]), ["quick.join", "quick.invite"]);
    assert_eq!(ids_in(&tiles.children[1]), ["voice.mic", "quick.avatars", "quick.worlds", "quick.film", "quick.settings"]);
    assert_eq!(node(&t, "quick.join").label, "Join a friend");
    assert_eq!(node(&t, "quick.invite").label, "Invite a friend");
    assert!(t.find("quick.leave").is_none(), "nothing to leave in a room of your own");
    // the two big ones are the biggest targets on it
    let big = node(&t, "quick.join").rect;
    for id in ["voice.mic", "quick.avatars", "quick.settings"] {
        assert!(node(&t, id).rect.w < big.w, "{id}");
    }
    assert_tidy(&t);
}

#[test]
fn with_people_the_quick_menu_has_mic_invite_and_leave() {
    // No Join here: the daemon joins only from the room you start in.
    let r = full(room(3, false));
    let t = tree(&r, &quick());
    let tiles = node(&t, "quick.tiles");
    assert_eq!(ids_in(&tiles.children[0]), ["voice.mic", "quick.invite", "quick.leave"]);
    assert_eq!(ids_in(&tiles.children[1]), ["quick.avatars", "quick.worlds", "quick.film", "quick.settings"]);
    assert_eq!(node(&t, "voice.mic").text, "Muted");
    assert_tidy(&t);
    // Pages the client has not got have no tile.
    let t = tree(&room(3, false), &quick());
    assert_eq!(ids_in(&node(&t, "quick.tiles").children[1]), ["quick.settings"]);
    assert_tidy(&t);
}

#[test]
fn pressing_invite_alone_keeps_the_tiles_in_place_and_join_becomes_leave() {
    // Invite makes the room you start in an ordinary one (kept, and a Join there is refused): the Invite tile stays
    // where it was pressed, and the tile beside it turns into Leave.
    let before = tree(&full(room(1, true)), &quick());
    let after = tree(&full(room(1, false)), &quick());
    assert_eq!(node(&before, "quick.invite").rect, node(&after, "quick.invite").rect);
    assert_eq!(node(&after, "quick.leave").rect, node(&before, "quick.join").rect);
    assert!(after.find("quick.join").is_none());
    assert_eq!(node(&before, "voice.mic").rect, node(&after, "voice.mic").rect);
    assert_tidy(&after);
}

#[test]
fn the_quick_menu_keeps_one_size_and_its_tiles_stay_big() {
    // Whoever is in the room and whatever voice says, the Quick Menu is one size (the quad on the hand does not jump).
    let mut sizes = vec![];
    for r in [full(room(1, true)), full(room(4, false)), room(2, false), ready(), full(room(1, false))] {
        for v in all_states() {
            let mut r = r.clone();
            r.voice = v.voice.clone();
            r.voice_at_ms = v.voice_at_ms;
            r.now_ms = v.now_ms;
            let t = tree(&r, &quick());
            sizes.push((t.width, t.height));
            assert_tidy(&t);
            t.root.walk(&mut |n| {
                if matches!(n.role, Role::Button | Role::Toggle) {
                    // In the headset a tile is at least 7 degrees across and 9 tall at a forearm's distance (a Main
                    // Menu row is 3.8): one easy press for the other hand's laser.
                    let w = vr_degrees(n.rect.w, QUICK_W, VR_QUICK_WIDTH_M, VR_QUICK_DIST_M);
                    let h = vr_degrees(n.rect.h, QUICK_W, VR_QUICK_WIDTH_M, VR_QUICK_DIST_M);
                    assert!(w >= 7.0 && h >= 9.0, "{} is {w:.1} x {h:.1} degrees", n.id);
                }
            });
        }
    }
    sizes.dedup();
    assert_eq!(sizes, vec![(QUICK_W, quick_height())]);
}

#[test]
fn a_main_menu_row_is_at_least_3_8_degrees_in_the_headset() {
    let row = vr_degrees(ROW_H, WIDTH, VR_MAIN_WIDTH_M, VR_MAIN_DIST_M);
    assert!(row >= 3.8, "a row is {row:.2} degrees");
    let tab = vr_degrees(TAB_H, WIDTH, VR_MAIN_WIDTH_M, VR_MAIN_DIST_M);
    assert!(tab >= 5.0, "a tab is {tab:.2} degrees");
}

#[test]
fn quick_tiles_do_what_they_say() {
    let r = full(room(3, false));
    let press = |id: &str| click(quick(), &r, id);
    assert_eq!(press("quick.invite").1, vec![Intent::RoomInviteCopy], "one press makes the invite and copies it");
    let alone = full(room(1, true));
    assert_eq!(click(quick(), &alone, "quick.join").1, vec![Intent::RoomPasteJoin], "one press joins what is on the clipboard");
    assert_eq!(press("quick.leave").1, vec![Intent::RoomLeave]);
    assert!(matches!(press("voice.mic").1.as_slice(), [Intent::SetMic { on: true, .. }]));
    assert!(press("voice.mic").0.quick, "the microphone keeps the Quick Menu open");
    // A page tile opens the Main Menu on that page.
    for (id, tab) in [("quick.avatars", Tab::Avatars), ("quick.worlds", Tab::Worlds), ("quick.film", Tab::Theater), ("quick.settings", Tab::Own)] {
        let (ui, out) = press(id);
        assert!(out.is_empty() && !ui.quick && ui.tab == tab, "{id}: {ui:?}");
        let t = tree(&r, &ui);
        assert_eq!(t.mode, "main");
        assert_eq!((t.width, t.height), (WIDTH, height()));
    }
    // No invite on the clipboard: the host sends `menu.join`, and the Room page's join row says what to do.
    let (ui, _) = click(quick(), &r, "menu.join");
    let t = tree(&r, &ui);
    assert_eq!((t.mode.as_str(), t.tab.as_str()), ("main", "room"));
    assert!(node(&t, "notice.action").text.contains("invite"), "{}", node(&t, "notice.action").text);
    // Not in a room: Start a room in place of Invite.
    let mut r2 = ready();
    r2.room.phase = "choose".into();
    let t = tree(&r2, &quick());
    assert!(t.find("quick.host").is_some() && t.find("quick.invite").is_none());
    assert_eq!(click(quick(), &r2, "quick.host").1, vec![Intent::RoomHost { name: String::new() }]);
    // Joining: Cancel, and Join a friend says why it is off.
    r2.room.phase = "pending".into();
    r2.room.joining = true;
    let t = tree(&r2, &quick());
    assert!(!node(&t, "quick.join").enabled);
    assert_eq!(click(quick(), &r2, "quick.cancel").1, vec![Intent::RoomCancel]);
    assert!(node(&t, "notice.action").text.starts_with("Joining"));
}

#[test]
fn the_host_opens_either_menu() {
    let r = full(room(2, false));
    let (ui, out) = click(UiState { tab: Tab::Worlds, ..Default::default() }, &r, "menu.quick");
    assert!(ui.quick && out.is_empty());
    let (ui, _) = click(ui, &r, "menu.main");
    assert!(!ui.quick && ui.tab == Tab::Worlds, "the Main Menu comes back where it was");
}

#[test]
fn the_tab_bar_is_on_the_left_with_the_mic_at_its_foot() {
    let r = full(room(2, false));
    for tab in [Tab::Room, Tab::Avatars, Tab::Worlds, Tab::Theater, Tab::Own, Tab::Volumes, Tab::Fit] {
        let t = tree(&r, &UiState { tab, ..Default::default() });
        assert_eq!(t.mode, "main");
        assert_eq!((t.width, t.height, t.ref_width, t.ref_height), (WIDTH, height(), WIDTH, height()));
        let bar = node(&t, "voice.tabs");
        assert_eq!(ids_in(bar), ["tab.room", "tab.avatars", "tab.worlds", "tab.theater", "tab.settings"]);
        let labels: Vec<_> = bar.children.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(labels, ["Room", "Avatar", "Worlds", "Video", "Settings"], "the words players know");
        // one lit, and it is the page's (Settings for its three sections)
        let lit: Vec<_> = bar.children.iter().filter(|n| n.value == Value::Bool(true)).map(|n| n.id.as_str()).collect();
        let want = match tab {
            Tab::Own | Tab::Volumes | Tab::Fit => "tab.settings",
            t => match t {
                Tab::Room => "tab.room",
                Tab::Avatars => "tab.avatars",
                Tab::Worlds => "tab.worlds",
                _ => "tab.theater",
            },
        };
        assert_eq!(lit, [want], "{tab:?}");
        // the bar is left of everything else, the microphone under it
        let mic = node(&t, "voice.mic").rect;
        for n in &bar.children {
            assert!(n.rect.x + n.rect.w <= CONTENT_X && n.rect.y + n.rect.h <= mic.y, "{}", n.id);
        }
        assert_eq!(mic.y + mic.h, height() - PAD, "the microphone is at the foot of the bar");
        for id in ["voice.page", "voice.head", "voice.status", "voice.pager"] {
            assert!(node(&t, id).rect.x >= CONTENT_X, "{id} is right of the bar");
        }
        assert_tidy(&t);
    }
}

#[test]
fn settings_has_voice_volumes_and_advanced_and_remembers_which() {
    let r = full(room(2, false));
    let t = tree(&r, &UiState { tab: Tab::Own, ..Default::default() });
    let head = node(&t, "voice.head");
    assert_eq!(ids_in(head), ["tab.own", "tab.volumes", "tab.fit"]);
    let labels: Vec<_> = head.children.iter().map(|n| n.label.as_str()).collect();
    assert_eq!(labels, ["Voice", "Volumes", "Advanced"]);
    // Voice ends with Quit; the microphone is not repeated on the page (it is in the bar)
    let page = node(&t, "voice.page");
    assert_eq!(page.children[ROWS - 1].children[0].id, "room.quit");
    assert_eq!(t.nodes().iter().filter(|n| n.id == "voice.mic").count(), 1);
    // Settings goes back to the section last shown
    let (ui, _) = click(UiState::default(), &r, "tab.volumes");
    let (ui, _) = click(ui, &r, "tab.room");
    let (ui, _) = click(ui, &r, "tab.settings");
    assert_eq!(ui.tab, Tab::Volumes);
    let (ui, _) = click(UiState { quick: true, ..ui }, &r, "quick.settings");
    assert_eq!((ui.quick, ui.tab), (false, Tab::Volumes));
    // A page shows its title in the header strip.
    let t = tree(&r, &UiState { tab: Tab::Worlds, ..Default::default() });
    assert_eq!(node(&t, "page.title").text, "Worlds");
}

#[test]
fn advanced_holds_the_fit_tools_and_the_debug_text_toggle() {
    let mut r = full(room(2, false));
    // without the fit tools Advanced is one page with the debug text
    let t = tree(&r, &UiState { tab: Tab::Fit, ..Default::default() });
    assert_eq!((t.tab.as_str(), t.pages), ("fit", 1));
    assert_eq!(node(&t, "settings.debug").text, "off");
    r.fit = Some(FitInfo::default());
    let t = tree(&r, &UiState { tab: Tab::Fit, ..Default::default() });
    assert_eq!(t.pages, 3);
    assert!(t.find("fit.height").is_some() && t.find("settings.debug").is_some());
    assert_tidy(&t);
    // off by default; a press (or F3, from anywhere, menu closed) turns it on and saves it
    assert!(!UiState::default().settings.debug_text);
    let (ui, out) = click(UiState::default(), &r, "settings.debug");
    assert_eq!(out, vec![Intent::SetDebugText { on: true }]);
    assert!(ui.settings.debug_text);
    assert_eq!(node(&tree(&r, &UiState { tab: Tab::Fit, ..ui.clone() }), "settings.debug").text, "on");
    let saved: Settings = serde_json::from_str(&serde_json::to_string(&ui.settings).unwrap()).unwrap();
    assert!(saved.debug_text);
    let (_, out) = click(ui, &r, "settings.debug");
    assert_eq!(out, vec![Intent::SetDebugText { on: false }]);
    // an old settings file without it reads as off
    let old: Settings = serde_json::from_str(r#"{"media":80,"voice":100,"people":{},"mute_hint":true}"#).unwrap();
    assert!(!old.debug_text);
}

#[test]
fn the_room_page_has_no_debug_words() {
    // "In the room (open) - attached to a running daemon", "(id ab12)": developer text, not on the first screen.
    let mut r = room(1, true);
    r.room.attached = true;
    for ui in [UiState { tab: Tab::Room, ..Default::default() }, quick()] {
        let t = tree(&r, &ui);
        for n in t.nodes() {
            for w in [&n.text, &n.label] {
                assert!(!w.contains("daemon") && !w.contains("ab12") && !w.contains("(open)"), "{}: {w}", n.id);
            }
        }
    }
}
