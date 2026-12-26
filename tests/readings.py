"""Repositories whose every byte is known, since `forge.py` writes them, and what the program must make of them.

What is wanted comes from the bytes that were put in, or from restic, and never from the program itself.
Usage: readings.py PROGRAM. It needs restic.
"""

import calendar
import datetime
import json
import os
import pathlib
import random
import subprocess
import tempfile
import unicodedata

from forge import Forged, node, seal, write_named
from helpers import PASSWORD, expect, listed, program, remove


def forged(parent, name="repository"):
    return Forged(parent / name, PASSWORD)


def files(folder):
    """The bytes of each file in the folder."""
    root = os.fsencode(folder)
    return {os.path.relpath(os.path.join(at, name), root): pathlib.Path(os.fsdecode(os.path.join(at, name))).read_bytes()
            for at, _, names in os.walk(root) for name in names if not os.path.islink(os.path.join(at, name))}


def expect_restore(what, it, wanted, missing=(), snapshot="latest", faults=0, more=()):
    """`wanted` are the bytes of each file, `missing` what the lines say that start so, `faults` how many others there are."""
    target = it.folder.parent / "target"
    run = program("restore", *more, it.folder, snapshot, target)
    folder = target.with_name("target.incomplete") if missing else target
    found = [line.removeprefix("missing: ") for line in run.stdout.decode().splitlines() if line.startswith("missing: ")]
    expect(f"{what}: the status", (run.returncode, run.stderr), (int(bool(missing or faults)), b""))
    expect(f"{what}: the faults", run.stdout.count(b"\nfault: "), faults)
    for line, start in zip(found, missing, strict=True):
        expect(f"{what}: {line!r} starts with {start!r}", line.startswith(start), True)
    for name in wanted:
        if name.endswith(b".damaged"):
            expect(f"{what}: the name on disk", any(line.endswith("on disk: " + os.fsdecode(name)) for line in found), True)
    expect(f"{what}: the files", files(folder), wanted)
    return folder


def check_times(parent):
    """A file system that can't keep a time takes another one, and the system says that all is well."""
    times = {"1800-02-03T04:05:06Z": (1800, 2, 3, 4, 5, 6, 0), "2024-02-29T23:59:59.000000007Z": (2024, 2, 29, 23, 59, 59, 7),
             "1969-12-31T23:59:59.5Z": (1969, 12, 31, 23, 59, 59, 500_000_000), "2500-01-01T00:00:00Z": (2500, 1, 1, 0, 0, 0, 0)}
    for text, (*date, nanoseconds) in times.items():
        since_1970 = datetime.datetime(*date) - datetime.datetime(1970, 1, 1)
        wanted = (since_1970.days * 86400 + since_1970.seconds) * 10**9 + nanoseconds
        probe = parent / "probe"
        probe.touch()
        os.utime(probe, ns=(0, wanted))
        is_kept = probe.stat().st_mtime_ns == wanted
        probe.unlink()

        for kind, more in [("file", {"content": []}), ("dir", {}), ("symlink", {"linktarget": "x"})]:
            it = forged(parent)
            if kind == "dir":
                more = {"subtree": it.tree([])}
            it.finish(it.tree([node("a", kind, mtime=text, **more)]))
            missing = [] if is_kept else ["the permissions or the time of a: "]
            folder = expect_restore(f"{kind} of {text}", it, {b"a": b""} if kind == "file" else {}, missing)
            expect(f"the time of the {kind} of {text}", os.lstat(folder / "a").st_mtime_ns == wanted, is_kept)
            remove(folder)
            remove(it.folder)


def with_file(it, text):
    """Closes the repository with a snapshot of one file."""
    it.finish(it.tree([node("a", "file", content=[it.blob("data", text)])]))


