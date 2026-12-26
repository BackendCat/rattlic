"""Run with Python, cryptography and the path to the proved ctr test binary."""

from pathlib import Path
from random import Random
from struct import pack
import subprocess
import sys
from tempfile import TemporaryDirectory

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes


def examples():
    # FIPS 197, appendix C.3. A block of zeros exposes the encrypted counter.
    yield bytes(range(32)), bytes.fromhex("00112233445566778899aabbccddeeff"), bytes(16), bytes.fromhex(
        "8ea2b7ca516745bfeafc49904b496089"
    )

    # SP 800-38A, F.5.5.
    key = bytes.fromhex("603deb1015ca71be2b73aef0857d7781 1f352c073b6108d72d9810a30914dff4")
    text = bytes.fromhex(
        "6bc1bee22e409f96e93d7e117393172a ae2d8a571e03ac9c9eb76fac45af8e51"
        "30c81c46a35ce411e5fbc1191a0a52ef f69f2445df4f9b17ad2b417be66c3710"
    )
    encrypted = bytes.fromhex(
        "601ec313775789a5b7a7f504bbf3d228 f443e3ca4d62b59aca84e990cacaf5c5"
        "2b0930daa23de94ce87017ba2d84988d dfc9c58db67aada613c2dd08457941a6"
    )
    yield key, bytes(range(240, 256)), text, encrypted


def cases():
    yield from examples()
    random = Random(197)

    def comparison(size, iv):
        key = random.randbytes(32)
        text = random.randbytes(size)
        cipher = Cipher(algorithms.AES(key), modes.CTR(iv)).encryptor()
        return key, iv, text, cipher.update(text) + cipher.finalize()

    sizes = list(range(66))
    for border in [80, 96, 112, 128, 192, 256, 512, 4096]:
        sizes.extend([border - 1, border, border + 1])
    for width in [8, 16, 32, 64, 96, 128]:
        for distance in [1, 2, 3, 4, 5]:
            iv = ((1 << width) - distance).to_bytes(16, "big")
            for size in sizes:
                yield comparison(size, iv)
    for _ in range(10000):
        yield comparison(random.randrange(2049), random.randbytes(16))


def run(program):
    with TemporaryDirectory() as folder:
        source = Path(folder, "cases")
        target = Path(folder, "results")
        expected = []
        with source.open("wb") as records:
            for key, iv, text, encrypted in cases():
                padding = (len(expected) - records.tell() - 57) % 32
                records.write(key + iv + pack("<IIB", len(text), 1, padding) + bytes(padding) + text)
                expected.append(encrypted)

        subprocess.run([program, source, target], check=True, timeout=120)
        with target.open("rb") as answers:
            for index, encrypted in enumerate(expected):
                if answers.read(len(encrypted)) != encrypted:
                    sys.exit(f"wrong ciphertext for case {index} of length {len(encrypted)}")
            if answers.read(1):
                sys.exit("unexpected trailing output")
        print(f"{len(expected)} AES-256-CTR cases passed")


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(strict=True))
