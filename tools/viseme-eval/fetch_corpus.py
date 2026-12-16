#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "soundfile"]
# ///
"""Fetch the viseme evaluation corpus (short clips of openly licensed speech) into an ignored cache.

Nothing is stored in the repository: `corpus.json` lists, per clip, the dataset rows to read from the
Hugging Face datasets-server and the SHA-256 of the clip's native-rate s16 PCM. A clip whose hash
differs (the dataset changed) is an error. Each clip is the listed rows of one speaker joined in
order and cut at `max_seconds`; it is stored as mono s16 WAV at 48 kHz, the format a headset
microphone reaches `prim voice` in.

    tools/viseme-eval/fetch_corpus.py [--out DIR] [--pin]     # --pin writes missing hashes into corpus.json

Default out: .local/viseme-eval/corpus (ignored). Licenses and attributions: CORPUS.md, corpus.json.
"""
import argparse, hashlib, io, json, sys, time, urllib.error, urllib.parse, urllib.request
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy.signal import resample_poly

HERE = Path(__file__).resolve().parent
API = "https://datasets-server.huggingface.co/rows?"
TARGET = 48000


def get(url, binary=False):
    for k in range(10):
        try:
            with urllib.request.urlopen(url, timeout=90) as r:
                data = r.read()
            return data if binary else json.loads(data)
        except urllib.error.HTTPError as e:
            if e.code != 429 and e.code < 500:
                raise
            time.sleep(4 * (k + 1))
    raise RuntimeError(f"giving up on {url}")


def fetch_rows(clip):
    rows = clip["rows"]
    lo, hi = min(rows), max(rows)
    got = {}
    spans = [(lo, hi - lo + 1)] if hi - lo < 100 else [(r, 1) for r in rows]
    for off, n in spans:
        q = urllib.parse.urlencode(dict(dataset=clip["dataset"], config=clip["config"], split=clip["split"], offset=off, length=n))
        for r in get(API + q)["rows"]:
            got[r["row_idx"]] = r["row"]
    return [got[i] for i in rows]


def build(clip, max_seconds):
    parts, rate = [], None
    for row in fetch_rows(clip):
        spk = str(row.get("speaker_id", row.get("speaker", clip["speaker"])))
        if clip["source"] in ("vctk", "speechocean762", "librispeech") and spk != clip["speaker"]:
            raise RuntimeError(f"{clip['id']}: row belongs to speaker {spk}, expected {clip['speaker']}")
        audio = row["audio"]
        src = audio[0]["src"] if isinstance(audio, list) else audio
        x, file_rate = sf.read(io.BytesIO(get(src, binary=True)), dtype="float32", always_2d=True)
        x = x.mean(axis=1)
        if rate is not None and file_rate != rate:
            raise RuntimeError(f"{clip['id']}: mixed sample rates")
        rate = file_rate
        parts.append(x)
    x = np.concatenate(parts)[: int(max_seconds * rate)]
    pcm = np.round(np.clip(x, -1, 1) * 32767).astype("<i2")
    return pcm, rate


