"""Restores what the installed restic backed up, and compares each file with the source and with restic's own restore.

Usage: tests/restores.py [SEED] PROGRAM. It needs about 2 GB in TMPDIR.
"""

import datetime
import json
import os
import pathlib
import random
import stat
import sys
import tempfile

from helpers import contents, described, expect, expect_same, listed, program, remove, restic
from sources import ODD_NAMES, change_source, make_source

LARGE_BYTES = 300_000_000


def source_contents(source):
    """What a restore of it must give."""
    entries = {b"/source": described(source, None)} | {b"/source" + path: entry for path, entry in contents(source).items()}
    return {path: entry for path, entry in entries.items() if entry != ("special",)}


def expect_list(repository, snapshot, source):
    """Every entry of the source has a line, and the line's path is taken by a shell as the entry's path."""
    kinds = {stat.S_IFREG: "file", stat.S_IFDIR: "folder", stat.S_IFLNK: "link"}
    wanted = []
    for path in [b"", *contents(source)]:
        status = os.lstat(os.fsencode(source) + path)
        kind = kinds.get(stat.S_IFMT(status.st_mode), "special")
        time = datetime.datetime(1970, 1, 1) + datetime.timedelta(seconds=status.st_mtime_ns // 10**9)
        wanted.append((b"/source" + path, kind, str(status.st_size) if kind == "file" else "-", time.isoformat() + "Z"))
    run = program("list", repository, snapshot)
    expect("the list", (run.returncode, run.stderr, sorted(listed(run))), (0, b"", sorted(wanted)))


def expect_parts(repository, parent, snapshot, wanted):
    """One path of the snapshot gives what it leads to, under its own name, and nothing else."""
    target = parent / "part"
    odd = [b"/source/" + folder + b"/" + name for folder in (b"odd files", b"odd folders") for name in ODD_NAMES]
    for path in [b"/source", b"source/many/7/", b"/source/holes", b"/source/closed", b"/source/links/2", b"//source//empty", *odd]:
        run = program("restore", repository, snapshot, "--path", os.fsdecode(path), target)
        partial = path == b"/source"
        expect(f"restoring {path}", (run.returncode, run.stderr), (int(partial), b""))
        top = b"/" + b"/".join(part for part in path.split(b"/") if part)
        above = top[: top.rindex(b"/")]
        below = {entry[len(above):]: wanted[entry] for entry in wanted if entry == top or entry.startswith(top + b"/")}
        actual = parent / "part.incomplete" if partial else target
        expect_same(f"only {path}", contents(actual), below)
        remove(actual)


def expect_restores(repository, parent, sources):
    """Every snapshot, against restic and against the source as it was then."""
    snapshots = json.loads(restic(repository, "snapshots", "--json"))
    expect("which snapshots there are", [snapshot["id"] for snapshot in snapshots], list(sources))
    listed = program("snapshots", repository).stdout.decode().splitlines()
    expect("the snapshots", [line.split()[0] for line in listed[:-1]], [snapshot["id"][:8] for snapshot in snapshots])

    for depth in ([], ["--read-data"]):
        run = program("check", *depth, repository)
        expect(f"check {depth}", (run.returncode, run.stdout.splitlines()[-1], run.stderr), (0, b"no faults", b""))

    ours, theirs = parent / "ours.incomplete", parent / "theirs"
    for snapshot in snapshots:
        run = program("restore", repository, snapshot["id"], parent / "ours")
        expect("the restore", (run.returncode, run.stderr), (1, b""))
        restic(repository, "restore", snapshot["id"], "--target", theirs)
        found, wanted = contents(ours), contents(theirs)
        left_out = {path for path, entry in wanted.items() if entry == ("special",)}
        expect_same(f"snapshot {snapshot['id'][:8]}", found, {path: wanted[path] for path in wanted if path not in left_out})
        remove(theirs)

        report = run.stdout.decode().splitlines()
        reasons = sorted(line.removeprefix("left out: ").split(": ")[0].strip("'").removeprefix("source/") for line in report if line.startswith("left out: "))
        expect("the end", report[-1], f"NOT COMPLETE, as the lines say that start with `missing:`: {ours}")
        expect("whether the holes take room", os.stat(ours / "source" / "holes").st_blocks * 512 < 10_000_000, True)
        expect("what is left out", reasons, ["mode 2711", "mode 4755", "pipe"])
        missing = sorted(line for line in report if line.startswith("missing: "))
        expect("no other omissions", missing, ["missing: source/pipe: a device, socket or pipe is not restored",
                                               "missing: special permission bits of 'source/mode 2711'",
                                               "missing: special permission bits of 'source/mode 4755'"])
        expect("user attribute", os.getxattr(ours / "source" / "later", "user.note"), b"attribute")
        expect_same("the source", found, sources[snapshot["id"]])
        bits = {os.lstat(ours / "source" / name).st_mode & 0o7000 for name in ("mode 4755", "mode 2711")}
        expect("the setuid and setgid bits", bits, {0})
        remove(ours)


def without_locks(repository):
    """The restic that this is compared with makes locks and removes them."""
    return {path: entry for path, entry in contents(repository).items() if not path.startswith(b"/locks")}


def packs(repository):
    return {path.name for path in (repository / "data").glob("*/*")}


def check_with(parent, version, compression):
    repository, source = parent / "repository", parent / "source"
    compressed = ["--compression", compression] if compression else []
    sources = {}

    def back_up():
        restic(repository, *compressed, "backup", "source", cwd=parent)
        sources[json.loads(restic(repository, "snapshots", "--json"))[-1]["id"]] = source_contents(source)

    make_source(source, LARGE_BYTES)
    restic(repository, "init", "--repository-version", version)
    back_up()
    change_source(source, LARGE_BYTES)
    back_up()
    os.chmod(source / "closed", 0o700)
    back_up()
    before = without_locks(repository)
    expect_restores(repository, parent, sources)
    last = list(sources)[-1]
    expect_list(repository, last, source)
    expect_parts(repository, parent, last, sources[last])
    expect_same("the repository", without_locks(repository), before)

    first, old_packs = next(iter(sources)), packs(repository)
    restic(repository, *compressed, "forget", first, "--prune", "--max-unused", "0")
    del sources[first]
    expect("whether the prune left all packs", old_packs <= packs(repository), False)
    expect_restores(repository, parent, sources)
    for index in (repository / "index").iterdir():
        index.unlink()
    run = program("restore", repository, "latest", parent / "ours")
    expect("a restore without any index file", (run.returncode, run.stderr), (1, b""))
    expect_same("without any index file", contents(parent / "ours.incomplete"), sources[last])
    remove(parent / "ours.incomplete")
    remove(repository)
    remove(source)
    print(f"version {version}, compression {compression}: every snapshot is restored as restic does it, also after a prune, and without an index")


random.seed(int(sys.argv[1]) if len(sys.argv) > 2 else 1)
with tempfile.TemporaryDirectory() as parent:
    for version, compression in [(1, None), (2, "off"), (2, "fastest"), (2, "auto"), (2, "better"), (2, "max")]:
        check_with(pathlib.Path(parent), version, compression)
