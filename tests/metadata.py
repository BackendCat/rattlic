"""Restoring Linux file properties. Usage: tests/metadata.py PROGRAM."""

import base64
import errno
import json
import os
import pathlib
import socket
import stat
import struct
import tempfile

from forge import Forged, node
from helpers import PASSWORD, PROGRAM, expect, program, remove, restic
from watched import text_at, watched, watched_calls

LINKAT = 265


def check_links(parent):
    repo, source = parent / "repo", parent / "source"
    (source / "nested").mkdir(parents=True)
    (source / "first").write_bytes(b"one file")
    os.link(source / "first", source / "nested/second")
    (source / "copy").write_bytes(b"one file")
    (source / "empty").touch()
    os.link(source / "empty", source / "other")
    (source / "sym").symlink_to("first")
    os.link(source / "sym", source / "nested/alias", follow_symlinks=False)
    restic(repo, "init")
    expect("backup", program("backup", repo, source).returncode, 0)
    restic(repo, "backup", "--force", source)
    for snapshot in json.loads(restic(repo, "snapshots", "--json")):
        name = snapshot["id"]
        target = parent / "target"
        restic(repo, "restore", f"{name}:{source}", "--target", target)
        expect("restic sees two names", (target / "first").samefile(target / "nested/second"), True)
        remove(target)
        run = program("restore", repo, name, "--path", source, target)
        expect("restore", (run.returncode, run.stderr), (0, b""))
        root = target / "source"
        expect("different folders", (root / "first").samefile(root / "nested/second"), True)
        expect("no guesses by content", (root / "first").samefile(root / "copy"), False)
        expect("empty aliases", (root / "empty").samefile(root / "other"), True)
        expect("hard link to a symlink", (root / "sym").lstat().st_ino, (root / "nested/alias").lstat().st_ino)
        expect("logical totals", b"5 files with 24 bytes" in run.stdout, True)
        remove(target)
        run = program("restore", repo, name, "--path", source / "nested", target)
        expect("one name selected", (run.returncode, (target / "nested/second").read_bytes()), (0, b"one file"))
        remove(target)


def check_identity(parent):
    it = Forged(parent / "identity", PASSWORD)
    data = it.blob("data", b"saved")
    other = it.blob("data", b"other")
    def entry(name, device, content):
        return node(name, "file", content=[content], links=2, device_id=device, inode=123)
    it.finish(it.tree([entry("a", 1, data), entry("b", 2, data), entry("c", 1, other), entry("d", 2, data),
                       entry("e", 2, data), entry("f", 0, data), entry("g", 1, data) | {"mode": 0o600}]))
    target = parent / "identity-out"
    run = program("restore", it.folder, "latest", target)
    expect("inconsistent aliases", (run.returncode, b"hard link" in run.stdout), (1, True))
    root = parent / "identity-out.incomplete"
    expect("both versions survive", [(root / n).read_bytes() for n in "ac"], [b"saved", b"other"])
    expect("same inode on different devices", (root / "a").samefile(root / "b"), False)
    expect("unrelated links survive", (root / "b").samefile(root / "d"), True)
    expect("more names than were saved", (root / "e").samefile(root / "b"), False)
    expect("different access rights", (root / "a").samefile(root / "g"), False)
    expect("each conflict named", [line.split(b": ")[1] for line in run.stdout.splitlines() if b": hard link:" in line],
           [b"c", b"e", b"f", b"g"])


