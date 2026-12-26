"""Compares every block with its standard's own vectors, and on random input with Python's hashlib, base64 and OpenSSL.

Usage: tests/compare.py DRIVER [SEED]. It prints one line for each block and exits with 1 at the first difference.
"""

import base64
import hashlib
import hmac
import json
import pathlib
import random
import subprocess
import sys
import unicodedata
from compression import zstd

DRIVER = sys.argv[1]
SEED = int(sys.argv[2]) if len(sys.argv) > 2 else random.randrange(2**32)
draw = random.Random(SEED)
# The i without a dot is a letter of its own in Turkish, and its capital is the I of all others.
KNOWN_AS_SAME = [["i", "\u0131"]]


def shown(data):
    return data.hex() or "-"


def sizes(largest, count):
    """Every size up to 130, where paddings and last blocks change, and then random ones."""
    return list(range(131)) + [draw.randrange(largest) for _ in range(count)]


def answers(lines):
    text = "".join(line + "\n" for line in lines)
    run = subprocess.run([DRIVER], input=text, capture_output=True, text=True)
    if run.returncode != 0:
        sys.exit(f"the driver ended with {run.returncode}")
    return run.stdout.splitlines()


def check(name, cases):
    lines = [line for line, _ in cases]
    got = answers(lines)
    if len(got) != len(lines):
        sys.exit(f"{name}: {len(got)} answers to {len(lines)} lines")
    for (line, wanted), found in zip(cases, got):
        if found != wanted:
            sys.exit(f"{name}: seed {SEED}\n  {line[:400]}\n  wanted {wanted}\n  found  {found}")
    print(f"{name}: {len(cases)} cases agree")


def vectors():
    cases = []
    for line in (pathlib.Path(__file__).parent / "vectors.txt").read_text().splitlines():
        if line and not line.startswith("#"):
            question, wanted = line.split(" = ")
            cases.append((question, wanted))
    return cases


def pieces_cases():
    """The lengths are those of restic 0.20.0, `backup --force`, into a repository with this polynomial."""
    file = b"".join(hashlib.sha256(i.to_bytes(4, "big")).digest() for i in range(300_000))
    yield f"pieces {0x25B468838DCB75} {file.hex()}", "991522,2936648,3048159,2623671,"
    yield f"pieces {0x25B468838DCB75} {file[991_522:].hex()}", "2936648,3048159,2623671,"
    # No end is sought in the first 512 KiB.
    yield f"pieces {0x25B468838DCB75} {file[: 512 << 10].hex()}", f"{512 << 10},"
    yield f"pieces {0x25B468838DCB75} -", ""
    yield f"pieces {0x25B468838DCB77} 00", "none"


def sha256_cases():
    for size in sizes(5000, 300):
        message = draw.randbytes(size)
        yield f"sha256 {shown(message)}", hashlib.sha256(message).hexdigest()
        block = draw.randbytes(64)
        yield f"sha256_after {shown(block)} {shown(message)}", hashlib.sha256(block + message).hexdigest()


def hmac_cases():
    for size in sizes(1000, 200):
        key, message = draw.randbytes(size), draw.randbytes(draw.randrange(300))
        yield f"hmac {shown(key)} {shown(message)}", hmac.digest(key, message, "sha256").hex()


def pbkdf2_cases():
    for _ in range(200):
        password, salt = draw.randbytes(draw.randrange(1, 100)), draw.randbytes(draw.randrange(100))
        iterations, count = draw.randrange(1, 20), draw.randrange(1, 200)
        key = hashlib.pbkdf2_hmac("sha256", password, salt, iterations, count)
        yield f"pbkdf2 {shown(password)} {shown(salt)} {iterations} {count}", key.hex()


def scrypt_costs():
    # Check the limit without allocating the table. At r = 1 the final step is 128 bytes.
    n = 2**22
    for p in (n - 1, n, n + 1):
        yield f"scrypt_params {n} 1 {p}", "true" if p <= n else "false"
    for r in (7, 8, 9):
        yield f"scrypt_params {2**19} {r} {2**19}", "true" if r <= 8 else "false"
    for settings in ("3 1 1", "2 0 1", "2 1 0", f"2 1 {2**64 - 1}"):
        yield f"scrypt_params {settings}", "false"


def scrypt_cases():
    for _ in range(60):
        password, salt = draw.randbytes(draw.randrange(1, 100)), draw.randbytes(draw.randrange(100))
        n, r, p, count = 2 ** draw.randrange(1, 9), draw.randrange(1, 10), draw.randrange(1, 5), draw.randrange(1, 200)
        key = hashlib.scrypt(password, salt=salt, n=n, r=r, p=p, dklen=count, maxmem=2**30)
        yield f"scrypt {shown(password)} {shown(salt)} {n} {r} {p} {count}", key.hex()
    for n, r, p in [(0, 1, 1), (1, 1, 1), (3, 1, 1), (2, 0, 1), (2, 1, 0), (2**20, 8, 1), (2**63, 2**40, 2**40)]:
        yield f"scrypt 00 00 {n} {r} {p} 32", "none"