def check_names(parent):
    """A file with a name that restic does not give is told. If it may be the latest snapshot, no other one is taken."""
    it = forged(parent)
    with_file(it, b"old")
    [old] = (it.folder / "snapshots").iterdir()
    new = it.snapshot(it.tree([node("a", "file", content=[it.blob("data", b"new")])]), time="2026-02-02T03:04:05Z")
    it.index([it.close_pack()])
    new = it.folder / "snapshots" / new
    for name in (new.name.upper(), new.name[:63], new.name + "0", "x"):
        odd = new.rename(new.with_name(name))
        for command in (["snapshots"], ["check"], ["check", "--read-data"]):
            run = program(*command, it.folder)
            said = f"fault: {odd} was not read".encode() in run.stdout
            expect(f"{command} with a snapshot called {name}", (run.returncode, said), (1, True))
        run = program("restore", it.folder, "latest", parent / "target")
        expect(f"the latest beside {name}", (run.returncode, name.encode() in run.stderr), (2, True))
        folder = expect_restore("the other one by its name", it, {b"a": b"old"}, snapshot=old.name, faults=1)
        remove(folder)
        odd.rename(new)
    for folder in ("keys", "index"):
        [file, *_] = (it.folder / folder).iterdir()
        (file.with_name(file.name.upper())).write_bytes(b"")
        run = program("check", it.folder)
        expect(f"check with a name in capitals in {folder}", (run.returncode, file.name.upper().encode() in run.stdout), (1, True))
        (file.with_name(file.name.upper())).unlink()
    for end in ("-tmp-123456", "-restic-temp-0011223344556677", ".rest-server-temp123", ".partial"):
        (new.with_name(new.name + end)).write_bytes(b"cut off")
    folder = expect_restore("the latest beside files that were cut off", it, {b"a": b"new"})
    expect("check beside them", program("check", "--read-data", it.folder).returncode, 0)
    remove(folder)

    [key] = (it.folder / "keys").iterdir()
    key = key.rename(key.with_name(key.name.upper()))
    run = program("check", it.folder)
    expect("a key file in capitals", (run.returncode, key.name.encode() in run.stderr), (2, True))
    key.unlink()
    run = program("check", it.folder)
    expect("no key file", (run.returncode, b"has no key file" in run.stderr), (2, True))
    remove(it.folder)


def expect_check(what, it, faults):
    """`faults` are parts of the lines that say what is wrong, in their order. The same in both depths."""
    for depth in ([], ["--read-data"]):
        run = program("check", *depth, it.folder)
        found = [line for line in run.stdout.decode().splitlines() if line.startswith("fault: ")]
        expect(f"{what}: check {depth}", (run.returncode, run.stderr), (int(bool(faults)), b""))
        for line, part in zip(found, faults, strict=True):
            expect(f"{what}: {line!r} has {part!r}", part in line, True)


def check_choice(parent):
    """No start of an id may choose a snapshot if it also fits another one, readable or not, and no two may both be the latest."""
    it = forged(parent)
    with_file(it, b"one")
    [first] = (path.name for path in (it.folder / "snapshots").iterdir())
    restores = lambda snapshot: program("restore", it.folder, snapshot, parent / "target")

    twelfth = "1" if first[11] == "0" else "0"
    unreadable = it.folder / "snapshots" / (first[:11] + twelfth + "0" * 52)
    unreadable.write_bytes(b"damaged")
    listed = program("snapshots", it.folder).stdout.decode().splitlines()
    expect("the shown digits tell the two apart", listed[0].split()[0], first[:12])
    expect("eight digits of two", (restores(first[:8]).returncode, restores(first[:11]).returncode), (2, 2))
    run = restores(unreadable.name[:12])
    expect("the one that can't be read", (run.returncode, b"can't be read" in run.stderr), (2, True))
    expect("all digits", program("snapshots", "--full-ids", it.folder).stdout.split()[0].decode(), first)
    for wanted in (first[:12], first):
        remove(expect_restore("the readable one", it, {b"a": b"one"}, snapshot=wanted, faults=1))
    unreadable.unlink()

    second = it.snapshot("0" * 64, hostname="other")
    run = restores("latest")
    expect("two latest", (run.returncode, first in run.stderr.decode(), second in run.stderr.decode()), (2, True, True))
    third = it.snapshot("0" * 64, time="2026-01-02T03:04:06+00:00")
    expect("the latest", program("restore", it.folder, "latest", parent / "target").stdout.split()[1].decode(), third[:8])
    remove(parent / "target.incomplete")
    remove(it.folder)


