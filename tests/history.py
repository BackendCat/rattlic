"""Five successive backups and what each can replace. Usage: tests/history.py PROGRAM"""

import json
import os
import pathlib
import shutil
import shlex
import socket
import subprocess
import tempfile

from forge import Forged, node, seal, unseal, write_named
from helpers import PASSWORD, PROGRAM, expect, program, restic
from watched import path_of, watched

GETDENTS64 = 217


def missing_history(parent, hide):
    repo, first, second = parent / "r", parent / "main", parent / "disk"
    Forged(repo, PASSWORD)
    first.mkdir()
    second.mkdir()
    for i in range(5):
        (first / str(i)).write_bytes(bytes([i]) * 1024)
    lost = second / "only"
    lost.write_text("only here")
    expect("first backup", program("backup", repo, first, second).returncode, 0)
    good, = (repo / "snapshots").iterdir()
    lost.unlink()
    aside = parent / "aside"
    reads = 0

    def omit(pid, fd, *_):
        nonlocal reads
        if path_of(pid, fd) == str(good.parent):
            reads += 1
            if reads == 2 * hide - 1:
                good.rename(aside)
            if reads == 2 * hide + 1:
                aside.rename(good)

    result = watched([PROGRAM, "backup", repo, first, second], GETDENTS64, omit, PASSWORD.encode())
    if aside.exists():
        aside.rename(good)
    expect("both listings ran", reads, 4)
    if hide == 1:
        # An addition is possible with a shared lock. The comparison saw the earlier file.
        expect("gap", (result.returncode, b"incomplete:" in result.stdout), (1, True))
    else:
        expect("missing history", (result.returncode, b"listed twice" in result.stderr), (2, True))
        expect("no snapshot", list(good.parent.iterdir()), [good])
    expect("lock released", list((repo / "locks").iterdir()), [])
    expect("still marked", program("backup", repo, first, second).returncode, 1)
    expect("expiry", program("forget", "--keep-last", 1, repo).returncode, 0)
    expect("prune", program("prune", repo).returncode, 0)
    expect("recoverable", restic(repo, "dump", good.name, lost), "only here")
    print(f"omitting a snapshot in backup listing {hide} cannot release the last copy")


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


def emptied(parent):
    source, repository = parent / "kept", parent / "emptied"
    source.write_text("first")
    Forged(repository, PASSWORD)
    warning = b"there are packs, but no snapshot to restore."
    expect("nothing saved yet", warning in program("check", repository).stdout, False)
    save(repository, source)
    expect("a snapshot", warning in program("check", repository).stdout, False)

    for snapshot in (repository / "snapshots").iterdir():
        snapshot.unlink()

    check = program("check", repository)
    expect("told by check", (check.returncode, warning in check.stdout), (0, True))
    for night, told in enumerate((True, False)):
        run = program("backup", repository, source)
        expect(f"told by backup {night}", (run.returncode, b"there were packs, but no snapshot." in run.stdout), (0, told))
    print("check and backup tell of packs that no snapshot uses")


def parent_of(repository, name):
    return json.loads(unseal((repository / "snapshots" / name).read_bytes())).get("parent")


def clock(parent):
    repository, source = parent / "clock", parent / "source"
    source.mkdir()
    made = Forged(repository, PASSWORD)
    tree = made.tree([])
    made.index([made.close_pack()])
    later = "2100-01-01T00:00:00Z"
    made.snapshot(tree, paths=[str(source)], time=later, hostname="another host")
    made.snapshot(tree, paths=["/other"], time=later, hostname=socket.gethostname())
    first, _ = save(repository, source)
    expect("other groups", parent_of(repository, first), None)

    future = made.snapshot(tree, paths=[str(source)], time=later, hostname=socket.gethostname())
    for night in range(5):
        saved, lines = save(repository, source, status=1)
        expect(f"clock on night {night}", (future.encode() in lines, parent_of(repository, saved)), (True, future))
    expect("all saved", len(list((repository / "snapshots").iterdir())), 9)

    (repository / "snapshots" / future).unlink()
    expect("clock in order", program("backup", repository, source).returncode, 0)
    print("a clock warning lasts only while the group has a later snapshot")


