"""Replay every prefix of three small real commands on a simulated disk.

At a cut any subset of unsynced directory edits can survive. Dirty files
may be empty, have only a prefix, or have only the second half written.
Files here are created once, written once and renamed in the same folder.
No hard links, name reuse, directory moves or changes to existing bytes.
Ignore locks on reboot. See stopping.py for locks and competing programs.
"""
from collections import Counter
import itertools
import os
from pathlib import Path
import shutil
import signal
import tempfile

from helpers import PASSWORD, PROGRAM
from lives import COUNTS, FSYNC, Life, NANOSLEEP, POLL, SYNCFS, Save, WRITE, audit, call, ids
from watched import watched_calls

MKDIRAT, UNLINKAT, RENAMEAT2 = 258, 263, 316


def listing(root):
    return {p.relative_to(root): p.read_bytes()
            for sub in ("snapshots", "data", "index")
            for p in (root / sub).rglob("*") if p.is_file()}


class Disk:
    def __init__(self, repo, cut):
        self.root, self.cut = repo, cut
        self.events = Counter()
        self.sync_all()
        self.pending = {}

    def sync_all(self):
        self.names = listing(self.root)
        self.synced = set(self.names.values())

    def watch(self, number, pid, fd, _, third, *rest):
        # A completed flush returns before this thread's next system call.
        pending = self.pending.pop(pid, None)
        if pending:
            pending()
        if number == POLL:
            return 0 if 0 < third <= 50 else None
        if number == NANOSLEEP:
            return 0
        if number == WRITE and fd <= 2:
            return None
        self.events[number] += 1
        self.last = number
        if self.events.total() == self.cut:
            os.kill(pid, signal.SIGKILL)
            return None
        if number == SYNCFS:
            self.pending[pid] = self.sync_all
            return 0
        if number == FSYNC:
            path = Path(os.readlink(f"/proc/{pid}/fd/{fd}"))
            if path.is_dir():
                parent = path.relative_to(self.root)
                new = {k: v for k, v in listing(self.root).items() if k.parent == parent}

                def commit():
                    self.names = {k: v for k, v in self.names.items() if k.parent != parent} | new
                self.pending[pid] = commit
            else:
                data = path.read_bytes()
                self.pending[pid] = lambda: self.synced.add(data)
            return 0

    def images(self, counts):
        current = listing(self.root)
        # A directory fsync can settle a name while its bytes are dirty.
        dirty = {k for k, data in current.items() if data and data not in self.synced}
        edits = sorted((current.keys() ^ self.names.keys()) | dirty)
        choices = []
        for name in edits:
            if name not in current:
                choices.append([self.names[name], None])
            else:
                data = current[name]
                mid = len(data) // 2
                torn = [b"", data[:mid], bytes(mid) + data[mid:]] if name in dirty else []
                choices.append(([None] if name not in self.names else []) + [data, *torn])
        for values in itertools.product(*choices):
            image = self.names | dict(zip(edits, values))
            if any(v is not None and v != current.get(k) and k in current for k, v in zip(edits, values)):
                counts["torn"] += 1
            # A later unlink survives while an earlier one may roll back.
            if len(edits) > 1 and any(v is None for v in values) and any(v is not None for v in values):
                counts["mixed"] += 1
            yield {k: v for k, v in image.items() if v is not None}


