"""Makes repositories and backups, and has the installed restic check, restore and continue them.

Usage: tests/backups.py [SEED] PROGRAM. It needs about 500 MB in TMPDIR.
"""

import itertools
import json
import os
import pathlib
import random
import re
import signal
import subprocess
import sys
import tempfile
import time

from forge import Forged
from helpers import PASSWORD, PROGRAM, contents, described, expect, expect_same, program, remove, restic
from sources import change_source, make_source
from watched import path_of, watched

RENAMEAT2 = 316

LARGE_BYTES = 40_000_000
# Far from UTC, and the same in all years: `zones.py` has zones whose clocks change.
os.environ["TZ"] = "Etc/GMT+9"


def back_up(what, repository, *paths, status=0, end=b"complete: snapshot "):
    run = program("backup", repository, *paths)
    expect(what, (run.returncode, run.stderr, run.stdout.splitlines()[-1][:len(end)]), (status, b"", end))
    return run.stdout.split()[-1].decode()


def snapshot(repository):
    """What restic says of the newest one."""
    return json.loads(restic(repository, "snapshots", "--json"))[-1]


def pieces_in(repository):
    """All pieces of files that the index files list. Each is there as often as it is stored."""
    return sorted(line for line in restic(repository, "list", "blobs").splitlines() if line.startswith("data"))


def nodes_of(repository, name, folder):
    """The entries of this folder in the snapshot."""
    return json.loads(restic(repository, "cat", "tree", f"{name}:{folder}"))["nodes"]


def tree_of(repository, name, folder):
    """The hash of the folder's listing. Those of the folders above it change when restic makes a temporary file in one."""
    return next(node["subtree"] for node in nodes_of(repository, name, folder.parent) if node["name"] == folder.name)


def expect_sound(repository):
    restic(repository, "check", "--read-data")
    run = program("check", "--read-data", repository)
    expect("our check", (run.returncode, run.stdout.splitlines()[-1]), (0, b"no faults"))


def expect_restored(what, repository, name, source, parent):
    """By restic, with all that it keeps of a file, and by this program."""
    theirs, ours = parent / "theirs", parent / "ours"
    restic(repository, "restore", f"{name}:{source.parent}", "--target", theirs)
    wanted = {path: entry for path, entry in contents(source).items()}
    expect_same(what, contents(theirs / source.name), wanted)
    expect(f"{what}, its folder", described(theirs / source.name, None), described(source, None))
    if (source / "later").exists():
        expect(f"{what}, an attribute", os.getxattr(theirs / source.name / "later", "user.note"), b"attribute")
        expect(f"{what}, a hard link", os.path.samefile(*[theirs / source.name / name for name in ("holes", "holes too")]), True)
    remove(theirs)
    run = program("restore", repository, name, "--path", source, ours)
    expect(f"{what}, by us", (run.returncode, run.stderr), (1, b""))
    expect("no publication with a skipped pipe or bit", ours.exists(), False)
    ours = parent / "ours.incomplete"
    if (source / "later").exists():
        expect(f"{what}, our attribute", os.getxattr(ours / source.name / "later", "user.note"), b"attribute")
        expect(f"{what}, our hard link", (ours / source.name / "holes").samefile(ours / source.name / "holes too"), True)
    found = contents(ours / source.name)
    expect_same(f"{what}, by us", found, {path: entry for path, entry in wanted.items() if entry != ("special",)})
    remove(ours)