def rollback(parent):
    repository, source = parent / "rollback", parent / "backdated"
    source.mkdir()
    made = Forged(repository, PASSWORD)
    file = source / "new"
    file.write_text("only on the second night")
    before = made.tree([])
    later = made.tree([node(file.name, "file", content=[])])
    for name in reversed(source.parts[1:]):
        before = made.tree([node(name, "dir", subtree=before)])
        later = made.tree([node(name, "dir", subtree=later)])
    made.index([made.close_pack()])
    group = dict(hostname=socket.gethostname(), paths=[str(source)], program_version="rattlic 0.5.0")
    first = made.snapshot(before, time="2001-01-02T00:00:00Z", **group)
    second = made.snapshot(later, time="2001-01-01T00:00:00Z", parent=first, **group)
    file.chmod(0)
    for night in range(5):
        marked, lines = save(repository, source, status=1, marked=True)
        expect(f"backdated copy on night {night}", second.encode() in lines, True)
    save(repository, source, status=1, accept=marked)
    for night in range(5):
        save(repository, source, status=1)
    file.chmod(0o600)
    print("a backdated parent protects a new file until the loss is accepted")


def overlap(parent):
    repository, source = parent / "overlap", parent / "together"
    source.mkdir()
    Forged(repository, PASSWORD)
    runs = []

    def during_walk(process, descriptor, *_):
        if not runs and path_of(process, descriptor) == str(source):
            runs.append(program("backup", repository, source).returncode)

    run = watched([PROGRAM, "backup", repository, source], GETDENTS64, during_walk, PASSWORD.encode())
    expect("both saw a clock in order", [*runs, run.returncode], [0, 0])
    expect("neither had a parent", [parent_of(repository, p.name) for p in (repository / "snapshots").iterdir()], [None, None])
    print("one backup can finish while the other reads")


def moves(parent):
    repository, source = parent / "moves", parent / "moving"
    child = source / "child"
    child.mkdir(parents=True)
    Forged(repository, PASSWORD)
    (child / "keep").write_text("never moved")
    for night in range(5):
        def move(process, descriptor, *_):
            if path_of(process, descriptor) == str(child):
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
            if path_of(process, descriptor) == str(middle) and (last / "traveller").exists():
                (last / "traveller").rename(first / "traveller")

        run = watched([PROGRAM, "backup", repository, source], GETDENTS64, move, PASSWORD.encode())
        expect(f"moved into a folder already closed on night {night}", (run.returncode, run.stdout.count(b"1 folder changed")), (0, 1))
        expect("neither listing had the file", b"traveller" in program("list", repository, "latest").stdout, False)
        (first / "traveller").unlink()
    print("a move across a finished and a pending folder gives one warning")


def save(repository, source, status=0, marked=False, accept=None):
    options = ["--accept-missing", accept] if accept else []
    run = program("backup", *options, repository, source)
    return check_save(repository, source, run, status, marked)


def check_save(repository, source, run, status, marked):
    expect(f"backup of {source}: {run.stdout}", (run.returncode, run.stderr), (status, b""))
    prefix = run.stdout.split()[-1].decode()
    [file] = (repository / "snapshots").glob(prefix + "*")
    tags = json.loads(unseal(file.read_bytes())).get("tags", [])
    expect("stored mark", tags, ["incomplete"] if marked else [])
    return file.name, run.stdout


def empty_source(parent):
    repository, source = parent / "empty", parent / "my photos"
    source.mkdir()
    Forged(repository, PASSWORD)
    file = source / "image"
    file.write_text("original")
    first, _ = save(repository, source)
    file.unlink()
    last = first
    for night in range(5):
        current, lines = save(repository, source, status=1, marked=True)
        expect("marked parents count too", parent_of(repository, current), last)
        last = current
        for word in (first, str(source), "Bring back what is missing", f"rattlic backup --accept-missing {current} -- {repository} '{source}'"):
            expect(f"advice on night {night}", word.encode() in lines, True)

    listings = program("snapshots", repository)
    expect("all marks visible", listings.stdout.count(b"[incomplete]"), 5)
    for command, args, stream in (("list", [], "stderr"), ("restore", ["--path", source, parent / "rescued"], "stdout")):
        run = program(command, repository, "latest", *args)
        expect(f"{command} latest", (run.returncode, b"[incomplete]" in getattr(run, stream)), (0, True))

    file.write_text("back")
    save(repository, source)
    file.unlink()
    marked, _ = save(repository, source, status=1, marked=True)
    save(repository, source, accept=marked)
    save(repository, source)
    print("five empty saves name the original until recovery or acceptance")


