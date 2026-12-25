"""`forget` and `prune`: what goes, what stays, and what they refuse.

Usage: tests/removing.py [SEED] PROGRAM. It needs about 100 MB in TMPDIR.
"""

import json
import pathlib
import random
import sys
import tempfile

from forge import Forged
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


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 2 else random.randrange(1 << 32)
    print("seed", seed)
    random.seed(seed)
    with tempfile.TemporaryDirectory() as folder:
        parent = pathlib.Path(folder)
        check_keep_last(parent)
        check_moments(parent)
        check_forget(parent)


main()
