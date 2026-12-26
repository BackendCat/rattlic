"""Random local histories for years.py. Linux x86-64, seccomp, absolute program paths.

Model the bytes from source events. Read only ids, group, tags, writer, parent and
dates from snapshot metadata, never a retention plan or a restored baseline.
All files are smaller than a chunk. Each history is private and disposable.
"""

from collections import Counter
from compression import zstd
from dataclasses import dataclass
import datetime as dt
import errno
import itertools
import json
import os
from pathlib import Path
import random
import shutil
import signal
import subprocess
import tempfile

from forge import Forged, name_of, seal, unseal, write_named
from helpers import PASSWORD
from watched import watched_calls

POLL, NANOSLEEP, FSYNC, SYNCFS, WRITE = 7, 35, 74, 306, 1
COUNTS = Counter()


class Loss(AssertionError):
    """The same violation must recur when shrinking a history."""


def call(*args, inject=None):
    # Simulate waits and flushes only in logical histories. Crash tests
    # keep a separate account of what each flush made durable.
    def watch(number, pid, fd, _, ms, *rest):
        if number == POLL:
            return 0 if 0 < ms <= 50 else None
        if number == WRITE:
            if fd > 2:
                return inject(pid, Path(os.readlink(f"/proc/{pid}/fd/{fd}")))
            return None
        return 0

    numbers = [POLL, NANOSLEEP, FSYNC, SYNCFS]
    if inject:
        numbers.append(WRITE)
    return watched_calls(list(args), numbers, watch)


def ids(repo):
    return {p.name for p in (repo / "snapshots").iterdir() if len(p.name) == 64}


def read_meta(path):
    raw = unseal(path.read_bytes())
    return json.loads(zstd.decompress(raw[1:]) if raw.startswith(b"\x02") else raw)


@dataclass
class Save:
    group: tuple
    when: dt.datetime
    parent: str | None
    marked: bool
    files: dict
    writer: str = ""


def expires(history, n):
    """Independent order statistic and set comparison, no tree cache."""
    now = dt.datetime.now(dt.UTC)
    remove = set()
    for key in {s.group for s in history.values()}:
        group = {i: s for i, s in history.items() if s.group == key}
        past = [i for i in group if group[i].when <= now]
        if not past:
            continue
        newest = group[max(past, key=lambda i: (group[i].when, i))]
        # Through 0.4 the writer recorded no version and did not check gaps.
        if newest.marked or newest.writer == "rattlic":
            continue
        votes = sorted((group[i].when for i in past if not group[i].marked), reverse=True)
        if len(votes) < n:
            continue
        bound = votes[n - 1]
        candidates = set()
        for i in past:
            s = group[i]
            parent = history.get(s.parent)
            if s.when < bound and not (parent and bound <= parent.when <= now):
                candidates.add(i)
        kept = [group[i].files for i in past if i not in candidates and not group[i].marked]
        available = {v for files in kept for v in files.values()}
        # After a foreign backup the newest candidate at each uncovered path stays.
        held = set()
        if not newest.writer.startswith("rattlic "):
            paths = {path for i in candidates for path in group[i].files}
            for path in paths:
                last = max((i for i in candidates if path in group[i].files), key=lambda i: (group[i].when, i))
                if group[last].files[path] not in available and not any(path in f for f in kept):
                    held.add(last)
        for i in candidates - held:
            files = group[i].files
            missing = short = 0
            for path, value in files.items():
                if value in available:
                    continue
                sizes = [len(f[path]) for f in kept if path in f]
                missing += not sizes
                short += max(0, len(value) - max(sizes, default=0))
            if missing and 2 * missing >= len(files):
                continue
            if short and 2 * short >= sum(map(len, files.values())):
                continue
            remove.add(i)
    return remove


