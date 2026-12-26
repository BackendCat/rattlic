"""Makes a restore fail in the ways that a disk or another program can bring about. The program must say so, and a folder with
the target's name must only appear when all is in it.

Usage: trouble.py PROGRAM. It needs user namespaces and seccomp, but no restic. All that it writes is removed.
"""

import errno
import os
import pathlib
import random
import resource
import signal
import subprocess
import tempfile
import time

from forge import Forged, node
from helpers import PASSWORD, PROGRAM, contents, expect, program, remove
from watched import text_at, watched

FTRUNCATE = 77
PWRITE64, FCHMOD, OPENAT, SYMLINKAT, UTIMENSAT, SYNCFS, RENAMEAT2 = 18, 91, 257, 266, 280, 306, 316


def make_repository(parent):
    it = Forged(parent / "repository", PASSWORD)
    pieces = [it.blob("data", random.randbytes(700_000)) for _ in range(4)]
    nodes = [node("a", "file", content=pieces), node("b", "symlink", linktarget="a"), node("c", "dir", subtree=it.tree([]))]
    it.finish(it.tree(nodes))
    return it.folder


def names(folder):
    return sorted(path.name for path in folder.iterdir())


def restore_watched(repository, target, number, action):
    command = [PROGRAM, "restore", repository, "latest", target]
    return watched(command, number, action, PASSWORD.encode())


def check_failing_calls(repository, parent):
    # The call, its error, the argument that must be at least so much, how the program ends, and what it says.
    for call, error, argument, least, status, said in [
        (PWRITE64, errno.ENOSPC, 3, 1_400_000, 2, "the restore stopped, and what it wrote is in"),
        (PWRITE64, errno.EIO, 3, 0, 2, "target.incomplete/a"),
        (PWRITE64, errno.EFBIG, 3, 0, 1, "missing: the end of a: "),
        (FCHMOD, errno.EPERM, 1, 0, 1, "missing: the permissions or the time of a: "),
        (UTIMENSAT, errno.EPERM, 0, 0, 1, "missing: the permissions or the time of b: "),
        (UTIMENSAT, errno.EPERM, 0, 0, 1, "1 file with 2800000 bytes restored whole, apart from permissions and times\n1 folder and 1 link created"),
        (SYMLINKAT, errno.EIO, 0, 0, 1, "missing: b: "),
        (SYMLINKAT, errno.EIO, 0, 0, 1, "1 file with 2800000 bytes restored whole\n1 folder and 0 links created"),
        (SYMLINKAT, errno.ENOSPC, 0, 0, 2, "target.incomplete/b"),
        (SYNCFS, errno.EIO, 0, 0, 2, "the restore stopped, and what it wrote is in"),
        (RENAMEAT2, errno.EIO, 0, 0, 2, "on disk: a.damaged"),
    ]:
        fail = lambda process, *arguments: error if arguments[argument] & 0xFFFFFFFF >= least else None
        run = restore_watched(repository, parent / "target", call, fail)
        output = (run.stderr if status == 2 else run.stdout).decode()
        expect(f"system call {call} fails with {error}", (run.returncode, said in output, os.strerror(error) in output),
               (status, True, True))
        expect(f"what is there after system call {call} failed", names(parent), ["target.incomplete"])

        run = program("restore", repository, "latest", parent / "target")
        expect("a second try", (run.returncode, b"target.incomplete is there already" in run.stderr), (2, True))
        remove(parent / "target.incomplete")


def check_failed_part(parent):
    """A failure in one part must survive another part finishing and setting the length."""
    repo = Forged(parent / "parts", PASSWORD)
    data = repo.blob("data", b"test")
    hole = repo.blob("data", bytes(512 << 10))
    size = (16 << 20) + 8
    repo.finish(repo.tree([node("split", "file", size=size, content=[data, *([hole] * 32), data])]))
    for offset in (0, size - 4):
        def fail(process, *arguments):
            return errno.EFBIG if arguments[3] == offset else None
        run = restore_watched(repo.folder, parent / "out", PWRITE64, fail)
        expect("one write failed", run.returncode, 1)
        message = b"missing: part of split:" if offset == 0 else b"missing: the end of split:"
        expect("failed part named", message in run.stdout, True)
        expect("no whole file", b"0 files with 0 bytes" in run.stdout, True)
        expect("no target", (parent / "out").exists(), False)
        with (parent / "out.incomplete" / "split.damaged").open("rb") as file:
            for at in (0, size - 4):
                file.seek(at)
                expect("the other write survived", file.read(4), bytes(4) if at == offset else b"test")
        remove(parent / "out.incomplete")
    remove(repo.folder)


