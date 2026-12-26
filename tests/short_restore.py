"""Check names on disk, even when no report can be printed. Run with an absolute path to rattlic."""

import errno
import os
from pathlib import Path
import signal
import tempfile
import time

from forge import Forged, node
from helpers import PASSWORD, PROGRAM, contents, expect, program, remove
from watched import watched, watched_calls

PREAD64, PWRITE64, LINKAT, SYNCFS, RENAMEAT2 = 17, 18, 265, 306, 316


def check_names(root):
    repo = Forged(root / "R", PASSWORD)
    middle = repo.blob("data", b"CD")
    pack = repo.close_pack()
    first, last = [repo.blob("data", part) for part in (b"AB", b"EF")]
    files = [node(name, "file", size=6, mode=0o777, content=[first, last], links=2, inode=3, device_id=1)
             for name in ("six", "twin")]
    files += [node("six.damaged", "file", size=2, content=[first]),
              node("six.damaged-2", "file", size=2, content=[last]),
              node("middle", "file", size=6, content=[first, middle, last]),
              node("alias", "symlink", linktarget="middle.damaged")]
    repo.finish(repo.tree(files))
    path = repo.pack_path(pack)
    def fail(call, pid, fd, *_):
        if call == SYNCFS:
            for name in ("six.damaged-3", "twin.damaged"):
                if (out / name).exists():
                    observed.append((name, (out / name).stat().st_mode & 0o077))
            return
        if os.readlink(f"/proc/{pid}/fd/{fd}") == str(path):
            return errno.EIO
    target, out = root / "T", root / "T.incomplete"
    for options in ([], ["--path", "/six"]):
        command = ["restore", *options, repo.folder, "latest", target]
        observed = []
        run = watched_calls([PROGRAM, *command], [PREAD64, SYNCFS], fail, PASSWORD.encode())
        expect("private at sync", set(observed), {("six.damaged-3", 0)} if options else {("six.damaged-3", 0), ("twin.damaged", 0)})
        expect("partial", (run.returncode, target.exists()), (1, False))
        expect("short has no saved name", (out / "six").exists(), False)
        expect("recovered bytes", (out / "six.damaged-3").read_bytes(), b"ABEF")
        expect("short named", b"size of six: it should have 6 bytes" in run.stdout and
               b"on disk: six.damaged-3" in run.stdout, True)
        expect("no hard link success", b"is restored as a file" in run.stdout, False)
        if not options:
            expect("siblings", [(out / name).read_bytes() for name in ("six.damaged", "six.damaged-2")], [b"AB", b"EF"])
            expect("no whole alias", (out / "twin").exists(), False)
            for name in ("six.damaged-3", "twin.damaged"):
                expect("private pieces", (out / name).stat().st_mode & 0o077, 0)
            expect("two names", (out / "twin.damaged").samefile(out / "six.damaged-3"), False)
            expect("middle read failed", (out / "middle.damaged").read_bytes(), b"AB\0\0EF")
            expect("middle named", b"on disk: middle.damaged" in run.stdout, True)
            expect("previously dangling", (out / "alias").read_bytes(), b"AB\0\0EF")
            expect("created does not imply whole", b"0 folders and 1 link created" in run.stdout, True)
            expect("whole only", b"2 files with 4 bytes" in run.stdout, True)
        before = contents(out)
        again = program(*command)
        expect("retry", (again.returncode, contents(out)), (2, before))
        remove(out)


def check_stops(root):
    repo = Forged(root / "writes", PASSWORD)
    parts = [repo.blob("data", part) for part in (b"AB", b"CD", b"EF")]
    repo.finish(repo.tree([node("six", "file", size=6, content=parts)]))
    target, out = root / "T", root / "T.incomplete"
    command = [PROGRAM, "restore", repo.folder, "latest", target]
    for call, error in [(PWRITE64, errno.ENOSPC), (SYNCFS, errno.ENOSPC), (RENAMEAT2, errno.EIO),
                        (PWRITE64, None), (RENAMEAT2, None)]:
        def interrupt(pid, *args):
            if call == PWRITE64 and args[3] != 2:
                return None
            if error:
                return error
            os.kill(pid, signal.SIGKILL)
            return lambda: False
        run = watched(command, call, interrupt, PASSWORD.encode())
        expect("stopped", run.returncode, 2 if error else -signal.SIGKILL)
        expect("no target", target.exists(), False)
        expect("marked from creation", os.listdir(out), ["six.damaged"])
        expect("bytes so far", (out / "six.damaged").read_bytes(), b"AB" if call == PWRITE64 else b"ABCDEF")
        if error:
            expect("stopped path", b"six.damaged" in run.stderr, True)
        remove(out)

    for at in (RENAMEAT2, LINKAT, None):
        def take_name(call, *_):
            if call == at:
                (out / "six").write_bytes(b"other")
                return None
            return errno.ENOSYS if call == RENAMEAT2 else errno.EOPNOTSUPP
        run = watched_calls(command, [RENAMEAT2, LINKAT], take_name, PASSWORD.encode())
        expect("name unavailable", (run.returncode, target.exists()), (1, False))
        if at:
            expect("taken name", (out / "six").read_bytes(), b"other")
        else:
            expect("no unsafe fallback", (out / "six").exists(), False)
        expect("still marked", (out / "six.damaged").read_bytes(), b"ABCDEF")
        expect("taken name reported", b"on disk: six.damaged" in run.stdout, True)
        remove(out)

    repo = Forged(root / "batch", PASSWORD)
    piece = repo.blob("data", b"batch")
    repo.finish(repo.tree([node(name, "file", content=[piece]) for name in ("a", "b")]))
    run = watched([PROGRAM, "restore", repo.folder, "latest", target], PWRITE64, lambda *_: errno.ENOSPC, PASSWORD.encode())
    expect("batch stopped", run.returncode, 2)
    expect("both staged", sorted(os.listdir(out)), ["a.damaged", "b.damaged"])
    for name in ("a", "b"):
        expect("each named", f"unfinished: {name}, on disk: {name}.damaged".encode() in run.stderr, True)
    remove(out)