def openssl(arguments, message):
    return subprocess.run(["openssl", *arguments], input=message, capture_output=True, check=True).stdout


def aes_cases():
    for _ in range(50):
        for bits in (128, 256):
            key, block = draw.randbytes(bits // 8), draw.randbytes(16)
            encrypted = openssl(["enc", f"-aes-{bits}-ecb", "-nopad", "-K", key.hex()], block)
            yield f"aes{bits} {key.hex()} {block.hex()}", encrypted.hex()


def ctr_cases():
    for size in sizes(3000, 60):
        key, text = draw.randbytes(32), draw.randbytes(size)
        # Every other counter is so near its end that it wraps in the text.
        iv = draw.choice([draw.randbytes(16), b"\xff" * 15 + draw.randbytes(1)])
        encrypted = openssl(["enc", "-aes-256-ctr", "-K", key.hex(), "-iv", iv.hex()], text)
        yield f"aes256_ctr {key.hex()} {iv.hex()} {shown(text)}", encrypted.hex()


def poly1305_cases():
    for size in sizes(1000, 60):
        # OpenSSL reads no empty message for a MAC, and the vectors have one.
        size = max(size, 1)
        key = draw.randbytes(16) + draw.choice([draw.randbytes(16), b"\xff" * 16])
        message = draw.choice([draw.randbytes(size), b"\xff" * size])
        tag = openssl(["mac", "-macopt", f"hexkey:{key.hex()}", "-binary", "-in", "-", "Poly1305"], message)
        yield f"poly1305 {key.hex()} {shown(message)}", tag.hex()

        damaged = bytearray(tag)
        damaged[draw.randrange(16)] ^= 1 << draw.randrange(8)
        yield f"verify {key.hex()} {shown(message)} {tag.hex()}", "true"
        yield f"verify {key.hex()} {shown(message)} {damaged.hex()}", "false"


def base64_cases():
    for size in sizes(400, 100):
        data = draw.randbytes(size)
        text = base64.b64encode(data)
        yield f"from_base64 {shown(text)}", data.hex()

        damaged = bytearray(text or b"=")
        damaged[draw.randrange(len(damaged))] = draw.randrange(256)
        yield f"from_base64 {shown(damaged)}", decoded_base64(bytes(damaged))


def decoded_base64(text):
    """Python accepts texts that no encoder writes, so its answer counts only if it is written the same way."""
    try:
        data = base64.b64decode(text, validate=True)
    except ValueError:
        return "none"
    return data.hex() if base64.b64encode(data) == text else "none"


def some_json(depth):
    kinds = ["null", "true", "number", "text"] + ["list", "object"] * (depth > 0)
    space = draw.choice(["", "", "", " ", "\n\t\r "])
    match draw.choice(kinds):
        case "number":
            number = draw.choice([0, -0.0, draw.randrange(-(10**30), 10**30), draw.random() * 10 ** draw.randrange(-30, 30)])
            text = draw.choice([str(number), str(number).upper()])
        case "text":
            text = some_string()
        case "list":
            text = "[" + ",".join([some_json(depth - 1) for _ in range(draw.randrange(4))]) + space + "]"
        case "object":
            members = [f"{space}{some_string()}{space}:{some_json(depth - 1)}" for _ in range(draw.randrange(4))]
            text = "{" + ",".join(members) + space + "}"
        case word:
            text = word
    return space + text + space


def some_string():
    characters = [draw.choice(["a", '"', "\\", "/", "\n", "\x00", "\x7f", "\u00e9", "\u20ac", "\U0001f600", "\ud800", "u"])
                  for _ in range(draw.randrange(6))]
    text = json.dumps("".join(characters))
    if draw.random() < 0.5 and "\ud800" not in characters:
        text = json.dumps("".join(characters), ensure_ascii=False)
    return text.replace("/", draw.choice(["/", "\\/", "\\u002F"]))


class Number(str):
    pass


def refuse(word):
    raise ValueError(word)


def read_json(text):
    """What Python reads, in the form of the driver. `none` for what RFC 8259 does not have and for half a surrogate pair."""
    try:
        value = json.loads(text.decode(), object_pairs_hook=tuple, parse_int=Number, parse_float=Number,
                           parse_constant=refuse)
        return json_written(value)
    except ValueError:
        return "none"


def json_written(value):
    match value:
        case None:
            return "null"
        case bool():
            return str(value).lower()
        case Number():
            return "#" + value
        case str():
            return "'" + value.encode().hex()
        case list():
            return "[" + "".join(json_written(item) + "," for item in value) + "]"
        case tuple():
            return "{" + "".join(f"{name.encode().hex()}:{json_written(item)}," for name, item in value) + "}"


def json_cases():
    for _ in range(3000):
        text = some_json(4).encode("utf-8")
        yield f"json {shown(text)}", read_json(text)

        damaged = bytearray(text)
        place = draw.randrange(len(damaged))
        kept = draw.randrange(2)
        damaged[place : place + kept] = draw.choice([b"", b",", b"]", b"}", b'"', b"0", b"-", b".", b"e", b"\\", b" ", b"[", b"\xff"])
        yield f"json {shown(damaged)}", read_json(bytes(damaged))
    for depth in (1, 64, 65, 100000):
        text = b"[" * depth + b"]" * depth
        yield f"json {shown(text)}", read_json(text) if depth <= 64 else "none"


def hex_cases():
    for size in sizes(300, 50):
        data = draw.randbytes(size)
        text = data.hex().encode()
        yield f"from_hex {shown(text)}", data.hex()

        damaged = bytearray(text or b"0")
        damaged[draw.randrange(len(damaged))] = draw.randrange(256)
        good = len(damaged) % 2 == 0 and all(byte in b"0123456789abcdef" for byte in damaged)
        yield f"from_hex {shown(damaged)}", damaged.decode() if good else "none"


def some_text():
    """Bytes that a compressor can make something of: words, runs, copies from far back, noise."""
    text = bytearray()
    for _ in range(draw.randrange(1, 40)):
        kind = draw.randrange(4)
        size = draw.choice([1, 20, 300, 5000, 40000])
        if kind == 0:
            text += b"".join(draw.choice([b"name", b"content", b"mode", b'":"', b"0", b"7f"]) for _ in range(size // 4))
        elif kind == 1:
            text += draw.randbytes(1) * size
        elif kind == 2 and text:
            start = draw.randrange(len(text))
            text += text[start : start + size]
        else:
            text += draw.randbytes(size // 10)
    return bytes(text)


def some_frame(text):
    options = {
        zstd.CompressionParameter.compression_level: draw.choice([-5, 1, 3, 9, 19]),
        zstd.CompressionParameter.checksum_flag: draw.randrange(2),
        zstd.CompressionParameter.window_log: draw.randrange(10, 24),
    }
    if draw.randrange(2):
        return zstd.compress(text, options=options)
    writer = zstd.ZstdCompressor(options=options)
    return b"".join(writer.compress(text[at : at + 30000]) for at in range(0, len(text), 30000)) + writer.flush()


def zstd_cases():
    for _ in range(300):
        text = some_text()
        frame = some_frame(text)
        yield f"unzstd {len(text)} {frame.hex()}", shown(text) if text else ""
        if text:
            yield f"unzstd {len(text) - 1} {frame.hex()}", "none"
        yield f"unzstd {2 * len(text)} {frame.hex()}{frame.hex()}", (text + text).hex()
        cut = draw.randrange(1, len(frame))
        yield f"unzstd {len(text)} {frame[:cut].hex()}", "none"


def check_damaged_frames(count):
    """A damaged frame may still have a meaning, but then it has to be the one that libzstd finds."""
    frames = []
    for _ in range(count):
        frame = bytearray(some_frame(some_text()[: draw.choice([10, 300, 50000])]))
        for _ in range(draw.choice([1, 1, 3])):
            frame[draw.randrange(len(frame))] ^= 1 << draw.randrange(8)
        frames.append(bytes(frame))

    refused = 0
    for frame, found in zip(frames, answers([f"unzstd {1 << 24} {frame.hex()}" for frame in frames]), strict=True):
        if found == "none":
            refused += 1
        elif found != zstd.decompress(frame).hex():
            sys.exit(f"damaged zstd: seed {SEED}\n  {frame.hex()}")
    print(f"damaged zstd: {refused} of {count} refused, the others as in libzstd")


def check_every_letter():
    """Two characters must be the same for `find` where Unicode's full case folding says so, which is `str.casefold`, and nowhere
    else but where that is known. Characters that Python's Unicode does not have yet are left out."""
    folded = {letter: letter.casefold() for letter in map(chr, range(0x110000)) if unicodedata.category(letter) not in ("Cn", "Cs")}
    texts = list(folded.keys() | set(folded.values()))
    ours = dict(zip(texts, answers([f"without_case {text.encode().hex()}" for text in texts]), strict=True))
    apart = [letter for letter, text in folded.items() if ours[letter] != ours[text]]
    together = {}
    for text in set(folded.values()):
        together.setdefault(ours[text], []).append(text)
    more = sorted(sorted(texts) for texts in together.values() if len(texts) > 1)
    if apart or more != KNOWN_AS_SAME:
        sys.exit(f"case: kept apart, but the same in Unicode: {apart}\nthe same, but apart in Unicode: {more}")
    print(f"case: {len(folded)} characters agree with Unicode {unicodedata.unidata_version}, but for {more}")


check("the standards' vectors", vectors())
check_every_letter()
check("pieces", list(pieces_cases()))
check("SHA-256", list(sha256_cases()))
check("HMAC", list(hmac_cases()))
check("PBKDF2", list(pbkdf2_cases()))
check("scrypt cost", list(scrypt_costs()))
check("scrypt", list(scrypt_cases()))
check("AES", list(aes_cases()))
check("AES-256-CTR", list(ctr_cases()))
check("Poly1305", list(poly1305_cases()))
check("JSON", list(json_cases()))
check("Base64", list(base64_cases()))
check("hexadecimal", list(hex_cases()))
check("zstd", list(zstd_cases()))
check_damaged_frames(3000)
