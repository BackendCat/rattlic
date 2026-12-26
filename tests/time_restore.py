"""Five pairs, with the first program alternating. Usage: time_restore.py small|sparse OLD NEW.

Pass absolute executable paths. Choose a scratch TMPDIR that supports sparse files. The small case needs
space for 200,000 one-byte files. The sparse file has a logical size of 3,800,000,000 bytes.
"""

import os
import pathlib
import resource
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

from forge import Forged, node
from helpers import PASSWORD, expect, expect_ends_well


def make(folder, sparse):
    repo = Forged(folder, PASSWORD)
    if sparse:
        size = 3_800_000_000
        count, tail = divmod(size, 524288)
        hole = repo.blob("data", bytes(524288))
        last = repo.blob("data", b"x" * tail)
        tree = repo.tree([node("sparse", "file", size=size, content=[hole] * count + [last])])
    else:
        data = repo.blob("data", b"x")
        child = repo.tree([node(f"f{i:04}", "file", size=1, content=[data]) for i in range(500)])
        tree = repo.tree([node(f"d{i:04}", "dir", subtree=child) for i in range(400)])
    repo.finish(tree)


def cpu():
    children = resource.getrusage(resource.RUSAGE_CHILDREN)
    return children.ru_utime + children.ru_stime


def run(program, parent, sparse):
    if shutil.disk_usage(parent).free < 60 << 30:
        sys.exit("Less than 60 GiB free")
    target = parent / "out"
    command = [program, "restore", parent / "repo", "latest", target]
    used = cpu()
    start = time.monotonic()
    result = subprocess.run(command, input=PASSWORD.encode(), capture_output=True, timeout=840)
    elapsed = time.monotonic() - start
    spent = cpu() - used
    expect_ends_well("restore", result, {0})
    if sparse:
        path = target / "sparse"
        expect("logical length", path.stat().st_size, 3_800_000_000)
        expect("sparse", path.stat().st_blocks * 512 < 1 << 20, True)
        with path.open("rb") as stream:
            expect("start", stream.read(1), bytes(1))
            stream.seek(-1, 2)
            expect("end", stream.read(), b"x")
    else:
        expect("file count", sum(len(os.listdir(folder)) for folder in target.iterdir()), 200000)
        expect("last file", (target / "d0399" / "f0499").read_bytes(), b"x")
    print(program.name, round(elapsed, 6), "cpu", round(spent, 6), flush=True)
    shutil.rmtree(target)
    return elapsed, spent, result.stdout, result.stderr


def compare(parent, sparse, old, new):
    make(parent / "repo", sparse)
    ratios, cpu_ratios = [], []
    for i in range(5):
        order = [old, new] if i % 2 == 0 else [new, old]
        pair = {p: run(p, parent, sparse) for p in order}
        expect("same report", pair[new][2:], pair[old][2:])
        ratios.append(pair[new][0] / pair[old][0])
        cpu_ratios.append(pair[new][1] / pair[old][1])
    print("median new / old", statistics.median(ratios), "cpu", statistics.median(cpu_ratios))


if len(sys.argv) != 4 or sys.argv[1] not in ("small", "sparse"):
    sys.exit(__doc__)
old, new = map(pathlib.Path, sys.argv[2:])
if old == new or not all(p.is_absolute() and os.access(p, os.X_OK) for p in (old, new)):
    sys.exit(__doc__)
with tempfile.TemporaryDirectory(dir=os.environ["TMPDIR"]) as parent:
    compare(pathlib.Path(parent), sys.argv[1] == "sparse", old, new)