def check_publish(root):
    """An acknowledged rename or link is no substitute for the destination entry."""
    repo = Forged(root / "publish", PASSWORD)
    piece = repo.blob("data", b"only")
    repo.finish(repo.tree([node("file", "file", size=4, content=[piece])]))
    target, out = root / "T", root / "T.incomplete"
    command = [PROGRAM, "restore", repo.folder, "latest", target]
    for fake in (RENAMEAT2, LINKAT):
        def lie(call, *_):
            return 0 if call == fake else errno.ENOSYS
        run = watched_calls(command, [RENAMEAT2, LINKAT], lie, PASSWORD.encode())
        expect("false success", (run.returncode, target.exists()), (2, False))
        expect("last bytes kept", (out / "file.damaged").read_bytes(), b"only")
        remove(out)


def check_retry(root):
    """Even the second pass, after a hard link failed, must stage under an unused name."""
    repo = Forged(root / "retry", PASSWORD)
    piece = repo.blob("data", b"only")
    names = [node(n, "file", size=4, content=[piece], links=2, device_id=1, inode=3) for n in ("a", "b")]
    names.append(node("b.damaged", "file", size=4, content=[piece]))
    repo.finish(repo.tree(names))
    target, out = root / "T", root / "T.incomplete"
    command = [PROGRAM, "restore", repo.folder, "latest", target]
    for error in (None, errno.ENOSPC):
        def deny(call, pid, fd, *_):
            if call == LINKAT:
                return errno.EPERM
            if os.readlink(f"/proc/{pid}/fd/{fd}") == str(out / "b.damaged-2"):
                return error
        run = watched_calls(command, [LINKAT, PWRITE64], deny, PASSWORD.encode())
        expect("link refused", (run.returncode, target.exists()), (2 if error else 1, False))
        for name in ("a", "b.damaged"):
            expect("previously published", (out / name).read_bytes(), b"only")
        if error:
            expect("staged retry", ((out / "b").exists(), (out / "b.damaged-2").exists()), (False, True))
            expect("stopped retry named", b"unfinished: b, on disk: b.damaged-2" in run.stderr, True)
        else:
            expect("separate retry", ((out / "b").read_bytes(), (out / "b").samefile(out / "a")), (b"only", False))
        remove(out)


def check_same_size(root):
    repo = Forged(root / "pair", PASSWORD)
    lost = repo.blob("data", b"lost")
    pack = repo.close_pack()
    safe = repo.blob("data", b"safe")
    repo.finish(repo.tree([node("a", "file", size=4, content=[lost]), node("b", "file", size=4, content=[safe])]))
    repo.pack_path(pack).unlink()
    target, out = root / "T", root / "T.incomplete"
    run = program("restore", repo.folder, "latest", target)
    expect("one piece lost", (run.returncode, target.exists()), (1, False))
    expect("right file marked", sorted(os.listdir(out)), ["a.damaged", "b"])
    expect("unreadable", (out / "a.damaged").read_bytes(), bytes(4))
    expect("whole", (out / "b").read_bytes(), b"safe")
    remove(out)


def check_workers(root):
    repo = Forged(root / "split", PASSWORD)
    edge = repo.blob("data", b"edge")
    hole = repo.blob("data", bytes(512 << 10))
    size = (16 << 20) + 8
    repo.finish(repo.tree([node("big", "file", size=size, content=[edge, *([hole] * 32), edge])]))
    target, out = root / "T", root / "T.incomplete"
    for bad in (0, size - 4, None):
        threads = set()
        deadline = time.monotonic() + 5
        observed = []
        def meet(pid, *args):
            observed.append(os.listdir(out))
            threads.add(pid)
            if args[3] == bad:
                return errno.EFBIG
            return lambda: len(threads) == 2 or time.monotonic() > deadline
        run = watched([PROGRAM, "restore", repo.folder, "latest", target], PWRITE64, meet, PASSWORD.encode())
        if bad is None and len(os.sched_getaffinity(0)) >= 2:
            expect("different workers", len(threads), 2)
        expect("split status", run.returncode, int(bad is not None))
        expect("split published", target.exists(), bad is None)
        path = target / "big" if bad is None else out / "big.damaged"
        expect("marked during both writes", observed, [["big.damaged"], ["big.damaged"]])
        expect("only one name", os.listdir(path.parent), [path.name])
        expect("sparse", (path.stat().st_size, path.stat().st_blocks * 512 < size), (size, True))
        with path.open("rb") as f:
            for at in (0, size - 4):
                f.seek(at)
                expect("both edges", f.read(4), bytes(4) if at == bad else b"edge")
        remove(path.parent)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as parent:
        check_names(Path(parent))
        check_stops(Path(parent))
        check_publish(Path(parent))
        check_retry(Path(parent))
        check_same_size(Path(parent))
        check_workers(Path(parent))
