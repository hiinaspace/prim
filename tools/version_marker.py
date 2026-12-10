"""The exact package-version marker that crates/prim/build.rs writes into the `prim` binary:
`PRIM-PACKAGE-VERSION=<version>` and a NUL. Packers compare it to the version they were asked to
label the package with: equal, not a substring."""
import re
from pathlib import Path

PAT = re.compile(rb"PRIM-PACKAGE-VERSION=([^\0]*)\0")


def versions_in(binary: Path) -> set[str]:
    return {m.group(1).decode("utf8", "replace") for m in PAT.finditer(binary.read_bytes())}


def check(binary: Path, version: str) -> str | None:
    """None when the binary says exactly `version`; else what is wrong, in a sentence."""
    found = versions_in(binary)
    if found == {version}:
        return None
    if not found:
        return f"{binary} carries no version marker (built without crates/prim/build.rs?)"
    return f"{binary} was built as {sorted(found)}, not {version!r}: rebuild with PRIM_PACKAGE_VERSION={version}"
