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
import sys
import tempfile
import time

from forge import Forged, node
from helpers import PASSWORD, PROGRAM, contents, expect, program, remove

OPENAT, PWRITE64, FCHMOD, SYNCFS, UTIMENSAT = 257, 18, 91, 306, 280
FAILING_CALL = pathlib.Path(__file__).with_name("failing_call.py")


def make_repository(parent):
    it = Forged(parent / "repository", PASSWORD)
    pieces = [it.blob("data", random.randbytes(700_000)) for _ in range(4)]
    nodes = [node("a", "file", content=pieces), node("b", "symlink", linktarget="a"), node("c", "dir", subtree=it.tree([]))]
    it.finish(it.tree(nodes))
    return it.folder


def names(folder):
    return sorted(path.name for path in folder.iterdir())


def check_failing_calls(repository, parent):
    # The call, its error, the argument that must be at least so much, how the program ends, and what it says.
    for call, error, argument, least, status, said in [
        (PWRITE64, errno.ENOSPC, 3, 1_400_000, 2, "target.incomplete/a"),
        (PWRITE64, errno.EIO, 3, 0, 2, "target.incomplete/a"),
        (PWRITE64, errno.EFBIG, 3, 0, 1, "missing: the end of a: "),
        (FCHMOD, errno.EPERM, 1, 0, 1, "missing: the permissions or the time of a: "),
        (UTIMENSAT, errno.EPERM, 0, 0, 1, "missing: the permissions or the time of b: "),
        (SYNCFS, errno.EIO, 0, 0, 2, "target.incomplete"),
    ]:
        before = [sys.executable, FAILING_CALL, *map(str, (call, error, argument, least))]
        run = program("restore", repository, "latest", parent / "target", before=before)
        output = (run.stderr if status == 2 else run.stdout).decode()
        expect(f"system call {call} fails with {error}", (run.returncode, said in output, os.strerror(error) in output),
               (status, True, True))
        expect(f"what is there after system call {call} failed", names(parent), ["target.incomplete"])

        run = program("restore", repository, "latest", parent / "target")
        expect("a second try", (run.returncode, b"did not end well" in run.stderr), (2, True))
        remove(parent / "target.incomplete")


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
    expect("the repository after that", contents(repository), before)

    run = program("restore", repository, "latest", parent / "no" / "target")
    expect("no folder for the target", (run.returncode, run.stderr != b"", names(parent)), (2, True, []))
    parent.chmod(0o500)
    run = program("restore", repository, "latest", target)
    parent.chmod(0o700)
    expect("no rights in the target's folder", (run.returncode, b"Permission denied" in run.stderr, names(parent)), (2, True, []))


def check_prune(parent):
    """Changes the repository as `restic prune` does, at the moment when the restore has read the index and opens a pack."""
    repository = make_repository(parent)
    [pack] = (repository / "data").glob("*/*")
    pack.unlink()
    os.mkfifo(pack)
    command = [PROGRAM, "restore", repository, "latest", parent / "target"]
    run = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    run.stdin.write(PASSWORD.encode())
    run.stdin.close()
    while pathlib.Path(f"/proc/{run.pid}/wchan").read_text() != "wait_for_partner":
        expect("the restore, before it opens a pack", run.poll(), None)
        time.sleep(0.01)
    [index] = (repository / "index").iterdir()
    index.rename(index.with_name("0" * 64))
    with open(pack, "wb"):
        pack.unlink()

    output = run.stdout.read().decode()
    said = "missing: what was in the snapshot: " in output, "fault: the repository was changed while it was read" in output
    expect("a prune meanwhile", (run.wait(timeout=60), *said, names(parent)), (1, True, True, ["repository", "target.incomplete"]))
    for name in names(parent):
        remove(parent / name)


def check_stops(repository, parent):
    """Stops the program at any moment. The target is there and whole, or is not there."""
    whole = partial = 0
    for attempt in range(40):
        command = [PROGRAM, "restore", repository, "latest", parent / "target"]
        run = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        run.stdin.write(PASSWORD.encode())
        run.stdin.close()
        if attempt > 0:
            time.sleep(random.uniform(0, longest * 1.1))
            run.send_signal(signal.SIGKILL)
            run.wait()
        else:
            start = time.monotonic()
            expect("a restore that nobody stops", run.wait(), 0)
            longest = time.monotonic() - start
            wanted = contents(parent / "target")
        if (parent / "target").exists():
            expect("a target that is there", contents(parent / "target"), wanted)
            whole += 1
        partial += (parent / "target.incomplete").exists()
        for name in names(parent):
            remove(parent / name)
    print(f"stopped at 39 moments: {whole - 1} targets were there and whole, {partial} still had the other name")


random.seed(1)
with tempfile.TemporaryDirectory() as folder:
    folder = pathlib.Path(folder)
    repository = make_repository(folder)
    parent = folder / "parent"
    parent.mkdir()
    check_failing_calls(repository, parent)
    check_small_disks(repository, parent)
    check_targets(repository, parent)
    check_prune(parent)
    check_stops(repository, parent)
print("failing writes, small disks, taken targets, missing rights and a prune are all told")