def first_denial(parent):
    repo, source = parent / "initial", parent / "letters"
    blocked = source / "private"
    blocked.mkdir(parents=True)
    (blocked / "letter").write_text("saved later")
    (source / "other").touch()
    Forged(repo, PASSWORD)
    blocked.chmod(0)
    try:
        for _ in range(2):
            marked, lines = save(repo, source, status=1, marked=True)
            expect("no invented prior copy", b"no earlier unmarked snapshot" in lines and b"was in snapshot" not in lines, True)
            expect("visible in snapshots", b"[incomplete]" in program("snapshots", repo).stdout, True)
        expire(repo, 1, [], held=True)
        save(repo, source, accept=marked, status=1)
        save(repo, source, status=1)
    finally:
        blocked.chmod(0o700)
    saved, _ = save(repo, source)
    expect("letter after recovery", restic(repo, "dump", saved, blocked / "letter"), "saved later")
    print("first denied folder marked until approval or recovery")


def unreadable(parent):
    repository, source = parent / "rights", parent / "private"
    source.mkdir()
    Forged(repository, PASSWORD)
    file = source / "keep"
    file.write_text("kept")
    first, _ = save(repository, source)
    file.chmod(0)
    for night in range(5):
        marked, lines = save(repository, source, status=1, marked=True)
        expect(f"previous on night {night}", first.encode() in lines, True)
    save(repository, source, status=1, accept=marked)
    save(repository, source, status=1)
    for night in range(5):
        save(repository, file, status=1, marked=True)
    file.chmod(0o600)
    save(repository, file)
    file.chmod(0)
    marked, _ = save(repository, file, status=1, marked=True)
    save(repository, file, status=1, accept=marked)
    save(repository, file, status=1)
    file.chmod(0o600)
    print("an unreadable file marks before a baseline or after a readable predecessor")


def named_gaps(parent):
    repository, source, other = parent / "accept", parent / "private files", parent / "elsewhere"
    source.mkdir()
    other.mkdir()
    Forged(repository, PASSWORD)
    wrong, _ = save(repository, other)
    x, y = source / "x", source / "y"
    x.write_text("one")
    y.write_text("two")
    full, _ = save(repository, source)
    x.chmod(0)
    reviewed, _ = save(repository, source, status=1, marked=True)
    save(repository, source, status=1, marked=True, accept=full)
    _, lines = save(repository, source, status=1, marked=True, accept=wrong)
    expect("different group", b"nothing was accepted" in lines, True)
    accepted, _ = save(repository, source, status=1, accept=reviewed[:12])
    y.chmod(0)
    for night in range(10):
        _, lines = save(repository, source, status=1, marked=True, accept=reviewed)
        gaps = [line for line in lines.splitlines() if line.startswith(b"incomplete: ")]
        expect(f"new gap on night {night}", (len(gaps), b"/y" in gaps[0], accepted.encode() in gaps[0]), (1, True, True))
    expect("remove by id", program("forget", repository, reviewed).returncode, 0)
    _, lines = save(repository, source, status=1, marked=True, accept=reviewed)
    expect("no such id", b"nothing was accepted" in lines, True)
    x.chmod(0o600)
    y.chmod(0o600)
    save(repository, source)
    expect("bare switch", program("backup", "--accept-missing", repository, source).returncode, 2)
    print("acceptance covers only gaps in a named backup of this group")


def stale_approval(parent):
    repository, source = parent / "stale", parent / "changing"
    source.mkdir()
    Forged(repository, PASSWORD)
    original, added = source / "original", source / "added"
    original.write_text("saved")
    save(repository, source)
    original.chmod(0)
    reviewed, _ = save(repository, source, status=1, marked=True)
    save(repository, source, status=1, accept=reviewed)
    original.chmod(0o600)
    added.write_text("not born when reviewed")
    newest, lines = save(repository, source, accept=reviewed)
    expect("quiet when complete", b"no longer accepts" in lines, False)
    for file in (original, added):
        file.chmod(0)
        current, lines = save(repository, source, status=1, marked=True, accept=reviewed)
        expect("a new loss", (f"was in snapshot {newest}".encode() in lines, b"no longer accepts" in lines), (True, True))
        newest = current  # The marked backup still has the next file.
        file.chmod(0o600)
    print("a standing option cannot excuse the loss of a new or recovered file")