def check_sizes(parent):
    """If a file's size and its pieces differ, nobody knows which is right. The pieces are kept, and it is said."""
    for size, content, is_right in [(3, ["abc"], True), (6, ["abc", "xyz"], True), (0, [], True), (None, ["abc"], True),
                                    (8, ["abc"], False), (2, ["abc"], False), (3, None, False)]:
        it = forged(parent)
        blobs = None if content is None else [it.blob("data", text.encode()) for text in content]
        entry = node("a", "file", content=blobs, size=size)
        if size is None:
            del entry["size"]
        it.finish(it.tree([entry]))
        what = f"size {size} for {content}"
        expect_check(what, it, [] if is_right else ["has another size for the file a than"])
        remove(expect_restore(what, it, {b"a" if is_right else b"a.damaged": "".join(content or []).encode()}, [] if is_right else ["the size of a: "]))
        remove(it.folder)


def check_spellings(parent):
    """Go reads `Content` as `content`, and of several the last. A repository with two spellings has two readings."""
    def attempt(what, part, tree=lambda text: text, index=lambda text: text, snapshot=lambda text: text):
        it = forged(parent)
        first, second = it.blob("data", b"abc"), it.blob("data", b"xyz")
        entry = json.dumps({"nodes": [node("a", "file", content=[first], size=3)]})
        root = it.blob("tree", tree(entry.replace("SECOND", second)).replace("SECOND", second).encode())
        pack = it.close_pack()
        write_named(it.folder / "index", seal(index(json.dumps({"packs": [pack]})).encode()))
        text = json.dumps({"time": "2026-01-02T03:04:05Z", "tree": root, "paths": ["/x"]})
        write_named(it.folder / "snapshots", seal(snapshot(text).encode()))
        for depth in ([], ["--read-data"]):
            run = program("check", *depth, it.folder)
            expect(f"check {depth} of {what}", (run.returncode, part.encode() in run.stdout), (int(bool(part)), True))
        run = program("restore", it.folder, "latest", parent / "target")
        expect(f"restore of {what}", run.returncode in (1, 2), bool(part))
        remove(it.folder)
        for path in parent.iterdir():
            remove(path)

    before = lambda more: lambda text: text.replace('"content":', more + ', "content":')
    after = lambda more: lambda text: text.replace('"size":', more + ', "size":')
    attempt("one spelling", "")
    attempt("a name that is only longer", "", tree=after('"contents": ["SECOND"], "conten": 1, "": 2'))
    for name in ("Content", "CONTENT", "content"):
        for place in (before, after):
            attempt(f"a second {name}", "is not in restic's format", tree=place(f'"{name}": ["SECOND"]'))
    # A long s, which Go takes for an s. JSON may also write a letter as an escape.
    for name in ("\u017fize", "si\\u007ae", "Size", "Mode", "mtIme", "TYPE", "Name", "linkS", "lin\u212as", "Uid", "Extended_attributes"):
        attempt(f"a second spelling {name}", "is not in restic's format", tree=after(f'"{name}": 3'))
    attempt("Nodes", "is not in restic's format", tree=lambda text: text[:-1] + ', "Nodes": []}')
    for name in ("Packs", "Blobs", "ID", "Offset", "Length", "Uncompressed_length", "Type"):
        old = name.lower() if name.lower() != "uncompressed_length" else "length"
        attempt(f"{name} in the index", "is not in restic's format",
                index=lambda text: text.replace(f'"{old}":', f'"{name}": 7, "{old}":', 1))
    for name in ("Tree", "Time", "Paths", "Hostname"):
        attempt(f"{name} in a snapshot", "is not in restic's format", snapshot=lambda text: text[:-1] + f', "{name}": null}}')


