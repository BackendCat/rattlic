"""Repositories where a file can't get a name only if it is free: on NFS, NTFS by `ntfs-3g`, and a mount of `rclone`.

Usage: tests/mounts.py PROGRAM. With `ntfs-3g` and `unshare`, it also mounts an image of 40 MB.
"""

import errno
import pathlib
import random
import shutil
import subprocess
import sys
import tempfile

from helpers import PASSWORD, PROGRAM, expect, program, remove, restic
from watched import watched

FSYNC, MKDIRAT, RENAMEAT2 = 74, 258, 316
# A shell command that mounts the image, does the same as on any other mount, and removes the mount with its name space.
IN_IMAGE = ('mkntfs -q -F "$1" > /dev/null 2>&1 && ntfs-3g -o "$5" "$1" "$2" > /dev/null 2>&1 && python3 "$3" --at "$2" "$5" "$4"; '
            'status=$?; umount "$2"; exit $status')
# As `ntfs-3g` mounts it by default it keeps no permissions, and with the option it does.
OPEN, KEEPING = "rw", "permissions"
OPEN_DISK = b"This disk keeps no permissions: everybody who can open it can read the restored files."


def refusing(number):
    def run(*arguments, meanwhile=lambda: None):
        def refuse(*_):
            meanwhile()
            return number
        return watched([PROGRAM, *arguments], RENAMEAT2, refuse, PASSWORD.encode())
    return run


def check_all(what, run, folder, is_open=False):
    """Makes a repository in this folder, backs up twice, and restores. On an open disk the restore says so."""
    source, repository, restored = folder / "source", folder / "repository", folder / "restored"
    source.mkdir()
    for i in range(3):
        (source / f"file {i}").write_bytes(random.randbytes(1000))
    for arguments in (("init", repository), ("backup", repository, source), ("backup", repository, source), ("check", "--read-data", repository)):
        done = run(*arguments)
        expect(f"{what}: {arguments[0]}", (done.returncode, done.stderr), (0, b""))
    restic(repository, "backup", source)
    restic(repository, "check", "--read-data")
    done = run("restore", "--path", source, repository, "latest", restored)
    expect(f"{what}: restore", (done.returncode, done.stderr, done.stdout.count(OPEN_DISK)), (int(is_open), b"", int(is_open)))
    for i in range(3):
        expect(f"{what}: file {i}", (restored / "source" / f"file {i}").read_bytes(), (source / f"file {i}").read_bytes())
    return repository


def check_failing_init(parent):
    """Whatever fails, there is a whole repository afterwards, or what was there before."""
    tries = 0
    for number, places in ((MKDIRAT, (0, 1, 3, 5, 6, 200)), (FSYNC, range(6)), (RENAMEAT2, range(2))):
        for is_there in (False, True):
            for place in places:
                folder, count = parent / "made", 0
                if is_there:
                    (folder / "lost+found").mkdir(parents=True)

                def fail(*_):
                    nonlocal count
                    count += 1
                    return errno.EIO if count == place + 1 else None
                run = watched([PROGRAM, "init", folder], number, fail, PASSWORD.encode())
                expect(f"whether init fails at call {number}, {place}", run.returncode, 2)
                if (folder / "config").exists():
                    restic(folder, "check")
                else:
                    left = [path.name for path in folder.iterdir()] if folder.exists() else None
                    expect(f"what init leaves at call {number}, {place}", left, ["lost+found"] if is_there else None)
                    again = program("init", folder)
                    expect("init again", (again.returncode, again.stderr), (0, b""))
                remove(folder)
                tries += 1
    print(f"init fails {tries} times: it leaves nothing, or a whole repository, and a disk's `lost+found` is no hindrance")


if len(sys.argv) > 3:
    check_all("on the mount", program, pathlib.Path(sys.argv[2]), is_open=sys.argv[3] == OPEN)
    sys.exit()

with tempfile.TemporaryDirectory() as parent:
    parent = pathlib.Path(parent)
    for number in (errno.EINVAL, errno.ENOSYS):
        folder = parent / errno.errorcode[number]
        folder.mkdir()
        repository = check_all(folder.name, refusing(number), folder)
        taken = folder / "taken"
        run = refusing(number)("restore", "--path", folder / "source", repository, "latest", taken, meanwhile=lambda: taken.exists() or taken.mkdir())
        expect("a target that somebody else makes meanwhile", (run.returncode, list(taken.iterdir())), (2, []))
    print("where a rename can't refuse a name that is taken, all commands work, and look themselves")

    check_failing_init(parent)

    if all(map(shutil.which, ("ntfs-3g", "mkntfs", "unshare"))):
        image, mount = parent / "image", parent / "mount"
        image.touch()
        subprocess.run(["truncate", "-s", "40M", image], check=True)
        mount.mkdir()
        # Ubuntu's `ntfs-3g` sets its groups, which needs more ids than the one that every user can map.
        more_ids = ["unshare", "--mount", "--map-root-user", "--map-auto"]
        unshare = more_ids if subprocess.run([*more_ids, "true"], capture_output=True).returncode == 0 else ["unshare", "-Urm"]
        for options in (OPEN, KEEPING):
            run = subprocess.run([*unshare, "sh", "-c", IN_IMAGE, "sh", image, mount, __file__, PROGRAM, options],
                                 capture_output=True)
            expect(f"on NTFS, {options}", (run.returncode, run.stderr), (0, b""))
        print("a repository on NTFS works, restic reads it, and a restore onto NTFS says when it is open to everybody")
    else:
        print("not tried on NTFS: `ntfs-3g`, `mkntfs` or `unshare` is missing")
