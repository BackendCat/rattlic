"""Random nights in one group. Usage: python3 tests/histories.py SEED COUNT PROGRAM"""

import os
from pathlib import Path
import random
import shlex
import shutil
import subprocess
import sys
import tempfile

from forge import Forged
from helpers import PASSWORD, PROGRAM, expect, program
from watched import watched_calls

OLD = os.environ.get("RATTLIC_0_4")
POLL, NANOSLEEP, FSYNC, SYNCFS = 7, 35, 74, 306


def write(*args, binary=PROGRAM):
    # As in years.py, skip the waits for competing writers and the disk flushes.
    def quick(number, pid, fd, events, timeout, *_):
        if number != POLL or 0 < timeout <= 50:
            return 0

    return watched_calls([binary, *map(str, args)], [POLL, NANOSLEEP, FSYNC, SYNCFS], quick, PASSWORD.encode())


def read(repo, name):
    listing = program("list", repo, "latest")
    expect("list", listing.returncode, 0)
    expect("latest", name.startswith(listing.stderr.split()[1].decode()), True)
    paths = {Path(shlex.split(line)[-1]) for line in listing.stdout.decode().splitlines()}
    files = {Path(shlex.split(line)[-1]) for line in listing.stdout.decode().splitlines() if line.startswith("file ")}
    return paths, files, b"[incomplete]" in listing.stderr


class Model:
    """Track each saved path until deletion or a completed approval.
    Keep the evidence for losing the last copy separately, across forgets.
    """

    def __init__(self):
        self.live = {}
        self.files = {}
        self.last = {}
        self.warned = set()
        self.allowed = set()
        self.marked = []
        self.checked = set()

    def backup(self, night, repo, writer, lines, missing, empty, deleted, accept):
        name, = {p.name for p in (repo / "snapshots").iterdir()} - {key for key, _ in self.live.values()}
        paths, self.files[night], marked = read(repo, name)
        self.allowed.update(deleted)
        for item in deleted:
            self.last.pop(item, None)
        if writer == "new":
            if accept and accept not in self.checked:
                expect("no review of these gaps", b"nothing was accepted" in lines, True)
                accept = None
            self.checked.add(night)
            # Each disk holds one file. The other gaps are unreadable files or folders.
            gaps, approved = {}, set()
            for path in missing | empty:
                item = path / "file" if path in empty else path
                if item not in self.last:
                    if path in missing and not accept and all(n in self.marked for n in self.live):
                        gaps[path] = None
                    continue
                previous = self.last[item]
                if accept and accept >= previous and item not in self.live[accept][1]:
                    approved.add(item)
                    continue
                gaps[path] = self.live[previous][0]

            told, absent = {}, set()
            for line in lines.decode().splitlines():
                if line.startswith("incomplete: "):
                    words = shlex.split(line)
                    told[Path(words[1])] = None if "no earlier unmarked snapshot" in line else words[-1]
                if line.startswith("missing: "):
                    absent.add(Path(shlex.split(line)[1].removesuffix(":")))
            expect("missing", absent, missing)
            expect("incomplete and where to restore", told, gaps)
            expect("stored mark", marked, bool(gaps))
            for item, previous in self.last.items():
                if item in self.warned and accept and accept >= previous and item not in self.live[accept][1]:
                    self.allowed.add(item)
                if any(p == item or p in item.parents for p in absent | told.keys()):
                    self.warned.add(item)
            if not marked:
                for item in approved:
                    del self.last[item]

        if marked:
            self.marked.append(night)
        self.live[night] = name, paths
        self.last.update(dict.fromkeys(paths, night))
        self.warned.difference_update(paths)
        self.allowed.difference_update(paths)

    def forget(self, repo, keep):
        trial = program("forget", "--dry-run", "--keep-last", keep, repo)
        run = write("forget", "--keep-last", keep, repo)
        expect(f"forget: {run.stderr}", run.returncode in (0, 1), True)
        left = {p.name for p in (repo / "snapshots").iterdir()}
        before = set().union(*(paths for _, paths in self.live.values()))
        for night, (name, _) in self.live.items():
            if name not in left:
                later = [n for n, (key, _) in self.live.items() if n > night and key in left and n not in self.marked]
                expect(f"night {night} needs {keep} later copies, got {later}", len(later) >= keep, True)
        latest = {path: name for night, (name, _) in self.live.items() for path in self.files[night]}
        self.live = {n: pair for n, pair in self.live.items() if pair[0] in left}
        remains = set().union(*(self.files[n] for n in self.live))
        lost = sorted(latest.keys() - remains)
        expect("preview status", trial.returncode, run.returncode)
        for result, wanted in [(trial, lost), (run, lost[:5])]:
            lines = result.stdout.decode().splitlines()
            counts = [int(line.split()[1]) for line in lines if line.startswith("disappearing: ")]
            expect("disappearing paths", counts, [len(lost)])
            copies = [shlex.split(line)[4:] for line in lines if line.startswith("last in this group: ")]
            expect("exact names", [Path(path) for _, path in copies], wanted)
            for key, path in copies:
                expect("newest removed copy", latest[Path(path)].startswith(key) and len(key) >= 8, True)
        after = set().union(*(paths for _, paths in self.live.values()))
        expect("lost without deletion or warning and approval", before - after - self.allowed, set())