def check_beside_restic(parent, made_by_restic):
    """What one program saved, the other finds unchanged, with all that is known of each file."""
    repository, source = parent / "repository", parent / "place" / "source"
    source.parent.mkdir()
    make_source(source, LARGE_BYTES)
    if made_by_restic:
        restic(repository, "init")
    else:
        run = program("init", repository)
        expect("init", (run.returncode, run.stderr), (0, b""))
    names = []
    for i in range(2):
        before = contents(repository)
        first, second = [lambda: back_up("a backup", repository, source), lambda: restic(repository, "backup", "--force", source)][:: 1 if i == 0 else -1]
        first()
        pieces = pieces_in(repository)
        second()
        [ours, theirs] = json.loads(restic(repository, "snapshots", "--json"))[-2:][:: 1 if i == 0 else -1]
        trees = [tree_of(repository, snapshot["id"], source) for snapshot in (ours, theirs)]
        expect("the tree of both", trees[0], trees[1])
        if i == 0:
            expect("the pieces after the second one", pieces_in(repository), pieces)
        after = contents(repository)
        expect("files that were there before", {path: after.get(path) for path in before if before[path][0] == "file"}, {path: entry for path, entry in before.items() if entry[0] == "file"})
        expect("what they say of the machine", [ours[key] for key in ("hostname", "username", "uid", "gid", "paths")], [theirs[key] for key in ("hostname", "username", "uid", "gid", "paths")])
        expect_restored("a restore", repository, ours["id"], source, parent)
        names.append(ours["id"])
        if i == 0:
            change_source(source, LARGE_BYTES)
    expect_sound(repository)
    restic(repository, "forget", names[0], "--prune", "--max-unused", "0")
    expect_restored("after a prune", repository, names[1], source, parent)
    expect("locks that are left", list((repository / "locks").iterdir()), [])
    remove(source.parent)
    print(f"a repository of {'restic' if made_by_restic else 'ours'}: both programs save the same, and restore what the other one saved")
    return repository


def check_places(repository, parent):
    """Several paths, of which some lie in others, are one snapshot, as with restic."""
    top = parent / "top"
    for name in ("a/one", "a/two", "b/three", "c"):
        (top / name).parent.mkdir(parents=True, exist_ok=True)
        (top / name).write_text(name)
    (top / "way").symlink_to("a")
    paths = [top / "b" / "three", top / "a", top / "a" / "one"]
    back_up("three paths", repository, *paths)
    ours = snapshot(repository)
    restic(repository, "backup", *paths[:2])
    trees = [tree_of(repository, name, top) for name in (ours["id"], snapshot(repository)["id"])]
    expect("the tree of several paths", *trees)
    expect("the paths", ours["paths"], sorted(map(str, paths)))

    back_up("a path behind a link", repository, top / "way" / "one")
    restic(repository, "restore", "latest", "--target", parent / "theirs")
    expect("a path behind a link", (parent / "theirs" / str(top / "way" / "one").lstrip("/")).read_text(), "a/one")
    remove(parent / "theirs")

    run = subprocess.run([PROGRAM, "backup", repository, ".//a/.", "c"], cwd=top, env=os.environ | {"RESTIC_PASSWORD": PASSWORD}, capture_output=True)
    expect("paths from here", (run.returncode, snapshot(repository)["paths"]), (0, [str(top / "a"), str(top / "c")]))

    (top / "copy").mkdir()
    subprocess.run(["cp", "-r", repository, top / "copy" / "repository"], check=True)
    run = program("backup", top / "copy" / "repository", top)
    left_out = b"left out: " + os.fsencode(top / "copy" / "repository") + b": this is the repository itself"
    expect("a repository in what is saved", (run.returncode, left_out in run.stdout), (0, True))
    remove(top)
    print("paths: several, nested, relative and behind links, and a repository among them")


def check_names(repository, parent):
    """Each character is in the name of a file, also what is none in UTF-8. Such a listing is the same from restic, which otherwise
    refuses to rewrite it."""
    folder = parent / "names"
    folder.mkdir()
    characters = [chr(i).encode("utf-8", "surrogatepass") for i in range(1, sys.maxunicode + 1) if chr(i) != "/"]
    for some in itertools.batched(characters + [bytes([i]) for i in range(0x80, 0x100)], 50):
        os.close(os.open(os.fsencode(folder) + b"/" + b"".join(some), os.O_CREAT))
    ours = back_up("a folder with all characters", repository, folder)
    restic(repository, "backup", "--force", folder)
    trees = [tree_of(repository, name, folder) for name in (ours, snapshot(repository)["id"])]
    expect("the tree of a folder with all characters", *trees)
    restic(repository, "rewrite", "--exclude", "a*", ours)
    remove(folder)
    print("names with each character of Unicode: the same listing as restic's, and restic can rewrite it")


