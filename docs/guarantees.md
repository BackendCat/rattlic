# What rattlic promises

*Proof* means that Rattle's checker accepted it for every input, of the values that `store` hands over. What reads and writes the disk is the
crate `store`, which is only tested, so most rows need both. The names of tests are functions in `tests/`.
No proof covers reading names, sizes and times from disk, or how index files are read.
These are promises of the program. Who calls its crates gets what their contracts say, and from `store`, which has none, values that the
program turns into lines and a status.
[How the proofs fit together](architecture.md).

## When an old backup goes

Nothing goes by itself. `backup` removes no snapshot, nor does `prune`, and `forget` with ids removes those that you name.
`forget --keep-last N` removes a snapshot when **N later ones of the same host and paths count**. These don't count:

- One with the tag `incomplete`. `backup` gives it to a snapshot that lacks what an earlier one has: a file that can't be read any
  more, or a disk that is not mounted. So bad nights push out nothing, however many they are.
- One with a date in the future.

So only complete backups count. Proxmox Backup Server and Kopia did that before us, for backups that did not finish.

**What else holds an old snapshot back**, although N later ones count:

- The last one of its host and paths is incomplete. Then none of them goes until a whole one follows or you accept what is missing.
- The last one is by rattlic 0.4 or older, which could leave something out without a mark. Then none of them goes until this version has made a
  backup of the same host and paths. That one is compared with all of them.
- Half of its files or half of its bytes would be lost, since no snapshot that stays has them. A line with `kept:` names it.
- It is from the future. It gets such a line too.
- It was made with the clock set back. A clock that was wrong for a night costs no backup: that night's stays as long as any other, and
  the program says that the clock looks wrong.
- A snapshot, an index file or a folder listing can't be read. Then `--keep-last` removes nothing at all.

### What can still be lost

- **Less than half, without a word.** 1,000 files of one size are saved each night, and one day 400 of them are deleted by mistake. The next
  backups are not incomplete, since nobody can tell a mistake from a wish. After N of them the last snapshot with the 400 files goes. If 500 were
  gone, it would stay. Half is our choice, and nothing proves that it is the right one for you.
- **What a partial backup by restic lacks.** It has no mark, so it counts like a whole one, and nothing holds the older ones if it is the last. So
  run `forget --keep-last` after restic only with status 0. The next `rattlic backup` looks at restic's snapshots too, and is incomplete if one of
  them has what it lacks.
- **A disk whose folder vanishes when you unmount it.** If you save the folder above it, the files look deleted.
  Give the disk a [backup of its own](nightly.md). Use its folder as the only `PATH` and separate notes.
- **A backup between two errors of the clock.** One night the clock is far ahead, and a later night it is set back. The snapshot of that later
  night can go too early. The older ones and the newest stay.
- **Bytes that changed under the same name.** If a program or a disk spoils a file and it keeps its size, it counts as there. After N nights only
  the spoiled one is left.

### What to do

- Run `forget --keep-last` after each `rattlic backup` with status 0 or 1, and after a `restic backup` only with status 0.
  [A script for each night](nightly.md) does it.
- Read the lines with `incomplete:` and `kept:`. While nobody acts on them, old snapshots stay and the disk fills up.
- If you miss a file, look with `find` before N more nights have passed. No line warns of a loss under half.
- Give files that you can't replace a backup of their own with a larger N, and keep a second copy on another disk.
- Run `check --read-data` once a week. Only that finds a byte that went bad on the disk.
- `restic forget` knows none of these rules. Use only one of the two.

## Promises

**Get files back**

