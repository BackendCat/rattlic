"""`forget` and `prune`: what goes, what stays, and what they refuse.

Usage: tests/removing.py [SEED] PROGRAM. It needs about 100 MB in TMPDIR.
"""

import datetime
import json
import os
import pathlib
import random
import shlex
import subprocess
import sys
import tempfile
import time

from forge import Forged, node
from helpers import PASSWORD, PROGRAM, contents, expect, expect_same, program, restic


# The parent that a real backup records, where the test does not care which one it was: forgotten since.
FORGOTTEN = "f" * 64


def names_in(folder):
    return {path.name for path in folder.iterdir()}


def expect_refused(what, repository, reason, *arguments, code=2):
    """It ends with the reason, and all files are as they were."""
    before = contents(repository)
    run = program(*arguments)
    expect(what, (run.returncode, run.stdout, reason in run.stderr.decode()), (code, b"", True))
    expect_same(what, {path: entry[-1] for path, entry in contents(repository).items() if entry[0] == "file"},
                {path: entry[-1] for path, entry in before.items() if entry[0] == "file"})


def check_keep_last(parent):
    """The same snapshots go as with restic, which makes each time, host and path a group in the same way."""
    for number in range(12):
        it = Forged(parent / f"keep {number}", PASSWORD)
        tree = it.tree([])
        it.index([it.close_pack()])
        seconds = random.sample(range(60), 14)
        for second in seconds:
            paths = random.choice([["/a"], ["/a", "/b"], ["/b", "/a"], ["/ab"], ["/a", "/a"]])
            hour, offset = random.choice([("03", "Z"), ("05", "+02:00"), ("01", "-02:00")])
            fraction = random.choice(["", ".5", ".000000001"])
            it.snapshot(tree, time=f"2026-01-02T{hour}:04:{second:02}{fraction}{offset}", hostname=random.choice(["h", "g"]), paths=paths)
        count = random.choice([1, 2, 3, 20])
        groups = json.loads(restic(it.folder, "forget", "--keep-last", count, "--group-by", "host,paths", "--dry-run", "--json"))
        gone = {snapshot["id"] for group in groups for snapshot in group["remove"] or []}
        snapshots, before = it.folder / "snapshots", contents(it.folder)

        run = program("forget", "--dry-run", "--keep-last", count, it.folder)
        expect("a trial", (run.returncode, run.stdout.count(b"would be removed: ")), (0, len(gone)))
        expect_same("a trial changes nothing", contents(it.folder), before)
        whole = names_in(snapshots)
        run = program("forget", "--keep-last", count, it.folder)
        said = {line.split()[1] for line in run.stdout.decode().splitlines() if line.startswith("removed: ")}
        expect(f"what goes with --keep-last {count}", (run.returncode, whole - names_in(snapshots)), (0, gone))
        expect("what it says", said, {id[:8] for id in gone})
        expect("other files", names_in(it.folder / "locks"), set())
        restic(it.folder, "check", "--read-data")
    print("--keep-last removes the same snapshots as restic does")


def check_moments(parent):
    """Of those that were made at one moment nobody can say which is the last, so they stay together."""
    it = Forged(parent / "moments", PASSWORD)
    tree = it.tree([])
    it.index([it.close_pack()])
    it.snapshot(tree, time="2026-01-02T03:04:04Z")
    new = {it.snapshot(tree, time="2026-01-02T03:04:05Z", username=name) for name in "abc"}
    run = program("forget", "--keep-last", 1, it.folder)
    expect("snapshots of one moment", (run.returncode, names_in(it.folder / "snapshots")), (0, new))
    print("snapshots of one moment go together or not at all")


def check_forget(parent):
    it = Forged(parent / "forget", PASSWORD)
    tree = it.tree([])
    it.index([it.close_pack()])
    ids = [it.snapshot(tree, time=f"2026-01-02T03:04:{second:02}Z") for second in range(6)]
    folder = it.folder
    expect_refused("a short id", folder, "name each snapshot by the first 8 digits", "forget", folder, ids[0][:7])
    expect_refused("the latest", folder, "name each snapshot by the first 8 digits", "forget", folder, "latest")
    expect_refused("an unknown id", folder, "there is no snapshot", "forget", folder, ids[0][:8], "0" * 64)
    expect_refused("none to keep", folder, "takes a number from 1 on", "forget", "--keep-last", 0, folder)
    before = contents(folder)
    run = program("--dry-run", "prune", folder)
    expect("option first", (run.returncode, run.stdout, run.stderr), (2, b"", b"give --dry-run behind the command\n"))
    for command, option, value in (("forget", "--keep-last", "1"), ("backup", "--accept-missing", ids[0]),
                                   ("restore", "--path", "/"), ("list", "--host", "h")):
        run = program(command, option, value, option, value, folder)
        expect("option twice", (run.returncode, run.stdout, run.stderr), (2, b"", f"{option} can be given once\n".encode()))
    expect_same("nothing changed", contents(folder), before)
    for arguments in (["forget", folder], ["forget", "--keep-last", 1, folder, ids[0]],
                      ["forget", "--keep-last", 1, folder, ids[0], "--"], ["forget", "--keep-last", 1, folder, "--", ids[0]], ["snapshots", "--keep-last", 1, folder],
                      ["forget", "--keep-last", 1, "--keep-last", 1, folder], ["forget", "--host", "h", folder, ids[0]]):
        expect("a wrong call", program(*arguments).returncode, 2)
    for arguments, option in ((["forget", "--keep-last=1", folder], "'--keep-last=1'"), (["forget", "--dryrun", folder, ids[0]], "--dryrun"),
                              (["forget", "--prune", folder, ids[0]], "--prune")):
        expect_refused("an unknown option", folder, f"there is no option {option}: `rattlic --help`", *arguments)
    run = program("forget", folder, ids[1][:8], ids[3], ids[1])
    expect("two ids", (run.returncode, names_in(folder / "snapshots")), (0, set(ids) - {ids[1], ids[3]}))

    damaged = folder / "snapshots" / ids[5]
    content = damaged.read_bytes()
    damaged.write_bytes(content[:-1])
    expect_refused("a damaged snapshot", folder, "nothing was removed", "forget", "--keep-last", 1, folder)
    damaged.write_bytes(content)
    odd = folder / "snapshots" / "what is this"
    odd.write_bytes(b"")
    expect_refused("a file that is no snapshot", folder, "nothing was removed", "forget", "--keep-last", 1, folder)
    odd.unlink()
    run = program("forget", folder, *(ids[i] for i in (0, 2, 4, 5)))
    expect("all of them", (run.returncode, names_in(folder / "snapshots")), (0, set()))
    print("forget removes the named snapshots, and refuses what is not clear")


