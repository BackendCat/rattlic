"""Looks for files in repositories with many snapshots, and compares what is told with what lay in the source at each of them.

Usage: find.py [SEED] PROGRAM. It needs restic.
"""

import json
import os
import pathlib
import random
import subprocess
import sys
import tempfile
from datetime import UTC, datetime, timedelta

from forge import Forged, node
from helpers import PASSWORD, contents, expect, listed, program, remove, restic
from watched import watched

READ_AT = 17
FIRST_DAY = datetime(2026, 1, 1, 12, tzinfo=UTC)
WORDS = [b"tax", b"Tax.ods", b"TRIP", b"trip 2.jpg", b"it's \"here\"", b"two\nlines", b"$HOME", b"caf\xc3\xa9", b"CAF\xc3\x89",
         b"\xff\xfe raw", "Отчёт.txt".encode(), "отчёт".encode(), b"a\\nb", b" ", b"-tax", b"stra\xc3\x9fe", b"\x1b[31m"]
WANTED = [b"tax", b"TAX", b"trip", b"'", b"\"", b"\n", b"two\nl", b"$", b"caf\xc3\xa9", b"\xff", b"\xfe R", "ОТЧ".encode(),
          b"\\n", b" ", b"-t", b"STRASSE", b"source", b".", b"e", b"\x1b", b"nowhere", b"\xc3", b"trip 2.jpg.bak"]


def capitals(name):
    """Bytes that are no text stay as they are."""
    return name.decode(errors="surrogateescape").upper().encode(errors="surrogateescape")


