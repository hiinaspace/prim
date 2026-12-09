//! Where the implicit (solo) room keeps its state, and the cleaning of what dead sessions left.
//!
//! One directory per session under `<state>/prim/solo/`, named `<pid>-<start-token>` (the start
//! token is the process's start time, see `prim_sys::proc::start_token`), so a reused pid can
//! never be mistaken for the session that made the directory.

use std::path::{Path, PathBuf};

pub(crate) fn root() -> PathBuf {
    prim_sys::paths::state_home().join("prim").join("solo")
}

/// This session's name: `<pid>-<start-token>`. `None` when the start token cannot be read.
pub(crate) fn own_name() -> Option<String> {
    Some(format!("{}-{}", std::process::id(), prim_sys::proc::own_start_token()?))
}

/// The state directory for this session's solo room, and whether it lives under a trusted root.
/// If the root is not a private real directory of ours (a symlink, someone else's, group-writable),
/// the room still gets a directory, but beside the root, where nothing ever scans.
pub(crate) fn state_dir() -> PathBuf {
    state_dir_in(&root())
}

pub(crate) fn state_dir_in(root: &Path) -> PathBuf {
    let name = own_name().unwrap_or_else(|| format!("{}-0", std::process::id()));
    if prepare_root(root) {
        root.join(name)
    } else {
        root.with_file_name(format!("solo-{name}"))
    }
}

/// Make sure `root` is a real directory that is ours and private, creating it if missing.
/// False when it is something else, in which case nothing is touched.
fn prepare_root(root: &Path) -> bool {
    match std::fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => prim_sys::fs::private_dir(root).is_ok() && trusted_root(root),
        Err(_) => false,
        Ok(_) => {
            if !is_real_dir_of_ours(root) {
                return false;
            }
            // A root an older build made with the default mode: tighten it (it is verified ours).
            let _ = prim_sys::fs::restrict_dir(root);
            trusted_root(root)
        }
    }
}

