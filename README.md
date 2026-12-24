# snapshot-store (working name)

Reads backup repositories that [restic](https://restic.net) made, versions 1 and 2 of its format, without restic: it lists the
snapshots, checks a repository, and restores from it. It is written in [Rattle](https://github.com/anthropics/rattle), a
language in the style of Rust whose functions can have proved contracts.

    snapshot_store snapshots REPOSITORY
    snapshot_store check [--read-data] REPOSITORY
    snapshot_store restore REPOSITORY latest TARGET

The password comes from `RESTIC_PASSWORD`, from the file that `RESTIC_PASSWORD_FILE` names, or from the standard input.

It writes nothing into a repository and takes no lock, so don't run it while `restic prune` does. Repositories lie in a local
folder; restic's other backends are not supported. Restored are files, folders, symbolic links, permissions and modification
times. Owners are not restored. Extended attributes, devices, sockets, pipes, hard links and the setuid, setgid and sticky
bits are not restored either, and each file that had one is listed.

The project is not finished. Proved against their standards are SHA-256, HMAC, PBKDF2, scrypt, Poly1305, AES in counter mode,
the encodings and the JSON reader. So is what is read from key files, pack headers, trees and the index in memory. Entries'
names are proved to be one plain part of a path.

Not proved:

- The Zstandard decoder has no contract. A blob that it unpacks is accepted only if its SHA-256 is the name asked for; for index
  and snapshot files it is only tested.
- AES is written so that no branch and no index depends on the key or the text. That is a property of the code, no contract
  speaks of it, and a compiler may undo it.
- The crate `store`, which makes the system calls, has no contracts. Tests compare it with restic.

    tools/unproved.sh programs/snapshot_store third_party/zstd_decoder hashing/sha256 hashing/kdf encoding json \
      sealing/poly1305 sealing/aes repository unpacking store
    python3 tests/restores.py .scratch/unproved/snapshot_store
    python3 tests/damage.py .scratch/unproved/snapshot_store
