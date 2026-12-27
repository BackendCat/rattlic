"""`prune`: what goes, what stays, and that nothing goes if something is wrong.

Usage: tests/pruning.py [SEED] PROGRAM. It needs about 200 MB in TMPDIR.
"""

import itertools
import json
import os
import pathlib
import random
import sys
import tempfile
from compression import zstd

from forge import Forged, name_of, node, seal, write_named
from helpers import PASSWORD, PROGRAM, contents, expect, expect_same, program, remove, restic
from watched import watched


def files_in(folder):
    return {path.name for path in folder.rglob("*") if path.is_file()}


class Repository(Forged):
    """One with random snapshots, which share files, and with packs and index files as other programs may leave them."""

    def __init__(self, folder):
        super().__init__(folder, PASSWORD)
        self.needs, self.plain = {}, {}
        pieces = [random.randbytes(random.choice([0, 1, 30, 3000])) for _ in range(12)]
        for _ in range(random.randint(1, 5)):
            self.add_snapshot(random.sample(pieces, random.randint(0, 4)))
        for _ in range(random.randint(0, 3)):
            # The same piece again, or one that no snapshot needs.
            self.blob("data", random.choice(pieces), random.random() < 0.5)
        if self.blobs:
            self.close_pack()
        if random.random() < 0.3 and self.packs[0]["blobs"]:
            # The same blobs in the same order, sealed anew.
            for blob in self.packs[0]["blobs"]:
                self.blob(blob["type"], self.plain[blob["id"]])
            self.close_pack()
        self.write_indexes()
        for _ in range(random.choice([0, 0, 1, 2])):
            # A backup that was killed left this one, so no index file names it.
            for piece in random.sample(pieces, random.randint(1, 3)):
                self.blob("data", piece, random.random() < 0.5)
            self.close_pack()

    def add(self, kind, content):
        name = name_of(content)
        stored = {(blob["type"], blob["id"]) for pack in [*self.packs, {"blobs": self.blobs}] for blob in pack["blobs"]}
        if (kind, name) not in stored or random.random() < 0.2:
            self.blob(kind, content, random.random() < 0.5)
        if random.random() < 0.3:
            self.close_pack()
        return kind, name

    def add_tree(self, nodes):
        return self.add("tree", json.dumps({"nodes": nodes}).encode() + b"\n")

    def add_snapshot(self, pieces):
        needs, files = set(), []
        for number, piece in enumerate(pieces):
            needs.add(self.add("data", piece))
            files.append(node(f"file {number}", "file", content=[name_of(piece)], size=len(piece)))
        half = random.randint(0, len(files))
        inner = self.add_tree(files[half:])
        outer = self.add_tree(sorted([*files[:half], node("inner", "dir", subtree=inner[1])], key=lambda it: it["name"]))
        name = self.snapshot(outer[1], time=f"2026-01-02T03:04:{len(self.needs):02}Z")
        self.needs[name] = needs | {inner, outer}

    def blob(self, kind, content, compressed=False, plain_length=None):
        self.plain[name_of(content)] = content
        # To restic a plain length of 0 means that the blob is not compressed.
        return super().blob(kind, content, compressed and content != b"", plain_length)

    def write_indexes(self):
        """Each pack in one index file at least, in any mixture."""
        left = random.sample(self.packs, len(self.packs))
        while left:
            count = random.randint(1, len(left))
            others = [pack for pack in self.packs if pack not in left[:count]]
            self.index(left[:count] + random.sample(others, random.randint(0, min(1, len(others)))))
            left = left[count:]

    def expected(self, kept):
        """The packs that stay: those with a copy of something that a kept snapshot needs."""
        needed = set().union(*(self.needs[name] for name in kept))
        return {pack["id"] for pack in self.packs if any((blob["type"], blob["id"]) in needed for blob in pack["blobs"])}


def restored(folder, snapshot, target, source=None):
    """With both programs. The times of folders that hold no file of the snapshot's own are not compared."""
    found = []
    selection = ["--path", source] if source else []
    name = f"{snapshot}:{source.parent}" if source else snapshot
    for number, restore in enumerate((lambda to: restic(folder, "restore", "-q", name, "--target", to),
                                      lambda to: program("restore", folder, snapshot, *selection, to))):
        to = target / str(number)
        restore(to)
        found.append({path: entry for path, entry in contents(to).items() if entry[0] == "file"})
        remove(to)
    expect_same("both programs restore the same", found[0], found[1])
    return found[0]


