"""One path across snapshots. Run versions.py [real1|real2|damage|output|export|paths|sizes|large] PROGRAM."""

import errno
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from forge import Forged, node
from helpers import PASSWORD, expect, expect_ends_well, program
from watched import watched

P = str(Path(sys.argv[-1]).resolve(strict=True))
RESTIC = os.environ.get("RESTIC_PROGRAM") or shutil.which("restic")
FILE = "my thesis.docx"
LINE = re.compile(rb"^([0-9a-f]{64})  first (\S+)  last (\S+)  (\d+|\?) bytes  (.*?)  ", re.M)


def run(repo, path, *args, status=0):
    answer = program("versions", repo, path, *args)
    expect_ends_well(str(args), answer, [status])
    return answer.stdout


def restic(repo, *args):
    assert RESTIC and os.path.isabs(RESTIC)
    return subprocess.run([RESTIC, "--no-cache", "-r", str(repo), *args], env=os.environ | {"RESTIC_PASSWORD": PASSWORD, "TZ": "UTC"},
                          capture_output=True, check=True, timeout=90).stdout


def real(root, version):
    """The file name, directory and bytes all come from restic's own restores."""
    repo = root / "repo"
    restic(repo, "init", "--repository-version", str(version))
    # A later edit has the same length and mtime. A returns after B. Then touch A and save an empty file.
    old, new = root / "old school", root / "now"
    old.mkdir()
    original = b"chapter one"
    changes = [original, b"chapter two", original, original, b"", b"x" * 9_000_000 + b"end"]
    expected = {}
    for i, data in enumerate(changes, start=1):
        if i == 3:
            old.rename(new)
        file = (new if i >= 3 else old) / FILE
        file.write_bytes(data)
        os.utime(file, (100, 101 if i == 4 else 100))
        other = file.parent / "twin"
        other.mkdir(exist_ok=True)
        (other / FILE).write_bytes(b"wrong")
        out = restic(repo, "backup", "--force", "--json", "--time", f"2025-01-{i:02} 12:00:00", str(file.parent))
        snap = json.loads(out.splitlines()[-1])["snapshot_id"]
        target = root / f"reference-{i}"
        restic(repo, "restore", snap, "--target", str(target))
        expected[(target / file.relative_to("/")).read_bytes()] = i
    args = ("--also", old / FILE)
    path = new / FILE
    output = run(repo, path, *args)
    rows = LINE.findall(output)
    expect("four contents", len(rows), 4)
    expect("newest first and a return to A", [(int(first[8:10]), int(last[8:10]), int(size)) for _, first, last, size, _ in rows],
           [(6, 6, len(changes[-1])), (5, 5, 0), (1, 4, 11), (2, 2, 11)])
    expect("all present", {state for *_, state in rows}, {b"present (unchecked)"})
    target = root / "copies"
    answer = run(repo, path, *args, "--save", "all", "--to", target)
    expect("issued names", answer.count(b"saved: "), 4)
    expect("every version as restored by restic", {p.read_bytes() for p in target.iterdir()}, set(expected))
    for key, _, last, _, _ in rows:
        name = key[:16].decode() + "-" + FILE
        expect("which copy", expected[(target / name).read_bytes()], int(last[8:10]))
    for i, (key, _, last, _, _) in enumerate(rows):
        one = root / f"one-{i}"
        run(repo, path, *args, "--save", key.decode(), "--to", one)
        expect("chosen by id", [expected[p.read_bytes()] for p in one.iterdir()], [int(last[8:10])])
    print(f"restic v{version}: six restores, four contents, chosen copy and all matched")


def sample(root):
    repo = Forged(root / "repo", PASSWORD)
    a, b = [repo.blob("data", value) for value in (b"a", b"b")]
    data = repo.close_pack()
    good = repo.blob("data", b"old")
    repo.close_pack()
    snaps = []
    for i, (pieces, size) in enumerate([([good], 3), ([a, b], 2), ([b, a], 2), ([a, b, a], 3), ([a, b], 2)]):
        tree = repo.tree([node(FILE, "file", content=pieces, size=size)])
        snaps.append(repo.snapshot(tree, time=f"2026-01-02T03:04:05.{i}Z"))
    repo.close_pack()
    repo.index(repo.packs)
    return repo, repo.pack_path(data), snaps


