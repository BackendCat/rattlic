"""`prune` and `forget` on repositories that other programs, or a program that was killed, have left in a strange state.

Usage: tests/strange.py PROGRAM [CHECK]... It needs about 10 MB in TMPDIR.
"""

import datetime
import errno
import functools
import json
import os
import pathlib
import shutil
import signal
import sys
import tempfile
import time

from forge import Forged, name_of, node, seal, unseal, write_named
from helpers import PASSWORD, PROGRAM, contents, expect, expect_same, program, restic
from watched import text_at, watched, watched_calls

STAT, LSTAT, OPENAT, NEWFSTATAT, UNLINKAT, SYNCFS, STATX = 4, 6, 257, 262, 263, 306, 332


class Repository(Forged):
    """One snapshot with the file `x`, which has the piece `abc`. The pack may have more, which nothing needs."""

    def __init__(self, folder, more=None):
        super().__init__(folder, PASSWORD)
        self.piece = self.blob("data", b"abc")
        if more:
            self.blob("data", more)
        self.data = self.close_pack()
        self.root = self.tree([node("x", "file", content=[self.piece], size=3)])
        self.trees = self.close_pack()
        self.name = self.snapshot(self.root)

    def waste(self, content=b"waste"):
        self.blob("data", content)
        return self.close_pack()

    def index_of(self, value):
        return write_named(self.folder / "index", seal(json.dumps(value).encode()))


def names_in(folder):
    return {path.name for path in folder.rglob("*") if path.is_file()}


def files_of(folder):
    return {path: entry for path, entry in contents(folder).items() if entry[0] != "folder"}


def expect_whole(what, it):
    restic(it.folder, "check", "--read-data")
    run = program("check", "--read-data", it.folder)
    expect(f"{what}: {run.stdout}", run.returncode, 0)
    expect(what, restic(it.folder, "dump", it.name, "/x"), "abc")


def expect_refused(what, it, *words, command=("prune",)):
    """With and without `--dry-run`, and nothing is changed."""
    for trial in (["--dry-run"], []):
        before = files_of(it.folder)
        run = program(command[0], *trial, *command[1:], it.folder)
        said = [word for word in words if word.encode() not in run.stderr]
        expect(f"{what} {trial}: {run.stdout} {run.stderr}", (run.returncode, run.stdout, said), (2, b"", []))
        expect_same(what, files_of(it.folder), before)


def check_unlisted_copies(parent):
    """A pack that no index file names stays if it has a copy of something needed. The copy may be the only good one."""
    it = Repository(parent / "copy")
    it.index(it.packs)
    it.blob("data", b"abc", True)
    it.blob("data", b"unneeded")
    copy = it.close_pack()
    waste = it.waste()
    size = it.pack_path(copy).stat().st_size
    for trial in (["--dry-run"], []):
        run = program("prune", *trial, it.folder)
        expect(f"an unlisted copy {trial} {run.stderr}", (run.returncode, f"1 pack with {size} bytes" in run.stdout.decode()), (0, True))
    expect("what stays", (it.pack_path(copy).exists(), it.pack_path(waste).exists()), (True, False))
    damaged = it.pack_path(it.data)
    content = bytearray(damaged.read_bytes())
    content[16] ^= 1
    damaged.chmod(0o600)
    damaged.write_bytes(content)
    expect("restic repairs", b"abc", dump_after_repair(it, damaged))


def dump_after_repair(it, damaged):
    """The file `x`, once restic has put the damaged pack aside and made new index files."""
    damaged.rename(it.folder / "damaged")
    restic(it.folder, "repair", "index", "--read-all-packs")
    return restic(it.folder, "dump", it.name, "/x").encode()


def check_stray_files(parent):
    """An unlisted pack without a header that can be read stays, and is named. The rest is done."""
    it = Repository(parent / "stray")
    waste = it.waste()
    it.index(it.packs)
    stray = write_named(it.folder / "data" / name_of(b"bad")[:2], b"bad")
    for trial in (["--dry-run"], []):
        run = program("prune", *trial, it.folder)
        lines = run.stdout.decode().splitlines()
        named = [line for line in lines if line.startswith("fault: ") and stray in line]
        expect(f"a stray file {trial}: {lines} {run.stderr}", (run.returncode, len(named)), (1, 1))
        expect(f"the way out: {named}", "`restic prune` removes" in named[0], True)
    expect("what stays", (stray in names_in(it.folder / "data"), it.pack_path(waste).exists()), (True, False))
    restic(it.folder, "check", "--read-data")
    restic(it.folder, "prune")
    expect("a prune after restic's", program("prune", it.folder).returncode, 0)
    expect_whole("a stray file", it)


