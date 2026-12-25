"""The lock of a backup or a prune that runs for long is written again and again, and one that is lost meanwhile is told.

Usage: tests/renewal.py RENEWING, which is `tests/renewing`: it writes its lock again every second.
"""

import os
import pathlib
import random
import tempfile
import time

from forge import Forged
from helpers import PASSWORD, PROGRAM, expect, restic
from watched import text_at, watched, watched_calls

POLL, UNLINKAT, RENAMEAT2, STATX = 7, 263, 316, 332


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


def files_in(folder):
    return {path.name for path in folder.rglob("*") if len(path.name) == 64}


def make_repository(folder):
    """One with three index files and three packs that a prune removes."""
    it = Forged(folder, PASSWORD)
    for number in range(3):
        it.blob("data", b"%d" % number)
        it.index([it.close_pack()])
    it.finish(it.tree([]))


def prune(repository, meanwhile):
    """`meanwhile` is called at the first removal, which waits for what that gives. This gives each removal: its folder, and the
    locks at that moment."""
    make_repository(repository)
    removals = []

    def act(number, process, folder, *_):
        if number == UNLINKAT:
            removals.append((pathlib.Path(os.readlink(f"/proc/{process}/fd/{folder}")).name, files_in(repository / "locks")))
            if len(removals) == 1:
                return meanwhile(removals)
    # The thread that watches the lock waits by POLL, so it stands still while something else is done here.
    return watched_calls([PROGRAM, repository], [POLL, UNLINKAT], act), removals


def prune_with_slow_look(repository):
    """The first look at the lock takes three seconds, or until the other thread has written another one. This gives also how often
    there was such a look."""
    make_repository(repository)
    looks = 0

    def hold(process, _, name, *__):
        nonlocal looks
        lock = pathlib.Path(os.fsdecode(text_at(process, name)))
        if lock.parent == repository / "locks" and len(lock.name) == 64:
            looks += 1
            end = time.monotonic() + 3
            if looks == 1:
                return lambda: not lock.exists() or time.monotonic() > end
    return watched([PROGRAM, repository], STATX, hold), looks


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

    run, removals = prune(parent / "long", lambda removals: lambda: [folder for folder, _ in removals].count("locks") >= 3)
    expect(f"a prune whose lock is renewed: {run.stderr}", (run.returncode, run.stdout), (0, b"3 packs removed\n"))
    expect("the locks after it", files_in(parent / "long" / "locks"), set())
    restic(parent / "long", "check", "--read-data")

    run, looks = prune_with_slow_look(parent / "slow")
    expect(f"a prune whose look at its lock is slow: {run.stderr}", (run.returncode, run.stdout, looks > 1), (0, b"3 packs removed\n", True))
    expect("the locks after it", files_in(parent / "slow" / "locks"), set())

    # As if the machine had slept: by now, another program could take the lock for left behind.
    run, removals = prune(parent / "asleep", lambda _: time.sleep(6))
    expect(f"a prune that slept: {run.stderr}", (run.returncode, run.stdout), (0, b"3 packs removed\n"))
    expect("the second removal is that of the old lock, beside a new one", (removals[1][0], len(removals[1][1])), ("locks", 2))

    def sleep_and_lose(_):
        time.sleep(6)
        for lock in (parent / "robbed" / "locks").iterdir():
            lock.unlink()
    run, removals = prune(parent / "robbed", sleep_and_lose)
    said = [word in run.stderr for word in (b"removed this program's lock", b"run `check`", b"`restic repair index")]
    expect(f"a prune that lost its lock in sleep: {run.stderr}", (run.returncode, said), (2, [True] * 3))
    expect("what goes after that", {folder for folder, _ in removals[1:]}, {"locks"})
    print("the lock of a long prune is written again too, and after a sleep of the machine before anything else goes")
