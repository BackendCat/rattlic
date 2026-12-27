"""Runs a command, and does something at the moment when it makes a certain system call."""

import array  # `send_fds` loads it, and must not open a file once the calls are watched.
import ctypes
import fcntl
import os
import select
import socket
import struct
import subprocess

NO_NEW_PRIVILEGES, SECCOMP, SET_FILTER, NEW_LISTENER = 38, 317, 1, 8
LOAD, JUMP_IF_EQUAL, RETURN = 0x20, 0x15, 0x06
ALLOW, NOTIFY = 0x7FFF0000, 0x7FC00000
RECEIVE, ANSWER, GO_ON = 0xC0502100, 0xC0182101, 1
# How often it is asked whether a call that waits may go on, in milliseconds.
GLANCE = 50
# The program shields its memory with it, also from us. So that isn't done, and the program hears that it was.
PRCTL = 157

libc = ctypes.CDLL(None, use_errno=True)


def listen(numbers):
    """From here on, this process waits at each such call for an answer by the descriptor that this gives."""
    jumps = [(JUMP_IF_EQUAL, len(numbers) - i, 0, number) for i, number in enumerate(numbers)]
    steps = [(LOAD, 0, 0, 0), *jumps, (RETURN, 0, 0, ALLOW), (RETURN, 0, 0, NOTIFY)]
    code = ctypes.create_string_buffer(b"".join(struct.pack("HBBI", *step) for step in steps))
    program = ctypes.create_string_buffer(struct.pack("HxxxxxxP", len(steps), ctypes.addressof(code)))
    libc.prctl(NO_NEW_PRIVILEGES, 1, 0, 0, 0)
    listener = libc.syscall(SECCOMP, SET_FILTER, NEW_LISTENER, program)
    if listener < 0:
        raise OSError(ctypes.get_errno(), "the filter is refused")
    return listener


def text_at(process, address):
    """The string that an argument of the call points to."""
    with open(f"/proc/{process}/mem", "rb") as memory:
        memory.seek(address)
        return memory.read1(4096).split(b"\0")[0]


def path_of(process, descriptor, name=0):
    folder = os.readlink(f"/proc/{process}/fd/{descriptor}")
    return os.path.join(folder, os.fsdecode(text_at(process, name))) if name else folder


def watched(command, number, action, given=b""):
    """`action` gets the process and the call's six arguments. It gives the number of the error that the call shall end with, or
    None if it shall go on, or a function: then the call waits until that is true, and other threads go on. The answer is that of
    `subprocess.run`."""
    return watched_calls(command, [number], lambda number, *call: action(*call), given)


def watched_calls(command, numbers, action, given=b""):
    """The same for several system calls. `action` gets the call's number first. The process is the thread that makes the call."""
    ours, its = socket.socketpair()

    def start():
        listener = listen([PRCTL, *numbers])
        socket.send_fds(its, [b"x"], [listener])
        os.close(listener)

    # Without close_range, Python may list /proc/self/fd after start. Waiting there on
    # openat or getdents64 would block Popen before the parent can answer. Python fds default to CLOEXEC.
    with subprocess.Popen(command, close_fds=217 not in numbers and 257 not in numbers, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, preexec_fn=start) as run:
        its.close()
        [listener] = socket.recv_fds(ours, 1, 1)[1]
        ours.close()
        # What it gets is small, so that no pipe fills up.
        run.stdin.write(given)
        run.stdin.close()
        poll = select.poll()
        poll.register(listener, select.POLLIN)
        waiting = {}

        def answer(notice, error):
            fcntl.ioctl(listener, ANSWER, struct.pack("QqiI", notice, 0, -(error or 0), GO_ON if error is None else 0))

        while not (events := poll.poll(GLANCE)) or events[0][1] & select.POLLIN:
            try:
                if events:
                    call = bytearray(80)
                    fcntl.ioctl(listener, RECEIVE, call)
                    notice, process = struct.unpack_from("QI", call)
                    [number] = struct.unpack_from("i", call, 16)
                    error = 0 if number == PRCTL else action(number, process, *struct.unpack_from("6Q", call, 32))
                    if callable(error):
                        waiting[notice] = error
                    else:
                        answer(notice, error)
                for notice in [notice for notice, may_go_on in waiting.items() if may_go_on()]:
                    del waiting[notice]
                    answer(notice, None)
            except FileNotFoundError:
                pass  # The process was killed meanwhile.
        os.close(listener)
        output, errors = run.stdout.read(), run.stderr.read()
    return subprocess.CompletedProcess(command, run.returncode, output, errors)
