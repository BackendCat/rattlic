"""Repositories whose every byte is known, since `forge.py` writes them, and what the program must make of them.

What is wanted comes from the bytes that were put in, or from restic, and never from the program itself.
Usage: readings.py SNAPSHOT_STORE. It needs restic.
"""

import datetime
import os
import pathlib
import tempfile

from forge import Forged, node
from helpers import PASSWORD, expect, program, remove


def forged(parent, name="repository"):
    return Forged(parent / name, PASSWORD)


def files(folder):
    """The bytes of each file in the folder."""
    root = os.fsencode(folder)
    return {os.path.relpath(os.path.join(at, name), root): pathlib.Path(os.fsdecode(os.path.join(at, name))).read_bytes()
            for at, _, names in os.walk(root) for name in names if not os.path.islink(os.path.join(at, name))}


def expect_restore(what, it, wanted, missing=(), snapshot="latest"):
    """`wanted` are the bytes of each file, `missing` what the lines say that start so."""
    target = it.folder.parent / "target"
    run = program("restore", it.folder, snapshot, target)
    folder = target.with_name("target.incomplete") if missing else target
    found = [line.removeprefix("missing: ") for line in run.stdout.decode().splitlines() if line.startswith("missing: ")]
    expect(f"{what}: the status", (run.returncode, run.stderr), (int(bool(missing)), b""))
    for line, start in zip(found, missing, strict=True):
        expect(f"{what}: {line!r} starts with {start!r}", line.startswith(start), True)
    expect(f"{what}: the files", files(folder), wanted)
    return folder


def check_times(parent):
    """A file system that can't keep a time takes another one, and the system says that all is well."""
    times = {"1800-02-03T04:05:06Z": (1800, 2, 3, 4, 5, 6, 0), "2024-02-29T23:59:59.000000007Z": (2024, 2, 29, 23, 59, 59, 7),
             "1969-12-31T23:59:59.5Z": (1969, 12, 31, 23, 59, 59, 500_000_000), "2500-01-01T00:00:00Z": (2500, 1, 1, 0, 0, 0, 0)}
    for text, (*date, nanoseconds) in times.items():
        since_1970 = datetime.datetime(*date) - datetime.datetime(1970, 1, 1)
        wanted = (since_1970.days * 86400 + since_1970.seconds) * 10**9 + nanoseconds
        probe = parent / "probe"
        probe.touch()
        os.utime(probe, ns=(0, wanted))
        is_kept = probe.stat().st_mtime_ns == wanted
        probe.unlink()

        for kind, more in [("file", {"content": []}), ("dir", {}), ("symlink", {"linktarget": "x"})]:
            it = forged(parent)
            if kind == "dir":
                more = {"subtree": it.tree([])}
            it.finish(it.tree([node("a", kind, mtime=text, **more)]))
            missing = [] if is_kept else ["the permissions or the time of a: "]
            folder = expect_restore(f"{kind} of {text}", it, {b"a": b""} if kind == "file" else {}, missing)
            expect(f"the time of the {kind} of {text}", os.lstat(folder / "a").st_mtime_ns == wanted, is_kept)
            remove(folder)
            remove(it.folder)


with tempfile.TemporaryDirectory() as folder:
    parent = pathlib.Path(folder)
    check_times(parent)
print("what the repositories have is restored, and what is wrong with them is told")
