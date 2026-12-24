# NAME

Gets your files back from a [restic](https://restic.net) backup, and tells you whether a backup is whole, without
needing restic. (`NAME` stands for a name that is not chosen yet. The program is now called `snapshot_store`.)

restic is the original, and this project owes it everything that matters: the format, its public description, and many
years of care for other people's data. Thank you. Make your backups with restic. This is a second program that can
read them, for the day when you want a second opinion.

It is early, and nobody has audited it. It reads repositories in a folder of this computer. It is written in
[Rattle](https://github.com/anthropics/rattle), a language like Rust in which a program can carry proofs about itself.

## If you have just lost your files

1. Leave the backup as it is. Stop every job that writes to it or prunes it, and mount it read-only if you can. If its
   disk makes errors, copy it first, and work on the copy.
2. Look for the snapshot: `snapshot_store snapshots /mnt/backup`. Compare host, paths and time, and note its id.
3. Restore into a new folder on another disk, in a place that only you can write to:
   `snapshot_store restore /mnt/backup ID restored`. For a part, find its path with `list`, and add `--path PATH`.
4. Read the lines that start with `missing:`, `fault:` and `left out:`, and look whether the files you need are there.
5. If something is missing, keep what you have and try an older snapshot. If index files are lost, you need no repair:
   a restore also reads the packs that no index names.
6. Delete no other copy before you have opened your files. "Complete" means all that this snapshot has. If restic
   could not read a file on the day of the backup, only restic's output of that day says so.

## Use

    snapshot_store snapshots [--full-ids] REPOSITORY
    snapshot_store list REPOSITORY SNAPSHOT [PATH]
    snapshot_store check [--read-data] REPOSITORY
    snapshot_store restore [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET

`SNAPSHOT` is the start of an id, or `latest`, the last one of all hosts and paths. `latest` is refused while a
snapshot can't be read, since that one might be it, and if two have the same time. The password comes from the file that `RESTIC_PASSWORD_FILE`
names, else from `RESTIC_PASSWORD`, else from the first line of the standard input.

    $ snapshot_store list /mnt/backup latest /home/ada
    folder             - 2026-12-24T12:01:10Z /home/ada
    file         3000000 2026-12-20T08:15:00Z '/home/ada/our trip.jpg'
    $ snapshot_store restore --path '/home/ada/our trip.jpg' /mnt/backup latest restored
    restoring 8f6b846c  2026-12-24T13:19:37.21450357+01:00  laptop  /home/ada
    1 file with 3000000 bytes, 0 folders and 0 links restored
    complete: restored

Paths are printed as bash and zsh read them, so you can paste them. What can't be seen is written as its bytes.

**`check`** reads all snapshots, index files and folder listings, and looks for every piece of every file in the index
and in the packs' own headers. `check --read-data` also reads and hashes all the data. Only that finds a byte that has
changed inside a file. Neither can know of a snapshot that somebody deleted.

**`restore`** goes on if something is damaged. A lost piece of a file becomes zeros. If its length is lost too, the
file ends there. Each file or folder that is not whole is listed. Very old versions of restic could store a size that
differs from the file's content. Such a file is restored, and listed too.

**The target** must not exist. Until the restore is complete, its name is `TARGET.incomplete`, and it keeps that name
if something is missing. It gets its name after the system says that all is on the disk. If a path of the snapshot is
too long for the system, restore a deeper folder with `--path`.

**Room** is estimated before anything is written, and the restore stops if there is less. That also stops a forged
repository of a few kilobytes that unfolds into more files than any disk can hold. For a file system that compresses
there is `--skip-space-check`. Files, folders and links are still counted then.

**Not restored**, but listed: owners, extended attributes, access lists, devices, sockets, pipes, the setuid, setgid
and sticky bits, and which files were hard links of each other. If the folder around the target has a default access
list, new files get it: look at the rights before you share them. Links are restored as they were, also those that
lead out of the target.

**Other programs.** Nothing is written into the repository, and no lock is taken. If `restic prune` runs at the same
time, a restore can miss data. It says what is missing, and often, but not always, that the repository changed. The
target must not lie in the repository. That is checked by device and inode, which some network and overlay mounts
hide. Someone who may write to the folder around the target can move or replace it while the restore runs.

| Status | Means |
|---|---|
| 0 | all was done, and no fault was found |
| 1 | it was done as far as possible. Lines that start with `fault:` or `missing:` say what is wrong. A restore is whole if `TARGET` is there |
| 2 | it was not done, or not all of it. The standard error says why |
| 10, 12 | there is no repository, or the password is wrong, as for restic |

## What is proved

Rattle's checker accepted these statements for every input. They speak of functions, not of your disk: the crate
`store` fetches the bytes and is only tested. You also trust the checker, the compiler, and that nobody finds two
texts with one SHA-256.

- **`check`**, if it ends and lists no faults: each folder listing that is reached from the snapshots that it was
  given has a matching text, each piece of a file has a place in the given index, and with `--read-data` it also
  appears among the verified ids that `store` supplied.
- **Two readings** of one snapshot's tree give the same ordered folder structure and the same contents of regular
  files. The statement leaves out names, times and permissions.
- **`open_blob`** gives only bytes that have the hash, and the length if one is known, that was asked for.
- **`find`**, behind `--path`: the entry that it gives is reached by these names, one in the other, through listings
  that have the hashes that lead to them.
- **Entry names** cannot themselves introduce a parent or an absolute path.
- **SHA-256, HMAC, PBKDF2, scrypt, Poly1305, AES-CTR, and the parts of hexadecimal, Base64 and JSON that are used** do
  what the specifications beside them say.
- **The Zstandard decoder** keeps its arithmetic in range, and only computes and uses the heap. A wrong index would
  stop the program.

[How it is built](docs/architecture.md) has the exact scope of each.

## What is tested or open

- The tests compare restores with the source and with restic's own, damage repositories, forge hostile ones, let
  system calls fail, move folders during a restore, fill disks, and kill the program.
- Only tests say that names, times, permissions, links and index files are read right, and that the decoder's bytes
  are right for index and snapshot files. For pieces of files and folder listings the hash decides that.
- Nobody measured whether the time that an operation takes tells something about the key. Keys are not wiped from
  memory.

## Limits

- x86-64 Linux, and repositories of format versions 1 and 2.
- Each thread holds one piece of a file, or one pack during `check --read-data`. Index files are held in memory: 60 MB of
  them take about 430 MB. Too little memory for a file is told as a fault. Elsewhere it ends the program.
- Zstandard windows over 8 MiB and dictionaries are refused. restic uses neither.

## Build and test

You need x86-64 Linux, a checkout of Rattle at `.cache/upstream` whose library is built as `tools/unproved.sh` says,
and for the tests restic and Python 3.14.

    bazel build //programs/snapshot_store       # checks all proofs, and builds the program
    tools/unproved.sh programs/snapshot_store   # only builds it, into .scratch/unproved/
    tests/run.sh                                # all tests; TMPDIR needs 2 GB, and all is removed at the end

## Others' work in here

- [RustCrypto](https://github.com/RustCrypto): the cryptography is ported from its crates. Each file names its source
  and what differs.
- [zstd-decoder](https://github.com/olivetty/zstd-decoder) by olivetty is copied, and follows
  [libzstd](https://github.com/facebook/zstd) in part. We added contracts and proofs, and changed no code: [the
  list](third_party/README.md).
- [rattle-tls](https://github.com/mikekelly/rattle-tls) by Mike Kelly has the statement of AES that ours is proved
  against: [the list](sealing/third_party/README.md).

If you need one of these blocks for something else, look at
[rattle-sha256](https://github.com/martinshane/rattle-sha256),
[rattle-sha2](https://github.com/mikekelly/rattle-sha2), [rattle-crypto](https://github.com/safdafang/rattle-crypto)
and [coilson](https://github.com/iluebbe/coilson), a JSON library with strong contracts. In Rust,
[rustic](https://github.com/rustic-rs/rustic) reads and writes restic's format, and does far more than this.