# Changes

## Unreleased

- After a pack or index fault, run `rattlic damaged REPOSITORY` to see which files have a
  damaged version. For each path it gives the newest snapshot with a verified copy, if any.
  The printed command saves those contents to a new folder. Unreadable directories can hide other files.
  See [damaged](docs/commands.md#damaged).
- `check` and `backup` say so if there are packs but no snapshot. After the files in `snapshots` were lost, they
  only said `no faults` and `complete:`, and the next `prune` removed the rest.
- Restore ends with 0 on Fedora and other systems with SELinux. Each file has a label there, and each was
  reported as missing, so every restore ended with status 1 and `TARGET.incomplete`. One `left out:` line now counts them.
- `prune` checks the name on each snapshot read against both listings before walking the trees.
  A disagreement stops cleanup. When several trees are damaged, the first error shown can change.
  The [proof for cleanup](docs/guarantees.md#from-forget-to-prune) now follows a kept snapshot
  from `forget` through an interrupted `prune`. The commands and repository format stay the same.

## 0.9.0

- **Update every backup and cleanup job together.** There is no repository conversion. Older programs
  can still read the files, but they can miss a hold and expire the only good copy.
- Put options after the command. A misplaced option now gets a one-line explanation. A repeated
  `--path`, `--host`, `--keep-last` or `--accept-missing` is now named as a duplicate.
  The password prompt in `rattlic.sh` restores terminal echo after Ctrl+\.
- **Check the first backup.** A denied file or folder now marks it `[incomplete]`, even on repeated
  attempts. Restore access or review the gaps before using `--accept-missing`. A clean `check --read-data`
  only covers what was saved. The [recovery steps](README.md#if-you-have-just-lost-your-files) explain
  where to keep the password and how to find the repository and the restored files.
- **Restore checks each file before giving it its name.** A short file keeps a private `.damaged` name.
  See `missing:` or `unfinished:` for the name on disk. A change of target or parent detected at the
  last check gives status 2. Look in the original folder for the files.
- [Restore](docs/commands.md#restore) brings back hard links, numeric owners, Linux user attributes and
  access lists. Check the account numbers before sharing. Select your own folder with `--path` to avoid
  changing ownership of its parents. A saved special file or privileged mode that restore skips now
  gives status 1 and leaves `TARGET.incomplete`. The old `complete, but for what is said to be left out:`
  line is gone. A live socket left out at backup needs no action on restore.
  Without root, what cannot get its saved owner or group keeps the owner's permissions only, so you can read it.
  A disk that keeps no permissions, such as exFAT or NTFS as usually mounted, gets a warning that others can
  read the files, no owners or permissions, and status 1.
- If a snapshot id disappears between the two listings before a backup compares gaps, the backup stops
  with status 2. Previously an empty source could pass for a first backup. Later expiry could remove
  the only copy. Additions from another backup are allowed.
- [Nightly backups](docs/nightly.md) now take names such as `--help` literally. Otherwise the script could
  show help, expire old backups and return 0 without saving anything. It keeps the last complete report
  in the private notes folder. If sending that report fails, it returns 2. Read the saved copy before retrying.
- **[Reader API changes](docs/library.md).** Handle partial answers and stream receipts explicitly.
  Use `folder` for all children, or follow each page's `next`. Inventory gives a `reported_size`.
  The reader checks piece contents during streaming. The example shows how to check the final write.
- If you import the crates `encoding`, `aes`, `fips197` or `poly1305` directly, add `rattlic_` to
  each name. The build labels stay the same. This avoids name clashes with other libraries.
- `list` and `find` now warn and return 1 for missing pieces and conflicting file sizes. They can still
  show other entries. A size they cannot determine is shown as unknown.
- **A copied snapshot could cost the only copy of a file.** After `restic copy` from another repository, a backup
  compared itself with the copy, which had never seen what this repository holds. A file from an unmounted disk
  went unmarked, and `forget --keep-last` could remove the last snapshot that had it. Now such a comparison is
  trusted only if it was tied to this repository, and so is one that 0.8 or older made on top of such a copy. While the last snapshot of a group is a copied or rewritten one,
  `--keep-last` removes none of the group, and says so. Back up the same paths into this repository, then forget again.
- **A listing that left a name out could let `prune` take what a snapshot needs.** A snapshot under the name of a
  file that is not whole yet, such as `ID.partial`, was not compared between the listings. Now `prune` and `forget`
  compare every name in `snapshots` before they remove, and stop with status 2 if one differs.
- **A snapshot that does not count could cost a good one.** When `forget --keep-last` looked at what would be lost, files in a snapshot
  from the future or an incomplete one counted as still there. The good snapshot could go, and the other one
  later. Now only snapshots that count can replace a file, so more old snapshots can stay, with a `kept:` line and status 1.
- **`versions --save` could name files that are not there.** If the export folder was moved or replaced meanwhile, the copies were whole in
  the moved folder, but `saved:` gave their old paths, with status 0. Now the folder is looked at again after the last copy. If it is not the
  same one, the command names each written file, says to look in the original folder and returns 2.
- **Replacing labels could cost the last good copy.** `restic tag --set nightly` also took away the tag `incomplete`, and then
  `forget --keep-last` could remove the last snapshot with the missing files, with status 0. Now an incomplete snapshot also says so in its
  `program_version`, which `restic tag` keeps. Removing the tag by hand no longer accepts a gap: use `--accept-missing`.
  Snapshots made by older versions have only the tag.
- **One incomplete listing could cost a snapshot its files.** If a network share or a failing disk left a snapshot out of one of the
  listings that `prune` makes, `prune` could remove the packs that only this snapshot needs, with status 0. In `forget --keep-last` it could lift
  the hold of an incomplete backup. Now both list the snapshots twice before they choose. If the names differ, they remove nothing,
  say so and return 2. A snapshot that is left out every time [stays a limit](docs/guarantees.md#what-we-do-not-promise).
- **After restic backups, check the new [hold for missing files](docs/commands.md#forget).**
  Both a trial and a real `forget --keep-last` can now print `kept: ... No replacement for ...` on
  standard output and return 1 instead of 0. Other snapshots can still go. A tag can hold the same snapshot.
  The five-line limit and count of further holds include these lines. The help adds one line about the rule.
- Fewer ids can appear in `would be removed:`, `removed:`, their totals and the command printed by a trial.
  The warnings about shorter paths, `disappearing:`, `last in this group:`, counts and recovery advice follow
  the revised list. With no removals there is no command to repeat, reminder to prune or full pack check.
  For a previously selected id now held, the reviewed command stops with 2 and
  ``nothing goes, since `--keep-last` does not choose ...`` on standard error. Ids alone still bypass the rule.
- The program now reserves 64 MiB instead of 256 MiB for tables at startup. Under a 220 MB address limit
  it can report a failed read of a 300 MB index file instead of dying before startup. In that case
  `check`, `backup` and `restore` can report `fault:` on standard output with status 1.
  `backup` can save a snapshot and `restore` can finish a target. Policy removal and pruning report
  `nothing was removed:` on standard error with status 2.

## 0.8.0

**If you use `forget --keep-last`, update before the next cleanup.**

- **Damage of the same length could cost the last good copy.** If the bytes of the newest backup had gone bad on the disk, with the
  right length, `forget --keep-last` still removed the older good one, with status 0. Now it reads and checks every indexed
  pack before it removes anything, and stops with status 2 if one is bad. A night on which nothing goes costs no more than before.
  A night with a removal takes as long as `check --read-data`, and nobody else can write meanwhile. If that is too long, run the cleanup less often.
- Before it removes anything `forget --keep-last` makes the disk write out what it still held back, such as a pack
  copied in shortly before. After a power cut that copy could be missing, and the older snapshot already gone.
- The command that a trial prints now applies the rule and all these checks again: `forget --keep-last N -- REPOSITORY ID...`
  removes just these ids, and nothing if the rule does not choose each of them. Ids alone still remove without any rule.
- New command [`versions`](docs/versions.md): lists each different content of one file in all snapshots, with the first and
  last snapshot that has it, and with `--save` writes one or all of them under new names. It checks each piece as it
  writes, and replaces no file. `--also` adds the names that the file had before a move.

## 0.7.0

- Backups, full data checks and restores used less processor time in a [2 GB comparison](README.md#speed).
  AES-256 in counter mode now works on eight blocks at once with AVX2, and the program is compiled for speed.
  The repository format stays the same.
- The command asks Linux to disable core dumps before reading a password. If that fails it warns and continues.
  Earlier dumps are unchanged and may contain keys.
- Reading repository keys now avoids table lookups indexed by their Base64 characters.
- New proofs cover how `backup` accounts for each name supplied to it, and how `restore` plans decoded
  entries, checks the ranges of a file and compares totals before publication. Tests cover the disk operations
  and the printed reports.
- SHA-256 and scrypt come from the library passhash.

## 0.6.0

**If you use 0.5.0, stop automatic cleanup and update every writer first.** A missing pack can cost
the last whole copy. This release includes [both 0.5.1 fixes](#051). Check the repository with
`rattlic check --read-data REPOSITORY` before cleanup. No conversion is needed. If you go back,
use at least 0.5.1 and pause cleanup jobs that rely on `--keep-tag`.

- **An empty, cut or unreadable pack could cost the last whole copy too**, also with 0.5.1. Before expiry `forget --keep-last`
  opens each pack that an index names and checks that it is long enough, or stops with status 2. Allow time for it on a slow disk.
  Only `check --read-data` finds changed bytes. A snapshot that a folder lists twice counts once.

- `init` refuses a new password of 4095 bytes or more typed at a terminal, which can cut it short.
  Use `RESTIC_PASSWORD_FILE`. This typing limit does not apply when opening a repository.

- A key file can ask for days of work. rattlic now skips files over the [work limit](docs/commands.md#what-it-needs-and-refuses).
  If your own key exceeds it, use restic to open the repository.

- `restore` adds `.damaged` to a file with missing pieces. Read `missing:` for the actual name.
  It tries numbered suffixes if necessary. A long name, a failed rename or an interruption can leave the original name.
  Never copy `TARGET.incomplete` over good files. Whole files keep their names.
  A wrong size no longer makes the report call missing bytes restored. A failed earlier part may leave the end intact.

- Status 4 means `init`, `backup`, `forget` or `prune` changed the repository but could not write its report.
  Check before retrying. On a terminal `rattlic.sh` now ends by SIGINT on Ctrl+C.
  The binary alone can still return 2. Check its status before continuing.

- `forget` reports regular file paths disappearing from each group and the newest snapshot with each file.
  A trial with `--keep-last` prints a command to remove only the listed ids. Repeat the trial after any change.
  Try `--dry-run` for every path. The list matches relative restic paths when possible and flags uncertain counts.
  After removal it shows at most five paths per group and how to try `restic recover` before `prune`.
  Even `forget REPOSITORY ID` now reads listings for the whole group. A real removal holds an exclusive lock
  during that work. Allow about 10 seconds on a warm SSD for a million files in 30 snapshots. Slow disks take longer.

- `forget --keep-last N` accepts repeated `--keep-tag NAME` to spare matching snapshots.
  Any requested tag missing from the repository stops removal with status 2.

- `backup` reads a name just once if a directory listing repeats it. It reports an inaccessible root-only
  `lost+found` on a disk as `left out:` with status 0 if absent from all snapshots compared and not requested itself. Check it for files recovered by fsck.

## 0.5.1

- **Before, `forget --keep-last N` could remove the last whole copy of a file** when a pack that a later snapshot needs was gone from the
  repository. If a pack that an index file names is missing, it now removes nothing in any group, and the status is 2. It says
  [how to go on](docs/commands.md#forget), and names a snapshot that can't be whole any more. It looks for the names of the packs. Only
  `check --read-data` reads their bytes. Naming snapshots by id still removes them without this look.
- `backup` with one `PATH` given twice could end with status 0 although another file had taken that name in the meantime. It now
  gives a line with `missing:` and status 1, as it did for a `PATH` given once.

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