#[cfg(unix)]
fn is_real_dir_of_ours(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(p) {
        Ok(m) => m.is_dir() && !m.file_type().is_symlink() && m.uid() == unsafe { libc::geteuid() },
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_real_dir_of_ours(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// A real directory, ours, with no access for group or others.
fn trusted_root(root: &Path) -> bool {
    if !is_real_dir_of_ours(root) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if std::fs::symlink_metadata(root).map(|m| m.mode() & 0o077 != 0).unwrap_or(true) {
            return false;
        }
    }
    true
}

/// Can this join or resume target possibly work? Checked before the implicit room is given up, so
/// a malformed invite or an unknown room costs nothing. (A valid-looking token that the inviter
/// then refuses is handled by the supervisor, which returns to the implicit room.)
pub(crate) fn check_target(kind: &crate::RoomKind) -> Result<(), String> {
    match kind {
        crate::RoomKind::Join(t) => room_core::token::InviteToken::decode(t)
            .map(|_| ())
            .map_err(|e| format!("that is not a valid invite ({e:?}); you are still in your room")),
        crate::RoomKind::Resume(h) => {
            let id = room_core::RoomId::from_hex(h.trim()).ok_or("that is not a room id; you are still in your room")?;
            let dir = prim_sys::paths::state_home().join("prim").join("rooms").join(id.hex());
            if dir.is_dir() {
                Ok(())
            } else {
                Err("there is no saved room with that id; you are still in your room".into())
            }
        }
        crate::RoomKind::Found { .. } => Ok(()),
    }
}

/// What the lookup of a recorded session says.
#[derive(Debug, PartialEq)]
pub(crate) enum Life {
    Alive,
    Dead,
    /// Could not be told. Never treated as dead.
    Unknown,
}

pub(crate) fn life(pid: u32, token: &str) -> Life {
    match prim_sys::proc::start_token(pid) {
        Some(t) if t == token => Life::Alive,
        // Some other process has the pid: the session that wrote the name is gone.
        Some(_) => Life::Dead,
        None => {
            // No token: gone, or a zombie, or unreadable. Only a missing /proc entry is proof.
            #[cfg(target_os = "linux")]
            if !Path::new(&format!("/proc/{pid}")).exists() {
                return Life::Dead;
            }
            Life::Unknown
        }
    }
}

/// `<pid>-<digits>`: the only names the cleaner ever touches.
fn parse_name(n: &str) -> Option<(u32, &str)> {
    let (p, t) = n.split_once('-')?;
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((p.parse().ok()?, t))
}

/// Remove the directories of sessions that are gone. Does nothing unless `root` is a real
/// directory of ours with a private mode. Only entries named `<pid>-<token>` that are real
/// directories (not symlinks) and whose recorded process is positively dead are removed.
pub(crate) fn clean_dead_in(root: &Path, lookup: impl Fn(u32, &str) -> Life) {
    if !trusted_root(root) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
        let Some((pid, token)) = parse_name(&name) else { continue };
        let path = e.path();
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            _ => continue,
        }
        if lookup(pid, token) == Life::Dead {
            // `remove_dir_all` does not follow symlinks inside.
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

pub(crate) fn clean_dead() {
    clean_dead_in(&root(), life);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("prim-solo-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn private(p: &Path) {
        std::fs::create_dir_all(p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn a_symlinked_root_deletes_nothing() {
        let d = scratch("link");
        let rooms = d.join("rooms");
        for n in ["aaaa", "1234-5678", "999999999-1"] {
            private(&rooms.join(n));
            std::fs::write(rooms.join(n).join("identity.key"), b"k").unwrap();
        }
        symlink(&rooms, d.join("solo")).unwrap();
        clean_dead_in(&d.join("solo"), |_, _| Life::Dead);
        for n in ["aaaa", "1234-5678", "999999999-1"] {
            assert!(rooms.join(n).join("identity.key").exists(), "{n} was deleted through the symlink");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_root_that_is_not_private_is_left_alone() {
        let d = scratch("mode");
        let root = d.join("solo");
        private(&root);
        private(&root.join("1-1"));
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        clean_dead_in(&root, |_, _| Life::Dead);
        assert!(root.join("1-1").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_dead_sessions_directories_of_the_right_shape_go() {
        let d = scratch("shape");
        let root = d.join("solo");
        private(&root);
        let other = d.join("elsewhere");
        private(&other);
        std::fs::write(other.join("keep"), b"x").unwrap();
        for n in ["10-100", "20-200", "30-300", "notapid-5", "40-x", "50", ".pending-ab"] {
            private(&root.join(n));
        }
        symlink(&other, root.join("60-600")).unwrap();
        clean_dead_in(&root, |pid, _| match pid {
            10 | 60 => Life::Dead,
            20 => Life::Alive,
            _ => Life::Unknown,
        });
        assert!(!root.join("10-100").exists(), "a dead session's directory stays");
        for n in ["20-200", "30-300", "notapid-5", "40-x", "50", ".pending-ab"] {
            assert!(root.join(n).exists(), "{n} was removed");
        }
        assert!(root.join("60-600").symlink_metadata().is_ok() && other.join("keep").exists(), "a symlink entry was followed");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_live_process_is_alive_and_a_reused_pid_is_dead() {
        let me = std::process::id();
        let tok = prim_sys::proc::own_start_token().unwrap();
        assert_eq!(life(me, &tok), Life::Alive);
        assert_eq!(life(me, "1"), Life::Dead);
    }

    #[test]
    fn this_sessions_directory_is_under_a_private_root_and_a_bad_root_is_avoided() {
        let d = scratch("own");
        let root = d.join("solo");
        let dir = state_dir_in(&root);
        assert_eq!(dir.parent().unwrap(), root);
        assert!(trusted_root(&root));
        // A symlinked root: the room still gets a directory, beside it.
        let target = d.join("t");
        private(&target);
        let link = d.join("lnk");
        symlink(&target, &link).unwrap();
        let dir = state_dir_in(&link);
        assert_ne!(dir.parent().unwrap(), link);
        assert!(std::fs::read_dir(&target).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
