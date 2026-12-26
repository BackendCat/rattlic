"""`forget` and `prune`: what goes, what stays, and what they refuse.

Usage: tests/removing.py [SEED] PROGRAM. It needs about 100 MB in TMPDIR.
"""

import datetime
import json
import pathlib
import random
import shlex
import sys
import tempfile
import time

from forge import Forged, node
from helpers import PASSWORD, contents, expect, expect_same, program, restic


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
    for arguments in (["forget", folder], ["forget", "--keep-last", 1, folder, ids[0]], ["snapshots", "--keep-last", 1, folder],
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


def check_missing_pack(parent):
    it = Forged(parent / "missing data", PASSWORD)
    repo = it.folder
    ids = []
    for year in (2020, 2021):
        blob = it.blob("data", bytes([year % 10]))
        pack = it.close_pack()
        tree = it.tree([node("a", "file", content=[blob], size=1)])
        ids.append(it.snapshot(tree, paths=["/a"], time=f"{year}-01-01T00:00:00Z"))
        it.close_pack()
    it.index(it.packs)
    path = it.pack_path(pack)
    saved = path.read_bytes()
    path.unlink()
    # The older snapshot is the only whole one.
    for flags in (["--dry-run"], []):
        expect_refused("a missing data pack", repo, "restic repair index", "forget", *flags, "--keep-last", 1, repo)
    path.write_bytes(saved)
    expect("the pack is back", program("forget", "--keep-last", 1, repo).returncode, 0)
    expect("expiry goes on", names_in(repo / "snapshots"), {ids[1]})
    print("a missing pack stops expiry until it is back")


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


def check_unreadable(parent):
    it = Forged(parent / "unreadable", PASSWORD)
    empty = it.tree([])
    it.snapshot(empty)
    old = it.snapshot(empty, time="2000-01-01T00:00:00Z")
    broken = it.snapshot(it.tree([node("bad", "dir", subtree="1" * 64)]), hostname="z")
    it.index([it.close_pack()])
    for trial in (["--dry-run"], []):
        expect_refused("a missing listing in another group", it.folder, "folder listing", "forget", *trial, "--keep-last", 1, it.folder)
    unfinished = it.folder / "snapshots" / (old + "-tmp-12345")
    unfinished.touch()
    expect_refused("an unfinished copy", it.folder, "-tmp-12345", "forget", "--keep-last", 1, it.folder)
    expect("naming still works", program("forget", it.folder, broken, old).returncode, 0)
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
        for name in old:
            host, _, _, files = live[name]
            others = [f for other, (h, _, _, f) in live.items() if h == host and other not in old]
            missing = shorter = 0
            for path, size in files.items():
                if any(size in f.values() for f in others):
                    continue
                copies = [f[path] for f in others if path in f]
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
        check_parent(parent)
        check_partial(parent)
        check_selection(parent)
        check_deletions(parent)
        check_truncated(parent)
        check_shrinking(parent)
        check_losses(parent)
        check_missing_pack(parent)
        check_way_out(parent)
        check_unreadable(parent)
        check_keep_last(parent)
        check_moments(parent)
        check_forget(parent)
        check_history(parent)


main()