def audit(exe, repo, history, broken=False):
    if ids(repo) != history.keys():
        raise Loss("snapshot inventory", len(history), len(ids(repo)))
    failures = set()
    for i, s in history.items():
        with tempfile.TemporaryDirectory(dir=repo.parent) as tmp:
            target = Path(tmp) / "out"
            # Restore the test tree without asking for ownership of system folders above it.
            source = Path(s.group[1][0])
            prefix = source.parent.relative_to("/")
            result = call(exe, "restore", repo, i, "--path", source, target)
            COUNTS["restores"] += 1
            if result.returncode:
                if broken and result.returncode in (1, 2):
                    # Even a partial restore must not silently change an intact file.
                    partial = Path(tmp) / "out.incomplete"
                    for p in partial.rglob("*"):
                        if p.is_file() and p.name in "abcde":
                            name = str(prefix / p.relative_to(partial))
                            if s.files.get(name) != p.read_bytes():
                                raise Loss("wrong bytes beside damage", name)
                    failures.add(i)
                    COUNTS["diagnosed restores"] += 1
                    continue
                raise Loss("cannot restore", result.returncode, result.stderr[-240:])
            actual = {str(prefix / p.relative_to(target)): p.read_bytes() for p in target.rglob("*") if p.is_file()}
            if not target.is_dir() or actual != s.files:
                raise Loss("wrong bytes or names", sorted(s.files), sorted(actual))
            COUNTS["file comparisons"] += len(actual)
    return failures


