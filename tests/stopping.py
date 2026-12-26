"""`prune` and `forget` that are killed, that lose the power or the disk, or that are not alone.

Usage: tests/stopping.py PROGRAM. It needs about 100 MB in TMPDIR.
"""

import errno
import itertools
import os
import pathlib
import random
import shutil
import signal
import subprocess
import tempfile

from forge import Forged, after_restart, node, write_named
from helpers import PASSWORD, PROGRAM, contents, expect, expect_same, program, remove, restic
from watched import text_at, watched, watched_calls

# The released program of version 0.3.0, which knew no `prune`. Without it that version is not tried.
OLDER = os.environ.get("RATTLIC_0_3")

WRITE, FSYNC, GETDENTS64, OPENAT, UNLINKAT, SYNCFS, RENAMEAT2 = 1, 74, 217, 257, 263, 306, 316
WRITING = 0o3


class Repository(Forged):
    """`old` needs all, `kept` only some of it, and of the index files one names only what `old` needs, one names both, and one names
    only what stays. Of one blob that is needed there are two copies."""

    def __init__(self, folder):
        super().__init__(folder, PASSWORD)
        contents_of_old, content = [random.randbytes(2000 + i) for i in range(3)], random.randbytes(1500).hex().encode()
        old, packs = [], []
        for piece in contents_of_old:
            old.append(self.blob("data", piece))
            packs.append(self.close_pack())
        new = self.blob("data", content, compressed=True)
        packs.append(self.close_pack())
        self.blob("data", content)
        packs.append(self.close_pack())
        files = [node(f"old {i}", "file", content=[piece], size=2000 + i) for i, piece in enumerate(old)]
        file = node("new", "file", content=[new], size=3000)
        old_tree = self.tree([file, *files])
        packs.append(self.close_pack())
        new_tree = self.tree([file])
        packs.append(self.close_pack())
        self.index(packs[:2])
        self.index(packs[2:4])
        self.index([packs[4], packs[5]])
        self.index([packs[6]])
        self.old = self.snapshot(old_tree, time="2026-01-02T03:04:05Z")
        self.kept = self.snapshot(new_tree, time="2026-01-02T03:04:06Z")
        self.whole = contents(folder)
        self.staying = {pack["id"] for pack in (packs[3], packs[4], packs[6])}


def packs_in(folder):
    return {path.name for path in (folder / "data").glob("*/*")}


def expect_whole(what, folder, snapshots, also_restic=False):
    """The repository has no fault, these snapshots are there, and what they hold can be read."""
    run = program("check", "--read-data", folder)
    expect(f"{what}: {run.stdout}", (run.returncode, run.stderr), (0, b""))
    expect(what, {path.name for path in (folder / "snapshots").iterdir()}, snapshots)
    if also_restic:
        restic(folder, "unlock", "--remove-all")
        restic(folder, "check", "--read-data")
        for snapshot in snapshots:
            restic(folder, "dump", snapshot, "/new")


def expect_goes_on(what, folder, kept, staying):
    """The next prune does the rest."""
    run = program("prune", folder)
    expect(what, (run.returncode, run.stderr), (0, b""))
    expect(what, packs_in(folder), staying)
    expect_whole(what, folder, {kept})


def is_writing(number, first, third):
    return not (number == OPENAT and third & WRITING == 0 or number == WRITE and first < 3)


def check_kills(it, forgotten, parent):
    calls = 0
    for command, repository, arguments in (("prune", forgotten, []), ("forget", it.folder, [it.old])):
        for number in (WRITE, FSYNC, SYNCFS, OPENAT, UNLINKAT, RENAMEAT2):
            for wanted in itertools.count(1):
                copy, count = parent / "copy", 0
                shutil.copytree(repository, copy)

                def kill(process, first, second, third, *_):
                    nonlocal count
                    count += is_writing(number, first, third)
                    if count == wanted:
                        os.kill(process, signal.SIGKILL)
                run = watched([PROGRAM, command, copy, *arguments], number, kill, PASSWORD.encode())
                if count < wanted:
                    expect(f"a {command} that nobody killed", (run.returncode, run.stderr), (0, b""))
                    remove(copy)
                    break
                what = f"{command}, killed at call {wanted} of the kind {number}"
                expect(what, run.returncode, -signal.SIGKILL)
                there = {path.name for path in (copy / "snapshots").iterdir()}
                expect(what, {it.kept} <= there, True)
                expect_whole(what, copy, there, wanted % 3 == 0)
                if command == "forget" and it.old in there:
                    # The interrupted request named a snapshot that would lose most of its files.
                    expect(what, program("forget", copy, it.old).returncode, 0)
                expect_goes_on(what, copy, it.kept, it.staying)
                calls += 1
                remove(copy)
    print(f"killed at each of {calls} calls: what is kept is whole, and the next prune does the rest")