def check_link_failure(parent):
    it = Forged(parent / "links", PASSWORD)
    it.finish(it.tree([node(n, "file", content=[], links=2, device_id=1, inode=2) for n in "ab"]))
    target = parent / "out"
    outside = parent / "outside"
    outside.write_bytes(b"private")
    (parent / "redirect").symlink_to(parent)
    run = program("restore", it.folder, "latest", parent / "redirect/out")
    expect("refuse a symlink on the way to the target", (run.returncode, target.exists()), (2, False))
    for fault in (errno.EPERM, 0, None):
        def stop(*args):
            if fault is not None:
                return fault  # denial or success without making the link
            (parent / "out.incomplete/a").rename(parent / "moved")
            (parent / "out.incomplete/a").symlink_to(outside)
        run = watched([PROGRAM, "restore", it.folder, "latest", target], LINKAT, stop, PASSWORD.encode())
        expect("failed or substituted link", (run.returncode, target.exists()), (1, False))
        expect("name the hard link", b"hard link" in run.stdout and b"b" in run.stdout, True)
        expect("outside untouched", (outside.read_bytes(), outside.stat().st_nlink), (b"private", 1))
        remove(parent / "out.incomplete")


ACCESS, DEFAULT = "system.posix_acl_access", "system.posix_acl_default"
FSETXATTR, GETXATTR, FGETXATTR = 190, 191, 193
LISTXATTR, FLISTXATTR = 194, 196


def acl(owner=6):
    # The owning group has no rights. The mode's group bits are the mask for the named user.
    entries = [(1, owner, -1), (2, 4, 12345), (4, 0, -1), (16, 4, -1), (32, 0, -1)]
    return struct.pack("<I", 2) + b"".join(struct.pack("<HHi", *entry) for entry in entries)


def check_changed_acl(parent):
    source, repo = parent / "changing", parent / "changing-repo"
    source.mkdir()
    os.setxattr(source, ACCESS, acl(7))
    restic(repo, "init")
    changed = False

    def drop(*_):
        nonlocal changed
        if not changed:
            source.chmod(0o700)
            os.removexattr(source, ACCESS)
            changed = True

    run = watched([PROGRAM, "backup", repo, source], LISTXATTR, drop, PASSWORD.encode())
    snapshot, = json.loads(restic(repo, "snapshots", "--json"))
    saved, = json.loads(restic(repo, "cat", "tree", f"{snapshot['id']}:{source.parent}"))["nodes"]
    expect("old mask with a new ACL", (saved["mode"] & 0o077, run.returncode, b"changing" in run.stdout), (0, 1, True))


def check_swapped_link(parent):
    it = Forged(parent / "swap", PASSWORD)
    it.finish(it.tree([node("link", "symlink", linktarget="good")]))
    target = parent / "swap-out"

    def swap(*_):
        (parent / "swap-out.incomplete/link").symlink_to("wrong")
        return 0

    run = watched([PROGRAM, "restore", it.folder, "latest", target], 266, swap, PASSWORD.encode())
    expect("exchanged link", (run.returncode, target.exists(), b"link" in run.stderr + run.stdout), (2, False, True))


def check_hidden_default(parent):
    it = Forged(parent / "hidden", PASSWORD)
    it.finish(it.tree([node("data", "file", mode=0o640, content=[])]))
    above = parent / "hidden-default"
    above.mkdir()
    os.setxattr(above, DEFAULT, acl(7))
    target = above / "out"
    run = watched_calls([PROGRAM, "restore", it.folder, "latest", target], [193, 199],
                        lambda *_: errno.ENOTSUP, PASSWORD.encode())
    expect("cannot exclude a default ACL", (run.returncode, target.exists()), (2, False))


def check_mixed_attributes(parent):
    it = Forged(parent / "mixed", PASSWORD)
    values = [attribute("security.capability", b"x"), attribute("user.keep", b"y"),
              attribute("trusted.no", b"z"), attribute(ACCESS, acl())]
    it.finish(it.tree([node("data", "file", content=[], mode=0o640, extended_attributes=values)]))
    target = parent / "mixed-out"
    run = program("restore", it.folder, "latest", target)
    expect("both refused attributes", (run.returncode, b"security.capability" in run.stdout, b"trusted.no" in run.stdout),
           (1, True, True))
    file = parent / "mixed-out.incomplete/data"
    expect("user value after unsupported name", os.getxattr(file, "user.keep"), b"y")
    expect("ACL after unsupported name", os.getxattr(file, ACCESS), acl())


