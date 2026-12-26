# What rattlic promises

*Proof* means that Rattle's checker accepted it for every input, of the values that `store` hands over. What reads and writes the disk is the
crate `store`, which is only tested, so most rows need both. The names of tests are functions in `tests/`.
No proof covers reading names, sizes and times from disk, or how index files are read.
These are promises of the program. Who calls its crates gets what their contracts say, and from `store`, which has none, values that the
program turns into lines and a status.
[How the proofs fit together](architecture.md).

## Promises

**Get files back**

| Promise | Held by | Where |
|---|---|---|
| A restored file has the bytes that were saved, or a line with `missing:` names it | proof for each piece, tests for the rest | `open_blob`; `check_damage` in `damage.py`, `check_with` in `restores.py` |
| A damaged pack costs only the files that need it | tests | `try_damaged` in `damage.py` |
| `TARGET` appears only when all is in it, and nothing that exists is replaced | tests | `check_stops` and `check_targets` in `trouble.py` |
| No repository, however forged, makes `restore` write outside its target | proof for the names, tests for disk operations | `HavePlainNames`, `check_hostile` in `damage.py`, `check_link_swap` in `trouble.py` |
| A whole restore, `find`, `list` and a selection work even when the path inside the snapshot is too long for one system call | tests | `check_deep` and `check_deeper` in `deep.py` |
| What `find` shows is in that snapshot, at that path | proof, and tests for what is printed | `HasAtPath`; `check_history` in `find.py` |
| `find` misses nothing, or says what it could not search | tests | `check_history` and `check_damage` in `find.py` |

**Make a backup**