def damage(root):
    repo, pack, snaps = sample(root)
    r = repo.folder
    path = "./" + FILE
    rows = LINE.findall(run(r, path))
    expect("ordered lists, duplicate pieces", len(rows), 4)
    expect("exact time", rows[0][1:3], (b"2026-01-02T03:04:05.1Z", b"2026-01-02T03:04:05.4Z"))
    snap = r / "snapshots" / snaps[0]
    content = snap.read_bytes()
    snap.write_bytes(b"cut")
    partial = run(r, path, status=1)
    assert snaps[0].encode() in partial and b"fault:" in partial
    expect("readable snapshots remain", len(LINE.findall(partial)), 3)
    snap.write_bytes(content)
    temporary = snap.with_name(snap.name + ".partial")
    temporary.write_bytes(b"half")
    assert b"not finished:" in run(r, path, status=1)
    temporary.unlink()
    # Remove a snapshot after it has been read but before the last directory listing.
    def vanish(process, descriptor, *_):
        if snap.exists() and Path(os.readlink(f"/proc/{process}/fd/{descriptor}")) == pack:
            snap.unlink()
    changed = watched([P, "versions", r, path], 17, vanish, PASSWORD.encode())
    expect_ends_well("snapshots changed", changed, [1])
    assert b"snapshot listing changed" in changed.stdout and not snap.exists()
    snap.write_bytes(content)
    original = pack.read_bytes()
    # Even a corrupt tail must not direct a read into an indexed payload.
    boundary = sum(blob["length"] for blob in repo.packs[0]["blobs"])
    def observe(process, descriptor, buffer, count, offset, *_):
        if Path(os.readlink(f"/proc/{process}/fd/{descriptor}")) == pack:
            assert offset >= boundary, (offset, count, boundary)
    for bad in (original[:boundary], original[:-4] + (len(original) - 4).to_bytes(4, "little")):
        pack.write_bytes(bad)
        result = watched([P, "versions", r, path], 17, observe, PASSWORD.encode())
        expect_ends_well("bad header length", result, [1])
        expect("all lines remain", len(LINE.findall(result.stdout)), 4)
    pack.write_bytes(bytes([original[0] ^ 1]) + original[1:])
    expect("metadata cannot tell", LINE.findall(run(r, path)), rows)
    check = run(r, path, "--read-data", status=1)
    expect("damaged bytes", [state for *_, state in LINE.findall(check)], [b"unreadable"] * 3 + [b"verified"])
    out = root / "only-good"
    answer = run(r, path, "--save", "all", "--to", out, status=1)
    expect("failures", answer.count(b"missing:"), 3)
    expect("no partials", [p.read_bytes() for p in out.iterdir()], [b"old"])
    header_only = original[:-5] + bytes([original[-5] ^ 1]) + original[-4:]
    pack.write_bytes(header_only)
    recovered = root / "header-only"
    run(r, path, "--save", "all", "--to", recovered, status=1)
    expect("undamaged payloads despite a bad header", {p.read_bytes() for p in recovered.iterdir()}, {b"old", b"ab", b"ba", b"aba"})
    for bad in [original[:-20], header_only, None]:
        if bad is None:
            pack.unlink()
        else:
            pack.write_bytes(bad)
        rows = LINE.findall(run(r, path, status=1))
        expect("still listed", [state for *_, state in rows], [b"missing or uncertain"] * 3 + [b"present (unchecked)"])
    pack.write_bytes(original)
    for index in (r / "index").iterdir():
        index.unlink()
    expect("no index", len(LINE.findall(run(r, path, "--read-data"))), 4)
    gap = Forged(root / "gap", PASSWORD)
    for i in range(3):
        piece = gap.blob("data", bytes([i]))
        gap.close_pack()
        tree = gap.tree([node(FILE, "file", content=[piece], size=1)])
        current = gap.snapshot(tree, time=f"2025-01-0{i+1}T12:00:00Z")
        place = gap.close_pack()
        if i == 1:
            missing, snapshot = place, current
    gap.index(gap.packs)
    gap.pack_path(missing).unlink()
    partial = run(gap.folder, path, status=1)
    assert snapshot.encode() in partial and b"fault:" in partial
    expect("before and after the gap", [row[1][:10] for row in LINE.findall(partial)], [b"2025-01-03", b"2025-01-01"])
    print("damage: snapshot, unfinished, payload, truncation, header, lost pack, lost index, lost tree")