def check_labels(parent):
    """On Fedora and its kind each file, folder and link has a label."""
    it = Forged(parent / "labels", PASSWORD)
    label = attribute("security.selinux", b"unconfined_u:object_r:user_home_t:s0\0")
    names = {"extended_attributes": [label], "links": 2, "inode": 5, "device_id": 1}
    it.finish(it.tree([
        node("folder", "dir", subtree=it.tree([]), extended_attributes=[label]),
        node("link", "symlink", linktarget="note", extended_attributes=[label]),
        node("note", "file", content=[], extended_attributes=[label, attribute("user.keep", b"y")]),
        node("one", "file", content=[], **names), node("two", "file", content=[], **names)]))
    target = parent / "labels-out"

    run = program("restore", it.folder, "latest", target)

    expect("labels are no loss", (run.returncode, target.exists()), (0, True))
    told = [line for line in run.stdout.splitlines() if b"SELinux" in line]
    expect("one line tells", [line.split(b". ")[0] for line in told], [b"left out: the SELinux label of 5 of the entries"])
    expect("the other attribute", os.getxattr(target / "note", "user.keep"), b"y")
    expect("one inode", (target / "one").samefile(target / "two"), True)


def check_attributes(parent):
    source = parent / "marks"
    source.mkdir()
    file = source / "first"
    file.write_bytes(b"acl")
    os.link(file, source / "alias")
    (source / "plain").touch()
    os.setxattr(file, ACCESS, acl())
    os.setxattr(file, "user.binary", bytes(range(256)))
    os.setxattr(source, DEFAULT, acl())
    os.setxattr(source, "user.empty", b"")
    repo = parent / "attrs"
    restic(repo, "init")
    expect("save attributes", program("backup", repo, source).returncode, 0)
    restic(repo, "backup", "--force", source)
    above = parent / "inherits"
    above.mkdir()
    os.setxattr(above, DEFAULT, acl(7))
    for snapshot in json.loads(restic(repo, "snapshots", "--json")):
        name = snapshot["id"]
        for ours in (False, True):
            target = above / "restore"
            if ours:
                run = program("restore", repo, name, "--path", source, target)
                expect("with attributes", (run.returncode, run.stderr), (0, b""))
                actual = target / source.name
                expect("no inherited ACLs", [n for n in os.listxattr(target) if n in (ACCESS, DEFAULT)], [])
                expect("plain file", ACCESS in os.listxattr(actual / "plain"), False)
            else:
                target = parent / "theirs"
                restic(repo, "restore", f"{name}:{source.parent}", "--target", target)
                actual = target / source.name
            for path, attr in [("first", ACCESS), ("alias", "user.binary"), (".", DEFAULT), (".", "user.empty")]:
                expect("restored attribute " + attr, os.getxattr(actual / path, attr), os.getxattr(source / path, attr))
            expect("one inode", (actual / "first").samefile(actual / "alias"), True)
            remove(target)


def attribute(name, value):
    return {"name": name, "value": base64.b64encode(value).decode()}


def check_attribute_buffer(parent):
    """One worker reads long, short and empty lists and values in succession."""
    source, repo = parent / "adjacent", parent / "adjacent-repo"
    source.mkdir()
    wanted = {
        "a": {"user.long": bytes(range(256)) * 4, "user.another": b"second"},
        "b": {"user.x": b"x"},
        "c": {},
        "d": {"user.empty": b""},
    }
    for name, attributes in wanted.items():
        file = source / name
        file.touch()
        for key, value in attributes.items():
            os.setxattr(file, key, value)
    Forged(repo, PASSWORD)
    buffers = set()
    lists, values = [], []

    def observe(call, process, fd, *args):
        if call == FLISTXATTR:
            buffer, size = args[:2]
            lists.append(size)
        else:
            buffer, size = args[1:3]
            values.append(size)
        buffers.add(buffer)

    cpus = os.sched_getaffinity(0)
    try:
        os.sched_setaffinity(0, {min(cpus)})
        run = watched_calls([PROGRAM, "backup", repo, source], [FLISTXATTR, FGETXATTR], observe, PASSWORD.encode())
    finally:
        os.sched_setaffinity(0, cpus)
    expect("save adjacent attributes", (run.returncode, run.stderr), (0, b""))
    snapshot, = json.loads(restic(repo, "snapshots", "--json"))
    entries = json.loads(restic(repo, "cat", "tree", f"{snapshot['id']}:{source}"))["nodes"]
    found = {entry["name"]: {a["name"]: base64.b64decode(a["value"]) for a in entry.get("extended_attributes", [])}
             for entry in entries}
    expect("only the attributes read for each file", found, wanted)
    expect("one full list on each open file", lists, [65536] * len(wanted))
    expect("one full read per value", values, [65536] * sum(map(len, wanted.values())))
    expect("one buffer for this worker", len(buffers), 1)


