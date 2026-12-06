//! Clocks. [`mono_us`] is one clock domain shared by every Prim process on the machine
//! (`CLOCK_MONOTONIC` / `QueryPerformanceCounter`, both system-wide since boot).

/// Monotonic microseconds, comparable across processes on this machine.
pub fn mono_us() -> u64 {
    imp::mono_us()
}

/// Local wall-clock `(hour, minute, second)` of `t`.
pub fn local_hms(t: std::time::SystemTime) -> (u32, u32, u32) {
    imp::local_hms(t)
}

#[cfg(unix)]
mod imp {
    pub fn mono_us() -> u64 {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: plain syscall writing to a valid timespec.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000
    }

    pub fn local_hms(t: std::time::SystemTime) -> (u32, u32, u32) {
        let s = t
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs() as libc::time_t)
            .unwrap_or(0);
        // SAFETY: localtime_r writes into our zeroed tm.
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&s, &mut tm);
            tm
        };
        (tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32)
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    pub fn mono_us() -> u64 {
        let (mut f, mut c) = (0i64, 0i64);
        // SAFETY: valid out pointers; these calls cannot fail on Windows XP and later.
        unsafe {
            QueryPerformanceFrequency(&mut f);
            QueryPerformanceCounter(&mut c);
        }
        if f <= 0 {
            return 0;
        }
        (c as u128 * 1_000_000 / f as u128) as u64
    }

    pub fn local_hms(t: std::time::SystemTime) -> (u32, u32, u32) {
        // FILETIME counts 100 ns ticks since 1601-01-01; the Unix epoch is 11_644_473_600 s later.
        let secs = t.duration_since(std::time::SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let ticks = (secs + 11_644_473_600) * 10_000_000;
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        // SAFETY: zeroed SYSTEMTIMEs are valid out values; a null zone means the current one.
        unsafe {
            let mut utc: SYSTEMTIME = std::mem::zeroed();
            let mut local: SYSTEMTIME = std::mem::zeroed();
            if FileTimeToSystemTime(&ft, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            {
                return ((secs / 3600 % 24) as u32, (secs / 60 % 60) as u32, (secs % 60) as u32);
            }
            (local.wHour as u32, local.wMinute as u32, local.wSecond as u32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_is_monotonic_and_advances() {
        let a = mono_us();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = mono_us();
        assert!(b >= a + 15_000, "{a} -> {b}");
    }

    #[test]
    fn local_hms_is_a_clock_face() {
        let (h, m, s) = local_hms(std::time::SystemTime::now());
        assert!(h < 24 && m < 60 && s < 61);
        // The epoch itself is a valid time on every zone.
        let _ = local_hms(std::time::SystemTime::UNIX_EPOCH);
    }
}