def in_words(seconds):
    return datetime.fromtimestamp(seconds, UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


def told(run):
    """What `find` printed: for each path its versions, each with its kind, size and time, the newest snapshot that has it, that
    snapshot's time and host, and how many older ones have it."""
    paths, versions = [], []
    for line in run.stdout.splitlines():
        if line.startswith((b"fault: ", b"not finished: ")):
            continue
        if not line.startswith(b"  "):
            paths.append(line)
            versions.append([])
            continue
        kind, size, modified, _, snapshot, _, time, _, host, *more = line.decode().split()
        more = " ".join(more)
        older = int(more.split()[2]) if more else 0
        expect("the end of the line", more, f", and in {older} older snapshot{'s' * (older != 1)}".removeprefix(", ") if older else "")
        versions[-1].append((kind, size, modified, snapshot, time, host.removesuffix(","), older))
    script = b"printf '%s\\0' " + b" ".join(paths) + b"\n"
    read = subprocess.run(["bash", "-s"], input=script, capture_output=True, check=True).stdout.split(b"\0")[:-1] if paths else []
    expect("each path once", len(set(read)), len(paths))
    return dict(zip(read, versions, strict=True))


def wanted_of(history, name):
    """The same from what lay in the source. `history` has the newest snapshot first: its id, time, host and entries."""
    found = {}
    for place, (_, _, _, entries) in enumerate(history):
        for path, (kind, *more) in entries.items():
            if capitals(name) not in capitals(path.rpartition(b"/")[2]):
                continue
            # A folder is another version if its time is another, and a file or a link also if its content is.
            seconds = more[1 if kind != "special" else 0] // 10**9
            size = str(more[2]) if kind == "file" else "-"
            version = (kind, size, in_words(seconds), more[3] if kind == "file" else more[0] if kind == "link" else None)
            found.setdefault(path, {}).setdefault(version, []).append(place)
    return {path: [(*version[:3], history[places[0]][0][:8], in_words(history[places[0]][1]), history[places[0]][2], len(places) - 1)
                   for version, places in versions.items()] for path, versions in found.items()}


def expect_found(what, it, history, name, faults=0):
    run = program("find", it, "--", os.fsdecode(name))
    wanted = wanted_of(history, name)
    expect(f"{what}: the status for {name}", (run.returncode, run.stdout.count(b"fault: ")), (int(faults > 0), faults))
    expect(f"{what}: {name}", told(run), wanted)
    expect(f"{what}: whether it says that {name} is nowhere", run.stderr.startswith(b"nothing found: "), not wanted)
    return run


# ---- Snapshots of restic


def change(source):
    """Adds, changes, moves or removes a few entries. Each of them, and each folder, gets a new time only if it changed."""
    folders = [source, *(path for path in source.rglob("*") if path.is_dir() and not path.is_symlink())]
    others = [path for path in source.rglob("*") if path not in folders]
    name = os.fsdecode(random.choice(WORDS))
    place = random.choice(folders) / name
    match random.choice(["file", "file", "link", "folder", "change", "change", "move", "remove"]):
        case "file" if not os.path.lexists(place):
            place.write_bytes(random.randbytes(random.randrange(40)))
        case "link" if not os.path.lexists(place):
            os.symlink(random.choice(WORDS), place)
        case "folder" if not os.path.lexists(place):
            place.mkdir()
        case "change" if others and not (changed := random.choice(others)).is_symlink():
            changed.write_bytes(random.randbytes(random.randrange(40)))
        case "move" if len(folders) > 1 and not os.path.lexists(source / name):
            random.choice(folders[1:]).rename(source / name)
        case "remove" if others:
            random.choice(others).unlink()


def make_history(parent, count):
    source, it = parent / "source", parent / "repository"
    source.mkdir(parents=True)
    restic(it, "init")
    history = []
    for day in range(count):
        for _ in range(random.randrange(4) if day else 12):
            change(source)
        time = FIRST_DAY + timedelta(days=day)
        host = random.choice(["laptop", "desktop"])
        restic(it, "backup", "source", "--host", host, "--time", time.astimezone().strftime("%Y-%m-%d %H:%M:%S"), cwd=parent)
        entries = {path: entry for path, entry in contents(parent).items() if path.startswith(b"/source")}
        history.insert(0, [None, int(time.timestamp()), host, entries])
    for snapshot in json.loads(restic(it, "snapshots", "--json")):
        [entry] = [entry for entry in history if entry[1] == int(datetime.fromisoformat(snapshot["time"]).timestamp())]
        entry[0] = snapshot["id"]
    return it, history


def check_history(parent):
    it, history = make_history(parent, 16)
    for name in WANTED:
        run = expect_found("sixteen snapshots", it, history, name)
        for path, [(kind, size, modified, snapshot, *_), *_] in list(told(run).items())[:1]:
            [first, *_] = listed(program("list", it, snapshot, os.fsdecode(path)))
            expect(f"what `list` says of {path}", first, (path, kind, size, modified))

    check_latest(it, history)

    # What only the newest snapshot has was written last, and its folder listings lie in packs of their own.
    before = set(restic(it, "list", "packs").split())
    (parent / "source" / "new tax").mkdir()
    (parent / "source" / "new tax" / "trip").write_bytes(b"new")
    restic(it, "backup", "source", "--host", "laptop", cwd=parent)
    newest = json.loads(restic(it, "snapshots", "--json"))[-1]
    for pack in set(restic(it, "list", "packs").split()) - before:
        (it / "data" / pack[:2] / pack).unlink()
    for name in (b"e", b"trip", b"new", b"nowhere"):
        run = expect_found("the newest snapshot has lost its folders", it, history, name, faults=1)
        said = f"fault: in snapshot {newest['id']}, what is in / can't be read: ".encode()
        expect("which snapshot that is", said in run.stdout, True)

    file = it / "snapshots" / newest["id"]
    file.chmod(0o600)
    file.write_bytes(file.read_bytes()[:-1])
    for name in (b"e", b"trip", b"new", b"nowhere"):
        run = expect_found("a snapshot that can't be read", it, history, name, faults=1)
        expect("which snapshot that is", newest["id"].encode() in run.stdout, True)


def check_latest(it, history):
    """Which snapshot was taken is told where it does not get into the list."""
    newest = history[0]
    for host in (None, "laptop", "desktop"):
        [wanted, *_] = [entry for entry in history if host in (None, entry[2])]
        run = program("list", *(["--host", host] if host else []), it, "latest")
        expect(f"the list of the latest of {host}", {path for path, *_ in listed(run)}, set(wanted[3]))
        expect("which one that is", run.stderr.decode().split()[:2] + [run.stderr.count(b"\n")], ["listing", wanted[0][:8], 1])
        target = it.parent / "target"
        run = program("restore", *(["--host", host] if host else []), it, "latest", target)
        expect(f"the restored one of {host}", (run.returncode, run.stdout.split()[1].decode()), (0, wanted[0][:8]))
        remove(target)
    expect("a list of one by its id", program("list", it, newest[0]).stderr, b"")
    run = program("list", it, "latest", "--host", "nobody")
    expect("a host without snapshots", (run.returncode, run.stdout, b"no snapshot of the host nobody" in run.stderr), (2, b"", True))
    run = program("list", it, newest[0], "--host", newest[2])
    expect("a host beside an id", (run.returncode, run.stdout, b"`--host` is for `latest`" in run.stderr), (2, b"", True))
    for command in (["snapshots", it], ["check", it], ["find", it, "tax"]):
        run = program(*command, "--host", "laptop")
        expect(f"a host for {command[0]}", (run.returncode, run.stdout, run.stderr.startswith(b"usage: ")), (2, b"", True))


# ---- Snapshots whose every byte is known


def check_names(parent):
    it = Forged(parent / "repository", PASSWORD)
    it.finish(it.tree([node("a", "file", content=[])]))
    for name in ("", "/", "/a", "a/"):
        run = program("find", it.folder, name)
        expect(f"the name {name!r}", (run.returncode, run.stdout, b"NAME is the name" in run.stderr), (2, b"", True))
    remove(it.folder)
    it = Forged(parent / "repository", PASSWORD)
    run = program("find", it.folder, "a")
    expect("no snapshot at all", (run.returncode, run.stdout, b"no name in 0 snapshots" in run.stderr), (0, b"", True))
    remove(it.folder)


def check_damage(parent):
    """Each folder that could not be searched is told once, with the newest snapshot that has it, and what lies elsewhere is found."""
    it = Forged(parent / "repository", PASSWORD)
    text = it.blob("data", b"text")
    file = lambda name: node(name, "file", content=[text], size=4)
    lost = "0" * 64
    shared = it.tree([file("tax"), node("lost", "dir", subtree=lost)])
    odd = it.tree([file("tax"), {"name": "tax odd", "type": "file"}, file("tax") | {"mtime": "2026-01-02T03:04:06Z"}])
    roots = [it.tree([node("deep", "dir", subtree=shared), file(f"tax {i}")]) for i in range(5)]
    roots.append(it.tree([node("moved", "dir", subtree=shared), node("odd", "dir", subtree=odd)]))
    it.index([it.close_pack()])
    names = [it.snapshot(root, time=f"2026-01-0{day + 1}T00:00:00Z") for day, root in enumerate(roots)]

    run = program("find", it.folder, "TAX")
    found = {path: [(snapshot, older) for *_, snapshot, _, _, older in versions] for path, versions in told(run).items()}
    wanted = {b"/moved/tax": [(names[5][:8], 0)], b"/odd/tax": [(names[5][:8], 0)] * 2, b"/deep/tax": [(names[4][:8], 4)]}
    wanted |= {f"/tax {i}".encode(): [(names[i][:8], 0)] for i in range(5)}
    expect("what is beside the damage", (run.returncode, found), (1, wanted))
    faults = [line for line in run.stdout.decode().splitlines() if line.startswith("fault: ")]
    starts = [f"fault: in snapshot {names[5]}, what is in /moved/lost can't be read: ",
              f"fault: in snapshot {names[4]} and 4 older, what is in /deep/lost can't be read: ",
              f"fault: in snapshot {names[5]}, what is in /odd can't be read: ",
              f"fault: in snapshot {names[5]}, in /odd, folder listing {odd} has the name tax twice"]
    expect("the faults", [sum(line.startswith(start) for line in faults) for start in starts] + [len(faults)], [1, 1, 1, 1, 4])
    remove(it.folder)


def check_reads(parent):
    """A folder listing is read once, however many snapshots and folders have it."""
    it = Forged(parent / "repository", PASSWORD)
    below = it.tree([node("tax", "file", content=[])])
    trees = [below, it.tree([node(f"folder {i}", "dir", subtree=below) for i in range(5)])]
    for i in range(30):
        trees.append(it.tree([node("same", "dir", subtree=trees[1]), node(f"only {i}", "file", content=[])]))
    pack = it.close_pack()
    it.index([pack])
    for i, root in enumerate(trees[2:] * 3):
        it.snapshot(root, time=f"2026-01-02T03:04:05.{i:03}Z")

    offsets = []

    def count(process, descriptor, address, length, offset, *_):
        if os.readlink(f"/proc/{process}/fd/{descriptor}").endswith(pack["id"]):
            offsets.append(offset)

    run = watched([sys.argv[-1], "find", str(it.folder), "tax"], READ_AT, count, PASSWORD.encode())
    expect("what was found", {path: versions[0][-1] for path, versions in told(run).items()},
           {f"/same/folder {i}/tax".encode(): 89 for i in range(5)})
    expect("the listings that were read", sorted(offsets), sorted(blob["offset"] for blob in pack["blobs"]))
    remove(it.folder)


seed = int(sys.argv[1]) if len(sys.argv) > 2 else 1
random.seed(seed)
with tempfile.TemporaryDirectory() as folder:
    parent = pathlib.Path(folder)
    check_names(parent)
    check_damage(parent)
    check_reads(parent)
    check_history(parent / "history")
print("each version of a file is found, with the newest snapshot that has it, and what can't be searched is told")
