#!/usr/bin/env python3
"""Velopack-pack an installed tree (tools/package-prim.py output) into a local beta feed.

  tools/pack-prim.py --dir dist/prim-linux --version 0.4.0-beta.1 --output .local/beta-feed \
      --notes notes.md [--vpk-dll PATH]

Not the friends feed: packId PrimBeta, channel beta-linux, `prim` as the main exe, no launcher.
Writes the packages and Velopack's own feed files. Signing and the signed feed (tools/sign-feed) are a separate
step (the feed publisher, not this tool): this tool holds no key. Output is local; publication is a
separate explicit operation. The output directory is created by this tool (it carries a marker) or is
new or empty; it is never cleared, and a directory with anything else in it is refused.
Run it where `dotnet` (8+) and squashfs-tools exist (launcher/shell.nix, or nix-shell -p dotnet-sdk_8 squashfsTools).
"""
import argparse, json, os, re, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VPK_VERSION = "1.2.0"
PACK_ID = "PrimBeta"
CHANNEL = "beta-linux"


MARKER = ".pack-prim-feed"
OURS = re.compile(r"^(PrimBeta-[^/]+-(full|delta)\.nupkg|releases\.beta-linux\.json|RELEASES-beta-linux|assets\.beta-linux\.json|PrimBeta-(beta-)?linux\.AppImage|PrimBeta-beta-linux-Portable\.zip|\.pack-prim-feed)$")


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("--dir", type=Path, required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--notes", type=Path, required=True)
    p.add_argument("--vpk-dll", type=Path)
    p.add_argument("--pack-id", default=PACK_ID, help="test-only override (e.g. to make a different pack for a refusal test); never Prim")
    a = p.parse_args()
    if a.pack_id == "Prim" or CHANNEL.startswith("friends-"):
        p.error("pack id Prim and friends-* channels belong to the friends release; this packer does not make them")
    import version_marker
    bad = version_marker.check(a.dir / "prim", a.version)
    if bad:
        p.error(bad)
    if not (a.dir / "prim").is_file():
        p.error("--dir must hold the prim main exe")
    for f in a.dir.rglob("*"):
        if f.is_symlink():
            p.error(f"stage regular files, not symlinks: {f}")
    if a.output.is_symlink():
        p.error(f"--output {a.output} is a symlink")
    out = a.output.resolve()
    for friends in (".local/launcher-releases", ".local/launcher-tools", "launcher/releases"):
        f = (ROOT / friends).resolve()
        if out == f or f in out.parents or out in f.parents:
            p.error(f"--output {out} is, or holds, the friends feed directory {f}")
    if out.is_symlink() or (out.exists() and not out.is_dir()):
        p.error(f"--output {out} is not a plain directory")
    if out.exists():
        entries = list(out.iterdir())
        if entries and not (out / MARKER).is_file():
            p.error(f"--output {out} is not empty and this tool did not make it; use a new or empty directory")
        strangers = [x.name for x in entries if not OURS.match(x.name) or x.is_symlink()]
        if strangers:
            p.error(f"--output {out} holds files that are not this tool's ({strangers[:3]}); use a directory of its own")
    # The tree must be self-contained and carry no key: the same checker as the packager, not optional.
    chk = subprocess.run([sys.executable, str(ROOT / "tools/check-no-nix.py"), str(a.dir)], text=True, capture_output=True)
    if chk.returncode != 0:
        sys.exit("refusing to pack:\n" + chk.stdout[-1500:])
    out.mkdir(parents=True, exist_ok=True)
    (out / MARKER).write_text("made by tools/pack-prim.py; it only adds Velopack output here and never clears it\n")
    dll = a.vpk_dll or ROOT / f".local/vpk/.store/vpk/{VPK_VERSION}/vpk/{VPK_VERSION}/tools/net8.0/any/vpk.dll"
    if not dll.exists():
        sys.exit(f"vpk {VPK_VERSION} not installed at {dll}: dotnet tool install vpk --version {VPK_VERSION} --tool-path <dir>")
    if list(out.glob(f"{a.pack_id}-{a.version}-*-full.nupkg")):
        p.error("that version already exists in the feed; versions are immutable")
    cmd = ["dotnet", str(dll), "[linux]", "pack", "--packId", a.pack_id, "--packTitle", "prim beta", "--packVersion", a.version,
           "--packDir", str(a.dir), "--mainExe", "prim", "--channel", CHANNEL, "--runtime", "linux-x64",
           "--releaseNotes", str(a.notes.resolve()), "--outputDir", str(out), "--yes"]
    subprocess.run(cmd, check=True)
    print("local feed:", out / f"releases.{CHANNEL}.json")


if __name__ == "__main__":
    main()
