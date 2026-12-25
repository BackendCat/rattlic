"""Folders with all kinds of files, for the scripts beside this file."""

import os
import random

ODD_NAMES = [
    b" ", b"-rf", b"...", b"..a", b"~", b"a\nb", b"tab\t", b"\x01\x7f\x1b[31m", b'"quoted"', b"back\\slash", b"\\x41", b"\\",
    "имя".encode(), "\U0001f40e".encode(), "\u2028\ufeff\u00a0".encode(), b"\xff\xfe", b"caf\xe9", b"\xed\xa0\x80", b"n" * 255,
]


def some_bytes(count):
    """Partly noise and partly repetition, so that compression has work and does not always pay."""
    if random.random() < 0.3:
        return random.randbytes(count)
    line = random.randbytes(random.randrange(1, 60))
    return (line * (count // len(line) + 1))[:count]


def make_source(folder, large_bytes):
    folder.mkdir()
    for i in range(2500):
        parent = folder / "many" / str(i % 50)
        parent.mkdir(parents=True, exist_ok=True)
        (parent / f"{i}").write_bytes(some_bytes(random.choice([0, 1, random.randrange(100), random.randrange(30_000)])))
    for name in ODD_NAMES:
        for parent in (folder / "odd files", folder / "odd folders" / os.fsdecode(name)):
            parent.mkdir(parents=True, exist_ok=True)
            (parent / os.fsdecode(name)).write_bytes(name)

    links = folder / "links"
    links.mkdir()
    for i, target in enumerate([b"../many", b"/", b"nowhere", b".", b"\xff\n", b"x" * 4000]):
        os.symlink(target, os.fsencode(links / str(i)))
        os.utime(links / str(i), ns=(0, 1_000_000_007 * i), follow_symlinks=False)

    (folder / "empty" / "in it").mkdir(parents=True)
    (folder / "closed").mkdir()
    (folder / "closed" / "file").write_bytes(b"closed")
    os.chmod(folder / "closed" / "file", 0o400)
    os.chmod(folder / "closed", 0o500)
    for mode in (0o777, 0o640, 0o4755, 0o2711):
        (folder / f"mode {mode:o}").write_bytes(b"")
        os.chmod(folder / f"mode {mode:o}", mode)
    for name, time in [("long ago", -5_000_000_000_123_456_789 // 1000), ("just before", -1), ("later", 5_000_000_000_000_000_001)]:
        (folder / name).write_bytes(b"")
        os.utime(folder / name, ns=(0, time))

    with open(folder / "holes", "wb") as file:
        for offset in (20_000_000, 45_000_000):
            file.seek(offset)
            file.write(b"between holes")
        file.truncate(60_000_000)
    with open(folder / "large", "wb") as file:
        while file.tell() < large_bytes:
            file.write(some_bytes(min(7_000_000, large_bytes - file.tell())))

    os.link(folder / "holes", folder / "holes too")
    os.setxattr(folder / "later", "user.note", b"attribute")
    os.mkfifo(folder / "pipe")


def change_source(folder, large_bytes):
    for i in range(0, 2500, 7):
        (folder / "many" / str(i % 50) / str(i)).unlink()
    (folder / "many" / "0" / "new").write_bytes(some_bytes(500_000))
    with open(folder / "large", "r+b") as file:
        file.seek(large_bytes // 2)
        file.write(b"changed")