def check_shifted(repository, parent):
    """A byte in front of a large file moves all that follows, and most of its pieces are found again."""
    file = parent / "large"
    file.write_bytes(random.randbytes(LARGE_BYTES))
    size = lambda: sum(path.stat().st_size for path in (repository / "data").glob("*/*"))
    back_up("a large file", repository, file)
    before = size()
    file.write_bytes(b"!" + file.read_bytes())
    back_up("a large file with one byte more", repository, file)
    expect(f"whether most of it was found again, of {LARGE_BYTES} bytes {size() - before} were not", size() - before < LARGE_BYTES / 4, True)
    before = size()
    restic(repository, "backup", "--force", file)
    expect("whether restic finds all of it", size() - before < 100_000, True)
    file.unlink()
    print("a large file that shifts by one byte: its pieces are found again")


def check_long(repository, parent):
    """Many files in one folder, many folders in each other, and a file of zeros, which is one piece again and again."""
    source = parent / "long"
    (source / "wide").mkdir(parents=True)
    for i in range(20_000):
        (source / "wide" / str(i)).write_text(str(i % 100))
    with open(source / "zeros", "wb") as file:
        file.truncate(3 * 8_388_608 + 5)
    os.makedirs(source / "/".join("d" * 300))
    back_up("a wide and deep folder", repository, source)
    ours = snapshot(repository)["tree"]
    restic(repository, "backup", "--force", source)
    expect("the tree of a wide and deep folder", ours, snapshot(repository)["tree"])
    path = str(source)
    descriptor = os.open(source, os.O_RDONLY)
    for _ in range(1000):
        os.mkdir("e", dir_fd=descriptor)
        below = os.open("e", os.O_RDONLY, dir_fd=descriptor)
        os.close(descriptor)
        descriptor = below
    os.close(descriptor)
    run = program("backup", repository, path)
    expect("too deep a folder", (run.returncode, b"it lies in more than 900 folders" in run.stdout, b"NOT COMPLETE" in run.stdout), (1, True, True))
    expect_sound(repository)
    remove(source)
    print("a folder with 20,000 files, 300 folders in each other, and more folders than are open at once")


