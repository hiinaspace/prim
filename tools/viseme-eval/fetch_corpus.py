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
