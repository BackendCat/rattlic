"""Exercise the public example on synthetic repositories. Run with the absolute path to reading."""

import errno
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from forge import Forged, node, seal, write_named
from helpers import contents, expect
from watched import text_at, watched_calls

PROGRAM = sys.argv[1]
PASSWORD = b"only for the test, with spaces"
assert os.path.isabs(PROGRAM)


def invoke(folder, *args, status=0, why=b"", password=PASSWORD, watch=False):
    command = [PROGRAM, folder, *map(str, args)]
    if watch:
        forbidden = []

        def check(number, pid, first, second, third, *_):
            if number == 217:  # getdents64
                return None
            if number in (2, 257):
                flags = second if number == 2 else third
                if not flags & (os.O_ACCMODE | os.O_CREAT | os.O_TRUNC | os.O_APPEND):
                    return None
            if number == 72 and second not in (6, 7, 37, 38):  # fcntl locks
                return None
            forbidden.append(number)
            return errno.EPERM

        # Linux x86-64. Trap writable opens, locks, rename, truncate, creation and removal.
        calls = [2, 72, 73, 76, 77, 82, 83, 84, 85, 86, 87, 88, 217, 257, 258, 263, 264, 265, 266, 316, 437]
        result = watched_calls(command, calls, check, password)
        expect("read only", forbidden, [])
    else:
        result = subprocess.run(command, input=password, capture_output=True, timeout=30)
    out, errors = result.stdout, result.stderr
    for value in (password, b"e" * 32, b"k" * 16, b"r" * 16):
        expect("credential printed", value in out + errors, False)
    if result.returncode != status or why not in errors or b"panic" in errors:
        sys.exit(f"{args}: wanted {status} and {why}, got {result.returncode}, {out[:200]} and {errors[:400]}")
    return out, errors


def shown(name):
    return str(list(os.fsencode(name))).encode()