def check_damaged_stop(parent):
    repo = Forged(parent / "broken", PASSWORD)
    blob = repo.blob("data", b"gone")
    pack = repo.close_pack()
    repo.finish(repo.tree([node("a", "file", size=4, content=[blob])]))
    repo.pack_path(pack).unlink()
    out = parent / "out.incomplete"
    def take_name(process, folder, path, flags, *_):
        if flags & os.O_CREAT and text_at(process, path) == b"a.damaged":
            (out / "a.damaged").write_bytes(b"other")
    run = restore_watched(repo.folder, parent / "out", OPENAT, take_name)
    expect("collision", (run.returncode, b"on disk: a.damaged-2" in run.stdout), (1, True))
    expect("untouched", (out / "a.damaged").read_bytes(), b"other")
    expect("damaged", (out / "a.damaged-2").read_bytes(), bytes(4))
    remove(out)
    for call, name in [(FTRUNCATE, "a.damaged"), (SYNCFS, "a.damaged")]:
        def stop(process, *_):
            os.kill(process, signal.SIGKILL)
            while is_running(process):
                time.sleep(0.001)
        run = restore_watched(repo.folder, parent / "out", call, stop)
        expect("stopped", (run.returncode, (parent / "out").exists(), names(out)), (-signal.SIGKILL, False, [name]))
        remove(out)
    remove(repo.folder)


def check_moves(repository, parent):
    """Another program renames folders while the restore writes. What was restored must not be mistaken for something else."""
    target, incomplete, aside = parent / "target", parent / "target.incomplete", parent / "aside"
    run = program("restore", repository, "latest", target)
    wanted = contents(target)
    remove(target)

    def swap():
        incomplete.rename(aside)
        incomplete.mkdir()

    def once(what):
        left = [what]
        return lambda *_: left.pop()() if left else None

    for what, call, act, said, found in [
        ("swapped while it writes", PWRITE64, swap, b"target.incomplete is not the restored folder", {"aside": wanted, "target.incomplete": {}}),
        ("swapped before it is renamed", RENAMEAT2, swap, b"target is not the restored folder", {"aside": wanted, "target": {}}),
        ("a target meanwhile", PWRITE64, target.mkdir, b"could not be renamed", {"target": {}, "target.incomplete": wanted}),
    ]:
        perform = once(act)
        def at_target(process, *args):
            if call != RENAMEAT2 or text_at(process, args[1]) == b"target.incomplete":
                perform()
        run = restore_watched(repository, target, call, at_target)
        expect(what, (run.returncode, said in run.stderr), (2, True))
        expect(f"what is there after: {what}", {name: contents(parent / name) for name in names(parent)}, found)
        for name in names(parent):
            remove(parent / name)

    calls = []
    fail_last = lambda *_: calls.append(1) or (errno.EIO if len(calls) == 3 else None)
    run = restore_watched(repository, target, SYNCFS, fail_last)
    expect("the last sync fails", (run.returncode, b"does not confirm its name" in run.stderr), (2, True))
    expect("the target then", contents(target), wanted)
    remove(target)

    # The folder above gets another name, and another folder gets its name.
    (parent / "above").mkdir()

    def swap_above():
        (parent / "above").rename(aside)
        (parent / "above").mkdir()
    for call in (PWRITE64, SYNCFS):
        calls = []
        def move_parent(*_):
            calls.append(1)
            if len(calls) == (3 if call == SYNCFS else 1):
                swap_above()
        run = restore_watched(repository, parent / "above" / "target", call, move_parent)
        expect("the folder above was renamed", (run.returncode, names(parent / "above"), contents(aside / "target")), (2, [], wanted))
        expect("no promise at the old path", b"does not confirm its name" in run.stderr, True)
        remove(aside)
    for name in names(parent):
        remove(parent / name)