def rewritten(repository, name, **changes):
    """Writes a snapshot anew. A member that gets None goes."""
    old = repository / "snapshots" / name
    text = json.loads(unseal(old.read_bytes())) | changes
    old.unlink()
    return write_named(old.parent, seal(json.dumps({key: value for key, value in text.items() if value is not None}).encode()))


def versions(parent):
    repository, source = parent / "versions", parent / "small"
    source.mkdir()
    Forged(repository, PASSWORD)
    name, _ = save(repository, source)
    written = json.loads(unseal((repository / "snapshots" / name).read_bytes()))["program_version"]
    expect("the version in a snapshot", written, program("--version").stdout.decode().strip())
    print("a snapshot names the program and its version as `--version` does")


# What rattlic wrote up to 0.4, and what restic writes. Neither tells if something is lacking.
UNMARKING = ("rattlic", "restic 0.18.1", None)


def nights_without_marks(parent, name, version, good, bad, year=2020):
    """Snapshots as others write them. After the good ones, one file of ten can't be read any more."""
    repository, source = parent / f"{name} {version}", parent / f"source {name} {version}"
    source.mkdir()
    Forged(repository, PASSWORD)
    for number in range(10):
        (source / f"file {number}").write_text(str(number))
    file = source / "file 7"
    whole, _ = save(repository, source)
    whole = json.loads(unseal((repository / "snapshots" / whole).read_bytes()))
    file.chmod(0)
    lacking, _ = save(repository, source, status=1, marked=True)
    lacking = json.loads(unseal((repository / "snapshots" / lacking).read_bytes()))
    for snapshot in (repository / "snapshots").iterdir():
        snapshot.unlink()
    nights = []
    for night in range(good + bad):
        text = whole if night < good else lacking
        kept = {name: text[name] for name in ("tree", "paths", "hostname", "username")}
        said = {"program_version": version} if version else {}
        time = f"{year}-{1 + night // 28:02}-{1 + night % 28:02}T00:00:00Z"
        nights.append(write_named(repository / "snapshots", seal(json.dumps(kept | said | {"time": time}).encode())))
    return repository, source, file, nights


def expire(repository, count, gone, held=False):
    before = {path.name for path in (repository / "snapshots").iterdir()}
    run = program("forget", "--keep-last", count, repository)
    after = {path.name for path in (repository / "snapshots").iterdir()}
    expect(f"what goes: {run.stdout} {run.stderr}", (run.returncode, before - after), (0, set(gone)))
    expect("whether it says that marks hold it", b"none goes for " in run.stdout, held)
    return run.stdout


def first_night(parent):
    for version in UNMARKING:
        repository, source, file, nights = nights_without_marks(parent, "first", version, 5, 35)
        for night in range(3):
            marked, lines = save(repository, source, status=1, marked=True)
            expect("the newest that has it", b"was in snapshot " + nights[4].encode() in lines, True)
            expire(repository, 3, [], held=True)
        accepted, _ = save(repository, source, status=1, accept=marked)
        later, _ = save(repository, source, status=1)
        expire(repository, 3, nights[:39])
        file.chmod(0o600)
        save(repository, source)
        file.chmod(0)
        save(repository, source, status=1, marked=True)
        file.chmod(0o600)
    print("the first backup finds what 35 nights without marks lacked, and nothing goes until that is accepted")


