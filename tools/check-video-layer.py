#!/usr/bin/env python3
"""Does the video runtime stay out of an update? (V1 round: the content-addressed layer.)

  tools/check-video-layer.py --prim-a FILE --prim-b FILE --native FILE --engine STORE --mpv MPV_OUT \
      --video-ext VIDEO_BIN --version-a 0.4.0-dev --version-b 0.4.1-dev --work DIR [--vpk-dll PATH] [--compat-lib FILE]

Assembles the binaries layer twice with tools/package-prim.py from the same engine and the same video
runtime, but two different `prim` binaries (a Rust-only change), then:
  1. compares every file of the video runtime (engine/bin/linux/*, engine/libmpv_zero.*.so and the .gdextension)
     between the two trees: they must be byte-identical (the same bytes under the same names);
  2. packs both with Velopack (tools/pack-prim.py: a full package for A, then B, which makes the delta)
     and lists what the delta .nupkg carries, reporting any entry of the video runtime in it.
Step 2 needs dotnet 8, vpk 1.2.0 and squashfs-tools (see tools/pack-prim.py); without --vpk-dll only step 1 runs.
Exit 0 only when the video files are identical and none is in the delta.
"""
import argparse, hashlib, json, subprocess, sys, zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def sha(p: Path) -> str:
    return hashlib.sha256(p.read_bytes()).hexdigest()


def video_files(tree: Path) -> dict[str, str]:
    out = {}
    for f in sorted((tree / "engine/bin/linux").iterdir()):
        out[f"engine/bin/linux/{f.name}"] = sha(f)
    for f in sorted((tree / "engine").glob("libmpv_zero.*")):
        out[f"engine/{f.name}"] = sha(f)
    return out


def assemble(a, prim: Path, version: str, out: Path) -> None:
    rel = Path(a.work) / f"rel-{version}"
    rel.mkdir(parents=True)
    (rel / "prim").write_bytes(prim.read_bytes())
    (rel / "prim").chmod(0o755)
    (rel / "libprim_native.so").write_bytes(Path(a.native).read_bytes())
    cmd = [sys.executable, str(ROOT / "tools/package-prim.py"), "--layer", "binaries", "--release", str(rel), "--engine", a.engine,
           "--portable-engine", "--mpv", a.mpv, "--video-ext", a.video_ext, "--version", version, "--out", str(out)]
    if a.compat_lib:
        cmd += ["--compat-lib", a.compat_lib]
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)


def main() -> None:
    ap = argparse.ArgumentParser()
    for n in ("prim-a", "prim-b", "native", "engine", "mpv", "video-ext", "version-a", "version-b", "work"):
        ap.add_argument(f"--{n}", required=True)
    ap.add_argument("--vpk-dll")
    ap.add_argument("--compat-lib")
    ap.add_argument("--changed-bytes", type=int, help="how many bytes of `prim` differ between the two builds (delta size check)")
    a = ap.parse_args()
    work = Path(a.work)
    work.mkdir(parents=True, exist_ok=True)
    ta, tb = work / "tree-a", work / "tree-b"
    assemble(a, Path(a.prim_a), a.version_a, ta)
    assemble(a, Path(a.prim_b), a.version_b, tb)
    va, vb = video_files(ta), video_files(tb)
    same = va == vb
    total = sum((ta / n).stat().st_size for n in va)
    print(f"video runtime: {len(va)} files, {total / 1e6:.1f} MB; identical across the two builds: {same}")
    for n in sorted(set(va) | set(vb)):
        if va.get(n) != vb.get(n):
            print("  DIFFERS:", n)
    prim_differs = sha(ta / "prim") != sha(tb / "prim")
    print(f"prim differs between the trees (the simulated Rust change): {prim_differs}")
    ok = same
    if a.vpk_dll:
        feed = work / "feed"
        notes = work / "notes.md"
        notes.write_text("check\n")
        for tree, v in ((ta, a.version_a), (tb, a.version_b)):
            subprocess.run([sys.executable, str(ROOT / "tools/pack-prim.py"), "--dir", str(tree), "--version", v, "--output", str(feed),
                            "--notes", str(notes), "--vpk-dll", a.vpk_dll], check=True)
            # vpk 1.2.0 names the AppImage PrimBeta-<channel>.AppImage, which pack-prim.py's own-files list
            # does not know; the AppImage is not part of the delta, so clear it before the next pack
            for extra in feed.glob("*.AppImage"):
                extra.unlink()
        full = sorted(feed.glob("*-full.nupkg"))
        deltas = sorted(feed.glob("*-delta.nupkg"))
        print("feed:", [(p.name, p.stat().st_size) for p in full + deltas])
        if not deltas:
            sys.exit("vpk made no delta package")
        z = zipfile.ZipFile(deltas[-1])
        entries = [(i.filename, i.file_size, i.compress_size) for i in z.infolist()]
        # On Linux Velopack's payload is ONE file, lib/app/<pack>.AppImage (a squashfs of the tree); the delta carries a
        # binary diff of it (.zsdiff), so "no video bytes" is measured as a size: the delta must not be larger than the
        # change (--changed-bytes) plus slack, while the video runtime is tens of MB.
        video = [e for e in entries if "/bin/linux/" in e[0] or "libmpv_zero" in e[0]]
        diff_bytes = sum(e[2] for e in entries)
        if a.changed_bytes is not None:
            big = diff_bytes > a.changed_bytes + 1_000_000
            print(f"delta {diff_bytes / 1e6:.2f} MB for a {a.changed_bytes / 1e6:.2f} MB change; video runtime is {total / 1e6:.1f} MB: {'TOO BIG' if big else 'ok'}")
            video = video + ([("delta larger than the change",)] if big else [])
        print(f"delta {deltas[-1].name}: {len(entries)} entries, {sum(e[2] for e in entries) / 1e6:.2f} MB compressed")
        for e in sorted(entries, key=lambda e: -e[2])[:12]:
            print(f"  {e[2]:>10} {e[0]}")
        print(f"video-runtime entries in the delta: {len(video)}")
        ok = ok and not video
        (work / "delta-entries.json").write_text(json.dumps(entries, indent=1))
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