def try_cuts(life, operation, args, kept):
    counts = Counter()
    before = life.books[life.repo]
    numbers = [POLL, NANOSLEEP, WRITE, FSYNC, SYNCFS, MKDIRAT, UNLINKAT, RENAMEAT2]
    for cut in itertools.count(1):
        with tempfile.TemporaryDirectory(dir=life.root) as tmp:
            repo = shutil.copytree(life.repo, Path(tmp) / "work")
            model = Disk(repo, cut)
            command = [PROGRAM, *args, repo] + ([life.src] if operation == "backup" else [])
            result = watched_calls(command, numbers, model.watch)
            if result.returncode == 0:
                assert model.events.total() < cut
                assert counts["kills"] and counts["images"]
                print(operation, dict(counts), "calls", dict(model.events), flush=True)
                return counts
            assert result.returncode == -signal.SIGKILL, result
            counts["kills"] += 1
            counts["writes"] += model.last == WRITE
            for image in model.images(counts):
                with tempfile.TemporaryDirectory(dir=tmp) as folder:
                    disk = Path(folder)
                    for name in ("data", "index", "snapshots", "locks"):
                        (disk / name).mkdir()
                    shutil.copytree(repo / "keys", disk / "keys")
                    shutil.copyfile(repo / "config", disk / "config")
                    for name, data in image.items():
                        (disk / name).parent.mkdir(exist_ok=True)
                        (disk / name).write_bytes(data)
                    visible = ids(disk)
                    assert kept <= visible, (operation, cut, kept - visible)
                    new = visible - before.keys()
                    assert len(new) <= int(operation == "backup")
                    book = {k: before[k] for k in visible - new}
                    for k in new:
                        book[k] = Save(("", (str(life.src),)), None, None, False, life.full(life.files))
                    audit(PROGRAM, disk, book)
                    counts["images"] += 1


def copied_pack(life, pack):
    # Only the new pack body is still dirty after a copy. Power goes
    # when the successful command returns. Keep the deletion, lose the
    # dirty bytes. A read from the page cache would still have succeeded.
    with tempfile.TemporaryDirectory(dir=life.root) as tmp:
        disk = shutil.copytree(life.repo, Path(tmp) / "copy")
        new = disk / pack.relative_to(life.repo)
        model = Disk(disk, None)
        model.synced.remove(new.read_bytes())
        cmd = [PROGRAM, "forget", "--keep-last", "1", disk]
        watched_calls(cmd, [POLL, NANOSLEEP, SYNCFS, FSYNC, UNLINKAT], model.watch).check_returncode()
        book = life.books[life.repo]
        last = next(reversed(book))
        assert ids(disk) == {last}
        for image in model.images(Counter()):
            new.chmod(0o600)
            new.write_bytes(image[new.relative_to(disk)])
            audit(PROGRAM, disk, {last: book[last]})
        print("copied pack after expiry", dict(model.events), flush=True)


def exercise(root):
    life = Life(root, PROGRAM, None, None)
    for value in (b"first", b"later"):
        life.files["a"] = value
        (life.src / "a").write_bytes(value)
        before = set((life.repo / "data").glob("*/*"))
        life.save("night")
    new = set((life.repo / "data").glob("*/*")) - before
    pack, = [p for p in new if p.stat().st_size < 150]
    copied_pack(life, pack)
    root = root / "prefixes"
    root.mkdir()
    life = Life(root, PROGRAM, None, None)
    # First pack contains a file needed forever and a file later replaced.
    life.files["b"] = b"unchanged"
    (life.src / "b").write_bytes(life.files["b"])
    for value in (1, 2, 3, 4):
        life.files["a"] = bytes([value]) * 4096
        (life.src / "a").write_bytes(life.files["a"])
        life.save("night")
    book = life.books[life.repo]
    last = next(reversed(book))
    life.files["a"] = b"next" * 1024
    (life.src / "a").write_bytes(life.files["a"])
    backups = try_cuts(life, "backup", ["backup"], set(book))
    assert backups["torn"]
    expiry = try_cuts(life, "expiry", ["forget", "--keep-last", "1"], {last})
    assert expiry["mixed"]
    call(PROGRAM, "forget", "--keep-last", "1", life.repo).check_returncode()
    life.books[life.repo] = {last: book[last]}
    life.check()
    try_cuts(life, "prune", ["prune"], {last})
    print("including setup", dict(COUNTS))


if __name__ == "__main__":
    assert os.path.isabs(PROGRAM) and os.geteuid()
    for key in list(os.environ):
        if key.startswith("RESTIC_"):
            del os.environ[key]
    os.environ["RESTIC_PASSWORD"] = PASSWORD
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp).resolve())
