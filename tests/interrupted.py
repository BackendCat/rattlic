"""Backups that are killed, that lose the power, the disk or a file, or that are not alone.

Usage: tests/interrupted.py [SEED] PROGRAM. It needs about 100 MB in TMPDIR.
"""

import ctypes
import errno
import itertools
import json
import os
import pathlib
import random
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

from forge import MASTER, Forged, after_restart, seal, write_named
from helpers import PASSWORD, PROGRAM, contents, expect, expect_ends_well, expect_same, program, remove, restic
from watched import libc, text_at, watched, watched_calls

READ, WRITE, KILL, FSYNC, OPENAT, MKDIRAT, UNLINKAT, RENAMEAT2, SYNCFS = 0, 1, 62, 74, 257, 258, 263, 316, 306
AT_FDCWD = -100
WRITING = 0o3


def make_repository(folder):
    """Its password takes little work, so that a test can open it often."""
    it = Forged(folder, PASSWORD)
    it.finish(it.tree([]))
    return folder


def make_small_source(folder):
    folder.mkdir()
    for i in range(6):
        (folder / f"file {i}").write_bytes(random.randbytes(1000 * i))
    (folder / "below").mkdir()
    (folder / "below" / "link").symlink_to("nowhere")


def start_backup(repository, *paths):
    run = subprocess.Popen([PROGRAM, "backup", repository, *paths], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    run.stdin.write(PASSWORD.encode())
    run.stdin.close()
    return run


def wait_for_lock(repository):
    while not (repository / "locks").is_dir() or not any(len(path.name) == 64 for path in (repository / "locks").iterdir()):
        time.sleep(0.01)


def run_restic(repository, *arguments):
    environment = os.environ | {"RESTIC_PASSWORD": PASSWORD, "RESTIC_REPOSITORY": str(repository)}
    return subprocess.run(["restic", "--no-cache", *arguments], env=environment, capture_output=True, text=True)


def expect_sound(what, repository):
    run = program("check", "--read-data", repository)
    expect(what, (run.returncode, run.stdout.splitlines()[-1]), (0, b"no faults"))


def expect_goes_on(what, repository, source, parent):
    """After whatever happened, the next backup is a whole one."""
    run = program("backup", repository, source)
    expect(what, (run.returncode, run.stderr, b"\ncomplete: " in run.stdout), (0, b"", True))
    expect_sound(what, repository)
    run = program("restore", repository, "latest", "--path", source, parent / "restored")
    expect(what, run.returncode, 0)
    expect_same(what, contents(parent / "restored" / source.name), contents(source))
    remove(parent / "restored")


def check_kill(repository, source, parent):
    """Its lock stays. No backup is held up by that, neither ours nor restic's, and what is held up says by whom, and how to go on."""
    large = parent / "large"
    large.write_bytes(random.randbytes(100_000_000))
    run = start_backup(repository, large)
    wait_for_lock(repository)
    time.sleep(0.5)
    expect("a backup that still runs", run.poll(), None)
    run.kill()
    run.communicate()
    large.unlink()
    [lock] = (repository / "locks").iterdir()

    run = run_restic(repository, "backup", source)
    expect("restic's backup after a killed one", run.returncode, 0)
    for command in ("check", "prune"):
        run = run_restic(repository, command)
        said = [word in run.stderr for word in (f"by PID ", f" on {socket.gethostname()} by ", "lock was created at", "`unlock` command")]
        expect(f"restic's {command} after a killed backup", (run.returncode, said), (11, [True] * 4))
    expect("restic leaves the lock", list((repository / "locks").iterdir()), [lock])
    expect_goes_on("a backup after a killed one", repository, source, parent)
    expect("the next backup removes the lock", list((repository / "locks").iterdir()), [])
    restic(repository, "check", "--read-data")
    print("kill -9: restic names the lock that is left, and the next backup goes on and removes it")


def check_left_locks(repository, source):
    """A lock is removed only if all that it says of its process proves that this one has ended."""
    def started(process):
        return int(pathlib.Path(f"/proc/{process}/stat").read_text().rsplit(")", 1)[1].split()[19])
    ended = subprocess.Popen(["sleep", "0"])
    start = started(ended.pid)
    ended.wait()
    boot, namespace = pathlib.Path("/proc/sys/kernel/random/boot_id").read_text().strip(), os.stat("/proc/self/ns/pid").st_ino
    dead = {"boot": boot, "namespace": namespace, "start": start}
    alive = dead | {"start": started(os.getpid())}
    cases = [
        ("of a process that has ended", ended.pid, dead, False),
        ("of an earlier process with this number", os.getpid(), alive | {"start": alive["start"] - 1}, False),
        ("of a living process", os.getpid(), alive, True),
        ("from before a restart, or from another machine", ended.pid, dead | {"boot": "0" + boot[1:]}, True),
        ("from another container", ended.pid, dead | {"namespace": namespace + 1}, True),
        ("without the start", ended.pid, {"boot": boot, "namespace": namespace}, True),
        ("of another program", ended.pid, None, True),
    ]
    for what, process, life, stays in cases:
        for exclusive in (False, True):
            lock = {"time": "2026-01-02T03:04:05Z", "exclusive": exclusive, "hostname": socket.gethostname(), "username": "u", "pid": process}
            path = repository / "locks" / write_named(repository / "locks", seal(json.dumps(lock | ({"rattlic": life} if life else {})).encode()))
            run = program("backup", repository, source)
            expect(f"a backup beside a lock {what}, {exclusive}", (run.returncode, path.exists()), (11 if exclusive and stays else 0, stays))
            path.unlink(missing_ok=True)
    print("a lock is only removed if its process has ended for certain")


def check_kills_at_each_step(repository, source, parent):
    """Before each call that changes the repository, the program is killed. What was in the repository stays as it was."""
    calls = 0
    for number in (WRITE, FSYNC, OPENAT, MKDIRAT, UNLINKAT, RENAMEAT2):
        for wanted in itertools.count(1):
            copy = parent / "copy"
            shutil.copytree(repository, copy)
            before = contents(copy)
            count = 0

            def kill(process, first, second, third, *_):
                nonlocal count
                count += number != OPENAT or third & WRITING != 0
                if count == wanted:
                    os.kill(process, signal.SIGKILL)
            run = watched([PROGRAM, "backup", copy, source], number, kill, PASSWORD.encode())
            if count < wanted:
                expect("a backup that nobody killed", (run.returncode, run.stderr), (0, b""))
                remove(copy)
                break
            what = f"killed at call {wanted} of the kind {number}"
            expect(what, run.returncode, -signal.SIGKILL)
            after = contents(copy)
            expect_same(what, {path: after.get(path) for path, entry in before.items() if entry[0] == "file"},
                        {path: entry for path, entry in before.items() if entry[0] == "file"})
            expect_sound(what, copy)
            if wanted % 5 == 1:
                # No backup has cleared anything away before.
                run = program("prune", copy)
                expect(f"{what}, and then a prune: {run.stderr}", run.returncode, 0)
                expect_sound(what, copy)
            if wanted % 5 == 0:
                restic(copy, "unlock")
                restic(copy, "check", "--read-data")
            expect_goes_on(what, copy, source, parent)
            run = program("prune", copy)
            expect(f"{what}, and a prune: {run.stderr}", run.returncode, 0)
            expect_sound(what, copy)
            calls += 1
            remove(copy)
    print(f"killed at each of {calls} calls: nothing is damaged, and the next backup is whole")


def check_failing_calls(repository, source, parent):
    """Each call that writes fails once. Then the backup doesn't say that it is done."""
    for number, error in ((WRITE, errno.ENOSPC), (FSYNC, errno.EIO), (SYNCFS, errno.EIO), (OPENAT, errno.EDQUOT), (UNLINKAT, errno.EIO), (RENAMEAT2, errno.EIO)):
        for wanted in itertools.count(1):
            copy = parent / "copy"
            shutil.copytree(repository, copy)
            count = 0
            synced = []

            def fail(process, first, second, third, *_):
                nonlocal count
                if number == OPENAT and third & WRITING == 0 or number == WRITE and first < 3:
                    return None
                count += 1
                path = os.readlink(f"/proc/{process}/fd/{first}") if number in (FSYNC, WRITE) else ""
                if number == FSYNC and count > wanted:
                    synced.append(path)
                if count == wanted:
                    synced.append(path)
                    return error
            run = watched([PROGRAM, "backup", copy, source], number, fail, PASSWORD.encode())
            if count < wanted:
                expect("a backup without a failure", run.returncode, 0)
                remove(copy)
                break
            what = f"call {wanted} of the kind {number} fails"
            expect(what, (run.returncode, b"complete" in run.stdout, os.strerror(error).encode() in run.stderr), (2, False, True))
            if number == FSYNC and not synced[0].endswith("/locks"):
                expect(f"{what}, and is not tried again", synced[1:].count(synced[0]), 0)
            expect_sound(what, copy)
            expect_goes_on(what, copy, source, parent)
            remove(copy)
    print("each failing write, sync and renaming ends the backup, and it says so")


def index_is_synced_first(repository, source):
    """Whether a backup that finds all in the index, and so writes no index file, syncs that folder before its snapshot appears. The
    program that wrote those files may still run, and may not have done it yet."""
    for _ in range(10):
        calls = []

        def record(number, process, first, second, third, fourth, *_):
            folder = os.readlink(f"/proc/{process}/fd/{third if number == RENAMEAT2 else first}")
            calls.append((number, os.path.basename(folder)))
        run = watched_calls([PROGRAM, "backup", repository, source], [RENAMEAT2, FSYNC], record, PASSWORD.encode())
        expect("a backup that finds all", run.returncode, 0)
        # The folders above the source belong to it too, and other programs may change them meanwhile.
        if (RENAMEAT2, "index") not in calls:
            return (FSYNC, "index") in calls[: calls.index((RENAMEAT2, "snapshots"))]
    raise AssertionError("the folders above the source change all the time")


def check_power_cuts(repository, source, parent):
    """The calls are recorded, and after each of them the power is cut: names that were not synced yet are there or not, in every
    combination. Then each snapshot that is there is whole, and one that was reported is there."""
    copy = parent / "copy"
    shutil.copytree(repository, copy)
    done, begun, locks = [], {}, []

    def path_of(process, descriptor, name=0):
        folder = os.readlink(f"/proc/{process}/fd/{descriptor}")
        return os.path.join(folder, os.fsdecode(text_at(process, name))) if name else folder

    def record(number, process, first, second, third, fourth, *_):
        # A call has ended for certain when its thread makes the next one.
        if process in begun:
            done.append(begun.pop(process))
        if number == RENAMEAT2:
            event = ("name", path_of(process, first, second), path_of(process, third, fourth))
        elif number == FSYNC:
            event = ("sync", path_of(process, first))
        elif number == SYNCFS:
            event = ("sync all",)
        elif number == UNLINKAT:
            event = ("remove", path_of(process, first, second))
            locks.append(pathlib.Path(event[1]).read_bytes())
        elif number == MKDIRAT:
            event = ("folder", path_of(process, first, second))
        elif first == 1:
            event = ("report",)
        else:
            event = ("write", path_of(process, first))
        begun[process] = event
        done.append(("begin", *event))
    run = watched_calls([PROGRAM, "backup", copy, source], [RENAMEAT2, FSYNC, SYNCFS, UNLINKAT, MKDIRAT, WRITE], record, PASSWORD.encode())
    expect("the recorded backup", run.returncode, 0)
    done += begun.values()

    # What was there before may be the work of a program that was stopped before it synced anything.
    present = {os.path.join(folder, name) for folder, folders, files in os.walk(repository) for name in folders + files}
    present = {os.path.join(copy, os.path.relpath(path, repository)) for path in present}

    def expect_safe(when, *others):
        """No file is lost with its name or with that of a folder on the way, but for those in the other folders."""
        ways = [[path, *(str(above) for above in pathlib.Path(path).parents if copy in above.parents)]
                for path in present if not os.path.isdir(path) and os.path.basename(os.path.dirname(path)) not in ("locks", *others)]
        expect(f"names that are not safe when {when}", {part for way in ways for part in way if part not in safe}, set())
        expect(f"whether what was found is on the disk when {when}", is_found_synced, True)

    synced, names, safe = set(), {}, set()
    cuts, seen, reported, is_found_synced = 0, set(), False, False
    for event in done:
        kind, *paths = event
        if kind == "write":
            synced.discard(paths[0])
        elif kind == "sync":
            synced.add(paths[0])
            safe |= {path for path in present if os.path.dirname(path) == paths[0]}
        elif kind == "sync all":
            is_found_synced = True
        elif kind == "begin" and paths[0] == "name":
            expect(f"{paths[1]} was synced before it got its name", paths[1] in synced, True)
            if os.path.dirname(paths[2]) == str(copy / "snapshots"):
                expect_safe("the snapshot appears", "snapshots")
            names[paths[2]] = paths[1]
            present.add(paths[2])
        elif kind == "begin" and paths[0] == "folder":
            present.add(paths[1])
        elif kind == "begin" and paths[0] == "remove":
            expect("what is removed", [os.path.dirname(paths[1]), paths[1] in names], [str(copy / "locks"), True])
        elif kind == "begin" and paths[0] == "report":
            reported = True
            expect_safe("the backup reports")
        unsure = [path for path in names if path not in safe and "/locks/" not in path]
        for there in itertools.product([False, True], repeat=len(unsure)):
            state = frozenset(path for path in names if path in safe) | {path for path, is_there in zip(unsure, there) if is_there}
            if state in seen:
                continue
            seen.add(state)
            cut = parent / "cut"
            shutil.copytree(repository, cut)
            for path in state:
                if "/locks/" not in path:
                    target = cut / os.path.relpath(path, copy)
                    target.parent.mkdir(exist_ok=True)
                    os.link(path, target)
            expect_sound(f"the power is cut after {event}", cut)
            snapshots = len(list((cut / "snapshots").iterdir()))
            expect(f"snapshots after {event}", snapshots >= 1 + reported, True)
            write_named(cut / "locks", after_restart(locks[0]))
            run = program("prune", cut)
            expect(f"a prune after {event}: {run.stderr}", (run.returncode, list((cut / "locks").iterdir())), (0, []))
            expect_sound(f"a prune after {event}", cut)
            remove(cut)
            cuts += 1
    expect("whether it was reported", reported, True)
    expect("whether the power was cut often enough", cuts >= 6, True)
    expect("whether the found index files were synced", index_is_synced_first(copy, source), True)
    remove(copy)
    print(f"{len(done)} events and {cuts} states after a power cut: every snapshot is whole, and a reported one is there")


def check_full_disk(repository, source, parent):
    disk, large = parent / "disk", parent / "large"
    disk.mkdir()
    large.write_bytes(random.randbytes(30_000_000))
    script = ('mount -t tmpfs -o size=20m none "$1" && cp -r "$2" "$1/r" && "$3" backup "$1/r" "$4" < "$5"; echo "status $?";'
              '"$3" check --read-data "$1/r" < "$5"; ls "$1/r/snapshots" | wc -l')
    (parent / "password").write_text(PASSWORD)
    command = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", script, "sh", disk, repository, PROGRAM, large, parent / "password"]
    run = subprocess.run(command, capture_output=True)
    said = [text in run.stdout for text in (b"complete", b"status 2\n", b"no faults\n")]
    expect("a full disk", (said, os.strerror(errno.ENOSPC).encode() in run.stderr), ([False, True, True], True))
    expect("snapshots after a full disk", int(run.stdout.split()[-1]), len(list((repository / "snapshots").iterdir())))
    large.unlink()
    disk.rmdir()
    print("a full disk ends the backup, and the repository stays sound")


def check_repeated_name(repository, source):
    """Replay one batch of directory entries. A tree with duplicate names cannot be restored."""
    listing = source
    calls = 0
    refused = None

    def repeat(process, descriptor, *_):
        nonlocal calls, refused
        # The first listing supplies display widths. Replay the one used for expiry.
        if listing != source and not any((listing.parent / "locks").iterdir()):
            return
        if os.readlink(f"/proc/{process}/fd/{descriptor}") != str(listing):
            return
        calls += 1
        if calls != 2:
            return
        # The same open file description, including the read offset. Some containers disallow this.
        child = os.pidfd_open(process)
        try:
            copy = libc.syscall(438, child, descriptor, 0)  # pidfd_getfd on x86-64
        finally:
            os.close(child)
        if copy < 0:
            refused = ctypes.get_errno()
            return
        try:
            os.lseek(copy, 0, os.SEEK_SET)
        finally:
            os.close(copy)

    run = watched([PROGRAM, "backup", repository, source], 217, repeat, PASSWORD.encode())
    if refused in (errno.EPERM, errno.ENOSYS):
        print("repeated name not tested here: pidfd_getfd refused")
        return
    expect("replayed a directory", (refused, calls), (None, 3))
    expect("read each name once", (run.returncode, b"6 files with " in run.stdout), (0, True))
    expect_sound("one entry per name", repository)
    target = source.parent / "replayed"
    run = program("restore", repository, "latest", "--path", source, target)
    expect("restore repeated listing", run.returncode, 0)
    expect_same("each file", contents(target / source.name), contents(source))
    remove(target)

    # Counting the newest snapshot twice would let --keep-last remove the older one.
    it = Forged(source.parent / "two", PASSWORD)
    tree = it.tree([])
    it.index([it.close_pack()])
    for day in (1, 2):
        it.snapshot(tree, time=f"2020-01-0{day}T00:00:00Z")
    listing = it.folder / "snapshots"
    before = set(listing.iterdir())
    calls = 0
    run = watched([PROGRAM, "forget", "--keep-last", "2", it.folder], 217, repeat, PASSWORD.encode())
    expect("replayed the snapshot folder", calls >= 3, True)
    expect("kept two distinct snapshots", (run.returncode, set(listing.iterdir())), (0, before))


def check_changing_files(repository, source, parent):
    """Files that change, vanish or become something else at the worst moment."""
    expect("a readable predecessor", program("backup", repository, source).returncode, 0)

    def backed_up(what, number, action, reasons, saved):
        run = watched([PROGRAM, "backup", repository, source], number, action, PASSWORD.encode())
        lines = [line for line in run.stdout.splitlines() if line.startswith(b"missing: ")]
        expect(f"{what}: {lines}", (run.returncode, len(lines), all(reason in line for reason, line in zip(reasons, lines))), (1, len(reasons), True))
        expect(f"{what}, the last line", run.stdout.splitlines()[-1].startswith(b"NOT COMPLETE"), True)
        expect(f"{what}, a missing entry marks but a busy file does not", b"incomplete: " in run.stdout, not saved)
        expect_sound(what, repository)
        run = program("list", repository, "latest", source)
        expect(f"{what}, whether it is saved", b"file 5" in run.stdout, saved)

    victim, content = source / "file 5", (source / "file 5").read_bytes()
    is_victim = lambda process, name: text_at(process, name) == b"file 5"
    vanish = lambda process, folder, name, *_: victim.unlink() if is_victim(process, name) and victim.exists() else None
    backed_up("a file that vanishes", OPENAT, vanish, [b"file 5': No such file"], False)

    def become_pipe(process, folder, name, flags, *_):
        if is_victim(process, name) and not flags & 0o10000000 and victim.is_file():
            victim.unlink()
            os.mkfifo(victim)
    victim.write_bytes(content)
    backed_up("a file that becomes a pipe", OPENAT, become_pipe, [b"it became something else"], False)
    victim.unlink()

    def become_link(process, folder, name, flags, *_):
        if is_victim(process, name) and not flags & 0o10000000 and not victim.is_symlink():
            victim.unlink()
            victim.symlink_to("file 1")
    victim.write_bytes(content)
    backed_up("a file that becomes a link", OPENAT, become_link, [b"file 5'"], False)
    victim.unlink()

    def on_read(change):
        reads = itertools.count()
        return lambda process, descriptor, *_: change() if os.readlink(f"/proc/{process}/fd/{descriptor}") == str(victim) and next(reads) == 0 else None

    def append():
        with open(victim, "ab") as file:
            file.write(b"more")
    for what, change in (("grows", append), ("shrinks", lambda: os.truncate(victim, 10)), ("is written again", lambda: victim.write_bytes(content[::-1]) and None)):
        victim.write_bytes(content)
        backed_up(f"a file that {what}", READ, on_read(change), [b"it changed while it was read"], True)

    def on_later_name(process, folder, name, *_):
        if text_at(process, name) == b"the same file":
            (source / "file 1").write_bytes(b"new")
    old = (source / "file 1").read_bytes()
    os.link(source / "file 1", parent / "the same file")
    run = watched([PROGRAM, "backup", repository, source, parent / "the same file"], OPENAT, on_later_name, PASSWORD.encode())
    lines = [line for line in run.stdout.splitlines() if line.startswith(b"missing: ")]
    said = [any(name in line and b"it changed while it was read" in line for line in lines) for name in (b"/the same file", b"/file 1")]
    expect("a file that changes between its two names", (run.returncode, len(lines), said), (1, 2, [True, True]))
    (parent / "the same file").unlink()
    (source / "file 1").write_bytes(old)

    victim.write_bytes(content)
    backed_up("a file that can't be read", READ, on_read(lambda: errno.EIO), [os.strerror(errno.EIO).encode()], False)
    expect_goes_on("after all that", repository, source, parent)
    print("files that change, vanish, become a pipe or a link, or can't be read are named")


def check_replaced_requests(repository, parent):
    """What was asked for becomes something else after it was looked at, when the backup writes its lock."""
    asked, outside = parent / "asked", parent / "outside"
    (asked / "inner").mkdir(parents=True)
    (asked / "inner" / "file").write_text("x")

    def back_up_while(change, *paths):
        def on_lock(process, folder, *_):
            if os.readlink(f"/proc/{process}/fd/{folder}").endswith("/locks") and not outside.exists():
                change()
        run = watched([PROGRAM, "backup", repository, *paths], RENAMEAT2, on_lock, PASSWORD.encode())
        return run.returncode, [line for line in run.stdout.splitlines() if line.startswith(b"missing: ")]

    def become_link(path):
        path.rename(outside)
        path.symlink_to(outside)

    def put_back(path):
        path.unlink()
        outside.rename(path)
    replaced = b"missing: %s as it was when the backup began: something else got its name, or it was removed"
    for what, path in (("a folder", asked), ("a file", asked / "inner" / "file")):
        expect(f"{what} that becomes a link", back_up_while(lambda: become_link(path), path), (1, [replaced % os.fsencode(path)]))
        put_back(path)

    lost = b"missing: %s: it was asked for, and is not in the snapshot" % os.fsencode(asked / "inner" / "file")
    found = back_up_while(lambda: become_link(asked / "inner"), asked, asked / "inner" / "file")
    expect("a file in a folder that becomes a link", found, (1, [lost]))
    put_back(asked / "inner")

    # A second copy of the same argument must not hide a replacement between the two looks.
    file = asked / "inner" / "file"
    looks = itertools.count()

    def replace(process, folder, name, *_):
        if text_at(process, name) == os.fsencode(file) and next(looks) == 1:
            file.rename(outside)
            file.write_text("another")

    run = watched([PROGRAM, "backup", repository, file, file], 332, replace, PASSWORD.encode())  # statx
    lines = [line for line in run.stdout.splitlines() if line.startswith(b"missing: ")]
    expect("a request given twice", (outside.exists(), run.returncode, lines), (True, 1, [replaced % os.fsencode(file)]))
    outside.unlink()
    remove(asked)
    print("a request that becomes a link, or lies behind one, is named")


def check_rights(repository, source, parent):
    (source / "secret").write_text("s")
    (source / "secret").chmod(0)
    (source / "closed").mkdir()
    (source / "closed" / "in it").write_text("s")
    (source / "closed").chmod(0o100)
    server = socket.socket(socket.AF_UNIX)
    server.bind(str(source / "socket"))
    server.close()
    run = program("backup", repository, source)
    denied = os.strerror(errno.EACCES).encode()
    wanted = [b"left out: '%s/socket': a socket has nothing to save" % os.fsencode(source)]
    wanted += [b"missing: '%s/%s': %s" % (os.fsencode(source), name, denied) for name in (b"closed", b"secret")]
    lines = [line.replace(b"'", b"") for line in run.stdout.splitlines()[:-2]]
    expect("what has no rights", (run.returncode, [line.split(b" (")[0] for line in lines]), (1, [line.replace(b"'", b"") for line in wanted]))
    (source / "closed").chmod(0o700)
    (source / "socket").unlink()
    remove(source / "closed")
    (source / "secret").chmod(0o600)
    (source / "secret").unlink()

    run = program("backup", repository, "/proc", "/sys", "/dev/null")
    said = [run.stdout.count(text) for text in (b"Linux makes up what is in there", b"it was asked for, and is not in the snapshot")]
    expect("folders of the system that are asked for", (run.returncode, said), (1, [2, 2]))
    print("files and folders without rights are named, and so are sockets and /proc")


def check_together(repository, parent):
    """Backups of ours and of restic at the same time, which save the same files."""
    sources = [parent / f"source {i}" for i in range(3)]
    shared = random.randbytes(5_000_000)
    for i, source in enumerate(sources):
        source.mkdir()
        (source / "shared").write_bytes(shared)
        (source / "own").write_bytes(random.randbytes(3_000_000))
    for _ in range(5):
        runs = [start_backup(repository, source) for source in sources[:2]]
        runs.append(subprocess.Popen(["restic", "--no-cache", "-r", repository, "backup", sources[2]], env=os.environ | {"RESTIC_PASSWORD": PASSWORD},
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE))
        for run in runs:
            output, errors = run.communicate()
            expect(f"backups at the same time: {errors}", run.returncode, 0)
        (sources[0] / "own").write_bytes(random.randbytes(1_000_000))
    expect_sound("after backups at the same time", repository)
    restic(repository, "check", "--read-data")
    expect("locks after them", list((repository / "locks").iterdir()), [])
    for source in sources[1:]:
        [last, *_] = [it["id"] for it in reversed(json.loads(restic(repository, "snapshots", "--json"))) if it["paths"] == [str(source)]]
        restic(repository, "restore", f"{last}:{source}", "--target", parent / "restored")
        expect_same("one of them", contents(parent / "restored"), contents(source))
        remove(parent / "restored")
        remove(source)
    remove(sources[0])
    print("backups at the same time, ours and restic's, are all whole")


def check_locks(repository, source, parent):
    def write_lock(exclusive):
        lock = {"time": "2026-01-02T03:04:05Z", "exclusive": exclusive, "hostname": "other", "username": "u", "pid": 7}
        return repository / "locks" / write_named(repository / "locks", seal(json.dumps(lock).encode()))
    lock = write_lock(True)
    before = contents(repository)
    run = program("backup", repository, source)
    said = b"is locked by process 7 of u on other, since 2026-01-02T03:04:05Z: try again when that has ended" in run.stderr
    expect("an exclusive lock", (run.returncode, said), (11, True))
    expect_same("the repository with an exclusive lock", contents(repository), before)
    lock.write_bytes(b"x" * 100)
    run = program("backup", repository, source)
    expect("a damaged lock", (run.returncode, b"`restic unlock --remove-all` removes it" in run.stderr), (2, True))
    lock.write_bytes(b"")
    expect("an empty lock", program("backup", repository, source).returncode, 0)
    lock.unlink()

    def lock_too(process, folder, name, *_):
        if b"/locks" in os.fsencode(os.readlink(f"/proc/{process}/fd/{folder}")):
            write_lock(True)
    run = watched([PROGRAM, "backup", repository, source], RENAMEAT2, lock_too, PASSWORD.encode())
    [lock] = (repository / "locks").iterdir()
    expect("an exclusive lock at the same moment", (run.returncode, b"process 7" in run.stderr), (11, True))
    lock.unlink()

    # Someone removes the lock of a backup that still runs. A prune may have run then.
    for folder, word in (("index", b"there is no new snapshot"), ("snapshots", b"don't rely on that")):
        def unlock(process, descriptor, name, *_):
            if os.readlink(f"/proc/{process}/fd/{descriptor}").endswith("/" + folder):
                for path in (repository / "locks").iterdir():
                    path.unlink()
        (source / "new").write_bytes(random.randbytes(100))
        run = watched([PROGRAM, "backup", repository, source], RENAMEAT2, unlock, PASSWORD.encode())
        found = (run.returncode, b"removed this program's lock" in run.stderr, word in run.stderr, b"complete" in run.stdout)
        expect(f"a lock that is lost at {folder}", found, (2, True, True, False))
    (source / "new").unlink()
    print("locks: an exclusive one stops a backup, and one that is lost is told")


def check_signals(repository, parent):
    large = parent / "large"
    large.write_bytes(random.randbytes(150_000_000))
    for number in (signal.SIGINT, signal.SIGTERM):
        run = start_backup(repository, large)
        wait_for_lock(repository)
        # restic asks so whether a process lives, and this must not end it.
        restic(repository, "unlock")
        expect("the lock of a running backup", len(list((repository / "locks").iterdir())), 1)
        run.send_signal(signal.SIGHUP)
        run.send_signal(number)
        output, errors = run.communicate(timeout=20)
        expect("a signal", (run.returncode, output, b"no new snapshot: a signal asked" in errors), (2, b"", True))
        expect("the lock after a signal", list((repository / "locks").iterdir()), [])
    large.unlink()
    # Stop at lock release, after the snapshot and its directory have been synced.
    before = set((repository / "snapshots").iterdir())
    small = parent / "late"
    small.write_text("complete")
    sent = []
    def late(process, directory, *_):
        if os.readlink(f"/proc/{process}/fd/{directory}").endswith("/locks") and not sent:
            sent.append(set((repository / "snapshots").iterdir()) - before)
            os.kill(process, signal.SIGINT)
    run = watched([PROGRAM, "backup", repository, small], UNLINKAT, late, PASSWORD.encode())
    expect("late interrupt", (run.returncode, b"complete: snapshot" in run.stdout, list(map(len, sent))), (0, True, [1]))
    expect("lock gone", list((repository / "locks").iterdir()), [])
    expect_sound("after signals", repository)
    print("Ctrl+C and a termination end a backup and remove its lock, and `restic unlock` leaves it alone")


random.seed(int(sys.argv[1]) if len(sys.argv) > 2 else 1)
with tempfile.TemporaryDirectory() as parent:
    parent = pathlib.Path(parent)
    repository, source = make_repository(parent / "repository"), parent / "source"
    make_small_source(source)
    check_kills_at_each_step(repository, source, parent)
    check_failing_calls(repository, source, parent)
    check_power_cuts(repository, source, parent)
    check_full_disk(repository, source, parent)
    check_repeated_name(repository, source)
    check_changing_files(repository, source, parent)
    check_replaced_requests(repository, parent)
    check_rights(repository, source, parent)
    check_together(repository, parent)
    check_locks(repository, source, parent)
    check_left_locks(repository, source)
    check_signals(repository, parent)
    check_kill(repository, source, parent)
