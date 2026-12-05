//! Where Prim keeps sockets, state and settings for the current user.
//!
//! On Linux this is exactly the XDG layout the code always used. On Windows the XDG
//! variables still win when set (tests and `PRIM_*` overrides rely on that), then
//! `%LOCALAPPDATA%` (state, runtime) and `%APPDATA%` (settings).

use std::path::PathBuf;

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Base of per-user state (`<base>/prim/rooms`, `<base>/prim/session`).
pub fn state_home() -> PathBuf {
    env_dir("XDG_STATE_HOME")
        .or_else(platform::default_state_home)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Base of per-user settings (`<base>/prim/audio.json`).
pub fn config_home() -> PathBuf {
    env_dir("XDG_CONFIG_HOME")
        .or_else(platform::default_config_home)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The default room-daemon endpoint: `<runtime>/prim/room.sock` (a Unix socket on Linux; on
/// Windows the endpoint file described in [`crate::ipc`]).
pub fn default_room_socket() -> PathBuf {
    match env_dir("XDG_RUNTIME_DIR") {
        Some(d) => d.join("prim").join("room.sock"),
        None => platform::fallback_runtime().join("room.sock"),
    }
}

/// The machine's host name, when the platform will tell without a syscall binding.
pub fn hostname() -> Option<String> {
    platform::hostname().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(unix)]
mod platform {
    use super::*;

    pub fn default_state_home() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state"))
    }

    pub fn default_config_home() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"))
    }

    pub fn fallback_runtime() -> PathBuf {
        PathBuf::from(format!("/tmp/prim-{}", uid()))
    }

    fn uid() -> String {
        // The owner of /proc/self is this process's uid; no libc call needed.
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").map(|m| m.uid().to_string()).unwrap_or_else(|_| "0".into())
    }

    pub fn hostname() -> Option<String> {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("HOSTNAME").ok())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    pub fn default_state_home() -> Option<PathBuf> {
        env_dir("LOCALAPPDATA")
    }

    pub fn default_config_home() -> Option<PathBuf> {
        env_dir("APPDATA").or_else(|| env_dir("LOCALAPPDATA"))
    }

    /// `%LOCALAPPDATA%\prim\run`: under the user profile, so only this user (and
    /// administrators) can read the endpoint file's secret.
    pub fn fallback_runtime() -> PathBuf {
        env_dir("LOCALAPPDATA").unwrap_or_else(std::env::temp_dir).join("prim").join("run")
    }

    pub fn hostname() -> Option<String> {
        std::env::var("COMPUTERNAME").ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_default_ends_in_room_sock() {
        assert_eq!(default_room_socket().file_name().unwrap(), "room.sock");
    }

    #[test]
    fn state_and_config_are_absolute_or_dot() {
        for p in [state_home(), config_home()] {
            assert!(p.is_absolute() || p == PathBuf::from("."), "{p:?}");
        }
    }

    #[test]
    fn hostname_is_not_empty_when_present() {
        if let Some(h) = hostname() {
            assert!(!h.is_empty() && !h.contains('\n'));
        }
    }

    #[cfg(unix)]
    #[test]
    fn hostname_is_trimmed_like_the_code_it_replaced() {
        // The old inline code trimmed the kernel's answer and ignored an empty one.
        if let Ok(raw) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
            if !raw.trim().is_empty() {
                assert_eq!(hostname().unwrap(), raw.trim());
            }
        }
    }
}
