"""Two saves and one expiry. Run as an ordinary user with an absolute PROGRAM."""
import os
from pathlib import Path
import subprocess
import tempfile

from forge import Forged
from helpers import PASSWORD, PROGRAM

def run(*args):
    return subprocess.run([PROGRAM, *args], input=PASSWORD.encode(), capture_output=True, timeout=30)

def check(root, damage, named):
    repo, letter = root / "disk", root / "letter"
    Forged(repo, PASSWORD)
    snaps = repo / "snapshots"
    def ids():
        return {p.name for p in snaps.iterdir()}
    def packs():
        return set((repo / "data").glob("*/*"))
    for value in (b"good", b"oops"):
        letter.write_bytes(value)
        before = packs()
        run("backup", repo, letter).check_returncode()
        if value == b"good":
            old, = ids()
    new, = ids() - {old}
    # Only the four-byte data pack is this small. Do not touch its tree.
    pack, = [p for p in packs() - before if p.stat().st_size < 150]
    if damage:
        data = bytearray(pack.read_bytes())
        if damage == "zeros":
            data[:] = bytes(len(data))
        else:
            data[17] ^= 1
        pack.chmod(0o600)
        pack.write_bytes(data)
    trial = run("forget", "--dry-run", "--keep-last", "1", repo)
    assert ids() == {old, new}
    real = run("forget", "--keep-last", "1", "--", repo, *([old] if named else []))
    target = root / "out"
    saved = run("restore", repo, old if damage else new, "--path", letter, target)
    print(damage, "trial", trial.returncode, "expiry", real.returncode,
          "ids", len(ids()), "fallback restore", saved.returncode, flush=True)
    assert real.returncode == trial.returncode == (2 if damage else 0), real
    assert ids() == ({old, new} if damage else {new})
    assert not damage or os.fsencode(pack) in real.stderr
    saved.check_returncode()
    assert (target / letter.name).read_bytes() == (b"good" if damage else b"oops")

if __name__ == "__main__":
    for case in (None, "zeros", "payload"):
        for named in (False, True):
            with tempfile.TemporaryDirectory() as tmp:
                check(Path(tmp).resolve(), case, named)