| Promise | Held by | Where |
|---|---|---|
| A restored file has the bytes that were saved, or a line with `missing:` names it | proof for each piece, tests for the rest | `open_blob`; `check_damage` in `damage.py`, `check_with` in `restores.py` |
| A damaged pack costs only the files that need it | tests | `try_damaged` in `damage.py` |
| `TARGET` appears only when all is in it, and nothing that exists is replaced | tests | `check_stops` and `check_targets` in `trouble.py` |
| No repository, however forged, makes `restore` write outside its target | proof for the names, tests for disk operations | `HavePlainNames`, `check_hostile` in `damage.py`, `check_link_swap` in `trouble.py` |
| `restore`, `find` and `list` also work if a path in the snapshot is longer than the system takes | tests | `check_deep` and `check_deeper` in `deep.py` |
| What `find` shows is in that snapshot, at that path | proof, and tests for what is printed | `HasAtPath`; `check_history` in `find.py` |
| `find` misses nothing, or says what it could not search | tests | `check_history` and `check_damage` in `find.py` |

**Make a backup**

| Promise | Held by | Where |
|---|---|---|
| After "complete", a power cut takes nothing of the snapshot | proof of the order, tests for `store` | `backup_steps_allowed`, `sync_before_report`; `check_power_cuts` in `interrupted.py` |
| `backup` changes and removes nothing that is there, apart from locks of programs that have ended, also if it is killed | tests | `check_kills_at_each_step` in `interrupted.py` |
| What could not be read has a line with `missing:`, and the status is 1 | tests | `check_changing_files` in `interrupted.py` |
| A snapshot gets the tag `incomplete` if it lacks what an earlier one has, by [these rules](commands.md#incomplete-snapshots). It names that one, each night again | proof of the decision, tests for the look into earlier ones | `needs_mark`; `unreadable`, `empty_source`, `devices` and `relative` in `history.py` |
| It is compared with the last snapshot of the same host and paths by rattlic 0.5 or later, with two after a night with a wrong clock, and with each later one by restic or rattlic 0.4 or older, since those can't say what they lack. If 0.5 made none, with all of them. Only those that count | proof of what counts and what is later, tests for the rest | `counts`, `same_group`, `later_ones`; `rollback`, `first_night`, `vouching` and `tags` in `history.py` |
| `--accept-missing ID` accepts only what ID lacks too, and nothing any more once a later snapshot counts | proof of the first part, tests | `accepts`; `named_gaps` and `stale_approval` in `history.py` |
| If the folder `snapshots` is missing although there are index files or packs, nothing is saved | proof of the decision, tests | `may_start_history`; `lost_folder` in `history.py` |
| With packs but no snapshot, `nightly.sh` stops before `backup` with status 2 | tests | `check_lost_snapshots` in `years.py` |
| If the last snapshot of the same host and paths is not older than the backup's start, a line with `fault:` says that the clock looks wrong | proof of the comparison, tests | `is_later`; `clock` in `history.py` |
| If folders changed while the backup ran, one line says how many. The status stays | proof of the comparison, tests | `folder_changed`; `moves` and `crossing` in `history.py` |
| A new snapshot relies on no pack that is missing, cut short or has a damaged header | tests | `check_damaged_packs` and `check_copies` in `backups.py` |
| restic restores our backups, and we restic's, with the same bytes | tests | `check_beside_restic` in `backups.py`, `check_with` in `restores.py` |

**Check**

| Promise | Held by | Where |
|---|---|---|
| Without a fault, each piece of each file has a place in the index. With `--read-data`, its bytes were read and are right | proof, and tests for what `store` lists and reads | `check` and `IsComplete`; `check_damage` in `damage.py` |

**Remove old backups**

| Promise | Held by | Where |
|---|---|---|
| `forget` with ids removes just those that you name | proof, and tests for how they are read | `only-named-ones-go`; `check_forget` in `removing.py` |
| With `--keep-last N`, each snapshot that goes has N later ones that count and stay, and loses less than half of its files and less than half of its bytes, or none | proof, for the dates, tags and sums that `store` hands over | `expire`, `gone-was-replaced` in `steps/lemmas/History.antt` |
| While the last snapshot of a host and paths that is not from the future is incomplete or by rattlic 0.4 or older, `--keep-last` removes none of them, and a line says so if one is due | tests | `first_night`, `older_last` and `one_bad_night` in `history.py`, `check_history` in `removing.py` |
| Over any sequence of backups and removals, each that you never named is still there while fewer than N later ones count, if N was never smaller | proof, for the same | `last-good-ones-stay` in `steps/lemmas/History.antt` |
| A backup made with the clock set back stays until one is made that is later than it and than the one before it, if that one is there and not from the future | proof, for the same | `parent-protects`, `tonight-stays` in `steps/lemmas/History.antt` |
| Those dates, tags and sums are the ones in the repository | tests | `check_counting`, `check_parent`, `check_deletions`, `check_shrinking` and `check_history` in `removing.py` |
| After 60 nights of 0.4, two years of nights with one disk, a file that stays unreadable, wrong clocks, lost folders and a full disk cost none of the last 30 good snapshots, except between two errors of the clock | tests | all of `years.py` |
| If a folder listing can't be read, `--keep-last` removes nothing | tests | `check_unreadable` in `removing.py` |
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
- **The clock.** `latest` believes the time in each snapshot, and so does `--keep-last`, but for [what is said above](#when-an-old-backup-goes). A lock from before a restart is judged by its age.
- **One machine, one machine id.** Of two copies of a machine with one id, each may take a lock of the other that is 30 minutes old for dead.

## What we do not promise

- **That a forgotten secret is gone.** A pack stays whole if one piece in it is needed. Use `restic prune --max-unused 0`, and
  change the secret.
- **That a `prune` frees much.** Often it can't, for the same reason. Packs that a killed backup left, and that the next one saved
  again, stay too: `prune` says so, and `restic prune` removes them.
- **That the status tells more than that.** `forget` and `prune` also end with 0 if there was nothing to remove, or if something
  stays for later, such as a snapshot whose group is not sure or a second copy that a killed backup left. Only the lines say so.
- **That every gap is noticed.** A disk that is not mounted is only noticed if its folder is empty now, had something in it, and was a `PATH`
  itself or had a recorded device with no matching device recorded for its parent. A bind mount with the same device recorded for both
  goes unnoticed. Since `/` has no recorded device, a folder just below it that you emptied on purpose can also cause a mark, so check
  all the gaps before using the printed `--accept-missing` command. A file that is deleted before its folder is read looks like any
  deleted file. A file that nobody could ever read marks nothing.
- **That old snapshots go while the last one is incomplete or by rattlic 0.4 or older.** If its computer is gone, none follows, and all of that
  computer stay, also with a smaller N. If you need the space, compare the `list` of the last one with an older one's, and `forget` old ones by
  their ids. Keep the last one, which is the newest copy of all else, and the last that has what it lacks. And if two users save the same paths of
  one host, and the one who can't read all is always the last, nothing of either goes: run both as one user.
- **That `kept:` only comes when it matters.** If most of a backup was one large file that you made much smaller, the old snapshot stays too.
- **That a copy of the repository is whole.** If all files in `snapshots` are missing but the folder is there, it looks like a repository from which
  all was removed. Compare the ids with those of the original before you run `prune` on a copy.
- **That `check` alone finds changed bytes.** Only `--read-data` does.
- **One moment for all files.** Stop programs that write, or export a database first.
- **A target that others can write to.** `restore` follows no link that somebody puts in place of a folder. But another program can still move a
  folder or write into it. Restore into a place that only you can write to.
- **Owners, attributes, devices and hard links** after `restore`. Use restic.
- **That others can read what root wrote.** It is root's. Run all commands as one user.
- **A good copy of the repository made while a command writes.** Copy when nothing runs.
- **That tags protect** a snapshot from `--keep-last`. Name ids instead.
- **`prune` on a full disk.** It needs room for its lock, and up to some megabytes for index files. Free some first.
- **That packs on a bind mount are only yours.** A symbolic link in the repository is refused, but a mount can't be told from a folder.
- **A message if there is far too little memory.** A signal can end the program then, without a line. The status is not 0, and `backup` may leave its
  lock and new packs. We limited `backup`, `forget` and `prune` to many sizes under 400 MB of addresses, with an index of 300,000 pieces.
  After each such end, all snapshots were whole, and the same command with enough memory did its work.
- **Repairs.** Use restic.