def check_link_swap(parent):
    """An intermediate name becomes a link after creation and before a worker opens the file."""
    it = Forged(parent / "repository", PASSWORD)
    files = it.tree([node("letter", "file", content=[it.blob("data", b"saved")])])
    it.finish(it.tree([node("box", "dir", subtree=files)]))
    target, outside = parent / "target", parent / "outside"
    box = parent / "target.incomplete" / "box"
    outside.mkdir()
    (outside / "letter").write_bytes(b"unchanged")
    before = contents(outside)

    def swap(process, folder, path, flags, *_):
        if flags & os.O_WRONLY and not flags & os.O_CREAT and text_at(process, path).endswith(b"letter.damaged"):
            box.rename(box.with_name("moved"))
            box.symlink_to(outside)

    run = restore_watched(it.folder, target, OPENAT, swap)
    expect("the folder was exchanged", box.is_symlink(), True)
    expect("no write through the link", contents(outside), before)
    expect("no publication after the exchange", (target.exists(), run.returncode), (False, 2))
    for name in names(parent):
        remove(parent / name)


def check_small_disks(repository, parent):
    def on_disk(options, *flags):
        script = f'mount -t tmpfs -o {options} none "{parent}" && "$@"; status=$?; ls "{parent}"; exit $status'
        before = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", script, "sh"]
        return program("restore", *flags, repository, "latest", parent / "target", before=before)

    run = on_disk("size=2m")
    expect("too few bytes", (run.returncode, b"2800000 bytes" in run.stderr, b"target" in run.stdout), (2, True, False))
    expect("how to recover less", b"--path PATH" in run.stderr, True)
    run = on_disk("size=2m", "--skip-space-check")
    expect("a disk that gets full", (run.returncode, os.strerror(errno.ENOSPC).encode() in run.stderr), (2, True))
    expect("what is there then", run.stdout.endswith(b"\ntarget.incomplete\n"), True)
    # Three entries and the target itself. The disk's own folder is an inode too.
    for inodes, status in ((4, 2), (5, 0)):
        for flags in ([], ["--skip-space-check"]):
            run = on_disk(f"size=9m,nr_inodes={inodes}", *flags)
            expect(f"{inodes} inodes", (run.returncode, b"has 4 files, folders and links" in run.stderr), (status, status == 2))
    # A disk that does not say how large it is may still say how many entries it takes.
    run = on_disk("size=0,nr_inodes=4")
    expect("no size, but too few inodes", (run.returncode, b"has 4 files, folders and links" in run.stderr), (2, True))


def check_pipes(parent):
    """Pipes are not made, so they need no room."""
    it = Forged(parent / "repository", PASSWORD)
    it.finish(it.tree([node(str(i), "fifo") for i in range(10)]))
    script = f'mount -t tmpfs -o size=1m,nr_inodes=2 none "{parent}/disk" && "$@"'
    (parent / "disk").mkdir()
    before = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", script, "sh"]
    run = program("restore", it.folder, "latest", parent / "disk" / "target", before=before)
    expect("pipes on a disk for one entry", (run.returncode, run.stdout.count(b"\nleft out: "),
                                             run.stdout.count(b"\nmissing: ")), (1, 10, 10))
    for name in names(parent):
        remove(parent / name)