def history(root, rng, count, mounts, nights):
    repo, home, a, b = (root / name for name in ("repo", "home", "a", "b"))
    album, mount = home / "album", home / "usb"
    for folder in (home, a, b, album, mount):
        folder.mkdir()
    Forged(repo, PASSWORD)
    for i in range(8):
        (home / str(i)).write_text(str(i))
    (album / "photo").write_text("photo")
    files = [home / "7"]
    model = Model()
    pending = None
    for day in range(1, count + 1):
        actions, deleted, empty = [], set(), set()
        for disk in ([a, b, mount] if mounts else [a, b]):
            if rng.randrange(2):
                if disk == mount:
                    subprocess.run(["mount", "-t", "tmpfs", "none", disk], check=True)
                (disk / "file").write_text(disk.name)
                actions.append(disk.name)
            else:
                (disk / "file").unlink(missing_ok=True)
                empty.add(disk)
        if rng.randrange(3) == 0:
            new = home / f"f{day}"
            new.write_text(new.name)
            files.append(new)
            actions.append("+" + new.name)
        if files and rng.randrange(4) == 0:
            file = rng.choice(files)
            file.unlink()
            files.remove(file)
            deleted.add(file)
            actions.append("-" + file.name)
        missing = {p for p in [album, *files] if rng.randrange(4) == 0}
        for path in sorted(missing):
            path.chmod(0)
            actions.append("!" + path.name)

        writer = rng.choice(["new"] * 8 + ["restic"] + (["old"] if OLD else []))
        accept = None
        if writer == "new" and model.live:
            marked = [n for n in model.marked if n in model.live]
            choices = rng.choice([[], [], marked[-1:], list(model.live)[:-1], list(model.live)])
            if choices:
                accept = rng.choice(choices)
                actions.append(f"accept={accept}")
        keep = rng.randint(1, 4) if rng.randrange(2) else None
        # Defer cleanup until this version has checked the group, even after restic status 0.
        if writer != "new":
            pending, keep = keep or pending, None
        elif pending:
            keep, pending = keep or pending, None
        nights.append(f"{day} {writer} {' '.join(actions)}" + (f" keep={keep}" if keep else ""))
        try:
            if writer == "restic":
                env = os.environ | {"RESTIC_PASSWORD": PASSWORD}
                run = subprocess.run(["restic", "--no-cache", "-r", repo, "backup", home, a, b], env=env, capture_output=True, timeout=60)
                expect(f"restic: {run.stderr}", run.returncode in (0, 3), True)
            else:
                options = ["--accept-missing", model.live[accept][0]] if accept else []
                run = write("backup", *options, repo, home, a, b, binary=OLD if writer == "old" else PROGRAM)
                expect(f"backup: {run.stderr}", run.returncode in (0, 1), True)
            model.backup(day, repo, writer, run.stdout, missing, empty, deleted, accept)
            if keep:
                model.forget(repo, keep)
        finally:
            for path in missing:
                path.chmod(0o700)
            if mounts and mount not in empty:
                subprocess.run(["umount", mount], check=True)


def main():
    seed, count = map(int, sys.argv[1:3])
    # Root in a private namespace can mount, but must still get permission errors.
    prefix = ["unshare", "-Urm", "setpriv", "--bounding-set=-dac_override,-dac_read_search"]
    mounts = sys.argv[3] == "--mounts"
    if not mounts and all(map(shutil.which, ("unshare", "setpriv", "mount", "umount"))):
        if subprocess.run([*prefix, "true"], capture_output=True).returncode == 0:
            os.execvp(prefix[0], [*prefix, sys.executable, __file__, *sys.argv[1:3], "--mounts", PROGRAM])
    for i in range(count):
        nights = []
        try:
            with tempfile.TemporaryDirectory() as directory:
                history(Path(directory), random.Random(seed + i), 6 + i % 9, mounts, nights)
        except (Exception, SystemExit):
            print(f"seed {seed + i}, history {i + 1} of {count}, mounts={mounts}, old={bool(OLD)}", *nights, sep="\n", file=sys.stderr)
            raise
    print(f"{count} histories from seed {seed}, mounts={mounts}, old={bool(OLD)}")


if __name__ == "__main__":
    main()
