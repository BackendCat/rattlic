# rattlic

Gets files back from a [restic](https://restic.net) backup, and checks whether a backup is whole, without restic.
A proof covers the check: if it finds no fault, then each piece of each file has a place in the index.

[![proved build](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml/badge.svg)](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml)
[![release](https://img.shields.io/github/v/release/BackendCat/rattlic)](https://github.com/BackendCat/rattlic/releases/latest)
[![Rattle at commit 3237c14](https://img.shields.io/badge/Rattle-3237c14-5cc8b8)](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56)
[![platform: x86-64 Linux](https://img.shields.io/badge/platform-x86--64%20Linux-e9a93c)](#limits)

[If you lost files](#if-you-have-just-lost-your-files) | [Commands](#commands) | [Limits](#limits) |
[Guarantees](#guarantees) | [Build](#build-it-yourself)

This is an independent project, not made or endorsed by the authors of restic, who published the format. Make your
backups with restic: this only reads them.

It is written in [Rattle](https://github.com/anthropics/rattle), a language like Rust whose compiler checks proofs about
the code.

> [!WARNING]
> This is an early version, and nobody has audited it. Keep the backup until you have opened your files.

## If you have just lost your files

1. **Leave the backup as it is.** Stop every job that writes to it, and mount it read-only if you can. If its disk makes
   errors, copy it first, and work on the copy.
2. **Get the program.** It needs x86-64 Linux and a processor with AVX2: `grep -c avx2 /proc/cpuinfo` must not print 0.
   It needs no libraries, so a rescue system is enough.

   ```sh
   curl -LO https://github.com/BackendCat/rattlic/releases/download/v0.1.0/rattlic-0.1.0-linux-x86_64.tar.gz
   echo "cb95b14ec220d0c981ef49488808a44ae7d5a7c16a756f5cc285162555223752  rattlic-0.1.0-linux-x86_64.tar.gz" | sha256sum -c
   tar -xf rattlic-0.1.0-linux-x86_64.tar.gz
   cd rattlic-0.1.0-linux-x86_64
   ```

3. **Give the password.** This keeps it out of the shell's history, and shows nothing:

   ```sh
   read -rs RESTIC_PASSWORD; export RESTIC_PASSWORD
   ```

4. **Find the snapshot.** Compare host, folder and time, and note the id:

   ```sh
   ./rattlic snapshots /mnt/backup
   ```

5. **Restore to another disk**, into a folder that does not exist yet:

   ```sh
   ./rattlic restore /mnt/backup ID /mnt/new/restored
   ```

   For a part, add `--path PATH`, with a path that `find` or `list` prints.
6. **Read the lines** that start with `missing:`, `fault:`, `left out:` and `not finished:`, and look whether your files
   are there. The newest snapshot may lack one. This prints those that have it, by a part of its name, the newest first:

   ```sh
   ./rattlic find /mnt/backup 'last trip'
   ```

   Lost index files need no repair: a restore also reads packs that no index names.
7. **Delete no other copy** before you have opened your files. "Complete" means all that this snapshot has, without the
   files that restic could not read that day.

## Example

    $ ./rattlic find /mnt/backup trip
    '/photos/last trip.jpg'
      file         3000000 2026-12-20T08:15:00Z in d51fa616 of 2026-12-23T14:20:22Z on laptop, and in 2 older snapshots
      file         2800000 2026-12-01T08:15:00Z in ed0fbba0 of 2026-12-09T14:20:22Z on laptop, and in 1 older snapshot
    $ ./rattlic restore --path '/photos/last trip.jpg' /mnt/backup d51fa616 /mnt/new/restored
    restoring d51fa616  2026-12-23T15:20:22+01:00  laptop  /home/ada/photos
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
  copy it to a disk first, or use restic. It writes no backups and repairs nothing: restic and
  [rustic](https://github.com/rustic-rs/rustic) do.
- **Not restored**, but listed: owners, extended attributes, access lists, devices, sockets, pipes, the setuid, setgid
  and sticky bits, and which files were hard links of each other.
- `check` can't know of a snapshot that somebody deleted.
- No lock is taken. If `restic prune` runs at the same time, a restore can miss data, and says what.
- Index files are held in memory: 60 MB of them take about **430 MB**. If memory runs out, that is told as a fault or
  ends the program.
- Zstandard windows over 8 MiB and dictionaries, which restic never uses, are refused.
- Nobody measured what timing tells about the key. Keys are not wiped from memory.

## Commands

    rattlic snapshots [--full-ids] REPOSITORY
    rattlic find REPOSITORY NAME
    rattlic list [--host HOST] REPOSITORY SNAPSHOT [PATH]
    rattlic check [--read-data] REPOSITORY
    rattlic restore [--host HOST] [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET

`SNAPSHOT` is the start of an id, or `latest`, the last one of all hosts and paths, or of `HOST`. `latest` is refused
while a snapshot can't be read, since that one might be it, and if two have the same time. The password comes from the
file that `RESTIC_PASSWORD_FILE` names, from `RESTIC_PASSWORD`, or from the first line of the input.

**`find`** searches all snapshots for files and folders with `NAME` in their own name, in capitals or small letters,
without patterns. Below each path is a line for each version, the newest snapshot first. Finding nothing is no fault:
the status is 0.

**`list`** and `find` print paths as bash and zsh read them, so you can paste them.

**`check`** reads all snapshots, index files and folder listings, and looks for every piece of every file in the index
and in the packs' own headers. `check --read-data` also reads all the data. Only that finds a byte that has changed
inside a file.

**`restore`** goes on if something is damaged. A lost piece of a file becomes zeros. If its length is lost too, the
file ends there. An entry that can't be read is skipped, and all others are restored. Each of these is listed.

The target must not exist. Until the restore is complete, its name is `TARGET.incomplete`, and it keeps that name if
something is missing. Choose a place that only you can write to. If there is too little room, it stops before it writes.
For a file system that compresses there is `--skip-space-check`. Links are restored as they were, also those that [lead
out of the target](docs/architecture.md#where-a-restore-goes).

| Status | Means |
|---|---|
| 0 | all was done, and no fault was found |
| 1 | it was done as far as possible. Lines with `fault:` or `missing:` say what is wrong. A restore is whole if `TARGET` is there |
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
- **`--path` and `find`** give only entries that are reached by the printed names, one in the other, `find` from the
  snapshot that it names. That it misses nothing is only tested.
- **Entry names** cannot themselves introduce a parent or an absolute path.
- **The cryptography, and the parts of hexadecimal, Base64 and JSON that are used,** do what the specifications beside
  them say.
- **The Zstandard decoder** keeps its arithmetic in range. A wrong index would stop the program.

A proof compares code with a written description. For `check` that is `IsComplete` in
[`repository/specs/Lib.antt`](repository/specs/Lib.antt), and you have to agree with it. It says nothing of names, sizes
and times, or of how index files are read: a wrong time would pass the proofs. You also trust Rattle's checker and
compiler, and that nobody finds two texts with one SHA-256.

The tests compare with restic, damage and forge repositories, let system calls fail, fill disks, and kill the program.

## Build it yourself

You need [Bazelisk](https://bazel.build/install/bazelisk) as `bazel`, and Rattle at commit
`3237c1496bb7566637d2bacf51c67d8c984d4e56` in `.cache/upstream`. Building its compiler takes hours and 32 GB of memory.
[rattle-prebuilt](https://github.com/BackendCat/rattle-prebuilt) has it built.

    bazel build //programs/rattlic          # checks all proofs, and builds the program
    tests/run.sh                            # all tests, with restic and Python 3.14; TMPDIR needs 2 GB

`tools/unproved.sh` builds without proofs, for tests only: even safe Rattle code can then corrupt memory, so don't
restore your files with it.

## Documentation

- [How it is built](docs/architecture.md): each part, and the exact scope of each promise.

## License

[MIT](LICENSE). The cryptography is ported from [RustCrypto](https://github.com/RustCrypto). [The
decoder](third_party/README.md) is [zstd-decoder](https://github.com/olivetty/zstd-decoder) by olivetty, which follows
[libzstd](https://github.com/facebook/zstd) in part. [The statement of AES](sealing/third_party/README.md) is from
[rattle-tls](https://github.com/mikekelly/rattle-tls) by Mike Kelly. `LICENSES-OF-OTHERS.txt` in a release has their
licences, and those of Rattle's library.
