# Which backup still has the good file?

Yesterday's backup may already hold the bad copy. Keep the original. Stop backups,
`forget` and `prune` while you look. Use a read-only local copy of the repository
if you can. See [how to start on another computer](commands.md#recover-on-another-computer).

## Find the name and list its versions

Work in the unpacked program folder. The script hides the password as you type.
Substitute the folder that contains the repository's `config` for `/mnt/backup`.
Replace `thesis.docx` with a part of your file name.

    ./rattlic.sh find /mnt/backup thesis.docx
    ./rattlic.sh versions /mnt/backup '/school/my thesis.docx'

Use the path you saw in `find`. If a folder moved, add its old path. Repeat
`--also` for each move. A second file with that name may belong to someone else.
Check the paths and hosts before you use a copy.

    ./rattlic.sh versions --also '/old school/my thesis.docx' /mnt/backup '/school/my thesis.docx'

Each version line begins with a 64-digit version id. First and last are the earliest and latest
snapshot times at which that version was found. It may have gone away and come
back. The newest sighting comes first. Its path, short snapshot id and host end the
line. If several paths match that version in the same snapshot, you see
the last matching path in the search (main path first, then each `--also`).
The size is in bytes. A question mark means the size could not be found.

- **present (unchecked)** means the index and pack headers account for the pieces.
  A damaged piece can still have a good header.
- **missing or uncertain** means the records are missing or disagree. Read the
  fault lines. Saving can still work if only a header was damaged.
- Add `--read-data` to read the pieces of each listed version. **verified** means
  they passed the repository checks. **unreadable** means some part failed.
  A file backed up after it broke can pass all these checks.
- **conflicting sizes** means the pieces passed the checks but the snapshots
  disagree about the length. The saved bytes match at least one recorded size.
  The latest snapshot on the line may give a different size. Check the copy.

## Get the copies

Replace `/mnt/new` with an existing private folder on a healthy disk outside
the repository. The command makes `copies` if needed. Leave it alone until the command ends. To save just one version, replace
`all` with the full id at the **start** of its line. Keep the same paths.

    ./rattlic.sh versions --also '/old school/my thesis.docx' --save all --to /mnt/new/copies /mnt/backup '/school/my thesis.docx'

The list above the save results still shows the checks made before saving.
Open the paths after `saved:` in the order printed. Sorting by file name
will put the ids in order, which tells you nothing about dates.
Check the last good edit before putting one back. Keep the backup.

Each copy gets the first 16 digits of the version id, a dash and the latest file
name. Very long names are shortened, keeping the extension when it fits.
Only file contents are copied. Each new file starts private. Its pieces are
checked as it is written. An existing name is refused, even a dangling link.
A disk that refuses exclusive rename cannot be used. A crash can leave a hidden
file ending in `.incomplete`. Use a fresh folder to try again.

## What the search covers

All snapshots on all hosts are searched. Paths are literal, with or without
a leading slash. Both start at the root of each snapshot. A link leads to
a path in that snapshot only. Relative links start in the containing folder.
Going above the root, following more than 40 links, or finding a broken link
gives a warning. Put `--` before the repository and path if either starts with
a dash. After `--also` or `--to`, write a name like `--draft` as `./--draft`.
[Quoting](commands.md#the-commands) preserves spaces and newlines.

Two sightings share a line only when their ordered lists of restic piece ids
match exactly. This uses restic's identification of a piece by its content.
A change of chunk boundaries can give identical bytes two lines. The choice
id is SHA-256 of those binary ids in order. It stays the same if new
snapshots arrive.

An absent path in one snapshot is normal. An unreadable snapshot, tree on
the path, or uncertain result gives status 1. So does a copy that could
not be saved. Look for `fault:`, `not finished:` and `missing:`. Other errors
can stop the command. See [exit status](commands.md#the-status).
With no matches, listing alone ends with 0 if the search was complete.
Asking to save from an empty list ends with 2. Check the error message
also for an unknown id or a missing parent folder.
A complete search says nothing about
snapshots already removed or files never backed up.
