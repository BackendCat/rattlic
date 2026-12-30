# The commands

    rattlic init REPOSITORY
    rattlic backup [--accept-missing ID] REPOSITORY PATH...
    rattlic snapshots [--full-ids] REPOSITORY
    rattlic find REPOSITORY NAME
    rattlic versions [--also PATH]... [--read-data] [--save ID|all --to FOLDER] REPOSITORY PATH
    rattlic list [--host HOST] REPOSITORY SNAPSHOT [PATH]
    rattlic check [--read-data] REPOSITORY
    rattlic damaged [--save DIGEST --to FOLDER] REPOSITORY
    rattlic restore [--host HOST] [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET
    rattlic forget [--dry-run] REPOSITORY SNAPSHOT...
    rattlic forget [--dry-run] --keep-last N [--keep-tag NAME]... REPOSITORY
    rattlic forget [--dry-run] --keep-last N [--keep-tag NAME]... -- REPOSITORY SNAPSHOT...
    rattlic prune [--dry-run] REPOSITORY
    rattlic --version

`--help` prints all of them, also after a command. An option that is not known ends the program, and is named. A value stands behind a space, as in
`--keep-last 7`. Options may stand anywhere behind the command, up to `--`. Put names that start with `--` after it. Only `init`,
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
Use `--path` to select the folder you saved. A full restore of an absolute path also tries to
restore every folder above it, including folders owned by root.

## `init`

Makes a repository of format version 2, in a folder that is new or empty. The `lost+found` of a new disk may be in it. If it
fails, it removes what it made.

On a terminal it asks twice for the password, and once if `RESTIC_PASSWORD` is set, to compare the two, since nobody saw what
was typed into the variable. It doesn't ask if `RESTIC_PASSWORD_FILE` is set: a file can be looked at. An empty password is
refused. A terminal may cut a line short. For 4095 bytes or more before Enter, use `RESTIC_PASSWORD_FILE`.
This limit applies only to a new password typed at a terminal.
Without the password nobody can read the backups, so keep it in another place than they are.

On filesystems without support for renaming only to a free name, rattlic checks the name first.
The tests simulate `EINVAL` and `ENOSYS` from `renameat2`. There is also a test on NTFS when
`ntfs-3g` and mounting are available. We have not tried a repository on NFS or a mount of `rclone`.
Check that locks and directory listings work reliably before trusting a shared disk with cleanup.

## `backup`

Saves each `PATH`, a file or a folder of this machine with all that lies in it, as one snapshot. The path inside is always
the full one: after `rattlic backup R photos` it is `/home/ada/photos`, where restic would write `/photos`.

It saves the names and contents, times, rights, owners, extended attributes with access lists, links, devices, pipes, and
which files are hard links of each other. It records modification and change times and uses the
modification time for the last access. It does not save creation time or what `chattr` sets.
Holes are saved as zeros. See [the limits](../README.md#limits) for what comes back.

| Line starts with | Means |
|---|---|
| `missing:` | this is not in the snapshot, or not as it was, and the line says why. The status is 1 |
| `incomplete:` | a [gap](#incomplete-snapshots) needs attention, even on a first backup. The status is 1 |
| `fault:` | something in the repository is damaged or lost, and what was needed of it was saved again. Or the clock looks wrong, or `--accept-missing` names no snapshot that it can take. The status is 1 |
| `left out:` | a socket, the content of `/proc` and `/sys`, or the repository itself, if it lies in a `PATH`. That is no fault |

A root-only `lost+found` just below a mount can also be `left out:` with status 0.
Check it as root for files that fsck recovered. This applies only at the root or a change of device,
on permission denied, when you did not request that folder itself and every earlier snapshot
checked for gaps clearly lacks that path. Even a saved empty folder counts as present.
The rules for marking gaps and removing snapshots stay the same.

A line with `missing:` stands for one of these:

- It could not be read. Nothing of it is in the snapshot.
- Some extended attributes could not be read. This includes a disk refusing to list them.
  Backup can still save the file. If the access list may be missing, backup clears group, other
  and special bits in the saved mode. Otherwise the group could get the rights of a named user.
  If ownership, permissions or change time changed during this read, backup drops the uncertain
  attributes and reports the change. Repeat the backup once the files are still.
- The file changed while it was read. What was read is saved, and may be a mix of old and new.
- The names of one file, which are hard links, were read with different contents, since it changed in between. Both
  contents are in the snapshot, but restic restores one file for all its names, so one content is lost.
- A `PATH` that you gave became something else while the backup ran, or was left out, such as a socket.

If a `PATH` is not there or is a link, nothing is saved, and the status is 2. For a link the message says where it leads:
name that place. The same goes for a `PATH` that lies in another one behind a link, since of the other one only the link
would be saved. A `PATH` with `..` in it is refused.

**Stop the programs that write** to what you save, or export a database first and save the export. A file that is
written to while it is read may be saved in a state that it never had, and that can't always be noticed: the program
compares its size and times before and after. The same goes for a folder: the list of its files may be a little older or
newer than the files. At the end the times of all folders are compared with those from before their names were read. If some changed, one
line says how many, since a file that was moved meanwhile may be in neither place. The status stays.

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
not go unseen into the backup. See [time and memory for a 2 GB backup](../README.md#speed).

**Nothing is compressed.** Two folders of 20 MB, one of source code and one of documentation, took four times as much room
as with restic. For photos, music and films there is hardly a difference.

**When it is safe.** The last line comes after all was synced, also what the backup only found in the repository. If the
program is killed or the power fails before, there may be no new snapshot. The next backup goes on from what is in an index file
already, and saves the rest again. Up to about 1 GB may then lie there twice: [`prune` says so](#prune).

**Run backups of the same host and paths one at a time.** Two runs can each compare against the
same older snapshot. Neither can warn about a file that only the other run saved.

**Locks.** Several backups may run at the same time, also restic's. While one runs, `restic prune` and `restic check`
refuse, and while they run, `backup` refuses with status 11 and says who holds the lock and since when. A backup that was
killed leaves its lock file. The next backup goes on, but those commands of restic that need the repository for themselves
refuse until you type `restic unlock`: `prune`, `check`, `forget`, `tag`, `repair index`, `repair snapshots`, `recover` and
`migrate`. It takes away only the locks of programs that are gone. A lock file that is damaged stops every backup. If no
other program uses the repository, `restic unlock --remove-all` removes it.

A lock that a restart or a power cut left is removed by the next `backup`, `forget` or `prune` on the same machine, once it is 30 minutes old. Before,
the message says so. The lock has a hash of `/etc/machine-id` for that, and never the id itself. Where there is no such id, or for the lock of
another machine, the message names the file. Delete it only if you are sure that its program does not run any more, on any machine.

**Never remove the lock of a program that may still be alive**, also not of one that is paused. If the backup notices its lock is gone, it
stops and writes no snapshot, since a `prune` may have removed what it relies on. But between its last look at the lock and what it
does then, that can't be excluded. After such a loss, run `check`. If index files are wrong, `restic repair index --read-all-packs` writes them anew.

**If the folder `snapshots` is missing** although there are index files or packs, nothing is saved, and the status is 2. A new folder would
hide the loss, and the next `prune` would remove what the lost snapshots need. Bring the folder back from a copy, or start a new repository.

**If it is there but empty**, that may be a first backup that was cut off. So `backup` goes on, and the next `prune` removes what
the lost snapshots need. `check` says `there are packs, but no snapshot to restore`, and that `backup` says
`there were packs, but no snapshot`. Neither changes its status. Before `prune`, bring the snapshots back from a copy,
or run `restic recover -r REPOSITORY`.

### Incomplete snapshots

    missing: /home/ada/photos/trip.jpg: Permission denied (os error 13)
    incomplete: /home/ada/photos/trip.jpg is not saved, and was in snapshot 2907bb5c...
    while this snapshot is the last one, `forget --keep-last` removes none of this host and paths, and the disk fills up. Bring back what is missing and run the backup again, or if you don't need it:
        rattlic backup --accept-missing 8d87ecae... -- /mnt/backup /home/ada/photos

**On the first backup**, a file or folder that could not be saved after it was listed or requested
marks the snapshot `incomplete`. This continues until there is an unmarked snapshot for the same host
and paths, ignoring future dates. You can accept the gap after review.
An empty folder alone needs evidence of earlier contents. A deliberate omission with only a
`left out:` line does not mark the backup.

Unless you accept the gap, a snapshot gets the tag `incomplete`, visible in restic too, if a snapshot in the comparison has an entry that now

- could not be saved after it was listed, or was requested but skipped, replaced or removed during the run, or
- is an empty folder that had something in it and was either a `PATH` or a possible mount point (the snapshot records a device
  for the folder and a different device or none for its parent).

Since the snapshot has no device for `/`, emptying `/srv` or `/tmp` on purpose can mark a backup of `/` too, so use the printed
`--accept-missing` command only if you accept all the gaps.

An uncertain comparison also marks the snapshot unless the gap is accepted. That can happen with an unreadable
listing or a path saved under another name by restic. A file that changed while it was read is saved and does not
itself cause a mark. Neither does a failure to read extended attributes alone, nor a missing entry
known to be absent from all the snapshots compared when one of them is unmarked.

**What to do.** Mount the disk, or allow the reading again, and run the backup once more. If a file is gone, `restore` it from the snapshot
that the line names, if known. See [when the whole group stays](#forget).

**Labels.** `restic tag` can add, replace or remove labels. The snapshot stays incomplete for rattlic even without the tag, since
its `program_version` says so too. Only `--accept-missing` accepts a gap. Snapshots made by rattlic 0.8 or older have only the tag: for them use
`tag --add nightly`, since `tag --set nightly` also takes `incomplete` away. That can let the last good copy expire.
Older rattlic versions also ignore the second mark on new snapshots. Update every writer and cleanup job.
A hold by `--keep-tag` still needs that actual tag.

**If you no longer need what is missing**, read every `incomplete:` line before using the command below them.
`--accept-missing ID` makes a new backup. It can excuse a gap only if ID lacks the same entry or contents.
An empty folder in ID excuses only an empty folder. A missing entry in ID excuses either kind of gap.
Use an ID from rattlic 0.5 or later, since restic and older versions can leave out a disk without warning.
If ID does not name one readable snapshot of that kind for this host and these paths, the backup runs
without approval and prints `fault:`.

**Check the dates.** For snapshots with known dates, an approval covers comparisons only through the timestamp of ID.
Suppose the disk was out on Monday, back on Tuesday, then out again on Wednesday. Monday's ID
cannot excuse the loss seen against Tuesday's copy, even if that copy was marked.
A comparison with an unreadable snapshot of unknown date can also be excused if ID has the gap.
Once an unmarked backup by rattlic 0.5 or later [replaces](#forget) ID, the approval expires.
The option changes neither old snapshots nor the `missing:` lines for unreadable entries.
A new backup with no remaining gaps counts even if those lines give it status 1, unless its date is in the future.

**Which snapshots are compared?** Use the same host and set of paths. Exclude dates after the start
of this backup. Start with the newest unmarked backup by rattlic 0.5 or later and include every strictly
newer snapshot, even a marked one or one by another program. Without that starting point, use the whole
group except future dates. Also include any other unmarked backups by rattlic 0.5 or later that the
starting snapshot cannot replace, for example after a clock change or a tie.

For each gap, the report names the newest snapshot that shows it, if known. Otherwise it says the
comparison was uncertain. A snapshot that shows a folder was nonempty need not have every file you lost.

**Copied snapshots.** A comparison for gaps speaks only for the repository where it was made. A snapshot that
`restic copy` brought here, or one without a parent although an older one of its group was already here, counts
like one by restic: it was not checked. So does a rewritten or retagged snapshot whose parent is gone, and a backup
that rattlic 0.8 or older made on top of any of these.

**The clock.** A backup records the last readable snapshot of the group as its `parent`, even if marked
or from the future. If the parent is at least as recent as the start of the backup, the backup runs and
prints a clock warning. Resolve clock errors before accepting gaps or removing snapshots.

## `snapshots`

One line for each snapshot gives its id, time, host and the paths given to the backup. These are paths of that machine, and
not those in the snapshot: after `restic backup photos` it says `/home/ada/photos`, and the path inside is `/photos`.
`--full-ids` prints all 64 digits. Behind the time of [an incomplete one](#incomplete-snapshots) stands `[incomplete]`. It can be the `latest`:
`list` and `restore` show that too.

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

A file size comes from the repository metadata. A missing piece location
or a conflicting length gives `unknown`, a warning and status 1, as in
[`list`](#list). A numeric length does not guarantee a readable file.

A name in many files takes memory: the entries that fit are held for each distinct folder listing. One that fits 20,000
files in a folder with 32 versions took 270 MB, and one that fits a single file 80 MB. A longer `NAME` takes less.

## `versions`

[Recover one file](versions.md) when you do not know when it went wrong. Shows each distinct list of pieces
once, newest sighting first. Give a literal snapshot path. Add old names with `--also`. It follows links inside
the snapshot. By default it checks pack headers. Use `--read-data` to verify the bytes, or `--save` and `--to`
to write one or all versions under new names. An unreadable snapshot gives status 1 even if a copy was saved.

## `list`

One line for each entry of the snapshot, or of `PATH` in it: kind, size, time in UTC, and path. A folder comes before
what is in it. A trailing slash requires a folder.

File sizes come from metadata. A gap in the piece list or a disagreement
with the recorded size gives `unknown`, a warning and status 1. The other
entries are still listed. Use `check --read-data` to check the bytes.

## `check`

Reads all snapshots, index files and folder listings, and looks for every piece of every file in the index and in the
packs' own headers. `--read-data` also reads and hashes all the data. Only that finds a byte that has changed inside a
file, and without it a line says that the data was not read. restic calls a piece a data blob, and a folder listing a tree.

Even `no faults` cannot tell you which files a backup missed. The check can't know of a snapshot that somebody deleted.
A pack whose header is longer than 16 MiB is a fault, since restic can't
read it, though this program can. Use [damaged](#damaged) to find the affected files.

## `damaged`

When `check --read-data` reports a bad pack, run `rattlic damaged REPOSITORY`. It takes no lock
and changes nothing in the repository. Stop backups, repairs and removals first. It reads the
snapshots and packs itself. No earlier check or repair is needed.

Each `affected:` line names a regular file with at least one version that failed the check.
It gives the UTC date, full id and host of the newest snapshot with a verified copy, or `no verified copy`.
This can be an older or a newer version than the damaged one. The greatest full id breaks a tie in time.
The same literal path on different hosts counts once. Check the host before using the copy.
Links are not followed. Use [versions](#versions) to look under other names.

A file passes when the path is unambiguous and each piece in order was read, authenticated and
hashed, and the byte count matches any given size. A repeated piece counts each time.
An empty file with no pieces needs no data read. A good duplicate suffices.
A pack can have a bad hash and still hold good pieces. Both index records and readable pack
headers supply places to try. A `fault:` can therefore leave every visible file recoverable.
An empty list of affected files does not mean the repository passes `check`.
No check can tell whether a document was already broken before backup.

An unreadable snapshot or tree can hide whole directories. An `incomplete:` line gives a directory
and a snapshot where the scan could go no further or some entries were ambiguous or unreadable.
Repeated copies of the same directory listing at the same path need only one warning.
Other entries are still checked. No claim is made about hidden names or deleted snapshots.

If the listing stayed stable and some affected files have verified copies, the last line is
a command for bash or zsh. Run it from the same directory. Change only the new folder after `--to`
if necessary. Its parent must already exist outside the repository. Keep it private. The digest identifies the selected paths and full snapshot ids.
The command repeats the scan and refuses a changed selection before creating anything.
A change of the snapshot or index listing detected during a scan prevents copying.
These checks cannot rule out concurrent changes.

The command checks each piece again as it writes. It saves only the selected file contents
under `FOLDER/SNAPSHOT_ID/`, with private permissions and the path inside the snapshot.
It does not restore ownership, times, links or other metadata. It needs room for the copies.
Existing targets are refused. The disk must support renaming a folder without replacing
an existing name. A write failure or a piece lost during copying can leave
`FOLDER.incomplete`. Never copy that folder over your files. Read any errors even if the folder
was renamed. Status 1 still reports damage after a successful save. Look for `saved:`.

## `restore`

Goes on if something is damaged. A lost piece of a file becomes zeros. If its length is lost too, the file ends there.
An entry that can't be read is skipped, and all others are restored. Each of these is listed. If the snapshot itself or
an entry on the way to `PATH` can't be read, nothing is restored, and the status is 2: try another snapshot.

**Unfinished files.** Each file starts under a `.damaged` name (a shorter name if necessary) and gets its saved
name only after all its pieces are restored, its size agrees and the disk confirms the writes.
If the snapshot or the disk has that name, it tries `.damaged-2`, `.damaged-3` and so on.
Look for the saved name and the path under `TARGET.incomplete` on a `missing:` line (status 1) or an
`unfinished:` line if an error stopped the restore (status 2).
Until then only the restoring account has access to the file. Missing permissions, ownership or
times alone do not change the name. Choose a destination that distinguishes all saved names.
For instance, a disk that ignores case can give two different paths the same name.
A symbolic link keeps its target. It may now lead nowhere, or a previously dangling link may now lead to a damaged file.

**Private destination.** Restore first makes a folder that only its user can open. A folder that is open to others,
or belongs to another account, stops it with status 2 before it writes a file.

The exception is a disk that keeps no permissions of its own, such as exFAT, FAT or NTFS as usually mounted. There
restore prints `This disk keeps no permissions: everybody who can open it can read the restored files.` before the
first file. It sets no owners and no permissions, says so in a `left out:` line and returns 1. The other limits of
the disk still show as `missing:` lines, for instance a symbolic link that it cannot hold, or a time that it keeps
less exactly. Restore takes a disk for one of these only if the system names it as FAT, exFAT, NTFS, SMB or FUSE, the
new folder looks like the folder that it lies in, and a change of its permissions changes nothing. A network or FUSE
disk with access rules of its own is as private as those rules make it.

**Owners.** Restore uses the saved user and group numbers on files, folders and symbolic links.
Check that these numbers still name the right accounts before sharing anything. The outer target
stays private to the account doing the restore. On Linux, root can normally restore other owners.
Other users can usually restore their own files and groups they belong to. A full snapshot
can include system folders above your home. Select your own folder with `--path` to skip them.

If ownership fails, look for `missing:` with the path and both numbers. The old `left out:` count
now covers failed changes. Restore returns 1 and keeps `TARGET.incomplete`. A file or folder that could not get its
saved owner or group stays with the account that restores. It keeps the saved permissions of the owner, with none for
the group or others. Its modification time is set. Extended attributes and access lists are withheld.
For the original owners, retry as root in a fresh private location with a trusted backup.

**Extended attributes.** On files and folders, restore writes Linux `user.*` values and POSIX access
and default ACLs. It checks the bytes on disk. If it cannot rule out inherited ACLs on the new
target, it stops before writing the files, with status 2.
An unreadable list, a failed write, an attribute on a symbolic link or another namespace
(including file capabilities) means status 1 and a `missing:` line for the entry.
The target keeps its `.incomplete` name.
SELinux labels are the exception. The system gives each new file its own, so one `left out:` line counts the saved
ones and the status stays. Once the files are in place, `restorecon -R` sets what the system's rules say.
A label that somebody chose with `chcon` has to be set again.

**Hard links.** Names for the same file or symbolic link share one inode again, even across folders.
Only names in the selection count. A missing name outside it is fine. The totals and the free space check
count each name separately. If records disagree, a file is damaged or the disk refuses a hard link,
read the `missing:` lines. Separate copies can change independently.

**Special files and modes.** Restore keeps sticky bits on files and folders and setgid on
folders. It skips devices, pipes, sockets, all setuid bits and setgid on files.
For scripts that accepted status 0 with `left out:`, these omissions
now give status 1. The old lines stay, each with a separate `missing:` line. The folder keeps
its `.incomplete` name. A socket already left out by backup causes no restore error.

**For scripts.** A restore no longer ends with `complete, but for what is said to be left out:`.
Look for `complete:` on success and `NOT COMPLETE` with `missing:` for a partial restore.
Hard links and attributes that came back have no `left out:` line. Failures name the entry
on a `missing:` line. For missing owners or attributes the totals can now say
`whole, apart from file metadata`.

**Never copy the whole folder over good files.** A file that already had a name ending in `.damaged` may be whole. Read the report.

**One file or folder.** Give `--path PATH` with the path inside the snapshot, as printed by `find` or `list`.
It goes straight under the restore folder. Without this option the whole tree goes there.

**Deep folders.** Restore opens one component at a time. A filesystem can still refuse a long path.
If the shell says "Argument list too long", give `--path` a folder further up.

**A new target.** Choose a place only you can write to. Avoid symbolic links anywhere in the target path. Both `TARGET` and `TARGET.incomplete` must be absent.
The restore starts under the second name. It gives the folder its final name after all files are whole and synced.
If something is missing or the restore stops early, keep what you have and try again under a new name.
A link can still point outside the restored folder. Check where it leads before you use it.

**Space.** If the estimate is too large, try one file or folder with `--path`, or a larger disk.
Use `--skip-space-check` only if the disk can take more because it compresses. The disk can still fill up.
The error says where the restore stopped.

**Privacy.** Choose a private Linux file system. Restore checks that only your account has
access to the new outer folder before creating anything in it. Avoid mounts that ignore Linux
permissions. Check the rights before you share the disk.
If only times or permissions are missing, the count at the end says that the files are whole apart from that.

## `forget`

Removes snapshots, and prints a line for each. What they needed stays until `prune` runs. **It can't be undone**, so try it
with `--dry-run` first, which says what would go and changes nothing.

    removed: e5874bb4  2026-12-21T20:00:01+01:00  laptop  /home/ada/photos
    removed: 86c9a53c  2026-12-22T20:00:01+01:00  laptop  /home/ada/photos
    disappearing: 1 file for /home/ada/photos on laptop
    last in this group: 86c9a53c  /home/ada/photos/trip.jpg
    These snapshot ids are gone. Before prune, restic recover -r REPOSITORY can bring files back in a new snapshot
    2 snapshots removed
    what only they needed is still there: `rattlic prune` removes the packs that hold nothing else

- `forget REPOSITORY SNAPSHOT...` removes those that you name, each by 8 digits of its id or more, as `snapshots` prints
  them. This bypasses all retention checks, even for the last copy. `latest` is refused.
  Since 0.6 even one id reads the listings of every snapshot in its group. On a warm SSD, a million files in
  30 snapshots took about 10 seconds. A slow disk can take much longer. The real run holds an exclusive lock
  while it reads them. A trial takes no lock.
- `forget --keep-last N REPOSITORY` checks every group. A snapshot can go only if N later snapshots of the same host and paths
  count and stay. [Incomplete snapshots](#incomplete-snapshots) can go but do not count. Future snapshots stay and do
  not count. Snapshots made at the same moment cannot replace each other.

[When an old backup goes](guarantees.md#when-an-old-backup-goes) says what that means for your files, and what can still be lost.

**Keep a reviewed version.** For example, if you already tagged snapshots with restic, try

    rattlic forget --dry-run --keep-last 7 --keep-tag reviewed --keep-tag monthly /mnt/backup

A snapshot with either tag stays. Give each tag separately, in full, with the same case.
Commas are literal. An empty name or one beginning with `--` is refused so that a missing value
cannot swallow `--dry-run`. If even one requested tag occurs nowhere in the repository,
the command reports the unmatched names and exits with 2 before removing anything.
A match in one group suffices. Other groups still have their usual expiry.

The result is the ordinary removal plan minus all matching snapshots. A hold cannot make
another snapshot eligible. `held by tag:` names each match without changing the status.
The list of disappearing paths takes account of these survivors. A trial does not reserve a plan.
The real command checks tags again under lock. Retagging can change a snapshot's id.
Use the option on every cleanup run. Omitting it, naming ids or using another client bypasses the hold.

**Which files disappear?** Both forms count regular file paths absent from every snapshot that stays
in the group (host and sorted backup paths). Even an empty file counts. A rename loses the old name,
even if every byte stays. A regular file at the same path with different contents hides that change.
Links and folders do not cover regular files. This list says nothing about which bytes `prune` can free.

Groups with no disappearing files are silent. A single zero means none disappear in any group.
For a backup by another program, a missing full path may have a shorter spelling. For example,
for `/home/ada/photos` the list tries `/ada/photos` before `/photos`. Only the list uses this match.
If two paths lead to the same name or the matches leave part of the tree unexplained,
`names differ` names the snapshot. The count is unknown and the list can miss files or include ones that stay.
A warning says when the count assumes shorter paths refer to the same files.
Check backups made with `restic backup .` yourself even at zero. A single child named like its parent can look
exactly like a backup of the parent from one level up.

Each `last in this group:` line gives the newest snapshot with the file and its path as in `list`.
Use `--dry-run` to see them all and restore before removal. The real run shows the first five per group
in path order, after removal, and says how many more there are. Keep the log private. These lines do not change the exit status.
A named removal still works with damaged trees. An unreadable listing makes the count unknown.
The report names the affected snapshot and says whether paths might be missing or might still survive.

**After an accidental removal**, stop cleanup jobs. The removed ids no longer work.
Before `prune`, try the following with restic and look for the file again.

    restic recover -r REPOSITORY
    rattlic find REPOSITORY NAME

Restic can rebuild the index and save unreferenced trees in a new snapshot.
Use the id and full path from `find`, including the tree id at the front, with `restore --path`.
Recovery cannot replace missing bytes. A tree already in use may only appear in another snapshot.

**A last look.** For each candidate, count regular files and their bytes. Only snapshots that [count](#forget) in
the same group outside the candidate set can replace a file. This excludes incomplete and future
snapshots. A candidate that survives this check cannot help another one go.

- If one of these replacements lists the same pieces in the same order, at any path, nothing of the file is lost.
- Otherwise, if such snapshots have a file at the same path, only a decrease from the original size to the largest remaining size counts as lost bytes.
- Else the file and all its bytes count as lost.

If at least half of the files or bytes would be lost, the snapshot stays, and the status is 1:

    kept: 513da67c  2026-11-23T20:00:01+01:00  laptop  /home/ada/photos  24 of 39 files (24576 of 33476 bytes) would be lost, as from /home/ada/photos/1.jpg. To remove it: rattlic forget -- /mnt/backup 513da67c...

**Use that command only if you meant to delete these files.** A snapshot from the future has such a line too. There are five at most, and
a count of the others.

**After a restic backup.** If the last backup in the group, apart from future dates, has no gap check,
`--keep-last` can print a line like this even for one small file, with status 1.

    kept: 513da67c  2026-11-23T20:00:01+01:00  laptop  /home/ada/photos  No replacement for /home/ada/photos/trip.jpg. The latest backup has no gap check. Check the source before removing snapshot 513da67c...

This counts toward the same five lines. The path is one example. Check all the files in that snapshot.
The newest candidate with a missing regular file stays unless a snapshot that counts outside the age selection has
a regular file at the same stored path or the same pieces anywhere in the group. A move can still cost
the old name. An intentional deletion can cause this message on every run. Check the mounts and access
rights. If the files were meant to go, make a rattlic backup of the same paths on that host and read
its report. If only restic makes the backups, review each held snapshot before removing it by id.

**Remove only what you reviewed.** If a trial with `--keep-last` selects any snapshots, its last line gives
`rattlic forget --keep-last N -- REPOSITORY ID ...` with the same tags and each full id. Check the ids and disappearing paths.
The printed command applies the same rule again, with every check. It removes just those ids, also if a later backup
lets the rule choose more. If the rule no longer chooses each of them, or a pack is damaged, nothing goes and the status is 2. This form needs the `--` before REPOSITORY.
With ids and without `--keep-last`, holds, tags and pack warnings cannot stop the removal.
If the list is too long for the shell, run the trial again with a larger number to keep.

**When none goes.** Set aside snapshots from the future. If the newest of a host and its paths is incomplete or was made by
rattlic 0.4 or older, the whole group stays. A line with `none goes for` explains the hold when a snapshot meets
the age test. If the last snapshot is marked, that test counts marked snapshots too, just for this message.
For incomplete backups it gives the number in a row and when they began. This line alone leaves the status at 0.

Run the backup it suggests on that computer with those paths. Only the [backup report](#incomplete-snapshots) names the gaps
and offers a command to accept matching gaps in a new backup. If that computer is gone, see [what to do](guarantees.md#what-we-do-not-promise).

**What counts as later?** A replacement must be dated strictly after the snapshot it replaces and
also after that snapshot's parent if the parent is still present and not from the future. A missing
parent or one from the future adds no condition. The comparison in `backup` uses the same date test.

**Before cleanup after restic**, run `rattlic backup` on the same host with the same paths and read the report.
Even with status 0, restic can save an empty mount point without a mark. Groups saved only by restic get no
gap check. After status 0 or 1 of the rattlic backup you can run `forget --keep-last` for the repository
once you have checked every group.

If a host or a path of a snapshot is not UTF-8, several names may look the same in it. Nobody can tell its group then, so `--keep-last`
keeps it, and says so.

Before expiry the program opens each indexed pack and checks that its length covers the indexed pieces.
A missing, unreadable or too short pack stops `--keep-last` with status 2, even outside the group.
If the plan would remove anything, both the trial and real run also read every indexed pack
and check every indexed piece, including pieces outside the group. A fault stops expiry with 2
before any removal. The real run holds the exclusive lock during this check. Allow time and
memory as for `check --read-data`. Schedule cleanup less often than backups if needed.
Read the repair advice and run `rattlic check --read-data REPOSITORY` before repair.

1. If another copy of the repository has that pack, put it back.
2. If the pack is gone for good, run `restic repair index`. Then run `rattlic backup` for each set of paths on each
   computer. This saves again what the sources still have. Older snapshots may need those same pieces.
3. Try `forget --dry-run --keep-last` with your usual count again. If a piece is still missing, the message names
   a snapshot that needs it. Restore what remains before deciding whether to remove it by id. Repeat the trial
   after each change. There may be more than one such snapshot.

Naming ids still works despite an index or pack warning. The real run prints it **after removal**.
Removal by ids without `--keep-last` skips the full read. Run `check --read-data` before it.
An unfinished snapshot file stops `--keep-last`. If `forget` is interrupted during removal, it reports which snapshots went.

Rules like restic's `--keep-daily` are missing. `restic forget` knows none of these rules: for it an
incomplete snapshot counts like any other.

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
- **Temporary files** left by a killed program. Remove only a temporary file the report asks you to remove,
  while no program uses the repository.

**A secret is not gone** after `forget` and `prune`, since its pack may stay. Use `restic prune --max-unused 0`, and change the secret.

**When it refuses.** It reads all snapshots, index files, folder listings and the headers of all packs first. If one of them is
damaged, missing or not finished, it removes nothing, names it, and the status is 2. The same goes if there is no snapshot at
all, and for a file that doesn't belong into `snapshots` or `index`, such as a `.DS_Store`, a folder `@eaDir` of a Synology or the
"conflicted copy" of a cloud client: move that away.
Before each removal, `prune` and `forget` list `snapshots` again. If any name differs, they stop: run them again when
nothing else writes there, and if it happens again, check the disk or the share.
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
| `affected:` | `damaged` found a file with a failed version. The line gives its newest verified copy, if any | 1 |
| `fault:` | something in the repository is damaged or can't be read. For `backup` also: the clock looks wrong, or `--accept-missing` named no suitable snapshot | 1 |
| `incomplete:` | a gap found by `backup` or one it could not rule out. For `damaged`, a directory with unreadable or ambiguous entries | 1 |
| `kept:` | `forget --keep-last` left this snapshot, because of a missing file after an unchecked backup, a loss of at least half its files or bytes, or a future date | 1 |
| `missing:` | this was in the snapshot, and is not in the target, or not whole. For `backup`: it is not in the snapshot, or not as it was | 1 |
| `left out:` | restore could not set an owner or skipped a special entry or bit. For `backup`, see the exceptions above, including `lost+found` | 1 for restore, unless it is only about SELinux labels |
| `not finished:` | a file whose copy or backup was cut off. It is not looked at, and may be the last snapshot | |

## The status

| Status | Means |
|---|---|
| 0 | all was done, and no fault was found. Also if `find` or `versions` finds nothing |
| 1 | it was done as far as possible. Lines that start with `affected:`, `fault:`, `missing:`, `incomplete:` or `kept:` say what is wrong. A restore is whole if `TARGET` is there |
| 2 | it was not done, or not all of it. The standard error says why. Also for a failed report when the repository did not change |
| 4 | `init`, `backup`, `forget` or `prune` changed the repository but could not write the report. Check what changed before trying again |
| 10 | there is no repository, as for restic |
| 11 | another program has locked the repository, as for restic |
| 12 | the password is wrong, as for restic |

On a terminal, `rattlic.sh` restores echo and ends by SIGINT on Ctrl+C. The program itself can still return 2
when interrupted during `backup`, `forget` or `prune`. A shell can continue on the next line.
Always check the status before cleanup. A signal after a completed backup leaves the program's own result intact.

## What it needs and refuses

- The program reserves 64 MiB of addresses for tables at startup. Under a smaller address limit
  Linux can end even `--version` with SIGSEGV before the program opens anything. Filling the tables
  or running out of stack can end a command with SIGTRAP and no message.
- Index files are held in memory: 60 MB of them take about 430 MB. If memory runs out for a file, that is told as a
  fault. Elsewhere it ends the program.
- rattlic skips a key file if its scrypt settings give `(N + 32) * r * p` above 2^24. This is a work limit per key file.
  The time depends on the processor. It keeps trying the other files. If your restic key exceeds the limit,
  open the repository with restic. Keep the key file.
- Zstandard windows over 8 MiB and dictionaries are refused. restic uses neither.
- If a `prune` runs at the same time, a restore can miss data, and says what. [Run it again](#prune), into another `TARGET`.
- scrypt uses password-dependent memory access. In the `snapshots` runs listed in `tests/secret_time.txt`,
  the test found no unlisted dependence before authentication in the proved program of 0.8.0 on x86-64 with AVX2.
  This does not establish constant time. After authentication, processing depends on repository content.
- Keys can remain in memory or swap. The program asks Linux to disable core dumps at startup.
  If the request fails it warns and continues. A crash could then leave a dump containing keys.