def check_links(parent):
    """What lies behind a link may belong to another repository."""
    for what in ("data", "index", "snapshots", "locks", "keys", "config", "shard", "pack", "snapshot", "index file"):
        it = Repository(parent / f"link {what}")
        it.waste()
        listed = it.index(it.packs)
        later = it.snapshot(it.root, time="2026-01-03T03:04:05Z")
        path = {"shard": it.pack_path(it.data).parent, "pack": it.pack_path(it.data), "snapshot": it.folder / "snapshots" / it.name,
                "index file": it.folder / "index" / listed}.get(what, it.folder / what)
        aside = parent / f"aside {what}"
        path.rename(aside)
        path.symlink_to(aside)
        there = files_of(aside) if aside.is_dir() else None
        expect_refused(f"prune with a link for {what}", it, str(path), "link")
        expect_refused(f"forget with a link for {what}", it, str(path), "link", command=("forget", "--keep-last", "1"))
        expect(f"behind the link for {what}", files_of(aside) if aside.is_dir() else None, there)
        expect("snapshots", (it.folder / "snapshots" / later).exists(), True)
    it = Repository(parent / "behind")
    waste = it.waste()
    it.index(it.packs)
    root = parent / "root"
    root.symlink_to(it.folder)
    expect("a link to the whole repository", program("prune", root).returncode, 0)
    expect("what went", it.pack_path(waste).exists(), False)


def check_unclear_names(parent):
    """Two paths that are no UTF-8 may look the same in the snapshots. So `--keep-last` can't tell which ones are of one group."""
    for what in ("rattlic", "restic"):
        folder = parent / f"names {what}"
        Forged(folder, PASSWORD)
        for end in (b"\xfe", b"\xff"):
            file = parent / os.fsdecode(b"file" + end)
            file.write_bytes(end)
            if what == "rattlic":
                expect("backup", program("backup", folder, file).returncode, 0)
            else:
                restic(folder, "backup", "-q", file)
        for trial in (["--dry-run"], []):
            run = program("forget", *trial, "--keep-last", 1, folder)
            expect(f"unclear paths {trial}: {run.stdout}", (run.returncode, b"these stay: 2 snapshots" in run.stdout), (0, True))
        expect("snapshots", len(list((folder / "snapshots").iterdir())), 2)
    it = Repository(parent / "host")
    it.index(it.packs)
    for host in ("a\ufffd", "a\ufffd", "clear", "clear"):
        it.snapshot(it.root, hostname=host, time=f"2026-01-02T03:04:{len(list((it.folder / 'snapshots').iterdir())):02}Z")
    run = program("forget", "--keep-last", 1, it.folder)
    expect(f"an unclear host: {run.stdout}", (run.returncode, len(list((it.folder / "snapshots").iterdir()))), (0, 4))


