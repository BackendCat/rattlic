# rattlic

Gets files back from a [restic](https://restic.net) backup, and checks whether a backup is whole, without restic.
A proof covers the check: if it finds no fault, then each piece of each file has a place in the index.

[![proved build](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml/badge.svg)](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml)
[![release](https://img.shields.io/github/v/release/BackendCat/rattlic)](https://github.com/BackendCat/rattlic/releases/latest)
[![Rattle at commit 3237c14](https://img.shields.io/badge/Rattle-3237c14-5cc8b8)](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56)
[![platform: x86-64 Linux](https://img.shields.io/badge/platform-x86--64%20Linux-e9a93c)](#limits)

[If you lost files](#if-you-have-just-lost-your-files) | [Commands](#commands) | [Limits](#limits) |
[Guarantees](#guarantees) | [Build](#build-it-yourself)

This is an independent project, not made or endorsed by the authors of restic. It owes them the format and its public
description. Make your backups with restic: this only reads them.

Trying it costs one download. It is written in [Rattle](https://github.com/anthropics/rattle), a language like Rust
whose compiler checks proofs about the code.

> [!WARNING]
> This is an early version, and nobody has audited it. Keep the backup until you have opened your files.

## If you have just lost your files

1. **Leave the backup as it is.** Stop every job that writes to it or prunes it, and mount it read-only if you can. If
   its disk makes errors, copy it first, and work on the copy.
2. **Get the program.** It needs x86-64 Linux and a processor with AVX2, as most since 2013 have: `grep -c avx2
   /proc/cpuinfo` must not print 0. It needs no libraries, so a rescue system is enough.

   ```sh
   curl -LO https://github.com/BackendCat/rattlic/releases/download/v0.1.0/rattlic-0.1.0-linux-x86_64.tar.gz
   echo "cb95b14ec220d0c981ef49488808a44ae7d5a7c16a756f5cc285162555223752  rattlic-0.1.0-linux-x86_64.tar.gz" | sha256sum -c
   tar -xf rattlic-0.1.0-linux-x86_64.tar.gz
   cd rattlic-0.1.0-linux-x86_64
   ```

3. **Give the password** without leaving it in the shell's history. This line waits for it and shows nothing:

   ```sh
   read -rs RESTIC_PASSWORD; export RESTIC_PASSWORD
   ```

4. **Find the snapshot.** Compare host, folder and time, and note the id:

   ```sh
   ./rattlic snapshots /mnt/backup
   ```

5. **Restore to another disk** than the one that lost the files, into a folder that does not exist yet:

   ```sh
   ./rattlic restore /mnt/backup ID /mnt/new/restored
   ```

   For a part, add `--path PATH`, with a path that `list` prints. After `restic backup photos`, `snapshots` says
   `/home/ada/photos`, but the path inside is `/photos`.
6. **Read the lines** that start with `missing:`, `fault:`, `left out:` and `not finished:`, and look whether your files
   are there. If not, keep what you have and try an older snapshot. Lost index files need no repair: a
   restore also reads the packs that no index names.
7. **Delete no other copy** before you have opened your files. "Complete" means all that this snapshot has, without the
   files that restic could not read that day.

## Example

    $ ./rattlic list /mnt/backup latest
    folder             - 2026-12-24T12:01:10Z /photos
    file         3000000 2026-12-20T08:15:00Z '/photos/last trip.jpg'
    $ ./rattlic restore --path '/photos/last trip.jpg' /mnt/backup latest /mnt/new/restored
    restoring bf83b62a  2026-12-24T15:20:22.754765524+01:00  laptop  /home/ada/photos
    1 file with 3000000 bytes, 0 folders and 0 links restored
    complete: /mnt/new/restored

If a byte in the backup has changed, the rest is still restored, and the status is 1 (hashes shortened):

    missing: 1 of the 2 pieces of 'home/ada/photos/last trip.jpg', which has zeros there: piece 925215e6... in
    /mnt/backup/data/e3/e3a864ad... is damaged: its bytes were changed after they were encrypted, or are encrypted
    with another key
    1 file with 35 bytes, 3 folders and 0 links restored whole
    NOT COMPLETE, as the lines say that start with `missing:`: /mnt/new/all.incomplete

## Limits

- x86-64 Linux with AVX2, and repositories in a folder, of format versions 1 and 2. For one on a server or in a cloud,
  copy it to a disk first, or use restic. It writes no backups and repairs nothing: restic does both, and so does
  [rustic](https://github.com/rustic-rs/rustic), in Rust.
- **Not restored**, but listed: owners, extended attributes, access lists, devices, sockets, pipes, the setuid, setgid
  and sticky bits, and which files were hard links of each other.
- `check` can't know of a snapshot that somebody deleted.
- No lock is taken. If `restic prune` runs at the same time, a restore can miss data, and says what.
- Index files are held in memory: 60 MB of them take about **430 MB**. If memory runs out for a file, that is told as a
  fault. Elsewhere it ends the program.
- Zstandard windows over 8 MiB and dictionaries are refused. restic uses neither.
- Nobody measured whether timing tells something about the key. Keys are not wiped from memory.

## Commands

    rattlic snapshots [--full-ids] REPOSITORY
    rattlic list REPOSITORY SNAPSHOT [PATH]
    rattlic check [--read-data] REPOSITORY
    rattlic restore [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET

`SNAPSHOT` is the start of an id, or `latest`, the last one of all hosts and paths. `latest` is refused while a snapshot
can't be read, since that one might be it, and if two have the same time. The password comes from the file that
`RESTIC_PASSWORD_FILE` names, else from `RESTIC_PASSWORD`, else from the first line of the standard input.

**`list`** prints paths as bash and zsh read them, so you can paste them.

**`check`** reads all snapshots, index files and folder listings, and looks for every piece of every file in the index
and in the packs' own headers. `check --read-data` also reads and hashes all the data. Only that finds a byte that has
changed inside a file. restic calls a piece a data blob, and a folder listing a tree.

**`restore`** goes on if something is damaged. A lost piece of a file becomes zeros. If its length is lost too, the
file ends there. An entry that can't be read is skipped, and all others are restored. Each of these is listed.

The target must not exist. Until the restore is complete, its name is `TARGET.incomplete`, and it keeps that name if
something is missing. Choose a place that only you can write to. If there is less room than the restore needs, it stops
before it writes. For a file system that compresses there is `--skip-space-check`. Links are restored as they were, also
those that lead out of the target. [More on this](docs/architecture.md#where-a-restore-goes).

| Status | Means |
|---|---|
| 0 | all was done, and no fault was found |
| 1 | it was done as far as possible. Lines that start with `fault:` or `missing:` say what is wrong. A restore is whole if `TARGET` is there |
| 2 | it was not done, or not all of it. The standard error says why |
| 10, 12 | there is no repository, or the password is wrong, as for restic |

## Guarantees

In a build with proofs, Rattle's checker accepted these statements for every input. They speak of functions, not of your
disk: the crate `store` fetches the bytes, and is only tested.

- **`check`**, if it ends and lists no faults: each folder listing that is reached from the given snapshots has a
  matching text, each piece of a file has a place in the given index, and with `--read-data` it is also among the
  verified ids that `store` supplied.
- **Two readings** of one snapshot, if each of its entries can be read, give the same ordered folder structure and the
  same contents of regular files. Names, times and permissions are left out.
- **`open_blob`** gives only bytes that have the hash, and the length if one is known, that was asked for.
- **`find`**, behind `--path`, gives an entry that is reached by these names, one in the other.
- **Entry names** cannot themselves introduce a parent or an absolute path.
- **The cryptography, and the parts of hexadecimal, Base64 and JSON that are used,** do what the specifications beside
  them say.
- **The Zstandard decoder** keeps its arithmetic in range, and only computes and uses the heap. A wrong index would stop
  the program.

A proof compares code with a written description. For `check` that is `IsComplete` in
[`repository/specs/Lib.antt`](repository/specs/Lib.antt), and you have to agree with it. It says nothing of names, sizes
and times, or of how index files are read: a wrong time would pass the proofs, and only a test finds it. You also trust
Rattle's checker and compiler, and that nobody finds two texts with one SHA-256.

The tests compare with restic, damage and forge repositories, let system calls fail, fill disks, and kill the program.

## Build it yourself

You need [Bazelisk](https://bazel.build/install/bazelisk) as `bazel`, and Rattle at commit
`3237c1496bb7566637d2bacf51c67d8c984d4e56` in `.cache/upstream`. Rattle's README gives four to six hours and 32 GB of
memory for building its compiler. [rattle-prebuilt](https://github.com/BackendCat/rattle-prebuilt) has it already built.

    bazel build //programs/rattlic          # checks all proofs, and builds the program
    tests/run.sh                            # all tests, with restic and Python 3.14; TMPDIR needs 2 GB

`tools/unproved.sh` builds without proofs, for tests only. In such a build, even safe Rattle code can corrupt memory.
Don't restore your files with it.

## Documentation

- [How it is built](docs/architecture.md): each part, and the exact scope of each promise.
- What is copied: [the decoder](third_party/README.md) and [the statement of AES](sealing/third_party/README.md).

## License

[MIT](LICENSE). The cryptography is ported from [RustCrypto](https://github.com/RustCrypto). The decoder is
[zstd-decoder](https://github.com/olivetty/zstd-decoder) by olivetty, which follows
[libzstd](https://github.com/facebook/zstd) in part. The statement of AES is from
[rattle-tls](https://github.com/mikekelly/rattle-tls) by Mike Kelly. `LICENSES-OF-OTHERS.txt` in a release has their
licences, and those of Rattle's library.
