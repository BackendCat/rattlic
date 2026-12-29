"""On a terminal, `init` finds a mistake in the password, nothing of that is shown, and a backup says how far it is.

Usage: tests/terminal.py PROGRAM
"""

import os
import pathlib
import pty
import re
import resource
import signal
import subprocess
import tempfile
import termios
import time

from helpers import PASSWORD, PROGRAM, expect, program, restic

HERE = pathlib.Path(__file__).parent
WRAPPER = str(HERE.parent / "programs" / "rattlic" / "rattlic.sh")
PROMPTS = (b"password: ", b"once more: ")
HOLES = 3 << 30
# A backup says how far it is after three seconds. One that took longer than this, with the time to open, must have said it.
SILENCE = 8


def on_terminal(command, typed, prompts=PROMPTS, **variables):
    """Types each line when it is asked for. Gives the status and all that the terminal showed."""
    environment = {name: value for name, value in os.environ.items() if not name.startswith("RESTIC_")}
    process, terminal = pty.fork()
    if process == 0:
        # Whoever starts this script in the background has them ignored, and Ctrl+C would do nothing.
        for number in (signal.SIGINT, signal.SIGHUP, signal.SIGQUIT):
            signal.signal(number, signal.SIG_DFL)
        signal.alarm(100)
        os.execvpe(command[0], [str(part) for part in command], environment | {"RATTLIC": PROGRAM} | variables)
    shown, seen = b"", 0
    typed = list(typed)
    while True:
        try:
            shown += os.read(terminal, 4096)
        except OSError:  # The other end is closed.
            break
        if typed and shown[seen:].endswith(prompts):
            seen = len(shown)
            os.write(terminal, typed.pop(0))
    expect("echo after the program", bool(termios.tcgetattr(terminal)[3] & termios.ECHO), True)
    os.close(terminal)
    expect("what was not asked for", typed, [])
    return os.waitstatus_to_exitcode(os.waitpid(process, 0)[1]), shown


def check_shield(parent):
    """The kernel keeps what belongs to a process from its own user if it writes no core file of it."""
    repository = parent / "for the shield"
    expect("init", program("init", repository).returncode, 0)
    environment = {name: value for name, value in os.environ.items() if not name.startswith("RESTIC_")}
    with subprocess.Popen([PROGRAM, "snapshots", repository], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=environment) as process:
        # It asks for the password, so it is behind its first step.
        while open(f"/proc/{process.pid}/stat").read().split(") ")[1][0] != "S":
            time.sleep(0.01)
        expect("whose the memory is", os.getuid() == 0 or os.stat(f"/proc/{process.pid}/mem").st_uid == 0, True)
        process.communicate(PASSWORD.encode())
    expect("the status behind the shield", process.returncode, 0)
    print("memory: no core file, and no other program of the user reads it")