def check_failing_looks(parent):
    """An error when a folder is looked at is no proof that there is none. Each such call fails once. `check` may also get the same
    answer in another way."""
    calls = 0
    first = Repository(parent / "looks")
    first.index(first.packs)
    first.index([first.waste()])
    sound = program("check", first.folder).stdout
    for command, arguments in (("prune", []), ("prune", ["--dry-run"]), ("check", []), ("backup", [])):
        for number in (STAT, LSTAT, NEWFSTATAT, STATX, OPENAT):
            wanted = 0
            snapshot_reads = 0
            while True:
                wanted += 1
                copy, count, failed = parent / "copy", 0, None
                shutil.copytree(first.folder, copy)

                def fail(process, one, two, *_):
                    nonlocal count, failed
                    path = os.fsdecode(text_at(process, one if number in (STAT, LSTAT) else two))
                    if path.startswith("/") and not path.startswith(str(copy)) or path.startswith("/proc"):
                        return None
                    count += 1
                    if count == wanted:
                        failed = path
                        return errno.EIO
                more = [parent / "looks" / "config"] if command == "backup" else []
                given = [command, *arguments, copy, *more]
                run = watched_calls([PROGRAM, *given], [number], lambda _, *call: fail(*call), PASSWORD.encode())
                shutil.rmtree(copy)
                if failed is None:
                    break
                calls += 1
                said = os.strerror(errno.EIO).encode() in run.stderr + run.stdout
                if command == "backup" and number == OPENAT and failed == str(copy / "snapshots"):
                    snapshot_reads += 1
                    if snapshot_reads <= 2:
                        reason, _, stopped = run.stderr.partition(os.strerror(errno.EIO).encode())
                        expect("the failed read before its consequence", (run.returncode, b"snapshots" in reason, b"no new snapshot" in stopped), (2, True, True))
                expect(f"{command} {arguments}, look {wanted} of the kind {number} at {failed!r} fails: {run.stdout} {run.stderr}",
                       (run.returncode != 0, said) == (True, True) or command == "check" and run.stdout == sound, True)
            if command == "backup" and number == OPENAT:
                expect("both snapshot listings were tried", snapshot_reads >= 2, True)
    print(f"each of {calls} failing looks is told")


def check_index_files(parent):
    """Index files that do not say the same, or say more than is known, stop a prune. restic can write them anew."""
    def partial(it):
        it.index([it.data])
        return [it.index([it.trees, it.data | {"blobs": it.data["blobs"][:1]}])]

    def short(it):
        return [it.index([it.trees, it.data | {"blobs": it.data["blobs"][:1]}])]

    def empty(it):
        return [it.index([it.trees, it.data | {"blobs": []}])]

    def other_length(it):
        [abc, more] = it.data["blobs"]
        it.index([it.data])
        return [it.index([it.trees, it.data | {"blobs": [abc, more | {"uncompressed_length": 17}]}])]

    def in_blob(it):
        [abc, more] = it.data["blobs"]
        return [it.index([it.trees, it.data | {"blobs": [abc | {"new": 1}, more]}])]

    def in_pack(it):
        return [it.index([it.trees, it.data | {"new": 1}])]

    def at_top(it):
        return [it.index_of({"packs": [it.trees, it.data], "packs_to_delete": []})]

    def halves(it):
        blobs = it.data["blobs"]
        return [it.index([it.trees, it.data | {"blobs": blobs[:1]}, it.data | {"blobs": blobs[1:]}]), "more than once"]
    for change in (partial, short, empty, other_length, in_blob, in_pack, at_top, halves):
        it = Repository(parent / change.__name__, more=b"no snapshot needs this")
        it.index([it.waste()])
        named = change(it)
        expect_refused(f"index files, {change.__name__}", it, *named, "`restic repair index --read-all-packs`")
        restic(it.folder, "repair", "index", "--read-all-packs")
        run = program("prune", it.folder)
        expect(f"a prune after the repair, {change.__name__}: {run.stderr}", run.returncode, 0)
        expect_whole(f"after the repair, {change.__name__}", it)


def check_ways_out(parent):
    """If a pack or an index file is lost or damaged, the message alone leads out, and that costs nothing that could still be restored."""
    def damage(path):
        content = bytearray(path.read_bytes())
        content[-10] ^= 1
        path.chmod(0o600)
        path.write_bytes(content)

    def cut(path):
        path.chmod(0o600)
        path.write_bytes(path.read_bytes()[:-9])
    lose = pathlib.Path.unlink
    packs, index = ["repair", "packs"], ["repair", "index"]
    cases = [(change, which, packs) for change in (damage, cut) for which in ("unneeded", "data", "trees")]
    for number, (change, which, way) in enumerate([*cases, (lose, "unneeded", index), *((change, "index", index) for change in (damage, cut, lose))]):
        it = Repository(parent / str(number))
        unneeded = it.waste()
        it.index([unneeded])
        name = it.index([it.data, it.trees])
        what = f"{which}, {change.__name__}"
        if which == "index":
            change(it.folder / "index" / name)
        else:
            pack = {"unneeded": unneeded, "data": it.data, "trees": it.trees}[which]
            change(it.pack_path(pack))
            way = way + [pack["id"]] * (way == packs)
        expect_refused(what, it, f"`restic {' '.join(way)}`")
        # `repair packs` leaves a copy of the pack in the folder where it is started.
        restic(it.folder, *way, cwd=parent)
        run = program("prune", it.folder)
        expect(f"a prune after the way out, {what}: {run.stderr}", run.returncode, 0)
        expect(f"the packs after that, {what}", unneeded["id"] in names_in(it.folder / "data"), False)
        expect_whole(what, it)

    it = Repository(parent / "foreign")
    it.index(it.packs)
    foreign = it.folder / "index" / "@eaDir"
    foreign.mkdir()
    expect_refused("a foreign folder", it, str(foreign), "move it away")
    foreign.rmdir()
    expect("a prune without it", program("prune", it.folder).returncode, 0)