def sizes(root):
    """An omitted or conflicting size must not erase the other sightings' lengths."""
    for i, (lengths, status, recover) in enumerate([
        ([None, 9], 1, False), ([9, 8], 1, False), ([None, 3], 0, True),
        ([None, None], 0, True), ([3, 9], 1, True), ([9, 8, 3], 1, True),
    ]):
        repo = Forged(root / f"repo{i}", PASSWORD)
        piece = repo.blob("data", b"abc")
        for day, size in enumerate(lengths, 1):
            entry = node(FILE, "file", content=[piece])
            if size is not None:
                entry["size"] = size
            repo.snapshot(repo.tree([entry]), time=f"2026-01-{day:02}T00:00:00Z")
        repo.close_pack()
        repo.index(repo.packs)
        for flags in [(), ("--read-data",)]:
            target = root / f"out{i}-{len(flags)}"
            result = run(repo.folder, FILE, *flags, "--save", "all", "--to", target, status=status)
            expect("copies with a supported size", [p.read_bytes() for p in target.iterdir()], [b"abc"] if recover else [])
            if status:
                assert b"fault:" in result
            if status and recover:
                expect("cannot vouch for the last sighting", LINE.findall(result)[0][-1],
                       b"conflicting sizes" if flags else b"missing or uncertain")
            if not recover:
                assert b"missing:" in result and b"verified" not in result and b"present (unchecked)" not in result


def paths(root):
    repo = Forged(root / "repo", PASSWORD)
    text = repo.blob("data", b"right")
    other = repo.blob("data", b"other")
    def file(name, piece=text):
        return node(name, "file", size=5, content=[piece])
    def link(name, to):
        return node(name, "symlink", linktarget=to)
    def folder(name, tree):
        return node(name, "dir", subtree=tree)
    nested = repo.tree([file("two\\nlines"), link("up", "../documents/two\nlines")])
    repo.finish(repo.tree([link("abs", "/documents/two\nlines"), link("dangling", "/gone"), folder("documents", nested),
                           link("loop", "loop"), link("slash", "abs/"), link("shortcut", "documents"),
                           link("nested", "shortcut/absent"), link("chain", "shortcut"), file("two\\nlines", other),
                           file("x" * 250 + ".docx")]))
    r = repo.folder
    for i, path in enumerate(("abs", "documents/up", "/documents/two\nlines", "./shortcut/two\nlines")):
        target = root / f"out-{i}"
        answer = run(r, path, "--save", "all", "--to", target)
        expect("one output", [p.read_bytes() for p in target.iterdir()], [b"right"])
        assert b"two\nlines" not in answer
    long = root / "long"
    run(r, "x" * 250 + ".docx", "--save", "all", "--to", long)
    expect("long name", [p.suffix for p in long.iterdir()], [".docx"])
    for path in ("documents/absent", "shortcut/absent", "chain/absent"):
        assert b"no readable" in run(r, path)
    for path in ("loop", "slash", "dangling", "nested", "../abs", "/documents"):
        assert b"fault:" in run(r, path, status=1)
    for path in ("", "/", "abs/"):
        run(r, path, status=2)
    assert b"no readable" in run(r, "abs*")
    empty = program("versions", "--save", "all", "--to", root / "empty", r, "abs*")
    expect_ends_well("save with no matches", empty, [2])
    assert b"no versions to save" in empty.stderr and not (root / "empty").exists()
    here = root / "here"
    here.mkdir()
    relative = subprocess.run([P, "versions", "--save", "all", "--to", ".", "../repo", "abs"], cwd=here,
                              input=PASSWORD.encode(), capture_output=True, timeout=30)
    expect_ends_well("to current folder", relative, [0])
    expect("relative output", [p.read_bytes() for p in here.iterdir()], [b"right"])
    malformed = Forged(root / "malformed", PASSWORD)
    malformed.finish(malformed.tree([node("broken", "file", size=3)]))
    assert b"fault:" in run(malformed.folder, "broken", status=1)
    odd = Forged(root / "duplicate", PASSWORD)
    first = odd.blob("data", b"hello")
    second = odd.blob("data", b"world")
    odd.finish(odd.tree([file("dup", first), file("dup", second)]))
    lines = run(odd.folder, "dup", status=1)
    assert b"fault:" in lines
    expect("both entries with the same name", len(LINE.findall(lines)), 2)
    print("paths: relative, absolute and nested links, cycles, root escape, newline, long, duplicate")