def retention(folder, count, gone, held):
    before = names_in(folder / "snapshots")
    trial = program("forget", "--dry-run", "--keep-last", count, folder)
    expect("a preview changes nothing", names_in(folder / "snapshots"), before)
    run = program("forget", "--keep-last", count, folder)
    expect(f"retention: {run.stdout} {run.stderr}", before - names_in(folder / "snapshots"), gone)
    expect("status", (trial.returncode, run.returncode), (int(bool(held)),) * 2)
    warnings = [line for line in run.stdout.splitlines() if line.startswith(b"kept: ")]
    expect("the same warnings", [line for line in trial.stdout.splitlines() if line.startswith(b"kept: ")], warnings)
    expect("held snapshots", {line.split()[-1].decode() for line in warnings}, set(held[:5]))
    expect("the rest", b"more kept" in run.stdout, len(held) > 5)
    return warnings


def check_counting(parent):
    it = Forged(parent / "counting", PASSWORD)
    source = parent / "one"
    source.write_bytes(b"one")
    expect("a complete backup", program("backup", it.folder, source).returncode, 0)
    first, = names_in(it.folder / "snapshots")
    restic(it.folder, "backup", "--tag", "night,incomplete", source)
    marked, = names_in(it.folder / "snapshots") - {first}
    retention(it.folder, 1, set(), [])
    restic(it.folder, "backup", "--tag", "not-incomplete", source)
    retention(it.folder, 1, {first, marked}, [])

    tree = it.tree([])
    it.index([it.close_pack()])
    for tags in ("incomplete", ["night", 3], [None]):
        bad = it.snapshot(tree, tags=tags)
        expect_refused("unreadable tags", it.folder, "nothing was removed", "forget", "--keep-last", 1, it.folder)
        (it.folder / "snapshots" / bad).unlink()
    print("a tag excludes a replacement, and an unreadable tag stops forget")


def check_stalled(parent):
    it = Forged(parent / "stalled backups", PASSWORD)
    tree = it.tree([])
    it.index([it.close_pack()])
    paths = ["/a b", "/c"]
    it.snapshot(tree, time="2020-01-01T00:00:00Z", paths=paths)
    for day in (2, 3):
        it.snapshot(tree, time=f"2020-01-0{day}T00:00:00Z", paths=paths, tags=["incomplete"])
    for flags in (["--dry-run"], []):
        run = program("forget", *flags, "--keep-last", 2, it.folder)
        expect("marks stop expiry", run.returncode, 0)
        expect("the count and first date", b"2 incomplete snapshots since 2020-01-02" in run.stdout, True)
        command = run.stdout.decode().split("rattlic backup ")[1].splitlines()[0]
        expect("ask for a new backup", shlex.split(command), ["--", str(it.folder), *paths])
        expect("no blind acceptance", b"--accept-missing" in run.stdout, False)
    run = program("forget", "--keep-last", 3, it.folder)
    expect("too few even without marks", b"none goes for" in run.stdout, False)
    print("when marks alone stop expiry the warning gives the first date and asks for a new backup")


def check_clock(parent):
    it = Forged(parent / "clock", PASSWORD)
    source = parent / "clock-file"
    source.write_bytes(b"old")
    restic(it.folder, "backup", "--time", "2098-01-01 00:00:00", source)
    future, = names_in(it.folder / "snapshots")
    source.write_bytes(b"new")
    expect("a save after the clock went back", program("backup", it.folder, source).returncode in (0, 1), True)
    warning, = retention(it.folder, 1, set(), [future])
    expect("clock warning", b"future" in warning, True)

    # Both times in the past are indistinguishable from two saves in timestamp order.
    restic(it.folder, "backup", "--time", "2004-03-02 01:00:00", source)
    backdated = {entry["id"] for entry in json.loads(restic(it.folder, "snapshots", "--json")) if entry["time"].startswith("2004")}
    expect("one backdated save", len(backdated), 1)
    retention(it.folder, 1, backdated, [future])
    print("a future date neither counts nor goes, past dates still order the saves")


def check_uncounted_cover(parent):
    """The good copy has three files. One that does not count has two of them, and is large enough to lose those two later."""
    for what, more in (("future", {"time": "2098-01-01T00:00:00Z"}), ("incomplete", {"time": "2026-01-03T00:00:00Z", "tags": ["incomplete"]})):
        def group(name, *listings):
            it = Forged(parent / f"{name} {what}", PASSWORD)
            ids = []
            for listing, facts in zip(listings, ({"time": "2026-01-01T00:00:00Z"}, {"time": "2026-01-02T00:00:00Z"}, more, {"time": "2026-01-04T00:00:00Z"})):
                files = listing.split()
                tree = it.tree([node(file, "file", content=[it.blob("data", file.encode())], size=len(file)) for file in files])
                it.index([it.close_pack()])
                ids.append(it.snapshot(tree, program_version="rattlic 0.5.0", parent=(ids or [None])[-1], **facts))
            return it.folder, ids

        clock = what == "future"
        folder, (good, _, partial, _) = group("cover", "a1 a2 a3", "b1", "a1 a2 b1 b2 b3", "b1 b2 b3")
        warnings = retention(folder, 2, set(), [good] + [partial] * clock)
        expect("the whole loss", any(good[:8].encode() in line and b"3 of 3 files" in line for line in warnings), True)

        folder, (old, _, partial, _) = group("still there", "a1 b1 b2 b3", "b1", "a1", "b1 b2 b3")
        shown = program("forget", "--dry-run", "--keep-last", 2, folder).stdout
        expect("a file in a snapshot that stays does not disappear", b"disappearing: 0 files" in shown, True)
        retention(folder, 2, {old}, [partial] * clock)
    print("a future or incomplete snapshot can't stand in for a file that the counted ones lack")