def check_failing_calls(it, forgotten, parent):
    calls = 0
    for number, error in ((WRITE, errno.ENOSPC), (FSYNC, errno.EIO), (SYNCFS, errno.EIO), (OPENAT, errno.ENOSPC), (UNLINKAT, errno.EROFS), (RENAMEAT2, errno.EIO)):
        for wanted in itertools.count(1):
            copy, count, later = parent / "copy", 0, []
            shutil.copytree(forgotten, copy)

            def fail(kind, process, first, second, third, *_):
                nonlocal count
                if count >= wanted and kind == UNLINKAT:
                    later.append(os.readlink(f"/proc/{process}/fd/{first}"))
                if kind == number and is_writing(number, first, third):
                    count += 1
                    if count == wanted:
                        return error
            run = watched_calls([PROGRAM, "prune", copy], sorted({number, UNLINKAT}), fail, PASSWORD.encode())
            if count < wanted:
                expect("a prune without a failure", run.returncode, 0)
                remove(copy)
                break
            what = f"prune, call {wanted} of the kind {number} fails"
            expect(f"{what}: {run.stderr}", (run.returncode, run.stdout, os.strerror(error).encode() in run.stderr), (2, b"", True))
            expect(f"{what}, and no more is removed", [path for path in later if path.startswith(f"{copy}/data")], [])
            expect_whole(what, copy, {it.kept}, wanted % 3 == 0)
            restic(copy, "unlock", "--remove-all")
            expect_goes_on(what, copy, it.kept, it.staying)
            calls += 1
            remove(copy)
    print(f"each of {calls} failing calls ends the prune, nothing more is removed, and the next one does the rest")


class Recorded:
    """The calls of a prune in their order. The changes of a repository by others that were never synced come before them."""

    def __init__(self, copy):
        self.copy, self.events, self.lock, begun = copy, [], None, {}

        def path_of(process, descriptor, name=0):
            folder = os.readlink(f"/proc/{process}/fd/{descriptor}")
            return os.path.join(folder, os.fsdecode(text_at(process, name))) if name else folder

        def record(number, process, first, second, third, fourth, *_):
            # A call has ended for certain when its thread makes the next one.
            if process in begun:
                self.events.append(begun.pop(process))
            if number == RENAMEAT2:
                # The file has another name later, and its content is needed for each state.
                begun[process] = ("create", path_of(process, third, fourth))
            elif number == FSYNC:
                begun[process] = ("sync", path_of(process, first))
            elif number == SYNCFS:
                begun[process] = ("sync all", "")
            elif number == UNLINKAT:
                begun[process] = ("remove", path_of(process, first, second))
                if os.path.dirname(begun[process][1]) == str(copy / "locks"):
                    self.lock = pathlib.Path(begun[process][1]).read_bytes()
            elif number == GETDENTS64:
                begun[process] = ("list", path_of(process, first))
            self.events.append(("begin " + begun[process][0], begun[process][1]))
        numbers = [FSYNC, GETDENTS64, UNLINKAT, SYNCFS, RENAMEAT2]
        self.run = watched_calls([PROGRAM, "prune", copy], numbers, record, PASSWORD.encode())
        self.events += begun.values()


def check_order(recorded):
    """The rules that the promise rests on, one by one."""
    events, copy = recorded.events, recorded.copy
    folders = {name: str(copy / name) for name in ("snapshots", "index", "data", "locks")}

    def places(kind, within):
        return [i for i, (what, path) in enumerate(events) if what == kind and (path == within or os.path.dirname(path) == within)]
    lock = places("create", folders["locks"])[0]
    synced = next((i for i, (what, _) in enumerate(events) if what == "sync all"), None)
    expect("whether all was synced once the lock was there", synced is not None and lock < synced, True)
    for name in ("snapshots", "index"):
        listed = [i for i in places("begin list", folders[name]) if i > lock]
        named = places("sync", folders[name])
        expect(f"the first sync of {name} before the first listing", max(synced, named[0]) < listed[0], True)
    created, gone = places("create", folders["index"]), places("begin remove", folders["index"])
    expect("whether an index file was written, and three went", (len(created), len(gone)), (1, 3))
    [first] = created
    late = [i for i in gone if i > first]
    synced_index, listed_index = places("sync", folders["index"]), places("begin list", folders["index"])
    expect("a sync and a listing between a new index file and the removal of the old ones",
           any(first < sync < listing < late[0] for sync in synced_index for listing in listed_index), True)
    packs = [i for i, (what, path) in enumerate(events) if what == "begin remove" and path.startswith(folders["data"] + "/")]
    expect("the packs that go", len(packs), 4)
    for pack in packs:
        before = max((i for i in gone if i < pack), default=None)
        expect("whether an index file went before a pack", before is not None, True)
        expect("a sync and a listing between an index file and a pack",
               any(before < sync < listing < pack for sync in synced_index for listing in listed_index), True)