def check_harmless_index_files(parent):
    """What says nothing, or the same in another way, stops no prune."""
    it = Repository(parent / "empty")
    waste = it.waste()
    it.index([it.data])
    it.index([it.data | {"blobs": []}, it.trees, waste])
    trial = program("prune", "--dry-run", it.folder)
    run = program("prune", it.folder)
    expect(f"an empty description: {run.stderr}", (trial.returncode, run.returncode, it.pack_path(waste).exists()), (0, 0, False))
    expect_whole("an empty description", it)
    it = Repository(parent / "zero")
    waste = it.waste()
    plain = [pack | {"blobs": [blob | {"uncompressed_length": 0} for blob in pack["blobs"]]} for pack in it.packs]
    it.index(plain)
    trial = program("prune", "--dry-run", it.folder)
    run = program("prune", it.folder)
    expect(f"a length of zero: {run.stderr}", (trial.returncode, run.returncode, it.pack_path(waste).exists()), (0, 0, False))
    expect_whole("a length of zero", it)


def check_left_snapshots(parent):
    """A program of this kind that was killed never said that its snapshot is there. Of a file of another one nobody knows."""
    for name, status in (("0" * 64 + "-tmp-0123456789abcdef", 0), ("0" * 64 + "-tmp-0123456789", 2), ("0" * 64 + ".tmp", 2), ("0" * 64 + "-tmp-0123456789abcdeF", 2)):
        it = Repository(parent / name)
        it.index(it.packs)
        it.index([it.waste()])
        path = it.folder / "snapshots" / name
        path.write_bytes(b"part of a snapsh")
        for trial in (["--dry-run"], []):
            run = program("prune", *trial, it.folder)
            expect(f"the unfinished snapshot {name}: {run.stderr}", (run.returncode, path.exists()), (status, True))


def lock_from_before(locks, minutes, **changes):
    """The lock of a program of this machine that ran before the last start, as old as that."""
    machine = pathlib.Path("/etc/machine-id").read_text().strip()
    life = {"boot": "0" * 36, "namespace": 1, "start": 1, "machine": name_of(f"the machine of a lock of rattlic: {machine}".encode())}
    written = datetime.datetime.now(datetime.UTC) - datetime.timedelta(minutes=minutes)
    value = {"time": written.isoformat(), "exclusive": False, "hostname": "h", "username": "u", "pid": 1, "rattlic": life | changes}
    return locks / write_named(locks, seal(json.dumps(value).encode()))


def check_lock_that_two_remove(parent):
    """Two programs find one dead lock, and the other one is faster to remove it. That is no fault."""
    source = parent / "source"
    source.write_bytes(b"new")
    for command, more, other in (("backup", [source], lambda it: program("backup", it.folder, source).returncode),
                                 ("prune", [], lambda it: restic(it.folder, "unlock"))):
        it = Repository(parent / command)
        it.index(it.packs)
        waste = it.waste()
        dead = lock_from_before(it.folder / "locks", 40)
        others = []

        def be_faster(process, folder, name, *_):
            if os.fsdecode(text_at(process, name)) == dead.name:
                others.append(other(it))
                expect(f"whether the dead lock is there after the other program, {command}", dead.exists(), False)
        run = watched([PROGRAM, command, it.folder, *more], UNLINKAT, be_faster, PASSWORD.encode())
        expect(f"{command} beside a dead lock that another program removes: {run.stderr}", (run.returncode, run.stderr, len(others)), (0, b"", 1))
        expect("the locks after that", list((it.folder / "locks").iterdir()), [])
        expect(f"whether the waste is there after {command}", it.pack_path(waste).exists(), command == "backup")
        expect_whole(f"after {command}", it)


