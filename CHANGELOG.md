# Changes

## Unreleased

- `backup` tags a snapshot `incomplete` when previously saved entries can't be read or a requested folder
  or mount with contents is now empty. Restore access and try again. Use `--accept-missing ID` only after
  checking the gaps in that backup. `snapshots`, `list` and `restore` show the mark.
- `backup` records the parent, warns about clock order and reports folders that changed during the walk.
  It refuses to recreate a missing snapshots folder while indexes or packs remain.

- `forget --keep-last` counts only later backups without the tag `incomplete`. Future snapshots stay and do not
  count. A replacement must also be later than the parent if it is still there and its date has passed.
- A snapshot that would lose at least half its files or bytes stays. Read the `kept:` lines and check the missing
  or shortened files before removing it by id. Future dates and these losses give status 1, also with `--dry-run`.
  If a folder listing can't be read, no snapshot goes automatically.
- `restore` brings back deeply nested folders even when the whole path is too long for one system call.
- Someone who could replace a folder with a link during a restore could make it overwrite a file outside the target.
  `restore` now refuses to follow the link. Keep the destination private.
- When there is too little room, `restore` suggests taking one file or folder with `--path`.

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