def check_power_cuts(it, parent):
    """After each call the power is cut, and each change of a name that was not synced is kept or lost, in every combination. Also
    the removal of the snapshot by another program was not synced before the prune began."""
    copy = parent / "copy"
    shutil.copytree(it.folder, copy)
    old = copy / "snapshots" / it.old
    files = {str(path): path.read_bytes() for path in copy.rglob("*") if path.is_file()}
    old.unlink()
    recorded = Recorded(copy)
    expect("the recorded prune", (recorded.run.returncode, recorded.run.stderr), (0, b""))
    check_order(recorded)
    for path in copy.rglob("*"):
        if path.is_file():
            files[str(path)] = path.read_bytes()

    # What of each name is certain, and what else it may be after a power cut.
    certain, open_changes, seen = {path: True for path in files}, {str(old): False}, set()
    for path in files:
        if not (it.folder / os.path.relpath(path, copy)).exists():
            certain[path] = False
    for kind, path in recorded.events:
        if "/locks" in path:
            continue
        if kind in ("begin create", "begin remove"):
            if path in open_changes and open_changes[path] != (kind == "begin create"):
                certain[path] = None
            open_changes[path] = kind == "begin create"
        elif kind in ("sync", "sync all"):
            for name in [name for name in open_changes if kind == "sync all" or os.path.dirname(name) == path]:
                certain[name] = open_changes.pop(name)
        for kept in itertools.product([False, True], repeat=len(open_changes)):
            state = dict(certain)
            state |= {name: is_there for (name, is_there), is_kept in zip(open_changes.items(), kept) if is_kept}
            there = frozenset(name for name, is_there in state.items() if is_there and "/locks" not in name)
            if there in seen:
                continue
            seen.add(there)
            cut = parent / "cut"
            for name in ("data", "index", "snapshots", "keys", "locks"):
                (cut / name).mkdir(parents=True)
            for name in there:
                target = cut / os.path.relpath(name, copy)
                target.parent.mkdir(exist_ok=True)
                target.write_bytes(files[name])
            snapshots = {it.kept} | ({it.old} if str(old) in there else set())
            what = f"the power is cut at {kind} {path}, and {sorted(there)} are there"
            # Its lock is there too, and nobody who comes back later has to remove it.
            write_named(cut / "locks", after_restart(recorded.lock))
            expect_whole(what, cut, snapshots, len(seen) % 10 == 0)
            if it.old not in snapshots:
                if len(seen) % 10 == 0:
                    write_named(cut / "locks", after_restart(recorded.lock))
                expect_goes_on(what, cut, it.kept, it.staying)
                expect(f"{what}, and the locks", list((cut / "locks").iterdir()), [])
            remove(cut)
    expect("whether the power was cut often enough", len(seen) >= 13, True)
    remove(copy)
    print(f"{len(recorded.events)} events and {len(seen)} states after a power cut: what is there is whole")


