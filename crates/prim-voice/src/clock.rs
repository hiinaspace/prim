//! The one local clock domain: CLOCK_MONOTONIC in microseconds (docs/room/VOICE.md,
//! "Clocks"). Deliberately not a per-process `Instant` epoch, so values compare with
//! the daemon's `received_at_mono_us` and a tracker's `source_mono_us`.

pub fn mono_us() -> u64 {
    prim_sys::clock::mono_us()
}

/// Sleep until `target_us` on the mono clock (coarse sleeps, then a short spin-free tail).
pub fn sleep_until(target_us: u64) {
    loop {
        let now = mono_us();
        if now >= target_us {
            return;
        }
        let left = target_us - now;
        std::thread::sleep(std::time::Duration::from_micros(left.min(2_000)));
    }
}
