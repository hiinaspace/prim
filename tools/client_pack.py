"""Export the room client (client/) as a pack-only .pck with the patched engine.

One implementation for two callers: the flake's `content` output (client sources only, so a script
edit rebuilds nothing else) and tools/package-prim.py when it is run by hand on a dev tree.

The pack needs the extensions loadable at export time, so they are staged into a scratch copy of
client/ first (the staged copies are not part of the pack: the export preset excludes bin/linux/*).
"""
import os, shutil, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
# Files the client reads as raw bytes at run time (GLTFDocument.append_from_file) must travel as
# themselves: the editor would import them and a pack carries only the import's product.
RAW_FILES = ["room/greybox.glb"]


def export_pack(*, client: Path, godot: Path, mpv: Path, video_ext: Path, native_so: Path, out_pck: Path,
                sample_avatar: bool = False, scratch: Path | None = None, source_client_out: Path | None = None) -> None:
    """client: the client/ source dir. godot: the patched engine's bin/godot. mpv: the mpv output
    (lib/libmpv.so.2). video_ext: dir holding libmpv_zero.linux.*.so. native_so: libprim_native.so."""
    own = scratch is None
    scratch = scratch or Path(tempfile.mkdtemp(prefix="client-pack-"))
    try:
        stage = scratch / "video-stage"
        subprocess.run([sys.executable, str(HERE / "stage-video.py"), "--mpv", str(mpv), "--ext", str(video_ext), "--dest", str(stage / "bin/linux")],
                       check=True, text=True, stdout=subprocess.DEVNULL)
        src = scratch / "client-src"
        shutil.copytree(client, src, ignore=shutil.ignore_patterns(".godot", "linux", "*.import~"))
        for d in [src, *src.rglob("*")]:
            d.chmod(d.stat().st_mode | 0o200 | (0o100 if d.is_dir() else 0))  # a store source is read-only
        (src / "bin/linux").mkdir(parents=True, exist_ok=True)
        shutil.copy2(stage / "bin/libmpv_zero.gdextension", src / "bin/libmpv_zero.gdextension")
        for f in (stage / "bin/linux").iterdir():
            shutil.copy2(f, src / "bin/linux" / f.name)
        for e in sorted(Path(video_ext).glob("libmpv_zero.linux.*.so")):
            shutil.copy2(e, src / "bin/linux" / e.name)
        shutil.copy2(native_so, src / "bin/linux/libprim_native.so")
        for f in (src / "bin/linux").iterdir():
            f.chmod(0o755)  # store copies are read-only; the editor and the importer write beside them
        if not sample_avatar:
            shutil.rmtree(src / "avatar/models", ignore_errors=True)
        # the try-only branch ships its theater variants as raw files too (client/room/worlds/)
        extra = [str(f.relative_to(src)) for f in sorted((src / "room/worlds").glob("*")) if f.suffix in (".glb", ".json")]
        for raw in RAW_FILES + extra:
            (src / (raw + ".import")).write_text('[remap]\n\nimporter="keep"\n')
        home = scratch / "home"
        home.mkdir(exist_ok=True)
        env = dict(os.environ, HOME=str(home))
        base = [str(godot), "--headless", "--xr-mode", "off", "--path", str(src)]
        subprocess.run(base + ["--import"], env=env, check=True, text=True, stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT)
        out_pck.parent.mkdir(parents=True, exist_ok=True)
        p = subprocess.run(base + ["--export-pack", "Linux", str(out_pck)], env=env, text=True, capture_output=True)
        if p.returncode != 0 or not out_pck.exists():
            sys.exit(f"pack export failed ({p.returncode}):\n{p.stdout[-2000:]}\n{p.stderr[-2000:]}")
        if source_client_out:
            shutil.copytree(src, source_client_out, dirs_exist_ok=True, symlinks=True)
    finally:
        if own:
            shutil.rmtree(scratch, ignore_errors=True)


def main() -> None:
    import argparse
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--client", required=True, type=Path, help="the client/ source directory")
    ap.add_argument("--godot", required=True, type=Path, help="the patched engine's bin/godot")
    ap.add_argument("--mpv", required=True, type=Path, help="mpv output (lib/libmpv.so.2)")
    ap.add_argument("--video-ext", required=True, type=Path, help="directory with libmpv_zero.linux.*.so")
    ap.add_argument("--native-so", required=True, type=Path, help="libprim_native.so")
    ap.add_argument("--out", required=True, type=Path, help="the .pck to write")
    ap.add_argument("--sample-avatar", action="store_true")
    ap.add_argument("--source-client-out", type=Path, help="also leave the imported client source tree here (for tools/test-package.py --src-client)")
    a = ap.parse_args()
    export_pack(client=a.client, godot=a.godot, mpv=a.mpv, video_ext=a.video_ext, native_so=a.native_so, out_pck=a.out,
                sample_avatar=a.sample_avatar, source_client_out=a.source_client_out)
    print(f"wrote {a.out} ({a.out.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
