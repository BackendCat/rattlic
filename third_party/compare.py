"""Takes the clauses that we added out of the copied decoder, and compares what is left with the SHA-256 of the originals.

Usage: third_party/compare.py. The names and hashes are those of the list in the README beside this file.
"""

import hashlib
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).parent
ROW = re.compile(r"\| `(zstd_decoder/[^`]*)` \| `([^`]*)`, (unchanged|clauses added) \| ([0-9a-f]{64}) \|")
CLAUSE = re.compile(r"^ *(?:requires|ensures)\b")


def without_clauses(text, is_ours):
    """The clauses stand on lines of their own, between a function's head and a line with its opening brace."""
    lines = []
    depth = 0
    has_removed = False
    for line in text.replace("\n#![dialect(Rust)]\n", "", 1).split("\n"):
        if depth > 0 or (CLAUSE.match(line) and is_ours(line)):
            depth += line.count("{") - line.count("}")
            has_removed = True
        elif has_removed and line.strip() == "{" and not CLAUSE.match(lines[-1]):
            lines[-1] += " {"
            has_removed = False
        else:
            lines.append(line)
            has_removed = has_removed and bool(CLAUSE.match(line))
    return "\n".join(lines)


rows = ROW.findall((HERE / "README.md").read_text())
for copy, original, state, wanted in rows:
    content = (HERE / copy).read_bytes()
    if state == "clauses added":
        # This original has clauses of its own.
        is_ours = (lambda line: "etreat" in line) if original.endswith(".rt") else (lambda line: True)
        content = without_clauses(content.decode(), is_ours).encode()
    if hashlib.sha256(content).hexdigest() != wanted:
        sys.exit(f"{copy} differs from the original {original}")
print(f"{len(rows)} files have the text of their originals")