def check(parent):
    repo = Forged(parent / "repo", PASSWORD.decode())
    folder = repo.folder
    invoke(folder, "catalog", status=2, password=b"incorrect password")
    invoke(folder, "wrong-key", status=2)
    expect("empty", invoke(folder, "catalog"), (b"", b""))
    a = repo.blob("data", b"first")
    repo.close_pack()
    b = repo.blob("data", b"SECOND", compressed=True)
    pack = repo.pack_path(repo.close_pack())
    sub = repo.tree([node("empty", "file", content=[], size=0)])
    root = repo.tree([node("d", "dir", subtree=sub), node("file", "file", content=[a, b, a, a], size=21),
                      node("link", "symlink", linktarget="file"), node("no-size", "file", content=[b]),
                      node("z", "dir", subtree=repo.tree([]))])
    repo.close_pack()
    repo.index(repo.packs)
    key = repo.snapshot(root)
    for args in (("stream",), ("inventory",), ("unknown",), ("stream", key, "/file", "extra"),
                 ("tree", key, "/"), ("tree", key, "/", 1, 2)):
        expect("invalid request has no output", invoke(folder, *args, status=2, why=b"expected")[0], b"")
    before = contents(folder)
    for mode in ("catalog", "key"):
        expect(mode, invoke(folder, mode, watch=True), (key.encode() + b" false\n", b""))
    expect("require", invoke(folder, "require"), (b"", b""))
    expected = [b"page 0", shown("d"), shown("file"), b"page 2", shown("link"), shown("no-size"), b"page 4", shown("z")]
    expect("all children", invoke(folder, "folder", key, "/", watch=True)[0].splitlines(),
           [shown(x) for x in ("d", "file", "link", "no-size", "z")])
    expect("empty folder", invoke(folder, "folder", key, "/z/"), (b"", b""))
    for mode in ("folder", "inventory", "stream", "tree"):
        limit = [1] if mode == "tree" else []
        for path in ("/file/", "link//"):
            expect("slash needs folder", invoke(folder, mode, key, path, *limit, status=2, why=b"folder")[0], b"")
    expect("folder slash", invoke(folder, "folder", key, "d//")[0].splitlines(), [shown("empty")])
    expect("pages", invoke(folder, "tree", key, "/", 2, watch=True)[0].splitlines(), expected)
    expect("max", invoke(folder, "tree", key, "/", 2**64 - 1)[0].splitlines(), [x for x in expected if x not in (b"page 2", b"page 4")])
    expect("empty tree", invoke(folder, "tree", key, "z", 1), (b"", b""))
    expect("nested", invoke(folder, "tree", key, "/d", 1)[0].splitlines(), [b"page 0", shown("empty")])
    expect("short first page", invoke(folder, "tree", key, "/d", 2)[0].splitlines(), [b"page 0", shown("empty")])
    invoke(folder, "tree", key, "/", 0, status=2, why=b"zero")
    invoke(folder, "tree", key[:8], "/", 1, status=2)
    invoke(folder, "tree", "../config", "/", 1, status=2)
    invoke(folder, "tree", key, "/file", 1, status=2, why=b"folder")
    lines = invoke(folder, "inventory", key, "/", watch=True)[0].splitlines()
    expect("inventory", lines, [shown(p) + b" " + size for p, size in (
        ("/d", b"None"), ("/d/empty", b"Some(0)"), ("/file", b"Some(21)"),
        ("/link", b"None"), ("/no-size", b"Some(6)"), ("/z", b"None"))])
    expect("below folder", invoke(folder, "inventory", key, "d//")[0].splitlines(), lines[:2])
    expect("one file", invoke(folder, "inventory", key, "d/empty")[0].splitlines(), lines[1:2])
    expect("stopped", invoke(folder, "stop", key, "/", status=1, why=b"consumer stopped")[0].splitlines(), lines[:1])
    expect("stream", invoke(folder, "stream", key, "/file", watch=True), (b"firstSECONDfirstfirst", b"complete 21\n"))
    # A short piece without a newline can stay buffered after write_all.
    with open("/dev/full", "wb") as full:
        failed = subprocess.run([PROGRAM, folder, "stream", key, "/no-size"], input=PASSWORD,
                                stdout=full, stderr=subprocess.PIPE, timeout=30)
    expect("final write failed", failed.returncode, 2)
    expect("no receipt on failure", b"complete " in failed.stderr, False)
    expect("zero", invoke(folder, "stream", key, "/d/empty"), (b"", b"complete 0\n"))
    invoke(folder, "fail", key, "/file", status=2, why=b"sink closed")
    invoke(folder, "stream", key, "link", status=2, why=b"regular file")
    invoke(folder, "stream", key, "missing", status=2)
    expect("unchanged", contents(folder), before)

    # Change the catalog after readdir, as the reader opens the listed file.
    for inject in ("change", "error"):
        arrived = []

        def on_open(number, pid, fd, path, *_):
            if number == 257 and text_at(pid, path).endswith(b"/" + key.encode()):
                if inject == "error":
                    return errno.EIO
                arrived.append(repo.snapshot(root, hostname="new"))

        run = watched_calls([PROGRAM, folder, "catalog"], [217, 257], on_open, PASSWORD)
        expect(inject, run.returncode, 1)
        expect("lookup count", len(run.stdout.splitlines()), int(inject == "change"))
        expect("reason", bool(run.stderr), True)
        for name in arrived:
            (folder / "snapshots" / name).unlink()

    odd = folder / "snapshots" / "unrecognized"
    odd.touch()
    _, why = invoke(folder, "catalog", status=1, why=b"unrecognized")
    expect("unchanged odd name", b"changed while" in why, False)
    odd.unlink()

    # An unfinished copy can hide the latest snapshot.
    incomplete = folder / "snapshots" / (key + ".partial")
    incomplete.touch()
    invoke(folder, "catalog", status=1, why=b".partial")
    invoke(folder, "require", status=1)
    incomplete.unlink()
    bad = write_named(folder / "snapshots", seal(b"not a snapshot"))
    expect("damaged", invoke(folder, "catalog", status=1, why=bad.encode())[0], key.encode() + b" false\n")
    expect("recognized ids", invoke(folder, "ids", status=1)[0].splitlines(), sorted([bad.encode(), key.encode()]))
    (folder / "snapshots" / bad).unlink()
    tagged = repo.snapshot(root, tags=["incomplete"], time="2025-01-01T01:02:03Z")
    expect("oldest first", invoke(folder, "catalog")[0].splitlines(), [tagged.encode() + b" true", key.encode() + b" false"])
    middle = repo.snapshot(root, program_version="rattlic 0.9.0 incomplete", time="2025-06-01T01:02:03Z")
    expect("all three", invoke(folder, "catalog")[0].splitlines(),
           [tagged.encode() + b" true", middle.encode() + b" true", key.encode() + b" false"])

    missing = "3" * 64
    broken = repo.tree([node("bad", "file", content=[a, missing]), node("d", "dir", subtree=missing),
                        node("size", "file", content=[a], size=7), node("weird", "unknown")])
    duplicate = repo.tree([node("x", "file", content=[a]), node("x", "file", content=[b])])
    repo.close_pack()
    repo.index(repo.packs[-1:])
    wrong, twice = repo.snapshot(broken), repo.snapshot(duplicate)
    invoke(folder, "tree", twice, "/", 2, status=1)
    invoke(folder, "folder", twice, "/", status=1)
    expect("partial folder", invoke(folder, "folder", wrong, "/", status=1)[0].splitlines(),
           [shown("bad"), shown("d"), shown("size")])
    invoke(folder, "stream", twice, "x", status=2)
    expect("readable siblings", invoke(folder, "tree", wrong, "/", 3, status=1)[0].splitlines(),
           [b"page 0", shown("bad"), shown("d"), shown("size")])
    known, why = invoke(folder, "inventory", wrong, "/", status=1, why=missing.encode())
    expect("no prefix sizes", known.splitlines(), [shown(p) + b" None" for p in ("/bad", "/d", "/size")])
    expect("size reason", b"7 bytes" in why, True)
    expect("wrong size", invoke(folder, "stream", wrong, "size", status=2, why=b"7 bytes")[0], b"first")
    expect("gap", invoke(folder, "stream", wrong, "bad", status=2, why=missing.encode())[0], b"first")
    # No declared length to catch a skipped or repeated piece. Visit the shared tree once per path.
    shared = repo.tree([node("item", "file", content=[b, a, b, b])])
    nested = repo.tree([node("a", "dir", subtree=shared), node("b", "file", content=[], size=0)])
    tree = repo.tree([node("x", "dir", subtree=nested), node("y", "dir", subtree=shared),
                      node("z", "file", content=[a])])
    repo.close_pack()
    repo.index(repo.packs[-1:])
    shared_id = repo.snapshot(tree)
    expect("every occurrence", invoke(folder, "inventory", shared_id, "/")[0].splitlines(),
           [shown(p) + b" " + size for p, size in (
               ("/x", b"None"), ("/x/a", b"None"), ("/x/a/item", b"Some(23)"), ("/x/b", b"Some(0)"),
               ("/y", b"None"), ("/y/item", b"Some(23)"), ("/z", b"Some(5)"))])
    expect("order without size", invoke(folder, "stream", shared_id, "x/a/item"),
           (b"SECONDfirstSECONDSECOND", b"complete 23\n"))
    # Detect damage before the second callback, even at the right stored length.
    data = pack.read_bytes()
    pack.write_bytes(bytes([data[0] ^ 1]) + data[1:])
    expect("corrupt", invoke(folder, "stream", key, "file", status=2, why=b"byte 5")[0], b"first")
    pack.unlink()
    expect("late loss", invoke(folder, "stream", key, "file", status=2, why=b.encode())[0], b"first")
    # Inventory covers the metadata. The missing pack affects only payload reads.
    expect("logical inventory", invoke(folder, "inventory", key, "/")[0].splitlines(), lines)
    empty = repo.tree([node("empty", "file", content=[], size=7)])
    repo.close_pack()
    repo.index(repo.packs[-1:])
    expect("missing contents", invoke(folder, "stream", repo.snapshot(empty), "empty",
                                       status=2, why=b"7 bytes")[0], b"")
    (folder / "config").write_bytes(seal(b'{"version":42}'))
    for mode in ("catalog", "key"):
        invoke(folder, mode, status=2)
    # With no stated size the index can give a plausible but false length.
    other = Forged(parent / "estimate", PASSWORD.decode())
    data = other.blob("data", b"first")
    def short(blobs):
        blobs[0]["length"] -= 1
        return blobs
    other.finish(other.tree([node("a", "file", content=[data])]), short)
    only = next((other.folder / "snapshots").iterdir()).name
    expect("reported only", invoke(other.folder, "inventory", only, "/")[0], shown("/a") + b" Some(4)\n")
    invoke(other.folder, "stream", only, "a", status=2)
    print("reader passed for credentials, catalog, pages, inventory, stream, read-only calls and damage")


with tempfile.TemporaryDirectory() as path:
    check(Path(path))