def vouching(parent):
    """A snapshot of ours vouches for those that are older, and for nothing else."""
    for version in UNMARKING:
        repository, source, file, nights = nights_without_marks(parent, "judged", version, 5, 0)
        file.unlink()  # on purpose
        first, _ = save(repository, source)
        file.write_text("another")
        file.chmod(0)
        save(repository, source, status=1)
        file.unlink()

        # On its first night the clock was set back, so it was compared with nothing.
        repository, source, file, nights = nights_without_marks(parent, "clock", version, 5, 5, year=2100)
        first, lines = save(repository, source, status=1, marked=True)
        expect("a clock set back", b"the clock looks wrong" in lines, True)
        nights = [rewritten(repository, name, time=f"2020-01-{day:02}T00:00:00Z") for day, name in enumerate(nights, 1)]
        rewritten(repository, first, time="2001-01-01T00:00:00Z", parent=nights[-1])
        for night in range(2):
            _, lines = save(repository, source, status=1, marked=True)
            expect("the newest that has it", b"was in snapshot " + nights[4].encode() in lines, True)
        file.chmod(0o600)

        # Ours was tried once, and then the others went on. The first of them has a file that is new.
        repository, source, file, nights = nights_without_marks(parent, "tried", version, 1, 9)
        file.unlink()
        first, _ = save(repository, source)
        rewritten(repository, first, time="2001-01-01T00:00:00Z")
        file.write_text("as in the first of them")
        file.chmod(0)
        _, lines = save(repository, source, status=1, marked=True)
        expect("the one that has it", b"was in snapshot " + nights[0].encode() in lines, True)
        file.chmod(0o600)

    repository, source = parent / "beside restic", parent / "deleting"
    source.mkdir()
    Forged(repository, PASSWORD)
    for name in ("one", "two"):
        (source / name).write_text(name)
    save(repository, source)
    restic(repository, "backup", source)
    (source / "one").unlink()
    restic(repository, "backup", source)
    save(repository, source)
    print("a snapshot of ours vouches only for older ones, and what was deleted on purpose marks nothing")


def older_last(parent):
    """`forget` looks at all hosts and paths, and a backup is compared only with those of its own."""
    for version in UNMARKING:
        repository, docs, _, nights = nights_without_marks(parent, "docs", version, 5, 35)
        is_older = version == "rattlic"
        others = [rewritten(repository, name, hostname="another computer") for name in nights[:20]]
        nights = nights[20:]
        for options in (["--dry-run"], []) if is_older else ():
            # Before the first backup of ours.
            run = program("forget", *options, "--keep-last", 3, repository)
            expect(f"what goes with {options}", (run.returncode, len(list((repository / "snapshots").iterdir()))), (0, 40))
            commands = {tuple(shlex.split(line)) for line in run.stdout.decode().splitlines() if line.startswith("    ")}
            expect("the command", commands, {("rattlic", "backup", "--", str(repository), str(docs))})
            expect("for each of them", (run.stdout.count(b"none goes for "), run.stdout.count(b"if that computer is gone")), (2, 2))

        # Now the folder around it is saved, which makes a group of its own.
        home = parent / f"home {version}"
        home.mkdir()
        docs.rename(home / "docs")
        reviewed, _ = save(repository, home, status=1, marked=True)
        ours = [reviewed, save(repository, home, status=1, accept=reviewed)[0]]
        ours.extend(save(repository, home, status=1)[0] for _ in range(2))
        run = program("forget", "--keep-last", 3, repository)
        left = {path.name for path in (repository / "snapshots").iterdir()}
        # Only the other host has a copy of file 7. Its fifth night is
        # the newest one with the missing file, even with no writer name.
        expected = {*others, *nights} if is_older else {others[4], *others[17:], *nights[17:]}
        expect(f"what stays: {run.stdout}", left, expected | set(ours[1:]))
        expect("last copy", run.returncode, 0 if is_older else 1)
        expect("why", run.stdout.count(b"none goes for "), 2 if is_older else 0)
        expect("by id", program("forget", repository, others[-1]).returncode, 0)
    print("nothing goes while rattlic 0.4 or older made the last snapshot of a host and its paths")


def unreviewed_gap(parent):
    repo, disk = parent / "unchecked", parent / "disk"
    disk.mkdir()
    Forged(repo, PASSWORD)
    photo = disk / "photo"
    photo.write_text("only on an older snapshot")
    full, _ = save(repo, disk)
    # 0.4 wrote "rattlic". A tag added later cannot make it a review.
    full = rewritten(repo, full, program_version="rattlic", tags=["incomplete"])
    photo.unlink()
    empty, _ = save(repo, disk, status=1, marked=True)
    empty = rewritten(repo, empty, program_version="rattlic", tags=None)
    reviewed, lines = save(repo, disk, status=1, marked=True, accept=empty)
    for phrase in ("nothing was accepted", "command below", f"in snapshot {full}", f"--accept-missing {reviewed}"):
        expect("an old snapshot can show a loss but cannot approve one", phrase.encode() in lines, True)
    save(repo, disk, accept=reviewed)
    save(repo, disk)
    print("even a tagged older snapshot can have the only copy of a file")


