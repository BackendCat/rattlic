# Changes

## 0.4.0

- `forget` removes snapshots by their ids, or all but the last N of the same host and paths.
- `prune` removes the packs that no snapshot needs, and the index files that name them. It is proved that no pack goes that
  has a copy of anything needed, and that every snapshot stays whole wherever a prune is stopped, as far as
  [the architecture](docs/architecture.md#how-a-prune-ends-well-or-tells) says. A pack with one needed piece stays whole, so after small
  backups it may free little.
- Both take a lock that excludes other programs, and both have `--dry-run`.
- A file of the repository that goes while another command reads is named as such, with the advice to run it again.

## 0.3.0

- `init` makes a repository, and `backup` saves files and folders into it, or into one of restic's.

## 0.2.0

- `find` looks for a name in all snapshots, and `--host` takes the latest snapshot of one host.

## 0.1.0

- `snapshots`, `list`, `check` and `restore`, for repositories that restic made.