def check_lengths(parent):
    """A compressed piece says how long it is, and later pieces are placed after that. If it is wrong, its file is not."""
    for more, is_right in [(0, True), (1, False), (-1, False), (1 << 31, False)]:
        it = forged(parent)
        blobs = [it.blob("data", b"abc" * 9, compressed=True, plain_length=27 + more), it.blob("data", b"xyz")]
        it.finish(it.tree([node("a", "file", content=blobs)]))
        run = program("check", "--read-data", it.folder)
        expect(f"check of a length with {more} more", (run.returncode, b"is damaged: " in run.stdout), (int(not is_right), not is_right))
        run = program("restore", "--skip-space-check", it.folder, "latest", parent / "target")
        expect(f"restore of a length with {more} more", run.returncode, int(not is_right))
        if is_right:
            expect("the file", files(parent / "target"), {b"a": b"abc" * 9 + b"xyz"})
        remove(it.folder)
        for path in parent.iterdir():
            remove(path)


def check_days(parent):
    def is_taken(day):
        it = forged(parent)
        it.finish(it.tree([node("a", "file", content=[], mtime=f"{day}T12:00:00Z")]))
        codes = {program("check", it.folder).returncode, program("check", "--read-data", it.folder).returncode}
        run = program("restore", it.folder, "latest", parent / "target")
        expect(f"check and restore of {day}", codes, {run.returncode})
        for path in parent.iterdir():
            remove(path)
        return run.returncode == 0

    for year in (1970, 1972, 2000, 2025, 2100):
        for month in range(1, 13):
            last = calendar.monthrange(year, month)[1]
            expect(f"the last day of {year}-{month}", is_taken(f"{year}-{month:02}-{last}"), True)
            expect(f"the day after it", is_taken(f"{year}-{month:02}-{last + 1}"), False)
    for day in ("1900-02-29", "2025-00-10", "2025-13-10", "2025-06-00"):
        expect(day, is_taken(day), False)