def check_progress(parent):
    """One line is written over while a file is read, and is gone before the report. Without a terminal there is none."""
    repository, source = parent / "for progress", parent / "source"
    expect("init", program("init", repository).returncode, 0)
    source.mkdir()
    (source / "a").write_bytes(b"small")
    # Holes take no room, and all their pieces are the same, so how long reading takes depends much on the machine.
    # They grow until it takes some seconds.
    limit, _ = resource.getrlimit(resource.RLIMIT_FSIZE)
    for size in (HOLES, 4 * HOLES, 16 * HOLES):
        count = 1 if limit == resource.RLIM_INFINITY or limit >= size else -(-size // limit)
        for i in range(count):
            with open(source / f"holes{i}", "wb") as file:
                file.truncate(size // count)
        began = time.monotonic()
        status, shown = on_terminal([PROGRAM, "backup", repository, source], [], RESTIC_PASSWORD=PASSWORD)
        if b"read so far" in shown:
            break
        expect("a long backup that says nothing", (status, time.monotonic() - began < SILENCE), (0, True))
    total = count * (size // count) + 5
    told = [int(count) for count in re.findall(rb"\r[0-9]+ files? with (\d+) bytes read so far\x1b\[K", shown)]
    *_, before, report = shown.split(b"\r\x1b[K")
    expect("a backup on a terminal", (status, len(told) > 0, told == sorted(told), told[-1:] <= [total]), (0, True, True, True))
    expect("the report", (b"so far" in report, report.startswith(b"%d files with %d bytes" % (count + 1, total))), (False, True))
    run = program("backup", repository, source)
    expect("a backup without a terminal", (run.returncode, run.stderr), (0, b""))
    # Give the terminal interrupt to Bash, the wrapper and the child together.
    # Bash continues after an ordinary exit 130. It stops after a death by SIGINT.
    script = '[ -x "$1" ] && "${1:?}" backup "$2" "$3"\necho continued'
    status, shown = on_terminal(["/bin/bash", "--norc", "-c", script, "job", WRAPPER, repository, source],
                                [b"\x03"], (b"bytes read so far\x1b[K",), RESTIC_PASSWORD=PASSWORD)
    expect("interrupted shell", (status, b"continued" in shown, b"no new snapshot" in shown),
           (-signal.SIGINT, False, True))
    expect("lock released", list((repository / "locks").iterdir()), [])
    print(f"a backup on a terminal says {len(told)} times how far it is")


def check_long_lines(parent):
    """Linux can drop the end of the line and still give the reader a newline."""
    limit = b"x" * 4095
    for number, (typed, variables) in enumerate([
        ([limit + b"extra\n"], {"RESTIC_PASSWORD": limit.decode()}),
        ([limit + b"\n"], {}),
        ([limit + b"extra\n"], {}),
        ([b"ok\n", limit + b"\n"], {}),
    ]):
        repo = parent / str(number)
        status, message = on_terminal([WRAPPER, "init", repo], typed, **variables)
        expect(f"possibly cut line {number}", (status, repo.exists(), b"RESTIC_PASSWORD_FILE" in message), (2, False, True))

    short = limit[:-1] + b"\n"
    repo = parent / "just below"
    expect("one byte less", on_terminal([WRAPPER, "init", repo], [short, short])[0], 0)
    file = parent / "long"
    file.write_bytes(limit + b"\n")
    repo = parent / "from file"
    expect("long line from a file", on_terminal([WRAPPER, "init", repo], [], RESTIC_PASSWORD_FILE=str(file))[0], 0)
    expect("open as before", on_terminal([WRAPPER, "snapshots", repo], [limit + b"\n"])[0], 0)


with tempfile.TemporaryDirectory() as parent:
    parent = pathlib.Path(parent)
    check_long_lines(parent)
    check_shield(parent)
    check_progress(parent)
    repository = parent / "repository"

    def init(*typed, command=WRAPPER, **variables):
        status, shown = on_terminal([command, "init", repository], typed, **variables)
        return status, repository.exists(), shown

    for what, wanted, (status, is_made, shown) in [
        ("two passwords that differ", b"this is not the first one, so nothing was made", init(b"secret\n", b"secrte\n")),
        ("a mistake in the variable", b"this is not the one in RESTIC_PASSWORD, so nothing was made", init(b"secret\n", RESTIC_PASSWORD="secrte")),
        ("a terminal that shows it", b"Run `rattlic.sh`", init(command=PROGRAM)),
        ("the same with the variable", b"Run `rattlic.sh`", init(command=PROGRAM, RESTIC_PASSWORD="secret")),
        ("no password", b"the password is empty", init(b"\n")),
        ("Ctrl+C at the question", b"password: ", init(b"\x03")),
    ]:
        expect(what, (status == (-signal.SIGINT if what.startswith("Ctrl+C") else 2), is_made, wanted in shown, b"secr" in shown), (True, False, True, False))

    status, is_made, shown = init(b"\x1c")
    expect("Ctrl+\\ at the question", (status, is_made, b"password: " in shown), (131, False, True))
    status, is_made, shown = init(b"secret\n", b"secret\n")
    last = b"Without this password nobody can open the backup. Keep it where you can get it even if this computer is gone and the backup is still locked."
    expect("init", (status, is_made, shown.splitlines()[-1], b"secret" in shown), (0, True, last, False))
    restic(repository, "check", password="secret")
    expect("one question for the others", on_terminal([WRAPPER, "snapshots", repository], [b"secret\n"])[0], 0)
    expect("the status", on_terminal([WRAPPER, "snapshots", repository], [b"secrte\n"])[0], 12)

    file = parent / "password"
    file.write_text("secret\n")
    for variables in ({"RESTIC_PASSWORD": "secret"}, {"RESTIC_PASSWORD_FILE": str(file)}):
        repository = parent / f"with {next(iter(variables))}"
        typed = [b"secret\n"] if "RESTIC_PASSWORD" in variables else []
        expect(f"init with {variables}", init(*typed, **variables)[:2], (0, True))
    print("passwords: init asks on every terminal and finds a mistake, and nothing that is typed is shown")
