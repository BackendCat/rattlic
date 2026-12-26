"""A week of unreadable files, and an index too large to read. Usage: retention.py PROGRAM"""

import os
from pathlib import Path
import shlex
import subprocess
import tempfile

from forge import Forged, node
from helpers import PASSWORD, expect, program, restic


def week(parent):
    repo, source = parent / "repo", parent / "source"
    source.mkdir()
    Forged(repo, PASSWORD)
    for i in range(5):
        (source / str(i)).write_bytes(bytes([i]) * 1024)
    lost = source / "only copy"
    lost.write_text("only here")
    folder = repo / "snapshots"

    def ids():
        return {p.name for p in folder.iterdir()}

    for day in range(1, 10):
        if day == 3:
            lost.chmod(0)
        run = subprocess.run(["restic", "--no-cache", "-r", repo, "backup", "--time", f"2025-03-{day:02} 03:00:00", source],
                             env=os.environ | {"RESTIC_PASSWORD": PASSWORD}, capture_output=True, timeout=60)
        expect("permission error", run.returncode, 0 if day < 3 else 3)
        if day == 1:
            first, = ids()
        if day == 2:
            good, = ids() - {first}

    before = ids()
    for flags in (["--dry-run"], []):
        run = program("forget", *flags, "--keep-last", 7, repo)
        expect("only the older duplicate may go", ids(), before if flags else before - {first})
        expect("last good copy", (run.returncode, run.stderr, b"kept: " + good[:8].encode() in run.stdout,
               b"only copy" in run.stdout, b"disappearing: 0 files" in run.stdout), (1, b"", True, True, True))
    expect("even a reviewed plan must still qualify", program("forget", "--keep-last", 7, "--", repo, good).returncode, 2)
    expect("prune", program("prune", repo).returncode, 0)
    restic(repo, "check", "--read-data")
    expect("recoverable", restic(repo, "dump", good, lost), "only here")
    lost.chmod(0o600)
    lost.unlink()
    expect("deliberate deletion", program("backup", repo, source).returncode, 0)
    expect("ordinary expiry resumes", program("forget", "--keep-last", 7, repo).returncode, 0)
    expect("released", good in ids(), False)
    restic(repo, "check", "--read-data")
    print("a week of unmarked read errors cannot expire the only copy")


def relabelled(parent):
    """`restic tag` writes a snapshot anew. Whatever it does to the tags, the mark of a gap stays known."""
    source = parent / "labels"
    source.mkdir()
    for i in range(5):
        (source / str(i)).write_bytes(bytes([i]) * 1024)
    lost = source / "only copy"
    for case, change in enumerate((["--add", "nightly"], ["--set", "nightly"], ["--remove", "incomplete"])):
        for later in (False, True):
            repo = parent / f"labels {case} {later}"
            Forged(repo, PASSWORD)
            folder = repo / "snapshots"

            def save(*options):
                before = {p.name for p in folder.iterdir()}
                run = program("backup", *options, repo, source)
                made, = {p.name for p in folder.iterdir()} - before
                return run, made

            lost.write_text("only here")
            _, good = save()
            lost.chmod(0)
            for _ in range(3):
                run, _ = save()
                expect("the gap is named", (run.returncode, b"incomplete: " in run.stdout), (1, True))
            restic(repo, "tag", *change, "--tag", "incomplete")
            if later:
                run, _ = save()
                expect("a later backup accepts nothing by itself", b"incomplete: " in run.stdout, True)
            for flags in (["--dry-run"], []):
                program("forget", *flags, "--keep-last", 2, repo)
                expect(f"last good copy after {change}", (folder / good).exists(), True)
            expect("prune", program("prune", repo).returncode, 0)
            expect("recoverable", restic(repo, "dump", good, lost), "only here")
            # Consent is given by name, and expiry goes on.
            _, last = save()
            save("--accept-missing", last)
            save()
            expect("expiry after consent", program("forget", "--keep-last", 2, repo).returncode, 0)
            expect("released", (folder / good).exists(), False)
            lost.chmod(0o600)
    print("a gap stays known after restic tag --add, --set and --remove, and goes by --accept-missing")