def check_copied(parent):
    """A backup elsewhere never saw what this repository holds, so its copy can't say that nothing is missing here."""
    here, there, live, disk = (parent / f"copied {name}" for name in ("here", "there", "live", "disk"))
    live.mkdir()
    disk.mkdir()
    for number in range(5):
        (live / str(number)).write_bytes(bytes([number]) * 1024)
    only = disk / "unique"
    only.write_text("first version")
    Forged(here, PASSWORD)
    Forged(there, PASSWORD)
    expect("an older backup", program("backup", here, live, disk).returncode, 0)
    before = names_in(here / "snapshots")
    only.write_text("sole copy")
    expect("the only backup of this version", program("backup", here, live, disk).returncode, 0)
    original, = names_in(here / "snapshots") - before
    only.unlink()
    expect("a first backup elsewhere", program("backup", there, live, disk).returncode, 0)
    os.environ["RESTIC_FROM_PASSWORD"] = PASSWORD
    restic(here, "copy", "--from-repo", there)
    run = program("forget", "--keep-last", 1, here)
    expect("the copy is no check", (run.returncode, b"was copied or rewritten" in run.stdout), (0, True))
    expect("the original stays", (here / "snapshots" / original).exists(), True)
    run = program("backup", here, live, disk)
    expect("compared with what is here", (run.returncode, b"incomplete:" in run.stdout), (1, True))
    program("forget", "--keep-last", 1, here)
    expect("prune", program("prune", here).returncode, 0)
    expect("the only copy", restic(here, "dump", original, only), "sole copy")
    print("a copied snapshot can't stand in for a check of what is here")


def check_origins(parent):
    """What ties a comparison to this repository: the parent is here, or an own backup left it out and it was forgotten since."""
    gone, old = "1" * 64, "rattlic 0.9.0"
    cases = (
        ("no parent though there was an older one", {}, False),
        ("a copy of one whose parent is not here", {"parent": gone, "original": "2" * 64}, False),
        ("a parent that was forgotten", {"parent": gone}, True),
        ("an own one that restic tagged", {"parent": "older", "original": "2" * 64}, True),
    )
    for what, facts, goes in cases:
        it = Forged(parent / what, PASSWORD)
        trees = [it.tree([node(name, "file", content=[it.blob("data", name.encode())], size=len(name)) for name in names])
                 for names in (["a", "b", "c", "d"], ["a", "b", "c"])]
        it.index([it.close_pack()])
        older = it.snapshot(trees[0], time="2026-01-01T00:00:00Z", program_version=old)
        facts = {name: older if value == "older" else value for name, value in facts.items()}
        it.snapshot(trees[1], time="2026-01-02T00:00:00Z", program_version=old, **facts)
        program("forget", "--keep-last", 1, it.folder)
        expect(what, (it.folder / "snapshots" / older).exists(), not goes)
    for version, goes in (("rattlic 0.8.0", False), (old, True)):
        it = Forged(parent / f"on top of a copy by {version}", PASSWORD)
        tree, fewer = [it.tree([node(name, "file", content=[it.blob("data", name.encode())], size=len(name)) for name in names])
                       for names in (["a", "b", "c", "d"], ["a", "b", "c"])]
        it.index([it.close_pack()])
        older = it.snapshot(tree, time="2026-01-01T00:00:00Z", program_version=old)
        copy = it.snapshot(fewer, time="2026-01-02T00:00:00Z", program_version=version, original=gone)
        it.snapshot(fewer, time="2026-01-03T00:00:00Z", program_version=version, parent=copy)
        program("forget", "--keep-last", 1, it.folder)
        expect(f"made on top of a copy by {version}", (it.folder / "snapshots" / older).exists(), not goes)
    print("only a comparison that is tied to this repository lets a lost file go")


def check_parent(parent):
    it = Forged(parent / "nights", PASSWORD)
    tree = it.tree([])
    it.index([it.close_pack()])
    nights = []
    for day in range(1, 92):
        date = datetime.date(2020, 1, 1) + datetime.timedelta(days=day - 1)
        if day == 90:
            date = date.replace(year=2019)
        previous = nights[min(day - 2, 88)] if nights else None
        nights.append(it.snapshot(tree, time=f"{date}T00:00:00Z", parent=previous))
        if day == 90:
            retention(it.folder, 2, set(nights[:87]), [])
    retention(it.folder, 2, {nights[87]}, [])
    expect("the night the clock was wrong", nights[89] in names_in(it.folder / "snapshots"), True)
    bad = it.snapshot(tree, parent="bad")
    expect_refused("a damaged parent", it.folder, "nothing was removed", "forget", "--keep-last", 2, it.folder)
    (it.folder / "snapshots" / bad).unlink()
    future = it.snapshot(tree, time="2099-01-01T00:00:00Z")
    ignored = {it.snapshot(tree, time="2010-01-01T00:00:00Z", parent=id) for id in [future, nights[0]]}
    retention(it.folder, 2, ignored, [future])
    print("night 90 survives both expiries despite a clock a year behind, absent and future parents do not count")


def check_partial(parent):
    it = Forged(parent / "partial", PASSWORD)
    source = parent / "export"
    source.mkdir()
    file = source / "keep"
    file.write_bytes(b"local")
    expect("a first save", program("backup", it.folder, source).returncode, 0)
    good, = names_in(it.folder / "snapshots")
    file.chmod(0)
    try:
        expect("a partial save", program("backup", it.folder, source).returncode, 1)
    finally:
        file.chmod(0o600)
    file.write_bytes(b"remote")
    restic(it.folder, "backup", "--host", "elsewhere", source)
    snapshots = json.loads(restic(it.folder, "snapshots", "--json"))
    expect("three saves", len(snapshots), 3)
    marked = any("incomplete" in (entry.get("tags") or []) for entry in snapshots)
    retention(it.folder, 1, set(), [] if marked else [good])
    expect("prune", program("prune", it.folder).returncode, 0)
    restic(it.folder, "check", "--read-data")
    expect("the local bytes", restic(it.folder, "dump", good, file), "local")
    print("a successful remote backup after a partial local save cannot displace the local file")


def check_selection(parent):
    for empty in (False, True):
        it = Forged(parent / f"selection {empty}", PASSWORD)
        source = parent / f"source {empty}"
        source.mkdir()
        keep = source / "keep"
        keep.write_bytes(b"only copy")
        expect("original selection", program("backup", it.folder, source).returncode, 0)
        good, = names_in(it.folder / "snapshots")
        if empty:
            source.rename(parent / "unmounted")
            source.mkdir()
            expect("empty source", program("backup", it.folder, source).returncode in (0, 1), True)
        else:
            (source / "other").write_bytes(b"other")
            restic(it.folder, "backup", "--exclude", "keep", source.name, cwd=parent)
        marked = any("incomplete" in (s.get("tags") or []) for s in json.loads(restic(it.folder, "snapshots", "--json")))
        for _ in range(2):
            retention(it.folder, 1, set(), [] if marked else [good])
        expect("prune after a changed selection", program("prune", it.folder).returncode, 0)
        restic(it.folder, "check", "--read-data")
        expect("the old file", restic(it.folder, "dump", good, keep), "only copy")
    print("an empty mount point and a changed selection both leave the old file recoverable")