class Life:
    def __init__(self, root, exe, old, restic):
        self.root, self.exe, self.old, self.restic = root, exe, old, restic
        self.src = root / "source"
        self.src.mkdir()
        self.repo = root / "one"
        Forged(self.repo, PASSWORD)
        self.books = {self.repo: {}}
        self.files = {}

    def full(self, files):
        return {str((self.src / k).relative_to("/")): v for k, v in files.items()}

    def check(self):
        for disk, history in self.books.items():
            audit(self.exe, disk, history)
        COUNTS["steps"] += 1

    def save(self, writer, shift=0):
        disk, src = self.repo, self.src
        before = ids(disk)
        remote = [self.restic, "--no-cache", "-r", disk, "backup", "--host", "second", src]
        if writer == "pair":
            with subprocess.Popen(remote, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as other:
                result = subprocess.run([self.exe, "backup", disk, src], timeout=40, capture_output=True)
                out, err = other.communicate(timeout=40)
                assert other.returncode == 0, (out, err)
        elif writer == "restic":
            result = subprocess.run(remote, timeout=40, capture_output=True)
        else:
            result = call(self.old if writer == "old" else self.exe, "backup", disk, src)
        new = ids(disk) - before
        assert result.returncode in (0, 1) and len(new) == (2 if writer == "pair" else 1), result
        for name in new:
            path = disk / "snapshots" / name
            m = read_meta(path)
            if shift:
                # The newest save has no descendants. Change only its date.
                m["time"] = (dt.datetime.now(dt.UTC) + dt.timedelta(days=shift)).isoformat()
                name = write_named(path.parent, seal(json.dumps(m).encode()))
                path.unlink()
            assert m["paths"] == [str(src)]
            version = m.get("program_version", "")
            marked = "incomplete" in (m.get("tags") or []) or (version.startswith("rattlic ") and version.endswith(" incomplete"))
            if writer == "empty" and not marked:
                raise Loss("empty source unmarked", result.returncode)
            self.books[disk][name] = Save((m["hostname"], tuple(m["paths"])), dt.datetime.fromisoformat(m["time"]),
                                          m.get("parent"), marked, self.full(self.files), version)
            COUNTS["snapshots"] += 1
            COUNTS["marked"] += marked
        self.check()

    def expire(self, count):
        book = self.books[self.repo]
        gone = expires(book, count)
        r = call(self.exe, "forget", "--keep-last", str(count), self.repo)
        if ids(self.repo) != book.keys() - gone:
            raise Loss("wrong expiry", r.returncode, sorted(gone), sorted(book.keys() - ids(self.repo)), r.stderr[-240:])
        assert r.returncode in (0, 1), r
        for i in gone:
            del book[i]
        COUNTS["expired"] += len(gone)
        self.check()
        r = call(self.exe, "prune", self.repo)
        assert r.returncode == 0, r
        COUNTS["prunes"] += 1
        self.check()

    def copy(self):
        # Keep the previous disk until the replacement has passed a restore.
        new = self.root / ("two" if self.repo.name == "one" else "one")
        staging = shutil.copytree(self.repo, self.root / "staging")
        audit(self.exe, staging, self.books[self.repo])
        if new.exists():
            shutil.rmtree(new)
        staging.rename(new)
        self.books[new] = self.books[self.repo].copy()
        self.repo = new

    def damage(self, kind, pick):
        # Fork a night. Neither damaged data nor a bad decision is allowed
        # to change the baseline for subsequent nights.
        history = self.books[self.repo]
        with tempfile.TemporaryDirectory(dir=self.root) as tmp:
            disk = shutil.copytree(self.repo, Path(tmp) / "bad")
            if not history:
                return
            # Choose by source bytes or publication order. Pack ids include
            # fresh nonces and are poor choices for replaying a failure.
            indexes = sorted((disk / "index").iterdir(), key=lambda p: p.stat().st_mtime_ns)
            if not indexes:
                return
            if kind == "index":
                path = indexes[pick % len(indexes)]
            else:
                locations = {}
                for index in indexes:
                    for pack in read_meta(index)["packs"]:
                        for blob in pack["blobs"]:
                            locations[blob["id"]] = disk / "data" / pack["id"][:2] / pack["id"]
                data = [name_of(v) for save in reversed(history.values()) for v in save.files.values()]
                choices = list(dict.fromkeys(k for k in data if k in locations))
                if not choices or pick % 5 == 4:
                    choices = [read_meta(disk / "snapshots" / i)["tree"] for i in history]
                path = locations[choices[pick % len(choices)]]
            original = path.read_bytes()
            if kind in ("gone", "index"):
                path.unlink()
            else:
                data = bytearray(original)
                if kind == "short":
                    del data[len(data)//2:]
                elif kind == "zero":
                    data[:] = bytes(len(data))
                elif kind == "empty-pack":
                    data.clear()
                else:
                    data[17] ^= 1
                path.chmod(0o600)
                path.write_bytes(data)
            # The medium can destroy bytes with no process running. Never
            # count a later failed restore as advance warning by the CLI.
            lost = audit(self.exe, disk, history, broken=kind != "index")
            r = call(self.exe, "forget", "--keep-last", "1", disk)
            removed = history.keys() - ids(disk)
            if removed:
                # A missing index may have listed only surplus packs.
                # The independent plan and all the remaining bytes still apply.
                if kind != "index" or removed != expires(history, 1) or lost:
                    raise Loss("expiry on damage", kind, r.returncode)
                COUNTS["redundant index"] += 1
                history = {k: v for k, v in history.items() if k not in removed}
            if kind != "index" and expires(history, 1) and r.returncode != 2:
                raise Loss("damage not reported", kind, r.returncode)
            if r.returncode == 2:
                COUNTS["expiry refused"] += 1
            else:
                assert r.returncode in (0, 1), r
            if lost != audit(self.exe, disk, history, broken=True):
                raise Loss("additional loss", kind)
            path.write_bytes(original)
            audit(self.exe, disk, history)
            COUNTS["fault forks"] += 1

    def event(self, op, a, b):
        COUNTS[op] += 1
        if op == "copy":
            self.copy()
        elif op == "away":
            away = self.root / "unmounted"
            self.repo.rename(away)
            r = call(self.exe, "backup", self.repo, self.src)
            assert r.returncode == 10 and not self.repo.exists(), r
            away.rename(self.repo)
        elif op == "empty":
            if self.files:
                original, hidden = self.files, self.root / "hidden"
                self.src.rename(hidden)
                self.src.mkdir()
                self.files = {}
                self.save(op)
                self.src.rmdir()
                hidden.rename(self.src)
                self.files = original
        elif op in ("index", "empty-pack", "zero", "flip", "gone", "short"):
            self.damage(op, a)
        elif op == "expire":
            self.expire(b)
            return
        elif op in ("cut", "full"):
            # Incomplete writes on a fork, including the lock or snapshot.
            with tempfile.TemporaryDirectory(dir=self.root) as tmp:
                disk = shutil.copytree(self.repo, Path(tmp) / "work")
                hits = 0
                def fault(pid, path):
                    nonlocal hits
                    if disk in path.parents:
                        hits += 1
                        if hits == b:
                            if op == "cut":
                                os.kill(pid, signal.SIGKILL)
                            else:
                                return errno.ENOSPC
                r = call(self.exe, "backup", disk, self.src, inject=fault)
                if hits >= b:
                    assert r.returncode == (-signal.SIGKILL if op == "cut" else 2), r
                    COUNTS["injected " + op] += 1
                    audit(self.exe, disk, self.books[self.repo])
                else:
                    assert r.returncode in (0, 1), r
                    before = self.books[self.repo]
                    new, = ids(disk) - before.keys()
                    audit(self.exe, disk, before | {new: Save(("", (str(self.src),)), None, None, False, self.full(self.files))})
        else:
            k = "abcde"[a % 5]
            if op in ("vanish", "rename") and self.files:
                name = sorted(self.files)[a % len(self.files)]
                value = self.files.pop(name)
                if op == "vanish":
                    (self.src / name).unlink()
                else:
                    self.files[k] = value
                    (self.src / name).rename(self.src / k)
            else:
                self.files[k] = random.Random(a).randbytes((0, 32, 64, 4096)[a % 4])
                (self.src / k).write_bytes(self.files[k])
            self.check()
            self.save(op, b if op == "jump" else 0)
            return
        self.check()


def events(seed, nights):
    rng = random.Random(seed)
    for day in range(nights):
        writer = rng.choice(["night"] * 6 + ["vanish", "rename", "jump", "old", "restic", "pair"])
        yield ("night" if day == 0 else writer, rng.randrange(1 << 32), rng.choice([-40, 40]))
        if rng.random() < .55:
            fault = rng.choice(["away", "index", "empty-pack", "zero", "flip", "gone", "short", "cut", "full"])
            yield (fault, rng.randrange(1 << 32), rng.randint(1, 4))
        if rng.random() < .12:
            yield ("copy", 0, 0)
        if writer == "night" and rng.random() < .15:
            yield ("empty", 0, 0)
        if day and rng.random() < .7:
            yield ("expire", 0, rng.randint(1, 4))


def way_back(life):
    # A second reader should understand the latest disk after all writers.
    disk = life.repo
    cmd = [life.restic, "--no-cache", "-r", disk]
    subprocess.run([*cmd, "check", "--read-data"], timeout=60, capture_output=True, check=True)
    COUNTS["restic checks"] += 1
    for i, save in life.books[disk].items():
        with tempfile.TemporaryDirectory(dir=life.root) as tmp:
            target = Path(tmp) / "out"
            subprocess.run([*cmd, "restore", i, "--target", target], timeout=60, capture_output=True, check=True)
            files = {str(p.relative_to(target)): p.read_bytes() for p in target.rglob("*") if p.is_file()}
            if files != save.files:
                raise Loss("restic restore mismatch")
            COUNTS["restic restores"] += 1
    audit(life.old, disk, life.books[disk])


def replay(actions, tools, exit_test=False, prefix=None):
    with tempfile.TemporaryDirectory() as tmp:
        life = Life(Path(tmp).resolve(), *tools)
        for action in actions:
            if prefix is not None:
                prefix.append(action)
            life.event(*action)
        if exit_test:
            way_back(life)


def shortest(actions, tools, signature):
    """Exact minimum event count among reproducing subsequences of this trace."""
    for length in range(1, len(actions) + 1):
        for attempt in itertools.combinations(actions, length):
            try:
                replay(attempt, tools, exit_test=signature.startswith("restic restore"))
            except Loss as err:
                if err.args[0] == signature:
                    return attempt
            except (AssertionError, ValueError, OSError):
                pass  # An unsatisfied setup is not a reproducer.


def main(argv):
    start, count, nights = map(int, argv[:3])
    old, exe = [str(Path(p).resolve(strict=True)) for p in argv[3:]]
    restic = os.environ.get("RESTIC_PROGRAM") or shutil.which("restic")
    assert os.geteuid() and restic and os.path.isabs(restic)
    for key in list(os.environ):
        if key.startswith("RESTIC_"):
            del os.environ[key]
    os.environ.update(RESTIC_PASSWORD=PASSWORD, GOMAXPROCS="2", TZ="UTC")
    tools = exe, old, restic
    for seed in range(start, start + count):
        actions = list(events(seed, nights))
        prefix = []
        try:
            replay(actions, tools, exit_test=True, prefix=prefix)
        except Loss as err:
            print("LOSS", seed, err, prefix, flush=True)
            print("minimum", shortest(prefix, tools, err.args[0]), flush=True)
            raise
        print("through", seed, dict(sorted(COUNTS.items())), flush=True)