def check_many_pieces(parent):
    """So many tiny files that one pack can't have them all, and that they are listed before the backup ends."""
    repository, folder = parent / "tiny", parent / "folder"
    expect("init", program("init", repository).returncode, 0)
    for i in range(60_000):
        if i % 1000 == 0:
            (folder / str(i)).mkdir(parents=True)
        (folder / str(i // 1000 * 1000) / str(i)).write_bytes(i.to_bytes(3))
    calls = 0

    def kill_at_second_index(process, descriptor, *_):
        nonlocal calls
        calls += path_of(process, descriptor).endswith("/index")
        if calls == 2:
            os.kill(process, signal.SIGKILL)
            time.sleep(0.1)
    run = watched([PROGRAM, "backup", repository, folder], RENAMEAT2, kill_at_second_index, PASSWORD.encode())
    indexes = [path.name for path in (repository / "index").iterdir() if len(path.name) == 64]
    expect("a backup that is killed", (run.returncode, len(indexes)), (-signal.SIGKILL, 1))
    restic(repository, "unlock", "--remove-all")
    back_up("many pieces", repository, folder)
    pieces = pieces_in(repository)
    expect("pieces, and those that are stored twice", (len(pieces), len(pieces) - len(set(pieces))), (60_000, 0))
    headers = [int.from_bytes(path.read_bytes()[-4:], "little") for path in (repository / "data").glob("*/*")]
    expect("the longest header", max(headers), 50_000 * 37 + 32)
    expect_sound(repository)
    remove(repository)
    remove(folder)

    # An entry takes 37 bytes, and the seal 32.
    for count, status in ((453_437, 0), (453_438, 1)):
        it = Forged(repository, PASSWORD)
        tree = it.tree([])
        tiny = it.blobs[0]["length"]
        it.blobs += [{"id": "0" * 64, "type": "data", "offset": tiny + 32 * i, "length": 32} for i in range(count - 1)]
        it.pack += bytes(32 * (count - 1))
        it.finish(tree, change=lambda blobs: blobs[:1])
        run = program("check", repository)
        expect(f"a pack of {count} pieces", (run.returncode, b"longer than 16 MiB" in run.stdout), (status, status == 1))
        remove(repository)
    print("60000 tiny files are in packs that restic can read, and a header that is too long for it is named")


def check_first_backup(parent):
    repository, source = parent / "first", parent / "letters"
    source.mkdir()
    letter = source / "letter"
    letter.write_text("Sunday")
    run = program("backup", repository, source)
    expect("a disk that is away", (run.returncode, run.stderr, repository.exists()), (
        10, os.fsencode(repository) + b" is no repository: it has no file `config`. Check that the disk is mounted and the folder is right. Do not run `init` to open a backup.\n", False))
    expect("init", program("init", repository).returncode, 0)
    letter.chmod(0)
    try:
        run = program("backup", repository, source)
        expect("a first gap is visible", b"[incomplete]" in program("snapshots", repository).stdout, True)
        expect("the first backup missed a letter", (run.returncode, b"missing:" in run.stdout), (1, True))
    finally:
        letter.chmod(0o600)
    for options in ([], ["--read-data"]):
        run = program("check", *options, repository)
        expect("a sound backup can lack a file", (run.returncode, run.stdout.splitlines()[-2:]), (
            0, [b"This checks what was saved. It cannot tell which files the backup missed.", b"no faults"]))
    remove(repository)
    remove(source)


def check_refusals(repository, parent):
    file = parent / "file"
    file.write_text("x")
    before = contents(repository)
    (parent / "link").symlink_to("file")
    (parent / "beside").symlink_to(repository)
    (parent / "folder").mkdir()
    (parent / "folder" / "via").symlink_to(parent)
    behind = parent / "folder" / "via" / "file"
    cases = [
        ("a missing path", [parent / "no"], b"No such file"),
        ("a link", [parent / "link"], b"name what it leads to, " + os.fsencode(file)),
        ("two dots", [parent / ".." / parent.name / "file"], b"without `..`"),
        ("an empty path", [""], b"without `..`"),
        ("the repository", [repository], b"in the repository itself"),
        ("a folder of the repository", [parent / "beside" / "data"], b"in the repository itself"),
        ("a path behind a link in another one", [behind, parent / "folder"],
         b"%s lies in %s, but behind a link, and only the link would be saved: name %s instead of it" % tuple(map(os.fsencode, (behind, parent / "folder", file)))),
        ("one good and one bad path", [file, parent / "no"], b"No such file"),
    ]
    for what, paths, why in cases:
        run = program("backup", repository, *paths)
        expect(what, (run.returncode, run.stdout, why in run.stderr), (2, b"", True))
    expect("no paths", program("backup", repository).returncode, 2)
    asked = [program("--help"), program("backup", "--help"), program("restore", "--path", "a", "--help", repository)]
    expect("help after a command", [(run.returncode, run.stdout) for run in asked], [(0, asked[0].stdout)] * 3)
    expect("which folder is a repository", b"\nREPOSITORY is the folder that holds `config`." in asked[0].stdout, True)
    run = program("--version")
    expect("the version", (run.returncode, re.fullmatch(rb"rattlic \d+\.\d+\.\d+\n", run.stdout) is not None), (0, True))
    expect("a wrong password", program("backup", repository, file, password="no").returncode, 12)
    expect("no repository", program("backup", parent / "no", file).returncode, 10)
    expect_same("the repository after refusals", contents(repository), before)

    made = parent / "made"
    expect("no password", (program("init", made, password="").returncode, made.exists()), (2, False))
    expect("no folder above", program("init", made / "in it").returncode, 2)
    made.mkdir()
    expect("an empty folder", program("init", made).returncode, 0)
    run = program("init", made)
    expect("a repository", (run.returncode, b"is a repository already" in run.stderr), (2, True))
    (made / "config").rename(parent / "config")
    before = contents(made)
    run = program("init", made)
    expect("a folder with files", (run.returncode, b"is not empty" in run.stderr), (2, True))
    expect_same("a folder with files", contents(made), before)
    remove(made)
    remove(parent / "folder")
    for name in ("file", "link", "beside", "config"):
        (parent / name).unlink()
    print("what is refused changes nothing")


def check_copies(repository, parent):
    """A copy may lack empty folders, and may be shared with a group."""
    copy, file = parent / "copy", parent / "file"
    subprocess.run(["cp", "-r", repository, copy], check=True)
    file.write_bytes(random.randbytes(100))
    for folder in [copy / "locks", *(copy / "data").iterdir()]:
        if not any(folder.iterdir()):
            folder.rmdir()
    (copy / "config").chmod(0o440)
    back_up("a copy without empty folders", copy, file)
    modes = {oct(path.stat().st_mode & 0o777) for path in (copy / "snapshots").iterdir()}
    expect("files for the group", "0o440" in modes, True)
    expect_sound(copy)

    # An index file or a pack that is lost is not relied on.
    tree = tree_of(copy, snapshot(copy)["id"], parent)
    for path in (copy / "data").glob("*/*"):
        path.unlink()
    run = program("backup", copy, file)
    expect("a backup into a damaged repository", (run.returncode, b"fault: " in run.stdout, b"\ncomplete: " in run.stdout), (1, True, True))
    expect("the same tree", tree_of(copy, snapshot(copy)["id"], parent), tree)
    run = program("restore", copy, "latest", "--path", file, parent / "ours")
    expect("its restore", (run.returncode, b"\ncomplete" in run.stdout), (0, True))
    for folder in ("ours", "copy", "file"):
        remove(parent / folder)
    print("copies: without empty folders, for a group, and with lost packs")


def check_damaged_packs(parent):
    """A pack whose size or header is not right, or that can't be opened, is not relied on."""
    repository, file = parent / "repository", parent / "file"
    program("init", repository)
    file.write_bytes(random.randbytes(3_000_000))
    back_up("a backup", repository, file)
    pack = max((repository / "data").glob("*/*"), key=lambda path: path.stat().st_size)
    good = pack.read_bytes()
    cases = [("one byte less", good[:-1]), ("one byte more", good + b"x"), ("without its header", good[:-60]),
             ("a changed header", good[:-20] + bytes([good[-20] ^ 1]) + good[-19:]), ("empty", b""), ("closed to us", None)]
    for what, damaged in cases:
        copy = parent / "copy"
        subprocess.run(["cp", "-r", repository, copy], check=True)
        victim = copy / pack.relative_to(repository)
        victim.chmod(0o600)
        if damaged is None:
            victim.chmod(0)
        else:
            victim.write_bytes(damaged)
        run = program("backup", copy, file)
        faults = [line for line in run.stdout.splitlines() if line.startswith(b"fault: ")]
        found = (run.returncode, [victim.name.encode() in line for line in faults], b"\ncomplete: " in run.stdout)
        expect(f"a pack: {what}", found, (1, [True], True))
        run = program("restore", copy, "latest", "--path", file, parent / "ours")
        expect(f"a pack: {what}, the restore", (run.returncode, (parent / "ours" / "file").read_bytes() == file.read_bytes()), (0, True))
        remove(parent / "ours")
        remove(copy)
    remove(repository)
    file.unlink()
    print("packs with a wrong size or header, or that can't be opened, are named, and what they had is saved again")


random.seed(int(sys.argv[1]) if len(sys.argv) > 2 else 1)
with tempfile.TemporaryDirectory() as parent:
    parent = pathlib.Path(parent)
    check_first_backup(parent)
    remove(check_beside_restic(parent, made_by_restic=True))
    repository = check_beside_restic(parent, made_by_restic=False)
    check_places(repository, parent)
    check_names(repository, parent)
    check_shifted(repository, parent)
    check_long(repository, parent)
    check_refusals(repository, parent)
    check_copies(repository, parent)
    remove(repository)
    check_many_pieces(parent)
    check_damaged_packs(parent)