def disk_on_a_marked_night(parent):
    repo, home, usb = parent / "copies", parent / "home", parent / "usb"
    home.mkdir()
    usb.mkdir()
    Forged(repo, PASSWORD)
    for i in range(10):
        (home / f"home{i}").write_text(f"home{i}")
    expect("start without the disk", program("backup", repo, home, usb).returncode, 0)

    photo = usb / "photo"
    photo.write_text("only copy")
    file = home / "home7"
    file.chmod(0)
    second, lines = check_save(repo, home, program("backup", repo, home, usb), 1, True)
    expect("unreadable at home", f"incomplete: {file} ".encode() in lines, True)

    file.chmod(0o600)
    photo.unlink()
    third, lines = check_save(repo, usb, program("backup", repo, home, usb), 1, True)
    expect("where to recover the disk", f"incomplete: {usb} is empty, and had something in it in snapshot {second}".encode() in lines, True)
    expire(repo, 1, [], held=True)
    expect("accept the disk", program("backup", "--accept-missing", third, repo, home, usb).returncode, 0)
    expect("still accepted", program("backup", repo, home, usb).returncode, 0)
    print("a disk first saved on a marked night stays until its absence is accepted")


def one_bad_night(parent):
    repository, source = parent / "one bad night", parent / "nightly"
    source.mkdir()
    Forged(repository, PASSWORD)
    file = source / "keep"
    file.write_text("kept")
    good = [save(repository, source)[0] for _ in range(5)]
    file.chmod(0)
    save(repository, source, status=1, marked=True)
    lines = expire(repository, 3, [], held=True)
    command = next(line for line in lines.decode().splitlines() if line.startswith("    "))
    expect("review the gaps first", shlex.split(command), ["rattlic", "backup", "--", str(repository), str(source)])
    file.chmod(0o600)
    save(repository, source)
    expire(repository, 3, good[:3])
    print("a marked night holds the expiry for that night only")


def restic_in_between(parent):
    repository, source = parent / "in between", parent / "taking turns"
    source.mkdir()
    Forged(repository, PASSWORD)
    for number in range(5):
        (source / f"file {number}").write_text(str(number))
    good, _ = save(repository, source)
    (source / "file 3").chmod(0)
    for night in range(3):
        try:
            restic(repository, "backup", source)
        except subprocess.CalledProcessError as error:
            expect("restic leaves it out and no mark", error.returncode, 3)
    for night in range(3):
        _, lines = save(repository, source, status=1, marked=True)
        expect("the one that has it", b"was in snapshot " + good.encode() in lines, True)
        expire(repository, 3, [], held=True)
    (source / "file 3").chmod(0o600)
    print("a marked backup holds the snapshot that it names, although partial ones by restic count")


def many_gaps(parent):
    for name, folders in (("one folder", False), ("many folders", True)):
        repository, source = parent / f"gaps in {name}", parent / "deep" / name
        source.mkdir(parents=True)
        Forged(repository, PASSWORD)
        files = [source / f"{number:04}" / "file" if folders else source / f"{number:04}" for number in range(5000)]
        for file in files:
            file.parent.mkdir(exist_ok=True)
            file.write_bytes(b"")
        save(repository, source)
        for file in files:
            file.chmod(0)
        # The program has a minute. Looking up each file from the top takes several.
        _, lines = save(repository, source, status=1, marked=True)
        expect("all gaps name the earlier snapshot", lines.count(b" is not saved, and was in snapshot "), len(files))
    print("5000 unreadable files, in one folder or each in its own, are compared at once")


def unreadable_listing(parent):
    for version in ("restic 0.18.1", "rattlic 0.5.0"):
        repository, source = parent / f"damaged {version}", parent / f"trees {version}"
        (source / "below").mkdir(parents=True)
        file = source / "below" / "keep"
        file.write_text("present")
        file.chmod(0)
        made = Forged(repository, PASSWORD)
        broken = "a" * 64
        old = made.snapshot(broken, hostname=socket.gethostname(), paths=[str(source)], program_version=version)
        for night in range(5):
            _, lines = save(repository, source, status=1, marked=True)
            expect(f"old listing on night {night}", all(word in lines for word in [b"fault:", old.encode(), broken.encode()]), True)
            expect("told once", lines.count(b"fault:"), 1)
        file.chmod(0o600)
        save(repository, source)
    print("a needed listing that cannot be read marks and gives a fault")


