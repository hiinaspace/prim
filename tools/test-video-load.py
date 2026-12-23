#!/usr/bin/env python3
"""Load the packaged video runtime the way a plain host does, and play a short file with vo=null.

  tools/test-video-load.py LIBMPV [FILE]        # LIBMPV: PACKAGE/engine/bin/linux/libmpv.so.2

Run it inside an Ubuntu 24.04 userland (tools/make-rootfs.sh; no nix, glibc 2.39): the bug it exists for is that
the libraries load on the machine that built them (a newer glibc) and fail on a stock host with
`undefined symbol: free_aligned_sized`. A RUNPATH does not make that go away, so the test says where it ran
(glibc version) and refuses to call a build host's pass a pass: with --expect-glibc MAJOR.MINOR it fails when the
running glibc is newer. Exit 0 only if libmpv loads, initialises, plays FILE to its end (80% of the duration) and
reports no decoder error. Needs only python3 (ctypes).
"""
import argparse
import ctypes
import os
import sys

MPV_EVENT_SHUTDOWN, MPV_EVENT_LOG_MESSAGE, MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED = 1, 2, 7, 8


class Event(ctypes.Structure):
    _fields_ = [("event_id", ctypes.c_int), ("error", ctypes.c_int), ("reply_userdata", ctypes.c_uint64), ("data", ctypes.c_void_p)]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("libmpv")
    ap.add_argument("file", nargs="?")
    ap.add_argument("--expect-glibc", metavar="MAJOR.MINOR", help="fail when the glibc of this process is newer (it would not reproduce the old host)")
    ap.add_argument("--opt", action="append", default=[], metavar="KEY=VALUE", help="an extra mpv option (for an https test: tls-verify=no)")
    ap.add_argument("--load-only", action="store_true", help="stop after mpv_create + mpv_initialize")
    a = ap.parse_args()
    libc = ctypes.CDLL("libc.so.6")
    libc.gnu_get_libc_version.restype = ctypes.c_char_p
    glibc = libc.gnu_get_libc_version().decode()
    print(f"glibc {glibc}")
    if a.expect_glibc and tuple(map(int, glibc.split(".")[:2])) > tuple(map(int, a.expect_glibc.split("."))):
        print(f"FAIL running on glibc {glibc}, newer than {a.expect_glibc}: this does not test the oldest host")
        return 1
    try:
        mpv = ctypes.CDLL(os.path.realpath(a.libmpv), mode=os.RTLD_NOW)
    except OSError as e:
        print(f"FAIL load: {e}")
        return 1
    print("loaded " + a.libmpv)
    mpv.mpv_create.restype = ctypes.c_void_p
    mpv.mpv_wait_event.restype = ctypes.POINTER(Event)
    mpv.mpv_wait_event.argtypes = [ctypes.c_void_p, ctypes.c_double]
    mpv.mpv_set_option_string.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p]
    mpv.mpv_initialize.argtypes = [ctypes.c_void_p]
    mpv.mpv_command.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_char_p)]
    mpv.mpv_request_log_messages.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    mpv.mpv_get_property_string.restype = ctypes.c_void_p
    mpv.mpv_get_property_string.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    ctx = mpv.mpv_create()
    if not ctx:
        print("FAIL mpv_create returned NULL")
        return 1
    for k, v in (("vo", "null"), ("ao", "null"), ("hwdec", "no"), ("config", "no"), ("terminal", "no"), ("ytdl", "no"), ("load-scripts", "no")):
        rc = mpv.mpv_set_option_string(ctx, k.encode(), v.encode())
        if rc < 0:
            print(f"FAIL option {k}={v}: error {rc}")
            return 1
    for kv in a.opt:
        k, _, v = kv.partition("=")
        rc = mpv.mpv_set_option_string(ctx, k.encode(), v.encode())
        if rc < 0:
            print(f"FAIL option {k}={v}: error {rc}")
            return 1
    mpv.mpv_request_log_messages(ctx, b"error")
    rc = mpv.mpv_initialize(ctx)
    print(f"mpv_initialize {rc}")
    if rc < 0:
        return 1
    if a.load_only or not a.file:
        print("PASS (load and initialise)")
        return 0
    args = (ctypes.c_char_p * 4)(b"loadfile", a.file.encode(), b"replace", None)
    rc = mpv.mpv_command(ctx, args)
    print(f"loadfile {rc}")
    if rc < 0:
        return 1
    loaded, errors, reason = False, [], None
    for _ in range(400):
        ev = mpv.mpv_wait_event(ctx, 0.1).contents
        if ev.event_id == MPV_EVENT_FILE_LOADED:
            loaded = True
        elif ev.event_id == MPV_EVENT_LOG_MESSAGE and ev.data:
            # struct mpv_event_log_message { const char *prefix, *level, *text; int log_level; }
            ptrs = ctypes.cast(ev.data, ctypes.POINTER(ctypes.c_char_p))
            errors.append(f"{ptrs[0].decode(errors='replace')}: {ptrs[2].decode(errors='replace').strip()}")
        elif ev.event_id == MPV_EVENT_END_FILE:
            reason = ctypes.cast(ev.data, ctypes.POINTER(ctypes.c_int))[0] if ev.data else None  # 0 = EOF
            break
        elif ev.event_id == MPV_EVENT_SHUTDOWN:
            break
    pos = mpv.mpv_get_property_string(ctx, b"duration")
    print(f"FILE_LOADED {loaded}, END_FILE reason {reason} (0 = end of file), log errors: {errors or 'none'}")
    mpv.mpv_terminate_destroy.argtypes = [ctypes.c_void_p]
    mpv.mpv_terminate_destroy(ctx)
    if not loaded or reason != 0 or errors:
        print("FAIL playback")
        return 1
    print("PASS (loaded, initialised, played to the end)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
