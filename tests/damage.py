"""Damages repositories, writes hostile ones, and makes system calls fail. The program must give the right files or say why not.

Usage: tests/damage.py [SEED [COUNT]] SNAPSHOT_STORE, where COUNT is how often each kind of file is damaged.
"""

import base64
import errno
import json
import os
import pathlib
import random
import shutil
import sys
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor

from forge import Forged, key_file, name_of
from helpers import PASSWORD, contents, expect, expect_same, program, remove, restic

PWRITE64, FCHMOD, SYNCFS, UTIMENSAT = 18, 91, 306, 280
FAILING_CALL = pathlib.Path(__file__).with_name("failing_call.py")


def expect_ends_well(what, run, codes):
    """No signal, no panic, and a reason if it failed."""
    if run.returncode not in codes or b"panic" in run.stderr or (run.returncode == 2 and not run.stderr):
        sys.exit(f"{what}: ended with {run.returncode}\n{run.stdout[-500:]}\n{run.stderr[-500:]}")


# ---- Damage


def make_repository(parent, version):
    """A repository of restic with a key file that opens fast, and what its two snapshots restore."""
    source, repository = parent / "source", parent / "repository"
    (source / "folder").mkdir(parents=True)
    for i in range(12):
        (source / "folder" / str(i)).write_bytes(random.choice([random.randbytes, lambda n: b"a line\n" * (n // 7)])(i * 300))
    (source / "larger").write_bytes(random.randbytes(1_500_000))
    os.symlink("larger", source / "link")
    restic(repository, "init", "--repository-version", version)
    restic(repository, "backup", "source", cwd=parent)
    (source / "folder" / "3").write_bytes(b"changed")
    restic(repository, "backup", "source", cwd=parent)

    names = [snapshot["id"] for snapshot in json.loads(restic(repository, "snapshots", "--json"))]
    master = json.loads(restic(repository, "cat", "masterkey"))
    keys = b"".join(map(base64.b64decode, (master["encrypt"], master["mac"]["k"], master["mac"]["r"])))
    shutil.rmtree(repository / "keys")
    fast = key_file(PASSWORD, keys)
    (repository / "keys").mkdir()
    (repository / "keys" / name_of(fast)).write_bytes(fast)

    restored = {}
    for name in names:
        run = program("restore", repository, name, parent / "right")
        expect("the restore", run.returncode, 0)
        restored[name] = contents(parent / "right")
        remove(parent / "right")
    return repository, restored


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


def try_damaged(parent, repository, restored, file, content):
    """Returns how check and restore ended."""
    folder = pathlib.Path(tempfile.mkdtemp(dir=parent))
    copy = folder / "repository"
    shutil.copytree(repository, copy, copy_function=os.link)
    (copy / file).unlink()
    if content is not None:
        (copy / file).write_bytes(content)

    everything = program("check", "--read-data", copy)
    expect_ends_well(f"check of damaged {file}", everything, {1, 2})
    expect_ends_well(f"short check of damaged {file}", program("check", copy), {0, 1, 2})
    codes = []
    for name, wanted in restored.items():
        run = program("restore", copy, name, folder / name)
        expect_ends_well(f"restore with damaged {file}", run, {0, 2})
        if run.returncode == 0:
            expect_same(f"restored with damaged {file}", contents(folder / name), wanted)
        codes.append(run.returncode)
    remove(folder)
    return everything.returncode, tuple(codes)


def check_damage(parent, version, count):
    repository, restored = make_repository(parent, version)
    files = [path.relative_to(repository) for path in repository.rglob("*") if path.is_file()]
    trials = []
    for kind in ("keys", "config", "snapshots", "index", "data"):
        own = [file for file in files if file.parts[0] == kind]
        for i in range(count):
            file = own[i % len(own)]
            others = [(repository / other).read_bytes() for other in own if other != file]
            trials.append((kind, file, *damaged((repository / file).read_bytes(), others, kind == "data")))
        if kind != "snapshots":
            # Nothing else in a repository tells of a snapshot, so its loss can't be seen.
            trials += [(kind, file, "lost", None) for file in own]

    with ThreadPoolExecutor(12) as pool:
        ends = list(pool.map(lambda trial: try_damaged(parent, repository, restored, trial[1], trial[3]), trials))
    print(f"version {version}, {len(trials)} damaged repositories: always the right files or an error")
    for (kind, how), number in sorted(Counter((trial[0], trial[2]) for trial in trials).items()):
        restores = [code for trial, end in zip(trials, ends) if (trial[0], trial[2]) == (kind, how) for code in end[1]]
        print(f"  {kind}, {how}: {number} times, check saw each, {restores.count(0)} of {len(restores)} restores still right")
    remove(repository)
    remove(parent / "source")


# ---- Hostile repositories


def node(name, kind, **more):
    return {"name": name, "type": kind, "mode": 0o755, "mtime": "2026-01-02T03:04:05Z"} | more


def hostile_trees():
    """Each gets a `Forged`, adds its trees and gives the root and a change of the index."""
    same = lambda blobs: blobs
    names = ["..", ".", "", "/", "a/b", "../x", "/x", "a/../../x", "a\0b", "\\x2e\\x2e", "\\u002e.", "\\x2f", "a\\x00", "\\", "\\x2", "\\q",
             "\\ud800", "..\\U0000002fx"]
    for name in names:
        yield f"file {name!r}", 2, lambda it, name=name: (it.tree([node(name, "file", content=[it.blob("data", b"x")])]), same)
        yield f"folder {name!r}", 2, lambda it, name=name: (it.tree([node(name, "dir", subtree=it.tree([]))]), same)
        yield f"link {name!r}", 2, lambda it, name=name: (it.tree([node(name, "symlink", linktarget="..")]), same)

    link = node("a", "symlink", linktarget="../outside")
    for kind in ("dir", "file", "symlink"):
        for link_first in (True, False):
            def twice(it, kind=kind, link_first=link_first):
                inside = it.tree([node("x", "file", content=[it.blob("data", b"x")])])
                more = {"dir": {"subtree": inside}, "file": {"content": [it.blob("data", b"y")]}, "symlink": {"linktarget": "/"}}
                nodes = [link, node("a", kind, **more[kind])]
                return it.tree(nodes if link_first else nodes[::-1]), same
            yield f"a link and a {kind} with its name", 2, twice
    yield "a file twice", 2, lambda it: (it.tree([node("a", "file", content=[])] * 2), same)
    yield "links that lead out", 0, lambda it: (it.tree([link, node("b", "symlink", linktarget="/etc")]), same)

    def nested(it):
        tree = it.tree([])
        for _ in range(3000):
            tree = it.tree([node("d" * 200, "dir", subtree=tree)])
        return tree, same
    yield "a path that is too long", 2, nested

    file = lambda **more: lambda it: (it.tree([node("a", "file", **({"content": [it.blob("data", b"x" * 100)]} | more))]), same)
    yield "a file without content", 0, file(content=None)
    yield "content that is no list", 2, file(content={})
    yield "content that is missing", 2, file(content=["0" * 64])
    yield "a hash that is too short", 2, file(content=["00"])
    yield "a hash in capitals", 2, file(content=["A" * 64])
    yield "a mode that is too large", 2, file(mode=1 << 40)
    yield "a time that does not exist", 2, file(mtime="2026-13-01T00:00:00Z")
    yield "an early time", 0, file(mtime="0001-01-01T00:00:00Z")
    yield "a late time", 0, file(mtime="9999-12-31T23:59:59.999999999-23:59")
    yield "an unknown type", 2, file(type="door")
    yield "a tree that is no JSON", 2, lambda it: (it.blob("tree", b"{" * 200_000), same)
    yield "deep JSON", 2, lambda it: (it.blob("tree", b"[" * 3_000_000), same)
    yield "a tree that is missing", 2, lambda it: ("0" * 64, same)

    def lying(**more):
        return lambda it: (it.tree([node("a", "file", content=[it.blob("data", b"x" * 100)])]), lambda blobs: [blobs[0] | more, *blobs[1:]])
    yield "a blob behind the pack's end", 2, lying(offset=1 << 40)
    yield "an offset at the end of all numbers", 2, lying(offset=(1 << 64) - 1)
    yield "an offset beyond them", 2, lying(offset=1 << 64)
    yield "a negative offset", 2, lying(offset=-1)
    yield "a blob of 4 GiB", 2, lying(length=(1 << 32) - 1)
    yield "a blob without bytes", 2, lying(length=0)
    yield "a blob without a tag", 2, lying(length=31)
    yield "a blob that is not compressed", 2, lying(uncompressed_length=(1 << 32) - 1)
    yield "a blob of another type", 2, lying(type="tree")

    def renamed(it):
        it.blob("data", b"x")
        return it.tree([node("a", "file", content=["0" * 64])]), lambda blobs: [blobs[0] | {"id": "0" * 64}, *blobs[1:]]
    yield "a blob under another name", 2, renamed


def check_hostile(parent):
    count = 0
    for what, code, write in hostile_trees():
        folder = pathlib.Path(tempfile.mkdtemp(dir=parent))
        (folder / "outside").mkdir()
        it = Forged(folder / "repository", PASSWORD)
        it.finish(*write(it))
        before = {path: entry for path, entry in contents(folder).items()}
        # Whether names clash or are too long only shows when they are made.
        is_seen = code == 2 and not any(word in what for word in ("with its name", "twice", "too long"))
        expect_ends_well(f"check of {what}", program("check", "--read-data", it.folder), {int(is_seen)})
        run = program("restore", it.folder, "latest", folder / "target")
        expect_ends_well(f"restore of {what}", run, {code})
        after = {path: entry for path, entry in contents(folder).items() if not path.startswith(b"/target")}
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
    remove(it.folder)


# ---- Failing system calls


def check_failing_calls(parent):
    it = Forged(parent / "repository", PASSWORD)
    pieces = [it.blob("data", random.randbytes(700_000)) for _ in range(4)]
    nodes = [node("a", "file", content=pieces), node("b", "symlink", linktarget="a"), node("c", "dir", subtree=it.tree([]))]
    it.finish(it.tree(nodes))

    for call, error, argument, least, named in [
        (PWRITE64, errno.ENOSPC, 3, 1_400_000, "/a"), (PWRITE64, errno.EIO, 3, 0, "/a"), (FCHMOD, errno.EPERM, 1, 0, "/a"),
        (UTIMENSAT, errno.EPERM, 0, 0, "/a"), (SYNCFS, errno.EIO, 0, 0, "target"),
    ]:
        before = [sys.executable, FAILING_CALL, *map(str, (call, error, argument, least))]
        run = program("restore", it.folder, "latest", parent / "target", before=before)
        expect(f"system call {call} fails", run.returncode, 2)
        message = run.stderr.decode()
        expect(f"the message for {call}", (str(parent / "target") in message, named in message), (True, True))
        remove(parent / "target")

    small = parent / "small"
    small.mkdir()
    script = f'mount -t tmpfs -o size=2m none "{small}" && exec "$@"'
    before = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", script, "sh"]
    run = program("restore", it.folder, "latest", small / "target", before=before)
    expect("a full disk", (run.returncode, os.strerror(errno.ENOSPC) in run.stderr.decode()), (2, True))

    target = parent / "target"
    target.mkdir()
    run = program("restore", it.folder, "latest", target)
    expect("a target that exists", (run.returncode, contents(target)), (2, {}))
    print("failing writes, a failing sync and a full disk are all told")


numbers = [int(argument) for argument in sys.argv[1:-1]]
random.seed(numbers[0] if numbers else 1)
with tempfile.TemporaryDirectory() as parent:
    for version in (1, 2):
        check_damage(pathlib.Path(parent), version, numbers[1] if len(numbers) > 1 else 60)
    check_hostile(pathlib.Path(parent))
    check_failing_calls(pathlib.Path(parent))