def check_deletions(parent):
    it = Forged(parent / "intended deletion", PASSWORD)
    source = parent / "photos"
    source.mkdir()
    first = source / "first"
    first.write_bytes(b"lost")
    second = source / "second"
    second.hardlink_to(first)
    (source / "last").write_bytes(b"stays")
    restic(it.folder, "backup", "photos", cwd=parent)
    old, = names_in(it.folder / "snapshots")
    expect("a different layout", program("backup", it.folder, source).returncode, 0)
    retention(it.folder, 1, {old}, [])

    # Both hard links count. A matching file at a different path covers both names.
    renamed = source / "new"
    first.rename(renamed)
    second.unlink()
    before = names_in(it.folder / "snapshots")
    restic(it.folder, "backup", source)
    retention(it.folder, 1, before, [])
    renamed.unlink()
    good, = names_in(it.folder / "snapshots")
    restic(it.folder, "backup", source)
    for _ in range(2):
        warning, = retention(it.folder, 1, set(), [good])
        expect("the missing path", b"/new" in warning and b"1 of 2 files" in warning, True)
    command = shlex.split(warning.decode().split("To remove it: ")[1])
    expect("a complete command", command, ["rattlic", "forget", "--", str(it.folder), good])
    expect("by name", program(*command[1:]).returncode, 0)
    expect("gone", good in names_in(it.folder / "snapshots"), False)

    last, = names_in(it.folder / "snapshots")
    (source / "last").unlink()
    restic(it.folder, "backup", source)
    retention(it.folder, 1, set(), [last])
    print("moved files count across relative and absolute layouts, half lost or an empty replacement needs a name")


def check_truncated(parent):
    it = Forged(parent / "truncated", PASSWORD)
    source = parent / "originals"
    source.mkdir()
    files = [source / name for name in "abc"]
    for file in files:
        file.write_bytes(file.name.encode())
    expect("the full files", program("backup", it.folder, source).returncode, 0)
    full, = names_in(it.folder / "snapshots")
    for file in files:
        file.write_bytes(b"")
    for _ in range(2):
        restic(it.folder, "backup", source)
    line, = retention(it.folder, 2, set(), [full])
    expect("all bytes lost", b"0 of 3 files (3 of 3 bytes)" in line, True)
    print("two backups of truncated files cannot displace the originals")


def check_shrinking(parent):
    it = Forged(parent / "smaller", PASSWORD)
    pieces = {size: it.blob("data", b"x" * size) for size in [1, 7, 9, 16]}
    data = it.close_pack()

    def file(name, size):
        return node(name, "file", size=size, content=[pieces[size]])

    def save(host, day, nodes):
        return it.snapshot(it.tree(nodes), time=f"2020-01-0{day}T00:00:00Z", hostname=host)

    dump = save("dump", 1, [file("dump", 16)])
    save("dump", 2, [file("dump", 1)])
    save("dump", 3, [file("dump", 1)])
    # A small log among many files can rotate without holding up expiry.
    unchanged = [file(str(i), 7) for i in range(10)]
    log = save("log", 1, [file("log", 16), *unchanged])
    save("log", 2, [file("log", 1), *unchanged])
    save("log", 3, [file("log", 1), *unchanged])
    # Use the largest replacement, even when it is the earlier one.
    older = save("two", 1, [file("a", 16)])
    save("two", 2, [file("a", 9)])
    save("two", 3, [file("a", 7)])
    moved = save("move", 1, [file("a", 16)])
    save("move", 2, [file("a", 1), file("b", 16)])
    save("move", 3, [file("a", 1)])
    it.index([data, it.close_pack()])
    line, = retention(it.folder, 2, {log, older, moved}, [dump])
    expect("shortened dump", b"0 of 1 files (15 of 16 bytes)" in line and b"/dump" in line, True)
    print("a dump cut to one byte stays, a small rotated log goes, the largest file or identical content counts")


def check_losses(parent):
    it = Forged(parent / "loss", PASSWORD)
    a, b, c = [it.blob("data", text) for text in (b"a", b"b", b"cc")]
    data = it.close_pack()
    files = [node(name, "file", content=[blob], size=size) for name, blob, size in [("a", a, 1), ("b", b, 1), ("c", c, 2)]]
    tree = it.tree(files)
    old = [it.snapshot(tree, time=f"2020-01-01T00:00:{i:02}Z") for i in range(8)]
    it.snapshot(it.tree(files[:2]))
    empty = it.tree([])
    no_files = it.snapshot(empty, time="2019-01-01T00:00:00Z")
    # A directory at the old name does not cover the file.
    changed = it.snapshot(it.tree(files[:2]), time="2018-01-01T00:00:00Z", hostname="changed")
    it.snapshot(it.tree([node("a", "dir", subtree=empty), files[1]]), hostname="changed")
    it.index([data, it.close_pack()])
    changed_line, *lines = retention(it.folder, 1, {no_files}, [changed, *old])
    expect("a directory", b"1 of 2 files" in changed_line, True)
    expect("exactly half the bytes", all(b"2 of 4 bytes" in line for line in lines), True)
    print("the byte threshold, changed types, empty snapshots and many held at once")


def check_reports(parent):
    repo, source = parent / "full", parent / "input"
    source.write_bytes(b"first")

    def full(code, *args):
        with open("/dev/full", "wb") as out:
            run = subprocess.run([PROGRAM, *args], input=PASSWORD.encode(), stdout=out, stderr=subprocess.PIPE, timeout=60)
        expect(f"{args} with no report", (run.returncode, b"standard output" in run.stderr), (code, True))

    full(4, "init", repo)
    full(4, "backup", repo, source)
    first, = names_in(repo / "snapshots")
    full(2, "snapshots", repo)
    full(2, "forget", "--keep-last", "1", repo)
    source.write_bytes(b"second")
    expect("another snapshot", program("backup", repo, source).returncode, 0)
    full(2, "forget", "--dry-run", repo, first)
    full(4, "forget", repo, first)
    expect("gone", first in names_in(repo / "snapshots"), False)
    full(2, "prune", "--dry-run", repo)
    full(4, "prune", repo)
    full(2, "prune", repo)
    expect("remaining copy", program("check", "--read-data", repo).returncode, 0)


