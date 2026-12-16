"""The conditions matrix: each condition turns a clean 48 kHz mono clip into what the voice chain could be fed.

Every condition ends in s16 quantisation (the microphone's format) and returns (float32 samples, rate).
Speech level is the RMS over the clip's speech hops (common.speech_mask), in dBFS.
"""
import hashlib
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy.signal import butter, fftconvolve, resample_poly, sosfiltfilt

from common import frame_db, speech_mask

BASE_LEVEL = -25.0  # dBFS speech RMS for conditions that are not about level
NOISE_LEVEL = -30.0  # speech level in the noise cells (a quiet-ish talker)
FFMPEG = os.environ.get("FFMPEG", "ffmpeg")


def q16(x):
    return (np.round(np.clip(x, -1.0, 1.0 - 1 / 32768) * 32768) / 32768).astype(np.float32)


def speech_rms_db(x, mask):
    hop = 480
    n = min(len(mask), len(x) // hop)
    seg = np.concatenate([x[h * hop : (h + 1) * hop] for h in range(n) if mask[h]]) if mask[:n].any() else x
    return 10 * np.log10(max(float(np.mean(seg.astype(np.float64) ** 2)), 1e-12))


def at_level(x, mask, db):
    return (x * 10 ** ((db - speech_rms_db(x, mask)) / 20)).astype(np.float32)


def seeded(clip_id, tag):
    return np.random.default_rng(int(hashlib.sha256(f"{clip_id}/{tag}".encode()).hexdigest()[:8], 16))


def mix_noise(x, mask, bed, snr_db, rng):
    """Add a stretch of `bed` (48 kHz) so the speech-hop RMS over the noise RMS is snr_db."""
    start = int(rng.integers(0, max(1, len(bed) - len(x))))
    seg = bed[start : start + len(x)]
    if len(seg) < len(x):
        seg = np.resize(seg, len(x))
    seg = seg - seg.mean()
    speech_db = speech_rms_db(x, mask)
    noise_db = 10 * np.log10(max(float(np.mean(seg.astype(np.float64) ** 2)), 1e-12))
    return (x + seg * 10 ** ((speech_db - snr_db - noise_db) / 20)).astype(np.float32)


def lowpass(x, hz, rate=48000):
    sos = butter(8, hz / (rate / 2), btype="low", output="sos")
    return sosfiltfilt(sos, x).astype(np.float32)


def reverb(x, rt60, rng, drr_db=6.0, rate=48000):
    """Synthetic room: exponentially decaying noise tail from 5 ms on; direct sound drr_db over the tail energy."""
    n = int(rt60 * rate)
    t = np.arange(n) / rate
    tail = rng.standard_normal(n) * 10 ** (-3 * t / rt60)  # -60 dB at rt60
    tail[: int(0.005 * rate)] = 0
    tail *= 10 ** (-drr_db / 20) / np.sqrt(np.sum(tail ** 2))
    h = tail.copy()
    h[0] += 1.0
    y = fftconvolve(x.astype(np.float64), h)[: len(x)]
    return (y * (np.sqrt(np.mean(x.astype(np.float64) ** 2) / max(np.mean(y ** 2), 1e-20)))).astype(np.float32)


def opus(x, kbps, dtx=False, application="voip", rate=48000):
    """Round trip through libopus (ffmpeg), mono, 20 ms frames. Returns the decoded 48 kHz samples."""
    with tempfile.TemporaryDirectory() as d:
        src, enc, dec = Path(d, "in.wav"), Path(d, "x.opus"), Path(d, "out.wav")
        sf.write(src, q16(x), rate, subtype="PCM_16")
        cmd = [FFMPEG, "-nostdin", "-v", "error", "-y", "-i", str(src), "-c:a", "libopus", "-b:a", f"{kbps}k",
               "-application", application, "-ac", "1", "-ar", "48000"]
        if dtx:
            cmd += ["-dtx", "1"]
        subprocess.run(cmd + [str(enc)], check=True)
        subprocess.run([FFMPEG, "-nostdin", "-v", "error", "-y", "-i", str(enc), "-ac", "1", "-ar", "48000", str(dec)], check=True)
        y, _ = sf.read(dec, dtype="float32")
    y = y[: len(x)]
    return np.pad(y, (0, len(x) - len(y)))


def resample(x, to_rate, rate=48000):
    g = np.gcd(rate, to_rate)
    return resample_poly(x.astype(np.float64), to_rate // g, rate // g).astype(np.float32)


def build(clip_id, x, noise):
    """All cells for one clip: name -> (float32 samples, rate). `noise` maps bed id -> float32 48 kHz."""
    mask = speech_mask(x)
    cells = {}
    base = at_level(x, mask, BASE_LEVEL)

    def put(name, y, rate=48000):
        cells[name] = (q16(y), rate)

    for lv in (-60, -55, -50, -45, -40, -35, -30, -25, -20, -12, -6):
        put(f"level{lv:+d}", at_level(x, mask, lv))
    spk = at_level(x, mask, NOISE_LEVEL)
    for bed in noise:
        for snr in (20, 10, 5, 0):
            put(f"noise-{bed.split('-', 1)[1]}-snr{snr}", mix_noise(spk, mask, noise[bed], snr, seeded(clip_id, bed + str(snr))))
    for hz in (3400, 4000, 8000, 16000):
        put(f"lowpass{hz}", lowpass(base, hz))
    if shutil.which(FFMPEG):  # the Opus cells need ffmpeg with libopus; without it they are left out
        for kbps in (16, 24, 32):
            put(f"opus{kbps}", opus(base, kbps))
        put("opus24-dtx", opus(base, 24, dtx=True))
        if "demand-living" in noise:
            nz = mix_noise(spk, mask, noise["demand-living"], 10, seeded(clip_id, "opusnoise"))
            put("opus24-noise10", opus(nz, 24))
            put("opus24-dtx-noise10", opus(nz, 24, dtx=True))
    cells["rate44100"] = (q16(resample(base, 44100)), 44100)
    cells["rate16000"] = (q16(resample(base, 16000)), 16000)
    for rt in (0.3, 0.6):
        put(f"reverb-rt{rt}", reverb(base, rt, seeded(clip_id, f"rev{rt}")))
    for dc in (0.02, 0.05):
        put(f"dc{dc}", base + dc)
    for g in (12, 20):
        put(f"clip+{g}dB", np.clip(base * 10 ** (g / 20), -1, 1))
    if "demand-living" in noise:
        y = lowpass(at_level(x, mask, -35), 8000)
        put("headset-like", mix_noise(y, mask, noise["demand-living"], 15, seeded(clip_id, "hl")))
    cells["_mask"] = (mask, 0)
    return cells
