# Changes

## 0.6.0

- `forget` reports regular file paths disappearing from each group and the newest snapshot with each file.
  Try `--dry-run` for every path. The list matches relative restic paths when possible and flags uncertain counts.
  After removal it shows at most five paths per group and how to try `restic recover` before `prune`.
  Even `forget REPOSITORY ID` now reads listings for the whole group. A real removal holds an exclusive lock
  during that work. Allow about 10 seconds on a warm SSD for a million files in 30 snapshots. Slow disks take longer.

- `forget --keep-last N` accepts repeated `--keep-tag NAME` to spare matching snapshots.
  Any requested tag missing from the repository stops removal with status 2.

- A missing indexed pack now stops `forget --keep-last` with status 2. Read the repair advice.
  Naming ids still removes them despite damage. Check the warning in a trial and run `check --read-data` first.

- `backup` reports a disk's inaccessible root-only `lost+found` as `left out:` with status 0
  if absent from all snapshots compared and not requested itself. Check it for files recovered by fsck.

## 0.5.0

[When an old backup goes and what can still be lost](docs/guarantees.md#when-an-old-backup-goes).

- `backup` checks missing entries and empty folders against earlier backups, including disks directly under `/` such as `/photos`.
  It tags the snapshot `incomplete` for each unaccepted gap it finds or cannot rule out. It names each gap before offering `--accept-missing ID`.
- **Before, a few bad nights could remove the last good copy of a file.** `forget --keep-last N` now excludes incomplete and future
  snapshots from the count. If the newest snapshot of a host and paths outside the future is incomplete or by rattlic
  0.4 or older, the whole group stays. The report asks for a fresh backup when this stops a removal.
- New snapshots record the rattlic version. After the last unmarked check, even incomplete snapshots
  enter the comparison. Future dates are skipped. A marked snapshot can hold the only copy of a file.
- `--accept-missing` needs a snapshot from rattlic 0.5 or later. It cannot excuse a gap against a later date.
- Before cleanup after restic, make a rattlic backup of the same paths on the same host, even if restic returned 0.
- `forget --keep-last` reports `kept:` and returns 1 for future dates or a candidate whose estimated loss reaches half its files or bytes.
- A replacement must also be newer than the parent if the parent is still there and not from the future. `backup` says if the clock looks wrong, with status 1.
- `backup` refuses if the folder `snapshots` is missing although there are index files or packs.
- `backup` says how many folders changed while it ran, since a file that was moved meanwhile may not be in the snapshot.
- `restore` brings back files whose path is longer than the system takes.
- **`restore` could be led out of the target** by another program that put a link in place of a folder, or a hard link in place of a file, while it ran.
  It writes through neither now.
- `restore` goes on if the disk refuses a link, and names it. If there is too little room, it names `--path`.
- [A script for each night](docs/nightly.md), tested over two years of nights, and [how to recover on another computer](docs/commands.md#recover-on-another-computer).

## 0.4.0

- `forget` removes snapshots by their ids, or all but the last N of the same host and paths.
- `prune` removes the packs that no snapshot needs, and the index files that name them. It is proved that no pack goes that
  has a copy of anything needed, and that every snapshot stays whole wherever a prune is stopped, as far as
  [the architecture](docs/architecture.md#how-a-prune-ends-well-or-tells) says. A pack with one needed piece stays whole, so after small
  backups it may free little.
- Both take a lock that excludes other programs, and both have `--dry-run`.
- A lock that a restart or a power cut left no longer stops anything for ever: on the same machine it goes when it is 30 minutes old.
- If two programs find one dead lock at the same moment, both go on. Before, one of them could end and say that its own lock was lost.
- An option that is not known is named, instead of only printing the usage.
- Ctrl+C ends `backup` soon also while it reads the repository, and a program that slept writes its lock again before it goes on.
- An error while a folder of the repository is looked at is told, and no longer taken for a folder that isn't there.
- `check` says that the data of the files was not read, if it was called without `--read-data`.
- [The promises](docs/guarantees.md) are listed in one place, each with the proof or the test that holds it.
- A file of the repository that goes while another command reads is named as such, with the advice to run it again.

## 0.3.0

- `init` makes a repository, and `backup` saves files and folders into it, or into one of restic's.

## 0.2.0

- `find` looks for a name in all snapshots, and `--host` takes the latest snapshot of one host.

## 0.1.0

- `snapshots`, `list`, `check` and `restore`, for repositories that restic made.
