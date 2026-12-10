"""Output directories that a tool may clear again, and only the files it made itself.

The older guard was "a marker file beside the directory says a previous run made it". A directory that
had been marked could later gain unrelated files (somebody copied something in, or the path was reused)
and the next run would delete all of it. This helper records the exact set of paths a run produced
(`seal`), and a later `claim` removes exactly those paths and refuses, naming what it found, if
anything else is in the directory. It never follows symlinks and never deletes outside the directory.

    out = owned_dir.claim(Path(args.out), keep_away=[...])   # a fresh, empty directory that is ours
    ... fill it, calling owned_dir.record(out) after each output that was created ...
    owned_dir.record(out)                                     # (also `seal`, its older name) in a `finally:`

The record lives inside the claimed directory (`.owned.json`), never beside it: a sibling file with the
same stem as the directory (`out.owned.json`) belongs to somebody else and is never read or written.
A run killed before its first `record` leaves a directory that was never recorded; the next run refuses to
clear it (it cannot know what is in there) and says to remove it by hand. Files created after the last
`record` make the next run refuse too, naming them; nothing is deleted on a refusal.
"""
import json
import os
import stat
from pathlib import Path

MANIFEST = ".owned.json"
VERSION = 3


class Refuse(Exception):
    """The directory is not one this tool may clear."""


def manifest_of(d: Path) -> Path:
    return Path(d) / MANIFEST  # inside the directory it describes, so it can never collide with a sibling


def _walk(d: Path):
    """Every path under d as {relative posix path: identity}, never following symlinks. The identity of
    a file is (kind, inode, size, mtime); of a directory or link, (kind, inode). A name that now holds
    a different file is a different identity, so it is not ours."""
    out = {}
    stack = [d]
    while stack:
        cur = stack.pop()
        with os.scandir(cur) as it:
            for e in it:
                rel = Path(e.path).relative_to(d).as_posix()
                if rel == MANIFEST:
                    continue  # the record itself is not one of the recorded files
                st = e.stat(follow_symlinks=False)
                mode = st.st_mode
                if stat.S_ISDIR(mode):
                    out[rel] = ["d", st.st_ino, st.st_uid]
                    stack.append(Path(e.path))
                elif stat.S_ISLNK(mode):
                    out[rel] = ["l", st.st_ino, st.st_uid]
                else:
                    out[rel] = ["f", st.st_ino, st.st_uid, st.st_size, st.st_mtime_ns]
    return out


def _write_record(m: Path, rec: dict) -> None:
    """Write the record without following anything at its name: a new file made exclusively, then
    renamed over whatever is there (a symlink at the name is replaced, not written through)."""
    tmp = m.with_name(f"{m.name}.{os.getpid()}.{os.urandom(6).hex()}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    try:
        with os.fdopen(fd, "w") as f:
            f.write(json.dumps(rec))
        os.replace(tmp, m)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def _identity(d: Path):
    st = d.lstat()
    return [st.st_dev, st.st_ino]


def _check_place(d: Path, keep_away, not_holding):
    if d.is_symlink():
        raise Refuse(f"{d} is a symlink")
    real = d.resolve()
    if real == Path(real.anchor) or real == Path.home().resolve() or (real / ".git").exists():
        raise Refuse(f"{real} is not a package output directory")
    for k in keep_away:
        k = Path(k).resolve()
        if real == k or k in real.parents or real in k.parents:
            raise Refuse(f"{real} is, or holds, {k}, which another tool owns")
    for k in not_holding:
        k = Path(k).resolve()
        if real == k or real in k.parents:
            raise Refuse(f"{real} is, or holds, {k}")
    return real


def claim(d: Path, keep_away=(), not_holding=()) -> Path:
    """Return an existing-and-empty directory at d: new, empty, or cleared of exactly what this tool
    made in it. Raises Refuse for anything else."""
    d = Path(d).absolute()
    real = _check_place(d, keep_away, not_holding)
    m = manifest_of(real)
    if real.exists():
        if not real.is_dir():
            raise Refuse(f"{real} is a file")
        have = _walk(real)
        if have or (os.path.lexists(m) and not m.is_symlink()):
            # A directory that holds anything, even only a record, is cleared only if the record is
            # ours: readable, of this schema, and made for this very directory. A `.owned.json` that
            # something else wrote (unreadable, another schema, another directory) is never replaced.
            if m.is_symlink() or not m.is_file():
                raise Refuse(f"{real} is not empty and this tool did not make it; use a new or empty directory")
            try:
                rec = json.loads(m.read_text())
                if not isinstance(rec, dict) or rec.get("version") != VERSION or not isinstance(rec.get("paths"), dict):
                    raise ValueError("unknown format")
            except (OSError, ValueError) as e:
                raise Refuse(f"{real}: its record {m.name} cannot be read ({e}); remove the directory by hand") from e
            if have and not rec.get("sealed"):
                raise Refuse(f"{real} was not finished by the run that made it (no complete record), so what is in it is not known; remove it by hand")
            if rec.get("identity") != _identity(real):
                raise Refuse(f"{real} is not the directory the record {m.name} was made for; remove it by hand")
            unknown = sorted(set(have) - set(rec["paths"]))
            changed = sorted(p for p, k in have.items() if p in rec["paths"] and rec["paths"][p] != k)
            if unknown or changed:
                shown = ", ".join((unknown + changed)[:3])
                raise Refuse(f"{real} holds files this tool did not make ({shown}{', ...' if len(unknown) + len(changed) > 3 else ''}); nothing was deleted")
            # Exactly what we made: remove it, deepest first.
            for rel in sorted(have, key=lambda r: r.count("/"), reverse=True):
                p = real / rel
                if have[rel][0] == "d":
                    os.rmdir(p)
                else:
                    os.unlink(p)
    else:
        real.mkdir(parents=True)
    # Claimed but not yet sealed: a crash leaves a record that says so.
    os.chmod(real, 0o700)  # nobody else can add files while the run is going
    _write_record(m, {"version": VERSION, "sealed": False, "identity": _identity(real), "paths": {}})
    return real


def record(d: Path) -> None:
    """Record everything now in d as made by this run (call it as outputs are created; it is cheap and
    repeatable). Refuses if something in it belongs to another user: the record must not adopt files
    this run did not create."""
    d = Path(d)
    paths = _walk(d)
    me = os.getuid()
    foreign = sorted(p for p, k in paths.items() if k[2] != me)
    if foreign:
        raise Refuse(f"{d} holds files owned by another user ({', '.join(foreign[:3])}); not recording them as made by this run")
    _write_record(manifest_of(d), {"version": VERSION, "sealed": True, "identity": _identity(d), "paths": paths})


seal = record  # the older name
