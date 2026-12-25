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

This is an independent project, not made or endorsed by the authors of restic. It is written in
[Rattle](https://github.com/anthropics/rattle), a language like Rust whose compiler checks proofs about the code.

> [!WARNING]
> This is an early version, and nobody has audited it. Keep the backup until you have opened your files, and don't let
> `rattlic backup` make the only copy that you have.

## If you have just lost your files

1. **Leave the backup as it is.** Stop every job that writes to it or prunes it, and mount it read-only if you can. If
   its disk makes errors, copy it first, and work on the copy.
2. **Get the program.** It needs x86-64 Linux and a processor with AVX2, as most since 2013 have: `grep -c avx2
   /proc/cpuinfo` must not print 0. It needs no libraries, so a rescue system is enough.

   ```sh
   curl -LO https://github.com/BackendCat/rattlic/releases/download/v0.3.0/rattlic-0.3.0-linux-x86_64.tar.gz
   echo "969f3a3e45f0a2e1ad669dcd768b7a1d8460dcf5700fd2b56c161f9bab91c9fe  rattlic-0.3.0-linux-x86_64.tar.gz" | sha256sum -c
   tar -xf rattlic-0.3.0-linux-x86_64.tar.gz
   cd rattlic-0.3.0-linux-x86_64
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

   For a part, add `--path PATH`, as `find` or `list` prints it. After `restic backup photos`, `snapshots`
   says `/home/ada/photos`, but the path inside is `/photos`.
6. **Read the lines** that start with `missing:`, `fault:`, `left out:` and `not finished:`, and look whether your files
   are there. If not, keep what you have, and look in all snapshots for a part of the name:

   ```sh
   ./rattlic find /mnt/backup 'last trip'
   ```

   Below each path are its versions, the newest first, each with the snapshot to restore it from. Restore into another
   new folder. If you don't know the name, try earlier snapshots. Lost index files need no repair.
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

If a piece of a file is damaged, a line with `missing:` names the file and the damage, the rest is still restored, and
the last line says `NOT COMPLETE`.

## Make a backup

    $ ./rattlic.sh init /mnt/backup
    password:
    the new password once more:
    made: repository 5513db7c in /mnt/backup
    without this password nobody can open the backup, so keep it somewhere else too
    $ ./rattlic.sh backup /mnt/backup ~/photos
    password:
    2 files with 3000035 bytes, 1 folder, 0 links saved, and the repository grew by 3004146 bytes
    complete: snapshot 2907bb5c

`rattlic.sh` hides what you type, and starts `rattlic`. restic opens, checks and restores the result, and both programs
can save into one repository. What one has saved, the other does not save again.

- **Stop programs that write** to these files, or export a database first. A file that changes while it is read may be
  saved in a state that it never had, and not always be named.
- **A new copy relies on what the repository already has**, and of that only headers and sizes are looked at. So run
  `rattlic check --read-data` now and then, and before you delete originals.
- "Complete" is printed when all is on the disk.
- What is not in the snapshot, or not as it was, has a line with `missing:`, and the status is 1.
- It never changes or removes a file that was in the repository. To remove old snapshots, use `restic forget --prune`.
- If a backup was killed, the next one goes on. `restic forget` and others then ask for a `restic unlock`.

[More about `backup`](docs/commands.md#backup).

## Limits

- x86-64 Linux with AVX2, and repositories in a folder, of format versions 1 and 2. For one on a server or in a cloud,
  copy it to a disk first, or use restic. It repairs nothing and removes no snapshots: restic does both, and so does
  [rustic](https://github.com/rustic-rs/rustic), in Rust.
- **`backup` does not compress.** Texts and source code took four times as much room as with restic. It reads every file
  each time, and has no way to leave files out.
- **Not restored**, but listed: owners, extended attributes, access lists, devices, sockets, pipes, the setuid, setgid
  and sticky bits, and which files were hard links of each other.
- 60 MB of index files take 430 MB of [memory](docs/commands.md#what-it-needs-and-refuses).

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
- `restore` puts zeros for a lost piece of a file, and calls the target `TARGET.incomplete` while something is missing.
- The status is 0 if all was done, 1 if lines with `fault:` or `missing:` say what is wrong, and 2 or 10 to 12 if it was
  not done.

[Every option, line and status](docs/commands.md).

## Guarantees

In a build with proofs, Rattle's checker accepted these statements for every input. They speak of functions, not of your
disk: the crate `store` fetches the bytes, and is only tested.

- **`check`**, if it ends and lists no faults: each folder listing that is reached from the given snapshots has a
  matching text, each piece of a file has a place in the given index, and with `--read-data` it is also among the
  verified ids that `store` supplied.
- **`open_blob`** gives only bytes that have the hash, and the length if one is known, that was asked for.
- **`--path` and `find`** give only entries that are reached by the printed names. That `find` misses nothing is only
  tested.
- **`backup`** cuts files as [a short definition](chunking/specs/Lib.antt) says. That restic does the same is tested. It
  asks before it writes a snapshot or says "complete". The answer is yes only if each piece that it named is in
  a synced index file, which, if this run wrote it, lists only packs that were synced before. For older ones that is only
  tested, and so is that `store` names each piece and tells truly what it synced.
- **The cryptography, hexadecimal, Base64 and JSON,** as far as they are used, do what the specifications beside them say.

[The exact scope of each promise](docs/architecture.md), also of smaller ones.

A proof compares code with a written description, for `check` with `IsComplete` in
[`repository/specs/Lib.antt`](repository/specs/Lib.antt). That says nothing of names, sizes and times, or of how index
files are read: only tests find a mistake there. You also trust Rattle's checker and compiler, and that nobody finds two
texts with one SHA-256.

## Build it yourself

You need [Bazelisk](https://bazel.build/install/bazelisk) as `bazel`, and Rattle at commit
`3237c1496bb7566637d2bacf51c67d8c984d4e56` in `.cache/upstream`. Its compiler takes hours to build:
[rattle-prebuilt](https://github.com/BackendCat/rattle-prebuilt) has it.

    bazel build //programs/rattlic          # checks all proofs, and builds the program
    tests/run.sh                            # all tests, with restic and Python 3.14; TMPDIR needs 2 GB

`tools/unproved.sh` builds without proofs, for tests only: even safe Rattle code can corrupt memory then.

## Documentation

- [The commands](docs/commands.md): what each prints and means.
- [How it is built](docs/architecture.md).
- What is copied: [the decoder](third_party/README.md) and [the statement of AES](sealing/third_party/README.md).

## License

[MIT](LICENSE). The cryptography is ported from [RustCrypto](https://github.com/RustCrypto), and the cutting of files
from [restic/chunker](https://github.com/restic/chunker) by Alexander Neumann. Go's library has the list of characters
that restic escapes. The decoder is
[zstd-decoder](https://github.com/olivetty/zstd-decoder) by olivetty, which follows
[libzstd](https://github.com/facebook/zstd) in part. The statement of AES is from
[rattle-tls](https://github.com/mikekelly/rattle-tls) by Mike Kelly. `LICENSES-OF-OTHERS.txt` in a release has their
licences, and those of Rattle's library.