def check_alias_retry(parent):
    it = Forged(parent / "symlinks", PASSWORD)
    it.finish(it.tree([node(name, "symlink", linktarget="destination", links=2, inode=4, device_id=1) for name in ("a", "b")]))
    target, out = parent / "retry-out", parent / "retry-out.incomplete"
    for call in (LINKAT, 266):  # linkat or the first symlinkat
        calls = []
        def refuse_first(*_):
            calls.append(1)
            if len(calls) == 1:
                return errno.EPERM
        run = watched([PROGRAM, "restore", it.folder, "latest", target], call, refuse_first, PASSWORD.encode())
        expect("lost hard link", (run.returncode, b"hard link" in run.stdout, target.exists()), (1, True, False))
        expect("other link recovered", os.readlink(out / "b"), "destination")
        if call == LINKAT:
            expect("first link", os.readlink(out / "a"), "destination")
        remove(out)


def check_readonly_acl(parent):
    it = Forged(parent / "readonly", PASSWORD)
    access = attribute(ACCESS, acl(4))
    note = attribute("user.note", b"saved")
    it.finish(it.tree([node(name, "file", content=[], mode=0o440, extended_attributes=values, links=2, device_id=1, inode=2)
                       for name, values in [("first", [access, note]), ("last", [note, access])]]))
    target = parent / "readonly-out"
    run = program("restore", it.folder, "latest", target)
    expect("read-only ACL in either order", (run.returncode, run.stdout if run.returncode else b""), (0, b""))
    expect("same attributes, same file", (target / "first").samefile(target / "last"), True)
    for name in ("first", "last"):
        expect("read-only file", (target / name).stat().st_mode & 0o777, 0o440)
        expect("read-only ACL", os.getxattr(target / name, ACCESS), acl(4))
        expect("read-only user attribute", os.getxattr(target / name, "user.note"), b"saved")


def check_list_failure(parent):
    repo, source = parent / "no-list", parent / "list-failed"
    source.touch()
    os.setxattr(source, ACCESS, acl())
    restic(repo, "init")
    run = watched_calls([PROGRAM, "backup", repo, source], [LISTXATTR, FLISTXATTR], lambda *_: errno.ENOTSUP, PASSWORD.encode())
    expect("attribute list unavailable", (run.returncode, b"list-failed" in run.stdout), (1, True))
    snapshot, = json.loads(restic(repo, "snapshots", "--json"))
    saved, = json.loads(restic(repo, "cat", "tree", f"{snapshot['id']}:{source.parent}"))["nodes"]
    expect("no mask in place of group rights", saved["mode"] & 0o077, 0)


def check_shared_failure(parent):
    it = Forged(parent / "aliases", PASSWORD)
    it.finish(it.tree([node(name, "file", links=2, device_id=5, inode=6, content=[], mode=0o640,
                            extended_attributes=[attribute(ACCESS, acl())]) for name in ("one", "two")]))
    run = watched([PROGRAM, "restore", it.folder, "latest", parent / "shared-out"], FSETXATTR,
                  lambda *_: errno.ENOTSUP, PASSWORD.encode())
    expect("lost ACL on both names", run.returncode, 1)
    root = parent / "shared-out.incomplete"
    expect("still one file with a failed ACL", (root / "one").samefile(root / "two"), True)
    for name in (b"one", b"two"):
        expect("name the shared ACL", b"missing: extended attributes of " + name in run.stdout, True)
    expect("still private", (root / "one").stat().st_mode & 0o077, 0)