def check_whole(what, folder):
    restic(folder, "check", "--read-data")
    run = program("check", "--read-data", folder)
    expect(what, (run.returncode, run.stderr), (0, b""))


def check_random(parent):
    for number in range(40):
        it = Repository(parent / f"random {number}")
        folder, target = it.folder, parent / "restored"
        target.mkdir()
        gone = random.sample(sorted(it.needs), random.randint(0, len(it.needs) - 1))
        kept = it.needs.keys() - gone
        before = {name: restored(folder, name, target) for name in kept}
        if gone:
            expect("forget", program("forget", folder, *gone).returncode, 0)
        whole = contents(folder)
        trial = program("prune", "--dry-run", folder)
        expect_same("a trial changes nothing", contents(folder), whole)
        run = program("prune", folder)
        expect(f"prune {folder}", (run.returncode, run.stderr), (0, b""))
        told = trial.stdout.decode().replace("would be removed", "removed").replace("would be", "are").replace("would grow", "grew")
        expect("a trial tells the same", told, run.stdout.decode())
        expect("the packs that stay", files_in(folder / "data"), it.expected(kept))
        check_whole("after a prune", folder)
        for name in kept:
            expect_same("a kept snapshot", restored(folder, name, target), before[name])
        size = sum(path.stat().st_size for path in folder.rglob("*") if path.is_file())
        freed = sum(entry[3] for entry in whole.values() if entry[0] == "file") - size
        change = f", {freed} bytes are free\n" if freed >= 0 else f", and the repository grew by {-freed} bytes\n"
        expect(f"what it says of the room, {change}", run.stdout.decode().endswith(change), True)
        again = program("prune", folder)
        expect("a second prune", (again.returncode, b"0 packs and 0 index files removed" in again.stdout), (0, True))
        target.rmdir()
        remove(folder)
    print("prune removes just the packs with nothing that is needed, and the rest is whole")


def expect_nothing_removed(what, repository, reason):
    for arguments in (["--dry-run"], []):
        before = contents(repository)
        run = program("prune", *arguments, repository)
        said = run.stderr.decode()
        expect(f"{what}: {said}", (run.returncode, run.stdout, reason in said), (2, b"", True))
        after = contents(repository)
        for files in (before, after):
            for path in [path for path, entry in files.items() if entry[0] != "file"]:
                del files[path]
        expect_same(what, after, before)


def flip(path, place):
    content = bytearray(path.read_bytes())
    content[place] ^= 1
    path.chmod(0o600)
    path.write_bytes(content)


