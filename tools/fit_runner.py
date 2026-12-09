"""Shared helpers for the Fit test runners (test-fit.py, test-fit-shots.py). Not a command."""
import ctypes, os, shutil, signal, sys, tempfile
from pathlib import Path


def fresh_out(arg, prefix):
    """The directory a runner works in. Never a path that exists with anything in it, and never one a caller could
    point this at to have it deleted: no --out gives a fresh private mkdtemp; --out must not exist yet, or be an empty
    directory owned by this user. Nothing here ever removes a directory it did not create."""
    if not arg:
        out = Path(tempfile.mkdtemp(prefix=prefix))
    else:
        out = Path(arg).absolute()
        if out.is_symlink():
            sys.exit(f"refusing --out {out}: it is a symlink")
        if out.exists():
            if not out.is_dir() or os.stat(out).st_uid != os.getuid() or any(out.iterdir()):
                sys.exit(f"refusing --out {out}: it exists and is not an empty directory of yours")
        else:
            out.mkdir(parents=True)
    out.chmod(0o700)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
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
    drop = ("PRIM_AVATAR", "PRIM_AVATAR_REMOTE", "DBUS_SESSION_BUS_ADDRESS", "PULSE_SERVER", "PIPEWIRE_REMOTE", "WAYLAND_DISPLAY", "DISPLAY", "XDG_SESSION_ID")
    env = {k: v for k, v in base.items() if k not in drop}
    for sub in ("home", "data", "config", "cache", "state", "run"):
        (d / sub).mkdir(parents=True, exist_ok=True)
    (d / "run").chmod(0o700)
    env.update(HOME=str(d / "home"), XDG_DATA_HOME=str(d / "data"), XDG_CONFIG_HOME=str(d / "config"),
               XDG_CACHE_HOME=str(d / "cache"), XDG_STATE_HOME=str(d / "state"), XDG_RUNTIME_DIR=str(d / "run"))
    return env
