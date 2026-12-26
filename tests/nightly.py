"""Run unprivileged with python3 tests/nightly.py [ABSOLUTE_PROGRAM].
With a binary, use the same Python and test dependencies as years.py.
--observe prints a control and five failure cases even with an older nightly.sh.
"""

import contextlib
import json
import os
from pathlib import Path
import resource
import signal
import subprocess
import sys
import tempfile

SCRIPT = Path(__file__).resolve().parents[1] / "docs/nightly.sh"
STEPS = ["backup", "forget", "prune"]
OLD = "last complete report\n"
KNOWN = "missing: a\n"
FAKE = """#!/bin/sh
if [ "$QUIET" = yes ]; then exit "$CODE"; fi
echo "ran $1"
echo "diagnostic $1" >&2
if [ "$1" = backup ]; then printf '%s' "$LINES"; fi
if [ "$1" = "$AT" ]; then exit "$CODE"; fi
exit 0
"""
BIND = """
rattlic() {
    if [ "$CUT" = yes ]; then kill -KILL "$$"; fi
    echo "$1" >>"$TRACE" || exit 2
    "${BIN:?}" "$@"
}
. "${SCRIPT:?}"
"""


class Job:
    def __init__(self, root, program):
        self.root = root
        self.notes = root / "my notes"
        self.report = self.notes / "report"
        self.problems = self.notes / "problems"
        self.notes.mkdir(mode=0o700)
        self.report.write_text(OLD)
        self.problems.write_text(KNOWN)
        self.repo = root / "disk"
        self.source = root / "letters"
        self.source.mkdir()
        (self.source / "letter").write_text("hello")
        self.trace = root / "steps"
        self.script = root / "nightly.sh"
        self.script.write_bytes(SCRIPT.read_bytes())
        if program is None:
            program = root / "producer"
            program.write_text(FAKE)
            program.chmod(0o700)
        else:
            from forge import Forged
            self.forged = Forged(self.repo, "test")
        self.env = dict(PATH="/usr/bin:/bin", HOME=str(root), BIN=str(program),
                        RESTIC_PASSWORD="test", SCRIPT=str(self.script), TRACE=str(self.trace))

    def run(self, case="", prefix="", limit=None, **env):
        self.trace.write_text("")
        with contextlib.ExitStack() as stack:
            out = subprocess.PIPE
            if case == "full":
                out = stack.enter_context(open("/dev/full", "wb"))
            if case == "pipe":
                reader, out = os.pipe()
                os.close(reader)
                stack.callback(os.close, out)
            result = subprocess.run(["/bin/sh", "-c", prefix + "\n" + BIND, "nightly.sh",
                                     self.notes, self.repo, self.source], cwd=self.root,
                                    env=self.env | env, stdin=subprocess.DEVNULL, stdout=out,
                                    stderr=subprocess.PIPE, text=True, timeout=20, preexec_fn=limit)
        self.steps = self.trace.read_text().splitlines()
        return result


def observations(program, observe):
    for case in ("normal", "full", "pipe", "unwritable", "link", "cut"):
        with tempfile.TemporaryDirectory() as folder:
            job = Job(Path(folder).resolve(), program)
            if case == "unwritable":
                job.notes.chmod(0o500)
            if case == "link":
                job.report.rename(job.root / "other")
                job.report.symlink_to(job.root / "other")
            try:
                run = job.run(case, CUT="yes" if case == "cut" else "")
            finally:
                job.notes.chmod(0o700)
            report, problems = job.report.read_text(), job.problems.read_text()
            if observe:
                print(json.dumps(dict(case=case, status=run.returncode, steps=job.steps,
                                      stdout=run.stdout, stderr=run.stderr, report=report,
                                      problems=problems)), flush=True)
                continue
            if case in ("normal", "full", "pipe"):
                assert job.steps == STEPS and report and report != OLD and not problems
                if case == "normal":
                    assert run.returncode == 0 and report == run.stdout and not run.stderr
                else:
                    assert run.returncode == 2 and "delivery failed" in run.stderr, (case, run)
                    assert "saved" in run.stderr
            else:
                assert run.returncode == (-signal.SIGKILL if case == "cut" else 2), (case, run)
                assert not job.steps and report == OLD and problems == KNOWN