def check_refusals(parent):
    """What is wrong is named, and all stays."""

    def fresh(what):
        it = Forged(parent / what, PASSWORD)
        it.old = it.blob("data", b"old")
        it.old_pack = it.close_pack()
        it.piece = it.blob("data", b"new")
        it.data_pack = it.close_pack()
        it.inner = it.tree([node("file", "file", content=[it.piece], size=3)])
        it.inner_pack = it.close_pack()
        it.outer = it.tree([node("inner", "dir", subtree=it.inner)])
        it.outer_pack = it.close_pack()
        it.first = it.index([it.old_pack, it.data_pack])
        it.second = it.index([it.inner_pack, it.outer_pack])
        it.name = it.snapshot(it.outer)
        return it

    it = fresh("whole")
    expect("a whole one", program("prune", it.folder).returncode, 0)
    expect("what stays", files_in(it.folder / "data"), {pack["id"] for pack in (it.data_pack, it.inner_pack, it.outer_pack)})
    check_whole("a whole one", it.folder)

    for pack in ("old_pack", "data_pack", "inner_pack", "outer_pack"):
        it = fresh(f"missing {pack}")
        path = it.pack_path(getattr(it, pack))
        path.unlink()
        expect_nothing_removed(f"a missing {pack}", it.folder, path.name)
        for change, place in (("a header", -10), ("a length", -1)):
            it = fresh(f"{change} of {pack}")
            path = it.pack_path(getattr(it, pack))
            flip(path, place)
            expect_nothing_removed(f"{change} of {pack}", it.folder, path.name)
    it = fresh("listed as empty")
    it.blob("data", b"waste")
    pack = it.close_pack()
    it.index([pack | {"blobs": []}])
    flip(it.pack_path(pack), -10)
    expect_nothing_removed("a damaged pack that is listed as empty", it.folder, pack["id"])
    for tree in ("inner", "outer"):
        it = fresh(f"damaged {tree}")
        flip(it.pack_path(getattr(it, f"{tree}_pack")), 20)
        expect_nothing_removed(f"a damaged tree, {tree}", it.folder, getattr(it, tree)[:8])

    it = fresh("lost tree")
    it.snapshot("1" * 64)
    expect_nothing_removed("a snapshot whose tree is missing", it.folder, "1" * 8)
    it = fresh("lost piece")
    it.outer = it.tree([node("file", "file", content=["2" * 64], size=3)])
    it.index([it.close_pack()])
    it.snapshot(it.outer)
    expect_nothing_removed("a snapshot whose data is missing", it.folder, "2" * 8)

    for kind in ("snapshots", "index"):
        it = fresh(f"damaged {kind}")
        path = it.folder / kind / {"snapshots": it.name, "index": it.first}[kind]
        flip(path, 20)
        expect_nothing_removed(f"a damaged file in {kind}", it.folder, path.name[:8])
        it = fresh(f"empty {kind}")
        path = it.folder / kind / ("3" * 64)
        path.write_bytes(b"")
        expect_nothing_removed(f"an empty file in {kind}", it.folder, path.name[:8])
        it = fresh(f"odd {kind}")
        (it.folder / kind / "what is this").write_bytes(b"")
        expect_nothing_removed(f"an odd file in {kind}", it.folder, "what is this")
    for member in ("packs_to_delete", "something new"):
        it = fresh(member)
        marks = {"packs": [], member: [it.old_pack | {"time": "2026-01-02T03:04:05Z"}]}
        name = write_named(it.folder / "index", seal(json.dumps(marks).encode()))
        expect_nothing_removed(f"an index file with {member}", it.folder, name)
    it = fresh("unfinished")
    (it.folder / "snapshots" / (it.name + "-tmp-12345")).write_bytes(b"")
    expect_nothing_removed("an unfinished snapshot", it.folder, "-tmp-12345")
    it = fresh("none")
    (it.folder / "snapshots" / it.name).unlink()
    expect_nothing_removed("no snapshot", it.folder, "there is no snapshot")
    it = fresh("in use")
    write_named(it.folder / "locks", seal(json.dumps({"time": "2026-01-02T03:04:05Z", "exclusive": False, "hostname": "other", "pid": 7}).encode()))
    run = program("prune", it.folder)
    expect("one in use", (run.returncode, len(files_in(it.folder / "data"))), (11, 4))
    if os.geteuid() != 0:
        it = fresh("read-only")
        for path in [it.folder, *it.folder.rglob("*")]:
            if path.is_dir():
                path.chmod(0o500)
        expect("a trial on a read-only disk", program("prune", "--dry-run", it.folder).returncode, 0)
        run = program("prune", it.folder)
        expect("a read-only repository", (run.returncode, len(files_in(it.folder / "data")), b"Permission denied" in run.stderr), (2, 4, True))
        remove(it.folder)
    print("whatever is wrong, nothing is removed, and the message names it")


def check_growth(parent):
    """One index file with much in it is compressed, and what is written anew is not. So the repository grows, and it is said how much."""
    it = Forged(parent / "growth", PASSWORD)
    it.blob("data", b"waste")
    waste = it.close_pack()
    pieces = [it.blob("data", b"%d" % i) for i in range(300)]
    data = it.close_pack()
    it.snapshot(it.tree([node("file", "file", content=pieces, size=790)]))
    text = json.dumps({"packs": [waste, data, it.close_pack()]}).encode()
    write_named(it.folder / "index", seal(b"\x02" + zstd.compress(text)))
    size = lambda: sum(path.stat().st_size for path in it.folder.rglob("*") if path.is_file())
    before = size()
    trial, run = program("prune", "--dry-run", it.folder), program("prune", it.folder)
    grown = size() - before
    expect(f"whether it grew: {run.stdout + run.stderr}", grown > 0, True)
    said = [f"and the repository {word} by {grown} bytes\n".encode() in output for word, output in (("would grow", trial.stdout), ("grew", run.stdout))]
    expect(f"what it says: {run.stdout}", (trial.returncode, run.returncode, said), (0, 0, [True, True]))
    check_whole("after a prune that grew it", it.folder)
    print("a prune that makes the repository larger says so")


