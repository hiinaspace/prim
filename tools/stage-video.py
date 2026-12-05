#!/usr/bin/env python3
"""Stage the libmpv-zero video runtime into the Godot room client (client/bin/linux).

  tools/stage-video.py --mpv MPV_OUT --ext BUILD_DIR/bin [--dest client/bin/linux]

MPV_OUT is the `nix build ./dependencies/godot-libmpv-zero#mpv` output (has lib/libmpv.so.2).
BUILD_DIR/bin holds the cmake-built libmpv_zero.linux.template_*.x86_64.so.

What lands in DEST, flat: the extension, libmpv.so.2, and every shared library libmpv needs
(libplacebo, ffmpeg, libass ...), each with its RUNPATH set to $ORIGIN so the bundle works on
a machine that does not have those Nix store paths. Left out on purpose:
  - the glibc family (the engine's own glibc is loaded already and must stay the only one),
  - libvulkan (the engine loads its loader first; a second copy would split drivers).
The extension finds libmpv.so.2 beside itself (res://bin/linux/libmpv.so.2, its own search
list). client/bin/libmpv_zero.gdextension is written next to the libraries.
Needs patchelf and ldd (the repo's `nix develop` shell has both).
"""
import argparse, json, re, shutil, subprocess, sys
from pathlib import Path

SKIP = re.compile(r"^(ld-linux.*|libc\.so.*|libm\.so.*|libdl\.so.*|libpthread\.so.*|librt\.so.*|"
                  r"libresolv\.so.*|libutil\.so.*|libnsl\.so.*|libanl\.so.*|libvulkan\.so.*|"
                  r"libnss_.*|libcrypt\.so.*|linux-vdso.*)$")

GDEXT = """[configuration]
entry_symbol = "libmpv_zero_library_init"
compatibility_minimum = "4.6"
reloadable = false

[libraries]
linux.x86_64.single.debug = "./linux/libmpv_zero.linux.template_debug.x86_64.so"
linux.x86_64.single.release = "./linux/libmpv_zero.linux.template_release.x86_64.so"
"""


def call(*a):
    return subprocess.check_output(a, text=True).strip()


def deps_of(path: Path) -> list[Path]:
    out = subprocess.run(["ldd", str(path)], text=True, capture_output=True).stdout
    missing = re.findall(r"(\S+) => not found", out)
    missing = [m for m in missing if not SKIP.match(m)]
    if missing:
        raise SystemExit(f"{path.name}: unresolved {missing}\n{out}")
    found = re.findall(r"=>\s+(/\S+)", out) + re.findall(r"^\s*(/\S+)\s+\(0x", out, re.M)  # absolute needs have no "=>"
    return [Path(p) for p in found if Path(p).exists()]


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--mpv", required=True, help="nix output of #mpv (or the libmpv.so.2 itself)")
    ap.add_argument("--ext", required=True, help="dir with libmpv_zero.linux.*.so (cmake build bin/)")
    ap.add_argument("--dest", default=str(Path(__file__).resolve().parents[1] / "client/bin/linux"))
    a = ap.parse_args()
    dest = Path(a.dest)
    dest.mkdir(parents=True, exist_ok=True)
    mpv = Path(a.mpv)
    mpv = (mpv / "lib/libmpv.so.2") if mpv.is_dir() else mpv
    exts = sorted(Path(a.ext).glob("libmpv_zero.linux.*.so"))
    if not mpv.exists() or not exts:
        raise SystemExit(f"need {mpv} and libmpv_zero.linux.*.so in {a.ext}")
    seeds = {mpv.resolve(): "libmpv.so.2"}
    for e in exts:
        seeds[e.resolve()] = e.name
    copies: dict[str, Path] = {}  # file name -> source
    queue = list(seeds)
    seen = set()
    while queue:
        src = queue.pop()
        if src in seen:
            continue
        seen.add(src)
        for d in deps_of(src):
            if SKIP.match(d.name):
                continue
            real = d.resolve()
            # keep the SONAME the dependent asks for (d.name), content from the real file
            if d.name not in copies:
                copies[d.name] = real
                queue.append(real)
    written = []
    for name, src in copies.items():
        shutil.copy2(src, dest / name)
        written.append(name)
    for src, name in seeds.items():
        shutil.copy2(src, dest / name)
        written.append(name)
    for name in written:
        p = dest / name
        p.chmod(0o755)
        subprocess.run(["strip", "--strip-debug", str(p)], capture_output=True)
        # absolute DT_NEEDED entries (mujs does this) cannot be redirected by RUNPATH alone
        for needed in call("patchelf", "--print-needed", str(p)).splitlines():
            if needed.startswith("/"):
                base = Path(needed).name
                if not (dest / base).exists():
                    raise SystemExit(f"{name} needs {needed}, which was not staged")
                subprocess.run(["patchelf", "--replace-needed", needed, base, str(p)], check=True)
            elif needed == "libvulkan.so":
                # ffmpeg asks for the dev symlink name; the loader the engine already holds is libvulkan.so.1
                subprocess.run(["patchelf", "--replace-needed", needed, "libvulkan.so.1", str(p)], check=True)
        subprocess.run(["patchelf", "--set-rpath", "$ORIGIN", str(p)], check=True)
    (dest.parent / "libmpv_zero.gdextension").write_text(GDEXT)
    total = sum((dest / n).stat().st_size for n in written)
    (dest / "stage-video.json").write_text(json.dumps({"files": sorted(written), "bytes": total}, indent=1))
    print(f"staged {len(written)} files, {total / 1e6:.0f} MB, into {dest}")


if __name__ == "__main__":
    main()
