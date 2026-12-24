"""Runs a command in which one system call always fails.

Usage: failing_call.py NUMBER ERROR ARGUMENT LEAST COMMAND... It fails if its argument with the number ARGUMENT, of which the
low 32 bits count, is LEAST or more.
"""

import ctypes
import os
import struct
import sys

NO_NEW_PRIVILEGES, SET_SECCOMP, FILTER = 38, 22, 2
LOAD, JUMP_IF_EQUAL, JUMP_IF_LEAST, RETURN = 0x20, 0x15, 0x35, 0x06
ALLOW, FAIL = 0x7FFF0000, 0x00050000

number, error, argument, least = map(int, sys.argv[1:5])
steps = [
    (LOAD, 0, 0, 0),
    (JUMP_IF_EQUAL, 0, 3, number),
    (LOAD, 0, 0, 16 + 8 * argument),
    (JUMP_IF_LEAST, 0, 1, least),
    (RETURN, 0, 0, FAIL | error),
    (RETURN, 0, 0, ALLOW),
]
code = ctypes.create_string_buffer(b"".join(struct.pack("HBBI", *step) for step in steps))
program = ctypes.create_string_buffer(struct.pack("HxxxxxxP", len(steps), ctypes.addressof(code)))
libc = ctypes.CDLL(None, use_errno=True)
if libc.prctl(NO_NEW_PRIVILEGES, 1, 0, 0, 0) or libc.prctl(SET_SECCOMP, FILTER, ctypes.byref(program)):
    sys.exit(f"the filter is refused: {os.strerror(ctypes.get_errno())}")
os.execv(sys.argv[5], sys.argv[5:])
