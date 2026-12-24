"""Restores what the installed restic backed up, and compares each file with the source and with restic's own restore.

Usage: tests/restores.py [SEED] SNAPSHOT_STORE. It needs about 2 GB in TMPDIR.
"""

import json
import os
import pathlib
import random
import sys
import tempfile

from helpers import contents, described, expect, expect_same, program, remove, restic

LARGE_BYTES = 300_000_000
ODD_NAMES = [
    b" ", b"-rf", b"...", b"..a", b"~", b"a\nb", b"tab\t", b"\x01\x7f\x1b[31m", b'"quoted"', b"back\\slash", b"\\x41", b"\\",
    "имя".encode(), "\U0001f40e".encode(), "\u2028\ufeff\u00a0".encode(), b"\xff\xfe", b"caf\xe9", b"\xed\xa0\x80", b"n" * 255,
]


def some_bytes(count):
    """Partly noise and partly repetition, so that compression has work and does not always pay."""
    if random.random() < 0.3:
        return random.randbytes(count)
    line = random.randbytes(random.randrange(1, 60))
    return (line * (count // len(line) + 1))[:count]


def make_source(folder):
    folder.mkdir()
    for i in range(2500):
        parent = folder / "many" / str(i % 50)
        parent.mkdir(parents=True, exist_ok=True)
        (parent / f"{i}").write_bytes(some_bytes(random.choice([0, 1, random.randrange(100), random.randrange(30_000)])))
    for name in ODD_NAMES:
        for parent in (folder / "odd files", folder / "odd folders" / os.fsdecode(name)):
            parent.mkdir(parents=True, exist_ok=True)
            (parent / os.fsdecode(name)).write_bytes(name)

    links = folder / "links"
    links.mkdir()
    for i, target in enumerate([b"../many", b"/", b"nowhere", b".", b"\xff\n", b"x" * 4000]):
        os.symlink(target, os.fsencode(links / str(i)))
        os.utime(links / str(i), ns=(0, 1_000_000_007 * i), follow_symlinks=False)

    (folder / "empty" / "in it").mkdir(parents=True)
    (folder / "closed").mkdir()
    (folder / "closed" / "file").write_bytes(b"closed")
    os.chmod(folder / "closed" / "file", 0o400)
    os.chmod(folder / "closed", 0o500)
    for mode in (0o777, 0o640, 0o4755, 0o2711):
        (folder / f"mode {mode:o}").write_bytes(b"")
        os.chmod(folder / f"mode {mode:o}", mode)
    for name, time in [("long ago", -5_000_000_000_123_456_789 // 1000), ("just before", -1), ("later", 5_000_000_000_000_000_001)]:
        (folder / name).write_bytes(b"")
        os.utime(folder / name, ns=(0, time))

    with open(folder / "holes", "wb") as file:
        for offset in (20_000_000, 45_000_000):
            file.seek(offset)
            file.write(b"between holes")
        file.truncate(60_000_000)
    with open(folder / "large", "wb") as file:
        while file.tell() < LARGE_BYTES:
            file.write(some_bytes(min(7_000_000, LARGE_BYTES - file.tell())))

    os.link(folder / "holes", folder / "holes too")
    os.setxattr(folder / "later", "user.note", b"attribute")
    os.mkfifo(folder / "pipe")


def change_source(folder):
    for i in range(0, 2500, 7):
        (folder / "many" / str(i % 50) / str(i)).unlink()
    (folder / "many" / "0" / "new").write_bytes(some_bytes(500_000))
    with open(folder / "large", "r+b") as file:
        file.seek(LARGE_BYTES // 2)
        file.write(b"changed")


def source_contents(source):
    """What a restore of it must give."""
    entries = {b"/source": described(source, None)} | {b"/source" + path: entry for path, entry in contents(source).items()}
    return {path: entry for path, entry in entries.items() if entry != ("special",)}


def expect_restores(repository, parent, source):
    """Every snapshot, against restic. The last also against the source."""
    snapshots = json.loads(restic(repository, "snapshots", "--json"))
    listed = program("snapshots", repository).stdout.decode().splitlines()
    expect("the snapshots", [line.split()[0] for line in listed[:-1]], [snapshot["id"][:8] for snapshot in snapshots])

    for depth in ([], ["--read-data"]):
        run = program("check", *depth, repository)
        expect(f"check {depth}", (run.returncode, run.stdout.splitlines()[-1], run.stderr), (0, b"no faults", b""))

    ours, theirs = parent / "ours", parent / "theirs"
    for snapshot in snapshots:
        run = program("restore", repository, snapshot["id"], ours)
        expect("the restore", (run.returncode, run.stderr), (0, b""))
        restic(repository, "restore", snapshot["id"], "--target", theirs)
        found, wanted = contents(ours), contents(theirs)
        left_out = {path for path, entry in wanted.items() if entry == ("special",)}
        expect_same(f"snapshot {snapshot['id'][:8]}", found, {path: wanted[path] for path in wanted if path not in left_out})
        remove(theirs)

        report = run.stdout.decode().splitlines()
        reasons = sorted(line.removeprefix("left out: source/").split(": ")[0] for line in report[1:-2])
        expect("the end", report[-1], f"complete, but for what is said to be left out: {ours}")
        expect("whether the holes take room", os.stat(ours / "source" / "holes").st_blocks * 512 < 10_000_000, True)
        expect("what is left out", reasons, ["holes", "holes too", "later", "mode 2711", "mode 4755", "pipe"])
        if snapshot is snapshots[-1]:
            expect_same("the source", found, source_contents(source))
        remove(ours)


def without_locks(repository):
    """The restic that this is compared with makes locks and removes them."""
    return {path: entry for path, entry in contents(repository).items() if not path.startswith(b"/locks")}


def check_with(parent, version, compression):
    repository, source = parent / "repository", parent / "source"
    make_source(source)
    restic(repository, "init", "--repository-version", version)
    compressed = ["--compression", compression] if compression else []
    restic(repository, *compressed, "backup", "source", cwd=parent)
    change_source(source)
    restic(repository, *compressed, "backup", "source", cwd=parent)
    os.chmod(source / "closed", 0o700)
    restic(repository, *compressed, "backup", "source", cwd=parent)
    before = without_locks(repository)
    expect_restores(repository, parent, source)
    expect_same("the repository", without_locks(repository), before)

    first = json.loads(restic(repository, "snapshots", "--json"))[0]["id"]
    restic(repository, *compressed, "forget", first, "--prune", "--max-unused", "0")
    expect("whether the prune did nothing", without_locks(repository) == before, False)
    expect_restores(repository, parent, source)
    for index in (repository / "index").iterdir():
        index.unlink()
    run = program("restore", repository, "latest", parent / "ours")
    expect("a restore without any index file", (run.returncode, run.stderr), (0, b""))
    expect_same("without any index file", contents(parent / "ours"), source_contents(source))
    remove(parent / "ours")
    remove(repository)
    remove(source)
    print(f"version {version}, compression {compression}: every snapshot is restored as restic does it, also after a prune, and without an index")


random.seed(int(sys.argv[1]) if len(sys.argv) > 2 else 1)
with tempfile.TemporaryDirectory() as parent:
    for version, compression in [(1, None), (2, "off"), (2, "auto"), (2, "max")]:
        check_with(pathlib.Path(parent), version, compression)