def check_exact_ids(parent):
    it = Forged(parent / "daily copies", PASSWORD)
    tree = it.tree([])
    it.index([it.close_pack()])
    def add(day, **more):
        return it.snapshot(tree, time=f"2020-01-0{day}T00:00:00Z", **more)
    first, held, second, latest = add(1), add(2, tags=["reviewed"]), add(3), add(4)
    def trial(n):
        run = program("forget", "--dry-run", "--keep-last", n, "--keep-tag", "reviewed", it.folder)
        expect("trial", (run.returncode, b"until the next backup" in run.stdout), (0, True))
        return [shlex.split(line) for line in run.stdout.decode().splitlines() if line.strip().startswith("rattlic forget ")]
    expect("empty plan", trial(8), [])
    command, = trial(1)
    expect("exact command", command[:8], ["rattlic", "forget", "--keep-last", "1", "--keep-tag", "reviewed", "--", str(it.folder)])
    expect("full ids", sorted(command[8:]), sorted([first, second]))
    run = program("forget", "--keep-last", 3, "--", it.folder, first, second)
    expect("not by this rule", (run.returncode, second.encode() in run.stderr, len(names_in(it.folder / "snapshots"))), (2, True, 4))
    newer = add(5)
    expect("remove as reviewed", program(*command[1:]).returncode, 0)
    expect("no additional removal", names_in(it.folder / "snapshots"), {held, latest, newer})


def check_holds(parent):
    it = Forged(parent / "tag holds", PASSWORD)
    repo = it.folder
    folder = repo / "snapshots"
    a, b, c = [node(name, "file", size=1, content=[it.blob("data", name.encode())]) for name in "abc"]
    it.close_pack()
    # Allowing the tagged candidate to cover /a would newly expose the first snapshot.
    first = it.snapshot(it.tree([a]), time="2020-01-01T00:00:00Z")
    tagged = it.snapshot(it.tree([a, b, c]), time="2020-01-02T00:00:00Z", tags=["reviewed", "x"])
    other = it.snapshot(it.tree([b, c]), time="2020-01-02T00:00:00Z", tags=["reviewed again"])
    now = it.snapshot(it.tree([b, c]), program_version="rattlic 0.5.0", parent=FORGOTTEN)
    away = it.snapshot(it.tree([]), hostname="elsewhere", tags=["other host"])
    it.index([*it.packs, it.close_pack()])
    base = ["forget", "--keep-last", 1, repo]
    args = [*base, "--keep-tag", "other host", "--keep-tag", "reviewed", "--keep-tag", "reviewed"]
    before = names_in(folder)
    for flags in ([], ["--dry-run"]):
        expect_refused("all typos", repo, "bad, typo", *args, *flags, "--keep-tag", "typo", "--keep-tag", "bad")
    for invalid in (["forget", repo, other, "--keep-tag", "x"], [*base, "--keep-tag", ""],
                    [*base, "--keep-tag", "--dry-run"], ["snapshots", repo, "--keep-tag", "x"]):
        expect("misplaced tag", program(*invalid).returncode, 2)
    plain = program(*base, "--dry-run")
    planned = {line.split()[3].decode() for line in plain.stdout.splitlines() if line.startswith(b"would be removed: ")}
    expect("base plan", planned, {tagged[:8], other[:8]})
    for flags in (["--dry-run"], []):
        run = program(*args, *flags)
        expect("still a loss hold", run.returncode, 1)
        expect("held tags", {line.split()[-1].decode() for line in run.stdout.splitlines() if line.startswith(b"held by tag: ")},
               {tagged[:8], away[:8]})
        expect("no extra removal", names_in(folder), before if flags else {first, tagged, now, away})
        expect("a survivor shields the path", b"last in this group: " in run.stdout, False)
    print("tags subtract from the original plan even across hosts, ties and a loss hold")


def check_reviewed(parent):
    it = Forged(parent / "reviewed copy", PASSWORD)
    repo, item = it.folder, parent / "item"
    item.write_text("GOOD")
    expect("good", program("backup", repo, item).returncode, 0)
    first, = names_in(repo / "snapshots")
    item.write_text("OOPS")
    expect("replacement", program("backup", repo, item).returncode, 0)
    newest, = names_in(repo / "snapshots") - {first}
    args = ["forget", "--keep-last", "1", "--keep-tag", "reviewed", repo]
    restic(repo, "tag", "--add", "reviewed", first)
    reviewed, = names_in(repo / "snapshots") - {newest}
    expect("preview", program(*args, "--dry-run").returncode, 0)
    restic(repo, "tag", "--remove", "reviewed", reviewed)
    expect_refused("changed since preview", repo, "reviewed", *args)
    old, = names_in(repo / "snapshots") - {newest}
    restic(repo, "tag", "--add", "reviewed", old)
    held, = names_in(repo / "snapshots") - {newest}
    expect("normal hold", program(*args).returncode, 0)
    expect("original bytes", restic(repo, "dump", held, item), "GOOD")
    target = parent / "restored"
    expect("restore", program("restore", "--path", item, repo, held, target).returncode, 0)
    expect("held version", (target / "item").read_text(), "GOOD")
    expect("release hold", program("forget", "--keep-last", 1, repo).returncode, 0)
    expect("only OOPS remains", names_in(repo / "snapshots"), {newest})


def check_disappearing(parent):
    def snapshot(tree, **more):
        return it.snapshot(tree, program_version="rattlic 0.5.0", parent=FORGOTTEN, **more)

    for named in (True, False):
        it = Forged(parent / f"disappearing {named}", PASSWORD)
        full = it.blob("data", b"x")
        it.close_pack()
        def empty(name):
            return node(name, "file", content=[], size=0)
        files = [empty(name) for name in ["a b", "b", "c", "d", "e", "f", r"g\xfe", r"g\xff"]]
        tree = it.tree([*files, empty("same")])
        # Different trees force both visits even with the subtree cache.
        first = snapshot(it.tree(files), time="2020-01-01T00:00:00Z")
        newer = snapshot(tree, time="2020-01-02T00:00:00Z")
        snapshot(tree, hostname="elsewhere")
        snapshot(it.tree([empty("renamed"), node("same", "file", size=1, content=[full])]))
        it.index([*it.packs, it.close_pack()])
        args = [it.folder, newer, first] if named else ["--keep-last", 1, it.folder]
        listing = program("list", it.folder, newer)
        expected = [line.split(None, 3)[3] for line in listing.stdout.splitlines() if line.startswith(b"file ")][:-1]
        expect("distinct file names", len(set(expected)), 8)
        for flags, limit in [(["--dry-run"], 8), ([], 5)]:
            result = program("forget", *flags, *args)
            expect("normal deletion", result.returncode, 0)
            expect("one group loses eight names", result.stdout.count(b"disappearing: 8 files for /x on h"), 1)
            copies = [line.split(None, 5)[4:] for line in result.stdout.splitlines() if line.startswith(b"last in this group: ")]
            expect("last copy at each path", copies, [[newer[:8].encode(), path] for path in expected[:limit]])
    # The candidate kept for its bytes shields a name but cannot help the other one expire.
    it = Forged(parent / "spared", PASSWORD)
    data = it.blob("data", b"x")
    it.close_pack()
    shared = empty("shared")
    spared = snapshot(it.tree([shared, node("big", "file", size=1, content=[data])]), time="2020-01-01T00:00:00Z")
    removed = snapshot(it.tree([empty("gone"), shared]), time="2020-01-02T00:00:00Z")
    snapshot(it.tree([empty("other")]))
    it.index([*it.packs, it.close_pack()])
    run = program("forget", "--dry-run", "--keep-last", 1, it.folder)
    expect("one held", (run.returncode, spared.encode() in run.stdout), (1, True))
    expect("one path", [line.split()[4:] for line in run.stdout.splitlines() if line.startswith(b"last in this group: ")],
           [[removed[:8].encode(), b"/gone"]])
    print("both forms report disappearing paths even when every byte survives")


