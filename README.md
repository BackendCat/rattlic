# NAME

Gets your files back from a [restic](https://restic.net) backup, and tells you whether a backup is whole, without
needing restic. (`NAME` stands for a name that is not chosen yet. The program is now called `snapshot_store`.)

restic is the original, and this project owes it everything that matters: the format, its public description, and many
years of care for other people's data. Thank you. Make your backups with restic. This is a second program that can read
them, for the day when you want a second opinion.

It is early. It only reads, and only repositories in a folder of this computer. It is written in
[Rattle](https://github.com/anthropics/rattle), a language like Rust in which a program can carry proofs about itself.
Below is what is proved, and what is only tested. Nobody has audited it.

## Use

    snapshot_store snapshots REPOSITORY
    snapshot_store check [--read-data] REPOSITORY
    snapshot_store restore [--skip-space-check] REPOSITORY SNAPSHOT TARGET

`SNAPSHOT` is the start of a snapshot's name, or `latest`. The password comes from `RESTIC_PASSWORD`, from the file that
`RESTIC_PASSWORD_FILE` names, or from the standard input.

    $ snapshot_store restore /mnt/backup latest restored
    restoring 8f6b846c  2026-12-24T13:19:37.21450357+01:00  laptop  /home/ada/photos
    left out: photos/pipe: a device, socket or pipe is not restored
    2 files with 3000006 bytes, 2 folders and 1 link restored
    complete, but for what is said to be left out: restored

**Is my backup whole?** `check` reads all snapshots, index files and folder listings, and looks for every piece of every
file in the index and in the packs' own headers. `check --read-data` also reads and hashes all the data. Only that finds
a byte that the disk has changed inside a file. Neither can know of a snapshot that somebody deleted.

**If the backup is damaged**, `restore` goes on and saves what it can. A piece of a file that is lost becomes zeros, and
each file or folder that is not whole is listed at the end, with the reason.

**The target** must not exist. Until the restore is complete, the folder has the name `TARGET.incomplete`. So a folder
with the name that you asked for has everything in it, also if the power fails, and if something is missing it never
gets that name.

**Before it writes**, `restore` adds up what the snapshot needs, and stops if the target's file system has less room.
That also stops a forged repository of a few kilobytes that unfolds into more files than any disk can hold. An honest
snapshot that is refused would have filled the disk. Some file systems can take more than they say is free, because they
compress, or keep a reserve for root. For them there is `--skip-space-check`. Files, folders and links are still counted
then.

**Not restored**, but listed: owners, extended attributes and access lists, devices, sockets and pipes, the setuid,
setgid and sticky bits, and which files were hard links of each other (each comes back as a file of its own). Files,
folders, symbolic links, permissions and modification times are restored.

**It takes no lock**, since it writes nothing into the repository, which may be on a read-only disk. If `restic prune`
runs at the same time, a restore can miss data. It then says so, and that the repository was changed. Try again when
nothing else uses it.

### How it ends

| Status | Means | Look at |
|---|---|---|
| 0 | all is well, and all was done | |
| 1 | it was done as far as possible: the repository has faults, or something is missing in the target | lines on the standard output that start with `fault:` or `missing:` |
| 2 | it was not done | the reason on the standard error |
| 10 | the same: there is no repository in that folder | the same |
| 12 | the same: the password opens none of the repository's keys | the same |

These hold for every command. 10 and 12 mean the same as for restic. After status 1, a restore is whole if `TARGET` is
there, and not if only `TARGET.incomplete` is. Lines that start with `left out:` name what this program never restores,
and change no status.

## What is proved

Proved means that Rattle's checker accepted a proof about the code itself, for every input. You have to trust the
statements, that checker and compiler, and the assumption that nobody finds two texts with one SHA-256.

- **"No faults".** If `check` reports none, then every folder listing that a snapshot leads to was read and had the hash
  that is its name, and every piece of every file in them is in the index that was read. With `--read-data`, each of these pieces was
  also among those that were read and had the hash that is its name. The statement stands at `check` in
  `repository/src/check.rt`, and holds whatever the disk answers, if `check` ends. That the program hands it what the
  disk really has is up to the crate `store`, which is only tested.
- **What was stored is what is read.** Two readings that follow the same snapshot give the same folders with the same
  bytes in the files, or two different texts that were hashed on the way have the same SHA-256
  (`repository/lemmas/Restored.antt`).
- **The building blocks do what their standards say**: SHA-256, HMAC, PBKDF2, scrypt, Poly1305, AES in counter mode,
  hexadecimal, Base64, and JSON, of which each text is also proved to have one reading only.
- **What is unpacked has its name.** `open_blob` in `unpacking/src/lib.rt` gives bytes only if they have the hash that
  was asked for, whatever the decryption and the decoder before it did.
- **The Zstandard decoder** keeps its arithmetic in range, and does nothing but compute and use the heap. Not proved is
  that no index is out of bounds, which would stop the program but not break its memory, that it ends, and that it gives
  the right bytes. For the pieces of files and the folder listings the hash decides that.
- **Names are plain.** Each name in a folder listing that the reader lets through is one part of a path: not empty, not `.`
  or `..`, and without `/`. So no path made of them leads out of the target. That `store` makes its paths so is tested.

## What is only tested

- **All that touches files**: the crate `store` and the program. They pass the checker, but have no contracts, so that
  says only that they keep to the conditions of what they call. The tests restore what restic backed up, compare each
  file with the source and with restic's own restore, damage repositories in some hundred ways each run, forge hostile
  ones, let writes fail, fill disks, and stop the program at random moments.
- **That the decoder gives the right bytes** for index and snapshot files, whose names cover the compressed bytes only.
  The tests compare it with libzstd, on whole and on damaged input.
- **That names, times, permissions, the targets of links and index files are read right.** An index file that is read wrongly
  shows as a piece that is missing or damaged.
- **That the time an operation takes does not tell something about the key.** AES is written so that no branch and no
  index depends on the key or the text, but no proof speaks of that, and a compiler may undo it. The other parts were
  not written for it. Keys are not wiped from memory either.

## Limits

- Local folders only, on x86-64 Linux. Repositories of format versions 1 and 2.
- Memory: a pack is read whole, one for each thread. The decoder reserves the size that a compressed frame declares
  before it reads any of it: up to 256 MiB for an index or snapshot file, and up to the length that the index gives for
  a piece of a file. Only somebody with the repository's key can make such a frame.
- Windows over 8 MiB and dictionaries are refused. restic uses neither.
- One snapshot is restored as a whole. A single file or folder can't be chosen yet.

## Build and test

You need x86-64 Linux, a checkout of Rattle at `.cache/upstream` whose library is built as `tools/unproved.sh` says, and
for the tests restic and Python 3.14.

    bazel build //programs/snapshot_store       # checks all proofs, and builds the program
    tools/unproved.sh programs/snapshot_store   # only builds it, into .scratch/unproved/
    tests/run.sh                                # all tests; TMPDIR needs 2 GB, and all is removed at the end
    tests/run.sh damage                         # only the damaged and the forged repositories

[How it is built](docs/architecture.md) shows the parts and which of them to trust for what.

## Others' work in here

- [RustCrypto](https://github.com/RustCrypto): SHA-256, HMAC, PBKDF2, scrypt, Salsa20, Poly1305 and AES are ported from
  its crates. Each file names its source and what differs.
- [zstd-decoder](https://github.com/olivetty/zstd-decoder) by olivetty is copied, and follows
  [libzstd](https://github.com/facebook/zstd) in part. We added contracts and proofs, and changed no code:
  [the list](third_party/README.md), and `third_party/compare.py` to check that.
- [rattle-tls](https://github.com/mikekelly/rattle-tls) by Mike Kelly has the statement of AES that ours is proved
  against: [the list](sealing/third_party/README.md).

There are more Rattle crates for some of these blocks. If you need just one of them, look at
[rattle-sha256](https://github.com/martinshane/rattle-sha256), [rattle-sha2](https://github.com/mikekelly/rattle-sha2),
[rattle-crypto](https://github.com/safdafang/rattle-crypto) and [coilson](https://github.com/iluebbe/coilson), a JSON
library with strong contracts. The blocks here are cut to what a reader of backups needs. In Rust,
[rustic](https://github.com/rustic-rs/rustic) reads and writes the same format, and does far more than this.