def check_others(it, forgotten, parent):
    """At each call of a prune a whole backup is tried. Either the lock keeps it out, or what it saves is whole."""
    source = parent / "source"
    source.mkdir()
    # What the snapshot that is gone had, so the backup would like to find it in the packs that go.
    restic(it.folder, "restore", "-q", it.old, "--target", source)
    environment = os.environ | {"RESTIC_PASSWORD": PASSWORD}
    backups = {"rattlic": [PROGRAM, "backup"], "restic": ["restic", "--no-cache", "backup", "-q", "-r"]}
    if OLDER:
        backups["rattlic 0.3.0"] = [OLDER, "backup"]
    else:
        print("NOT TRIED: a backup by rattlic 0.3.0, since RATTLIC_0_3 names no program")
    for who, command in backups.items():
        outcomes = []
        for wanted in itertools.count(1):
            copy, count, status = parent / "copy", 0, None
            shutil.copytree(forgotten, copy)

            def back_up(number, process, first, *_):
                nonlocal count, status
                count += 1
                if count != wanted:
                    return
                status = subprocess.run([*command, copy, source], env=environment, capture_output=True).returncode
            run = watched_calls([PROGRAM, "prune", copy], [FSYNC, SYNCFS, UNLINKAT, RENAMEAT2], back_up, PASSWORD.encode())
            if count < wanted:
                remove(copy)
                break
            what = f"a backup by {who} at call {wanted}"
            expect(f"{what}, prune says {run.stderr}", (run.returncode, status in (0, 11)), (0, True))
            outcomes.append(status)
            there = {path.name for path in (copy / "snapshots").iterdir()}
            expect(what, len(there), 1 + (status == 0))
            expect_whole(what, copy, there)
            restic(copy, "check", "--read-data")
            remove(copy)
        # Before the lock's file is there and after it is gone, only another lock on the folder keeps a program out, and restic has none.
        expect(f"how backups by {who} ended", set(outcomes), {0, 11} if who == "restic" else {11})
        print(f"{who} tried a backup at each of {len(outcomes)} calls: {outcomes.count(11)} times the lock kept it out, and all is whole")
    remove(source)


def check_readers(it, parent):
    """A whole `forget` and `prune` run each time a command that takes no lock opens a file. If it ends with 0 all the same, it says what
    is so before or after them."""
    copy = parent / "copy"
    commands = [("snapshots",), ("check",), ("check", "--read-data"), ("find", "new"), ("find", "old"), ("list", it.old), ("list", it.kept)]
    calls, told = 0, 0
    for command, *rest in commands:
        options, places = [it for it in rest if it.startswith("--")], [it for it in rest if not it.startswith("--")]
        arguments = [command, *options, copy, *places]

        def remove_old():
            for removing in (("forget", copy, it.old), ("prune", copy)):
                run = program(*removing)
                expect(f"{removing}: {run.stderr}", run.returncode, 0)
        shutil.copytree(it.folder, copy)
        right = [program(*arguments)]
        remove_old()
        right.append(program(*arguments))
        remove(copy)
        right = [(run.stdout, run.stderr) for run in right if run.returncode == 0]
        for wanted in itertools.count(1):
            shutil.copytree(it.folder, copy)
            count = 0

            def meanwhile(process, folder, path, *_):
                nonlocal count
                count += 1
                if count == wanted:
                    remove_old()
            run = watched([PROGRAM, *arguments], OPENAT, meanwhile, PASSWORD.encode())
            remove(copy)
            if count < wanted:
                break
            what = f"{command} {rest}, with a prune at file {wanted}: {run.stdout + run.stderr}"
            if run.returncode == 0:
                expect(what, (run.stdout, run.stderr) in right, True)
            else:
                expect(what, run.returncode in (1, 2) and run.stdout + run.stderr != b"", True)
                told += 1
            calls += 1
    print(f"a prune at each of {calls} files that another command opens: {told} times that says what it missed, and else its answer is right")


def check_group(it, forgotten, parent):
    """A repository that a group shares has a `config` that the group may read. So may it what a prune writes."""
    copy = parent / "copy"
    shutil.copytree(forgotten, copy)
    before = {path.name for path in (copy / "index").iterdir()}
    (copy / "config").chmod(0o440)
    expect("a prune for a group", program("prune", copy).returncode, 0)
    [new] = [path for path in (copy / "index").iterdir() if path.name not in before]
    expect("the rights of the new index file", oct(new.stat().st_mode & 0o777), "0o440")
    remove(copy)
    print("what a prune writes can be read by the group, if the repository is shared with one")


def check_stopped_forget(it, parent):
    """It says which snapshots went, since `snapshots` can't name them any more."""
    copy = parent / "copy"
    shutil.copytree(it.folder, copy)
    calls = []

    def fail(process, first, *_):
        if os.readlink(f"/proc/{process}/fd/{first}") == str(copy / "snapshots"):
            calls.append(first)
            if len(calls) == 2:
                return errno.EIO
    run = watched([PROGRAM, "forget", copy, it.old, it.kept], UNLINKAT, fail, PASSWORD.encode())
    [stays] = [path.name for path in (copy / "snapshots").iterdir()]
    [gone] = {it.old, it.kept} - {stays}
    said = [name[:8].encode() in run.stderr.splitlines()[0].split(b". ")[0] for name in (gone, stays)]
    expect(f"a forget that stops: {run.stderr}", (run.returncode, run.stdout, said), (2, b"", [True, False]))
    remove(copy)
    print("a forget that stops names the snapshots that went")