def output(root):
    repo, pack, snaps = sample(root)
    r = repo.folder
    dest = root / "copies"
    dest.mkdir()
    rows = LINE.findall(run(r, FILE))
    key = rows[0][0].decode()
    args = ("--save", key, "--to", dest)
    final = dest / (key[:16] + "-" + FILE)
    stage = dest / ("." + key + ".incomplete")
    final.write_bytes(b"keep")
    run(r, FILE, *args, status=1)
    expect("existing", final.read_bytes(), b"keep")
    partial = root / "partial"
    partial.mkdir()
    (partial / final.name).write_bytes(b"keep")
    run(r, FILE, "--save", "all", "--to", partial, status=1)
    expect("other versions despite collision", {p.read_bytes() for p in partial.iterdir()}, {b"keep", b"aba", b"ba", b"old"})
    for saved in partial.iterdir():
        if saved.name != final.name:
            assert saved.stat().st_mode & 0o077 == 0
    final.unlink()
    final.symlink_to("absent")
    run(r, FILE, *args, status=1)
    assert final.is_symlink() and not final.exists()
    final.unlink()
    stage.write_bytes(b"keep")
    run(r, FILE, *args, status=1)
    expect("existing stage", stage.read_bytes(), b"keep")
    stage.unlink()
    command = [P, "versions", r, FILE, *args]
    def arrive(process, directory, before, into, after, flags, unused):
        expect("RENAME_NOREPLACE", flags, 1)
        final.write_bytes(b"late")
    race = watched(command, 316, arrive, PASSWORD.encode())
    expect_ends_well("race", race, [1])
    expect("late arrival", final.read_bytes(), b"late")
    final.unlink()
    for error in [errno.EINVAL, errno.ENOSYS]:
        answer = watched(command, 316, lambda *_: error, PASSWORD.encode())
        expect_ends_well("no fallback", answer, [1])
        expect("nothing published", list(dest.iterdir()), [])
    os.symlink(dest, root / "link")
    for target in (root / "link", r, r / "inside"):
        run(r, FILE, "--save", "all", "--to", target, status=2)
    for options in (["--save", "all"], ["--save", key[:16], "--to", dest], ["--also", ""], ["--to", dest], ["--save", "0" * 64, "--to", dest]):
        run(r, FILE, *options, status=2)
    for options in (["--also", "--read-data"], ["--save", "all", "--to", "--read-data"]):
        answer = subprocess.run([P, "versions", *options, r, FILE], cwd=root,
                                input=PASSWORD.encode(), capture_output=True, timeout=30)
        expect_ends_well("missing path before --read-data", answer, [2])
        assert not (root / "--read-data").exists()
    literal = subprocess.run([P, "versions", "--also", "./--old", "--save", key, "--to", "./--new", r, FILE],
                             cwd=root, input=PASSWORD.encode(), capture_output=True, timeout=30)
    expect_ends_well("literal paths beginning with dashes", literal, [0])
    assert (root / "--new" / final.name).exists()
    with open("/dev/full", "wb") as full:
        result = subprocess.run(command, input=PASSWORD.encode(), stdout=full, stderr=subprocess.PIPE, timeout=30)
        expect("output failure", result.returncode, 2)
    expect("no writes after failed listing", list(dest.iterdir()), [])
    print("output: collision, dangling link, occupied stage, late arrival, refused rename, invalid options and full stdout")


