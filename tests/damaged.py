"""Find every affected regular path and the most recent verified copy. Run damaged.py [scale|real] PROGRAM."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from forge import Forged, name_of, node
from helpers import PASSWORD, PROGRAM, contents, expect, expect_ends_well, program


def file(name, *ids, **kwargs):
    return node(name, "file", content=list(ids), **kwargs)


def report(repo, status=1):
    before = contents(repo)
    run = program("damaged", repo)
    expect_ends_well("damaged", run, [status])
    expect("read only", contents(repo), before)
    return run.stdout.splitlines()


def rows(lines):
    return [line for line in lines if line.startswith(b"affected: ")]


def copy_command(line, cwd, status=1, timeout=60):
    clean = {k: v for k, v in os.environ.items() if not k.startswith(("RESTIC_", "RATTLIC_"))}
    run = subprocess.run(["/bin/bash", "-c", line], cwd=cwd, env=clean, input=PASSWORD.encode(),
                         capture_output=True, timeout=timeout)
    expect_ends_well("copy printed command", run, [status])
    assert not (cwd / "oops").exists()
    return run.stdout


def check_copy(repo, lines, expected):
    before = contents(repo)
    with tempfile.TemporaryDirectory(dir=repo.parent) as directory:
        cwd = Path(directory)
        assert b" damaged --save " in lines[-1]
        output = copy_command(lines[-1], cwd)
        assert f"saved: {len(expected)} ".encode() in output
        target = cwd / "recovered"
        names = {os.fsencode(p.relative_to(target)): p.read_bytes() for p in target.rglob("*") if p.is_file()}
        expect("exact selection", names, expected)
    expect("read only", contents(repo), before)


def mixed(root):
    repo = root / "repository"
    r = Forged(repo, PASSWORD)
    lost = r.blob("data", b"gone")
    missing = r.close_pack()
    broken = r.blob("data", b"x")
    twin = r.blob("data", b"duplicated")
    intact = r.blob("data", b"ok", compressed=True)
    bad = r.close_pack()
    r.blob("data", b"duplicated", compressed=True)
    old = r.blob("data", b"old")
    r.close_pack()
    hidden = r.tree([file("unknown", lost)])
    lost_tree = r.close_pack()
    shared = r.tree([file("note", intact, broken, intact)])
    oldest = r.tree([file("a", old), file("b", old), file("d", old)])
    before = r.tree([file("a", intact, intact, size=4), file("b", broken), file("d", size=0)])
    after = r.tree([file("a", lost), file("b", intact), file("c", lost), file("d", old, size=0),
                    file("e", twin), file("f", intact), node("g", "dir", subtree=hidden),
                    node("left", "dir", subtree=shared), node("right", "dir", subtree=shared)])
    r.close_pack()
    r.snapshot(oldest, time="2024-01-01T00:00:00Z")
    first = r.snapshot(before, time="2026-01-01T01:00:00.000000001+01:00")
    r.snapshot(after, time="2026-01-01T00:00:01Z")
    last = r.snapshot(after, time="2026-01-01T00:00:02Z")
    # One good index omits a blob in a listed pack. The other index is lost.
    r.index([bad | {"blobs": bad["blobs"][:2]}, missing, lost_tree])
    (repo / "index" / r.index(r.packs)).write_bytes(b"damaged")
    r.pack_path(missing).unlink()
    r.pack_path(lost_tree).unlink()
    data = bytearray(r.pack_path(bad).read_bytes())
    for blob in bad["blobs"][:2]:
        data[blob["offset"]] ^= 1
    r.pack_path(bad).write_bytes(data)
    check = program("check", "--read-data", repo)
    expect_ends_well("deep check detects damage", check, [1])
    lines = report(repo)
    expect("one answer per path", rows(lines), [
        f"affected: /a  2026-01-01T00:00:00.000000001Z  {first}  h".encode(),
        f"affected: /b  2026-01-01T00:00:02Z  {last}  h".encode(),
        b"affected: /c  no verified copy",
        f"affected: /d  2026-01-01T00:00:00.000000001Z  {first}  h".encode(),
        b"affected: /left/note  no verified copy",
        b"affected: /right/note  no verified copy",
    ])
    assert any(b"/g " in line and last.encode() in line for line in lines), lines
    assert any(b"incomplete" in line for line in lines), lines
    check_copy(repo, lines, {
        f"{first}/a".encode(): b"okok", f"{last}/b".encode(): b"ok", f"{first}/d".encode(): b""})


def boundaries(root):
    r = Forged(root / "clean", PASSWORD)
    data = r.blob("data", b"same")
    r.finish(r.tree([file("file", data), file("nothing", size=0)]))
    expect("clean", rows(report(r.folder, 0)), [])
    # The encrypted bytes are intact. Neither the index nor the authenticated header
    # has the right plaintext hash. A tree with the same id is not file evidence.
    r = Forged(root / "hash", PASSWORD)
    tree = r.tree([])
    r.close_pack()
    r.blob("data", b"same")
    r.blobs[-1]["id"] = name_of(b"else")
    r.finish(r.tree([file("hash", name_of(b"else"), size=4), file("kind", tree),
                     file("size", size=1)]))
    expect("wrong hash, kind and size", rows(report(r.folder)), [
        b"affected: /hash  no verified copy", b"affected: /kind  no verified copy",
        b"affected: /size  no verified copy"])
    r = Forged(root / "ambiguous", PASSWORD)
    one = r.blob("data", b"only")
    r.finish(r.tree([file("a", one), file("a", one), file("b", one), node("b", "file", content=["bad"]),
                     file("c", "0" * 64), file("d", "bad"), file("../out", "bad")]))
    lines = report(r.folder)
    assert any(b"incomplete" in line for line in lines), lines
    expect("ambiguous names", rows(lines), [b"affected: /a  no verified copy",
                                           b"affected: /b  no verified copy", b"affected: /c  no verified copy",
                                           b"affected: /d  no verified copy"])
    (r.folder / "snapshots" / ("a" * 64)).write_bytes(b"bad")
    assert any(b"incomplete" in line for line in report(r.folder))


def redundant(root):
    r = Forged(root / "redundant", PASSWORD)
    piece = r.blob("data", b"yes")
    indexed = r.close_pack()
    leaf = r.tree([file("one", piece)])
    duplicate = node("same", "dir", subtree=leaf)
    before = r.snapshot(r.tree([duplicate]), time="2026-01-01T00:00:00Z")
    after = r.tree([duplicate, duplicate])
    r.close_pack()
    r.snapshot(after, time="2026-01-02T00:00:00Z")
    r.index(r.packs)
    # Index records still locate the intact bytes when the pack header is lost.
    path = r.pack_path(indexed)
    path.write_bytes(path.read_bytes()[:-4])
    lines = report(r.folder)
    expect("ambiguous ancestor cannot supply the copy", rows(lines), [
        f"affected: /same/one  2026-01-01T00:00:00Z  {before}  h".encode()])
    assert any(b"incomplete:" in line for line in lines)

    r = Forged(root / "headers", PASSWORD)
    piece = r.blob("data", b"intact")
    r.finish(r.tree([file("found", piece)]))
    index, = (r.folder / "index").iterdir()
    index.write_bytes(b"short")
    lines = report(r.folder)
    expect("an index loss can spare all the files", rows(lines), [])
    assert any(b"fault:" in line for line in lines)


def replay(root):
    repo = root / "repo ' $(touch oops) \n"
    r = Forged(repo, PASSWORD)
    a = r.blob("data", b"first")
    z = r.blob("data", b"last", compressed=True)
    made = r.close_pack()
    gone = "4" * 64
    # On one date /x is a file. On another it contains a file.
    odd = r"price $1\n\xff"
    sub = r.tree([file(odd, z, size=4)])
    bad = r.tree([file(odd, gone)])
    first = r.snapshot(r.tree([file("empty", size=0), file("x", a, z, a, size=14)]), time="2026-01-01T00:00:00Z")
    r.snapshot(r.tree([file("empty", gone), file("x", gone), file("y", gone)]), time="2026-01-02T00:00:00Z")
    r.snapshot(r.tree([node("x", "dir", subtree=bad)]), time="2026-01-03T00:00:00Z")
    recent = r.tree([node("x", "dir", subtree=sub), file("unaffected", z)])
    same = [r.snapshot(recent, time="2026-01-04T00:00:00Z", hostname="another host") for _ in range(2)]
    r.close_pack()
    r.index(r.packs)
    before = contents(repo)
    lines = report(repo)
    assert any(b"across hosts" in line for line in lines), lines
    assert any(max(same).encode() in line for line in rows(lines)), lines
    command, = [line.strip() for line in lines if b" damaged --save " in line]
    digest = command.split(b" --save ")[1].split()[0].decode()
    assert len(digest) == 64
    target = root / "recovered"

    clean = {k: v for k, v in os.environ.items() if not k.startswith(("RESTIC_", "RATTLIC_"))}
    wrapper = Path(__file__).resolve().parents[1] / "programs" / "rattlic" / "rattlic.sh"
    wrapped = subprocess.run(["/bin/sh", wrapper, "damaged", repo], input=PASSWORD.encode(), capture_output=True,
                             env=clean | {"RATTLIC": str(Path(PROGRAM).resolve())}, timeout=60)
    expect_ends_well("wrapper", wrapped, [1])
    wrapper_line, = [line.strip() for line in wrapped.stdout.splitlines() if b" damaged --save " in line]
    assert b"rattlic.sh" in wrapper_line
    assert digest.encode() in wrapper_line

    def refuse(path, key=digest):
        run = program("damaged", "--save", key, "--to", path, "--", repo)
        expect_ends_well("refused", run, [2])
        assert not Path(str(path) + ".incomplete").exists()

    refuse(repo / "inside")
    refuse(target, "all")
    refuse(target, "0" * 64)
    refuse(target, digest[:12])
    link = root / "linked"
    link.symlink_to(root)
    refuse(link / "outside")
    assert not target.exists()
    output = copy_command(command, root)
    assert b"saved: 3" in output
    names = {os.fsencode(p.relative_to(target)): p.read_bytes() for p in target.rglob("*") if p.is_file()}
    expect("exact selection", names, {
        f"{first}/empty".encode(): b"", f"{first}/x".encode(): b"firstlastfirst",
        max(same).encode() + b"/x/price $1\n\xff": b"last"})
    saved = contents(target)
    copy_command(wrapper_line, root, 2)
    expect("no overwrite", contents(target), saved)
    expect("read only", contents(repo), before)
    # Even a return to the same bytes at a new date changes the required snapshot.
    r.snapshot(recent, time="2026-01-05T00:00:00Z")
    refuse(root / "later")
    assert not (root / "later").exists()
    r.pack_path(made).unlink()
    refuse(root / "lost")
    assert not (root / "lost").exists()
    assert not any(b" damaged --save " in line for line in report_without_empty(root))


def report_without_empty(root):
    r = Forged(root / "none", PASSWORD)
    r.finish(r.tree([file("a", "1" * 64)]))
    return report(r.folder)


def interrupted(root):
    """Change the repository at the first mkdirat, after the selection was accepted."""
    import errno
    from watched import path_of, watched

    r = Forged(root / "changing", PASSWORD)
    good = r.blob("data", b"verified")
    pack = r.close_pack()
    bad = r.snapshot(r.tree([file("one", "f" * 64)]), time="2025-01-01T00:00:00Z")
    r.finish(r.tree([file("one", good)]))
    command, = [line for line in report(r.folder) if b" damaged --save " in line]
    digest = command.split(b" --save ")[1].split()[0].decode()
    # Drop a snapshot during the scan. Even the remaining readable copy must have no command.
    snap = r.folder / "snapshots" / bad
    original = snap.read_bytes()

    def disappear(process, descriptor, *_):
        if snap.exists() and Path(path_of(process, descriptor)) == r.pack_path(pack):
            snap.unlink()

    changed = watched([PROGRAM, "damaged", r.folder], 17, disappear, PASSWORD.encode())
    expect_ends_well("repository changed", changed, [1])
    assert b"listing changed" in changed.stdout and b" damaged --save " not in changed.stdout
    assert not snap.exists()
    snap.write_bytes(original)

    args = [PROGRAM, "damaged", "--save", digest, "--to"]
    # An index being copied is visible before it has its final name.
    arriving = r.folder / "index" / ("a" * 64 + ".partial")

    def start_copy(process, descriptor, *_):
        if not arriving.exists() and Path(path_of(process, descriptor)) == r.pack_path(pack):
            arriving.write_bytes(b"half")

    copying = root / "copying"
    changed = watched([*args, copying, r.folder], 17, start_copy, PASSWORD.encode())
    assert arriving.exists()
    expect_ends_well("index copy started during recovery", changed, [2])
    assert b"listing changed" in changed.stdout
    assert not copying.exists() and not (root / "copying.incomplete").exists()
    arriving.unlink()

    target = root / "late"
    part = root / "late.incomplete"
    with open("/dev/full", "wb") as full:
        refused = subprocess.run([*args, target, r.folder], input=PASSWORD.encode(), stderr=subprocess.PIPE,
                                 stdout=full, timeout=60, env={k: v for k, v in os.environ.items() if not k.startswith("RESTIC_")})
    expect("failed report", refused.returncode, 2)
    assert not target.exists() and not part.exists()

    fail = root / "full"
    sync = watched([*args, fail, r.folder], 74, lambda *_: errno.ENOSPC, PASSWORD.encode())
    expect_ends_well("full disk", sync, [2])
    assert not fail.exists()
    assert not list((root / "full.incomplete").rglob("one"))

    # Without an exclusive rename of the final folder, leave the contents staged.
    no_rename = root / "unsupported"
    failed = watched([*args, no_rename, r.folder], 316, lambda *_: errno.EINVAL, PASSWORD.encode())
    expect_ends_well("mount without exclusive rename", failed, [2])
    assert not no_rename.exists()
    saved, = (root / "unsupported.incomplete").rglob("one")
    expect("completed before rename", saved.read_bytes(), b"verified")

    def corrupt(*_):
        path = r.pack_path(pack)
        path.write_bytes(b"!" * path.stat().st_size)

    late = watched([*args, target, r.folder], 258, corrupt, PASSWORD.encode())
    expect_ends_well("late pack damage", late, [2])
    assert not target.exists() and part.is_dir()
    assert not list(part.rglob("one"))


def real(root):
    """Let restic write both snapshots, then lose the data pack it added for the second."""
    repo = root / "restic"
    src = root / "work"
    src.mkdir()
    file = src / "letter with spaces"
    restic = os.environ.get("RESTIC_PROGRAM") or shutil.which("restic")
    assert restic and os.path.isabs(restic)

    clean = {k: v for k, v in os.environ.items() if not k.startswith("RESTIC_")}

    def run(*args):
        return subprocess.run([restic, "--no-cache", "-r", str(repo), *args], cwd=src,
                              env=clean | {"RESTIC_PASSWORD": PASSWORD, "TZ": "UTC"},
                              capture_output=True, check=True, timeout=120).stdout

    run("init", "--repository-version", "2")
    file.write_bytes(b"first")
    run("backup", "--host", "office", "--time", "2026-01-01 00:00:00", ".")
    file.write_bytes(b"second")
    run("backup", "--host", "office", "--time", "2026-01-02 00:00:00", ".")
    first = min(json.loads(run("snapshots", "--json")), key=lambda snap: snap["time"])["id"]
    expect("intact restic backup", rows(report(repo, 0)), [])
    packs = (pack for index in (repo / "index").iterdir() for pack in json.loads(run("cat", "index", index.name))["packs"])
    pack = next(pack["id"] for pack in packs if any(blob["id"] == name_of(b"second") for blob in pack["blobs"]))
    (repo / "data" / pack[:2] / pack).unlink()
    lines = report(repo)
    expect("restic backup", rows(lines), [
        f"affected: '/letter with spaces'  2026-01-01T00:00:00Z  {first}  office".encode()])
    check_copy(repo, lines, {f"{first}/letter with spaces".encode(): b"first"})


def scale(root):
    """200 different roots. Ten of 100 data packs vanish. Compare every row."""
    import resource
    import time

    r = Forged(root / "scale", PASSWORD)
    alternate = r.blob("data", b"other")
    r.close_pack()
    damaged, regular, changed, moving = [], [], [], []
    for group in range(100):
        ids = [r.blob("data", f"{group:02}/{i:04}".encode().ljust(4096, b".")) for i in range(1000)]
        if group == 1:
            moving = ids
        nodes = [file(f"f{i:04}", piece, size=4096) for i, piece in enumerate(ids)]
        pack = r.close_pack()
        folder = f"d{group:02}"
        tree = r.tree(nodes)
        regular.append(node(folder, "dir", subtree=tree))
        if group % 10 == 0:
            damaged.append(r.pack_path(pack))
            for i in range(500):
                nodes[i] = file(f"f{i:04}", alternate, size=5)
            tree = r.tree(nodes)
        changed.append(node(folder, "dir", subtree=tree))
        r.close_pack()
    for i in range(200):
        stamp = f"2026-01-01T00:{i // 60:02}:{i % 60:02}Z"
        # One percent of paths change on each date. The rest share directory listings.
        dirs = list(changed if i < 100 else regular)
        rotated = moving[i:] + moving[:i]
        tree = r.tree([file(f"f{j:04}", piece, size=4096) for j, piece in enumerate(rotated)])
        dirs[1] = node("d01", "dir", subtree=tree)
        snap = r.snapshot(r.tree(dirs), time=stamp)
        if i == 99:
            source = snap
            latest = f"{stamp}  {source}  h"
    r.close_pack()
    r.index(r.packs)
    for pack in damaged:
        pack.unlink()
    wanted = [f"affected: /d{group:02}/f{i:04}  {latest if i < 500 else 'no verified copy'}".encode()
              for group in range(0, 100, 10) for i in range(1000)]
    start = time.monotonic()
    result = subprocess.run([PROGRAM, "damaged", r.folder], input=PASSWORD.encode(), capture_output=True,
                            env={k: v for k, v in os.environ.items() if not k.startswith("RESTIC_")}, timeout=600)
    elapsed = time.monotonic() - start
    rss = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    expect_ends_well("full scan", result, [1])
    lines = result.stdout.splitlines()
    for n, (actual, expected) in enumerate(zip(rows(lines), wanted, strict=True)):
        expect(f"row {n}", actual, expected)
    print(f"100,000 files, 200 snapshots, ten lost packs, {len(wanted)} answers in {elapsed:.2f}s, peak {rss} KiB")
    assert b" damaged --save " in lines[-1]
    start = time.monotonic()
    output = copy_command(lines[-1], root, timeout=600)
    elapsed = time.monotonic() - start
    assert b"saved: 5000 " in output
    target = root / "recovered"
    names = {str(p.relative_to(target)): p.read_bytes() for p in target.rglob("*") if p.is_file()}
    assert names == {f"{source}/d{group:02}/f{i:04}": b"other" for group in range(0, 100, 10) for i in range(500)}
    print(f"Rechecked and recovered 5,000 files in {elapsed:.2f}s")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        if sys.argv[1:-1] == ["scale"]:
            scale(root)
        elif sys.argv[1:-1] == ["real"]:
            real(root)
        else:
            mixed(root)
            boundaries(root)
            redundant(root)
            replay(root)
            interrupted(root)
            real(root)
    print("damaged paths and verified snapshots passed")
