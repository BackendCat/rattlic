"""Looks for files in repositories with many snapshots, and compares what is told with what lay in the source at each of them.

Usage: find.py [SEED] PROGRAM. It needs restic.
"""

import base64
import json
import os
import pathlib
import random
import re
import subprocess
import sys
import tempfile
from datetime import UTC, datetime, timedelta

from forge import Forged, key_file, node, write_named
from helpers import PASSWORD, contents, expect, expect_same, listed, program, remove, restic
from watched import watched

READ_AT = 17
FIRST_DAY = datetime(2026, 1, 1, 12, tzinfo=UTC)
WORDS = [b"tax", b"Tax.ods", b"TRIP", b"trip 2.jpg", b"it's \"here\"", b"two\nlines", b"$HOME", b"caf\xc3\xa9", b"CAF\xc3\x89",
         b"\xff\xfe raw", "Отчёт.txt".encode(), "отчёт".encode(), b"a\\nb", b" ", b"-tax", b"stra\xc3\x9fe", b"\x1b[31m"]
WANTED = [b"tax", b"TAX", b"trip", b"'", b"\"", b"\n", b"two\nl", b"$", b"caf\xc3\xa9", b"\xff", b"\xfe R", "ОТЧ".encode(),
          b"\\n", b" ", b"-t", b"STRASSE", b"source", b".", b"e", b"\x1b", b"nowhere", b"\xc3", b"trip 2.jpg.bak"]
VERSION = re.compile(r"  (file|folder|link|special) +(\d+ files?|\d+|-) (\S+Z) in ([0-9a-f]{8,}) of (\S+Z) on (\S+|'[^']*'|\$'.*')"
                     r"(?:, and in ((?:at least )?\d+) other snapshot(s?))?(; the path is there twice, so `restore --path` refuses it)?")
# Each finds the other.
SAME = [("Stra\u00dfe", "STRASSE"), ("stra\u1e9ee", "strasse"), ("gro\u00df", "GRO\u1e9e"), ("Kelvin", "\u212aelvin"),
        ("\u03a9hm", "\u2126HM"), ("\u00c5land", "\u212bLAND"), ("\u039b\u039f\u0393\u039f\u03a3", "\u03bb\u03bf\u03b3\u03bf\u03c2"),
        ("\u03c3\u03bf\u03c6", "\u03c2\u03bf\u03c6"), ("\ufb01le", "FILE"), ("\u041e\u0442\u0447\u0451\u0442", "\u043e\u0442\u0447\u0401\u0422"),
        ("I\u0307zmir", "\u0130ZMIR"), ("\u0149a", "\u02bcNA"), ("\u017fet", "SET"), ("Tax 2026.PDF", "tax 2026.pdf")]
DIFFERENT = [("caf\u00e9", "cafe"), ("caf\u00e9", "cafe\u0301"), ("\u0435", "e"), ("1", "\u00b9"), ("\uff21", "a")]


def folded(name):
    """As Unicode compares without case. Bytes that are no text stay as they are."""
    return name.decode(errors="surrogateescape").casefold().encode(errors="surrogateescape")


