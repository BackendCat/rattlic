"""Five successive backups and what each can replace. Usage: tests/history.py PROGRAM"""

import pathlib
import tempfile

from forge import Forged
from helpers import PASSWORD, expect, program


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


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        lost_folder(pathlib.Path(directory))
