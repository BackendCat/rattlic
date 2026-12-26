"""Exact bytes, file counts and names across part boundaries. Run with the absolute path of rattlic."""

import os
import pathlib
import tempfile

from forge import Forged, node
from helpers import PASSWORD, expect, expect_ends_well, program


def check_parts(root):
    repo = Forged(root / "repo", PASSWORD)
    lost = repo.blob("data", b"missing")
    pack = repo.close_pack()
    first = repo.blob("data", b"start")
    last = repo.blob("data", b"last")
    zeros = bytes(512 << 10)
    hole = repo.blob("data", zeros)
    many = [hole] * 32
    child = repo.tree([node("empty", "file", content=[], size=0),
                       node("body", "file", content=[first, *many, last, hole]),
                       node("link", "symlink", linktarget="body")])
    long = "n" * 256
    repo.finish(repo.tree([
        node("aa", "dir", subtree=child), node("bb", "dir", subtree=child),
        node("both", "file", content=[lost, *many, last, lost]),
        node("begin", "file", content=[lost, *many, first]),
        node("end", "file", content=[first, *many, lost]),
        node("threshold", "file", content=many),
        node("short", "file", content=[last], size=7),
        node("bad", "file", content=[lost], size=9),
        node("gap", "file", content=[first, "0" * 64, last]),
        node("dup", "file", content=[first]), node("dup", "file", content=[last]),
        node(long, "dir", subtree=child)]))
    repo.pack_path(pack).unlink()
    target = root / "out"
    run = program("restore", repo.folder, "latest", target)
    expect_ends_well("partial restore", run, {1})
    expect("publication", target.exists(), False)
    out = root / "out.incomplete"
    expected = b"start" + zeros * 32 + b"last" + zeros
    for folder in ("aa", "bb"):
        expect("empty", (out / folder / "empty").read_bytes(), b"")
        expect("link", os.readlink(out / folder / "link"), "body")
        expect("every byte", (out / folder / "body").read_bytes() == expected, True)
    expect("whole files only", b"6 files with " in run.stdout, True)
    expect("exact threshold", (out / "threshold").read_bytes() == zeros * 32, True)
    expect("unlisted tail", (out / "gap").read_bytes(), b"start")
    expect("wrong size", (out / "short").read_bytes(), b"last")
    expect("wrong size and lost pack", (out / "bad").read_bytes(), bytes(7))
    expect("two losses", (out / "both").read_bytes() == bytes(7) + zeros * 32 + b"last" + bytes(7), True)
    for part in ("2 of the 35 pieces of both", "1 of the 34 pieces of begin", "1 of the 34 pieces of end",
                 "size of short", "size of bad", "1 of the 1 pieces of bad", "gap from byte 5", "dup:", long):
        expect(part, ("missing: " + ("the " if part.startswith("size") else "") + part).encode() in run.stdout, True)
    target = root / "selected"
    expect_ends_well("ambiguous path", program("restore", "--path", "dup", repo.folder, "latest", target), {2})
    run = program("restore", "--path", "bb/body", repo.folder, "latest", target)
    expect_ends_well("selected path", run, {0})
    expect("one path", os.listdir(target), ["body"])
    expect("selected file", (target / "body").read_bytes() == expected, True)


with tempfile.TemporaryDirectory() as parent:
    check_parts(pathlib.Path(parent))
