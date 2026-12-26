"""Two years with one backup disk. Run as an ordinary user: python3 tests/years.py PROGRAM.

Or run python3 tests/years.py --lives SEED COUNT NIGHTS OLD PROGRAM.
Set RESTIC_PROGRAM to an absolute path for a restic outside PATH.
The original two-year run below uses the real nightly script and a private repository with the usual fast test key.
Linux x86-64. Like interrupted.py this needs seccomp user notifications.
Only --lives competes with another writer. Short waits and disk flushes are simulated.
For torn writes and reordered changes also run tests/cuts.py PROGRAM.
"""

import collections
import datetime
import errno
import json
import os
from pathlib import Path
import random
import shutil
import signal
import subprocess
import sys
import tempfile

from forge import Forged, name_of, seal, unseal, write_named
from helpers import PASSWORD, PROGRAM, expect
from watched import watched, watched_calls

READ, WRITE, POLL, NANOSLEEP, FSYNC, SYNCFS = 0, 1, 7, 35, 74, 306
SCRIPT = Path(__file__).resolve().parents[1] / "docs/nightly.sh"
SEED = 2612
NIGHTS = 730
# Only these nights need a quiet source. Most backups race a live writer.
QUIET = {*range(1, 6), 45, 70, 90, 91, 122, 127, *range(130, 140), 140, 158, 159, 175, 215,
         255, 285, 315, 345, 359, 371, 399, 400, 479, 480, 510, 730}


class Reader:
    """I look at three lines of a failure. After 14 nights the same news is old.
    Counts, dates and random ids changing do not make a message new. A file or folder of mine that it did not name before does.
    """

    def __init__(self):
        self.streak = collections.Counter()
        self.tuned_out = collections.Counter()

    def see(self, status, lines):
        messages = set()
        for line in lines[-3:] if status else []:
            if line.startswith(("missing:", "incomplete:", "kept:")):
                for name in ("busy", "week", "only-on-90", "forever", "late", "drafts", "letters", "older"):
                    if "/" + name in line:
                        messages.add(name)
        self.streak = collections.Counter({m: self.streak[m] + 1 for m in messages})
        heard = {m for m in messages if self.streak[m] <= 14}
        self.tuned_out.update(messages - heard)
        return heard


def files(folder, skip=()):
    """Read even the file whose absolute name is too long for a single open."""
    found = {}
    for path, _, names, fd in os.fwalk(folder):
        for name in names:
            if name in skip:
                continue
            with open(os.open(name, os.O_RDONLY, dir_fd=fd), "rb") as f:
                found[Path(path, name).relative_to(folder)] = f.read()
    return found


def deep_file(folder):
    fd = os.open(folder, os.O_DIRECTORY)
    try:
        for _ in range(21):
            name = "a" * 200
            os.mkdir(name, dir_fd=fd)
            child = os.open(name, os.O_DIRECTORY, dir_fd=fd)
            os.close(fd)
            fd = child
        with open(os.open("letter", os.O_CREAT | os.O_WRONLY, 0o600, dir_fd=fd), "wb") as f:
            f.write(b"keep me")
    finally:
        os.close(fd)


def check_lost_snapshots(root):
    repo, source = root / "backup disk", root / "my files"
    Forged(repo, PASSWORD)
    source.mkdir()
    letter = source / "letter"
    letter.write_bytes(b"old")
    backup = [PROGRAM, "backup", repo, source]

    def night():
        command = 'rattlic() { "${BIN:?}" "$@"; }; . "$SCRIPT"'
        return subprocess.run(["sh", "-c", command, "nightly.sh", root / "my notes", repo, source],
                              capture_output=True, env=os.environ | {"BIN": str(Path(PROGRAM).resolve()),
                                                                     "SCRIPT": str(SCRIPT)}, timeout=30)

    def cut(pid, fd, *_):
        if fd > 2 and os.readlink(f"/proc/{pid}/fd/{fd}").startswith(str(repo / "index") + "/"):
            os.kill(pid, signal.SIGKILL)

    expect("cut before the first snapshot", watched(backup, WRITE, cut).returncode, -signal.SIGKILL)
    expect("packs left by the cut", any((repo / "data").glob("*/*")), True)
    expect("no finished snapshot", night().returncode, 2)
    subprocess.run(backup, check=True, capture_output=True, timeout=30)
    night().check_returncode()
    snapshots = list((repo / "snapshots").iterdir())
    expect("manual retry and ordinary night", len(snapshots), 2)
    for path in snapshots:
        path.unlink()
    letter.write_bytes(b"new")
    before = files(repo)
    run = night()
    expect("lost snapshots", run.returncode, 2)
    expect("how to recover", b"restic recover" in run.stdout and b"rattlic backup" in run.stdout, True)
    expect("no backup or removal", files(repo) == before, True)


