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

/// Where the person's own avatars, worlds and the downloaded-avatar cache live by default.
///
/// | | Linux | Windows |
/// |---|---|---|
/// | avatars | `$XDG_DATA_HOME/prim/avatars` | `%LOCALAPPDATA%\prim\avatars` |
/// | worlds | `$XDG_DATA_HOME/prim/worlds` | `%LOCALAPPDATA%\prim\worlds` |
/// | cache root (holds the `CACHEDIR.TAG`) | `$XDG_CACHE_HOME/prim` | `%LOCALAPPDATA%\prim\cache` |
/// | downloaded avatar blobs | `<cache root>/avatars/blobs` | `<cache root>\avatars\blobs` |
///
/// The XDG variables win on both systems when set; the home is `HOME` (Linux) or `USERPROFILE`
/// (Windows). The client's `ui/paths.gd` computes the same table, and
/// `tests/fixtures/library_paths.json` is checked by both. Paths are joined with `/` (Windows
/// accepts it); a path that cannot be worked out (no home) is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    pub data_home: String,
    pub avatars_dir: String,
    pub worlds_dir: String,
    pub cache_home: String,
    pub avatar_cache_dir: String,
}

/// `windows`: apply the Windows rules (the unit tests run them anywhere); `get`: the environment.
pub fn library_from(windows: bool, get: &dyn Fn(&str) -> Option<String>) -> Library {
    let var = |n: &str| get(n).filter(|v| !v.is_empty()).map(|v| v.replace('\\', "/").trim_end_matches('/').to_string());
    let home = if windows { var("USERPROFILE") } else { var("HOME") };
    let local = || var("LOCALAPPDATA").or_else(|| home.as_ref().map(|h| format!("{h}/AppData/Local")));
    let data_home = var("XDG_DATA_HOME").or_else(|| if windows { local() } else { home.as_ref().map(|h| format!("{h}/.local/share")) });
    let cache_home = var("XDG_CACHE_HOME")
        .map(|c| format!("{c}/prim"))
        .or_else(|| if windows { local().map(|l| format!("{l}/prim/cache")) } else { home.as_ref().map(|h| format!("{h}/.cache/prim")) });
    let join = |base: &Option<String>, rest: &str| base.as_ref().map(|b| format!("{b}/{rest}")).unwrap_or_default();
    Library {
        avatars_dir: join(&data_home, "prim/avatars"),
        worlds_dir: join(&data_home, "prim/worlds"),
        avatar_cache_dir: join(&cache_home, "avatars/blobs"),
        data_home: data_home.unwrap_or_default(),
        cache_home: cache_home.unwrap_or_default(),
    }
}

/// The library paths for this process's own environment and platform.
pub fn library() -> Library {
    library_from(cfg!(windows), &|n| std::env::var(n).ok())
}

/// Content of the `CACHEDIR.TAG` the cache root carries (https://bford.info/cachedir/).
pub const CACHEDIR_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This directory holds downloads Prim can fetch again.\n";

/// Creates the downloaded-avatar cache directory and, with it, the root's `CACHEDIR.TAG` (never
/// overwriting one). The caller passes the paths so tests stay in a scratch directory.
pub fn ensure_cache(lib: &Library) -> std::io::Result<()> {
    if lib.avatar_cache_dir.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no home directory"));
    }
    std::fs::create_dir_all(&lib.avatar_cache_dir)?;
    let tag = std::path::Path::new(&lib.cache_home).join("CACHEDIR.TAG");
    if !tag.exists() {
        std::fs::write(tag, CACHEDIR_TAG)?;
    }
    Ok(())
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

    fn lib_of(windows: bool, pairs: &[(&str, &str)]) -> Library {
        let m: std::collections::HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        library_from(windows, &|n| m.get(n).cloned())
    }

    /// The same table `client/ui/paths.gd` computes: one fixture file, read by both tests.
    #[test]
    fn library_matches_the_shared_fixture() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/library_paths.json")).unwrap();
        let cases = serde_json::from_str::<serde_json::Value>(&text).unwrap();
        for c in cases.as_array().unwrap() {
            let env: Vec<(String, String)> = c["env"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect();
            let pairs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let got = lib_of(c["os"] == "windows", &pairs);
            let w = &c["want"];
            let name = c["name"].as_str().unwrap();
            assert_eq!(got.data_home, w["data_home"].as_str().unwrap(), "{name}");
            assert_eq!(got.avatars_dir, w["avatars_dir"].as_str().unwrap(), "{name}");
            assert_eq!(got.worlds_dir, w["worlds_dir"].as_str().unwrap(), "{name}");
            assert_eq!(got.cache_home, w["cache_home"].as_str().unwrap(), "{name}");
            assert_eq!(got.avatar_cache_dir, w["avatar_cache_dir"].as_str().unwrap(), "{name}");
        }
    }

    #[test]
    fn cache_dir_gets_its_tag_once_in_scratch() {
        let d = std::env::temp_dir().join(format!("prim-sys-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let base = d.to_string_lossy().replace('\\', "/");
        let lib = lib_of(false, &[("HOME", "/nonexistent-home"), ("XDG_CACHE_HOME", &base)]);
        assert!(lib.avatar_cache_dir.starts_with(&base), "{lib:?}");
        ensure_cache(&lib).unwrap();
        let tag = d.join("prim").join("CACHEDIR.TAG");
        assert_eq!(std::fs::read_to_string(&tag).unwrap(), CACHEDIR_TAG);
        assert!(d.join("prim/avatars/blobs").is_dir());
        std::fs::write(&tag, "mine").unwrap(); // a second call keeps what is there
        ensure_cache(&lib).unwrap();
        assert_eq!(std::fs::read_to_string(&tag).unwrap(), "mine");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn ensure_cache_without_a_home_is_an_error_and_creates_nothing() {
        assert!(ensure_cache(&lib_of(false, &[])).is_err());
    }
}
