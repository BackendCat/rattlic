"""What restic's other commands do with a repository that this program writes into, and what a backup keeps of a file besides its
bytes. It needs restic, and `unshare` for a mount.

Usage: tests/commands.py PROGRAM
"""

import json
import os
import pathlib
import random
import shutil
import struct
import subprocess
import tempfile

from helpers import PASSWORD, PROGRAM, expect, program, restic

SECOND = "another password"
ACCESS, DEFAULT = "system.posix_acl_access", "system.posix_acl_default"
# Mounts a file system in the source, and saves it with both programs.
WITH_MOUNT = """mount -t tmpfs -o size=1m none "$1/mount" && echo a > "$1/mount/a" && mount --rbind /proc "$1/system" || exit 9
"$2" backup "$3" "$1" && umount -l "$1/system" && restic -q -r "$3" backup --force "$1" """


def access_list(user, rights):
    """As the kernel gives it: the owner, one other user, the group, the mask and all others."""
    entries = [(0x01, 6, 0xFFFFFFFF), (0x02, rights, user), (0x04, 4, 0xFFFFFFFF), (0x10, 6, 0xFFFFFFFF), (0x20, 0, 0xFFFFFFFF)]
    return struct.pack("<I", 2) + b"".join(struct.pack("<HHI", *entry) for entry in entries)


def snapshots(repository):
    return json.loads(restic(repository, "snapshots", "--json"))


def nodes(repository, name, folder):
    return json.loads(restic(repository, "cat", "tree", f"{name}:{folder}"))["nodes"]


def back_up(repository, source, password=PASSWORD):
    run = program("backup", repository, source, password=password)
    expect("a backup", (run.returncode, run.stderr), (0, b""))


def expect_same_listing(what, repository, source):
    ours, theirs = (nodes(repository, it["id"], source) for it in snapshots(repository)[-2:])
    # A filesystem may list attributes in either order.
    for listing in (ours, theirs):
        for entry in listing:
            entry.get("extended_attributes", []).sort(key=lambda a: a["name"])
    expect(what, ours, theirs)


def expect_sound(what, repository):
    restic(repository, "check", "--read-data")
    run = program("check", "--read-data", repository)
    expect(f"our check after {what}", (run.returncode, run.stdout.splitlines()[-1]), (0, b"no faults"))


def check_marks(parent):
    repository, source, restored = parent / "marks", parent / "with marks", parent / "restored"
    expect("init", program("init", repository).returncode, 0)
    (source / "folder").mkdir(parents=True)
    (source / "file").write_bytes(b"file")
    marks = [("folder", "user.note", b"\0of a folder"), ("folder", DEFAULT, access_list(1234, 7)), ("folder", ACCESS, access_list(1234, 6)),
             ("file", ACCESS, access_list(4321, 4)), ("file", "user.empty", b"")]
    for name, attribute, value in marks:
        os.setxattr(source / name, attribute, value)
    (source / "link").symlink_to("file")
    os.mkfifo(source / "pipe")
    for name in ("file", "link", "pipe"):
        os.link(source / name, source / f"{name} too", follow_symlinks=False)

    back_up(repository, source)
    restic(repository, "backup", "--force", source)
    expect_same_listing("marks and links as restic saves them", repository, source)
    restic(repository, "restore", f"{snapshots(repository)[0]['id']}:{source}", "--target", restored)
    expect("the attributes", [os.getxattr(restored / name, attribute) for name, attribute, _ in marks], [value for *_, value in marks])
    # restic makes two links and two pipes of the others, whoever saved them.
    expect("names of one file", os.path.samefile(restored / "file", restored / "file too"), True)
    print("attributes, access lists, and links and pipes with two names are saved as restic does it")


def check_closed_folder(parent):
    """A folder that lets one through to a name, and does not say which names it has."""
    repository, closed = parent / "marks", parent / "closed"
    closed.mkdir()
    (closed / "file").write_bytes(b"known by its name")
    closed.chmod(0o300)
    back_up(repository, closed / "file")
    expect("a file in a folder that can't be read", restic(repository, "dump", "latest", closed / "file"), "known by its name")
    closed.chmod(0o700)
    print("a file is saved from a folder that can't be listed")


