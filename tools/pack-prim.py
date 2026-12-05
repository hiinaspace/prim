#!/usr/bin/env python3
"""Velopack-pack an installed tree (tools/package-prim.py output) into a local beta feed.

  tools/pack-prim.py --dir dist/prim-linux --version 0.4.0-beta.1 --output .local/beta-feed --key beta-test.pem \
      --notes notes.md [--vpk-dll PATH]

Not the friends feed: packId PrimBeta, channel beta-linux, `prim` as the main exe, no launcher.
Writes the packages, releases.beta-linux.json (Velopack's own feed) and
releases.beta-linux.signed.json (the RSA-PSS envelope the friends feed uses, same format as
pack-launcher.py, so the signed-source code can be ported to `prim` in R2). Output is local;
publication is a separate explicit operation. The key is a path to an existing PEM that never
goes into the package (make a throwaway one with `openssl genrsa -out K.pem 3072`).
Run it where `dotnet` (8+) and squashfs-tools exist (launcher/shell.nix, or nix-shell -p dotnet-sdk_8 squashfsTools).
"""
import argparse, importlib.util, json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VPK_VERSION = "1.2.0"
PACK_ID = "PrimBeta"
CHANNEL = "beta-linux"


def signed_feed_fn():
    spec = importlib.util.spec_from_file_location("pack_launcher", ROOT / "tools/pack-launcher.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m.signed_feed


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("--dir", type=Path, required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--key", type=Path, required=True)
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
    if not (a.dir / "prim").is_file() or not a.key.is_file():
        p.error("--dir must hold the prim main exe and --key must exist")
    for f in a.dir.rglob("*"):
        if f.is_symlink():
            p.error(f"stage regular files, not symlinks: {f}")
    out = a.output.resolve()
    for friends in (".local/launcher-releases", ".local/launcher-tools", "launcher/releases"):
        f = (ROOT / friends).resolve()
        if out == f or f in out.parents or out in f.parents:
            p.error(f"--output {out} is, or holds, the friends feed directory {f}")
    if out.exists():
        ours = lambda n: n.startswith(("PrimBeta-", "releases.beta-linux", "RELEASES-beta-linux", "assets.beta-linux")) or n == "throwaway-public.pem"
        strangers = [x.name for x in out.iterdir() if not ours(x.name)]
        if strangers:
            p.error(f"--output {out} holds files that are not this tool's ({strangers[:3]}); use a directory of its own")
    # The tree must be self-contained and carry no key: the same checker as the packager, not optional.
    chk = subprocess.run([sys.executable, str(ROOT / "tools/check-no-nix.py"), str(a.dir)], text=True, capture_output=True)
    if chk.returncode != 0:
        sys.exit("refusing to pack:\n" + chk.stdout[-1500:])
    out.mkdir(parents=True, exist_ok=True)
    dll = a.vpk_dll or ROOT / f".local/vpk/.store/vpk/{VPK_VERSION}/vpk/{VPK_VERSION}/tools/net8.0/any/vpk.dll"
    if not dll.exists():
        sys.exit(f"vpk {VPK_VERSION} not installed at {dll}: dotnet tool install vpk --version {VPK_VERSION} --tool-path <dir>")
    if list(out.glob(f"{a.pack_id}-{a.version}-*-full.nupkg")):
        p.error("that version already exists in the feed; versions are immutable")
    cmd = ["dotnet", str(dll), "[linux]", "pack", "--packId", a.pack_id, "--packTitle", "prim beta", "--packVersion", a.version,
           "--packDir", str(a.dir), "--mainExe", "prim", "--channel", CHANNEL, "--runtime", "linux-x64",
           "--releaseNotes", str(a.notes.resolve()), "--outputDir", str(out), "--yes"]
    subprocess.run(cmd, check=True)
    feed = json.loads((out / f"releases.{CHANNEL}.json").read_text())
    signed = out / f"releases.{CHANNEL}.signed.json"
    tmp = signed.with_suffix(".tmp")
    tmp.write_text(json.dumps(signed_feed_fn()(feed, CHANNEL, a.key, out)))
    tmp.replace(signed)
    print("local signed feed:", signed)


if __name__ == "__main__":
    main()
