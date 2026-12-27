"""Find every affected regular path and the most recent verified copy. Run damaged.py PROGRAM."""

from pathlib import Path
import tempfile

from forge import Forged, name_of, node
from helpers import PASSWORD, contents, expect, expect_ends_well, program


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


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        mixed(Path(directory))
        boundaries(Path(directory))
        redundant(Path(directory))
    print("damaged paths and verified snapshots passed")