def check_inherited(parent):
    it = Forged(parent / "inherit", PASSWORD)
    it.finish(it.tree([node("new", "file", content=[], mode=0o640)]))
    above = parent / "with-default"
    above.mkdir()
    os.setxattr(above, DEFAULT, acl(7))
    target = above / "out"
    run = watched([PROGRAM, "restore", it.folder, "latest", target], 193, lambda *_: errno.ENOTSUP, PASSWORD.encode())
    expect("inherited list", run.returncode, 0)
    expect("no extra user on the new file", ACCESS in os.listxattr(target / "new"), False)
    expect("no inherited default", DEFAULT in os.listxattr(target), False)


def check_bad_attributes(parent):
    target = parent / "invalid"
    it = Forged(parent / "bad", PASSWORD)
    a = attribute("user.one", b"one")
    examples = [[a, a], [a | {"value": "!"}], [attribute(ACCESS, b"bad")], [attribute("user.a\0b", b"bad")],
                [attribute("security.capability", bytes(20))], [attribute(ACCESS, acl())]]
    it.finish(it.tree([node(str(i), "file", mode=0o600, extended_attributes=values, content=[])
                       for i, values in enumerate(examples)]))
    run = program("restore", it.folder, "latest", target)
    expect("bad attributes", (run.returncode, target.exists()), (1, False))
    for i in range(len(examples)):
        expect("name the file", any(line.startswith(b"missing: ") and str(i).encode() in line
                                    for line in run.stdout.splitlines()), True)
        file = parent / "invalid.incomplete" / str(i)
        expect("no extra rights", file.stat().st_mode & 0o077, 0)
        expect("no truncated attribute", "user.a" in os.listxattr(file), False)


def check_acl_failure(parent):
    it = Forged(parent / "acls", PASSWORD)
    it.finish(it.tree([node("private", "file", content=[], mode=0o640, extended_attributes=[attribute(ACCESS, acl())])]))
    for fault in (errno.ENOTSUP, 0):
        run = watched([PROGRAM, "restore", it.folder, "latest", parent / "acl"], FSETXATTR, lambda *_: fault, PASSWORD.encode())
        expect("failed ACL", (run.returncode, b"private" in run.stdout, ACCESS.encode() in run.stdout), (1, True, True))
        root = parent / "acl.incomplete"
        expect("no grant to the owning group", (root / "private").stat().st_mode & 0o077, 0)
        remove(root)


def check_lost_acl(parent):
    repo, source = parent / "unreadable", parent / "restricted"
    source.write_bytes(b"private")
    os.setxattr(source, ACCESS, acl())
    restic(repo, "init")

    def deny(call, process, file, name, *_):
        if text_at(process, name) == ACCESS.encode():
            return errno.ENOTSUP

    run = watched_calls([PROGRAM, "backup", repo, source], [GETXATTR, FGETXATTR], deny, PASSWORD.encode())
    expect("listed but unreadable ACL", (run.returncode, b"restricted" in run.stdout), (1, True))
    snapshot, = json.loads(restic(repo, "snapshots", "--json"))
    saved, = json.loads(restic(repo, "cat", "tree", f"{snapshot['id']}:{source.parent}"))["nodes"]
    expect("the mask does not become group permissions", saved["mode"] & 0o077, 0)
    expect("no made-up empty ACL", saved.get("extended_attributes", []), [])


FCHOWNAT = 260


def owner(path):
    m = path.lstat()
    return m.st_uid, m.st_gid