def in_words(seconds):
    return datetime.fromtimestamp(seconds, UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


def told(run):
    """What `find` printed: for each path its versions, each with its kind, size and time, the newest snapshot that has it, that
    snapshot's time and host, how many others have it, and whether the path is there twice."""
    paths, versions = [], []
    for line in run.stdout.decode().splitlines():
        if line.startswith(("fault: ", "not finished: ")):
            continue
        if not line.startswith("  "):
            paths.append(line.encode())
            versions.append([])
            continue
        found = VERSION.fullmatch(line)
        expect(f"the form of {line!r}", bool(found), True)
        kind, size, modified, snapshot, time, host, others, end, twice = found.groups()
        expect(f"one or more in {line!r}", end, None if others is None else "" if others.endswith("1") and len(others) == 1 else "s")
        versions[-1].append((kind, size, modified, snapshot, time, host, others or "0", bool(twice)))
    script = b"printf '%s\\0' " + b" ".join(paths) + b"\n"
    read = subprocess.run(["bash", "-s"], input=script, capture_output=True, check=True).stdout.split(b"\0")[:-1] if paths else []
    expect("each path once", len(set(read)), len(paths))
    return dict(zip(read, versions, strict=True))


class Snapshot:
    """What lay in the source, by path, when it was made, and the trees that restic made of the folders."""

    def __init__(self, id, seconds, host, entries, trees):
        self.id, self.seconds, self.host, self.entries, self.trees = id, seconds, host, entries, trees

    def version(self, path):
        """What two snapshots must have in common there to have one version, first of it what is printed."""
        kind, *more = self.entries[path]
        if kind == "file":
            _, modified, size, content = more
            return kind, str(size), in_words(modified // 10**9), content
        if kind == "link":
            target, modified = more
            return kind, "-", in_words(modified // 10**9), target
        files = sum(other.startswith(path + b"/") and entry[0] == "file" for other, entry in self.entries.items())
        return kind, f"{files} file{'s' * (files != 1)}", in_words(more[1] // 10**9), self.trees[path]


def wanted_of(history, name):
    """What `told` must give. `history` has the newest snapshot first."""
    found = {}
    for snapshot in history:
        for path in snapshot.entries:
            if folded(name) in folded(path.rpartition(b"/")[2]):
                found.setdefault(path, {}).setdefault(snapshot.version(path), []).append(snapshot)
    return {path: [(*version[:3], having[0].id[:8], in_words(having[0].seconds), having[0].host, str(len(having) - 1), False)
                   for version, having in versions.items()] for path, versions in found.items()}


def expect_found(what, it, history, name, faults=0):
    run = program("find", it, "--", os.fsdecode(name))
    wanted = wanted_of(history, name)
    expect(f"{what}: the status for {name}", (run.returncode, run.stdout.count(b"fault: ")), (int(faults > 0), faults))
    expect(f"{what}: {name}", told(run), wanted)
    expect_nothing_said(f"{what}: {name}", run) if wanted else expect_said_nowhere(f"{what}: {name}", run)
    return run


def expect_nothing_said(what, run):
    expect(f"the standard error, {what}", run.stderr, b"")


def expect_said_nowhere(what, run):
    """Nobody may take a name for lost if something was not searched, also not who sees only the standard error."""
    unread = [line for line in run.stdout.splitlines() if line.startswith((b"fault: ", b"not finished: "))]
    if not unread:
        expect(f"{what} is nowhere", run.stderr.startswith(b"nothing found: "), True)
        return
    expect(f"{what} may be somewhere", (b"nothing found" in run.stderr, b"not all could be read" in run.stderr), (False, True))
    expect(f"{what}: why", run.stderr.splitlines()[1], unread[0])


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


def trees_below(it, tree, path, known):
    """The tree of each folder, by its path, as restic stores it."""
    if tree not in known:
        known[tree] = json.loads(restic(it, "cat", "blob", tree))["nodes"]
    found = {}
    for entry in known[tree]:
        if entry["type"] == "dir":
            # restic writes what is no UTF-8 as Go writes strings in its source.
            name = json.loads(f'"{entry["name"]}"') if "\\x" not in entry["name"] else None
            below = path + b"/" + (raw_name(entry["name"]) if name is None else name.encode())
            found |= {below: entry["subtree"]} | trees_below(it, entry["subtree"], below, known)
    return found


def raw_name(name):
    """Undoes the escapes of Go's strings that the names of these tests have."""
    unescaped = re.sub(rb"\\x([0-9a-f]{2})", lambda found: bytes.fromhex(found[1].decode()), name.encode())
    return unescaped.replace(b"\\n", b"\n").replace(b'\\"', b'"').replace(b"\\\\", b"\\")


def make_history(parent, count):
    source, it = parent / "source", parent / "repository"
    source.mkdir(parents=True)
    restic(it, "init")
    use_fast_key(it)
    history, known = [], {}
    for day in range(count):
        for _ in range(random.randrange(4) if day else 12):
            change(source)
        time = FIRST_DAY + timedelta(days=day)
        host = random.choice(["laptop", "desktop"])
        # One path with other bytes for each host, so that a snapshot can't pass for another.
        (source / "whose").write_text(host)
        restic(it, "backup", "source", "--host", host, "--time", time.astimezone().strftime("%Y-%m-%d %H:%M:%S"), cwd=parent)
        entries = {path: entry for path, entry in contents(parent).items() if path.startswith(b"/source")}
        made = json.loads(restic(it, "snapshots", "--json"))[-1]
        expect("the time of the snapshot", int(datetime.fromisoformat(made["time"]).timestamp()), int(time.timestamp()))
        trees = trees_below(it, made["tree"], b"", known)
        history.insert(0, Snapshot(made["id"], int(time.timestamp()), host, entries, trees))
    return it, history


def use_fast_key(it):
    """Both programs open the repository dozens of times here, and a key of restic takes most of a second."""
    master = json.loads(restic(it, "cat", "masterkey"))
    keys = b"".join(map(base64.b64decode, (master["encrypt"], master["mac"]["k"], master["mac"]["r"])))
    [slow] = (it / "keys").iterdir()
    write_named(it / "keys", key_file(PASSWORD, keys))
    slow.unlink()


def check_history(parent):
    it, history = make_history(parent, 16)
    for name in WANTED:
        run = expect_found("sixteen snapshots", it, history, name)
        for path, versions in told(run).items():
            for kind, size, modified, snapshot, *_ in versions:
                [first, *_] = listed(program("list", it, snapshot, os.fsdecode(path)))
                expect(f"what `list` says of {path}", first, (path, kind, "-" if kind == "folder" else size, modified))

    check_latest(it, history)

    # What only the newest snapshot has was written last, and its folder listings lie in packs of their own.
    before = set(restic(it, "list", "packs").split())
    (parent / "source" / "new tax").mkdir()
    (parent / "source" / "new tax" / "trip").write_bytes(b"new")
    restic(it, "backup", "source", "--host", "laptop", cwd=parent)
    newest = json.loads(restic(it, "snapshots", "--json"))[-1]
    for pack in set(restic(it, "list", "packs").split()) - before:
        (it / "data" / pack[:2] / pack).unlink()
    for name in WANTED:
        run = expect_found("the newest snapshot has lost its folders", it, history, name, faults=1)
        said = f"fault: in snapshot {newest['id']}, what is in / can't be read: ".encode()
        expect("which snapshot that is", said in run.stdout, True)

    file = it / "snapshots" / newest["id"]
    file.chmod(0o600)
    file.write_bytes(file.read_bytes()[:-1])
    for name in WANTED:
        run = expect_found("a snapshot that can't be read", it, history, name, faults=1)
        expect("which snapshot that is", newest["id"].encode() in run.stdout, True)
    file.rename(file.with_name(file.name + ".partial"))
    run = expect_found("a snapshot that is not finished", it, history, b"nowhere")
    expect("which snapshot that is", newest["id"].encode() in run.stderr, True)


def check_latest(it, history):
    """Which snapshot was taken is told where it does not get into the list."""
    for host in (None, "laptop", "desktop"):
        [wanted, *_] = [snapshot for snapshot in history if host in (None, snapshot.host)]
        run = program("list", *(["--host", host] if host else []), it, "latest")
        lines = {path: (kind, "-" if kind == "folder" else size, modified)
                 for path in wanted.entries for kind, size, modified, _ in [wanted.version(path)]}
        expect(f"the list of the latest of {host}", (run.returncode, {path: tuple(line) for path, *line in listed(run)}), (0, lines))
        expect("which one that is", run.stderr.decode().split()[:2] + [run.stderr.count(b"\n")], ["listing", wanted.id[:8], 1])
        target = it.parent / "target"
        run = program("restore", *(["--host", host] if host else []), it, "latest", target)
        expect(f"the restored one of {host}", (run.returncode, run.stdout.split()[1].decode()), (0, wanted.id[:8]))
        expect_same(f"the latest of {host}", contents(target), wanted.entries)
        remove(target)
    newest = history[0]
    expect("a list of one by its id", program("list", it, newest.id).stderr, b"")
    run = program("list", it, "latest", "--host", "nobody")
    expect("a host without snapshots", (run.returncode, run.stdout, b"no snapshot of the host nobody" in run.stderr), (2, b"", True))
    run = program("list", it, newest.id, "--host", newest.host)
    expect("a host beside an id", (run.returncode, run.stdout, b"`--host` is for `latest`" in run.stderr), (2, b"", True))
    for command in (["snapshots", it], ["check", it], ["find", it, "tax"]):
        run = program(*command, "--host", "laptop")
        expect(f"a host for {command[0]}", (run.returncode, run.stdout, run.stderr.startswith(b"usage: ")), (2, b"", True))


def check_gone_below(parent):
    """A file that is gone changes no time of the folders above its own, and whoever knows only one of those must see it."""
    folder, it = parent / "photos", parent / "repository"
    (folder / "trip" / "album").mkdir(parents=True)
    (folder / "trip" / "album" / "img-42.jpg").write_bytes(b"keep")
    restic(it, "init")
    use_fast_key(it)
    restic(it, "backup", "photos", "--host", "laptop", "--time", "2026-02-01 08:00:00", cwd=parent)
    (folder / "trip" / "album" / "img-42.jpg").unlink()
    restic(it, "backup", "photos", "--host", "laptop", "--time", "2026-02-02 08:00:00", cwd=parent)
    versions = told(program("find", it, "trip"))[b"/photos/trip"]
    expect("the folder with the file and without it", [version[1] for version in versions], ["0 files", "1 file"])
    expect("restoring what has it", program("restore", "--path", "/photos/trip", it, versions[1][3], parent / "target").returncode, 0)
    expect("the file", (parent / "target" / "trip" / "album" / "img-42.jpg").read_bytes(), b"keep")
    remove(parent)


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


def check_case(parent):
    """Written out, so that no rule is trusted here, neither the program's nor Python's."""
    it = Forged(parent / "repository", PASSWORD)
    names = [name for pair in SAME for name in pair]
    it.finish(it.tree([node(f"{place} {name}", "file", content=[]) for place, name in enumerate(names)]))
    for place, name in enumerate(names):
        found = told(program("find", it.folder, name))
        first = place - place % 2
        wanted = {f"/{one} {names[one]}".encode() for one in (first, first + 1)}
        expect(f"what {name!r} finds", wanted <= found.keys(), True)
    for one, other in DIFFERENT:
        for name, not_wanted in ((one, other), (other, one)):
            it = Forged(parent / "other", PASSWORD)
            it.finish(it.tree([node(not_wanted, "file", content=[])]))
            expect(f"{name!r} in {not_wanted!r}", told(program("find", it.folder, name)), {})
            remove(it.folder)
    remove(parent / "repository")


def check_form(parent):
    """All that is printed, as it is. Snapshots of one second show its fraction, and of those of one moment none is older."""
    it = Forged(parent / "repository", PASSWORD)
    text = it.blob("data", b"text")
    trees = [it.tree([node("a tax", "file", content=[text], size=4), node("tax", "dir", subtree=it.tree(more))])
             for more in ([], [node("x", "file", content=[])], [node("x", "fifo")])]
    it.index([it.close_pack()])
    first = it.snapshot(trees[0], time="2026-01-02T03:04:05+01:00", hostname="a b")
    second = it.snapshot(trees[1], time="2026-01-03T03:04:05.009Z", hostname="h")
    third = it.snapshot(trees[2], time="2026-01-03T03:04:05.99Z", hostname="h")
    fourth = it.snapshot(trees[2], time="2026-01-03T03:04:05.99Z", hostname="i")
    newest, host = max((third, "h"), (fourth, "i"))
    run = program("find", it.folder, "tax")
    file, folder = "  file               4 2026-01-02T03:04:05Z in", "2026-01-02T03:04:05Z in"
    expect("what is printed", (run.returncode, run.stderr, run.stdout.decode().splitlines()), (0, b"", [
        "'/a tax'",
        f"{file} {newest[:8]} of 2026-01-03T03:04:05.99Z on {host}, and in 3 other snapshots",
        "/tax",
        f"  folder       0 files {folder} {newest[:8]} of 2026-01-03T03:04:05.99Z on {host}, and in 1 other snapshot",
        f"  folder        1 file {folder} {second[:8]} of 2026-01-03T03:04:05.009Z on h",
        f"  folder       0 files {folder} {first[:8]} of 2026-01-02T02:04:05Z on 'a b'"]))

    # The device takes nothing.
    for command, to_full in ((["list", it.folder, first], "stdout"), (["find", it.folder, "tax"], "stdout"),
                             (["find", it.folder, "none"], "stderr"), (["restore", it.folder, "none", "x"], "stderr"),
                             (["list", "--host", "a b", it.folder, "latest"], "stderr")):
        with open("/dev/full", "wb") as full:
            streams = {"stdout": subprocess.PIPE, "stderr": subprocess.PIPE} | {to_full: full}
            run = subprocess.run([sys.argv[-1], *map(str, command)], env=os.environ | {"RESTIC_PASSWORD": PASSWORD}, **streams)
        expect(f"{command[0]} with a full {to_full}", run.returncode, 2)
    remove(it.folder)


def check_twice(parent):
    """One snapshot counts once, and a path that `restore` refuses is marked."""
    it = Forged(parent / "repository", PASSWORD)
    file = lambda name, **more: node(name, "file", content=[], **more)
    alone = it.tree([file("tax")])
    same = it.tree([file("tax"), file("tax")])
    beside_odd = it.tree([file("tax"), {"name": "tax", "type": "file"}])
    folders = it.tree([node("up", "dir", subtree=alone), node("up", "dir", subtree=it.tree([file("tax"), file("b")]))])
    it.index([it.close_pack()])
    for number, (tree, path) in enumerate([(same, "/tax"), (beside_odd, "/tax"), (folders, "/up/tax")]):
        for count in (1, 3):
            for day in range(count):
                name = it.snapshot(tree, time=f"2026-02-0{day + 1}T00:00:00Z")
            run = program("find", it.folder, "tax")
            [[*_, others, is_twice]] = told(run)[path.encode()]
            expect(f"case {number} in {count} snapshots", (run.returncode, others, is_twice),
                   (1, "0" if count == 1 else f"at least {count - 1}", True))
            run = program("restore", "--path", path, it.folder, name, parent / "target")
            expect(f"restoring case {number}", (run.returncode, (parent / "target").exists()), (2, False))
            for snapshot in (it.folder / "snapshots").iterdir():
                snapshot.unlink()

    # A sound snapshot stays apart from the one where the name is there twice, also with the same listing, and is counted exactly.
    sound_folders = it.tree([node("up", "dir", subtree=alone)])
    it.index([it.close_pack()])
    for sound, twice, path in ((alone, same, b"/tax"), (sound_folders, folders, b"/up/tax")):
        older = [it.snapshot(sound, time=f"2026-02-0{day}T00:00:00Z") for day in (1, 2)]
        newest = it.snapshot(twice, time="2026-02-03T00:00:00Z")
        found = [version[3:4] + version[6:] for version in told(program("find", it.folder, "tax"))[path]]
        expect(f"sound ones beside {path}", found, [(newest[:8], "0", True), (older[1][:8], "1", False)])
        for snapshot in (it.folder / "snapshots").iterdir():
            snapshot.unlink()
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
    found = {path: [(version[3], version[6]) for version in versions] for path, versions in told(run).items()}
    wanted = {b"/moved/tax": [(names[5][:8], "0")], b"/odd/tax": [(names[5][:8], "0")] * 2, b"/deep/tax": [(names[4][:8], "4")]}
    wanted |= {f"/tax {i}".encode(): [(names[i][:8], "0")] for i in range(5)}
    expect("what is beside the damage", (run.returncode, found), (1, wanted))
    faults = [line for line in run.stdout.decode().splitlines() if line.startswith("fault: ")]
    starts = [f"fault: in snapshot {names[5]}, what is in /moved/lost can't be read: ",
              f"fault: in snapshot {names[4]} and 4 others, what is in /deep/lost can't be read: ",
              f"fault: in snapshot {names[5]}, what is in /odd can't be read: ",
              f"fault: in snapshot {names[5]}, in /odd, folder listing {odd} has the name tax twice"]
    run = program("find", it.folder, "none")
    expect_said_nowhere("a name beside damage", run)
    expect("how many more lines", run.stderr.splitlines()[-1], b"and 3 more lines on standard output")
    expect("the faults", [sum(line.startswith(start) for line in faults) for start in starts] + [len(faults)], [1, 1, 1, 1, 4])
    remove(it.folder)


def check_sizes(parent):
    """Files with a gap or contradictory size have no known length. Keep readable siblings."""
    it = Forged(parent / "sizes", PASSWORD)
    text = it.blob("data", b"first")
    missing = "3" * 64
    sub = it.tree([node("test-after", "file", content=[text, missing]),
                   node("test-before", "file", content=[missing, text], size=5),
                   node("test-ok", "file", content=[text]),
                   node("test-size", "file", content=[text], size=7)])
    it.finish(it.tree([node("d", "dir", subtree=sub)]))
    for args in (("list", it.folder, "latest", "d/"), ("find", it.folder, "test")):
        run = program(*args)
        expect("partial", run.returncode, 1)
        files = [line.split()[1] for line in run.stdout.splitlines() if line.lstrip().startswith(b"file ")]
        expect("reported sizes", files, [b"unknown", b"unknown", b"5", b"unknown"])
        expect("missing piece", missing.encode() in run.stdout, True)
        expect("wrong size", b"7 bytes" in run.stdout, True)
    expect("file with slash", program("list", it.folder, "latest", "d/test-ok/").returncode, 2)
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
    expect("what was found", {path: versions[0][6] for path, versions in told(run).items()},
           {f"/same/folder {i}/tax".encode(): "89" for i in range(5)})
    expect("the listings that were read", sorted(offsets), sorted(blob["offset"] for blob in pack["blobs"]))
    remove(it.folder)


seed = int(sys.argv[1]) if len(sys.argv) > 2 else 1
random.seed(seed)
with tempfile.TemporaryDirectory() as folder:
    parent = pathlib.Path(folder)
    check_sizes(parent)
    check_names(parent)
    check_case(parent)
    check_form(parent)
    check_twice(parent)
    check_damage(parent)
    check_reads(parent)
    check_gone_below(parent / "gone")
    check_history(parent / "history")
print("each version of a file is found, with the newest snapshot that has it, and what can't be searched is told")
