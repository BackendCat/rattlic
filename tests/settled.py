"""Expiry on a newly copied disk. Linux x86-64 seccomp, see watched.py."""
import errno
import os
from pathlib import Path
import tempfile

from forge import Forged
from helpers import PASSWORD, PROGRAM
from watched import watched_calls

SYNCFS, UNLINKAT, FSYNC = 306, 263, 74

def check(root):
    from fallback import run
    repo, src = root / "repo", root / "a"
    Forged(repo, PASSWORD)
    for content in (b"good", b"last"):
        src.write_bytes(content)
        run("backup", repo, src).check_returncode()
    snapshots = repo / "snapshots"
    names = set(snapshots.iterdir())
    # A copier could have returned without syncing a single file. Make
    # the flush fail. Directory fsync alone does not commit file data.
    events = []
    def fail(n, pid, fd, *_):
        path = Path(os.readlink(f"/proc/{pid}/fd/{fd}"))
        if n == SYNCFS:
            events.append("flush")
            return errno.EIO
        if n == UNLINKAT and path == snapshots:
            events.append("unlink")
        if n == FSYNC and path == snapshots:
            events.append("commit deletion")

    cmd = [PROGRAM, "forget", "--keep-last", "1", repo]
    attempt = watched_calls(cmd, [SYNCFS, UNLINKAT, FSYNC], fail, PASSWORD.encode())
    print(events, "expiry", attempt.returncode, "ids", len(list(snapshots.iterdir())))
    assert events == ["flush"] and attempt.returncode == 2 and set(snapshots.iterdir()) == names
    run(*cmd[1:]).check_returncode()
    assert len(set(snapshots.iterdir())) == 1

if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