def check_owners(parent):
    source, repo = parent / "accounts", parent / "ids"
    source.mkdir()
    (source / "data").write_bytes(b"owner")
    (source / "link").symlink_to("data")
    os.link(source / "data", source / "alias")
    if os.geteuid() == 0:
        for i, name in enumerate((".", "data", "link")):
            os.chown(source / name, 20001 + i, 30001 + i, follow_symlinks=False)
    os.setxattr(source / "data", ACCESS, acl())
    os.utime(source / "link", ns=(0, 12345678901), follow_symlinks=False)
    os.utime(source, ns=(0, 12345678902))
    restic(repo, "init")
    expect("numeric owners", program("backup", repo, source).returncode, 0)
    restic(repo, "backup", "--force", source)
    for snapshot in json.loads(restic(repo, "snapshots", "--json")):
        for ours in (False, True):
            name, target = snapshot["id"], parent / "owned"
            if ours:
                run = program("restore", repo, name, "--path", source, target)
                expect("matching accounts", (run.returncode, b"left out:" in run.stdout), (0, False))
            else:
                restic(repo, "restore", f"{name}:{source.parent}", "--target", target)
            root = target / source.name
            for n in (".", "data", "link", "alias"):
                expect("saved owner " + n, owner(root / n), owner(source / n))
                expect("saved time " + n, (root / n).lstat().st_mtime_ns, (source / n).lstat().st_mtime_ns)
            expect("ACL after chown", os.getxattr(root / "data", ACCESS), acl())
            remove(target)


def check_denied_owner(parent):
    it = Forged(parent / "foreign", PASSWORD)
    outside = parent / "elsewhere"
    outside.write_bytes(b"keep")
    original = outside.stat()
    ids = dict(uid=123400, gid=456700)
    it.finish(it.tree([node("private", "file", content=[], mode=0o777, extended_attributes=[attribute("user.note", b"saved")], **ids),
                       node("shortcut", "symlink", linktarget=str(outside), **ids),
                       node("directory", "dir", subtree=it.tree([]), **ids)]))
    for fault in (None, errno.EPERM, 0):
        target = parent / "foreign-out"
        calls = []
        def deny(process, fd, path, user, group, flags, *_):
            calls.append((text_at(process, path), user, group, flags))
            return fault
        run = watched([PROGRAM, "restore", it.folder, "latest", target], FCHOWNAT, deny, PASSWORD.encode())
        expect("pinned ownership calls", calls, [(b"", ids["uid"], ids["gid"], 0x1100)] * 3)
        if os.geteuid() == 0 and fault is None:
            expect("change owners", run.returncode, 0)
            for name in ("private", "shortcut", "directory"):
                expect("real ownership", owner(target / name), (ids["uid"], ids["gid"]))
        else:
            expect("failed ownership", (run.returncode, target.exists()), (1, False))
            target = parent / "foreign-out.incomplete"
            for name in ("private", "shortcut", "directory"):
                expect("name and numbers " + name, any(line.startswith(b"missing: ") and name.encode() in line
                       and b"123400" in line and b"456700" in line for line in run.stdout.splitlines()), True)
            expect("other metadata withheld", b"Only the owner's permissions were kept. Extended attributes were withheld" in run.stdout,
                   True)
            expect("owner count", b"left out: the owner of 3 of the entries" in run.stdout, True)
            for name, rights in (("private", 0o700), ("directory", 0o700)):
                expect("only the owner's rights on wrong owner", stat.S_IMODE((target / name).stat().st_mode), rights)
        expect("untouched link target", (owner(outside), outside.stat().st_ctime_ns),
               ((original.st_uid, original.st_gid), original.st_ctime_ns))
        remove(target)


