"""Five successive backups and what each can replace. Usage: tests/history.py PROGRAM"""

import os
import pathlib
import socket
import tempfile

from forge import Forged
from helpers import PASSWORD, PROGRAM, expect, program
from watched import watched

GETDENTS64 = 217


def lost_folder(parent):
    source, repository = parent / "file", parent / "copy"
    source.write_text("first")
    Forged(repository, PASSWORD)
    snapshots, indexes, packs = (repository / name for name in ("snapshots", "index", "data"))
    for folder in (snapshots, indexes, packs, repository / "locks"):
        folder.rmdir()
    expect("empty folders omitted", program("backup", repository, source).returncode, 0)

    snapshots.rename(parent / "history")
    source.write_text("second")
    for night in range(5):
        if night == 1:
            indexes.rename(parent / "indexes")
        if night == 3:
            (parent / "indexes").rename(indexes)
            packs.rename(parent / "packs")
        run = program("backup", repository, source)
        expect(f"refused on night {night}", (run.returncode, snapshots.exists(), b"snapshots" in run.stderr), (2, False, True))
        check = program("check", repository)
        expect("reported by check", (check.returncode, b"fault:" in check.stdout, b"snapshots" in check.stdout), (1, True, True))

    (parent / "packs").rename(packs)
    (parent / "history").rename(snapshots)
    expect("resume", program("backup", repository, source).returncode, 0)
    expect("both survive", len(list(snapshots.iterdir())), 2)
    expect("intact", program("check", "--read-data", repository).returncode, 0)
    print("a lost snapshots folder stays missing until repaired")


def clock(parent):
    repository, source = parent / "clock", parent / "source"
    source.mkdir()
    made = Forged(repository, PASSWORD)
    tree = made.tree([])
    made.index([made.close_pack()])
    later = "2100-01-01T00:00:00Z"
    made.snapshot(tree, paths=[str(source)], time=later, hostname="another host")
    made.snapshot(tree, paths=["/other"], time=later, hostname=socket.gethostname())
    expect("other groups", program("backup", repository, source).returncode, 0)

    future = made.snapshot(tree, paths=[str(source)], time=later, hostname=socket.gethostname())
    for night in range(5):
        run = program("backup", repository, source)
        expect(f"clock on night {night}", (run.returncode, future.encode() in run.stdout), (1, True))
    expect("all saved", len(list((repository / "snapshots").iterdir())), 9)

    (repository / "snapshots" / future).unlink()
    expect("clock in order", program("backup", repository, source).returncode, 0)
    print("a clock warning lasts only while the group has a later snapshot")


def overlap(parent):
    repository, source = parent / "overlap", parent / "together"
    source.mkdir()
    Forged(repository, PASSWORD)
    runs = []

    def during_walk(process, descriptor, *_):
        if not runs and os.readlink(f"/proc/{process}/fd/{descriptor}") == str(source):
            runs.append(program("backup", repository, source).returncode)

    run = watched([PROGRAM, "backup", repository, source], GETDENTS64, during_walk, PASSWORD.encode())
    expect("both saw a clock in order", [*runs, run.returncode], [0, 0])
    print("one backup can finish while the other reads")


def moves(parent):
    repository, source = parent / "moves", parent / "moving"
    child = source / "child"
    child.mkdir(parents=True)
    Forged(repository, PASSWORD)
    (child / "keep").write_text("never moved")
    for night in range(5):
        def move(process, descriptor, *_):
            if os.readlink(f"/proc/{process}/fd/{descriptor}") == str(child):
                # Leave the names and mtime alone. Only ctime changes.
                for folder in (source, child):
                    folder.chmod(0o700 if night % 2 else 0o750)

        run = watched([PROGRAM, "backup", repository, source], GETDENTS64, move, PASSWORD.encode())
        expect(f"changed folders on night {night}", (run.returncode, run.stdout.count(b"2 folders changed"), run.stdout.count(b"moved")), (0, 1, 1))
        quiet = program("backup", repository, source)
        expect("reading names alone", (quiet.returncode, b"moved" in quiet.stdout), (0, False))
    print("one warning for all changed folders, none for reading them")


def crossing(parent):
    repository, source = parent / "cross", parent / "live"
    first, middle, last = (source / name for name in "abc")
    for folder in (first, middle, last):
        folder.mkdir(parents=True)
    Forged(repository, PASSWORD)
    for night in range(5):
        (last / "traveller").write_text("missed")

        def move(process, descriptor, *_):
            if os.readlink(f"/proc/{process}/fd/{descriptor}") == str(middle) and (last / "traveller").exists():
                (last / "traveller").rename(first / "traveller")

        run = watched([PROGRAM, "backup", repository, source], GETDENTS64, move, PASSWORD.encode())
        expect(f"moved into a folder already closed on night {night}", (run.returncode, run.stdout.count(b"1 folder changed")), (0, 1))
        expect("neither listing had the file", b"traveller" in program("list", repository, "latest").stdout, False)
        (first / "traveller").unlink()
    print("a move across a finished and a pending folder gives one warning")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        parent = pathlib.Path(directory)
        lost_folder(parent)
        clock(parent)
        overlap(parent)
        moves(parent)
        crossing(parent)