def check_paths(parent):
    """What `list` prints of a path leads to that path, in a shell and here, and what looks alike is not printed alike."""
    # Restic writes a byte that is no UTF-8 as an escape in the name.
    names = {"a\\nb": b"a\nb", "a\\\\nb": b"a\\nb", "\\xfe": b"\xfe", "\\xff": b"\xff", "\\\\xff": b"\\xff", "'": b"'", "$'x'": b"$'x'",
             "caf\u00e9": "caf\u00e9".encode(), "cafe\u0301": "cafe\u0301".encode(), "a\u202eb": "a\u202eb".encode(), "a b": b"a b",
             "a\u00a0b": "a\u00a0b".encode(), "--path": b"--path", "$HOME": b"$HOME", "*": b"*", "\u0301": "\u0301".encode(),
             "\\x1b[31m": b"\x1b[31m", "\\x1bA": b"\x1bA", "a\u200bb": "a\u200bb".encode(), "\\\"": b'"', "\\\"\\n": b'"\n'}
    it = forged(parent)
    seconds, day = 951_868_799, "2000-02-29T23:59:59Z"
    nodes = [node(name, "file", content=[it.blob("data", raw)], mtime=day) for name, raw in names.items()]
    nodes.append(node("loose", "file", content=["0" * 64], size=77, mtime="1969-12-31T23:59:59.5+00:00"))
    below = it.tree(nodes)
    it.finish(it.tree([node("top", "dir", subtree=below, mtime="2100-03-01T01:00:00+01:00"), node("lost", "dir", subtree="0" * 64),
                       node("link", "symlink", linktarget="x"), node("pipe", "fifo")]))
    expect("the seconds of the day", datetime.datetime.fromtimestamp(seconds, datetime.UTC).isoformat(), day.replace("Z", "+00:00"))

    run = program("list", it.folder, "latest")
    usual = "2026-01-02T03:04:05Z"
    wanted = [(b"/top/" + raw, "file", str(len(raw)), day) for raw in names.values()]
    wanted += [(b"/top", "folder", "-", "2100-03-01T00:00:00Z"), (b"/top/loose", "file", "unknown", "1969-12-31T23:59:59Z"),
               (b"/lost", "folder", "-", usual), (b"/link", "link", "-", usual), (b"/pipe", "special", "-", usual)]
    expect("the list", sorted(listed(run)), sorted(wanted))
    expect("a file with a missing piece", b"fault: /top/loose: no position or length for piece " in run.stdout, True)
    expect("a folder that can't be read", (run.returncode, run.stdout.count(b"\nfault: what is in /lost can't be read: ")), (1, 1))
    lines = [unicodedata.normalize("NFC", line) for line in run.stdout.decode().splitlines()]
    expect("no two lines look the same", len(set(lines)), len(lines))
    expect("nothing moves the cursor", [line for line in lines if not line.isprintable()], [])

    for path, kind, *_ in listed(run):
        if path.startswith(b"/top/") and path != b"/top/loose":
            remove(expect_part(it, path, {path[5:]: path[5:]}))
            one = listed(program("list", it.folder, "latest", os.fsdecode(path)))
            expect(f"the list of {path}", [entry[0] for entry in one], [path])
    remove(expect_part(it, b"/pipe", {}, ["pipe: a device, socket or pipe is not restored"]))
    remove(expect_part(it, b"/top", {b"top/" + raw: raw for raw in names.values()} | {b"top/loose.damaged": b""}, ["top/loose from byte 0 on"]))
    remove(expect_part(it, b"/lost", {}, ["what was in lost: "]))
    for path in ("/top/none", "/link/x", "/top/loose/x", "/lost/x", "/top/..", "..", "/TOP"):
        for command in (["list", it.folder, "latest", path], ["restore", it.folder, "latest", parent / "target", "--path", path]):
            run = program(*command)
            expect(f"{command[0]} of {path}", (run.returncode, bool(run.stderr), names_in(parent)), (2, True, ["repository"]))
    remove(it.folder)

    # Which of the two is meant?
    it = forged(parent)
    it.finish(it.tree([node("a", "file", content=[it.blob("data", text)]) for text in (b"one", b"two")]))
    run = program("restore", it.folder, "latest", "--path", "a", parent / "target")
    expect("a name that is there twice", (run.returncode, names_in(parent)), (2, ["repository"]))
    run = program("list", it.folder, "latest")
    expect("its list", (run.returncode, len(listed(run)), run.stdout.count(b"\nfault: ")), (1, 2, 1))
    remove(it.folder)


def check_odd_entries(parent):
    """An entry that can't be read is told, and all others are restored."""
    good = lambda it, name: node(name, "file", content=[it.blob("data", name.encode())])
    late = "2026-01-02T03:04:05.1234567891Z"
    odd = [(node("b", ""), "entry 2, called b"), (node("c\\\\ d", "door"), "entry 2, called 'c\\ d'"), (node("e", "file", content=[], mtime=late), "entry 2, called e"),
           (node("..", "file", content=[]), "entry 2, called .."), (node("f\\q", "dir"), "entry 2, called 'f\\q'"),
           ({"type": "file"}, "entry 2, without a name"), (7, "entry 2, without a name")]
    for entry, called in odd:
        for is_top in (True, False):
            it = forged(parent)
            tree = it.tree([good(it, "a"), entry, good(it, "z")])
            it.finish(tree if is_top else it.tree([node("top", "dir", subtree=tree), good(it, "zz")]))
            wanted = {b"a": b"a", b"z": b"z"} if is_top else {b"top/a": b"a", b"top/z": b"z", b"zz": b"zz"}
            place = "the snapshot" if is_top else "top"
            remove(expect_restore(f"beside {called}", it, wanted, [f"{called}, in {place}: it is not in restic's format"]))
            expect_check(f"beside {called}", it, [called])
            run = program("list", it.folder, "latest")
            expect(f"the list beside {called}", (run.returncode, len(listed(run)), run.stdout.count(b"fault: ")), (1, 2 if is_top else 4, 1))
            above = "" if is_top else "/top"
            remove(expect_part(it, f"{above}/z".encode(), {b"z": b"z"}))
            if entry == odd[0][0]:
                run = program("restore", it.folder, "latest", "--path", f"{above}/b", parent / "target")
                expect("the odd entry alone", (run.returncode, b"entry 2, called b" in run.stderr, names_in(parent)), (2, True, ["repository"]))
            remove(it.folder)


