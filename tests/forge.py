"""Writes repositories in restic's format, with any content. It takes its cryptography from Python's `cryptography`."""

import base64
import hashlib
import json
import os

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.poly1305 import Poly1305

ENCRYPTION, NONCE_KEY, R = b"e" * 32, b"k" * 16, b"r" * 16
MASTER = ENCRYPTION + NONCE_KEY + R


def seal(text, keys=MASTER):
    nonce = os.urandom(16)
    encryptor = Cipher(algorithms.AES(keys[:32]), modes.CTR(nonce)).encryptor()
    encrypted = encryptor.update(text) + encryptor.finalize()
    pad = Cipher(algorithms.AES(keys[32:48]), modes.ECB()).encryptor().update(nonce)
    return nonce + encrypted + Poly1305.generate_tag(keys[48:] + pad, encrypted)


def name_of(content):
    return hashlib.sha256(content).hexdigest()


def key_file(password, master=MASTER):
    """Takes little work to open, so that a test can open it often."""
    encode = lambda data: base64.b64encode(data).decode()
    salt = os.urandom(64)
    derived = hashlib.scrypt(password.encode(), salt=salt, n=2, r=1, p=1, dklen=64)
    keys = {"mac": {"k": encode(master[32:48]), "r": encode(master[48:])}, "encrypt": encode(master[:32])}
    data = encode(seal(json.dumps(keys).encode(), derived))
    return json.dumps({"kdf": "scrypt", "N": 2, "r": 1, "p": 1, "salt": encode(salt), "data": data}).encode()


def write_named(folder, content):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / name_of(content)).write_bytes(content)
    return name_of(content)


def node(name, kind, **more):
    return {"name": name, "type": kind, "mode": 0o755, "mtime": "2026-01-02T03:04:05Z"} | more


class Forged:
    def __init__(self, folder, password):
        self.folder, self.blobs, self.pack = folder, [], b""
        for name in ("data", "index", "snapshots", "keys", "locks"):
            (folder / name).mkdir(parents=True)
        write_named(folder / "keys", key_file(password))
        config = {"version": 2, "id": "0" * 64, "chunker_polynomial": "25b468838dcb75"}
        (folder / "config").write_bytes(seal(json.dumps(config).encode()))

    def blob(self, kind, content):
        """Adds a blob that is not compressed, and gives its name."""
        sealed = seal(content)
        self.blobs.append({"id": name_of(content), "type": kind, "offset": len(self.pack), "length": len(sealed)})
        self.pack += sealed
        return self.blobs[-1]["id"]

    def tree(self, nodes):
        return self.blob("tree", json.dumps({"nodes": nodes}).encode() + b"\n")

    def finish(self, tree, change=lambda blobs: blobs):
        """Writes the pack, the index, whose blobs `change` may alter, and a snapshot of the tree."""
        header = b"".join(
            bytes([blob["type"] == "tree"]) + blob["length"].to_bytes(4, "little") + bytes.fromhex(blob["id"]) for blob in self.blobs
        )
        content = self.pack + seal(header) + (len(header) + 32).to_bytes(4, "little")
        pack = write_named(self.folder / "data" / name_of(content)[:2], content)
        index = {"packs": [{"id": pack, "blobs": change([dict(blob) for blob in self.blobs])}]}
        write_named(self.folder / "index", seal(json.dumps(index).encode()))
        snapshot = {"time": "2026-01-02T03:04:05Z", "tree": tree, "paths": ["/x"], "hostname": "h", "username": "u"}
        write_named(self.folder / "snapshots", seal(json.dumps(snapshot).encode()))