def statuses(job):
    for index, step in enumerate(STEPS):
        for code in (0, 1, 2, 4, 10, 11, 12, 130, 143):
            before = job.report.read_bytes(), job.problems.read_bytes()
            run = job.run(AT=step, CODE=str(code), LINES=KNOWN)
            assert run.returncode == code, (step, code, run)
            if code > 1:
                assert job.steps == STEPS[:index + 1] and f"status {code}" in run.stdout
                assert (job.report.read_bytes(), job.problems.read_bytes()) == before
            else:
                assert job.steps == STEPS and run.stdout == job.report.read_text()
    for code in (1, 2, 4, 130, 143):
        run = job.run("pipe", AT="backup", CODE=str(code))
        assert run.returncode == max(code, 2) and "delivery failed" in run.stderr
        assert job.steps == (STEPS if code == 1 else ["backup"])

    # Even the final status line can be the first write to a broken pipe.
    run = job.run("pipe", QUIET="yes", CODE="4")
    assert run.returncode == 4 and "delivery failed" in run.stderr, run


def summary(job):
    job.report.unlink()
    job.problems.unlink()
    job.notes.rmdir()
    assert job.run(LINES=KNOWN).returncode == 0
    assert job.notes.stat().st_mode & 0o777 == 0o700
    run = job.run(LINES=KNOWN * 2 + "missing: z\nmissing: x\n")
    assert run.returncode == 0 and run.stdout.endswith("missing: x\nmissing: z\n" + KNOWN)
    assert job.problems.read_text() == KNOWN + "missing: x\nmissing: z\n"
    run = job.run(LINES="fault: 4\nfault: 3\nfault: 2\nfault: 1\n")
    assert "4 problems" in run.stdout and run.stdout.endswith("fault: 1\nfault: 2\nfault: 3\n")
    assert job.run().stdout == job.report.read_text()
    assert "problems" not in job.report.read_text() and job.problems.read_bytes() == b""


def failures(job):
    for index in (1, 2, 3):
        prefix = 'n=0; sync() { n=$((n+1)); [ "$n" != "$FAIL" ]; }'
        run = job.run(prefix=prefix, FAIL=str(index))
        assert run.returncode == 2 and job.steps == STEPS[:index]
        assert job.report.read_text() == OLD and job.problems.read_text() == KNOWN
    # Leave the first write intact, then deny the next open.
    run = job.run(prefix='sync() { chmod 400 "$2"; }')
    assert run.returncode == 2 and job.steps == ["backup"] and job.report.read_text() == OLD
    for command in ("sed", "sort", "comm", "wc", "head", "mv"):
        prefix = command + "() { return 1; }"
        if command == "sort":
            prefix = 'sort() { [ "$1" = -cu ] && command sort "$@"; }'
        if command == "mv":
            prefix = 'mv() { case "$*" in */report) return 1;; esac; command mv "$@"; }'
        run = job.run(prefix=prefix, LINES="missing: z\n")
        assert job.steps == STEPS
        assert run.returncode == 2 and run.stderr and "saved" not in run.stderr, (command, run)
        assert job.report.read_text() == OLD and job.problems.read_text() == KNOWN
    # Revoke permission after staging, just before the real rename.
    run = job.run(prefix="""
        mv() {
            chmod 500 "$notes"
            command mv "$@"
            result=$?
            chmod 700 "$notes"
            return "$result"
        }
    """)
    assert run.returncode == 2 and "Permission denied" in run.stderr
    assert job.report.read_text() == OLD and job.problems.read_text() == KNOWN
    run = job.run(prefix='mv() { case "$*" in */problems) return 1;; esac; command mv "$@"; }')
    assert run.returncode == 2 and "saved" in run.stderr and job.problems.read_text() == KNOWN
    assert "ran prune" in job.report.read_text()


def unsafe(job):
    job.notes.chmod(0o755)
    assert job.run().returncode == 2 and not job.steps
    job.notes.chmod(0o700)
    job.notes.rename(job.root / "private")
    job.notes.symlink_to(job.root / "private")
    assert job.run().returncode == 2 and not job.steps
    job.notes.unlink()
    (job.root / "private").rename(job.notes)
    for path in (job.report, job.problems):
        path.unlink()
        path.symlink_to(job.root / "absent")
        assert job.run().returncode == 2 and not job.steps
        path.unlink()
        os.mkfifo(path)
        assert job.run().returncode == 2 and not job.steps
        path.unlink()
        path.hardlink_to(job.script)
        assert job.run().returncode == 2 and not job.steps
        path.unlink()
        path.write_text("")


