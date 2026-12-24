"""Opens repositories that the installed restic makes, and compares what is read with what restic says.

Usage: tests/repositories.py DRIVER SNAPSHOT_STORE. The repositories are made in a temporary folder.
"""

import base64
import hashlib
import json
import os
import pathlib
import subprocess
import sys
import tempfile

DRIVER, SNAPSHOT_STORE = sys.argv[1:]
PASSWORDS = ["right horse", "пароль с пробелом", "x" * 200]


def restic(folder, password, *arguments):
    environment = os.environ | {"RESTIC_PASSWORD": password, "RESTIC_REPOSITORY": str(folder)}
    run = subprocess.run(["restic", "--no-cache", *arguments], env=environment, capture_output=True, text=True, check=True)
    return run.stdout


def driver(line):
    return subprocess.run([DRIVER], input=line + "\n", capture_output=True, text=True, check=True).stdout.strip()


def expect(what, found, wanted):
    if found != wanted:
        sys.exit(f"{what}: wanted {wanted}, found {found}")


def program(*arguments, password=PASSWORDS[0]):
    environment = {name: value for name, value in os.environ.items() if not name.startswith("RESTIC_")}
    command = [SNAPSHOT_STORE, *map(str, arguments)]
    return subprocess.run(command, env=environment, input=password + "\n", capture_output=True, text=True)


def expect_opens(folder, password, answer):
    run = program("snapshots", folder, password=password)
    refused = run.returncode == 2 and "opens none" in run.stderr
    found = "opens" if run.returncode == 0 else "refused" if refused else "damaged" if run.returncode == 2 else run.returncode
    expect(f"{folder.name} with {password[:20]!r}", found, answer)


def replace_key(folder, change):
    """Leaves one key file, changed, under the name that is its hash."""
    old, *others = (folder / "keys").iterdir()
    content = change(old.read_bytes())
    for file in (old, *others):
        file.unlink()
    (folder / "keys" / hashlib.sha256(content).hexdigest()).write_bytes(content)


def with_setting(name, value):
    return lambda content: json.dumps(json.loads(content) | {name: value}).encode()


def listed(blobs):
    return "".join(
        f"{blob['type']} {blob['id']} {blob['offset']} {blob['length']} {blob.get('uncompressed_length', 0)};" for blob in blobs
    )


def check_blobs(folder, keys):
    """Compares each index, pack header and blob with what restic reads."""
    for file in (folder / "index").iterdir():
        text = driver(f"open_file {keys} {file.read_bytes().hex()}")
        packs = json.loads(restic(folder, PASSWORDS[0], "cat", "index", file.name))["packs"]
        expect("the index", driver(f"read_index {text}"), "".join(f"{pack['id']} {listed(pack['blobs'])}" for pack in packs))

        for pack in packs:
            content = (folder / "data" / pack["id"][:2] / pack["id"]).read_bytes()
            header_length = int.from_bytes(content[-4:], "little")
            expect("a header", driver(f"open_header {keys} {content[-4 - header_length:-4].hex()}"), listed(pack["blobs"]))
            for blob in pack["blobs"]:
                sealed = content[blob["offset"] : blob["offset"] + blob["length"]]
                question = f"open_blob {keys} {blob['id']} {blob.get('uncompressed_length', '-')} {sealed.hex()}"
                expect("the name of a blob", hashlib.sha256(bytes.fromhex(driver(question))).hexdigest(), blob["id"])

                other = hashlib.sha256(b"other").hexdigest()
                expect("another name", driver(question.replace(blob["id"], other)), "none")


def check_version(parent, version):
    folder = parent / f"version {version}"
    restic(folder, PASSWORDS[0], "init", "--repository-version", str(version))
    for password in PASSWORDS[1:]:
        new = parent / "password"
        new.write_text(password + "\n")
        restic(folder, PASSWORDS[0], "key", "add", "--new-password-file", str(new))

    for password in PASSWORDS:
        expect_opens(folder, password, "opens")
    for password in ["wrong horse", "right hors", "right horse ", ""]:
        expect_opens(folder, password, "refused")

    master = json.loads(restic(folder, PASSWORDS[0], "cat", "masterkey"))
    parts = [base64.b64decode(text).hex() for text in (master["encrypt"], master["mac"]["k"], master["mac"]["r"])]
    answers = {
        driver(f"open_key_file {password.encode().hex()} {file.read_bytes().hex()}")
        for password in PASSWORDS
        for file in (folder / "keys").iterdir()
    }
    expect("the keys", answers, {"".join(parts), "refused"})

    source = parent / "source"
    source.mkdir(exist_ok=True)
    (source / "text").write_text("a line that repeats\n" * 1000)
    (source / "noise").write_bytes(os.urandom(3_000_000))
    (source / "empty").write_bytes(b"")
    restic(folder, PASSWORDS[0], "backup", str(source))
    check_blobs(folder, " ".join(parts))

    sealed = (folder / "config").read_bytes()
    config = json.loads(bytes.fromhex(driver(f"unseal {' '.join(parts)} {sealed.hex()}")))
    expect("the config", config, json.loads(restic(folder, PASSWORDS[0], "cat", "config")))
    changed = sealed[:-1] + bytes([sealed[-1] ^ 1])
    expect("a changed config", driver(f"unseal {' '.join(parts)} {changed.hex()}"), "none")
    expect("a short config", driver(f"unseal {' '.join(parts)} {sealed[:31].hex()}"), "none")

    replace_key(folder, lambda content: content)
    for change in [with_setting("N", 1 << 40), with_setting("N", 32767), with_setting("r", 0), with_setting("kdf", "argon2"),
                   with_setting("salt", "x"), with_setting("p", "11"), lambda content: content[:-1], lambda content: b""]:
        damaged = parent / "damaged"
        subprocess.run(["cp", "-r", str(folder), str(damaged)], check=True)
        replace_key(damaged, change)
        expect_opens(damaged, PASSWORDS[0], "damaged")
        next((damaged / "keys").iterdir()).write_bytes(b"{}")
        expect_opens(damaged, PASSWORDS[0], "damaged")
        subprocess.run(["rm", "-r", str(damaged)], check=True)
    print(f"version {version}: passwords, keys, config, index, packs and blobs agree with restic")


with tempfile.TemporaryDirectory() as parent:
    for version in (1, 2):
        check_version(pathlib.Path(parent), version)
