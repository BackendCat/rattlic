"""Damages repositories and writes hostile ones. The program must give the right files, or say of each one that it is not.

Usage: tests/damage.py [SEED [COUNT]] PROGRAM, where COUNT is how often each kind of file is damaged.
"""

import base64
import json
import os
import pathlib
import random
import re
import shutil
import sys
import tempfile
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor

from forge import Forged, key_file, name_of, node, write_named
from helpers import PASSWORD, contents, expect, expect_ends_well, expect_same, program, remove, restic


# ---- Damage


class Backup:
    """A repository of restic with a key file that opens fast. What its two snapshots must restore is taken from the source, and
    where the pieces of a file lie from restic."""

    def __init__(self, parent, version):
        source, self.repository = parent / "source", parent / "repository"
        (source / "folder").mkdir(parents=True)
        for i in range(12):
            (source / "folder" / str(i)).write_bytes(random.choice([random.randbytes, lambda n: b"a line\n" * (n // 7)])(i * 300))
        (source / "larger").write_bytes(random.randbytes(5_000_000))
        os.symlink("larger", source / "link")
        restic(self.repository, "init", "--repository-version", version)
        # By the snapshots' names: what lies at each path, the folders' trees, and the names and the bytes of the files' pieces.
        self.wanted, self.trees, self.pieces = {}, {}, {}
        for change in (b"", b"changed"):
            (source / "folder" / "3").write_bytes(change)
            restic(self.repository, "backup", "source", cwd=parent)
            name = json.loads(restic(self.repository, "snapshots", "--json"))[-1]["id"]
            self.read_index()
            self.wanted[name] = {path: entry for path, entry in contents(parent).items() if path.startswith(b"/source")}
            self.trees[name], self.pieces[name] = {}, {}
            self.read_tree(name, b"", json.loads(restic(self.repository, "cat", "snapshot", name))["tree"], parent)
        remove(source)

        master = json.loads(restic(self.repository, "cat", "masterkey"))
        keys = b"".join(map(base64.b64decode, (master["encrypt"], master["mac"]["k"], master["mac"]["r"])))
        shutil.rmtree(self.repository / "keys")
        fast = key_file(PASSWORD, keys)
        (self.repository / "keys").mkdir()
        (self.repository / "keys" / name_of(fast)).write_bytes(fast)

    def read_index(self):
        self.packs, self.lengths = {}, {}
        for name in restic(self.repository, "list", "index").split():
            for pack in json.loads(restic(self.repository, "cat", "index", name))["packs"]:
                self.packs[pack["id"]] = {blob["id"] for blob in pack["blobs"]}
                for blob in pack["blobs"]:
                    self.lengths[blob["id"]] = blob.get("uncompressed_length", blob["length"] - 32)

    def read_tree(self, name, path, tree, parent):
        self.trees[name][path] = tree
        for entry in json.loads(restic(self.repository, "cat", "blob", tree))["nodes"]:
            below = path + b"/" + entry["name"].encode()
            if entry["type"] == "dir":
                self.read_tree(name, below, entry["subtree"], parent)
            elif entry["type"] == "file":
                rest = pathlib.Path(os.fsdecode(os.fsencode(parent) + below)).read_bytes()
                self.pieces[name][below] = []
                for blob in entry["content"]:
                    self.pieces[name][below].append((blob, rest[: self.lengths[blob]]))
                    rest = rest[self.lengths[blob]:]
                expect(f"what follows the pieces of {below}", rest, b"")

    def uses(self, name, blobs):
        """The folders of the snapshot whose tree is one of these blobs, and the pieces of files that are."""
        pieces = {(path, i) for path, pieces in self.pieces[name].items() for i, (blob, _) in enumerate(pieces) if blob in blobs}
        return {(path, None) for path, tree in self.trees[name].items() if tree in blobs} | pieces


def seen(uses):
    """Those that a restore misses if none of them can be read. It can't know what else is below a folder."""
    folders = [path for path, piece in uses if piece is None]
    return {(path, piece) for path, piece in uses if not any(path.startswith(folder + b"/") for folder in folders)}


def damaged(content, others, is_pack):
    kind = random.choice(["flip", "flip", "flip", "cut", "more", "other"] + ["flip at the end"] * is_pack)
    if kind == "flip" or kind == "flip at the end":
        place = random.randrange(max(0, len(content) - 400) if kind == "flip at the end" else 0, len(content))
        return kind, content[:place] + bytes([content[place] ^ 1 << random.randrange(8)]) + content[place + 1:]
    if kind == "cut":
        return kind, content[:random.choice([0, 1, 3, 4, 35, len(content) - 1, random.randrange(len(content))])]
    if kind == "more":
        return kind, content + random.randbytes(random.randrange(1, 50))
    return kind, random.choice(others) if others else b""


def expect_right_or_missing(what, backup, name, run, target):
    """Every entry is as it was, but for exactly those pieces and folders that a line tells of. Gives these."""
    missing = [line for line in run.stdout.splitlines() if line.startswith(b"missing: ")]
    folder = target.with_name(target.name + ".incomplete") if missing else target
    expect(f"{what}: what is there", sorted(path.name for path in folder.parent.iterdir()), sorted(["repository", folder.name]))
    wanted, found = dict(backup.wanted[name]), contents(folder)
    lacking = set()
    for line in missing:
        if match := re.match(rb"missing: what was in (\S+|the snapshot): ", line):
            path = b"" if match[1] == b"the snapshot" else b"/" + match[1]
            expect(f"{what}: a folder {path} was backed up", path in backup.trees[name], True)
            lacking.add((path, None))
            wanted = {entry: wanted[entry] for entry in wanted if not entry.startswith(path + b"/")}
        elif match := re.match(rb"missing: (\d+) of the (\d+) pieces of (\S+), which has zeros there: ", line):
            path = b"/" + match[3]
            pieces = backup.pieces[name][path]
            offset, zeros = 0, set()
            content = pathlib.Path(os.fsdecode(os.fsencode(folder) + path + b".damaged")).read_bytes()
            for i, (_, piece) in enumerate(pieces):
                if content[offset:offset + len(piece)] != piece:
                    expect(f"{what}: piece {i} of {path} is empty", content[offset:offset + len(piece)].strip(b"\0"), b"")
                    zeros.add((path, i))
                offset += len(piece)
            expect(f"{what}: {line}", (len(zeros), len(pieces), len(content)), (int(match[1]), int(match[2]), offset))
            lacking |= zeros
            # Only whole files get their saved permissions, owner and timestamp.
            disk = path + b".damaged"
            expect("both names", b"on disk: " + disk[1:] in line, True)
            expect("restore owner", os.lstat(os.fsencode(folder) + disk).st_uid, os.geteuid())
            wanted[disk] = ("file", 0o600, found[disk][2], wanted.pop(path)[3], found[disk][-1])
        else:
            sys.exit(f"{what}: no damage should give the line {line}")
    expect_same(what, found, wanted)
    return lacking


# How a deep check, a short one and a restore may end if a file of this kind is damaged. A lost one may give another end.
KEY_ENDS = {2, 12}
ENDS = {
    "keys": (KEY_ENDS, KEY_ENDS, KEY_ENDS), "config": ({2}, {2}, {2}), "snapshots": ({1}, {1}, {1, 2}),
    "index": ({1}, {1}, {1}), "data": ({1}, {0, 1}, {0, 1}),
}
LOST_ENDS = {"keys": ({2}, {2}, {2}), "config": ({10}, {10}, {10}), "index": ({1}, {1}, {0}), "data": ({1}, {1}, {0, 1})}


def try_damaged(parent, backup, file, how, content):
    """Gives for each snapshot whether its restore was whole, partial or refused."""
    folder = pathlib.Path(tempfile.mkdtemp(dir=parent))
    copy = folder / "repository"
    shutil.copytree(backup.repository, copy, copy_function=os.link)
    (copy / file).unlink()
    if content is not None:
        (copy / file).write_bytes(content)

    kind, what = file.parts[0], f"{file}, {how}"
    deep, short, restored = (LOST_ENDS if content is None else ENDS)[kind]
    expect_ends_well(f"deep check, {what}", program("check", "--read-data", copy), deep)
    expect_ends_well(f"short check, {what}", program("check", copy), short)
    results = []
    for name in backup.wanted:
        run = program("restore", copy, name, folder / name)
        # A snapshot that can't be read is refused, and the other one is whole.
        expect_ends_well(f"restore, {what}", run, restored if kind != "snapshots" else {2} if file.name == name else {1})
        if run.returncode == 2 or kind in ("keys", "config"):
            expect(f"what is there, {what}", [path.name for path in folder.iterdir()], ["repository"])
            results.append("refused")
            continue
        lacking = expect_right_or_missing(f"restore, {what}", backup, name, run, folder / name)
        in_pack = backup.uses(name, backup.packs[file.name]) if kind == "data" else set()
        expect(f"no more is missing than the file had, {what}", lacking - in_pack, set())
        if kind == "data":
            expect(f"the status, {what}", run.returncode, int(bool(lacking)))
        if how in ("lost", "other"):
            expect(f"no less is missing than the file had, {what}", seen(in_pack) - lacking, set())
        results.append("partial" if lacking else "whole")
        remove(folder / (f"{name}.incomplete" if lacking else name))
    remove(folder)
    return results


def check_damage(parent, version, count):
    backup = Backup(parent, version)
    files = [path.relative_to(backup.repository) for path in backup.repository.rglob("*") if path.is_file()]
    trials = []
    for kind in ("keys", "config", "snapshots", "index", "data"):
        own = [file for file in files if file.parts[0] == kind]
        for i in range(count):
            file = own[i % len(own)]
            others = [(backup.repository / other).read_bytes() for other in own if other != file]
            trials.append((file, *damaged((backup.repository / file).read_bytes(), others, kind == "data")))
        if kind != "snapshots":
            # Nothing else in a repository tells of a snapshot, so its loss can't be seen.
            trials += [(file, "lost", None) for file in own]

    with ThreadPoolExecutor(12) as pool:
        ends = list(pool.map(lambda trial: try_damaged(parent, backup, *trial), trials))
    print(f"version {version}, {len(trials)} damaged repositories: what is missing is told, and all else is as it was in the source")
    results = {}
    for (file, how, _), end in zip(trials, ends):
        results.setdefault((file.parts[0], how), Counter()).update(end)
    for (kind, how), counts in sorted(results.items()):
        print(f"  {kind}, {how}: {counts['whole']} restores whole, {counts['partial']} partial, {counts['refused']} refused")
    remove(backup.repository)


# ---- Hostile repositories


def hostile_trees():
    """Each gets a `Forged`, adds its trees and gives the root and a change of the index."""
    same = lambda blobs: blobs
    names = ["..", ".", "", "/", "a/b", "../x", "/x", "a/../../x", "a\0b", "\\x2e\\x2e", "\\u002e.", "\\x2f", "a\\x00", "\\", "\\x2", "\\q",
             "\\ud800", "..\\U0000002fx"]
    for name in names:
        yield f"file {name!r}", 1, lambda it, name=name: (it.tree([node(name, "file", content=[it.blob("data", b"x")])]), same)
        yield f"folder {name!r}", 1, lambda it, name=name: (it.tree([node(name, "dir", subtree=it.tree([]))]), same)
        yield f"link {name!r}", 1, lambda it, name=name: (it.tree([node(name, "symlink", linktarget="..")]), same)

    link = node("a", "symlink", linktarget="../outside")
    for kind in ("dir", "file", "symlink"):
        for link_first in (True, False):
            def twice(it, kind=kind, link_first=link_first):
                inside = it.tree([node("x", "file", content=[it.blob("data", b"x")])])
                more = {"dir": {"subtree": inside}, "file": {"content": [it.blob("data", b"y")]}, "symlink": {"linktarget": "/"}}
                nodes = [link, node("a", kind, **more[kind])]
                return it.tree(nodes if link_first else nodes[::-1]), same
            yield f"a link and a {kind} with its name", 1, twice
    yield "a file twice", 1, lambda it: (it.tree([node("a", "file", content=[])] * 2), same)
    yield "links that lead out", 0, lambda it: (it.tree([link, node("b", "symlink", linktarget="/etc")]), same)

    yield "a name that is too long", 1, lambda it: (it.tree([node("x" * 256, "dir", subtree=it.tree([]))]), same)

    file = lambda **more: lambda it: (it.tree([node("a", "file", **({"content": [it.blob("data", b"x" * 100)]} | more))]), same)
    yield "a file without content", 0, file(content=None)
    yield "content that is no list", 1, file(content={})
    yield "content that is missing", 1, file(content=["0" * 64])
    yield "a hash that is too short", 1, file(content=["00"])
    yield "a hash in capitals", 1, file(content=["A" * 64])
    yield "a mode that is too large", 1, file(mode=1 << 40)
    yield "a time that does not exist", 1, file(mtime="2026-13-01T00:00:00Z")
    yield "an unknown type", 1, file(type="door")
    yield "a tree that is no JSON", 1, lambda it: (it.blob("tree", b"{" * 200_000), same)
    yield "deep JSON", 1, lambda it: (it.blob("tree", b"[" * 3_000_000), same)
    yield "a tree that is missing", 1, lambda it: ("0" * 64, same)

    def lying(**more):
        return lambda it: (it.tree([node("a", "file", content=[it.blob("data", b"x" * 100)])]), lambda blobs: [blobs[0] | more, *blobs[1:]])
    yield "a blob behind the pack's end", 1, lying(offset=1 << 40)
    yield "an offset at the end of all numbers", 1, lying(offset=(1 << 64) - 1)
    yield "an offset beyond them", 1, lying(offset=1 << 64)
    yield "a negative offset", 1, lying(offset=-1)
    yield "a blob of 4 GiB", 1, lying(length=(1 << 32) - 1)
    yield "a blob without bytes", 1, lying(length=0)
    yield "a blob without a tag", 1, lying(length=31)
    yield "a blob that is not compressed", 1, lying(uncompressed_length=(1 << 32) - 1)
    yield "a blob of another type", 1, lying(type="tree")

    def renamed(it):
        it.blob("data", b"x")
        return it.tree([node("a", "file", content=["0" * 64])]), lambda blobs: [blobs[0] | {"id": "0" * 64}, *blobs[1:]]
    yield "a blob under another name", 1, renamed


def check_missing_size(parent):
    repo = Forged(parent / "wrong-size", PASSWORD)
    blob = repo.blob("data", b"giraffe")
    pack = repo.close_pack()
    repo.finish(repo.tree([node("bad", "file", size=9, content=[blob], links=2)]))
    repo.pack_path(pack).unlink()
    run = program("restore", repo.folder, "latest", parent / "short")
    expect_ends_well("missing bytes and inconsistent size", run, {1})
    expect("what arrived", (parent / "short.incomplete" / "bad.damaged").read_bytes(), bytes(7))
    expect("length only", b"missing: the size of bad: it should have 9 bytes, and the index accounts for 7" in run.stdout, True)
    expect("no claim of success", b"is restored as a file" in run.stdout or b"which are restored" in run.stdout, False)
    remove(parent / "short.incomplete")
    remove(repo.folder)


def check_damaged_names(parent):
    repo = Forged(parent / "names", PASSWORD)
    blob = repo.blob("data", b"gone")
    pack = repo.close_pack()
    good = repo.blob("data", b"safe")
    long = "x" * 249
    files = [node(name, "file", mode=0o440, size=8, content=[good, blob], links=2, inode=3, device_id=1)
             for name in ("a", "b", long)]
    files += [node("a.damaged", "file", size=4, content=[good]),
              node("a.damaged-2", "symlink", linktarget="b"),
              node("a.damaged-3", "fifo")]
    repo.finish(repo.tree([node("box", "dir", mode=0o500, subtree=repo.tree(files))]))
    repo.pack_path(pack).unlink()
    for more in ([], ["--path", "/box/a"]):
        run = program("restore", *more, repo.folder, "latest", parent / "out")
        expect_ends_well("lost piece", run, {1})
        out = parent / "out.incomplete"
        folder = out if more else out / "box"
        names = [("a", "a.damaged-4")]
        if not more:
            # A deferred hard link can change the number assigned to the long name.
            fallback, = [p.name for p in folder.iterdir() if re.fullmatch(r"file-[0-9]+\.damaged", p.name)]
            names.extend([("b", "b.damaged"), (long, fallback)])
        for name, disk in names:
            saved = name if more else "box/" + name
            actual = disk if more else "box/" + disk
            line, = [line for line in run.stdout.splitlines() if line.startswith(b"missing: ") and
                     ("pieces of " + saved + ",").encode() in line]
            expect("actual name", line.rpartition(b", on disk: ")[2], actual.encode())
            path = folder / disk
            expect("contents", path.read_bytes(), b"safe" + bytes(4))
            marks = path.stat()
            expect("private", (marks.st_mode & 0o7777, marks.st_uid, marks.st_nlink), (0o600, os.geteuid(), 1))
            expect("no saved time", marks.st_mtime_ns == 1767323045000000000, False)
            expect("old name", (folder / name).exists(), False)
        if not more:
            expect("whole sibling", (folder / "a.damaged").read_bytes(), b"safe")
            expect("link sibling", os.readlink(folder / "a.damaged-2"), "b")
            expect("no hard link", (folder / "b.damaged").samefile(folder / "a.damaged-4"), False)
            expect("no success claim", b"is restored as a file" in run.stdout, False)
            folder.chmod(0o700)
        remove(out)
    remove(repo.folder)


def check_hostile(parent):
    count = 0
    for what, code, write in hostile_trees():
        folder = pathlib.Path(tempfile.mkdtemp(dir=parent))
        (folder / "outside").mkdir()
        it = Forged(folder / "repository", PASSWORD)
        it.finish(*write(it))
        before, outputs = contents(folder), (b"target", b"target.incomplete")
        # Whether a name is too long only shows when it is made.
        is_seen = code == 1 and "too long" not in what
        expect_ends_well(f"check of {what}", program("check", "--read-data", it.folder), {int(is_seen)})
        run = program("restore", it.folder, "latest", folder / "target")
        expect_ends_well(f"restore of {what}", run, {code})
        after = {path: entry for path, entry in contents(folder).items() if path.split(b"/")[1] not in outputs}
        expect_same(f"beside the target, {what}", after, before)
        remove(folder)
        count += 1
    print(f"{count} hostile repositories: nothing outside the target was touched")

    # Each tree has the next one twice, so there are 2^60 paths.
    it = Forged(parent / "wide", PASSWORD)
    tree = it.tree([])
    for _ in range(60):
        tree = it.tree([node("a", "dir", subtree=tree), node("b", "dir", subtree=tree)])
    it.finish(tree)
    expect("check of 2^60 paths", program("check", it.folder).returncode, 0)
    run = program("restore", it.folder, "latest", parent / "target")
    expect("restore of 2^60 paths", (run.returncode, str(2**61 - 1).encode() in run.stderr), (2, True))
    expect("what is there after 2^60 paths", [path.name for path in parent.iterdir()], ["wide"])
    remove(it.folder)


def check_costly_keys(parent):
    """Whoever can write into the folder can add a key file, without the password."""
    it = Forged(parent / "costly", PASSWORD)
    it.finish(it.tree([]))
    [cheap] = (it.folder / "keys").iterdir()

    def only_key(content):
        for path in (it.folder / "keys").iterdir():
            path.unlink()
        write_named(it.folder / "keys", content)

    # Those at the limit are taken, with a large table and with many small ones, and one more is not.
    honest = cheap.read_bytes()
    for n, r, p in (1 << 15, 8, 63), (1 << 12, 8, 508), (32, 1, 1 << 18):
        only_key(key_file(PASSWORD, n=n, r=r, p=p))
        expect(f"a key file with {n}, {r}, {p}", program("snapshots", it.folder).returncode, 0)
    for n, r, p in (1 << 15, 8, 64), (1 << 12, 8, 509), (32, 1, (1 << 18) + 1), (2, 1, 1 << 22), (1 << 22, 1, 1 << 22):
        settings = json.loads(honest) | {"N": n, "r": r, "p": p}
        only_key(json.dumps(settings).encode())
        started = time.monotonic()
        run = program("snapshots", it.folder)
        expect(f"a key file with {n}, {r}, {p}: {run.stderr}", (run.returncode, b"or for too much work" in run.stderr), (2, True))
        expect("how to open it", b"use restic to open the repository" in run.stderr, True)
        expect(f"{n}, {r}, {p} are refused before the work", time.monotonic() - started < 1, True)
    # Key files are tried by their names, and the costly one is tried first.
    (it.folder / "keys" / ("0" * 64)).write_bytes(json.dumps(settings).encode())
    write_named(it.folder / "keys", honest)
    expect("another key file opens it", program("snapshots", it.folder).returncode, 0)
    remove(it.folder)


numbers = [int(argument) for argument in sys.argv[1:-1]]
random.seed(numbers[0] if numbers else 1)
with tempfile.TemporaryDirectory() as parent:
    for version in (1, 2):
        check_damage(pathlib.Path(parent), version, numbers[1] if len(numbers) > 1 else 60)
    check_missing_size(pathlib.Path(parent))
    check_damaged_names(pathlib.Path(parent))
    check_hostile(pathlib.Path(parent))
    check_costly_keys(pathlib.Path(parent))