def check_later_tree(parent):
    """A tree that could not be read when the room was looked at, and can be read then, is measured before it is unpacked."""
    it = Forged(parent / "repository", PASSWORD)
    tree = it.tree([])
    for _ in range(60):
        tree = it.tree([node("a", "dir", subtree=tree), node("b", "dir", subtree=tree)])
    below = it.close_pack()
    it.finish(it.tree([node("a", "dir", subtree=tree)]))
    [index] = (it.folder / "index").iterdir()
    path, aside = it.pack_path(below), parent / "aside"

    def lose_then_find(process, folder, name, *_):
        name = text_at(process, name)
        if name == os.fsencode(index) and path.exists():
            path.rename(aside)
        if name.endswith(b"target.incomplete") and aside.exists():
            aside.rename(path)
    run = restore_watched(it.folder, parent / "target", OPENAT, lose_then_find)
    said = b"files, folders and links" in run.stderr, b"the restore stopped" in run.stderr
    expect("a tree that is found later", (run.returncode, *said, len(contents(parent / "target.incomplete"))), (2, True, True, 1))
    for name in names(parent):
        remove(parent / name)


def check_odd_files(parent):
    """A pipe or a folder in place of a file, and too little memory, are told."""
    repository = make_repository(parent)
    [snapshot], [index], [pack] = (list((repository / name).glob("**/" + "?" * 64)) for name in ("snapshots", "index", "data"))
    for file, commands in [(repository / "config", ["check"]), (snapshot, ["check", "restore"]), (index, ["check", "restore"]),
                           (pack, ["check", "restore"])]:
        kept = parent / "kept"
        for make in (lambda: os.mkfifo(file), file.mkdir):
            file.rename(kept)
            make()
            for command in commands:
                run = program(command, repository, *(["latest", parent / "target"] if command == "restore" else []))
                output = run.stdout + run.stderr
                expect(f"{command} with a pipe for {file.parent.name}", (run.returncode in (1, 2), b"it is no regular file" in output), (True, True))
                for name in {"target", "target.incomplete"} & set(names(parent)):
                    remove(parent / name)
            file.unlink() if file.is_fifo() else file.rmdir()
            kept.rename(file)

    large = repository / "index" / ("a" * 64)
    cap, _ = resource.getrlimit(resource.RLIMIT_FSIZE)
    index_size, memory = (3 << 30, 2 << 30) if cap == resource.RLIM_INFINITY or cap >= 3 << 30 else (300_000_000, 220_000_000)
    with open(large, "wb") as file:
        file.truncate(index_size)
    limit = lambda size: ["sh", "-c", f'ulimit -v {size >> 10} && exec "$@"', "sh"]
    run = program("check", repository, before=limit(memory))
    expect("a file larger than the memory", (run.returncode, b"there is not enough memory" in run.stdout), (1, True))
    for name in names(parent):
        remove(parent / name)


def check_targets(repository, parent):
    target = parent / "target"
    for make in (target.mkdir, target.touch, lambda: target.symlink_to("nowhere")):
        make()
        run = program("restore", repository, "latest", target)
        expect("a target that exists", (run.returncode, b"is there already" in run.stderr, names(parent)), (2, True, ["target"]))
        target.rmdir() if target.is_dir() else target.unlink()

    before = contents(repository)
    run = program("restore", repository, "latest", repository / "data" / "target")
    expect("a target in the repository", (run.returncode, b"in the repository itself" in run.stderr), (2, True))

    # The same folder by other paths: a link, a second mount, and packs that lie elsewhere.
    script = 'mount --bind "$1/data" "$2" && shift 2 && "$@"'
    second = parent / "second"
    second.mkdir()
    before_it = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", script, "sh", repository, second]
    run = program("restore", repository, "latest", second / "target", before=before_it)
    expect("a target in a second mount", (run.returncode, b"in the repository itself" in run.stderr), (2, True))
    second.rmdir()
    second.symlink_to(repository / "index")
    run = program("restore", repository, "latest", second / "target")
    expect("a target behind a link", (run.returncode, b"a part of the target path is a link" in run.stderr), (2, True))
    second.unlink()
    expect("the repository after that", contents(repository), before)
    (repository / "data").rename(second)
    (repository / "data").symlink_to(second)
    [folder] = second.iterdir()
    run = program("restore", repository, "latest", folder / "target")
    expect("a target among packs that lie elsewhere", (run.returncode, b"in the repository itself" in run.stderr), (2, True))
    (repository / "data").unlink()
    second.rename(repository / "data")

    run = program("restore", repository, "latest", parent / "no" / "target")
    expect("no folder for the target", (run.returncode, run.stderr != b"", names(parent)), (2, True, []))
    parent.chmod(0o500)
    run = program("restore", repository, "latest", target)
    parent.chmod(0o700)
    expect("no rights in the target's folder", (run.returncode, b"Permission denied" in run.stderr, names(parent)), (2, True, []))