def check_relative_names(parent):
    def file(name, blobs=()):
        return node(name, "file", size=len(blobs), content=list(blobs))

    def under(path, *files):
        tree = it.tree(files)
        for name in reversed(path.split("/")):
            tree = it.tree([node(name, "dir", subtree=tree)])
        return tree

    for reverse in (False, True):
        it = Forged(parent / f"relative {reverse}", PASSWORD)
        paths = ["/home/ada/photos"]
        long, short = "home/ada/photos", "ada/photos"
        before, after = (long, short) if reverse else (short, long)
        old = it.snapshot(under(before, file("a"), file("b")), time="2020-01-01T00:00:00Z", paths=paths,
                          program_version="rattlic 0.5.0" if reverse else "restic 0.18.0")
        it.snapshot(under(after, file("a")), paths=paths, parent=FORGOTTEN,
                    program_version="restic 0.18.0" if reverse else "rattlic 0.5.0")
        it.index([it.close_pack()])
        for args in ([it.folder, old], ["--keep-last", 1, it.folder]):
            run = program("forget", "--dry-run", *args)
            expect("only b disappears", (run.returncode, b"disappearing: 1 file for" in run.stdout), (0, True))
            path = f"/{before}/b"
            expect("stored spelling", f"{old[:8]}  {path}\n".encode() in run.stdout, True)
        out = parent / f"back {reverse}"
        expect("restore the printed path", program("restore", "--path", path, it.folder, old, out).returncode, 0)
        expect("restored b", (out / "b").read_bytes(), b"")

    it = Forged(parent / "ambiguous", PASSWORD)
    for host, paths, tree in [("dot", ["/home/ada/photos"], it.tree([file("a")])),
                              ("same", ["/ada/photos", "/bob/photos"], under("photos", file("a")))]:
        old = it.snapshot(tree, paths=paths, hostname=host, time="2020-01-01T00:00:00Z")
        if it.blobs:
            it.index([it.close_pack()])
        run = program("forget", "--dry-run", it.folder, old)
        expect("uncertain names", (run.returncode, b"count unknown" in run.stdout,
               run.stdout.count(b"names differ in snapshot " + old[:8].encode())), (0, True, 1))

    # A change of contents at a relative name must still trip the original loss threshold.
    it = Forged(parent / "different bytes", PASSWORD)
    a, b = [it.blob("data", v) for v in (b"a", b"b")]
    it.close_pack()
    paths = ["/home/ada/photos"]
    old = it.snapshot(under("photos", file("a", [a])), paths=paths, time="2020-01-01T00:00:00Z")
    new = it.snapshot(under("home/ada/photos", file("a", [b])), paths=paths, program_version="rattlic 0.5.0", parent=FORGOTTEN)
    it.index([*it.packs, it.close_pack()])
    run = program("forget", "--keep-last", 1, it.folder)
    expect("a match only for the list", (run.returncode, names_in(it.folder / "snapshots")), (1, {old, new}))

    # A lone child can be indistinguishable from a relative source.
    it = Forged(parent / "dot with just a matching child", PASSWORD)
    old = it.snapshot(under("photos", file("a")), paths=paths, time="2020-01-01T00:00:00Z")
    it.snapshot(under("home/ada/photos", file("a")), paths=paths, program_version="rattlic 0.5.0", parent=FORGOTTEN)
    it.index([it.close_pack()])
    for args in ([it.folder, old], ["--keep-last", 1, it.folder]):
        run = program("forget", "--dry-run", *args)
        expect("conditional zero", (run.returncode, b"restic backup ." in run.stdout,
               b"disappearing: 0 files" in run.stdout), (0, True, True))

    # A backup of dot inside photos can itself contain a photos folder.
    it = Forged(parent / "dot with a matching child", PASSWORD)
    tree = it.tree([file("a"), node("photos", "dir", subtree=it.tree([file("a")]))])
    old = it.snapshot(tree, paths=["/home/ada/photos"], time="2020-01-01T00:00:00Z")
    it.snapshot(under("home/ada/photos", file("a")), paths=["/home/ada/photos"], program_version="rattlic 0.5.0", parent=FORGOTTEN)
    it.index([it.close_pack()])
    for args in ([it.folder, old], ["--keep-last", 1, it.folder]):
        run = program("forget", "--dry-run", *args)
        expect("a matching child cannot explain its sibling", (run.returncode, b"count unknown" in run.stdout,
               run.stdout.count(b"names differ in snapshot " + old[:8].encode())), (0, True, 1))


