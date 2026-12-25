"""Times are written with the offset of the local zone, as restic writes them.

Usage: tests/zones.py [ZONE...] PROGRAM. Without a zone, it takes three.
"""

import datetime
import json
import os
import pathlib
import random
import re
import sys
import tempfile
import zoneinfo

from forge import Forged
from helpers import PASSWORD, PROGRAM, expect, program, restic

# The clocks change in the first one, also by the rule for years that its file does not list. The second one is west of Greenwich,
# and the third one is not a number of hours away from it.
ZONES = sys.argv[1:-1] or ["Europe/Amsterdam", "Pacific/Honolulu", "Asia/Kathmandu"]
# One second before and after both changes of a year, in Europe and in New Zealand.
CHANGES = [("2026-03-29", 1), ("2026-10-25", 1), ("2090-03-26", 1), ("2090-10-29", 1), ("2026-04-04", 14), ("2095-09-24", 14)]


def moments():
    for day, hour in CHANGES:
        second = int(datetime.datetime.fromisoformat(f"{day}T{hour:02}:00:00Z").timestamp())
        yield from (second - 1, second)
    # From 1940 on, since Go cuts off the seconds that offsets had before.
    yield from (random.randrange(-946_684_800, 4_102_444_800) for _ in range(300 - 2 * len(CHANGES)))


def make_repository(folder):
    it = Forged(folder, PASSWORD)
    it.finish(it.tree([]))
    return folder


def times_of(repository, name, folder):
    nodes = json.loads(restic(repository, "cat", "tree", f"{name}:{folder}"))["nodes"]
    return {node["name"]: [node[time] for time in ("mtime", "atime", "ctime")] for node in nodes}


def check_zone(zone, repository, source):
    os.environ["TZ"] = zone
    run = program("backup", repository, source)
    expect(f"a backup in {zone}", (run.returncode, run.stdout.splitlines()[0][:5], run.stderr), (0, b"300 f", b""))
    restic(repository, "backup", "--force", source)
    [ours, theirs] = json.loads(restic(repository, "snapshots", "--json"))[-2:]
    mine, wanted = (times_of(repository, it["id"], source) for it in (ours, theirs))
    expect(f"the times in {zone}", [(name, mine[name], wanted[name]) for name in wanted if mine[name] != wanted[name]], [])
    expect(f"the offset of the snapshot in {zone}", *[re.search(r"Z$|[+-]\d\d:\d\d$", it["time"])[0] for it in (ours, theirs)])


def check_daily(parent, source):
    """`restic forget` keeps one backup of each local day, so it has to see that two are of one day, which UTC parts."""
    repository = make_repository(parent / "daily")
    now = datetime.datetime.now(datetime.UTC)
    zone, clock = ("Pacific/Honolulu", "00:00:01") if now.hour < 10 else ("Pacific/Kiritimati", "23:59:59")
    os.environ["TZ"] = zone
    today = now.astimezone(zoneinfo.ZoneInfo(zone)).date()
    expect("our backup", program("backup", repository, source).returncode, 0)
    # The repository has one of another host already, and the oldest one is kept in any case.
    for day, time in ((today, clock), (today - datetime.timedelta(days=1), "12:00:00")):
        restic(repository, "backup", "--time", f"{day} {time}", source)
    restic(repository, "forget", "--keep-daily", "7")
    expect("how many are kept", len(json.loads(restic(repository, "snapshots", "--json"))), 3)


def check_unread(repository, source, parent):
    """`TZ` may name a file, or nothing that is there."""
    (parent / "broken").write_bytes(pathlib.Path("/usr/share/zoneinfo/Europe/Amsterdam").read_bytes()[:200])
    for zone, offset, is_read in (("/usr/share/zoneinfo/Etc/GMT-3", "+03:00", True), (":Etc/GMT+3", "-03:00", True), ("", "Z", True),
                                  ("UTC", "Z", True), ("No/Such", "Z", False), ("CET-1CEST,M3.5.0,M10.5.0/3", "Z", False),
                                  (str(parent / "broken"), "Z", False)):
        os.environ["TZ"] = zone
        run = program("backup", repository, source)
        said = b"can't be read, so times are written in UTC" in run.stdout.splitlines()[0]
        newest = max(json.loads(restic(repository, "snapshots", "--json")), key=lambda it: datetime.datetime.fromisoformat(it["time"]))
        expect(f"TZ={zone}", (run.returncode, newest["time"].endswith(offset), said), (0, True, not is_read))


random.seed(1)
with tempfile.TemporaryDirectory() as parent:
    parent = pathlib.Path(parent)
    repository, source = make_repository(parent / "repository"), parent / "source"
    source.mkdir()
    for i, second in enumerate(moments()):
        (source / str(i)).touch()
        os.utime(source / str(i), (second, second))
    for zone in ZONES:
        check_zone(zone, repository, source)
    print(f"the times are restic's in {len(ZONES)} time zones")
    if len(sys.argv) == 2:
        check_unread(repository, source, parent)
        check_daily(parent, source)
        print("TZ is taken as Go takes it, and `restic forget --keep-daily` counts local days")
