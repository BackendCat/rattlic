"""Runs restic and the program, for the scripts beside this file. The program is the last argument of each of them."""

import hashlib
import os
import shutil
import stat
import subprocess
import sys

PROGRAM = sys.argv[-1]
PASSWORD = "right horse"


def restic(folder, *arguments, password=PASSWORD, cwd=None):
    environment = os.environ | {"RESTIC_PASSWORD": password, "RESTIC_REPOSITORY": str(folder)}
    command = ["restic", "--no-cache", *map(str, arguments)]
    return subprocess.run(command, env=environment, cwd=cwd, capture_output=True, text=True, check=True).stdout


def program(*arguments, password=PASSWORD, before=()):
    """`before` is a command that starts the program. A minute is far more than any test needs, so more is a hang."""
    environment = {name: value for name, value in os.environ.items() if not name.startswith("RESTIC_")}
    command = [*before, PROGRAM, *map(str, arguments)]
    return subprocess.run(command, env=environment, input=password.encode(), capture_output=True, timeout=60)


def expect(what, found, wanted):
    if found != wanted:
        sys.exit(f"{what}: wanted {wanted}, found {found}")


def expect_ends_well(what, run, codes):
    """No signal, no panic, and a reason if it failed."""
    if run.returncode not in codes or b"panic" in run.stderr or (run.returncode not in (0, 1) and not run.stderr):
        sys.exit(f"{what}: ended with {run.returncode}\n{run.stdout[-500:]}\n{run.stderr[-500:]}")


def described(name, folder):
    """What is called so in the open folder."""
    status = os.lstat(name, dir_fd=folder)
    mode = stat.S_IMODE(status.st_mode) & 0o777
    if stat.S_ISLNK(status.st_mode):
        return ("link", os.readlink(name, dir_fd=folder), status.st_mtime_ns)
    if stat.S_ISDIR(status.st_mode):
        return ("folder", mode, status.st_mtime_ns)
    if stat.S_ISREG(status.st_mode):
        with open(os.open(name, os.O_RDONLY, dir_fd=folder), "rb") as file:
            return ("file", mode, status.st_mtime_ns, status.st_size, hashlib.file_digest(file, "sha256").hexdigest())
    return ("special",)


def contents(folder):
    """All that lies in the folder, by its path. The path from the top may be longer than the system takes."""
    root = os.fsencode(folder)
    return {
        os.path.join(above[len(root):], b"/" + name if above == root else name): described(name, open_folder)
        for above, folders, files, open_folder in os.fwalk(root) for name in folders + files
    }


def expect_same(what, found, wanted):
    for path in sorted(found.keys() | wanted.keys()):
        expect(f"{what}, {path!r}", found.get(path), wanted.get(path))


def remove(folder):
    """Remove even read-only trees, with one open folder regardless of depth."""
    folder_fd = None
    names = [folder]
    parents = []
    try:
        while names or parents:
            if names:
                name = names.pop()
                try:
                    os.unlink(name, dir_fd=folder_fd)
                except IsADirectoryError:
                    os.chmod(name, 0o700, dir_fd=folder_fd, follow_symlinks=False)
                    below = os.open(name, os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=folder_fd)
                    if folder_fd is not None:
                        os.close(folder_fd)
                    folder_fd = below
                    parents.append((name, names))
                    names = os.listdir(folder_fd)
            else:
                name, names = parents.pop()
                above = os.open("..", os.O_DIRECTORY, dir_fd=folder_fd) if parents else None
                os.close(folder_fd)
                folder_fd = above
                os.rmdir(name, dir_fd=folder_fd)
    finally:
        if folder_fd is not None:
            os.close(folder_fd)


def listed(run):
    """What `list` printed: each path as a shell takes it, with its kind, size and time."""
    lines = [line.split(None, 3) for line in run.stdout.splitlines() if not line.startswith((b"fault: ", b"not finished: "))]
    script = b"printf '%s\\0' " + b" ".join(path for *_, path in lines) + b"\n"
    shells = [["bash", "-s"]] + [["zsh", "-fs"]] * bool(shutil.which("zsh"))
    paths, *others = [subprocess.run(shell, input=script, capture_output=True, check=True).stdout.split(b"\0")[:-1] for shell in shells]
    expect("each line has one path", len(paths), len(lines))
    expect("another shell takes the same paths", others, [paths] * len(others))
    return [(path, *(word.decode() for word in words)) for path, (*words, _) in zip(paths, lines)]
