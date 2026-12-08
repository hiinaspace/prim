//! Where Prim's local sockets and logs live, and how to find the `prim` binary. Shared by
//! the session supervisor, `prim ctl`, the dev window and Godot.

use std::path::{Path, PathBuf};

/// The room daemon's local API socket: `$PRIM_SOCKET`, else
/// `$XDG_RUNTIME_DIR/prim/room.sock` (the same default `prim room` uses).
pub fn room_socket() -> PathBuf {
    if let Some(p) = std::env::var_os("PRIM_SOCKET").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    prim_sys::paths::default_room_socket()
}

pub fn rt_socket(room_sock: &Path) -> PathBuf {
    room_sock.with_file_name("rt.sock")
}

/// The session supervisor's control socket, beside `room.sock`.
pub fn session_socket(room_sock: &Path) -> PathBuf {
    room_sock.with_file_name("session.sock")
}

/// Where `prim voice` publishes the live microphone level while it is running.
pub fn voice_levels(room_sock: &Path) -> PathBuf {
    room_sock.with_file_name("voice.levels")
}

/// Where the session publishes whether its tray is live (`1` / `0`) for the voice client it
/// supervises. The only channel by which a tray state reaches voice after it starts.
pub fn voice_tray_state(room_sock: &Path) -> PathBuf {
    room_sock.with_file_name("voice.tray")
}

/// Where `prim voice` publishes the device lists, selection and gains for the menu.
pub fn voice_audio_state(room_sock: &Path) -> PathBuf {
    room_sock.with_file_name("voice.audio.json")
}

/// Logs of what the session spawned (`room.log`, `voice.log`, `session.log`).
pub fn log_dir() -> PathBuf {
    let d = prim_sys::paths::state_home().join("prim").join("session");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// The multi-call binary's file name on this platform.
pub const PRIM_EXE_NAME: &str = if cfg!(windows) { "prim.exe" } else { "prim" };

/// The `prim` binary to spawn: `$PRIM_BIN` (also the old `$PRIM_UI_EXE`), then a sibling
/// of this executable, then `prim` on `PATH`.
pub fn prim_exe() -> PathBuf {
    for var in ["PRIM_BIN", "PRIM_UI_EXE"] {
        if let Some(p) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return PathBuf::from(p);
        }
    }
    if let Ok(me) = std::env::current_exe() {
        if me.file_name().is_some_and(|n| n == PRIM_EXE_NAME) {
            return me;
        }
        if let Some(sib) = me.parent().map(|d| d.join(PRIM_EXE_NAME)).filter(|p| p.exists()) {
            return sib;
        }
    }
    PathBuf::from(PRIM_EXE_NAME)
}
