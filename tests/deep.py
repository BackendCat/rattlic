"""A whole restore and a selection below paths too long for one system call."""

import os
import pathlib
import subprocess
import tempfile

from forge import Forged, node
from helpers import PASSWORD, contents, expect, expect_same, program, remove, restic

LIMIT = ["prlimit", "--nofile=1024:1024", "--"]


def check_deep(parent):
    repository, source = parent / "repository", parent / "source"
    source.mkdir()
    # The source itself counts towards the limit of 900. Leave room in one shell argument.
    parts = ["d" * 200] * 22 + ["e"] * 877
    folder = os.open(source, os.O_DIRECTORY)
    for name in parts:
        os.mkdir(name, dir_fd=folder)
        below = os.open(name, os.O_DIRECTORY, dir_fd=folder)
        os.close(folder)
        folder = below
    with open(os.open("buried", os.O_WRONLY | os.O_CREAT, 0o400, dir_fd=folder), "wb") as file:
        file.write(b"found")
    os.symlink("buried", "alias", dir_fd=folder)
    os.fchmod(folder, 0o500)
    os.utime(folder, ns=(0, 123456789123456789))
    os.close(folder)

    expect("init", program("init", repository).returncode, 0)
    run = program("backup", repository, source, before=LIMIT)
    expect("900 folders", (run.returncode, run.stderr), (0, b""))
    expect("all pieces", program("check", "--read-data", repository).returncode, 0)

    path = source.joinpath(*parts, "buried")
    found = program("find", repository, "buried")
    expect("find", (found.returncode, found.stdout.splitlines()[0]), (0, os.fsencode(path)))
    for selection in ([], [path.parent], [path]):
        run = program("list", repository, "latest", *selection)
        expect("list", (run.returncode, run.stdout.splitlines()[-1].endswith(os.fsencode(path))), (0, True))

    single, whole = parent / "single", parent / "whole"
    run = program("restore", "--path", path, repository, "latest", single)
    expect("one file", (run.returncode, (single / "buried").read_bytes()), (0, b"found"))
    run = program("restore", repository, "latest", "--path", source, whole, before=LIMIT)
    expect("the whole source", (run.returncode, run.stderr), (0, b""))
    expect_same("deep files, links, permissions and times", contents(whole / source.name), contents(source))
    for folder in (whole, source):
        remove(folder)
    print("900 folders with 1024 descriptors: find, list, one file and all")


def check_deeper(parent):
    """An older or foreign snapshot can exceed both the backup limit and the number of open files."""
    source = parent / "tall"
    source.mkdir()
    parts = ["d"] * 1200
    subprocess.run(["mkdir", "-p", source / "/".join(parts)], check=True)
    (source / "/".join(parts) / "bottom").write_bytes(b"here")
    repository = parent / "repository"
    restic(repository, "backup", "tall", cwd=parent)
    run = program("restore", repository, "latest", parent / "more", before=LIMIT)
    expect("restic's deeper tree", run.returncode, 0)
    expect("below 1200 folders", (parent / "more" / "tall" / "/".join(parts) / "bottom").read_bytes(), b"here")

    it = Forged(parent / "long", PASSWORD)
    tree = it.tree([node("end", "file", content=[it.blob("data", b"found")])])
    name = "d" * 200
    for _ in range(3000):
        tree = it.tree([node(name, "dir", subtree=tree)])
    it.finish(tree)
    expect("check very deep folders", program("check", "--read-data", it.folder).returncode, 0)

    # Linux refuses this as a single argument before the program even starts.
    wanted = ("/" + name).encode() * 3000 + b"/end"
    found = program("find", it.folder, "end")
    expect("find the last file", (found.returncode, found.stdout.splitlines()[0] == wanted), (0, True))

    # Taking an ancestor brings back even a name that cannot be passed to --path.
    for selection, depth in [([], 3000), (["--path", ("/" + name) * 21], 2980)]:
        target = parent / "all"
        run = program("restore", *selection, it.folder, "latest", target, before=LIMIT)
        expect("more than a shell argument", (run.returncode, run.stderr), (0, b""))
        folder = os.open(target, os.O_DIRECTORY)
        for _ in range(depth):
            below = os.open(name, os.O_DIRECTORY, dir_fd=folder)
            os.close(folder)
            folder = below
        with open(os.open("end", os.O_RDONLY, dir_fd=folder), "rb") as file:
            expect("below 3000 folders", file.read(), b"found")
        os.close(folder)
        remove(target)
    print("1200 folders from restic and 3000 with long names restored")


with tempfile.TemporaryDirectory() as parent:
    check_deep(pathlib.Path(parent))
    check_deeper(pathlib.Path(parent))