def check_missing_pack(parent):
    it = Forged(parent / "missing data", PASSWORD)
    ids = []
    for year in (2020, 2021):
        blob = it.blob("data", bytes([year % 10]))
        pack = it.close_pack()
        tree = it.tree([node("a", "file", content=[blob], size=1)])
        ids.append(it.snapshot(tree, paths=["/a"], time=f"{year}-01-01T00:00:00Z"))
        it.close_pack()
    index = it.folder / "index" / it.index(it.packs)
    repo = it.folder
    warning = b"check --read-data"
    expect("healthy names", warning in program("forget", "--dry-run", repo, ids[0]).stdout, False)
    path = it.pack_path(pack)
    saved = path.read_bytes()
    mode = path.stat().st_mode & 0o777
    path.chmod(0)
    try:
        if not os.access(path, os.R_OK):
            run = program("forget", "--keep-last", 1, repo)
            expect("unreadable data pack", (run.returncode, os.fsencode(path) in run.stderr), (2, True))
            expect("kept both snapshots", names_in(repo / "snapshots"), set(ids))
    finally:
        path.chmod(mode)
    path.write_bytes(saved[:pack["blobs"][0]["length"] - 1])
    expect_refused("cut data pack", repo, "shorter", "forget", "--keep-last", 1, repo)
    path.write_bytes(b"")
    for flags in (["--dry-run"], []):
        expect_refused("empty data pack", repo, "shorter", "forget", *flags, "--keep-last", 1, repo)
    path.unlink()
    path.mkdir()
    expect_refused("folder instead of data pack", repo, "regular file", "forget", "--keep-last", 1, repo)
    path.rmdir()
    for flags in (["--dry-run"], []):
        expect_refused("a missing data pack", repo, "restic repair index", "forget", *flags, "--keep-last", 1, repo)

    def warned(*flags):
        run = program("forget", *flags, repo, ids[0])
        expect("named status and one warning", (run.returncode, run.stdout.count(warning)), (0, 1))
        expect("damage before the list", b"damaged" in run.stdout.splitlines()[0] and warning in run.stdout.splitlines()[0], True)

    warned("--dry-run")
    index.unlink()
    # After an index repair the tree can still name an absent piece.
    repaired = it.folder / "index" / it.index([one for one in it.packs if one != pack])
    for flags in (["--dry-run"], []):
        expect_refused("damage in a newer snapshot", repo, f"in snapshot {ids[1]}", "forget", *flags, "--keep-last", 1, repo)
    warned("--dry-run")
    path.write_bytes(saved)
    repaired.write_bytes(b"bad index")
    warned("--dry-run")
    repaired.unlink()
    it.index(it.packs)
    path.unlink()
    warned()
    expect("only the named snapshot went", names_in(repo / "snapshots"), {ids[1]})


def check_group_label(parent):
    it = Forged(parent / "another group", PASSWORD)
    tree = it.tree([node("a", "file", content=[], size=0)])
    old = it.snapshot(tree, paths=["/a"], time="2020-01-01T00:00:00Z")
    it.snapshot(tree, paths=["/a", "/b"])
    it.index([it.close_pack()])
    run = program("forget", "--dry-run", it.folder, old)
    expect("only in this group", f"last in this group: {old[:8]}  /a\n".encode() in run.stdout, True)


def check_recover(parent):
    for count in (0, 1, 5, 7):
        it = Forged(parent / f"gone {count}", PASSWORD)
        old = it.snapshot(it.tree([node(str(i), "file", size=0, content=[]) for i in range(count)]), paths=["/"])
        it.index([it.close_pack()])
        for flags in (["--dry-run"], []):
            run = program("forget", *flags, it.folder, old)
            expect("removed", run.returncode, 0)
            real_loss = not flags and count > 0
            expect("recovery only after loss", run.stdout.count(b"restic recover -r "), int(real_loss))
            expect("how many hidden", b"and 2 more" in run.stdout, real_loss and count > 5)
        if count == 7:
            # Follow the two commands in the guide. Neither the old id nor the old path works now.
            guide = (pathlib.Path(__file__).resolve().parents[1] / "docs/commands.md").read_text()
            example = "    restic recover -r REPOSITORY\n    rattlic find REPOSITORY NAME"
            expect("recovery example", example in guide, True)
            restic(it.folder, "recover", "-r", it.folder)
            found = json.loads(restic(it.folder, "snapshots", "--json"))
            expect("recovery snapshot", len(found), 1)
            listing = program("list", it.folder, found[0]["id"])
            expect("all names recovered", sum(line.startswith(b"file ") for line in listing.stdout.splitlines()), count)
            result = program("find", it.folder, "6")
            path, = [line for line in result.stdout.decode().splitlines() if line.endswith("/6")]
            target = parent / "recovered"
            expect("use the new path", program("restore", "--path", path, it.folder, found[0]["id"], target).returncode, 0)
            expect("restored from recovery snapshot", (target / "6").read_bytes(), b"")


def check_quiet_groups(parent):
    it = Forged(parent / "quiet", PASSWORD)
    tree = it.tree([node("a", "file", size=0, content=[])])
    old = [it.snapshot(tree, hostname=h, paths=["/a"], time="2020-01-01T00:00:00Z") for h in "abc"]
    for host in "ab":
        it.snapshot(tree, hostname=host, paths=["/a"])
    it.index([it.close_pack()])
    for ids, wanted in [(old, b"disappearing: 1 file for /a on c"), (old[:2], b"disappearing: 0 files in all groups")]:
        run = program("forget", "--dry-run", it.folder, *ids)
        expect("one line", [line for line in run.stdout.splitlines() if line.startswith(b"disappearing: ")], [wanted])


def check_way_out(parent):
    """A pack is gone for good. What `forget` prints each night has to lead to a night when old snapshots go again."""
    source, repo = parent / "way out source", parent / "way out"
    source.mkdir()
    for number in range(5):
        (source / f"kept {number}").write_bytes(random.randbytes(1000))
    program("init", repo)

    def back_up(status=0):
        before = names_in(repo / "snapshots")
        run = program("backup", repo, source)
        expect("backup", (run.returncode, b"fault: " in run.stdout), (status, status == 1))
        return (names_in(repo / "snapshots") - before).pop()

    def lose_data_of(snapshot):
        file = json.loads(restic(repo, "ls", "--json", snapshot).splitlines()[-1])["path"]
        tree = json.loads(restic(repo, "cat", "tree", f"{snapshot}:{pathlib.Path(file).parent}"))
        needed = {blob for entry in tree["nodes"] for blob in entry["content"]}
        for name in names_in(repo / "index"):
            for pack in json.loads(restic(repo, "cat", "index", name))["packs"]:
                if needed & {blob["id"] for blob in pack["blobs"]}:
                    (repo / "data" / pack["id"][:2] / pack["id"]).unlink(missing_ok=True)

    def expire(expected):
        run = program("forget", "--keep-last", 1, repo)
        expect("expiry", (run.returncode, names_in(repo / "snapshots")), (0, expected))

    def refused(what, reason):
        expect_refused(what, repo, reason, "forget", "--keep-last", 1, repo)

    # All files are still in the source, so one more backup makes every snapshot whole again.
    lose_data_of(back_up())
    for _ in range(2):
        back_up(status=1)
        refused("each night", "restic repair index")
    restic(repo, "repair", "index")
    expire({back_up()})

    # A file that only an old snapshot has can't come back. That snapshot has to go by its id.
    (source / "only then").write_bytes(random.randbytes(1000))
    old = back_up()
    (source / "only then").unlink()
    lose_data_of(old)
    refused("gone for good", "restic repair index")
    restic(repo, "repair", "index")
    back_up()
    latest = back_up()
    refused("the snapshot that can't be whole is named", f"in snapshot {old}")
    refused("and how it goes", "`rattlic forget REPOSITORY ID`")
    expect("named removal", program("forget", repo, old).returncode, 0)
    expire({latest})
    expect("prune", program("prune", repo).returncode, 0)
    expect("nothing is missing", program("check", "--read-data", repo).returncode, 0)
    restic(repo, "check", "--read-data")
    restic(repo, "forget", "--keep-last", "1")
    print("what a refused expiry prints leads to one that works")