def accept_folder(parent):
    """Follow both printed commands after a label change has replaced the snapshot id."""
    repo, source, disk = parent / "new repo", parent / "home", parent / "other disk"
    Forged(repo, PASSWORD)
    source.mkdir()
    disk.mkdir()
    for i in range(5):
        (source / str(i)).write_bytes(bytes([i]) * 1024)
    lost = disk / "only"
    lost.write_text("only here")
    expect("first save", program("backup", repo, source, disk).returncode, 0)
    good, = (repo / "snapshots").iterdir()
    lost.unlink()
    expect("empty disk", program("backup", repo, source, disk).returncode, 1)
    restic(repo, "tag", "--set", "nightly", "--tag", "incomplete")
    held = program("forget", "--keep-last", 1, repo)
    expect("held", (good.exists(), b"none goes for" in held.stdout), (True, True))

    def follow(report):
        line, = [s for s in report.stdout.decode().splitlines() if s.strip().startswith("rattlic backup ")]
        tool, command, *args = shlex.split(line)
        expect("advice", (tool, command), ("rattlic", "backup"))
        return program(command, *args)

    backup = follow(held)
    expect("review", (backup.returncode, b"--accept-missing" in backup.stdout, b"other disk" in backup.stdout), (1, True, True))
    expect("accept", follow(backup).returncode, 0)
    expect("expiry", program("forget", "--keep-last", 1, repo).returncode, 0)
    expect("released", good.exists(), False)
    print("after a tag change the printed commands still allow accepting an empty source")


def overlapping(parent):
    """The last copies can live on different nights, even with a shared subtree."""
    repo = parent / "mixed"
    it = Forged(repo, PASSWORD)
    files = {name: node(name, "file", content=[it.blob("data", name.encode())], size=1) for name in "abcdef"}
    it.close_pack()
    nested = node("nested", "dir", subtree=it.tree([files["a"]]))
    common = [files[x] for x in "cdef"]
    moved = files["f"] | {"name": "g"}
    changed = files["d"] | {"name": "c"}

    def night(day, nodes, **extra):
        tree = it.tree(sorted(nodes, key=lambda entry: entry["name"]))
        return it.snapshot(tree, paths=["/"], time=f"2025-01-0{day}T00:00:00Z", **extra)

    duplicate = night(1, [*common, nested])
    a = night(2, [*common, nested, files["b"]], tags=["reviewed"])
    b = night(3, [*common, files["b"]])
    latest = night(4, [changed, files["d"], files["e"], moved])
    it.index([*it.packs, it.close_pack()])
    folder = repo / "snapshots"
    rule = ["forget", "--keep-last", 1]
    run = program(*rule, "--", repo, duplicate, b)
    expect("none of a stale plan", (run.returncode, len(list(folder.iterdir()))), (2, 4))
    run = program(*rule, "--keep-tag", "reviewed", repo)
    expect("both last copies", (run.returncode, {p.name for p in folder.iterdir()}), (1, {a, b, latest}))
    kept = {line.split()[-1].decode() for line in run.stdout.splitlines() if line.startswith(b"kept: ")}
    expect("tag and last copy", (kept, b"held by tag: " + a[:8].encode() in run.stdout), ({a, b}, True))
    restic(repo, "check", "--read-data")
    expect("old path", restic(repo, "dump", a, "/nested/a"), "a")
    expect("explicit removal", program("forget", repo, a, b).returncode, 0)
    expect("only the newest remains", {p.name for p in folder.iterdir()}, {latest})
    restic(repo, "check", "--read-data")
    print("different snapshots hold different names, and a stale plan removes nothing")


def memory(parent):
    repo = parent / "memory"
    it = Forged(repo, PASSWORD)
    it.finish(it.tree([]))
    index = repo / "index" / ("a" * 64)
    with index.open("wb") as f:
        f.truncate(300_000_000)
    before = ["sh", "-c", 'ulimit -v 214843 && exec "$@"', "sh"]
    expect("can start", program("--version", before=before).returncode, 0)
    for args in [("check", repo), ("forget", "--keep-last", 1, repo), ("prune", repo)]:
        run = program(*args, before=before)
        check = args[0] == "check"
        line = run.stdout if check else run.stderr
        expect(args[0], (run.returncode, b"there is not enough memory" in line, list((repo / "locks").iterdir())),
               (1 if check else 2, True, []))
    target = parent / "out"
    source = parent / "input"
    source.write_bytes(b"more")
    for args in [("restore", repo, "latest", target), ("backup", repo, source)]:
        run = program(*args, before=before)
        expect(args[0], (run.returncode, b"there is not enough memory" in run.stdout, list((repo / "locks").iterdir())),
               (1, True, []))
    expect("restore finished", target.is_dir(), True)
    expect("backup finished", len(list((repo / "snapshots").iterdir())), 2)
    index.unlink()
    restic(repo, "check", "--read-data")
    print("a file too large to read gives a diagnostic under a 220 MB address limit")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        week(Path(folder))
        relabelled(Path(folder))
        accept_folder(Path(folder))
        overlapping(Path(folder))
        memory(Path(folder))