def check_closed_output(repository, parent):
    """Nobody reads the report after its first line."""
    command = [PROGRAM, "restore", repository, "latest", parent / "target"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as run:
        run.stdin.write(PASSWORD.encode())
        run.stdin.close()
        run.stdout.read(1)
        run.stdout.close()
        said = run.stderr.read()
    expect("a report that nobody reads", (run.wait(), b"The restore ended: complete" in said, names(parent)), (2, True, ["target"]))
    remove(parent / "target")


def check_prune(parent):
    """Another program changes the repository when the restore has read the index and opens a pack."""
    repository = make_repository(parent)
    [pack] = (repository / "data").glob("*/*")
    [index] = (repository / "index").iterdir()

    def prune(process, folder, path, *_):
        if text_at(process, path) == os.fsencode(pack) and pack.exists():
            index.rename(index.with_name("0" * 64))
            pack.unlink()
    run = restore_watched(repository, parent / "target", OPENAT, prune)
    said = b"missing: what was in the snapshot: " in run.stdout, b"fault: the repository was changed while it was read" in run.stdout
    expect("a prune meanwhile", (run.returncode, *said, names(parent)), (1, True, True, ["repository", "target.incomplete"]))
    for name in names(parent):
        remove(parent / name)


def is_running(process):
    try:
        return pathlib.Path(f"/proc/{process}/stat").read_text().rsplit(")")[1].split()[0] not in "ZX"
    except (FileNotFoundError, ProcessLookupError):
        return False


def check_stops(repository, parent):
    """Kills the program at each write, at the renaming and at each wait for the disk. The target is whole or not there."""
    run = program("restore", repository, "latest", parent / "target")
    expect("a restore that nobody stops", run.returncode, 0)
    wanted = contents(parent / "target")
    data = (parent / "target" / "a").read_bytes()
    remove(parent / "target")
    for call, counts in ((PWRITE64, range(4)), (FCHMOD, range(2)), (SYNCFS, range(3)), (RENAMEAT2, range(2))):
        for count in counts:
            met = []

            def kill(process, *_):
                met.append(process)
                if len(met) == count + 1:
                    os.kill(process, signal.SIGKILL)
                    # An answer that comes before its end would let the call go on.
                    while is_running(process):
                        time.sleep(0.001)
            run = restore_watched(repository, parent / "target", call, kill)
            expect(f"killed at call {call} number {count}", run.returncode, -signal.SIGKILL)
            is_renamed = (call, count) == (SYNCFS, 2)
            expect("what is there then", names(parent), ["target" if is_renamed else "target.incomplete"])
            folder = parent / ("target" if is_renamed else "target.incomplete")
            if (folder / "a").exists():
                expect("published file", (folder / "a").read_bytes() == data, True)
            else:
                expect("unfinished file", (folder / "a.damaged").exists(), True)
            if is_renamed:
                expect("the target", contents(parent / "target"), wanted)
            for name in names(parent):
                remove(parent / name)


random.seed(1)
with tempfile.TemporaryDirectory() as folder:
    folder = pathlib.Path(folder)
    repository = make_repository(folder)
    parent = folder / "parent"
    parent.mkdir()
    check_failing_calls(repository, parent)
    check_failed_part(parent)
    check_damaged_stop(parent)
    check_moves(repository, parent)
    check_link_swap(parent)
    check_small_disks(repository, parent)
    check_targets(repository, parent)
    check_pipes(parent)
    check_later_tree(parent)
    check_odd_files(parent)
    check_closed_output(repository, parent)
    check_prune(parent)
    check_stops(repository, parent)
print("failing calls, renamed folders, small disks, taken targets, missing rights, odd files, little memory,"
      " a prune and a kill: none gives a wrong target")