def to_48k(pcm, rate):
    if rate == TARGET:
        return pcm
    y = resample_poly(pcm.astype(np.float64), TARGET // np.gcd(TARGET, rate), rate // np.gcd(TARGET, rate))
    return np.round(np.clip(y, -32768, 32767)).astype("<i2")


class HttpFile(io.RawIOBase):
    """Seekable read-only view of a URL (HTTP Range), so one member of a big zip is read on its own."""

    def __init__(self, url):
        self.url, self.pos = url, 0
        req = urllib.request.Request(url, headers={"Range": "bytes=0-0"})
        for k in range(8):
            try:
                with urllib.request.urlopen(req, timeout=90) as r:
                    self.size = int(r.headers["Content-Range"].split("/")[1])
                break
            except urllib.error.HTTPError as e:
                if e.code < 500:
                    raise
                time.sleep(4 * (k + 1))
        else:
            raise RuntimeError(f"giving up on {url}")

    def seekable(self):
        return True

    def readable(self):
        return True

    def tell(self):
        return self.pos

    def seek(self, off, whence=0):
        self.pos = off if whence == 0 else self.pos + off if whence == 1 else self.size + off
        return self.pos

    def readinto(self, b):
        data = self.read(len(b))
        b[: len(data)] = data
        return len(data)

    def read(self, n=-1):
        n = self.size - self.pos if n < 0 else min(n, self.size - self.pos)
        if n <= 0:
            return b""
        for k in range(8):
            try:
                req = urllib.request.Request(self.url, headers={"Range": f"bytes={self.pos}-{self.pos + n - 1}"})
                with urllib.request.urlopen(req, timeout=120) as r:
                    data = r.read()
                break
            except urllib.error.HTTPError as e:
                if e.code < 500:
                    raise
                time.sleep(4 * (k + 1))
        else:
            raise RuntimeError("range read failed")
        self.pos += len(data)
        return data


def fetch_noise(spec, out, pin):
    """Noise beds: the first `seconds` of one channel of a DEMAND recording, as mono s16 WAV at 48 kHz."""
    import zipfile
    changed = False
    for n in spec.get("noise", []):
        dest = out / f"{n['id']}.wav"
        if dest.exists():
            continue
        with zipfile.ZipFile(io.BufferedReader(HttpFile(n["zip"]), 1 << 20)) as z:
            data = z.read(n["member"])
        x, rate = sf.read(io.BytesIO(data), dtype="float32", always_2d=True)
        pcm = np.round(np.clip(x[: int(n["seconds"] * rate), 0], -1, 1) * 32767).astype("<i2")
        digest = hashlib.sha256(pcm.tobytes()).hexdigest()
        if n.get("sha256") and n["sha256"] != digest:
            print(f"HASH MISMATCH noise {n['id']}: {digest}", file=sys.stderr)
            sys.exit(1)
        if not n.get("sha256") and pin:
            n["sha256"] = digest
            changed = True
        sf.write(dest, to_48k(pcm, rate), TARGET, subtype="PCM_16")
        print(f"noise {n['id']}  {len(pcm) / rate:.0f}s @ {rate} Hz  {digest[:12]}")
    return changed


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(HERE.parents[1] / ".local/viseme-eval/corpus"))
    ap.add_argument("--pin", action="store_true", help="write hashes for clips that have none")
    ap.add_argument("--only", help="substring filter on clip ids")
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n# regenerable corpus cache\n")
    spec = json.loads((HERE / "corpus.json").read_text())
    bad, changed = 0, False
    if not a.only:
        changed = fetch_noise(spec, out, a.pin)
    for clip in spec["clips"]:
        if a.only and a.only not in clip["id"]:
            continue
        dest = out / f"{clip['id']}.wav"
        meta = out / f"{clip['id']}.native.json"
        if dest.exists() and meta.exists():
            have = json.loads(meta.read_text())["sha256"]
            if clip.get("sha256", have) == have:
                continue
        pcm, rate = build(clip, spec["max_seconds"])
        digest = hashlib.sha256(pcm.tobytes()).hexdigest()
        if clip.get("sha256") and clip["sha256"] != digest:
            print(f"HASH MISMATCH {clip['id']}: {digest} != {clip['sha256']}", file=sys.stderr)
            bad += 1
            continue
        if not clip.get("sha256") and a.pin:
            clip["sha256"] = digest
            changed = True
        elif not clip.get("sha256"):
            print(f"unpinned {clip['id']} {digest}", file=sys.stderr)
        sf.write(dest, to_48k(pcm, rate), TARGET, subtype="PCM_16")
        meta.write_text(json.dumps(dict(sha256=digest, native_rate=int(rate), seconds=len(pcm) / rate)))
        print(f"{clip['id']}  {len(pcm) / rate:5.1f}s @ {rate} Hz  {digest[:12]}")
    if changed:
        (HERE / "corpus.json").write_text(json.dumps(spec, indent=1) + "\n")
    sys.exit(1 if bad else 0)


main()
