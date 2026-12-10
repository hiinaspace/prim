"""Shared helpers for the Fit test runners (test-fit.py, test-fit-shots.py). Not a command."""
import ctypes, os, shutil, signal, sys, tempfile
from pathlib import Path


def fresh_out(arg, prefix):
    """The directory a runner writes in: always a fresh mkdtemp (mode 0700, created exclusively) that nothing else could have
    pre-placed files or symlinks in. No --out: under the temp dir. With --out: inside it, which must not exist yet or be an
    empty directory of this user (not a symlink); the work then goes in a new subdirectory the runner creates there, so no
    later write follows a link someone planted between the check and the writes. Nothing here removes a directory it did not
    create."""
    if not arg:
        out = Path(tempfile.mkdtemp(prefix=prefix))
    else:
        base = Path(arg).absolute()
        if base.is_symlink():
            sys.exit(f"refusing --out {base}: it is a symlink")
        if base.exists():
            if not base.is_dir() or os.stat(base).st_uid != os.getuid() or any(base.iterdir()):
                sys.exit(f"refusing --out {base}: it exists and is not an empty directory of yours")
        else:
            base.mkdir(parents=True)
        out = Path(tempfile.mkdtemp(prefix="run-", dir=base))
    fd = os.open(out / "CACHEDIR.TAG", os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write("Signature: 8a477f597d28d172789f06886806bc55\n")
    print(f"output directory: {out}")
    return out


def die_with(parent_pid):
    """A preexec_fn: the kernel kills the child when the runner dies (PR_SET_PDEATHSIG), also if it died already."""
    def f():
        ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)
        if os.getppid() != parent_pid:
            os._exit(1)
    return f


def scratch_env(base, d):
    """The environment for a child: HOME and every XDG directory inside `d`, no desktop, bus or sound endpoints."""
    drop = ("WAYLAND_DISPLAY", "DISPLAY", "XDG_SESSION_ID")
    # whole families by prefix: the session bus, sound servers and ALSA configuration all name the real profile or session
    env = {k: v for k, v in base.items() if k not in drop and not k.startswith(("PRIM_", "PULSE_", "PIPEWIRE_", "ALSA_", "DBUS_"))}  # every PRIM_* too: PRIM_AUDIO_SETTINGS would name a real profile
    for sub in ("home", "data", "config", "cache", "state", "run"):
        (d / sub).mkdir(parents=True, exist_ok=True)
    (d / "run").chmod(0o700)
    env.update(HOME=str(d / "home"), XDG_DATA_HOME=str(d / "data"), XDG_CONFIG_HOME=str(d / "config"),
               XDG_CACHE_HOME=str(d / "cache"), XDG_STATE_HOME=str(d / "state"), XDG_RUNTIME_DIR=str(d / "run"),
               XDG_CONFIG_DIRS=str(d / "config"), XDG_DATA_DIRS=str(d / "data"))
    return env