| Promise | Held by | Where |
|---|---|---|
| After "complete", a power cut takes nothing of the snapshot | proof of the order, tests for `store` | `backup_steps_allowed`, `sync_before_report`; `check_power_cuts` in `interrupted.py` |
| `backup` changes and removes nothing that is there, apart from locks of programs that have ended, also if it is killed | tests | `check_kills_at_each_step` in `interrupted.py` |
| What could not be read has a line with `missing:`, and the status is 1 | tests | `check_changing_files` in `interrupted.py` |
| Given the old entry, kind of gap and approval, the mark follows the rules under [backup](commands.md#backup) | proof of the decisions | `needs_mark`, `accepts` in `steps/src/backup.rt` |
| Comparison uses counting backups of this group and reports unreadable listings | proof of group equality on sorted paths and of which dates and marks count, tests for selection and lookup | `same_group`, `counts`, `later_ones`; `rollback`, `relative`, `unreadable_listing`, `tags` in `history.py` |
| The tag persists across repeated gaps. An acceptance applies only to gaps shared with the named backup | tests | `empty_source`, `devices`, `unreadable`, `named_gaps` in `history.py` |
| A lost snapshots folder stops a backup if index files or packs remain | proof of the decision on the two observations, tests for the disk | `may_start_history`; `lost_folder` in `history.py` |
| The parent comes from the initial listing. A time at least as late as the start gives a warning | proof of the time comparison, tests for the rest | `clock_warning`; `clock`, `overlap` in `history.py` |
| Folder times are checked again at the end. Access time is ignored | proof of the comparison, tests for the walk | `folder_changed`; `moves`, `crossing` in `history.py` |
| A new snapshot relies on no pack that is missing, cut short or has a damaged header | tests | `check_damaged_packs` and `check_copies` in `backups.py` |
| restic restores our backups, and we restic's, with the same bytes | tests | `check_beside_restic` in `backups.py`, `check_with` in `restores.py` |

**Check**

| Promise | Held by | Where |
|---|---|---|
| Without a fault, each piece of each file has a place in the index. With `--read-data`, its bytes were read and are right | proof, and tests for what `store` lists and reads | `check` and `IsComplete`; `check_damage` in `damage.py` |

**Remove old backups**

| Promise | Held by | Where |
|---|---|---|
| With ids, only snapshots named by the caller can go | proof | `only-named-ones-go` |
| In a history of saves and removals each unnamed snapshot that went had N later counting survivors and lost less than half by each measure with a nonzero total | proof for the supplied snapshots, dates and counts | `expire`, `gone-was-replaced` |
| An unnamed save stays if every expiry asked for at least N and fewer than N later saves could count at each such clock | proof | `last-good-ones-stay` in `steps/lemmas/History.antt` |
| A new save with a present parent dated no later than now stays until a replacement is later than both | proof | `parent-protects`, `tonight-stays` |
| Tags, parent times, groups, file names and pieces give the inputs to those decisions | tests | `check_counting`, `check_parent`, `check_history`, `check_deletions`, `check_truncated`, `check_shrinking` in `removing.py` |
| An unreadable folder listing stops all automatic removals | tests | `check_unreadable` in `removing.py` |
| A snapshot whose host or paths are not UTF-8 goes only if it is named, since its group is not sure | proof, tests | `unclear-ones-stay`; `check_unclear_names` in `strange.py` |
| If an id is unknown or a snapshot can't be read, none goes | tests | `check_forget` in `removing.py` |
| After `prune`, each snapshot can still be restored whole | proof, and tests for `store` | `gone-had-nothing-needed`, `snapshots_stay_whole`; `check_random` in `pruning.py` |
| `prune` removes no snapshot | proof, and tests for `store` | `snapshots_stay`; `check_kills` in `stopping.py` |
| If `prune` can't read all that decides, or index files contradict each other, it removes nothing, and names the file | tests | `check_refusals` in `pruning.py`, `check_index_files` in `strange.py` |
| A pack that no index file names goes only if nothing in it is needed. If it can't be read, it stays, and the rest goes on | proof of the choice, tests | `unnamed_packs`; `check_unlisted_copies` and `check_stray_files` in `strange.py` |
| Each pack goes that has nothing needed, if its header can be read | proof of the choice, tests | `unnamed_packs`; `check_random` in `pruning.py` |
| The bytes that `prune` names as free, or as grown, are those on the disk | tests | `check_random` and `check_growth` in `pruning.py` |
| A `forget` that stops names the snapshots that went | tests | `check_stopped_forget` in `stopping.py` |
| If a pack or an index file is lost or damaged, `prune` names the command of restic that helps, and that costs nothing that could still be restored | tests | `check_ways_out` in `strange.py` |
| `--dry-run` changes nothing, and tells what the real run does | tests | `check_random` in `pruning.py`, `check_keep_last` in `removing.py` |
| Nothing behind a symbolic link in the repository is removed | tests | `check_links` in `strange.py` |

**In a script**

| Promise | Held by | Where |
|---|---|---|
| 0: all was done and no fault was found. 1: it was done as far as possible, and lines with `fault:`, `missing:`, `incomplete:` or `kept:` say what is wrong | tests | `check_changing_files` in `interrupted.py`, `try_damaged` in `damage.py`, `check_stray_files` in `strange.py` |
| 2: it was not done, or not all of it, and the standard error says why. Also if the report can't be written | tests | `check_refusals` in `pruning.py`, `check_closed_output` in `trouble.py` |
| 10, 11 and 12: no repository, locked, wrong password, as for restic | tests | `check_password_sources` in `repositories.py`, `check_locks_after_restart` in `strange.py`, `check_refusals` in `backups.py` |

## Together

| Promise | Held by | Where |
|---|---|---|
| Wherever `prune` is stopped, also by a power cut, every snapshot stays whole | proof, and tests for `store` | `snapshots_stay_whole`, `snapshots_stay_whole_between`; `check_kills` and `check_power_cuts` in `stopping.py` |
| After a `prune` or `forget` was killed, the next `prune` does the rest | tests | `check_kills` in `stopping.py` |
| After a restart or a power cut too, if the lock that was left is of the same machine and 30 minutes old | tests | `check_power_cuts` in `stopping.py`, `check_locks_after_restart` in `strange.py` |
| After a killed `backup`, the next `backup` and `prune` work | tests | `check_kills_at_each_step` in `interrupted.py`, `check_left_snapshots` in `strange.py` |
| Ctrl+C or a termination soon ends `backup`, `prune` and `forget`, and gives the lock back | tests | `check_signals` in `strange.py` and in `interrupted.py` |
| A backup beside a `prune`, also by restic or rattlic 0.3.0: one refuses, or both end well | proof of the rule, tests | `snapshots_stay_whole`; `check_others` in `stopping.py` |
| Backups at the same time are all whole | tests | `check_together` in `interrupted.py` |
| The lock of a `backup` or `prune` stays fresh, however long that takes | tests, with a shorter time | all of `renewal.py` |
| If its lock is lost, a `backup` writes no snapshot that it calls complete, and a `prune` ends before the next removal | tests | `check_ignored_lock` in `stopping.py`, all of `renewal.py` |
| If two programs find the same dead lock, both go on | tests | `check_lock_that_two_remove` in `strange.py` |
| Beside a `forget` and `prune`, no command that missed something ends with 0 | tests | `check_readers` in `stopping.py`, `check_prune` in `trouble.py` |
| After each of restic's commands that write, both programs go on, also with our `forget` and `prune` | tests | `check_commands` in `commands.py` |

## What we rely on

- **Rattle's checker and compiler.** If they are wrong, the proofs may be.
- **SHA-256.** Two texts with one hash would be taken for the same.
- **The disk keeps what it confirmed.** If not, a power cut may cost snapshots.
- **Other programs heed the locks.** rustic does not, and data may be lost if it runs beside `prune`.
- **Nobody removes the lock of a program that is alive**, also of one that is paused or on another machine. A lost lock is noticed
  before the next removal, but not between that look and the removal. Then a snapshot may be damaged: run `check`.
- **The clock.** `latest` and `--keep-last` believe the time in each snapshot. A lock from before a restart is judged by its age.
- **One machine, one machine id.** Of two copies of a machine with one id, each may take a lock of the other that is 30 minutes old for dead.

## What we do not promise

- **That a forgotten secret is gone.** A pack stays whole if one piece in it is needed. Use `restic prune --max-unused 0`, and
  change the secret.
- **That a `prune` frees much.** Often it can't, for the same reason. Packs that a killed backup left, and that the next one saved
  again, stay too: `prune` says so, and `restic prune` removes them.
- **That the status tells more than that.** `forget` and `prune` also end with 0 if there was nothing to remove, or if something
  stays for later, such as a snapshot whose group is not sure or a second copy that a killed backup left. Only the lines say so.
- **That a live walk sees every file.** A move after a folder's final check, or changes within one tick of
  the file system clock, may escape the warning. A file deleted before its folder was read can disappear
  without a mark. Stop writers or back up a stable copy.
- **That every missing mount is noticed.** An empty requested folder needs no device numbers. For a mount
  below it, the old listing must give different devices for it and its parent. Bind mounts on one device,
  a parent at the file system root and listings without device numbers can hide a boundary.
- **That an empty snapshots folder proves there were no backups.** Compare all the ids with the source of a copy.
- **That the last N are good.** Rattlic marks gaps it detects. You can follow such a backup with `forget --keep-last`
  even after status 1. Restic can save a partial backup without a mark. Run `forget` after restic only on status 0.
  Check any earlier partial backups too. Restic's own `forget` ignores these safeguards.
- **That half is a safe threshold for your files.** We chose half. Suppose 400 of 1,000 equal-sized files disappear
  by mistake and the next N backups have no mark. The last copy of those 400 can go. A file overwritten by malware
  with as many bytes at the same path counts as fully present. Keep a separate copy.
- **That every intended change passes.** A file that shrinks counts the difference as lost bytes unless its old
  content remains elsewhere. If most of the backup was one large dump that you made much smaller, the old backup
  may stay. Check it before using the command on the `kept:` line.
- **The right order after a wrong clock.** A future snapshot stays out of the count. A backdated save can go too soon
  if its parent is absent or in the future. A restic backup made with the clock set back can go at once.
- **That `check` alone finds changed bytes.** Run `check --read-data` before `forget`. The file comparison uses the
  recorded data pieces. It does not read the contents of each pack.
- **One moment for all files.** Stop programs that write, or export a database first.
- **Control of a shared destination.** A link put in place of a folder cannot redirect a write through that link.
  Another writer can still move an open folder or change its contents, and the restore may not notice it.
  Restore into a private place.
- **Owners, attributes, devices and hard links** after `restore`. Use restic.
- **That others can read what root wrote.** It is root's. Run all commands as one user.
- **A good copy of the repository made while a command writes.** Copy when nothing runs. Even an unfinished copy
  can look whole. Compare the names in `snapshots` before pruning the copy.
- **That tags keep a snapshot forever.** Even a snapshot tagged `incomplete` can go once enough later backups count.
- **`prune` on a full disk.** It needs room for its lock, and up to some megabytes for index files. Free some first.
- **That packs on a bind mount are only yours.** A symbolic link in the repository is refused, but a mount can't be told from a folder.
- **Repairs.** Use restic.
