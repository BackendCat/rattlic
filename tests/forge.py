"""Writes repositories in restic's format, with any content. It takes its cryptography from Python's `cryptography`."""

import base64
import datetime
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


def unseal(content, keys=MASTER):
    """Doesn't look at the tag."""
    return Cipher(algorithms.AES(keys[:32]), modes.CTR(content[:16])).decryptor().update(content[16:-16])


def after_restart(lock, minutes=31):
    """What a lock looks like when its machine has started anew: another boot, and so long ago."""
    value = json.loads(unseal(lock))
    value["time"] = (datetime.datetime.now(datetime.UTC) - datetime.timedelta(minutes=minutes)).isoformat()
    value["rattlic"]["boot"] = "0" * 36
    return seal(json.dumps(value).encode())


def name_of(content):
    return hashlib.sha256(content).hexdigest()


def key_file(password, master=MASTER, n=2, r=1, p=1):
    """Takes little work to open, so that a test can open it often, unless other numbers are given."""
    encode = lambda data: base64.b64encode(data).decode()
    salt = os.urandom(64)
    derived = hashlib.scrypt(password.encode(), salt=salt, n=n, r=r, p=p, dklen=64, maxmem=2**31 - 1)
    keys = {"mac": {"k": encode(master[32:48]), "r": encode(master[48:])}, "encrypt": encode(master[:32])}
    data = encode(seal(json.dumps(keys).encode(), derived))
    return json.dumps({"kdf": "scrypt", "N": n, "r": r, "p": p, "salt": encode(salt), "data": data}).encode()


def write_named(folder, content):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / name_of(content)).write_bytes(content)
    return name_of(content)


def node(name, kind, **more):
    return {"name": name, "type": kind, "mode": 0o755, "mtime": "2026-01-02T03:04:05Z"} | more


class Forged:
    def __init__(self, folder, password):
        self.folder, self.blobs, self.pack, self.packs = folder, [], bytearray(), []
        for name in ("data", "index", "snapshots", "keys", "locks"):
            (folder / name).mkdir(parents=True)
        write_named(folder / "keys", key_file(password))
        config = {"version": 2, "id": "0" * 64, "chunker_polynomial": "25b468838dcb75"}
        (folder / "config").write_bytes(seal(json.dumps(config).encode()))

    def blob(self, kind, content, compressed=False, plain_length=None):
        """Adds a blob to the pack that is written, and gives its name. A compressed one may claim another length."""
        if compressed:
            from compression import zstd
            encoded = zstd.compress(content)
        else:
            encoded = content
        sealed = seal(encoded)
        self.blobs.append({"id": name_of(content), "type": kind, "offset": len(self.pack), "length": len(sealed)})
        if compressed:
            self.blobs[-1]["uncompressed_length"] = len(content) if plain_length is None else plain_length
        self.pack += sealed
        return self.blobs[-1]["id"]

    def tree(self, nodes):
        return self.blob("tree", json.dumps({"nodes": nodes}).encode() + b"\n")

    def close_pack(self):
        """Writes the pack, and gives what an index file says of it."""
        parts = []
        for blob in self.blobs:
            plain = blob.get("uncompressed_length")
            parts += [bytes([(blob["type"] == "tree") + 2 * (plain is not None)]), blob["length"].to_bytes(4, "little")]
            parts += [b"" if plain is None else plain.to_bytes(4, "little"), bytes.fromhex(blob["id"])]
        header = b"".join(parts)
        content = self.pack + seal(header) + (len(header) + 32).to_bytes(4, "little")
        name = write_named(self.folder / "data" / name_of(content)[:2], content)
        self.packs.append({"id": name, "blobs": self.blobs})
        self.blobs, self.pack = [], bytearray()
        return self.packs[-1]

    def pack_path(self, pack):
        return self.folder / "data" / pack["id"][:2] / pack["id"]

    def index(self, packs):
        return write_named(self.folder / "index", seal(json.dumps({"packs": packs}).encode()))

    def snapshot(self, tree, **more):
        snapshot = {"time": "2026-01-02T03:04:05Z", "tree": tree, "paths": ["/x"], "hostname": "h", "username": "u"} | more
        return write_named(self.folder / "snapshots", seal(json.dumps(snapshot).encode()))

    def finish(self, tree, change=lambda blobs: blobs):
        """Writes the pack, an index of all packs, in which `change` may alter the blobs of the last, and a snapshot of the tree."""
        last = self.close_pack()
        self.index([*self.packs[:-1], last | {"blobs": change([dict(blob) for blob in last["blobs"]])}])
        self.snapshot(tree)