def check_readable_without_root(parent):
    """A whole snapshot of a home folder, restored by the person in it. Who owns the folders above stays unknown to this account."""
    if os.geteuid() == 0:
        return
    it = Forged(parent / "whole", PASSWORD)
    root, mine = dict(uid=0, gid=0), dict(uid=os.getuid(), gid=os.getgid())
    away = dict(uid=os.getuid(), gid=456700)  # as on a machine with other group numbers

    def file(name, content, **more):
        return node(name, "file", content=[it.blob("data", content)], **more)

    ada = it.tree([file("notes", b"mine", mode=0o664, **mine), file("moved", b"other group", mode=0o664, **away),
                   file("sudo", b"made by sudo", mode=0o644, **root), file("twice", b"two names", links=2, device_id=1, inode=7, **root)])
    home = it.tree([node("ada", "dir", subtree=ada, **mine),
                    node("shared", "dir", subtree=it.tree([file("twin", b"two names", links=2, device_id=1, inode=7, **root)]), **root)])
    it.finish(it.tree([node("home", "dir", subtree=home, **root)]))
    target, out = parent / "whole-out", parent / "whole-out.incomplete"
    run = program("restore", it.folder, "latest", target)
    expect("owners that could not be set", (run.returncode, target.exists(), [line.split(b"entries, ")[1] for line in run.stdout.splitlines() if line.startswith(b"left out: the owner")]),
           (1, False, [b"user 0 and group 0", b"user %d and group 456700" % os.getuid()]))
    wanted = {"home": 0o700, "home/ada": 0o755, "home/ada/notes": 0o664, "home/ada/moved": 0o600, "home/ada/sudo": 0o600,
              "home/ada/twice": 0o700, "home/shared": 0o700, "home/shared/twin": 0o700}
    expect("saved rights where they can be set, else only the owner's",
           {name: stat.S_IMODE((out / name).lstat().st_mode) for name in wanted}, wanted)
    expect("all can be read", [(out / "home/ada" / name).read_bytes() for name in ("notes", "moved", "sudo", "twice")],
           [b"mine", b"other group", b"made by sudo", b"two names"])
    expect("saved times", {name: (out / name).lstat().st_mtime for name in wanted}, dict.fromkeys(wanted, 1767323045))
    expect("one file under two names", (out / "home/ada/twice").samefile(out / "home/shared/twin"), True)
    remove(out)


OPENAT, FCHMOD, FSTATFS = 257, 91, 138
EXFAT = 0x2011BAB0
OPEN_DISK = b"This disk keeps no permissions: everybody who can open it can read the restored files."


def check_open_folder(parent):
    """A folder that is not private is taken only on a disk that keeps no permissions, and said so. Here the disk is a lie:
    the kernel says that it is exFAT, and a change of permissions does nothing."""
    it = Forged(parent / "open", PASSWORD)
    it.finish(it.tree([node("data", "file", content=[it.blob("data", b"saved")], mode=0o600, uid=123400, gid=456700)]))
    above = parent / "everybody"
    above.mkdir()
    above.chmod(0o777)
    target, out = above / "out", above / "out.incomplete"

    def restore(is_exfat, keeps_permissions, mode):
        """The folder comes out with this mode, as if the disk or somebody else had seen to that."""
        def act(number, process, first, second, *_):
            if number == OPENAT and text_at(process, second) == b"out.incomplete" and out.is_dir():
                out.chmod(mode)
            elif number == FSTATFS and is_exfat:
                with open(f"/proc/{process}/mem", "r+b") as memory:
                    memory.seek(second)
                    memory.write(EXFAT.to_bytes(8, "little"))
                return 0
            elif number == FCHMOD and not keeps_permissions:
                return 0
        run = watched_calls([PROGRAM, "restore", it.folder, "latest", target], [OPENAT, FCHMOD, FSTATFS], act,
                            PASSWORD.encode())
        for folder in (out, target):
            if folder.exists():
                folder.chmod(0o700)
        return run

    for what, case in [("an open folder", (False, True, 0o777)), ("one that claims to keep its mode", (False, False, 0o777)),
                       ("exFAT that keeps permissions after all", (True, True, 0o777)),
                       ("one unlike the folder above", (True, False, 0o775))]:
        run = restore(*case)
        expect(what, (run.returncode, b"not private" in run.stderr, OPEN_DISK in run.stdout, target.exists(), os.listdir(out)),
               (2, True, False, False, []))
        remove(out)
    run = restore(True, False, 0o777)
    expect("a disk without permissions", (run.returncode, run.stdout.count(OPEN_DISK), b"missing: " in run.stdout,
                                          b"left out: the owners and permissions" in run.stdout), (1, 1, False, True))
    expect("said before the files", run.stdout.index(OPEN_DISK) < run.stdout.index(b"1 file with 5 bytes"), True)
    expect("all is there", (target / "data").read_bytes(), b"saved")


