# The commands

    rattlic snapshots [--full-ids] REPOSITORY
    rattlic find REPOSITORY NAME
    rattlic list [--host HOST] REPOSITORY SNAPSHOT [PATH]
    rattlic check [--read-data] REPOSITORY
    rattlic restore [--host HOST] [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET

Options may stand in any place. What follows `--` is no option, for a name that starts with one. None of the commands
writes into the repository.

**`REPOSITORY`** is a folder that restic made. For a repository on a server or in a cloud, copy it to a disk first.

**`SNAPSHOT`** is the start of a snapshot's id, as long as no other id starts so, or `latest`: the last one of all hosts
and paths, or with `--host HOST` the last one of this host. `latest` is refused while a snapshot can't be read, since
that one might be it, and if two have the same time. `list` says on the standard error which one it took, and `restore`
in its first line. `--host` is refused beside an id.

**The password** comes from the file that `RESTIC_PASSWORD_FILE` names, else from `RESTIC_PASSWORD`, else from the first
line of the standard input. So a file that is still set wins over what you type. Spaces around the password in a file
are left out, as restic does. In a variable or a line they count.

**Names and paths** are printed as bash and zsh read them, so you can paste them.

## `snapshots`

One line for each: id, time, host and the paths that were given to `restic backup`. These are paths of that machine, and
not those in the snapshot: after `restic backup photos` it says `/home/ada/photos`, and the path inside is `/photos`.
`--full-ids` prints all 64 digits.

## `find`

Looks in all snapshots for files and folders whose own name contains `NAME`, whatever is written in capitals. It knows
no patterns. The two sharp s of German and `SS` are the same, but an accent that is written in another way is not: if
you don't find a name, try a part of it without accents.

    '/photos/last trip.jpg'
      file         3000000 2026-12-20T08:15:00Z in d51fa616 of 2026-12-23T14:20:22Z on laptop, and in 2 other snapshots

| Part | Means |
|---|---|
| the first line | the path inside the snapshot, for `--path` and for `list` |
| `file` | or `folder`, `link` or `special`: a device, socket or pipe. A `special` one is found and listed, but not restored |
| `3000000` | the bytes of a file, or how many files a folder has in it and below. `-` for a link, and for a folder that can't all be read |
| `2026-12-20...` | when it was changed, in UTC |
| `in d51fa616` | the newest snapshot that has it so: restore from this one |
| `of 2026-12-23...` | when that snapshot was made, in UTC. If two were made in one second, with the fraction |
| `on laptop` | the host of that snapshot. The others may be of other hosts |
| `2 other snapshots` | have it too. None of them is newer, but one may have been made at the same moment |

There is one such line for each version under a path, the newest first. The paths themselves are not in the order of
time. Two entries are one version if they have the same content, size and time. For a folder, the content is all that is
below it. So a folder in which something changes every day has a line for every day, and the number of files helps to
choose. Two entries that differ **only** in permissions, owner or a fraction of a second are one version. If you need
one of those, restore from the snapshot by its id.

`the path is there twice` marks an entry in a damaged listing. `restore --path` can't know which one is meant and
refuses it, so restore the folder around it, or another snapshot. The number of others is then the least that it can be.

If nothing is found, the standard error says so and the status is 0, since all was searched. If something could not be
read, it says that instead, with the first fault, and the status is 1.

A name in many files takes memory: the entries that fit are held for each distinct folder listing. One that fits 20,000
files in a folder with 32 versions took 270 MB, and one that fits a single file 80 MB. A longer `NAME` takes less.

## `list`

One line for each entry of the snapshot, or of `PATH` in it: kind, size, time in UTC, and path. A folder comes before
what is in it.

## `check`

Reads all snapshots, index files and folder listings, and looks for every piece of every file in the index and in the
packs' own headers. `--read-data` also reads and hashes all the data. Only that finds a byte that has changed inside a
file. restic calls a piece a data blob, and a folder listing a tree.

It can't know of a snapshot that somebody deleted.

## `restore`

Goes on if something is damaged. A lost piece of a file becomes zeros. If its length is lost too, the file ends there.
An entry that can't be read is skipped, and all others are restored. Each of these is listed. If the snapshot itself or
an entry on the way to `PATH` can't be read, nothing is restored, and the status is 2: try another snapshot.

`--path PATH` restores one file or folder, with a path that `find` or `list` prints.

`TARGET` must not exist. Until the restore is complete, its name is `TARGET.incomplete`, and it keeps that name if
something is missing. Choose a place that only you can write to. If there is less room than the restore needs, it stops
before it writes. For a file system that compresses there is `--skip-space-check`. Links are restored as they were, also
those that lead out of the target. [More on this](architecture.md#where-a-restore-goes).

## The lines at the end

| Line starts with | Means | Status |
|---|---|---|
| `fault:` | something in the repository is damaged or can't be read | 1 |
| `missing:` | this was in the snapshot, and is not in the target, or not whole | 1 |
| `left out:` | a restore never makes this, such as owners or devices | |
| `not finished:` | a file whose copy or backup was cut off. It is not looked at, and may be the last snapshot | |

## The status

| Status | Means |
|---|---|
| 0 | all was done, and no fault was found. Also if `find` finds nothing |
| 1 | it was done as far as possible. Lines that start with `fault:` or `missing:` say what is wrong. A restore is whole if `TARGET` is there |
| 2 | it was not done, or not all of it. The standard error says why. Also if the output can't be written, as on a full disk |
| 10 | there is no repository, as for restic |
| 12 | the password is wrong, as for restic |