def check_advice(parent):
    it = Forged(parent / "repair", PASSWORD)
    it.finish(it.tree([]))
    index, = (it.folder / "index").iterdir()
    pack = it.pack_path(it.packs[0])
    for file, advice in [(index, "restic repair index"), (pack, "restic repair packs " + pack.name)]:
        saved = file.read_bytes()
        file.write_bytes(bytes(len(saved)))
        for flags in ([], ["--dry-run"]):
            expect_refused("repair advice", it.folder, advice, "forget", *flags, "--keep-last", 1, it.folder)
        file.write_bytes(saved)


def check_unreadable(parent):
    it = Forged(parent / "unreadable", PASSWORD)
    empty = it.tree([])
    it.snapshot(empty, program_version="rattlic 0.5.0")
    old = it.snapshot(empty, program_version="rattlic 0.5.0", time="2000-01-01T00:00:00Z")
    broken = it.snapshot(it.tree([node("bad", "dir", subtree="1" * 64)]), hostname="z")
    it.index([it.close_pack()])
    for trial in (["--dry-run"], []):
        expect_refused("a missing listing in another group", it.folder, "folder listing", "forget", *trial, "--keep-last", 1, it.folder)
    unfinished = it.folder / "snapshots" / (old + "-tmp-12345")
    unfinished.touch()
    trial = program("forget", "--dry-run", it.folder, old)
    expect("unrelated broken tree", (trial.returncode, b"count unknown" in trial.stdout), (0, False))
    expect_refused("an unfinished copy", it.folder, "-tmp-12345", "forget", "--keep-last", 1, it.folder)
    run = program("forget", it.folder, broken, old)
    expect("naming still works", run.returncode, 0)
    expect("partial list", b"count unknown" in run.stdout and b"unreadable listing in " + broken[:8].encode() in run.stdout, True)
    print("a missing listing stops every automatic removal")


def check_history(parent):
    """Compare the live ids after each save and removal, also across ties and changes of count."""
    it = Forged(parent / "history", PASSWORD)
    pieces = {size: it.blob("data", bytes(size)) for size in [1, 2, 3, 9]}
    it.index([it.close_pack()])
    live = {}
    parents = {}

    def save():
        host = random.choice(["here", "here", "away"])
        year = random.choice([*range(2000, 2020), 2099])
        marked = random.randrange(4) == 0
        files = {name: random.choice([0, *pieces]) for name in "abcdef" if random.randrange(2)}
        nodes = [node(name, "file", content=[pieces[size]] if size else [], size=size) for name, size in files.items()]
        tree = it.tree(nodes)
        it.index([it.close_pack()])
        previous = random.choice([None, *[id for id, (h, *_) in live.items() if h == host]])
        name = it.snapshot(tree, parent=previous, time=f"{year}-01-01T00:00:00Z", hostname=host, tags=["incomplete"] if marked else None)
        live[name] = (host, year, marked, files)
        parents[name] = previous

    def expire(count):
        old = set()
        for name, (host, year, _, _) in live.items():
            previous = parents[name]
            start = max(year, live[previous][1]) if previous in live and live[previous][1] < 2099 else year
            later = sum(h == host and start < y < 2099 and not marked for h, y, marked, _ in live.values())
            if later >= count:
                old.add(name)
        # While the last one of a host is marked, none of them goes.
        last = {host: name for _, name, host in sorted((year, name, host) for name, (host, year, _, _) in live.items() if year < 2099)}
        old = {name for name in old if not live[last[live[name][0]]][2]}
        held = {name for name, (_, year, _, _) in live.items() if year == 2099}
        # No writer in this model records a gap check. Track the latest
        # occurrence independently of the program's tree cache.
        latest = {(live[key][0], path): key
                  for key in sorted(old, key=lambda k: (live[k][1], k)) for path in live[key][3]}
        for name in old:
            host, _, _, files = live[name]
            others = [f for other, (h, y, marked, f) in live.items() if h == host and other not in old and y < 2099 and not marked]
            missing = shorter = 0
            for path, size in files.items():
                if any(size in f.values() for f in others):
                    continue
                copies = [f[path] for f in others if path in f]
                if not copies and latest[host, path] == name:
                    held.add(name)
                missing += not copies
                shorter += max(0, size - max(copies, default=0))
            if missing and 2 * missing >= len(files) or shorter and 2 * shorter >= sum(files.values()):
                held.add(name)
        gone = old - held
        retention(it.folder, count, gone, sorted(held, key=lambda name: (live[name][1], name)))
        for name in gone:
            del live[name]

    deadline = time.monotonic() + 60
    events = 0
    while time.monotonic() < deadline:
        choice = random.random()
        if len(live) < 2 or choice < 0.55:
            save()
        elif choice < 0.7:
            name = random.choice(list(live))
            expect("by id", program("forget", it.folder, name).returncode, 0)
            del live[name]
        else:
            expire(random.randint(1, 3))
        expect("live snapshots", names_in(it.folder / "snapshots"), set(live))
        events += 1
    print(f"{events} saves, expiries and named removals agreed with the model in one minute")


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 2 else random.randrange(1 << 32)
    print("seed", seed)
    random.seed(seed)
    with tempfile.TemporaryDirectory() as folder:
        parent = pathlib.Path(folder)
        check_counting(parent)
        check_stalled(parent)
        check_clock(parent)
        check_uncounted_cover(parent)
        check_copied(parent)
        check_origins(parent)
        check_parent(parent)
        check_partial(parent)
        check_selection(parent)
        check_deletions(parent)
        check_truncated(parent)
        check_shrinking(parent)
        check_losses(parent)
        check_reports(parent)
        check_exact_ids(parent)
        check_holds(parent)
        check_reviewed(parent)
        check_disappearing(parent)
        check_relative_names(parent)
        check_missing_pack(parent)
        check_way_out(parent)
        check_group_label(parent)
        check_recover(parent)
        check_quiet_groups(parent)
        check_advice(parent)
        check_unreadable(parent)
        check_keep_last(parent)
        check_moments(parent)
        check_forget(parent)
        check_history(parent)


main()
