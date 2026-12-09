//! Where the implicit (solo) room keeps its state: a directory this process creates, owns and
//! removes, in the place the OS already cleans up.
//!
//! A solo room's state is ephemeral, so nothing scans for what a dead session left. The directory
//! is made exclusively (`mkdir` fails if the name exists, even as a symlink), with a random
//! suffix and mode 0700, under `$XDG_RUNTIME_DIR/prim/` (the platform temp dir where there is no
//! runtime dir). The path made is kept in memory ([`Dir`]); only that path is ever removed, and
//! never by following a symlink. If it cannot be made, the room is not founded.

use std::io;
use std::path::{Path, PathBuf};

/// A state directory this process created in this run.
#[derive(Debug)]
pub(crate) struct Dir {
    path: PathBuf,
}

impl Dir {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Remove what this process created. `remove_dir_all` does not follow symlinks.
    pub(crate) fn remove(self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn random_name() -> io::Result<String> {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(format!("solo-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()))
}

/// Create this session's solo state directory.
pub(crate) fn create() -> io::Result<Dir> {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(rt) => {
            let base = PathBuf::from(rt).join("prim");
            prim_sys::fs::private_dir(&base)?;
            create_in(&base, random_name)
        }
        None => create_in(&std::env::temp_dir(), random_name),
    }
}

/// Create a fresh directory in `base` named by `name()`. A name that exists (a directory, a
/// file, a symlink: anything) is never reused or touched; the next name is tried, a few times.
pub(crate) fn create_in(base: &Path, mut name: impl FnMut() -> io::Result<String>) -> io::Result<Dir> {
    let mut last = io::Error::other("no name");
    for _ in 0..8 {
        let path = base.join(name()?);
        match prim_sys::fs::create_private_new_dir(&path) {
            Ok(()) => return Ok(Dir { path }),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// Can this join or resume possibly work? The room daemon's own preflight, on the argument list
/// it will be given (parsed by its own parser: both `--state-dir X` and `--state-dir=X`, the last
/// one wins, the environment's extras included), asked before the implicit room is given up. A bad
/// token, a saved room that is missing or does not decode, a token for a room already saved ("use
/// resume") cost nothing. What only the inviter can say (a refused or used-up invite) may still
/// cost the solo room, which is refounded.
pub(crate) fn check_target(kind: &crate::RoomKind, args: &[String]) -> Result<(), String> {
    if matches!(kind, crate::RoomKind::Found { .. }) {
        return Ok(());
    }
    crate::daemon::preflight(kind, args).map_err(|e| format!("{e}; you are still in your room"))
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

    #[test]
    fn a_directory_that_already_has_the_name_is_never_removed_or_reused() {
        let d = scratch("exists");
        // A directory with the first name, a symlink with the second, a file with the third.
        std::fs::create_dir(d.join("a")).unwrap();
        std::fs::write(d.join("a").join("precious"), b"x").unwrap();
        let elsewhere = d.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("precious"), b"y").unwrap();
        symlink(&elsewhere, d.join("b")).unwrap();
        std::fs::write(d.join("c"), b"z").unwrap();
        let mut names = ["a", "b", "c", "fresh"].into_iter();
        let made = create_in(&d, || Ok(names.next().unwrap().to_string())).unwrap();
        assert_eq!(made.path(), d.join("fresh"));
        made.remove();
        assert!(!d.join("fresh").exists(), "what it made is removed");
        assert!(d.join("a").join("precious").exists(), "a pre-existing directory was touched");
        assert!(elsewhere.join("precious").exists(), "a symlink was followed");
        assert!(d.join("b").symlink_metadata().is_ok() && d.join("c").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn running_out_of_names_fails_to_create() {
        let d = scratch("names");
        std::fs::create_dir(d.join("a")).unwrap();
        assert!(create_in(&d, || Ok("a".into())).is_err());
        assert!(d.join("a").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_directory_is_private_and_exit_removes_exactly_the_created_one() {
        let d = scratch("exit");
        let one = create_in(&d, random_name).unwrap();
        let two = create_in(&d, random_name).unwrap();
        assert_ne!(one.path(), two.path());
        assert_eq!(std::fs::metadata(one.path()).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::write(one.path().join("room.bin"), b"r").unwrap();
        let (p1, p2) = (one.path().to_path_buf(), two.path().to_path_buf());
        one.remove();
        assert!(!p1.exists(), "the one made and released is gone");
        assert!(p2.exists(), "another directory beside it is not touched");
        two.remove();
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn resume(id: &str) -> crate::RoomKind {
        crate::RoomKind::Resume(id.to_string())
    }

    #[test]
    fn a_resume_with_no_saved_room_is_refused_before_anything_is_given_up() {
        let d = scratch("target");
        let args = vec![format!("--state-dir={}", d.display())];
        let id = "00".repeat(32);
        let e = check_target(&resume(&id), &args).unwrap_err();
        assert!(e.contains("nothing to resume") && e.contains("still in your room"), "{e}");
        assert!(check_target(&resume("zz"), &[]).is_err());
        assert!(check_target(&crate::RoomKind::Join("junk".into()), &[]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_saved_room_that_does_not_decode_is_refused_too() {
        let d = scratch("decode");
        std::fs::write(d.join("room.bin"), b"not a room").unwrap();
        let args = vec![format!("--state-dir={}", d.display())];
        let e = check_target(&resume(&"00".repeat(32)), &args).unwrap_err();
        assert!(e.contains("room.bin"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_state_dir_is_read_as_the_daemon_reads_it() {
        let a = scratch("argsa");
        let b = scratch("argsb");
        std::fs::write(b.join("room.bin"), b"junk").unwrap();
        let id = "00".repeat(32);
        // Separate-value form, and the last --state-dir wins: a (nothing saved) then b (junk).
        let sep = vec!["--state-dir".to_string(), a.display().to_string(), format!("--state-dir={}", b.display())];
        let e = check_target(&resume(&id), &sep).unwrap_err();
        assert!(e.contains("room.bin:") || e.contains("room.bin"), "{e}");
        assert!(!e.contains("nothing to resume"), "read the first --state-dir, not the last: {e}");
        // Reversed: b then a; a has nothing saved.
        let rev = vec![format!("--state-dir={}", b.display()), "--state-dir".to_string(), a.display().to_string()];
        let e = check_target(&resume(&id), &rev).unwrap_err();
        assert!(e.contains("nothing to resume"), "{e}");
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn the_environments_extra_arguments_are_part_of_what_is_asked() {
        // The daemon appends PRIM_SESSION_DAEMON_ARGS after the caller's, so the check does too.
        let (a, b) = (scratch("envargs-a"), scratch("envargs-b"));
        std::fs::write(b.join("room.bin"), b"junk").unwrap();
        let env = |v: &str| (v == "PRIM_SESSION_DAEMON_ARGS").then(|| format!("--state-dir={}", b.display()));
        let caller = vec![format!("--state-dir={}", a.display())];
        // The caller's dir has nothing saved; the environment's (appended, so last) holds junk.
        let e = crate::daemon::preflight_with(&resume(&"00".repeat(32)), &caller, env).unwrap_err();
        assert!(!e.contains("nothing to resume"), "the environment's argument was not read: {e}");
        let e = crate::daemon::preflight_with(&resume(&"00".repeat(32)), &caller, |_| None).unwrap_err();
        assert!(e.contains("nothing to resume"), "{e}");
        let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
    }

    #[test]
    fn a_resume_id_is_not_trimmed_the_daemon_does_not_trim_it() {
        let id = format!(" {} ", "00".repeat(32));
        assert!(check_target(&resume(&id), &[]).is_err());
    }
}