class TwoYears:
    def __init__(self, root):
        self.root = root
        self.repo = root / "disk"
        self.snapshots = self.repo / "snapshots"
        Forged(self.repo, PASSWORD)
        self.home, self.work = root / "home", root / "other folder"
        self.paths = [self.home]
        self.work.mkdir()
        self.photos = self.home / "photos"
        self.photos.mkdir(parents=True)
        self.rng = random.Random(SEED)
        self.make_files(self.photos, 8, 1024)
        self.make_files(self.home / "drafts", 24, 1024)
        self.busy = self.home / "busy"
        for name in ("week", "forever", "late"):
            (self.home / name).write_bytes(self.rng.randbytes(128))
        self.reader = Reader()
        self.recent = collections.defaultdict(lambda: collections.deque(maxlen=30))
        self.restores = 0
        self.failures = {}
        self.ids, self.expected = {}, {}
        self.changed = self.interrupted = False
        self.day = 0

    def make_files(self, folder, count, size):
        folder.mkdir(exist_ok=True)
        for i in range(count):
            (folder / str(i)).write_bytes(self.rng.randbytes(size))

    def require(self, ok, what):
        if not ok:
            self.failures.setdefault(what, self.day)

    def names(self):
        return set(os.listdir(self.snapshots)) if self.snapshots.exists() else set()

    def call(self, command, night=False):
        def step(number, pid, fd, _, timeout, *rest):
            if number == POLL:
                # No need to wait for a background thread to notice the end.
                return 0 if 0 < timeout <= 50 else None
            if number in (FSYNC, SYNCFS, NANOSLEEP):
                return 0
            if fd <= 2:
                return
            if number == READ and not self.changed:
                if os.readlink(f"/proc/{pid}/fd/{fd}") == str(self.busy):
                    with self.busy.open("ab") as f:
                        f.write(b"!")
                    self.changed = True
            if number == WRITE and not self.interrupted:
                if os.readlink(f"/proc/{pid}/fd/{fd}").startswith(str(self.repo / "data") + "/"):
                    self.interrupted = True
                    if self.day == 360:
                        return errno.ENOSPC
                    os.kill(pid, signal.SIGKILL)

        numbers = [POLL, NANOSLEEP, FSYNC, SYNCFS]
        if night and self.day in (360, 370):
            numbers.append(WRITE)
        elif night and self.day not in QUIET:
            numbers.append(READ)
        return watched_calls(command, numbers, step)

    def program(self, *args):
        return self.call([PROGRAM, *args])

    def restore(self, day):
        """Compare bytes and names, including everything not affected by a gap."""
        if day not in self.ids:
            self.require(False, f"night {day} has no copy to restore")
            return
        self.restores += 1
        target = self.root / "restore"
        run = self.program("restore", self.repo, self.ids[day], "--path", self.root, target)
        if not target.exists():
            self.require(False, f"cannot get night {day} back")
        else:
            got = {self.root.parent.relative_to("/") / name: value for name, value in files(target).items()}
            if day not in QUIET:
                got.pop(self.busy.relative_to("/"), None)
            self.require(got == self.expected[day], f"wrong files or bytes from night {day}")
            self.require(run.returncode in (0, 1), f"restore of night {day} failed")
        for folder in (target, self.root / "restore.incomplete"):
            if folder.exists():
                shutil.rmtree(folder)

    def redated(self, name, when, aliases=None):
        """Shift only the test disk's time, without touching the computer's clock."""
        old = self.snapshots / name
        value = json.loads(unseal(old.read_bytes()))
        value["time"] = when.isoformat()
        # If the program recorded a parent, preserve the same link when
        # moving the whole test disk back to the correct time.
        if aliases and value.get("parent") in aliases:
            value["parent"] = name_of(aliases[value["parent"]])
        new = write_named(self.snapshots, seal(json.dumps(value).encode()))
        old.unlink()
        return new

    def nights_of_0_4(self):
        """What 60 nights of 0.4 left. It wrote no tag and no version of its own. `older` can't be read since the sixth, so each night
        had status 1, and then its page said not to run `forget`.
        """
        (self.home / "older").write_bytes(self.rng.randbytes(128))
        for night in range(60):
            if night == 5:
                (self.home / "older").chmod(0)
            (self.home / "diary").write_bytes(self.rng.randbytes(128))
            before = self.names()
            self.program("backup", self.repo, *self.paths)
            new, = self.names() - before
            value = json.loads(unseal((self.snapshots / new).read_bytes())) | {"program_version": "rattlic"}
            value.pop("tags", None)
            (self.snapshots / new).unlink()
            write_named(self.snapshots, seal(json.dumps(value).encode()))
        self.left = self.names()

    def change(self):
        day = self.day
        if day == 2:
            (self.home / "older").chmod(0o600)
        if day == 60:
            self.repo.rename(self.root / "away")
        if day == 70:
            (self.root / "away").rename(self.repo)
        if day == 90:
            (self.home / "only-on-90").write_bytes(self.rng.randbytes(128))
            # Seen from a slow clock, the previous snapshots lie in the future.
            self.shift = {}
            for name in self.names():
                raw = (self.snapshots / name).read_bytes()
                stamp = datetime.datetime.fromisoformat(json.loads(unseal(raw))["time"])
                self.shift[self.redated(name, stamp + datetime.timedelta(days=365))] = raw
        if day == 91:
            (self.home / "only-on-90").chmod(0)
            for name, raw in self.shift.items():
                old = self.snapshots / name
                if old.exists():
                    write_named(self.snapshots, raw)
                    old.unlink()
                else:
                    self.require(False, "a future copy was removed")
        if day == 130:
            self.home.rename(self.root / "unmounted")
            self.home.mkdir()
        if day == 140:
            self.home.rmdir()
            (self.root / "unmounted").rename(self.home)
        if day == 170:
            (self.home / "only-on-90").chmod(0o600)
        if day == 175:
            self.paths.append(self.work)
        if day == 215:
            for i in range(4):
                (self.photos / str(i)).rename(self.work / str(i))
        if day == 255:
            shutil.rmtree(self.home / "drafts")  # on purpose
        if day == 290:
            self.make_files(self.home / "letters", 24, 1024)
        if day == 315:
            shutil.rmtree(self.home / "letters")  # by mistake
        if day == 400:
            self.repo.rename(self.root / "original")
            shutil.copytree(self.root / "original", self.repo)
        if day == 420:
            deep_file(self.work)
        if day == 425:
            shutil.rmtree(self.work / ("a" * 200))
        if 130 <= day < 140:
            return
        (self.home / "diary").write_bytes(self.rng.randbytes(128))
        (self.work / "notes").write_bytes(self.rng.randbytes(64))
        self.busy.write_text(str(day))
        for name, start, end in [("week", 28, 35), ("forever", 480, 731), ("late", 550, 557)]:
            if day in (start, end):
                (self.home / name).chmod(0 if day == start else 0o600)

    def nightly(self):
        # Run the actual shell script. Record each status without parsing any
        # command's prose. A file also avoids filling watched_calls' small pipe.
        output = self.root / "output"
        trace = self.root / "status"
        trace.write_text("")
        command = """
            exec >"$OUT" 2>&1
            rattlic() {
                rc=0
                "$BIN" "$@" || rc=$?
                echo "$1 $rc" >>"$TRACE"
                return "$rc"
            }
            . "$SCRIPT"
        """
        os.environ.update(BIN=str(Path(PROGRAM).resolve()), SCRIPT=str(SCRIPT), OUT=str(output), TRACE=str(trace))
        self.changed = self.interrupted = False
        run = self.call(["sh", "-c", command, "nightly.sh", self.root / "notes", self.repo, *self.paths], night=True)
        lines = output.read_text().splitlines()
        codes = {name: int(rc) for name, rc in (line.split() for line in trace.read_text().splitlines())}
        if "backup" not in codes:
            raise RuntimeError((run, lines[-3:]))
        self.require(run.returncode == max(codes.values()), "script lost the worst status")
        heard = self.reader.see(run.returncode, lines)
        return codes, heard

    def check_history(self, after):
        """Keep each night until 30 more usable ones in its group. Decide from
        the events in the house, independently of what the program called good.
        """
        day = self.day
        gap = day == 1 or 28 <= day < 35 or 91 <= day <= 122 or 130 <= day < 140 or day >= 480
        if day not in (158, 160):
            group = self.recent[tuple(self.paths)]
            # Marked nights have the same deadline as the usable one before them.
            if not gap or not group:
                group.append(set())
            group[-1].add(self.ids[day])
        if day == 90:  # The other snapshots temporarily have different ids.
            return
        for group in self.recent.values():
            self.require(set().union(*group) <= after, "a copy disappeared before 30 usable nights")
        if day >= 158:
            self.require(self.ids.get(158) in after, "the future copy disappeared")

    def play(self):
        self.nights_of_0_4()
        for self.day in range(1, NIGHTS + 1):
            day = self.day
            self.change()
            before = self.names()
            if day == 491:
                # A hand backup has no rattlic mark. It misses the same
                # unreadable file. That must not make the gap disappear.
                run = subprocess.run([RESTIC, "--no-cache", "-r", self.repo, "backup", *self.paths],
                                     capture_output=True, timeout=30)
                if run.returncode != 3:
                    raise RuntimeError(run)
                self.manual, = self.names() - before
                before.add(self.manual)
                self.recent[tuple(self.paths)].append({self.manual})
            codes, heard = self.nightly()
            status = codes["backup"]
            after = self.names()
            if 60 <= day < 70 or day in (360, 370):
                self.require(status == (10 if day < 70 else 2 if day == 360 else 137),
                             "missing disk, full disk or killed backup went unnoticed")
                self.require(before == after and len(codes) == 1, "maintenance after a failed backup")
                if day >= 360:
                    self.require(self.interrupted, "disk error or kill did not run")
                    self.restore(day - 1)
                continue

            self.require(status in (0, 1), "backup did not resume")
            if day % 7 == 0:
                # My second line in the scheduler. Reading all of a large disk takes hours, so not each night.
                self.require(self.program("check", "--read-data", self.repo).returncode == 0, "stored data failed the check")
            self.require(codes.get("forget") in (0, 1) and codes.get("prune") in (0, 1),
                         "cleanup stopped on a busy night")
            if day not in QUIET:
                self.require(self.changed and status == 1, "a changing file went unnoticed")
            alerts = {1: "older", 6: "busy", 28: "week", 91: "only-on-90", 480: "forever", 550: "late"}
            if day in alerts:
                name = alerts[day]
                self.require(name in heard, f"new problem with {name} buried in the output")
            if day in (90, 159):
                self.require(status == 1, "no warning when the clock went back")
            if 130 <= day < 140 or day >= 480:
                self.require(status == 1, "no warning for an empty source or a lost file")
            new = after - before
            if len(new) != 1:
                self.require(False, "tonight's copy did not survive the night")
                continue
            self.ids[day], = new
            if day in (90, 158, 160):
                # On return to the right time only the odd night has a wrong date.
                now = datetime.datetime.now(datetime.UTC)
                delta = datetime.timedelta(days=365 if day == 158 else -365)
                self.ids[day] = self.redated(self.ids[day], now + delta, self.shift if day == 90 else None)
                after = self.names()

            self.check_history(after)
            if day <= 2:
                self.require(self.left <= after if day == 1 else len(after) == 31,
                             "the first night removed what 0.4 left, or the second did not go on")
            if (day % 7 == 1 or day in (27, 29, 59, 70, 90, 129, 140, 158, 159, 161, 174, 175, 214, 215,
                                        254, 314, 359, 369, 371, 399, 400, 420, 479, 480, 726)):
                skip = {p.name for p in self.home.iterdir() if not os.access(p, os.R_OK)}
                if day not in QUIET:
                    skip.add("busy")
                self.expected[day] = {path.relative_to("/") / name: data for path in self.paths
                                      for name, data in files(path, skip).items()}
            if day - 4 in self.expected:
                self.restore(day - 4)
            if day in (70, 121, 140, 215, 400, 730):
                self.restore({70: 59, 121: 90, 140: 129, 215: 174, 400: 399, 730: 479}[day])
            if day == 495:
                self.require(self.manual in after, "the manual restic backup disappeared")
            if day == 50:
                self.require(self.ids.get(14) in after, "a week of gaps displaced readable nights")
            if day == 122:
                # I rescued night 90 and accept this gap. Five more nights
                # must count normally even though the file is still unreadable.
                accepted = self.program("backup", "--accept-missing", self.ids[122], self.repo, *self.paths)
                added = self.names() - after
                if len(added) == 1:
                    self.recent[tuple(self.paths)].append(added)
                self.require(accepted.returncode in (0, 1) and len(added) == 1,
                             "could not accept a known gap")
            if day == 127:
                # 50..59 and 70..89 were the last thirty before the clock
                # fault. Accepting on 122 and five nights replace six of them.
                self.require(self.ids.get(55) not in after and self.ids.get(56) in after,
                             "five nights after acceptance did not replace five older copies")
            if day == 164:
                # Two clock faults. Only the intermediate 160 may go early.
                print("Backdated 160 after future 158 still present:", self.ids.get(160) in after)
                self.require(set().union(*self.recent[tuple(self.paths)]) <= after,
                             "the two clock errors cost another recent copy")
            if day == 174:
                self.require(self.ids.get(127) not in after and len(after) <= 33,
                             "acceptance did not restart expiry")
            if day == 155:
                self.require(self.ids.get(120) in after, "empty mount nights displaced real files")
            if day in (250, 479):
                self.require(len(after) <= 65, "ordinary busy nights or moving photos blocked expiry")
            if day in (285, 345):
                self.require(codes.get("forget") == 1 and {285: "drafts", 345: "letters"}[day] in heard,
                             "no visible warning when the last copies of a folder would go")
                self.restore(day - 31)
            if day == 286:
                # I reviewed the intended deletion. Name only expired copies
                # of the old drafts in this group, never those still in the 30.
                old = [v for k, v in self.ids.items() if 175 <= k < 255 and v in after]
                if old:
                    self.program("forget", self.repo, *old).check_returncode()
            if day == 346:
                # Get the accidental deletion back from the backup itself.
                target = self.root / "rescue"
                if self.ids.get(314) in after:
                    self.program("restore", self.repo, self.ids[314], "--path", self.home, target).check_returncode()
                    shutil.copytree(target / self.home.name / "letters", self.home / "letters")
            if day >= 480:
                self.require(self.ids.get(479) in after, "last readable copy lost during permanent failure")
            if day in (45, 90, 155, 250, 285, 345, 479, 510, 730):
                size = sum(p.stat().st_size for p in (self.repo / "data").glob("*/*"))
                print(f"night {day}: {len(after)} snapshots, {size} bytes in packs, "
                      f"{codes}, noticed {sorted(heard)}", flush=True)

        print("Restores attempted:", self.restores)
        print("Warnings ignored after 14 nights:", dict(self.reader.tuned_out))
        if self.failures:
            for what, day in self.failures.items():
                print(f"night {day}: {what}")
            raise SystemExit(1)


if __name__ == "__main__":
    if len(sys.argv) == 7 and sys.argv[1] == "--lives":
        import lives
        sys.exit(lives.main(sys.argv[2:]))
    if len(sys.argv) != 2:
        raise SystemExit("usage: python3 tests/years.py PROGRAM")
    if os.geteuid() == 0:
        raise SystemExit("Run without root so that unreadable files are unreadable.")
    RESTIC = os.environ.get("RESTIC_PROGRAM") or shutil.which("restic")
    for variable in list(os.environ):
        if variable.startswith("RESTIC_"):
            del os.environ[variable]
    os.environ.update(RESTIC_PASSWORD=PASSWORD, TZ="UTC", GOMAXPROCS="2")
    with tempfile.TemporaryDirectory() as folder:
        check_lost_snapshots(Path(folder).resolve())
    with tempfile.TemporaryDirectory() as folder:
        TwoYears(Path(folder).resolve()).play()
