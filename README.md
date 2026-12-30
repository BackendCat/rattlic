# rattlic

Gets files back from a [restic](https://restic.net) backup, checks whether a backup is whole, makes new ones that
restic can read, and removes old ones. It needs no restic for that, though restic frees more room. A clean `check` means the index lists every piece.
Use `check --read-data` to check the bytes too.

A Rattle program can [browse snapshots and stream a file](docs/library.md) without taking a lock or changing the repository.
[Build a reader](docs/first-use.md) in a separate folder.

[![proved build](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml/badge.svg)](https://github.com/BackendCat/rattlic/actions/workflows/proved.yml)
[![release](https://img.shields.io/github/v/release/BackendCat/rattlic)](https://github.com/BackendCat/rattlic/releases/latest)
[![Rattle at commit 3237c14](https://img.shields.io/badge/Rattle-3237c14-5cc8b8)](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56)
[![platform: x86-64 Linux](https://img.shields.io/badge/platform-x86--64%20Linux-e9a93c)](#limits)

[If you lost files](#if-you-have-just-lost-your-files) | [Check damaged files](#which-files-did-a-damaged-pack-affect) | [Make a backup](#make-a-backup) |
[Remove old ones](#remove-old-backups) | [Commands](#commands) |
[Speed](#speed) | [Limits](#limits) | [Guarantees](#guarantees) | [Build](#build-it-yourself)

This project is independent of restic's authors. It is written in [Rattle](https://github.com/anthropics/rattle), a
language like Rust whose compiler checks proofs about the code.

> [!WARNING]
> This is an early version, and nobody has audited it. Keep the backup until you have opened your files, and don't let
> rattlic make or prune the only copy that you have.

## If you have just lost your files

1. **Leave the backup as it is.** Stop every job that writes to it or prunes it, and mount it read-only if you can. If
   its disk makes errors, copy it first, and work on the copy.
2. **Get the program.** It needs x86-64 Linux and a processor with AVX2, as most since 2013 have: `grep -c avx2
   /proc/cpuinfo` must not print 0. It needs no libraries, so a rescue system is enough.

   Start in an empty folder on a working disk. Stop if any step fails.

   <!-- script -->
   ```sh
   curl -fLO --fail-early "https://github.com/BackendCat/rattlic/releases/download/v0.9.0/rattlic-0.9.0-linux-x86_64.tar.gz{,.sha256}" &&
     sha256sum -c rattlic-0.9.0-linux-x86_64.tar.gz.sha256 &&
     test ! -e rattlic-0.9.0-linux-x86_64 && tar -xf rattlic-0.9.0-linux-x86_64.tar.gz &&
     cd rattlic-0.9.0-linux-x86_64
   ```
   <!-- output -->
   ```text
   rattlic-0.9.0-linux-x86_64.tar.gz: OK
   ```

   The checksum checks the download. To check [which workflow built it](.github/workflows/release.yml)
   before unpacking, use [gh](https://cli.github.com) 2.68 or later with `gh auth login` and run
   `gh attestation verify rattlic-0.9.0-linux-x86_64.tar.gz --repo BackendCat/rattlic --signer-workflow BackendCat/rattlic/.github/workflows/release.yml --source-ref refs/tags/v0.9.0`.

3. **Give the password** without leaving it in the shell's history. This line waits for it and shows nothing:

   ```sh
   IFS= read -rs RESTIC_PASSWORD && export RESTIC_PASSWORD
   ```

   If `RESTIC_PASSWORD_FILE` is set, that file is taken instead. Use `unset RESTIC_PASSWORD_FILE` to use what you typed.

4. **Find the snapshot.** Replace `/mnt/backup` throughout with the folder that holds `config`. For the
   [nightly job](docs/nightly.md) this is `/mnt/backup/copies`. If it is missing, check that the right disk is mounted.
   Leave `init` for a new backup. Run `./rattlic snapshots /mnt/backup`. Compare host, folder and time, and note the id.
5. **Restore to another disk** than the one that lost the files, into a folder that does not exist yet.
   Run `./rattlic restore /mnt/backup ID /mnt/new/restored`.
   Look under `/mnt/new/restored` for the path in the snapshot. For instance, `/home/ada` becomes
   `/mnt/new/restored/home/ada`. For just one file or folder, add `--path PATH` with its path from
   `find` or `list`. It goes directly under `/mnt/new/restored`.
   For your own files this also avoids asking for ownership of system folders above them.
   Without root, a whole snapshot usually ends with status 1, since the folders above yours cannot go back
   to their owner. The files are then under `/mnt/new/restored.incomplete`. What could not get its saved owner or
   group is yours, with the owner's saved permissions and none for the group or others. To leave out the folders
   above yours, restore with `--path /home/ada`.
6. **Read the lines** that start with `missing:`, `fault:`, `left out:` and `not finished:`, and look whether your files
   are there. If not, keep what you have, and look in all snapshots for a part of the name:

   ```sh
   ./rattlic find /mnt/backup 'last trip'
   ```

   Below each path are its versions, the newest first, each with the snapshot to restore it from. Restore into another
   new folder. Lost index files need no repair.
7. **Delete no other copy** before you have opened your files. "Complete" means all that this snapshot has.

## Example

    $ ./rattlic find /mnt/backup trip
    '/home/ada/photos/last trip.jpg'
      file         3000000 2026-12-20T08:15:00Z in d51fa616 of 2026-12-23T14:20:22Z on laptop, and in 2 other snapshots
      file         2800000 2026-12-01T08:15:00Z in ed0fbba0 of 2026-12-09T14:20:22Z on laptop, and in 1 other snapshot
    $ ./rattlic restore --path '/home/ada/photos/last trip.jpg' /mnt/backup d51fa616 /mnt/new/restored
    restoring d51fa616  2026-12-23T15:20:22+01:00  laptop  /home/ada/photos
    1 file with 3000000 bytes, 0 folders and 0 links restored
    complete: /mnt/new/restored

If a piece of `trip.jpg` is missing, look for `trip.jpg.damaged`. The `missing:` line gives the actual name.
The folder stays `TARGET.incomplete`. **Never copy that folder over your files.**

## Which files did a damaged pack affect?

Use a [build](#build-it-yourself) with `damaged` in `rattlic --help`. The 0.9.0 release lacks this command.
Stop other jobs on the repository. Work on a copy if the disk may be failing.
From a healthy disk with room for the recovered files, run

    ./rattlic.sh damaged /mnt/backup

This reads all data. Each `affected:` line names one file with a damaged version. It gives the UTC date,
full id and host of the newest snapshot with a verified copy, or says `no verified copy`. An unreadable
directory can hide more files. Look for `incomplete:`. Check the hosts if several computers used the same paths.

If a command appears at the end, run it in the same directory. It reads the backup again
and saves those contents under `recovered/SNAPSHOT_ID/` with their original paths. Keep the backup.
[What is checked and what can be missing](docs/commands.md#damaged).

## Get one good file back

A document no longer opens, and last night's backup may already hold the broken one. Follow steps 1 and 2
[above](#if-you-have-just-lost-your-files). The script hides your password as you type. Replace `/mnt/backup`
with your repository folder. Use the file path from `./rattlic.sh find /mnt/backup thesis.docx`.

This lists versions without writing anything. Each line groups copies with the same pieces in the same order.
Identical bytes split into different pieces can appear twice.

    $ ./rattlic.sh versions /mnt/backup /home/ada/thesis/thesis.docx
    list based on pack headers only. Use --read-data to verify or --save to recover
    bb9112be...  first 2026-12-08T21:00:00Z  last 2026-12-09T21:00:00Z  4096 bytes  present (unchecked)  /home/ada/thesis/thesis.docx in 717aa598 on laptop
    bb685f36...  first 2026-12-04T21:00:00Z  last 2026-12-07T21:00:00Z  61540 bytes  present (unchecked)  /home/ada/thesis/thesis.docx in 102b4b68 on laptop
    78b4bc30...  first 2026-12-01T21:00:00Z  last 2026-12-03T21:00:00Z  48213 bytes  present (unchecked)  /home/ada/thesis/thesis.docx in f6b5ac09 on laptop

Here the file shrank to 4096 bytes on 8 December. (The ids are cut short here. The program prints 64 digits.)
Choose an existing private folder on a healthy disk outside the backup in place of `/mnt/new`.
Leave it alone during the save. The command makes `copies` and checks the data as it writes.

    $ ./rattlic.sh versions --save all --to /mnt/new/copies /mnt/backup /home/ada/thesis/thesis.docx
    ...
    saved: bb685f36...  /mnt/new/copies/bb685f36064c9566-thesis.docx

No existing file is replaced. Read any `fault:` or `missing:` lines. Open the `saved:` paths in the order
shown, newest sighting first. Check your last good edit before putting a copy back. [Moved files, one version only, and what the words mean](docs/versions.md).

## Make a backup

Follow step 2 [above](#if-you-have-just-lost-your-files) to get the program.
In the folder you just entered, try saving and restoring one made-up file.
The demo password stays in the subshell. The file `found` shows the path to give to `--path`.

<!-- script -->
```sh
(unset RESTIC_PASSWORD_FILE && export RESTIC_PASSWORD=demo &&
 mkdir photos && printf 'hello\n' > photos/trip &&
 ./rattlic init demo >/dev/null && ./rattlic backup demo photos >/dev/null &&
 ./rattlic find demo trip > found && grep -Fq "$PWD/photos/trip" found &&
 ./rattlic restore --path "$PWD/photos/trip" demo latest copy >/dev/null &&
 cat copy/trip)
```
<!-- output -->
```text
hello
```

For your own files, choose a new password. **Could you get it if this computer were gone?**
If you keep it in a password file, keep a copy you can open without restoring the backup first.
For example, put an encrypted copy beside the repository and keep another copy off that disk.
Try opening it with just what you would have left, including any key file.

    $ ./rattlic.sh init /mnt/backup
    password:
    the new password once more:
    made: repository 5513db7c in /mnt/backup
    Without this password nobody can open the backup. Keep it where you can get it even if this computer is gone and the backup is still locked.
    $ ./rattlic.sh backup /mnt/backup ~/photos
    password:
    2 files with 3000035 bytes, 1 folder, 0 links saved, and the repository grew by 3004146 bytes
    complete: snapshot 2907bb5c

`rattlic.sh` hides what you type, and starts `rattlic`. restic can save into the same repository, and neither saves
again what the other has saved.

- **Stop programs that write** to these files, or export a database first. A file that changes meanwhile may be saved in
  a state that it never had.
- **A new copy relies on what the repository already has**, and looks only at headers and sizes there. So run
  `rattlic check --read-data` now and then, and before you delete originals.
- Read `missing:` for what could not be saved as it was. If the first backup cannot read a folder,
  `snapshots` shows `[incomplete]`. Even then `check --read-data` can say `no faults`. It checks only
  what was saved. Fix the cause, back up again and [restore](#if-you-have-just-lost-your-files)
  the file from the new snapshot. Open it before giving up another copy.
- After a killed backup, the next one goes on, but restic's `forget` and others ask for `restic unlock`.

**To switch to restic**, keep the repository as it is. Stop all jobs that use it. With the password set as in
[step 3](#if-you-have-just-lost-your-files),
run `restic -r /mnt/backup snapshots`, then `restic -r /mnt/backup restore ID --verify --target /mnt/new/copy`
with the id you chose and a new folder. On a read-only disk, use `restic --no-lock` for both commands
only while no job can change the repository. Repeat with a different folder for each older version you need.
Keep the repository for the other snapshots.

[More about `backup`](docs/commands.md#backup).

## Remove old backups

If you used rattlic 0.4 or older or restic, mount your disks and run a backup with this version on each host with the same paths
before your first `forget`. [Check for missing files](docs/guarantees.md#what-can-still-be-lost) in each group.

    $ ./rattlic forget --keep-last 2 /mnt/backup
    removed: e5874bb4  2026-12-21T20:00:01+01:00  laptop  /home/ada/photos
    removed: 86c9a53c  2026-12-22T20:00:01+01:00  laptop  /home/ada/photos
    disappearing: 1 file for /home/ada/photos on laptop
    last in this group: 86c9a53c  /home/ada/photos/trip.jpg
    These snapshot ids are gone. Before prune, restic recover -r /mnt/backup can bring files back in a new snapshot
    2 snapshots removed
    what only they needed is still there: `rattlic prune` removes the packs that hold nothing else
    $ ./rattlic prune /mnt/backup
    18000512 bytes that no snapshot needs stay, in packs that also hold something needed
    2 packs and 2 index files removed, 10489 bytes are free

Read `disappearing:` **before** removal with `--dry-run`. It lists every regular file path that will disappear from a group,
with the newest snapshot that has it. A real run shows the count and up to five paths after removal.
A file with changed contents at the same path does not appear here. If the count is unknown,
check the snapshots before removal. If you used `restic backup .`, [check the paths yourself](docs/commands.md#forget)
even at zero. A single child named like its parent can hide a loss. Keep the log private.

If a trial with `--keep-last` finds snapshots to remove, it prints a command with the same rule and just those ids.
It removes nothing else, and nothing at all if the rule no longer chooses each of them. Look at the list before you use it.

Here `--keep-last 2` checks every group in the repository. Each removal needs two later snapshots of the same host and paths that count and stay.
Add `--keep-tag reviewed` to spare snapshots tagged `reviewed`. Repeat it for other tags.
If any requested tag is missing from the whole repository, nothing goes. Include the option on every run.
If anything would expire, even a trial reads all indexed packs and verifies their pieces.
The real run holds the exclusive lock during that read. A fault stops expiry before removal.
With ids alone, `forget` skips the rule and that read, and can remove the named snapshots even if a pack is missing.
**In a synced or network folder, do not run `forget` or `prune` unattended with 0.8.0 or older.** Such storage can show
an incomplete list of files for a moment. Then a good snapshot, or files that it needs, can go although every command returns 0.
Run them by hand, and first check that `rattlic snapshots` lists every backup you expect. That lowers the risk but can't rule it out.
0.9.0 removes nothing if two of its lists of snapshots differ. That makes the loss less likely, but does not rule it out:
[a snapshot that every list leaves out](docs/guarantees.md#what-we-do-not-promise) can still lose its files. Check the list with 0.9.0 too.

**If you brought snapshots in with `restic copy`, do not use `--keep-last` with 0.8.0 or older on that repository.** A copied
snapshot counts as checked, although it was compared with another repository. The only copy of a file can then go. Remove by id.
0.9.0 does not trust such a snapshot. It keeps its group until you back up the same paths into this repository. It cannot
recognise one case: a backup that 0.8.0 or older made on top of a copy that was forgotten since.

**Removal cannot be undone.** Try `--dry-run` first. Check the repository with
`check --read-data` before removing anything. If `prune` is stopped, the next one does the rest.

Before `prune` walks the trees, it checks the names of the snapshots it read against two listings.
If the names differ, it stops. See [what stays after cleanup](docs/guarantees.md#from-forget-to-prune)
and what the checks can miss.

- If a [gap](docs/commands.md#incomplete-snapshots) remains unaccepted, it tags the snapshot `incomplete`.
  A marked backup can hold the only copy of a file. The comparison includes marked snapshots dated after
  the last unmarked check, excluding future dates. Read the full report before accepting any loss.
  To label backups with restic, use `tag --add`. In snapshots by rattlic 0.8 or older, replacing the tags with `tag --set` erases this warning.
- For `--keep-last`, marked snapshots can go but cannot replace others. Future snapshots stay and do not count.
  Among the rest, if the last snapshot is marked or from rattlic 0.4 or older, the group stays.
  If a disk's folder vanishes when you unmount it, its files look deleted. Give it a [separate backup](docs/nightly.md).
- **A candidate stays if the [loss estimate](docs/commands.md#forget) reaches half its files or bytes.** Look for `kept:`.
  [Less than half can still be lost](docs/guarantees.md#what-can-still-be-lost).
- **If restic left out a file**, it can still report a saved snapshot. The snapshot does not say which files failed.
  Ignore future dates. If the latest backup has no gap check, `forget --keep-last` keeps the newest copy of a
  missing regular file unless the same contents survive under another name in the group. Look for
  [`kept:` and the path](docs/commands.md#forget). The status is 1, even in a trial. A deliberate deletion can
  give the same result. Check the source before removing anything by id. `restic forget` has no such rule.
- **A repository that only gets `restic copy`** of rattlic backups is no longer thinned by `forget --keep-last`.
  It removes nothing, prints `none goes for` and returns 0, so watch the disk. `restic forget` works there,
  but has no rule that protects a last copy.
- **Upgrade every backup and cleanup job together.** `forget` of rattlic 0.8 or older can remove the only
  good copy, also one that a newer version has marked.
- **Do not merge two copies of a repository file by file.** If a copy made with `cp` or `rsync` got backups
  of its own, and so did the first one, copying new files from one into the other can let `forget --keep-last`
  remove the only snapshot that has a file, with status 0. Use `restic copy` instead.
- After **each** restic backup, even with status 0, run rattlic on that host with the same paths and read its report before cleanup.
  Restic alone leaves no warning when a disk goes missing and its folder is empty.
- **[A script for each night](docs/nightly.md)** backs up, forgets and prunes in the right order.
- **A secret is not gone after that.** A pack, often 16 MB, stays if one piece is needed, so `prune` may free little, as here.
  Use `restic prune --max-unused 0` to clear unused pieces and change the secret.
- **Never run rustic beside `prune`**: it takes no lock. rattlic's and restic's backups do.
- **Never remove the lock of a program that may be alive.** The message about a lock says what to do.

[More about `forget` and `prune`](docs/commands.md#forget).

## Speed

On a shared AMD EPYC 9655P Linux server with four cores, 0.7.0 took less time than 0.6.0
on all four commands. Restic was faster on the first three. Each cell gives the median
**elapsed seconds / CPU seconds / peak memory in MiB** over five paired runs with warm files.

| Command | rattlic 0.6.0 | rattlic 0.7.0 | restic 0.20.0 |
|---|---:|---:|---:|
| `backup` | 17.67 / 62.36 / 425 | 6.79 / 22.91 / 403 | 3.82 / 10.11 / 211 |
| `check --read-data` | 9.28 / 33.69 / 282 | 3.77 / 12.26 / 267 | 2.27 / 3.58 / 69 |
| `restore` | 9.31 / 30.04 / 276 | 3.06 / 8.68 / 270 | 2.35 / 3.46 / 134 |
| `snapshots` | 0.88 / 0.87 / 32 | 0.45 / 0.44 / 32 | 0.76 / 0.51 / 45 |

Each backup started with an empty repository and the same 2 GB of generated files
(1.4 GB of random bytes and 600 MB of repetitive text, 5,090 files in all).
The other commands used the same single snapshot made by 0.7.0. Restic ran with its
default compression and `--no-cache`. CPU time includes all threads. Disk speed and the
cost of opening the repository can change the result.

## Limits

- x86-64 Linux with AVX2, and repositories in a folder, of format versions 1 and 2. For one on a server or in a cloud,
  copy it to a disk first, or use restic. It repairs nothing: restic and
  [rustic](https://github.com/rustic-rs/rustic) do.
- **`backup` does not compress.** Texts took four times as much room as with restic. It reads every file each time, and
  can't leave files out.
- Restore keeps hard links between files or symbolic links in the selection. The space
  check counts each name separately. If a link fails, check for separate copies before editing.
- Restore checks Linux user attributes and POSIX access lists on files and folders. It reports other
  attributes as missing, including file capabilities. SELinux labels get one `left out:` line and
  leave the status at 0, since the system labels new files itself.
- Restore uses numeric owners and groups, including on symbolic links. If it cannot set them,
  it names the entries, keeps `TARGET.incomplete` and returns 1. Restoring another account's
  files usually needs root. [Details](docs/commands.md#restore).
- On a disk that keeps no permissions, such as exFAT, FAT or NTFS as usually mounted, restore says that everybody
  who can open the disk can read the files, sets no owners or permissions, and returns 1.
  [Details](docs/commands.md#restore).
- Restore keeps sticky bits and setgid on folders. It skips devices, sockets, pipes,
  all setuid bits and setgid on files. **For scripts**, these omissions now mean status 1
  and `TARGET.incomplete`. Each has both a `left out:` and a `missing:` line.
- 60 MB of index files take 430 MB of [memory](docs/commands.md#what-it-needs-and-refuses).

## Commands

    rattlic init REPOSITORY
    rattlic backup [--accept-missing ID] REPOSITORY PATH...
    rattlic snapshots [--full-ids] REPOSITORY
    rattlic find REPOSITORY NAME
    rattlic versions [--also PATH]... [--read-data] [--save ID|all --to FOLDER] REPOSITORY PATH
    rattlic list [--host HOST] REPOSITORY SNAPSHOT [PATH]
    rattlic check [--read-data] REPOSITORY
    rattlic damaged [--save DIGEST --to FOLDER] REPOSITORY
    rattlic restore [--host HOST] [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET
    rattlic forget [--dry-run] REPOSITORY SNAPSHOT... | --keep-last N [--keep-tag NAME]... REPOSITORY
    rattlic forget [--dry-run] --keep-last N [--keep-tag NAME]... -- REPOSITORY SNAPSHOT...
    rattlic prune [--dry-run] REPOSITORY

`SNAPSHOT` is the start of an id, or `latest`, the last one of all hosts and paths, or of `HOST`. `NAME` is a
part of a name.

- `check` finds a changed byte inside a file only with `--read-data`.
- `restore` leaves zeros for a lost piece of known length. If its length is unknown, the file ends there.
  Read `missing:` for the name on disk. The folder stays `TARGET.incomplete` while something is missing.
- The status is 0 if all was done, 1 if lines with `affected:`, `fault:`, `missing:`, `incomplete:` or `kept:` say what is wrong, and 2 or
  10 to 12 if the command failed. Status 4 means the repository changed but the report failed.
  Check what changed before you repeat the command.

[Every option, line and status](docs/commands.md).

## Guarantees

Rattle's checker accepted these statements about functions for every input. Tests cover the disk operations,
including interruption during reads, writes and removals.

- **`check`**, if it ends without faults: each folder listing that is reached from the given snapshots has a matching
  text, and each piece of a file has a place in the index.
- **`damaged`** checks each piece against the next expected id and counts its actual bytes. The final check requires all
  pieces and agreement with any given size. Tests cover which paths and snapshots the program supplies.
- **`open_blob`** gives only bytes that have the hash that was asked for.
- **`--path` and `find`** give only entries that are reached by the printed names.
- **`backup`** writes a snapshot or says "complete" only if each piece that it named is in a synced index file.
- **`forget --keep-last N`** requires N later snapshots that count and stay. Each removal must lose less than half
  of the files and less than half of the bytes by the program's measure, or lose nothing,
  whatever the order of backups, removals and wrong clocks before. What the disk says of tags, times and files is tested.
- **`prune`** removes no pack that has a copy of anything that a snapshot needs. If the starting checks pass
  and writers follow the [disk model](docs/architecture.md#how-a-prune-ends-well-or-tells), the pieces remain
  available even if a power cut interrupts removal.
- **The cryptography, hexadecimal, Base64 and JSON** do what the specifications beside them say.

The backup checks one answer per supplied name and compares names, owners, attributes, permissions and modification times
when reading back a tree. The restore checks piece ranges and file lengths. Tests cover the directory
walk, reading index files, writing to disk and reporting what happened.

**[All promises](docs/guarantees.md)**, with the proof or test that holds each, what they rely on, and what we do not promise.
[How it is built](docs/architecture.md).

## Build it yourself

You need [Bazelisk](https://bazel.build/install/bazelisk) as `bazel`, and Rattle at commit
`3237c1496bb7566637d2bacf51c67d8c984d4e56` in `.cache/upstream`, built or from
[rattle-prebuilt](https://github.com/BackendCat/rattle-prebuilt).

    bazel build //programs/rattlic          # checks all proofs, and builds the program
    tests/run.sh                            # all tests, with restic and Python 3.14; allow 5 GiB in TMPDIR

## License

[MIT](LICENSE). SHA-256 and scrypt come from [passhash](https://github.com/BackendCat/passhash).
The cryptography is ported from [RustCrypto](https://github.com/RustCrypto), and the cutting of files
from [restic/chunker](https://github.com/restic/chunker) by Alexander Neumann. Go's library has the list of characters
that restic escapes. The decoder is
[zstd-decoder](https://github.com/olivetty/zstd-decoder) by olivetty, which follows
[libzstd](https://github.com/facebook/zstd) in part. The statement of AES is from
[rattle-tls](https://github.com/mikekelly/rattle-tls) by Mike Kelly. What was changed: [decoder](third_party/README.md),
[AES](sealing/third_party/README.md). `LICENSES-OF-OTHERS.txt` in a release has their
licences, and those of Rattle's library.

AI agents (Claude and Codex) wrote the code, the proofs and the texts. [docs/guarantees.md](docs/guarantees.md) says what is proved, what is tested and what is trusted.