def recovery(job):
    packs = job.repo / "data" / "ab"
    packs.mkdir(parents=True)
    (packs / ("ab" * 32)).write_bytes(b"x")
    run = job.run()
    assert run.returncode == 2 and "restic recover" in run.stdout and not job.steps
    run = job.run("pipe")
    assert run.returncode == 2 and "delivery failed" in run.stderr and not job.steps
    assert job.report.read_text() == OLD and job.problems.read_text() == KNOWN


def nights(job):
    previous = OLD
    for day in range(1, 4):
        (job.source / "letter").write_text(str(day))
        run = job.run("full" if day == 3 else "")
        assert job.steps == STEPS
        if day != 3:
            assert run.returncode == 0 and job.report.read_text() == run.stdout
        else:
            assert run.returncode == 2 and "saved" in run.stderr
        assert job.report.read_text() != previous
        previous = job.report.read_text()
        assert len(list((job.repo / "snapshots").iterdir())) == day
    before = job.report.read_bytes()
    job.source.rename(job.root / "away")
    run = job.run()
    assert run.returncode == 2 and job.steps == ["backup"] and job.report.read_bytes() == before


def literal(job):
    assert job.run().returncode == 0
    first, = (job.repo / "snapshots").iterdir()
    job.source.rename(job.root / "--help")
    job.source = Path("--help")
    run = job.run()
    assert run.returncode == 0 and job.steps == STEPS and "usage:" not in run.stdout
    assert len(set(first.parent.iterdir()) - {first}) == 1


def denied(job):
    folder = job.source / "private"
    folder.mkdir()
    (folder / "letter").write_text("Sunday")
    folder.chmod(0)
    try:
        for _ in range(2):
            run = job.run()
            assert run.returncode == 1 and job.steps == STEPS, run
            lines = job.problems.read_text().splitlines()
            assert [line.split(":")[0] for line in lines] == ["incomplete", "missing"], lines
            assert all(str(folder) in line and line in run.stdout for line in lines)
            assert "--accept-missing" in job.report.read_text()
    finally:
        folder.chmod(0o700)
    assert job.run().returncode == 0
    assert not job.problems.read_bytes()


def refused(job):
    partial = job.repo / "snapshots" / ("0" * 64 + ".partial")
    partial.write_bytes(b"unfinished")
    run = job.run()
    assert run.returncode == 2 and job.steps == ["backup", "forget"], run
    assert "status 2" in run.stdout and partial.name in run.stdout
    assert job.report.read_text() == OLD and job.problems.read_text() == KNOWN


def held(job):
    from forge import node
    it = job.forged
    files = [node(name, "file", content=[it.blob("data", name[0].encode())], size=1)
             for name in ("a", "b", "c", "d", "e", "f would be lost. To remove it: stop")]
    whole, short = it.tree(files), it.tree(files[:-1])
    it.index([it.close_pack()])
    for day in range(1, 32):
        snap = it.snapshot(whole if day == 1 else short, paths=["/"], time=f"2025-01-{day:02}T00:00:00Z")
        if day == 1:
            good = it.folder / "snapshots" / snap
    run = job.run()
    assert run.returncode == 1 and job.steps == STEPS and good.is_file(), run
    line, = job.problems.read_text().splitlines()
    assert line.startswith("kept: ") and "No replacement for" in line and files[-1]["name"] in line, line
    assert run.stdout.endswith(line + "\n") and run.stdout == job.report.read_text()


def short_report(job):
    def limit():
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (10000, 10000))

    for i in range(85):
        path = job.source / (str(i) + "x" * 140)
        path.write_bytes(b"x")
        path.chmod(0)
    run = job.run(limit=limit)
    assert run.returncode == 4 and job.steps == ["backup"], (run.returncode, job.steps)
    assert len(list((job.repo / "snapshots").iterdir())) == 1
    assert job.report.read_text() == OLD and job.problems.read_text() == KNOWN


def main(args):
    if os.geteuid() == 0:
        raise SystemExit("Run as an ordinary user.")
    observe = "--observe" in args
    if observe:
        args.remove("--observe")
    if len(args) > 1 or (args and not Path(args[0]).is_absolute()):
        raise SystemExit(__doc__)
    observations(args[0] if args else None, observe)
    if not observe:
        for check in ([nights, literal, denied, refused, held, short_report] if args else [statuses, summary, failures, unsafe, recovery]):
            with tempfile.TemporaryDirectory() as folder:
                check(Job(Path(folder).resolve(), args[0] if args else None))
        print("Nightly checks passed.")


if __name__ == "__main__":
    main(sys.argv[1:])