def relative(parent):
    repository, source = parent / "relative", parent / "photos"
    source.mkdir()
    Forged(repository, PASSWORD)
    (source / "one").write_text("one")
    restic(repository, "backup", source.name, cwd=parent)
    (source / "one").unlink()
    for night in range(5):
        marked, lines = save(repository, source, status=1, marked=True)
        expect("different root", b"nobody can say" in lines, True)
    save(repository, source, accept=marked)
    save(repository, source)
    print("a relative root cannot explain away an empty source")


def lost_and_found(parent):
    unshare = ["unshare", "-Urm"]
    if not shutil.which("unshare") or subprocess.run([*unshare, "true"], capture_output=True).returncode:
        print("skipped lost+found: unshare -Urm unavailable")
        return
    repository, source = parent / "recovery", parent / "volume"
    source.mkdir()
    Forged(repository, PASSWORD)
    night = """
        mount -t tmpfs none "$1"
        echo saved > "$1/file"
        mkdir "$1/lost+found"
        case "$4" in
            closed) chmod 000 "$1/lost+found" ;;
            full) echo recovered > "$1/lost+found/file" ;;
            nested) mkdir -p "$1/dir/lost+found"; chmod 000 "$1/dir/lost+found" ;;
        esac
        test -x "$2"
        exec setpriv --bounding-set=-dac_override,-dac_read_search "${2:?}" backup "$3" "$1"
    """

    def save_volume(mode, status, marked=False):
        command = [*unshare, "sh", "-ec", night, "sh", source, PROGRAM, repository, mode]
        run = subprocess.run(command, input=PASSWORD.encode(), env={"PATH": os.environ["PATH"]}, capture_output=True, timeout=60)
        _, lines = check_save(repository, source, run, status, marked)
        quiet = mode == "closed" and status == 0
        expect("recovery notice", b"left out:" in lines and b"fsck" in lines and b"root" in lines, quiet)
        expect("unreadable", b"missing:" in lines, status == 1)
        return lines

    for _ in range(3):
        save_volume("closed", 0)
    stray = repository / "snapshots" / ".DS_Store"
    stray.write_bytes(b"unknown")
    lines = save_volume("closed", 1, True)
    expect("stray snapshot name and advice", b".DS_Store" in lines and b"move it away" in lines, True)
    stray.unlink()
    save_volume("empty", 0)
    save_volume("closed", 1, True)
    save_volume("full", 0)
    save_volume("closed", 1, True)
    save_volume("nested", 1)
    print("lost+found: three nights, uncertain history, empty, recovered files and an ordinary folder")


def devices(parent):
    repository, source = parent / "devices", parent / "mounted"
    source.mkdir()
    made = Forged(repository, PASSWORD)
    content = made.tree([node("one", "file", content=[])])
    entries = []
    for name, device in (("volume", 8), ("ordinary", 7), ("empty", 9)):
        (source / name).mkdir()
        tree = made.tree([]) if name == "empty" else content
        entries.append(node(name, "dir", subtree=tree, device_id=device))
    tree = made.tree(entries)
    for name in reversed(source.parts[1:]):
        tree = made.tree([node(name, "dir", subtree=tree, device_id=7)])
    made.index([made.close_pack()])
    made.snapshot(tree, hostname=socket.gethostname(), paths=[str(source)])
    for night in range(5):
        marked, lines = save(repository, source, status=1, marked=True)
        expect("only the volume lost contents", [name in lines for name in (b"/volume", b"/ordinary", b"/empty ")], [True, False, False])
    save(repository, source, accept=marked)
    save(repository, source)
    print("a device boundary matters even below a requested folder")