def check_locks_after_restart(parent):
    """A lock from before the machine started anew goes when it is old enough. One that may be of another machine stays, and the
    message says which file that is."""
    it = Repository(parent / "locks")
    it.index(it.packs)
    locks = it.folder / "locks"
    lock = functools.partial(lock_from_before, locks)
    waits, of_another = "it goes by itself", "Only if you are sure"
    for what, file, said in (("old enough", lock(31), None), ("too new", lock(29), waits), ("from the future", lock(-60), waits),
                             ("of another machine", lock(31, machine="0" * 64), of_another), ("without a machine", lock(31, machine=None), of_another)):
        for other in locks.iterdir():
            if other != file:
                other.rename(parent / other.name)
        run = program("prune", it.folder)
        expect(f"a lock {what}: {run.stderr}", (run.returncode, file.exists()), (11, True) if said else (0, False))
        expect(f"the message for a lock {what}: {run.stderr}", [word in run.stderr.decode() for word in (str(file), said) if said], [True] * 2 if said else [])
        for other in parent.glob("?" * 64):
            other.rename(locks / other.name)

    seen = []

    def look(number, process, *_):
        seen.extend(path.read_bytes() for path in locks.iterdir())
    old = lock(0).read_bytes()
    for file in list(locks.iterdir()):
        file.unlink()
    watched_calls([PROGRAM, "prune", it.folder], [SYNCFS], look, PASSWORD.encode())
    texts = [unseal(content) for content in seen]
    machine = json.loads(unseal(old))["rattlic"]["machine"]
    expect("the machine in a lock", [json.loads(text)["rattlic"].get("machine") for text in texts], [machine] * len(texts))
    expect("whether there was a lock", len(texts) > 0, True)


def check_signals(parent):
    """A signal is heeded while the repository is read: after it, no thread reads more than the file it is at."""
    it = Repository(parent / "large")
    for i in range(400):
        it.blob("data", b"%d" % i)
        it.close_pack()
        it.snapshot(it.root, time=f"2026-01-03T03:{i // 60:02}:{i % 60:02}Z")
    it.index(it.packs)
    for command, more in (("prune", []), ("forget", [it.name]), ("backup", [it.folder.parent / "source"])):
        (parent / "source").mkdir(exist_ok=True)
        for moment, number in ((30, signal.SIGINT), (500, signal.SIGTERM)):
            opened, after = 0, 0

            def count(process, folder, name, *_):
                nonlocal opened, after
                path = os.fsdecode(text_at(process, name))
                # Before there is a lock, a signal ends the program at once.
                if f"{it.folder}/" not in path or "/locks" in path or not any((it.folder / "locks").iterdir()):
                    return
                opened += 1
                if opened == moment:
                    os.kill(run_of(process), number)
                    time.sleep(0.5)
                after += opened > moment
            run = watched([PROGRAM, command, it.folder, *more], OPENAT, count, PASSWORD.encode())
            if command == "forget" and moment > 400:
                continue
            expect(f"{command} gets a signal at file {moment}: {run.stderr}", (run.returncode, b"a signal asked" in run.stderr), (2, True))
            expect(f"files that {command} still opens after a signal at file {moment}, {after}", after <= 2 * os.cpu_count() + 4, True)
            expect("locks", list((it.folder / "locks").iterdir()), [])


def run_of(thread):
    """The process that has this thread."""
    status = pathlib.Path(f"/proc/{thread}/status").read_text().splitlines()
    return int(next(line for line in status if line.startswith("Tgid:")).split()[1])


CHECKS = [check_unlisted_copies, check_stray_files, check_links, check_unclear_names, check_failing_looks, check_index_files,
          check_harmless_index_files, check_left_snapshots, check_lock_that_two_remove, check_locks_after_restart, check_ways_out,
          check_signals]


def main():
    wanted = set(sys.argv[1:-1])
    with tempfile.TemporaryDirectory() as folder:
        for number, check in enumerate(check for check in CHECKS if not wanted or check.__name__ in wanted):
            parent = pathlib.Path(folder) / str(number)
            parent.mkdir()
            check(parent)
            print(f"{check.__name__}: right")


main()