def check_invalid_owner(parent):
    it = Forged(parent / "bad-ids", PASSWORD)
    it.finish(it.tree([node("user", "file", content=[], uid=2**32-1, gid=4),
                       node("group", "file", content=[], uid=5, gid=2**32-1),
                       node("partial", "file", content=[], uid=1)]))
    run = program("restore", it.folder, "latest", parent / "bad-out")
    expect("invalid saved owners", run.returncode, 1)
    for name in (b"user", b"group", b"partial"):
        expect("named invalid owner", any(line.startswith(b"missing: ") and name in line
                                          for line in run.stdout.splitlines()), True)


def check_omissions(parent):
    it = Forged(parent / "special", PASSWORD)
    it.finish(it.tree([node("pipe", "fifo"), node("socket", "socket"), node("disk", "dev", device=1),
                       node("program", "file", mode=(1 << 23) | 0o755, content=[]),
                       node("group", "file", mode=(1 << 22) | 0o711, content=[])]))
    target = parent / "special-out"
    run = program("restore", it.folder, "latest", target)
    expect("omissions prevent publication", (run.returncode, target.exists()), (1, False))
    for name in (b"pipe", b"socket", b"disk", b"program", b"group"):
        for start in (b"left out: ", b"missing: "):
            expect("named omission", any(line.startswith(start) and name in line for line in run.stdout.splitlines()), True)
    target = parent / "special-out.incomplete"
    expect("no special files", sorted(p.name for p in target.iterdir()), ["group", "program"])
    for file in target.iterdir():
        expect("no new privileges", file.stat().st_mode & 0o6000, 0)


def check_live_socket(parent):
    repo, source, target = parent / "sockrepo", parent / "home", parent / "socket-out"
    source.mkdir()
    (source / "notes").write_bytes(b"saved")
    restic(repo, "init")
    with socket.socket(socket.AF_UNIX) as local:
        local.bind(str(source / "live"))
        run = program("backup", repo, source)
        expect("socket left out at backup", (run.returncode, b"live" in run.stdout, b"socket" in run.stdout), (0, True, True))
    run = program("restore", repo, "latest", "--path", source, target)
    expect("everything saved was restored", run.returncode, 0)
    expect("no socket", os.listdir(target / "home"), ["notes"])
    expect("contents", (target / "home/notes").read_bytes(), b"saved")


def check_folder_mode(parent):
    repo, source, target = parent / "modes", parent / "shared", parent / "mode-out"
    source.mkdir()
    (source / "shared-file").touch()
    os.setxattr(source, ACCESS, acl(7))
    source.chmod(0o3740)
    restic(repo, "init")
    restic(repo, "backup", source)
    run = program("restore", repo, "latest", "--path", source, target)
    expect("shared folder", run.returncode, 0)
    expect("sticky and setgid", (target / "shared").stat().st_mode & 0o7777, 0o3740)
    expect("unchanged access list", os.getxattr(target / "shared", ACCESS), acl(7))


with tempfile.TemporaryDirectory() as temp:
    for check in (check_links, check_identity, check_link_failure, check_labels, check_attributes, check_attribute_buffer, check_bad_attributes, check_acl_failure, check_lost_acl,
                  check_owners, check_inherited, check_shared_failure, check_alias_retry, check_readonly_acl, check_list_failure,
                  check_denied_owner, check_readable_without_root, check_open_folder, check_invalid_owner, check_omissions, check_live_socket, check_folder_mode,
                  check_changed_acl, check_swapped_link, check_hidden_default, check_mixed_attributes):
        check(pathlib.Path(temp))
        print(check.__name__, "passed")
