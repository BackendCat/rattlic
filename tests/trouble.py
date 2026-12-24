"""Makes a restore fail in the ways that a disk or another program can bring about. The program must say so, and a folder with
the target's name must only appear when all is in it.

Usage: trouble.py SNAPSHOT_STORE. It needs user namespaces and seccomp, but no restic. All that it writes is removed.
"""

import errno
import os
import pathlib
import random
import signal
import subprocess
import tempfile

from forge import Forged, node
from helpers import PASSWORD, PROGRAM, contents, expect, program, remove
from watched import text_at, watched

PWRITE64, FCHMOD, OPENAT, UTIMENSAT, SYNCFS, RENAMEAT2 = 18, 91, 257, 280, 306, 316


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
        (SYNCFS, errno.EIO, 0, 0, 2, "the restore stopped, and what it wrote is in"),
        (RENAMEAT2, errno.EINVAL, 0, 0, 2, "could not be renamed"),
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
        run = restore_watched(repository, target, call, once(lambda: act() and None))
        expect(what, (run.returncode, said in run.stderr), (2, True))
        expect(f"what is there after: {what}", {name: contents(parent / name) for name in names(parent)}, found)
        for name in names(parent):
            remove(parent / name)

    calls = []
    fail_second = lambda *_: calls.append(1) or (errno.EIO if len(calls) == 2 else None)
    run = restore_watched(repository, target, SYNCFS, fail_second)
    expect("the last sync fails", (run.returncode, b"does not confirm its name" in run.stderr), (2, True))
    expect("the target then", contents(target), wanted)
    remove(target)

    # The folder above gets another name, and another folder gets its name.
    (parent / "above").mkdir()

    def swap_above():
        (parent / "above").rename(aside)
        (parent / "above").mkdir()
    run = restore_watched(repository, parent / "above" / "target", PWRITE64, once(swap_above))
    expect("the folder above was renamed", (run.returncode, names(parent / "above"), contents(aside / "target")), (0, [], wanted))
    for name in names(parent):
        remove(parent / name)


def check_small_disks(repository, parent):
    def on_disk(options, *flags):
        script = f'mount -t tmpfs -o {options} none "{parent}" && "$@"; status=$?; ls "{parent}"; exit $status'
        before = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", script, "sh"]
        return program("restore", *flags, repository, "latest", parent / "target", before=before)

    run = on_disk("size=2m")
    expect("too few bytes", (run.returncode, b"2800000 bytes" in run.stderr, b"target" in run.stdout), (2, True, False))
    run = on_disk("size=2m", "--skip-space-check")
    expect("a disk that gets full", (run.returncode, os.strerror(errno.ENOSPC).encode() in run.stderr), (2, True))
    expect("what is there then", run.stdout.endswith(b"\ntarget.incomplete\n"), True)
    run = on_disk("size=9m,nr_inodes=3", "--skip-space-check")
    expect("too few entries", (run.returncode, b"3 files, folders and links" in run.stderr), (2, True))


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
    expect("a target behind a link", (run.returncode, b"in the repository itself" in run.stderr), (2, True))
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


def check_stops(repository, parent):
    """Kills the program at each write, at the renaming and at each wait for the disk. The target is whole or not there."""
    run = program("restore", repository, "latest", parent / "target")
    expect("a restore that nobody stops", run.returncode, 0)
    wanted = contents(parent / "target")
    remove(parent / "target")
    for call, counts in ((PWRITE64, range(4)), (FCHMOD, range(2)), (SYNCFS, range(2)), (RENAMEAT2, range(1))):
        for count in counts:
            met = []

            def kill(process, *_):
                met.append(process)
                if len(met) == count + 1:
                    os.kill(process, signal.SIGKILL)
            run = restore_watched(repository, parent / "target", call, kill)
            expect(f"killed at call {call} number {count}", run.returncode, -signal.SIGKILL)
            is_renamed = (call, count) == (SYNCFS, 1)
            expect("what is there then", names(parent), ["target" if is_renamed else "target.incomplete"])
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
    check_moves(repository, parent)
    check_small_disks(repository, parent)
    check_targets(repository, parent)
    check_closed_output(repository, parent)
    check_prune(parent)
    check_stops(repository, parent)
print("failing calls, renamed folders, small disks, taken targets, missing rights, a prune and a kill: none gives a wrong target")