def check_order(parent):
    """Restic refuses entries that are out of order, so a check says it. A restore here needs no order."""
    it = forged(parent)
    it.finish(it.tree([node(name, "file", content=[it.blob("data", name.encode())]) for name in ("z", "b")]))
    by_restic = subprocess.run(["restic", "--no-cache", "-r", it.folder, "restore", "latest", "--target", parent / "theirs"],
                               env=os.environ | {"RESTIC_PASSWORD": PASSWORD}, capture_output=True)
    expect("restic's restore", (by_restic.returncode, b"not ordered" in by_restic.stderr), (1, True))
    remove(parent / "theirs")
    expect_check("names out of order", it, ["has the name b out of order"])
    remove(expect_restore("names out of order", it, {b"z": b"z", b"b": b"b"}))
    remove(it.folder)


def check_unfinished(parent):
    """A snapshot whose file has the name of an unfinished one is told, and changes no status."""
    for end in (".partial", "-tmp-1234", "-restic-temp-0a1b", ".rest-server-temp99"):
        it = forged(parent)
        with_file(it, b"old")
        name = it.snapshot("0" * 64, time="2026-02-02T03:04:05Z")
        (it.folder / "snapshots" / name).rename(it.folder / "snapshots" / (name + end))
        line = f"not finished: {it.folder}/snapshots/{name}{end}: "
        for command in (["snapshots"], ["check"], ["list", "latest"]):
            run = program(command[0], it.folder, *command[1:])
            expect(f"{command[0]} beside {end}", (run.returncode, run.stdout.decode().count(line)), (0, 1))
        run = program("restore", it.folder, "latest", parent / "target")
        expect(f"the restore beside {end}", (run.returncode, run.stdout.decode().count(line), files(parent / "target")), (0, 1, {b"a": b"old"}))
        remove(parent / "target")
        for path in (it.folder / "snapshots").glob("?" * 64):
            path.unlink()
        run = program("restore", it.folder, "latest", parent / "target")
        expect(f"only {end}", (run.returncode, run.stderr.decode().count(line)), (2, 1))
        remove(it.folder)


def check_stray_pack(parent):
    """A pack that has lost its name is told where it is missed."""
    it = forged(parent)
    with_file(it, b"text")
    [pack] = it.packs
    path = it.pack_path(pack)
    stray = path.with_name(path.name + ".bak")
    stray.write_bytes(b"")
    expect_check("a file beside a pack", it, [f"{stray} was not read"])
    remove(expect_restore("a file beside a pack", it, {b"a": b"text"}))
    path.rename(stray)
    run = program("restore", it.folder, "latest", parent / "target")
    expect("a pack with another name", (run.returncode, run.stdout.decode().count(f"fault: {stray} was not read")), (1, 1))
    remove(parent / "target.incomplete")
    remove(it.folder)


def check_empty_path(parent):
    it = forged(parent)
    with_file(it, b"text")
    for command in (["list", it.folder, "latest", ""], ["restore", "--path", "", it.folder, "latest", parent / "target"]):
        run = program(*command)
        expect(f"{command[0]} of an empty path", (run.returncode, run.stdout, b"PATH is empty" in run.stderr), (2, b"", True))
    remove(expect_part(it, b"/", {b"a": b"text"}))
    remove(it.folder)


