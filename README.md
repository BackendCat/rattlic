# rattlic

Gets files back from a [restic](https://restic.net) backup, checks whether a backup is whole, and makes new ones that
restic can read, without restic. A proof covers the check: if it finds no fault, then each piece of each file has a
place in the index.

[![proved build](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml/badge.svg)](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml)
[![release](https://img.shields.io/github/v/release/BackendCat/rattlic)](https://github.com/BackendCat/rattlic/releases/latest)
[![Rattle at commit 3237c14](https://img.shields.io/badge/Rattle-3237c14-5cc8b8)](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56)
[![platform: x86-64 Linux](https://img.shields.io/badge/platform-x86--64%20Linux-e9a93c)](#limits)

[If you lost files](#if-you-have-just-lost-your-files) | [Make a backup](#make-a-backup) | [Commands](#commands) |
[Limits](#limits) | [Guarantees](#guarantees) | [Build](#build-it-yourself)

This is an independent project, not made or endorsed by the authors of restic. It owes them the format and its public
description.

Trying it costs one download. It is written in [Rattle](https://github.com/anthropics/rattle), a language like Rust
whose compiler checks proofs about the code.

> [!WARNING]
> This is an early version, and nobody has audited it. Keep the backup until you have opened your files, and don't let
> `rattlic backup` make the only copy that you have.

## If you have just lost your files

1. **Leave the backup as it is.** Stop every job that writes to it or prunes it, and mount it read-only if you can. If
   its disk makes errors, copy it first, and work on the copy.
2. **Get the program.** It needs x86-64 Linux and a processor with AVX2, as most since 2013 have: `grep -c avx2
   /proc/cpuinfo` must not print 0. It needs no libraries, so a rescue system is enough.

   ```sh
   curl -LO https://github.com/BackendCat/rattlic/releases/download/v0.2.0/rattlic-0.2.0-linux-x86_64.tar.gz
   echo "97b7571fdb5d44392403ec088c29cc22b15d31855d64f50d759b5b171f08e4a5  rattlic-0.2.0-linux-x86_64.tar.gz" | sha256sum -c
   tar -xf rattlic-0.2.0-linux-x86_64.tar.gz
   cd rattlic-0.2.0-linux-x86_64
   ```

3. **Give the password** without leaving it in the shell's history. This line waits for it and shows nothing:

   ```sh
   IFS= read -rs RESTIC_PASSWORD; export RESTIC_PASSWORD
   ```

   If `RESTIC_PASSWORD_FILE` is set, that file is taken instead.

4. **Find the snapshot.** Compare host, folder and time, and note the id:

   ```sh
   ./rattlic snapshots /mnt/backup
   ```

5. **Restore to another disk** than the one that lost the files, into a folder that does not exist yet:

   ```sh
   ./rattlic restore /mnt/backup ID /mnt/new/restored
   ```

   For a part, add `--path PATH`, with a path that `find` or `list` prints. After `restic backup photos`, `snapshots`
   says `/home/ada/photos`, but the path inside is `/photos`.
6. **Read the lines** that start with `missing:`, `fault:`, `left out:` and `not finished:`, and look whether your files
   are there. If not, keep what you have, and look in all snapshots for a part of the name:

   ```sh
   ./rattlic find /mnt/backup 'last trip'
   ```

   Below each path are its versions, the newest first, each with the snapshot to restore it from. Restore into another
   new folder. If you don't know the name, try earlier snapshots. Lost index files need no repair: a restore also reads
   the packs that no index names.
7. **Delete no other copy** before you have opened your files. "Complete" means all that this snapshot has, without the
   files that restic could not read that day.

## Example

    $ ./rattlic find /mnt/backup trip
    '/photos/last trip.jpg'
      file         3000000 2026-12-20T08:15:00Z in d51fa616 of 2026-12-23T14:20:22Z on laptop, and in 2 other snapshots
      file         2800000 2026-12-01T08:15:00Z in ed0fbba0 of 2026-12-09T14:20:22Z on laptop, and in 1 other snapshot
    $ ./rattlic restore --path '/photos/last trip.jpg' /mnt/backup d51fa616 /mnt/new/restored
    restoring d51fa616  2026-12-23T15:20:22+01:00  laptop  /home/ada/photos
    1 file with 3000000 bytes, 0 folders and 0 links restored
    complete: /mnt/new/restored

If the snapshot can be read and a piece of a file is damaged, the rest is still restored, and the status is 1 (hashes
shortened):

    missing: 1 of the 2 pieces of 'home/ada/photos/last trip.jpg', which has zeros there: piece 925215e6... in
    /mnt/backup/data/e3/e3a864ad... is damaged: its bytes were changed after they were encrypted, or are encrypted
    with another key
    1 file with 35 bytes, 3 folders and 0 links restored whole
    NOT COMPLETE, as the lines say that start with `missing:`: /mnt/new/all.incomplete

## Make a backup

These two commands are newer than version 0.2.0, so [build the program](#build-it-yourself) for them.

    $ rattlic init /mnt/backup
    made: repository 5513db7c in /mnt/backup
    without the password, nobody can read it
    $ rattlic backup /mnt/backup ~/photos
    2 files with 3000035 bytes, 1 folder, 0 links saved, and the repository grew by 3004146 bytes
    complete: snapshot 2907bb5c

restic opens, checks and restores the result, and both programs can save into one repository. They cut files at the same
places, so what one has saved, the other does not save again.

- "Complete" is printed when all is on the disk, so that a power cut after it takes nothing away. After one before it,
  the earlier snapshots are as they were.
- What could not be read is named in a line with `missing:`, and the status is 1. The rest is saved.
- It never changes or removes a file that was in the repository. To remove old snapshots, use `restic forget --prune`.
- If a backup was killed, the next one goes on. Only `restic prune` and `restic check` then ask for a `restic unlock`.

## Limits

- x86-64 Linux with AVX2, and repositories in a folder, of format versions 1 and 2. For one on a server or in a cloud,
  copy it to a disk first, or use restic. It repairs nothing and removes no snapshots: restic does both, and so does
  [rustic](https://github.com/rustic-rs/rustic), in Rust.
- **`backup` does not compress**, so a copy of texts takes more room than one by restic. It reads every file each time,
  also those that did not change, and it has no way to leave files out.
- **Not restored**, but listed: owners, extended attributes, access lists, devices, sockets, pipes, the setuid, setgid
  and sticky bits, and which files were hard links of each other.
- `check` can't know of a snapshot that somebody deleted.
- Only `backup` takes a lock. If `restic prune` runs at the same time, a restore can miss data, and says what.
- Index files are held in memory: 60 MB of them take about **430 MB**. If memory runs out for a file, that is told as a
  fault. Elsewhere it ends the program.
- `find` holds all entries that fit: [270 MB](docs/commands.md#find) for a name in 20,000 files of a folder with 32
  versions.
- Zstandard windows over 8 MiB and dictionaries are refused. restic uses neither.
- Nobody measured whether timing tells something about the key. Keys are not wiped from memory.

## Commands

    rattlic init REPOSITORY
    rattlic backup REPOSITORY PATH...
    rattlic snapshots [--full-ids] REPOSITORY
    rattlic find REPOSITORY NAME
    rattlic list [--host HOST] REPOSITORY SNAPSHOT [PATH]
    rattlic check [--read-data] REPOSITORY
    rattlic restore [--host HOST] [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET

`SNAPSHOT` is the start of an id, or `latest`, the last one of all hosts and paths, or of `HOST`. `NAME` is a part of a
name, in capitals or small letters. Paths are printed as bash and zsh read them, so you can paste them.

- `check` finds a byte that has changed inside a file only with `--read-data`, which reads and hashes all the data.
- `restore` goes on if something is damaged, and lists it. Zeros stand for a lost piece of a file. While something is
  missing, the target is called `TARGET.incomplete`.
- The status is 0 if all was done without a fault, 1 if lines with `fault:` or `missing:` say what is wrong, and 2 or
  10 to 12 if it was not done.

[Every option, each part of a line, and the statuses](docs/commands.md).

## Guarantees

In a build with proofs, Rattle's checker accepted these statements for every input. They speak of functions, not of your
disk: the crate `store` fetches the bytes, and is only tested.

- **`check`**, if it ends and lists no faults: each folder listing that is reached from the given snapshots has a
  matching text, each piece of a file has a place in the given index, and with `--read-data` it is also among the
  verified ids that `store` supplied.
- **Two readings** of one snapshot, if each of its entries can be read, give the same ordered folder structure and the
  same contents of regular files. Names, times and permissions are left out.
- **`open_blob`** gives only bytes that have the hash, and the length if one is known, that was asked for.
- **`--path` and `find`** give only entries that are reached by the printed names, one in the other, `find` from the
  snapshot that it names. That it misses nothing, and its numbers, are only tested.
- **`backup`** asks before it writes a snapshot or says "complete". The answer is yes only if each piece that the
  snapshot needs is in an index file that was synced, and that file lists only packs that were synced before. That
  `store` tells truly what it wrote and synced is only tested. The pieces of a file, one after the other, are the file.
- **Entry names** cannot themselves introduce a parent or an absolute path.
- **The cryptography, and the parts of hexadecimal, Base64 and JSON that are used,** do what the specifications beside
  them say.
- **The Zstandard decoder** keeps its arithmetic in range, and only computes and uses the heap. A wrong index would stop
  the program.

A proof compares code with a written description. For `check` that is `IsComplete` in
[`repository/specs/Lib.antt`](repository/specs/Lib.antt), and you have to agree with it. It says nothing of names, sizes
and times, or of how index files are read: a wrong time would pass the proofs, and only a test finds it. You also trust
Rattle's checker and compiler, and that nobody finds two texts with one SHA-256.

The tests compare with restic, damage and forge repositories, let system calls fail, fill disks, and kill the program,
a backup at each call that writes.

## Build it yourself

You need [Bazelisk](https://bazel.build/install/bazelisk) as `bazel`, and Rattle at commit
`3237c1496bb7566637d2bacf51c67d8c984d4e56` in `.cache/upstream`. Rattle's README gives four to six hours and 32 GB of
memory for building its compiler. [rattle-prebuilt](https://github.com/BackendCat/rattle-prebuilt) has it already built.

    bazel build //programs/rattlic          # checks all proofs, and builds the program
    tests/run.sh                            # all tests, with restic and Python 3.14; TMPDIR needs 2 GB

`tools/unproved.sh` builds without proofs, for tests only. In such a build, even safe Rattle code can corrupt memory.
Don't restore your files with it.

## Documentation

- [The commands](docs/commands.md): what each prints and means.
- [How it is built](docs/architecture.md): each part, and the exact scope of each promise.
- What is copied: [the decoder](third_party/README.md) and [the statement of AES](sealing/third_party/README.md).

## License

[MIT](LICENSE). The cryptography is ported from [RustCrypto](https://github.com/RustCrypto), and the cutting of files
from [restic/chunker](https://github.com/restic/chunker) by Alexander Neumann. The decoder is
[zstd-decoder](https://github.com/olivetty/zstd-decoder) by olivetty, which follows
[libzstd](https://github.com/facebook/zstd) in part. The statement of AES is from
[rattle-tls](https://github.com/mikekelly/rattle-tls) by Mike Kelly. `LICENSES-OF-OTHERS.txt` in a release has their
licences, and those of Rattle's library.
