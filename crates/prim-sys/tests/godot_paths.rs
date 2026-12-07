//! The Godot client and the Rust side must pick the same files. The GDScript that computes
//! default paths cannot run here (no engine), so this reads it: every use of a Windows-only
//! environment variable must sit behind the same OS check the `.exe` suffix uses, so Linux
//! resolves exactly what it did before; and on Windows the fallbacks must be the ones
//! `prim-sys` uses (`APPDATA`, then `LOCALAPPDATA`, for config; `LOCALAPPDATA` for runtime).

use std::path::PathBuf;

fn client(rel: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../client").join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Every non-comment line that reads `var` must also test for Windows (in the
/// few lines above, as the `if` that opens the block).
fn assert_guarded(src: &str, file: &str, var: &str) {
    let lines: Vec<&str> = src.lines().collect();
    let mut seen = 0;
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with('#') || !l.contains(&format!("get_environment(\"{var}\")")) {
            continue;
        }
        seen += 1;
        // The check opens the block this line sits in, a few lines up at most.
        let ctx = lines[i.saturating_sub(5)..=i].join("\n");
        assert!(ctx.contains("OS.get_name() == \"Windows\""), "{file}:{}: {var} is read without an OS check: {l}", i + 1);
    }
    assert!(seen > 0, "{file} no longer mentions {var}: update this test with the code");
}

#[test]
fn windows_only_variables_are_behind_an_os_check() {
    let main = client("main.gd");
    assert_guarded(&main, "main.gd", "LOCALAPPDATA");
    let vp = client("ui/voice_panel.gd");
    assert_guarded(&vp, "voice_panel.gd", "APPDATA");
    assert_guarded(&vp, "voice_panel.gd", "LOCALAPPDATA");
}

#[test]
fn on_windows_godot_falls_back_like_prim_sys_does() {
    let vp = client("ui/voice_panel.gd");
    let a = vp.find("get_environment(\"APPDATA\")").expect("APPDATA fallback");
    let l = vp.find("get_environment(\"LOCALAPPDATA\")").expect("LOCALAPPDATA fallback after APPDATA");
    assert!(a < l, "config: APPDATA first, then LOCALAPPDATA (prim-sys config_home)");
    // The runtime directory is %LOCALAPPDATA%\prim\run, as in prim-sys.
    assert!(client("main.gd").contains("path_join(\"prim/run/rt.sock\")"));
}

/// Rust's `temp_dir()` on Windows tries `TMP`, then `TEMP`, then `USERPROFILE`.
#[test]
fn godot_temp_fallback_follows_rusts_order() {
    let main = client("main.gd");
    let tmp = main.find("get_environment(\"TMP\")").expect("TMP is read first");
    let temp = main.find("get_environment(\"TEMP\")").expect("TEMP second");
    assert!(tmp < temp, "TMP before TEMP, as std::env::temp_dir");
}

/// prim-sys config_home on Windows ends in `.`, never in `HOME/.config`.
#[test]
fn the_home_fallback_is_not_used_on_windows() {
    let vp = client("ui/voice_panel.gd");
    for (i, l) in vp.lines().enumerate() {
        if l.contains("get_environment(\"HOME\")") && !l.trim_start().starts_with('#') {
            let lines: Vec<&str> = vp.lines().collect();
            let ctx = lines[i.saturating_sub(2)..=i].join("\n");
            assert!(ctx.contains("OS.get_name() != \"Windows\""), "voice_panel.gd:{}: HOME is read on Windows too: {l}", i + 1);
        }
    }
}