def check_random_paths(parent):
    """Names of the parts that a shell could take for something else, in any order."""
    parts = [b"\\", b"\\", b"'", b'"', b"\n", b"\r", b"\t", b"\x1b", b"\x7f", b"\xff", b"\xe2\x80", b"\xe2\x80\xae", "\u0301".encode(),
             "\u00e9".encode(), b"n", b"x41", b"101", b"u0041", b"cA", b"a", b"0", b" ", b"$", b"`", b"!", b"*", b"?", b"~", b"=", b"#", b"%",
             b"&", b";", b"|", b"(", b"{a,b}", b"[a]", b"<", b"-", b"^"]
    known = [b"it's\\new", b"it's\new", b"don't\\101", b"don'tA", b"\xff\\n", b"\xff\n"]
    names = sorted({*known, *(b"".join(random.choices(parts, k=random.randrange(1, 9))) for _ in range(3000))} - {b".", b".."})
    it = forged(parent)
    # Restic reads any byte in this form.
    written = lambda name: "".join(f"\\x{byte:02x}" for byte in name)
    it.finish(it.tree([node(written(name), "file", content=[it.blob("data", name)]) for name in names]))
    run = program("list", it.folder, "latest")
    expect("the list of random names", (run.returncode, [path[1:] for path, *_ in listed(run)]), (0, names))
    expect("no two of them are printed alike", len(set(run.stdout.splitlines())), len(names))
    for name in known + random.sample(names, 20):
        remove(expect_part(it, b"/" + name, {name: name}))
    remove(it.folder)


def expect_part(it, path, wanted, missing=()):
    return expect_restore(f"restoring {path}", it, wanted, missing, more=["--path", os.fsdecode(path)])


def names_in(folder):
    return sorted(path.name for path in folder.iterdir())


def check_quotes(parent):
    """restic writes names as Go quotes them. The wanted bytes are written out here, and restic must agree on what is none."""
    names = {"plain": b"plain", "\\n": b"\n", "\\\\n": b"\\n", "\\\"": b'"', "\\xff\\u00e9": b"\xff\xc3\xa9", "\t": b"\t", "\u00e9": b"\xc3\xa9",
             "a\nb": None, 'a"b': None, "a\\": None, "\\'": None}
    for text, name in names.items():
        it = forged(parent)
        it.finish(it.tree([node(text, "file", content=[it.blob("data", b"x")])]))
        by_restic = subprocess.run(["restic", "--no-cache", "-r", it.folder, "restore", "latest", "--target", parent / "theirs"],
                                   env=os.environ | {"RESTIC_PASSWORD": PASSWORD}, capture_output=True)
        expect(f"restic's restore of {text!r}", (by_restic.returncode == 0, files(parent / "theirs") if name else None),
               (name is not None, {name: b"x"} if name else None))
        if name is None:
            expect_check(f"the name {text!r}", it, ["is not in restic's format"])
            expect_restore(f"the name {text!r}", it, {}, ["entry 1, called "])
        else:
            expect_check(f"the name {text!r}", it, [])
            expect_restore(f"the name {text!r}", it, {name: b"x"})
        for path in parent.iterdir():
            remove(path)


def of_three(it, **more):
    """A file of three pieces, each in a pack of its own, and its tree in a fourth. Gives what an index would say of the packs."""
    packs = []
    for text in (b"keep", b"gone", b"also"):
        it.blob("data", text)
        packs.append(it.close_pack())
    root = it.tree([node("a", "file", content=[pack["blobs"][0]["id"] for pack in packs], size=12)])
    it.snapshot(root, **more)
    return [*packs, it.close_pack()]