def check_ignored_lock(it, forgotten, parent):
    """A program that knows no locks brings a snapshot after the snapshots were listed. If that is seen, no more is removed."""
    for moment, going in ((GETDENTS64, 0), (RENAMEAT2, 2)):
        copy, is_synced = parent / "copy", False
        shutil.copytree(forgotten, copy)

        def bring(number, process, first, second, third, *_):
            nonlocal is_synced
            is_synced |= number == SYNCFS
            folder = os.readlink(f"/proc/{process}/fd/{first}")
            if is_synced and number == moment and folder == str(copy / "index"):
                shutil.copy(it.folder / "snapshots" / it.old, copy / "snapshots")
        run = watched_calls([PROGRAM, "prune", copy], [SYNCFS, moment], bring, PASSWORD.encode())
        expect(f"a snapshot comes, {run.stderr}", (run.returncode, b"the folder `snapshots` was listed twice, and the names differ" in run.stderr), (2, True))
        expect("the packs that are gone", len(packs_in(forgotten) - packs_in(copy)), going)
        remove(copy)
    copy, gone = parent / "copy", []
    shutil.copytree(forgotten, copy)

    def unlock(process, first, *_):
        gone.append(os.readlink(f"/proc/{process}/fd/{first}"))
        if len(gone) == 1:
            for lock in (copy / "locks").iterdir():
                lock.unlink()
    run = watched([PROGRAM, "prune", copy], UNLINKAT, unlock, PASSWORD.encode())
    expect("a lock that is taken away", (run.returncode, run.stdout, b"removed this program's lock" in run.stderr), (2, b"", True))
    # The first call had begun when the lock went, and the last one is about the lock itself.
    expect("what was removed after that", gone[1:], [str(copy / "locks")])
    expect_whole("a lock that is taken away", copy, {it.kept})
    remove(copy)
    print("a snapshot that comes in spite of the lock ends the prune, and so does the loss of the lock")


def check_full_disk(it, forgotten, parent):
    """Without any room there is no lock and so no prune. One page is enough: what needs no new file goes first."""
    disk = parent / "disk"
    disk.mkdir()
    (parent / "password").write_text(PASSWORD)
    script = """mount -t tmpfs -o size=2m none "$1" && cp -r "$2" "$1/r" || exit 9
        cat /dev/zero > "$1/filler" 2>/dev/null
        "$3" prune "$1/r" < "$4"; echo "status $?"
        find "$1/r" -type f | wc -l
        truncate -s -4096 "$1/filler"
        "$3" prune "$1/r" < "$4"; echo "status $?"
        "$3" check --read-data "$1/r" < "$4"; ls "$1"/r/data/*
        mount -o remount,bind,ro "$1"
        "$3" prune "$1/r" < "$4"; echo "read-only $?"
        "$3" prune --dry-run "$1/r" < "$4"; echo "trial $?"
        """
    command = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", script, "sh", disk, forgotten, PROGRAM, parent / "password"]
    run = subprocess.run(command, capture_output=True, text=True)
    lines = run.stdout.splitlines()
    whole = sum(path.is_file() for path in forgotten.rglob("*"))
    expect(f"a prune without any room: {run.stderr}", (lines[:2], os.strerror(errno.ENOSPC) in run.stderr), (["status 2", str(whole)], True))
    expect("a prune with one page", ("status 0" in lines, "no faults" in lines), (True, True))
    expect("a read-only repository", ("read-only 2" in lines, "trial 0" in lines, os.strerror(errno.EROFS) in run.stderr), (True, True, True))
    expect("what stays", {line for line in lines if len(line) == 64}, it.staying)
    disk.rmdir()
    print("a full disk: without any room nothing happens, and with one page all of it. A read-only one is refused, but for a trial")


def main():
    with tempfile.TemporaryDirectory() as folder:
        parent = pathlib.Path(folder)
        it = Repository(parent / "repository")
        forgotten = parent / "forgotten"
        shutil.copytree(it.folder, forgotten)
        (forgotten / "snapshots" / it.old).unlink()
        check_power_cuts(it, parent)
        check_full_disk(it, forgotten, parent)
        check_ignored_lock(it, forgotten, parent)
        check_group(it, forgotten, parent)
        check_stopped_forget(it, parent)
        check_readers(it, parent)
        check_kills(it, forgotten, parent)
        check_failing_calls(it, forgotten, parent)
        check_others(it, forgotten, parent)


main()