def root_devices(parent):
    unshare = ["unshare", "-Urm"]
    if not shutil.which("unshare") or subprocess.run([*unshare, "true"], capture_output=True).returncode:
        print("skipped disks under / and /mnt: unshare -Urm unavailable")
        return

    root = parent / "root"
    disks = ["photos", "mnt/photos"]
    for name in ["proc", *disks]:
        (root / name).mkdir(parents=True)
    Forged(root / "repo", PASSWORD)
    shutil.copy(PROGRAM, root / "rattlic")
    # Each night starts with empty mount points in a new namespace.
    night = """
        cd "$1"
        shift
        mount --rbind /proc proc
        for disk in "$@"; do
            mount -t tmpfs none "$disk"
            echo saved > "$disk/file"
        done
        exec chroot . /rattlic backup /repo /
    """

    def backup(missing):
        mounted = [disk for disk in disks if disk != missing]
        command = [*unshare, "sh", "-ec", night, "sh", root, *mounted]
        run = subprocess.run(command, input=PASSWORD.encode(), env={"PATH": os.environ["PATH"]}, capture_output=True, timeout=60)
        check_save(root / "repo", "/", run, 1 if missing else 0, missing is not None)
        return [line.split()[1] for line in run.stdout.splitlines() if line.startswith(b"incomplete: ")]

    for missing in (None, disks[0], None, disks[1], None):
        expect("only the unmounted disk", backup(missing), [f"/{missing}".encode()] if missing else [])
    print("a disk under / or /mnt marks the backup only while it is missing")

    caches = [root / f"cache{number}" for number in range(12)]
    for cache in caches:
        cache.mkdir()
        (cache / "file").write_text("temporary")
    backup(None)
    for cache in caches:
        (cache / "file").unlink()
    gaps = backup("mnt/photos")
    expect("the unmounted disk is named", b"/mnt/photos" in gaps, True)
    wanted = [b"/mnt/photos"] + [f"/{cache.name}".encode() for cache in caches]
    expect("every gap before acceptance", sorted(gaps), sorted(wanted))
    print("twelve emptied folders under / cannot hide an unmounted disk")


def tags(parent):
    repository, source = parent / "tags", parent / "tagged"
    source.mkdir()
    Forged(repository, PASSWORD)
    file = source / "keep"
    file.write_text("one")
    original, _ = save(repository, source)
    file.unlink()
    marked, _ = save(repository, source, status=1, marked=True)
    expect("visible tag", "incomplete" in restic(repository, "snapshots"), True)

    [group] = json.loads(restic(repository, "forget", "--keep-last", "1", "--dry-run", "--json"))
    expect("restic counts both together", (group["keep"][0]["id"], group["remove"][0]["id"]), (marked, original))
    restic(repository, "backup", source)
    latest = json.loads(restic(repository, "snapshots", "--json"))[-1]
    expect("parent but no inherited tag", (latest["parent"], latest.get("tags")), (marked, None))

    # An unmarked partial tree from another writer cannot hide what we once saved.
    again, lines = save(repository, source, status=1, marked=True)
    expect("parent and comparison differ", (parent_of(repository, again), original.encode() in lines), (latest["id"], True))
    file.write_text("two")
    save(repository, source)
    file.unlink()
    marked, _ = save(repository, source, status=1, marked=True)
    restic(repository, "tag", "--remove", "incomplete", marked)
    latest = json.loads(restic(repository, "snapshots", "--json"))[-1]
    expect("tag removal rewrites the id", (latest["id"] != marked, bool(latest.get("tags"))), (True, False))
    # `tag --set nightly` takes the tag away too, so its absence is no consent.
    again, _ = save(repository, source, status=1, marked=True)
    expect("consent by id", program("backup", "--accept-missing", again, repository, source).returncode, 0)
    print("restic shows the tag, uses the parent and groups as before, and removing the tag accepts nothing")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        parent = pathlib.Path(directory)
        for attempt in (1, 2):
            with tempfile.TemporaryDirectory() as trial:
                missing_history(pathlib.Path(trial), attempt)
        lost_folder(parent)
        emptied(parent)
        clock(parent)
        rollback(parent)
        overlap(parent)
        moves(parent)
        crossing(parent)
        empty_source(parent)
        first_denial(parent)
        unreadable(parent)
        named_gaps(parent)
        stale_approval(parent)
        versions(parent)
        first_night(parent)
        vouching(parent)
        older_last(parent)
        unreviewed_gap(parent)
        disk_on_a_marked_night(parent)
        one_bad_night(parent)
        restic_in_between(parent)
        many_gaps(parent)
        unreadable_listing(parent)
        relative(parent)
        lost_and_found(parent)
        devices(parent)
        root_devices(parent)
        tags(parent)