def check_unlisted(parent):
    """What no index file names is found by the packs' own headers. What is lost is said with the place where it is missing."""
    whole = {b"a": b"keepgonealso"}

    def attempt(what, wanted, missing, still_missing, change, faults=0):
        it = forged(parent)
        change(it, of_three(it))
        for depth in ([], ["--read-data"]):
            run = program("check", *depth, it.folder)
            found = run.stdout.decode().split("With them, this is missing:\n")
            expect(f"{what}: check {depth}", (run.returncode, len(found), run.stderr), (1, 2, b""))
            lines = [line for line in found[1].splitlines() if line.startswith("  ")]
            expect(f"{what}: what check {depth} still misses", [part in line for part, line in zip(still_missing, lines, strict=True)],
                   [True] * len(still_missing))
        expect_restore(what, it, wanted, missing, faults=faults)
        for path in parent.iterdir():
            remove(path)

    attempt("no index file", whole, [], ["nothing"], lambda it, packs: None)
    attempt("an index file without the middle", whole, [], ["nothing"], lambda it, packs: it.index(packs[:1] + packs[2:]))
    attempt("an index file without the tree", whole, [], ["nothing"], lambda it, packs: it.index(packs[:3]))

    def lose_middle(it, packs):
        it.index(packs[:1] + packs[2:3])
        it.pack_path(packs[1]).unlink()
    attempt("no word of the middle", {b"a.damaged": b"keep"}, ["a from byte 4 on"], ["is missing: no pack is known"], lose_middle)

    def damage_unlisted(it, packs):
        it.index(packs[:1] + packs[2:3])
        path = it.pack_path(packs[1])
        path.write_bytes(path.read_bytes()[:-1] + b"x")
    attempt("the middle in a damaged pack", {b"a.damaged": b"keep"}, ["a from byte 4 on"], ["is missing: no pack is known"], damage_unlisted, 1)

    # The pack that the index names is gone, and another one has the same piece.
    it = forged(parent)
    packs = of_three(it)
    it.index(packs)
    it.pack_path(packs[1]).unlink()
    run = program("check", "--read-data", it.folder)
    expect("check without the middle", (run.returncode, b"no copy that an index file names is undamaged" in run.stdout), (1, True))
    remove(expect_restore("a lost pack", it, {b"a.damaged": b"keep\0\0\0\0also"}, ["1 of the 3 pieces of a, "]))
    it.blob("data", b"more")
    it.blob("data", b"gone")
    it.close_pack()
    run = program("check", "--read-data", it.folder)
    expect("check with a second copy", (run.returncode, b"this is missing:\n  nothing\n" in run.stdout), (1, True))
    remove(expect_restore("a second copy", it, whole))
    remove(it.folder)


def check_two_lengths(parent):
    """Two places give one piece different lengths. The one that can be read is right, whichever comes first in the index."""
    for wrong in (3, 5):
        for is_lost, is_listed in [(True, True), (False, True), (True, False)]:
            it = forged(parent)
            it.blob("data", b"gone", compressed=True, plain_length=wrong)
            liar = it.close_pack()
            packs = of_three(it)
            it.index([liar, *packs] if is_listed else [liar, packs[0], *packs[2:]])
            if is_lost:
                it.pack_path(liar).unlink()
            what = f"a lie of {wrong} bytes, lost {is_lost}, the truth listed {is_listed}"
            run = program("check", "--read-data", it.folder)
            expect(f"{what}: check", (run.returncode, not is_listed or b"has two lengths" in run.stdout), (1, True))
            remove(expect_restore(what, it, {b"a": b"keepgonealso"}, faults=1))
            if is_listed:
                it.pack_path(packs[1]).unlink()
                remove(expect_restore(f"{what}, all lost", it, {b"a.damaged": b"keep"}, ["a from byte 4 on"], faults=1))
            remove(it.folder)


random.seed(1)
with tempfile.TemporaryDirectory() as folder:
    parent = pathlib.Path(folder)
    check_times(parent)
    check_names(parent)
    check_choice(parent)
    check_sizes(parent)
    check_spellings(parent)
    check_lengths(parent)
    check_days(parent)
    check_quotes(parent)
    check_paths(parent)
    check_random_paths(parent)
    check_odd_entries(parent)
    check_order(parent)
    check_unfinished(parent)
    check_stray_pack(parent)
    check_empty_path(parent)
    check_unlisted(parent)
    check_two_lengths(parent)
print("what the repositories have is restored, and what is wrong with them is told")