def check_mount(parent):
    if not shutil.which("unshare"):
        print("not tried with a mount: `unshare` is missing")
        return
    repository, source = parent / "marks", parent / "with mount"
    for name in ("mount", "system"):
        (source / name).mkdir(parents=True)
    environment = os.environ | {"RESTIC_PASSWORD": PASSWORD}
    run = subprocess.run(["unshare", "-Urm", "sh", "-c", WITH_MOUNT, "sh", source, PROGRAM, repository], env=environment, capture_output=True)
    expect("a backup with mounts", (run.returncode, run.stderr), (0, b""))
    expect("what Linux makes up", b"left out: %s: Linux makes up what is in there" % os.fsencode(f"'{source}/system'") in run.stdout, True)
    ours, theirs = snapshots(repository)[-2:]
    expect("what is in the mount", nodes(repository, ours["id"], source / "mount"), nodes(repository, theirs["id"], source / "mount"))
    expect("its content", restic(repository, "dump", ours["id"], source / "mount" / "a"), "a\n")
    run = program("backup", repository, source)
    expect("unmounted since the backup", (run.returncode, b"incomplete: " in run.stdout, b"/mount" in run.stdout), (1, True, True))
    print("what is mounted in a folder is saved too, but not `/proc`")


def check_commands(parent, version):
    """`version` is that of the format, or None for a repository that this program made."""
    name = f"version {version}" if version else "ours"
    repository, other, source, second = parent / name, parent / f"{name}, copied", parent / f"{name}, source", parent / "second password"
    if version:
        restic(repository, "init", "--repository-version", version)
    else:
        expect("init", program("init", repository).returncode, 0)
    source.mkdir()
    second.write_text(SECOND)
    for i in range(20):
        (source / str(i)).write_bytes(random.randbytes(random.randrange(3_000_000 if i == 0 else 30_000)))

    back_up(repository, source)

    def step(what, *arguments, at=repository):
        # Keep a marked snapshot in reach of every command, including a rewrite of its tree.
        (source / "1").chmod(0)
        run = program("backup", repository, source)
        (source / "1").chmod(0o600)
        expect(f"mark before {what}", (run.returncode, b"incomplete: " in run.stdout), (1, True))
        marked = snapshots(repository)[-1]
        expect("restic reads the tag", marked["tags"], ["incomplete"])
        expect("parent written", bool(marked.get("parent")), True)

        # `repair packs` leaves a copy of each pack in the folder where it is started.
        restic(at, *arguments, cwd=parent)
        latest = snapshots(at)[-1]
        expect(f"same marked backup after {what}", (latest["time"], "incomplete" in latest.get("tags", [])), (marked["time"], True))
        expected = None if what == "copy" else marked["parent"]
        expect(f"parent after {what}", latest.get("parent"), expected)
        (source / "new").write_text(what)
        back_up(at, source)
        restic(at, "backup", "--force", source)
        expect_same_listing(f"the listing after {what}", at, source)
        expect_sound(what, at)
        for command in (["forget", "--keep-last", "4", at], ["prune", at]):
            run = program(*command)
            expect(f"{command[0]} after {what}: {run.stdout}", (run.returncode, run.stderr), (0, b""))
        expect_sound(f"{what}, and our forget and prune", at)

    step("a first backup", "snapshots")
    step("another key", "key", "add", "--new-password-file", second)
    back_up(repository, source, password=SECOND)
    step("tag", "tag", "--add", "one")
    step("rewrite", "rewrite", "--forget", "--exclude", "7")
    step("repair index", "repair", "index", "--read-all-packs")
    step("repair packs", "repair", "packs", *(path.name for path in list((repository / "data").glob("*/*"))[:1]))
    step("repair snapshots", "repair", "snapshots", "--forget")
    if version == 1:
        step("migrate", "migrate", "upgrade_repo_v2")
    step("forget", "forget", "--keep-last", "2", "--prune", "--max-unused", "0")

    password = parent / "password"
    password.write_text(PASSWORD)
    restic(other, "init", "--from-repo", repository, "--from-password-file", password, "--copy-chunker-params")
    step("copy", "copy", "--from-repo", repository, "--from-password-file", password, at=other)
    pieces = [line for line in restic(other, "list", "blobs").splitlines() if line.startswith("data")]
    expect("pieces that are stored twice after a copy", len(pieces) - len(set(pieces)), 0)
    print(f"{name}: both programs go on after each of restic's commands that write, also our forget and prune")


random.seed(1)
with tempfile.TemporaryDirectory() as parent:
    parent = pathlib.Path(parent)
    check_marks(parent)
    check_closed_folder(parent)
    check_mount(parent)
    for version in (None, 1):
        check_commands(parent, version)
