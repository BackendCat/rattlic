# The commands

    rattlic init REPOSITORY
    rattlic backup [--accept-missing ID] REPOSITORY PATH...
    rattlic snapshots [--full-ids] REPOSITORY
    rattlic find REPOSITORY NAME
    rattlic list [--host HOST] REPOSITORY SNAPSHOT [PATH]
    rattlic check [--read-data] REPOSITORY
    rattlic restore [--host HOST] [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET
    rattlic forget [--dry-run] REPOSITORY SNAPSHOT...
    rattlic forget [--dry-run] --keep-last N REPOSITORY
    rattlic prune [--dry-run] REPOSITORY
    rattlic --version

`--help` prints all of them, also after a command. An option that is not known ends the program, and is named. A value stands behind a space, as in
`--keep-last 7`. Options may stand in any place. What follows `--` is no option, for a name that starts with one. Only `init`,
`backup`, `forget` and `prune` write into the repository. No file in it is ever changed. Only `forget` and `prune` remove
what another run has made, apart from the lock files of programs that have ended.

**`REPOSITORY`** is a folder that restic or `init` made. For a repository on a server or in a cloud, copy it to a disk first.

**`SNAPSHOT`** is the start of a snapshot's id, as long as no other id starts so, or `latest`: the last one of all hosts
and paths, or with `--host HOST` the last one of this host. `latest` is refused while a snapshot can't be read, since
that one might be it, and if two have the same time. `list` says on the standard error which one it took, and `restore`
in its first line. `--host` is refused beside an id.

**The password** comes from the file that `RESTIC_PASSWORD_FILE` names, else from `RESTIC_PASSWORD`, else from the first
line of the standard input. So a file that is still set wins over what you type. Spaces around the password in a file
are left out, as restic does. In a variable or a line they count. The program can't hide what is typed on a terminal.
`rattlic.sh`, which lies beside it in a release, does that: it takes the same arguments and starts the program.

**Names and paths** are printed as bash and zsh read them, so you can paste them.

## Recover on another computer

Use x86-64 Linux with AVX2. Check that `grep -c avx2 /proc/cpuinfo` gives more than zero. Unpack your trusted release
archive with `tar -xf` followed by its name. Change into the folder it made. Keep `rattlic.sh` and `rattlic` together.
The script hides the password as you type. Status 12 means a wrong password. Check the disk and try again.
There is no need to run `init`. Leave the repository read-only and stop any `prune`.

In these examples, change `/mnt/backup` to the folder that contains `config`. Use your own snapshot ids and paths.
The first line lets you type the password even if the shell has an old one set.

    unset RESTIC_PASSWORD RESTIC_PASSWORD_FILE RATTLIC
    ./rattlic.sh snapshots /mnt/backup
    ./rattlic.sh find /mnt/backup 'last trip'
    ./rattlic.sh list /mnt/backup d51fa616 /photos

For everything, pick an id by date and host from `snapshots`. For one file, take the path from `find`.
The date after `of` is the date of the snapshot. The earlier column is when the file changed.
To get last month's copy, take last month's id from `snapshots` and check the path with `list`.
Several snapshots may share one line in `find`.

Choose a private place on another disk. Make the parent once. Run whichever restore you need.

    mkdir -m 700 "$HOME/recovery"
    ./rattlic.sh restore /mnt/backup d51fa616 "$HOME/recovery/all"
    ./rattlic.sh restore --path '/photos/last trip.jpg' /mnt/backup d51fa616 "$HOME/recovery/one"
    ./rattlic.sh restore --path '/photos/last trip.jpg' /mnt/backup 513da67c "$HOME/recovery/older"

Look for `all/photos/last trip.jpg`, `one/last trip.jpg` or `older/last trip.jpg` under `recovery`.
Read the [lines at the end](#the-lines-at-the-end) and check the files before you rely on them. Keep the backup.
On a healthy disk, `./rattlic.sh check --read-data /mnt/backup` tests every piece, even in other snapshots.

**Another user** needs a readable repository and access through the folders above it and the destination.
For `Permission denied`, use a private copy readable by that account and a destination under its own home.
New files belong to the user doing the restore. Owners, access lists, extended attributes, hard links,
special permission bits and special files are left out. Use restic if you need them.

## `init`

Makes a repository of format version 2, in a folder that is new or empty. The `lost+found` of a new disk may be in it. If it
fails, it removes what it made.

On a terminal it asks twice for the password, and once if `RESTIC_PASSWORD` is set, to compare the two, since nobody saw what
was typed into the variable. It doesn't ask if `RESTIC_PASSWORD_FILE` is set: a file can be looked at. An empty password is
refused. Without the password nobody can read the backups, so keep it in another place than they are.

A repository on NTFS, NFS or a mount of `rclone` works. There a file can't get its name in a call that fails if the name is
taken, so the program looks first. In a repository no two files with different content can get one name. NFS and `rclone`
were not tried, but only the error that they give.

## `backup`

Saves each `PATH`, a file or a folder of this machine with all that lies in it, as one snapshot. The path inside is always
the full one: after `rattlic backup R photos` it is `/home/ada/photos`, where restic would write `/photos`.

It saves the names and contents, times, rights, owners, extended attributes with access lists, links, devices, pipes, and
which files are hard links of each other. **Not saved** are the time when a file was made, what `chattr` sets, and that a
file has holes: these are saved as zeros. `rattlic restore` puts back less than `restic restore` does, as
[the limits](../README.md#limits) say.

| Line starts with | Means |
|---|---|
| `missing:` | this is not in the snapshot, or not as it was, and the line says why. The status is 1 |
| `incomplete:` | this backup has a gap and is tagged `incomplete`. The status is 1 |
| `fault:` | check the repository, the clock or the id given for acceptance. The status is 1 |
| `left out:` | a socket, the content of `/proc` and `/sys`, or the repository itself, if it lies in a `PATH`. That is no fault |

A line with `missing:` stands for one of these:

- It could not be read. Nothing of it is in the snapshot.
- The file changed while it was read. What was read is saved, and may be a mix of old and new.
- The names of one file, which are hard links, were read with different contents, since it changed in between. Both
  contents are in the snapshot, but restic restores one file for all its names, so one content is lost.
- A `PATH` that you gave became something else while the backup ran, or was left out, such as a socket.

If a `PATH` is not there or is a link, nothing is saved, and the status is 2. For a link the message says where it leads:
name that place. The same goes for a `PATH` that lies in another one behind a link, since of the other one only the link
would be saved. A `PATH` with `..` in it is refused.

**If a backup is tagged `incomplete`**, check the paths it names. For example, a disk that was mounted yesterday
may look like an empty folder today. Mount it again or restore access and run the backup again. If a file is
gone, get it back from the snapshot on its line. Each night with the same gap gets the same warning. The backups
take space and do not count towards `--keep-last`. Check the free space.

If the change is intended, look at the marked snapshot first. The report shows up to five paths and a count
of any others. Check those too. Use the command in the report, with the id of the backup you just checked.

    rattlic backup --accept-missing ID REPOSITORY PATH...

This makes a new backup. It accepts only gaps also in ID. A new gap can still mark it. If a file is still
unreadable, its `missing:` line and status 1 remain even after acceptance. Use the full id or at least eight
digits that name it alone. If ID is gone, ambiguous, unreadable or from another group, the backup still runs,
accepts nothing and reports a fault. Once a later rattlic backup counts, ID accepts nothing more.
This protects files added or recovered since ID. Remove the option after use.

You can also remove the tag from a reviewed backup with `restic -r REPOSITORY tag --remove incomplete ID`.
This accepts the whole snapshot and changes its id. Look up its new id with `snapshots`. Restic shows tags and
can use a tagged backup as a parent. **Restic's own `forget --keep-last` counts it as a replacement.**

**What gets a mark.** For each entry it could not save, including one that vanished during the walk, rattlic
looks for that path in earlier backups. If it was there, this backup gets a mark. A folder now empty also
counts as a gap if it had contents and was a requested `PATH` or on a different device from its parent. A file
that was never readable, a file saved while changing, and a missing attribute alone do not cause a mark.

Only backups of this host and these paths count. Marked and future snapshots are skipped. Rattlic prefers its own
backups, since other programs can save partial backups without marking them. It uses the ones with no later
replacement by the dates under [forget](#forget). Usually that is one. A clock set back can leave several.
If no rattlic backup counts, it uses the same test among the others. If a different layout hides a requested
path, as with a relative path saved by restic, a gap is treated as uncertain and marks the backup. A needed
listing that can't be read also gives a fault.

**The clock.** The parent is the newest snapshot of the group seen at the start, even if marked.
If its time is at or after the start, the backup is saved with status 1. Check the clock and the dates
before relying on `latest` or removing anything.

**A lost snapshots folder.** If index files or packs remain, `backup` refuses with status 2 and `check` reports
a fault. Recover the folder from a complete copy before backing up or pruning. If you cannot, keep the damaged
repository and start a new one elsewhere. A copy of an unused repository can omit empty folders.

**Stop the programs that write** to what you save, or export a database first and save the export. A file that is
written to while it is read may be saved in a state that it never had, and that can't always be noticed: the program
compares its size and times before and after. The same goes for a folder: the list of its files may be a little older or
newer than the files. At the end, rattlic checks each folder's modification and change times against those from
before it read the names. One line warns how many changed or could no longer be checked. A file moved into a
folder already read can be missing. Run again with a quiet source. The warning alone leaves the status unchanged.

**Times** are saved with the offset that the local zone had at each of them, as restic does it. So `restic forget --keep-daily`
counts the days of the clock on the wall. The zone comes from `TZ` or `/etc/localtime`. If it can't be read, times are saved in
UTC, and a line says so. Where an offset had seconds, mostly before 1972, Go leaves them out and so names another moment.
Here the moment stays right, and such a time is not the same text as restic's.

**Progress.** On a terminal, a line on the standard error says every few seconds how many files and bytes were read. If the
standard error is no terminal, nothing is printed before the end.

**A new copy relies on what the repository has already.** Of an old pack only the header and the size are looked at. If
they are wrong, a `fault:` line names it, and what it held is saved again. A byte that has changed inside is not noticed,
and restic doesn't notice it either in a backup. So run `rattlic check --read-data` now and then, and always before you
delete the originals.

Each file is read whole each time, also if it did not change. What the repository has already is not written again. All
that is encrypted is opened again and compared before it is written, so that a mistake of the memory or the processor does
not go unseen into the backup. On one laptop, 180 MB of new files took 3.2 seconds and 266 MB of memory, and restic 1.2 seconds and 361 MB.

**Nothing is compressed.** Two folders of 20 MB, one of source code and one of documentation, took four times as much room
as with restic. For photos, music and films there is hardly a difference.

**When it is safe.** The last line comes after all was synced, also what the backup only found in the repository. If the
program is killed or the power fails before, there may be no new snapshot. The next backup goes on from what is in an index file
already, and saves the rest again. Up to about 1 GB may then lie there twice: [`prune` says so](#prune).

**Locks.** Several backups may run at the same time, also restic's. While one runs, `restic prune` and `restic check`
refuse, and while they run, `backup` refuses with status 11 and says who holds the lock and since when. A backup that was
killed leaves its lock file. The next backup goes on, but those commands of restic that need the repository for themselves
refuse until you type `restic unlock`: `prune`, `check`, `forget`, `tag`, `repair index`, `repair snapshots`, `recover` and
`migrate`. It takes away only the locks of programs that are gone. A lock file that is damaged stops every backup. If no
other program uses the repository, `restic unlock --remove-all` removes it.

A lock that a restart or a power cut left is removed by the next `backup`, `forget` or `prune` on the same machine, once it is 30 minutes old. Before,
the message says so. The lock has a hash of `/etc/machine-id` for that, and never the id itself. Where there is no such id, or for the lock of
another machine, the message names the file. Delete it only if you are sure that its program does not run any more, on any machine.

**Never remove the lock of a program that may still be alive**, also not of one that is paused. If the lock of a backup is gone, the backup
stops and writes no snapshot, since a `prune` may have removed what it relies on. But between its last look at the lock and what it
does then, that can't be excluded. After such a loss, run `check`. If index files are wrong, `restic repair index --read-all-packs` writes them anew.

## `snapshots`

One line for each: id, time, host and the paths that were given to `restic backup`. These are paths of that machine, and
not those in the snapshot: after `restic backup photos` it says `/home/ada/photos`, and the path inside is `/photos`.
`--full-ids` prints all 64 digits. A tagged snapshot shows `[incomplete]`. It can still be `latest`. If so,
`list` shows the mark on standard error and `restore` in its first line. Restoring what is there can succeed
even when a file you need was never saved.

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
file, and without it a line says that the data was not read. restic calls a piece a data blob, and a folder listing a tree.

It can't know of a snapshot that somebody deleted. A pack whose header is longer than 16 MiB is a fault, since restic can't
read it, though this program can.

## `restore`

Goes on if something is damaged. A lost piece of a file becomes zeros. If its length is lost too, the file ends there.
An entry that can't be read is skipped, and all others are restored. Each of these is listed. If the snapshot itself or
an entry on the way to `PATH` can't be read, nothing is restored, and the status is 2: try another snapshot.

**One file or folder.** Give `--path PATH` with the path inside the snapshot, as printed by `find` or `list`.
It goes straight under `TARGET` with its own name. Without this option the whole tree goes there.

**Deep folders.** A restore opens one folder at a time, even below the 900 levels that `backup` can save.
Each name must fit on the destination. Choose a short target name and leave room for `.incomplete`.
If the shell says "Argument list too long", pick a folder higher up. Give its shorter path to `list`
or `restore --path`. Leave space for everything in that folder. The whole restore needs no path argument.

**A new target.** Choose a place only you can write to. Both `TARGET` and `TARGET.incomplete` must be absent.
The restore starts under the second name. It gives the folder its final name after all files are whole and synced.
If something is missing or the restore stops early, keep what you have and try again under a new name.
A link can still point outside the restored folder. Check where it leads before you use it.

**Space.** If the estimate is too large, try one file or folder with `--path`, or a larger disk.
Use `--skip-space-check` only if the disk can take more because it compresses. The disk can still fill up.
The error says where the restore stopped.

**Privacy.** Prefer a private Linux file system. On some mounts, including NTFS, a file only you could read
may become readable and writable by everyone, even under `TARGET.incomplete`. Check the rights before you share the disk.
If only times or permissions are missing, the count at the end says that the files are whole apart from that.

## `forget`

Removes snapshots, and prints a line for each. What they needed stays until `prune` runs. **It can't be undone**, so try it
with `--dry-run` first, which says what would go and changes nothing.

    removed: e5874bb4  2026-12-21T20:00:01+01:00  laptop  /home/ada/photos
    removed: 86c9a53c  2026-12-22T20:00:01+01:00  laptop  /home/ada/photos
    2 snapshots removed
    what only they needed is still there: `rattlic prune` removes the packs that hold nothing else

- `forget REPOSITORY SNAPSHOT...` removes those that you name, each by 8 digits of its id or more, as `snapshots` prints
  them. `latest` is refused.
- `forget --keep-last N REPOSITORY` compares backups of the same host and paths. For one to go it needs N strictly later
  backups without the tag `incomplete`. A marked snapshot can go once it has replacements. No other tag affects the count.

**Check the dates.** A future snapshot stays and does not count. Check the clock on the machine that made it.
If a snapshot names a parent that is still there and is not in the future, each replacement also has to be later than
that parent. This protects a new backup when the clock went back. Backups with equal times never replace each other.

**When incomplete backups stop expiry**, a line says how many there are in the group, since when, and how to go on.
Restore access and back up again. If you mean to leave the files out, check the latest marked backup before using
the printed `rattlic backup --accept-missing ID REPOSITORY PATH...` command. You can run `forget --keep-last` after
status 1 from a rattlic backup that marks gaps. After restic use it only after status 0.

**What would be lost?** Before removing anything, rattlic reads the folder listings. If a listing can't be read or a
snapshot file is unfinished, automatic removal stops. Each candidate is compared with all the snapshots its group
keeps by the count above. Each hard link counts as a separate name.

- If the same sequence of data pieces is still there anywhere, nothing is lost, even if the file moved.
- Otherwise, look at the largest file still at that path. If it is smaller, the difference counts as lost bytes.
- If there is no such file, the file and all its bytes count as lost. A directory or link in its place does not count.

If at least half the files or at least half their bytes would be lost, the snapshot stays. A snapshot with no files
has nothing to lose. A `kept:` line gives the counts, a few missing or shortened files and the command to remove that snapshot by
id. **Run it only if you meant the loss.** The next run checks again. A future date also gets a `kept:` line.
After five lines there is a count of the rest. Either reason gives status 1, even if other snapshots went.
`--dry-run` gives the same warnings and status for the same state of the repository and clock.

If a host or a path of a snapshot is not UTF-8, several names may look the same in it. Nobody can tell its group then, so `--keep-last`
keeps it, and says so.

If `forget` is stopped, it names the snapshots that went.

Restic's `forget` does not make these checks. Its `--keep-daily` option is absent here.

## `prune`

Removes the packs that hold nothing that a snapshot needs, and the index files that name them. **It can't be undone.**

    18000512 bytes that no snapshot needs stay, in packs that also hold something needed
    2 packs and 2 index files removed, 10489 bytes are free

New index files may need more room than what goes. Then the last line says by how much the repository grew.

`--dry-run` says what would go. It takes no lock and works on a read-only disk.

**What stays.** A pack goes only as a whole. If one piece in it is needed, all of it stays, and a line says how many bytes that no
snapshot needs stay for that reason. **That can be nearly all.** Above, each of four backups had added 15 MB to one or two packs,
together with a file that was still there later. Large backups whose files are all gone free the most. `restic prune` writes such
packs anew and so frees more. These stay too:

- **A pack that no index file names, with a copy of something needed.** A killed backup leaves such packs, and the next one saves
  the same again. The copy might be the only good one, and `prune` doesn't open the data, so it keeps both, and says how many bytes that takes. If
  `restic check --read-data` finds no fault, `restic prune` removes them.
- **A pack that no index file names and whose header can't be read.** A line with `fault:` names it, the rest is done, and the status is 1.
  So it is each time, until `restic prune` has removed it: do that if `restic check --read-data` finds no fault.
- **Files with `-tmp-` in their names**, which a killed program leaves. If 16 hexadecimal digits follow, they are rattlic's, and may be deleted
  when no program uses the repository.

**A secret is not gone** after `forget` and `prune`, since its pack may stay. Use `restic prune --max-unused 0`, and change the secret.

**When it refuses.** It reads all snapshots, index files, folder listings and the headers of all packs first. If one of them is
damaged, missing or not finished, it removes nothing, names it, and the status is 2. The same goes if there is no snapshot at
all, and for a file that doesn't belong into `snapshots` or `index`, such as a `.DS_Store`, a folder `@eaDir` of a Synology or the
"conflicted copy" of a cloud client: move that away.
It doesn't read the data of files: a byte that has changed there is found by `check --read-data`.

For what is lost or damaged, the message says what helps:

- **A pack is damaged**: `restic repair packs ID` saves what is whole in it again, and leaves a copy of the pack in the current folder. Don't
  begin with `restic repair index`: that can drop the pack from the index files, and then nothing says where its whole pieces are.
- **A pack is gone** that an index file names, or **an index file is damaged**: `restic repair index` writes the index files anew.
- **A piece or a folder listing is missing**: `restic repair index` helps if an index file was lost. If the piece itself is lost, a snapshot
  can't be whole any more: restore what is left of it, and then `forget` it.

It also refuses, and says the way out, if

- an index file describes a pack otherwise than another one or the pack itself, or says something that rattlic doesn't know:
  `restic repair index --read-all-packs` writes the index files anew,
- a symbolic link lies in the repository, as `forget` does too, since what is behind it may belong to another one. The repository's folder itself may
  be a link. A bind mount can't be told from a folder: don't mount one repository's packs into another.

**If it is stopped**, by Ctrl+C, a crash, a full disk or a power cut, every snapshot is still whole. The next `prune` does the rest. After a
restart, the lock that was left [has to be 30 minutes old](#backup) for that.

**On a full disk** it needs room for its lock, and `forget` does too. With no byte free they change nothing
and say `No space left on device`. Then remove or move something else on that disk first. `prune` removes the index files and packs that it can
without writing a new index file, and then writes that, which may take some megabytes in a large repository.

**Run all commands as one user.** What root writes is root's, and others may not be able to read it. The group may read new files if it may read `config`.

**Other programs.** `forget` and `prune` need the repository for themselves. While a backup of ours or a command of restic's holds a
lock, they refuse with status 11, and while they run, those refuse. Two kinds of programs are not kept out:

- `snapshots`, `find`, `list`, `check` and `restore` of rattlic take no lock, so that they work on a read-only disk. If a file goes
  while they read, they say that it is not there. That is no damage: run them again, a restore into another `TARGET`.
- **rustic takes no lock and heeds none.** Never run it while `prune` runs. A `prune` of rustic's marks packs in an index file and
  removes them later. While there is such a mark, or anything else in an index file that rattlic doesn't know, `prune` refuses.

The same goes for copying: don't let `rsync` or a cloud client copy the repository while `prune` runs.

## The lines at the end

| Line starts with | Means | Status |
|---|---|---|
| `fault:` | check the repository, the clock or the id given for acceptance | 1 |
| `incomplete:` | a gap prevents this backup from counting as a replacement | 1 |
| `kept:` | a snapshot is dated in the future or would lose too many files or bytes | 1 |
| `missing:` | this was in the snapshot, and is not in the target, or not whole. For `backup`: it is not in the snapshot, or not as it was | 1 |
| `left out:` | a restore never makes this, such as owners or devices. For `backup`: there is nothing to save | |
| `not finished:` | a file whose copy or backup was cut off. It is not looked at, and may be the last snapshot | |

## The status

| Status | Means |
|---|---|
| 0 | all was done, and no fault was found. Also if `find` finds nothing |
| 1 | it was done as far as possible. Lines that start with `fault:`, `missing:`, `incomplete:` or `kept:` say what is wrong. A restore is whole if `TARGET` is there |
| 2 | it was not done, or not all of it. The standard error says why. Also if the output can't be written, as on a full disk |
| 10 | there is no repository, as for restic |
| 11 | another program has locked the repository, as for restic |
| 12 | the password is wrong, as for restic |

## What it needs and refuses

- Index files are held in memory: 60 MB of them take about 430 MB. If memory runs out for a file, that is told as a
  fault. Elsewhere it ends the program.
- Zstandard windows over 8 MiB and dictionaries are refused. restic uses neither.
- If a `prune` runs at the same time, a restore can miss data, and says what. [Run it again](#prune), into another `TARGET`.
- Nobody measured whether timing tells something about the key. Keys are not wiped from memory.
