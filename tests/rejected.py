"""Check that partial results cannot silently disappear. Run from the checkout with python3 tests/rejected.py."""

from pathlib import Path
import subprocess
import sys
import tempfile

# Build separately so an unrelated diagnostic cannot mask a regression.
CALLER = """
use reader::Reader;
use std::{io::{self, Write}, ops::ControlFlow, path::Path};

fn main() {
    let r = Reader::open(Path::new("repo"), b"example").unwrap();
    let id = std::env::args().nth(1).unwrap();
    let root = Path::new("/");
    BODY
}
"""
BREAK = """r.inventory(&id, root, |e| {
        println!("{:?}", e.path);
        ControlFlow::Break(())
    }).unwrap()"""
STREAM = 'r.stream(&id, Path::new("/file"), |piece| io::stdout().write_all(piece.bytes()))'
LOST = "a value that can't be dropped is lost here"
CASES = [
    ("handled", BREAK + ".require().unwrap(); let reader::Receipt(n) = " + STREAM + '.unwrap(); println!("{n}");', None),
    ("catalog", "r.snapshots();", LOST),
    ("folder", "r.folder(&id, root).unwrap();", LOST),
    ("tree", "r.tree(&id, root, 1).unwrap();", LOST),
    ("break", BREAK + ";", LOST),
    ("stream", STREAM + ";", LOST),
    ("receipt", STREAM + ".unwrap();", LOST),
    ("one page", """let pages = r.tree(&id, root, 1).unwrap().require().unwrap();
    for e in pages.page(0).unwrap() { println!("{:?}", e.name); }""", "Iterator"),
    ("borrow", """let mut paths = Vec::new();
    r.inventory(&id, root, |e| {
        paths.push((e.path, e.reported_size));
        ControlFlow::Continue(())
    }).unwrap().require().unwrap();
    for (p, n) in paths { println!("{:?} {:?}", p, n); }""", "lifetime"),
]

# A temporary package keeps the failing targets out of a normal build of //...
with tempfile.TemporaryDirectory(dir=Path.cwd(), prefix="rejected_") as tmp:
    package = Path(tmp)
    (package / "BUILD.bazel").write_text('''load("@rattle//bazel:rules.bzl", "rattle_binary")
rattle_binary(name = "caller", deps = ["@rattlic//reader", "@rattle//library/std"])
''')
    (package / "src").mkdir()
    for case, body, wanted in CASES:
        (package / "src/main.rs").write_text(CALLER.replace("BODY", body))
        build = subprocess.run([*(sys.argv[1:] or ["bazel"]), "build", f"//{package.name}:caller"],
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=600)
        errors = [line for line in build.stdout.splitlines() if line.startswith("error:")]
        if wanted is None:
            passed = build.returncode == 0
        else:
            passed = build.returncode != 0 and any(wanted in error for error in errors)
        if not passed:
            sys.exit(f"{case} expected {wanted!r}, status {build.returncode}\n{build.stdout}")
        print(case, errors[0] if errors else "compiled", flush=True)