def check_restic_repository(parent):
    """One that restic made, with compressed packs, whose snapshots go one by one."""
    folder, source, target = parent / "made by restic", parent / "source", parent / "target"
    source.mkdir()
    target.mkdir()
    restic(folder, "init")
    for number in range(6):
        for name in random.sample(range(8), 3):
            size = random.choice([100, 200_000, 1_500_000])
            (source / f"file {name}").write_bytes(random.randbytes(size) if random.random() < 0.5 else b"text %d\n" % number * (size // 7))
        if number % 2:
            restic(folder, "backup", "-q", source)
        else:
            expect("backup", program("backup", folder, source).returncode, 0)
    names = [snapshot["id"] for snapshot in json.loads(restic(folder, "snapshots", "--json"))]
    before = {name: restored(folder, name, target, source) for name in names}
    random.shuffle(names)
    while len(names) > 1:
        expect("forget", program("forget", folder, names.pop()).returncode, 0)
        run = program("prune", folder)
        expect("prune", (run.returncode, run.stderr), (0, b""))
        check_whole("after a prune", folder)
        for name in names:
            expect_same("a kept snapshot", restored(folder, name, target, source), before[name])
        restic(folder, "backup", "-q", source)
        names = [snapshot["id"] for snapshot in json.loads(restic(folder, "snapshots", "--json")) if snapshot["id"] in names]
    print("a repository of restic's goes on after each prune")


def check_listings(parent):
    """A network folder can leave a name out of one listing. Each listing of the snapshots in turn lacks the newest, also
    while that has the name of a file that is not whole yet."""
    for command, ending in itertools.product((["prune"], ["forget", "--keep-last", "1"]), ("", ".partial")):
        shown = hidden = 1
        while hidden <= shown:
            place = parent / f"{command[0]}{ending} {hidden}"
            repo = Forged(place, PASSWORD)
            for day, more in enumerate(({}, {}, {"tags": ["incomplete"]}), 1):
                text = f"day {day}".encode() if command == ["prune"] else b"the same"
                tree = repo.tree([node("file", "file", content=[repo.blob("data", text)], size=len(text))])
                repo.index([repo.close_pack()])
                newest = place / "snapshots" / repo.snapshot(tree, time=f"2026-01-0{day}T00:00:00Z", program_version="rattlic 0.5.0", **more)
            newest = newest.rename(newest.with_name(newest.name + ending))
            before = {name: entry for name, entry in contents(place).items() if entry[0] == "file"}
            aside, reads = parent / "aside", 0

            def look(process, folder, *_):
                nonlocal reads
                if os.readlink(f"/proc/{process}/fd/{folder}") == str(newest.parent):
                    # The first call gives the names, and the second says that there are no more.
                    reads += 1
                    if reads == 2 * hidden - 1:
                        newest.rename(aside)
                    elif reads == 2 * hidden + 1:
                        aside.rename(newest)

            run = watched([PROGRAM, *command, place], 217, look, PASSWORD.encode())
            if aside.exists():
                aside.rename(newest)
            shown = max(shown, reads // 2)
            what = f"{command[0]}, listing {hidden}: {run.stderr.decode()}"
            after = {name: entry for name, entry in contents(place).items() if entry[0] == "file"}
            expect_same(what, after, before)
            refused = (run.returncode, b"listed twice" in run.stderr) == (2, True)
            if ending:
                expect(what, refused or (run.returncode, b"may become a snapshot" in run.stderr) == (2, True), True)
            else:
                expect(what, refused or run.returncode in (0, 1) and b"listed twice" not in run.stderr, True)
            hidden += 1
        expect("listings", shown > 1, True)
        print(f"{command[0]}: each of the {shown} listings of the snapshots lacked the newest{ending} once, and nothing went")


def check_substitution(parent):
    """Replace one valid name by another between listings without changing their lengths."""
    for command in (["prune"], ["forget", "--keep-last", "1"]):
        place = parent / ("substitution " + command[0])
        repo = Forged(place, PASSWORD)
        tree = repo.tree([node("file", "file", content=[repo.blob("data", b"abc")], size=3)])
        repo.index([repo.close_pack()])
        names = [place / "snapshots" / repo.snapshot(tree, time=f"2026-01-0{day}T00:00:00Z") for day in range(1, 5)]
        before = {key: value for key, value in contents(place).items() if value[0] == "file"}
        aside = parent / "aside"
        names[-1].rename(aside)
        reads = 0

        def replace(process, folder, *_):
            nonlocal reads
            # Skip the link check and any other scans before the lock.
            if not any((place / "locks").iterdir()):
                return
            if os.readlink(f"/proc/{process}/fd/{folder}") == str(place / "snapshots"):
                reads += 1
                # One call for the entries and one for the end of this small directory.
                if reads == 3:
                    names[0].rename(parent / "old")
                    aside.rename(names[-1])

        run = watched([PROGRAM, *command, place], 217, replace, PASSWORD.encode())
        expect(command[0], (run.returncode, b"listed twice" in run.stderr), (2, True))
        (parent / "old").rename(names[0])
        after = {key: value for key, value in contents(place).items() if value[0] == "file"}
        expect_same("equal counts with different names", after, before)


def check_last_copy(parent):
    """Only the middle snapshot needs a nested file. The oldest may expire."""
    place = parent / "last copy"
    repo = Forged(place, PASSWORD)
    common = [node(f"same{i}", "file", content=[repo.blob("data", bytes([i]))], size=1) for i in range(5)]
    repo.index([repo.close_pack()])
    previous = {}
    names = []
    for day in range(1, 4):
        item = node("item", "file", content=[repo.blob("data", bytes([day + 5]))], size=1)
        tree = repo.tree([node("dir", "dir", subtree=repo.tree([item])), *common])
        repo.index([repo.close_pack()])
        name = repo.snapshot(tree, time=f"2026-01-0{day}T00:00:00Z", program_version="rattlic 0.9.0", **previous)
        names.append(name)
        previous = {"parent": name}
    expect("forget", program("forget", "--keep-last", "2", place).returncode, 0)
    expect("survivors", files_in(place / "snapshots"), set(names[1:]))
    expect("prune", program("prune", place).returncode, 0)
    expect("one pack was idle", len(files_in(place / "data")), 3)
    for day, name in enumerate(names[1:], 2):
        target = parent / f"day {day}"
        expect("restore", program("restore", place, name, target).returncode, 0)
        expect("only copy", (target / "dir" / "item").read_bytes(), bytes([day + 5]))
    expect("read every blob", program("check", "--read-data", place).returncode, 0)


def check_only_good_copy(parent):
    """Damage the indexed data before pruning. Only the unindexed copy will read back."""
    place = parent / "extra copy"
    repo = Forged(place, PASSWORD)
    piece = repo.blob("data", b"only copy")
    damaged = repo.close_pack()
    tree = repo.tree([node("file", "file", content=[piece], size=9)])
    repo.index([damaged, repo.close_pack()])
    name = repo.snapshot(tree)
    repo.blob("data", b"only copy", compressed=True)
    spare = repo.pack_path(repo.close_pack())
    repo.blob("data", b"unused")
    idle = repo.pack_path(repo.close_pack())
    flip(repo.pack_path(damaged), 16)
    expect("cannot read indexed data", program("check", "--read-data", place).returncode != 0, True)
    expect("prune by header", program("prune", place).returncode, 0)
    expect("only the idle pack goes", (spare.exists(), idle.exists()), (True, False))
    repo.pack_path(damaged).rename(parent / "damaged")
    restic(place, "repair", "index", "--read-all-packs")
    target = parent / "recovered"
    expect("repaired", program("restore", place, name, target).returncode, 0)
    expect("spare data", (target / "file").read_bytes(), b"only copy")


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 2 else random.randrange(1 << 32)
    print("seed", seed)
    random.seed(seed)
    with tempfile.TemporaryDirectory() as folder:
        parent = pathlib.Path(folder)
        check_refusals(parent)
        check_listings(parent)
        check_substitution(parent)
        check_last_copy(parent)
        check_only_good_copy(parent)
        check_random(parent)
        check_growth(parent)
        check_restic_repository(parent)


main()