def export(root):
    """Move the destination at publication, between copies or at the final directory sync."""
    repo = Forged(root / "repo", PASSWORD)
    contents = [b"new", b"old"]
    for day, data in enumerate(reversed(contents), 1):
        piece = repo.blob("data", data)
        tree = repo.tree([node(FILE, "file", size=len(data), content=[piece])])
        repo.snapshot(tree, time=f"2025-01-0{day}T00:00:00Z")
    repo.close_pack()
    repo.index(repo.packs)
    ids = [row[0] for row in LINE.findall(run(repo.folder, FILE))]
    assert len(ids) == 2
    names = [key[:16].decode() + "-" + FILE for key in ids]
    expected = dict(zip(names, contents))

    def files(folder):
        return {path.name: path.read_bytes() for path in folder.iterdir()}

    def command(dest, choice="all"):
        return [P, "versions", "--save", choice, "--to", dest, repo.folder, FILE]

    for case in ("first", "single", "between", "last", "parent", "collision"):
        parent = root / case
        dest = parent / "copies"
        dest.mkdir(parents=True)
        moved = root / ("moved-" + case)
        choice = ids[0].decode() if case == "single" else "all"
        wanted = expected.copy()
        if case == "single":
            del wanted[names[1]]
        if case == "collision":
            (dest / names[1]).write_bytes(b"keep")
            wanted[names[1]] = b"keep"

        def move(process, descriptor, *_):
            if moved.exists():
                return
            if case in ("between", "last"):
                # fsync on the open directory, after one or both renames.
                if not dest.samefile(f"/proc/{process}/fd/{descriptor}"):
                    return
                if case == "last" and not (dest / names[1]).exists():
                    return
            if case == "parent":
                parent.rename(moved)
            else:
                dest.rename(moved)
            if case in ("between", "parent", "collision"):
                dest.mkdir(parents=True)

        number = 74 if case in ("between", "last") else 316
        result = watched(command(dest, choice), number, move, PASSWORD.encode())
        expect(case, files(moved / "copies" if case == "parent" else moved), wanted)
        if case in ("between", "parent", "collision"):
            expect("replacement untouched", files(dest), {})
        else:
            assert not dest.exists()
        expect_ends_well(case, result, [2])
        assert b"saved:" not in result.stdout + result.stderr
        assert b"original folder" in result.stderr and b"before retrying" in result.stderr
        for key, name in zip(ids, names):
            if name not in wanted:
                assert key not in result.stderr
            elif wanted[name] == b"keep":
                assert b"missing: " + key in result.stderr and b"written: " + key not in result.stderr
            else:
                assert b"written: " + key + b"  '" + name.encode() + b"'" in result.stderr

    dest = root / "report"
    def full(process, descriptor, *_):
        if descriptor == 1 and dest.exists():
            return errno.ENOSPC
    result = watched(command(dest), 1, full, PASSWORD.encode())
    expect_ends_well("failed save report", result, [2])
    assert b"standard output" in result.stderr and b"before retrying" in result.stderr
    expect("both files survived", files(dest), expected)


def large(root):
    # 200 directories, 200,000 files in every snapshot. One changes. All 1000 roots differ.
    repo = Forged(root / "repo", PASSWORD)
    roots, payloads = [], {}
    for group in range(200):
        files = []
        for i in range(1000 if group else 999):
            data = f"file {group:03}/{i:03}".encode()
            files.append(node(f"{i:03}", "file", content=[repo.blob("data", data)], size=len(data)))
        if not group:
            pieces = [repo.blob("data", f"edit {n}".encode()) for n in range(10)]
            changed = files
        pack = repo.close_pack()
        payloads[pack["id"]] = sum(b["length"] for b in pack["blobs"])
        if group:
            roots.append(node(f"{group:03}", "dir", subtree=repo.tree(files)))
            repo.close_pack()
    variants = [repo.tree(changed + [node(FILE, "file", content=[piece], size=6)]) for piece in pieces]
    repo.close_pack()
    for i in range(1000):
        tree = repo.tree([node("000", "dir", subtree=variants[i % 10], inode=i + 1), *roots])
        repo.snapshot(tree, time=f"2025-02-03T04:05:06.{i:03}Z")
        if (i + 1) % 25 == 0:
            repo.close_pack()
    repo.index(repo.packs)
    path = "/000/" + FILE
    for _ in range(3):
        start = time.monotonic()
        answer = run(repo.folder, path)
        elapsed = time.monotonic() - start
        rows = LINE.findall(answer)
        expect("10 contents", len(rows), 10)
        expect("size and state", {(row[3], row[4]) for row in rows}, {(b"6", b"present (unchecked)")})
        print(f"1000 x 200000, 10 versions: {elapsed:.3f}s", flush=True)
    checked = []
    def metadata(process, descriptor, buffer, count, offset, *_):
        name = Path(os.readlink(f"/proc/{process}/fd/{descriptor}")).name
        if name in payloads:
            checked.append((offset, count))
            assert offset >= payloads[name], (name, offset, count)
    traced = watched([P, "versions", repo.folder, path], 17, metadata, PASSWORD.encode())
    expect_ends_well("traced", traced, [0])
    expect("same list", traced.stdout, answer)
    assert checked
    print("pread64 on data packs (offset, length)", checked)


def main():
    cases = {"paths": paths, "output": output, "export": export, "damage": damage, "sizes": sizes, "large": large,
             "real1": lambda root: real(root, 1), "real2": lambda root: real(root, 2)}
    for name in sys.argv[1:-1] or ["real1", "real2", "paths", "damage", "output", "export", "sizes"]:
        with tempfile.TemporaryDirectory() as temporary:
            cases[name](Path(temporary))


if __name__ == "__main__":
    main()
