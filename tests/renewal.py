"""The lock of a backup that runs for long is written again and again, and one that is lost meanwhile is told.

Usage: tests/renewal.py RENEWING, which is `tests/renewing`: it writes its lock again every second.
"""

import os
import pathlib
import random
import tempfile

from forge import Forged
from helpers import PASSWORD, PROGRAM, expect, restic
from watched import watched

RENAMEAT2 = 316


def back_up(repository, source, renewals, meanwhile):
    """Calls `meanwhile` when the snapshot is about to get its name, and lets it have that after so many more locks."""
    locks = []

    def at_rename(process, folder, *_):
        name = pathlib.Path(os.readlink(f"/proc/{process}/fd/{folder}")).name
        if name == "locks":
            locks.append({path.name for path in (repository / "locks").iterdir() if len(path.name) == 64})
        if name == "snapshots":
            meanwhile()
            enough = len(locks) + renewals
            return lambda: len(locks) >= enough

    return watched([PROGRAM, repository, source], RENAMEAT2, at_rename), locks


os.environ["RESTIC_PASSWORD"] = PASSWORD
with tempfile.TemporaryDirectory() as parent:
    parent = pathlib.Path(parent)
    repository, source = parent / "repository", parent / "source"
    it = Forged(repository, PASSWORD)
    it.finish(it.tree([]))
    source.write_bytes(random.randbytes(100_000))

    run, locks = back_up(repository, source, 4, lambda: None)
    expect("a backup whose lock is renewed", (run.returncode, run.stderr), (0, b""))
    before = [names for names in locks if names]
    expect("whether it had one lock at a time, each with a new name", all(len(names) == 1 for names in before) and len(set.union(*before)) == len(before), True)
    expect("the locks after it", list((repository / "locks").iterdir()), [])
    restic(repository, "check", "--read-data")

    def unlock_and_prune():
        restic(repository, "unlock", "--remove-all")
        restic(repository, "prune", "--max-unused", "0")

    source.write_bytes(random.randbytes(100_000))
    run, _ = back_up(repository, source, 1, unlock_and_prune)
    said = [word in run.stderr for word in (b"removed this program's lock", b"don't rely on that")]
    expect("a lock that is lost and written again before the end", (run.returncode, run.stdout, said), (2, b"", [True, True]))
    expect("the locks after that", list((repository / "locks").iterdir()), [])
    print("a lock is written again while a backup runs, and one that was lost before is told")
