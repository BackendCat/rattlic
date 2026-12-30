# What rattlic promises

*Proof* means that Rattle's checker accepted it for every input, of the values that `store` hands over. The tests in `tests/` cover
the program and disk operations. In `store`, proofs cover the read answers below, the piece and selection checks for `damaged`, and two system call requests for `versions`.
No proof covers the effect of a system call, reading names, sizes and times from disk, or how index files are read.
These are promises of the program. Who calls its crates gets what their contracts say.
[How the proofs fit together](architecture.md).

## The read-only library

[The reader](library.md) uses the same snapshot decoder, tree lookup, walk
and piece transfer as the command line. A caller can use the postconditions
in its own Rattle code. [One such caller](../examples/reading/src/checked.rt)
checks the hash of each supplied piece and progress on each returned page.

| What holds | Evidence | Where |
| --- | --- | --- |
| Constructing an answer from a value and faults accepts exactly the empty fault list. `require` gives a value exactly for `Complete`. It returns the original reasons for `Partial`. | Proof for the constructor and conversion, tests for which faults are supplied | `store/src/answers.rt`, `tests/reader.py` |
| A page exists exactly for a positive limit and an offset inside the decoded nodes. It is the exact slice starting there, clipped to the remaining length. The next offset is the end of that slice, absent exactly at the last page. | Proof | `Pages::page`, `repository/src/reading.rt` |
| The catalog comparison succeeds exactly for equal supplied byte lists, zero unfinished names and zero faults. | Proof for the predicate, tests for listing, fixed-width encoding, sorting and concurrent changes | `complete`, `tests/reader.py` |
| A successful blob lookup gives the requested id. The bytes borrowed from a `Named` have its SHA-256. A size matches exactly when absent or equal to the supplied total. | Proof | `open_blob`, `Named::bytes`, `size_matches` |
| If the fault list after a tree read is empty, its nodes are the entire decoded list in order. The tree bytes have the requested hash and the decoded listing has no rejected entries. | Proof for the decoded list. Tests for the exact names, link targets and metadata decoded from the bytes | `readable` in `repository/src/search.rt` |
| The walk starts with all supplied nodes. Entering adds the entire child list. A visit removes exactly the first pending sibling, leaving the other frames unchanged. Only an exhausted frame can be left. The walk reports done exactly on an empty stack. | Proof of each step | `Walk` in `store/src/progress.rt` |
| Delivery starts at byte zero with the full supplied id list. Each successful piece consumes exactly the head id and adds its byte length. Failure leaves the cursor unchanged. Only an empty list gives successful end. | Proof of each step | `Delivery` in `store/src/progress.rt` |
| An ignored answer or stream receipt fails to compile. | Compiler tests against a working caller | Run `python3 tests/rejected.py` at the repository root with Bazel configured. |
| Opening checks the config with either credential and prints neither. Reads request no writable file, lock or removal. Broken entries, interrupted walks, sink errors, missing pieces and size discrepancies cannot report complete results for the affected request. | Tests on synthetic repositories, including watched Linux calls | `tests/reader.py`, `tests/versions.py` |

The step proofs concern the supplied lists. They do not prove termination,
which names the OS returned or what an application saved. The loops that
select the root, enter a child, drive each step and call user code are
tested. In `tests/reader.py`, `every occurrence` checks nested siblings and
a shared subtree under two paths. `order without size` checks repeated
pieces in order without a declared length to catch omissions. `corrupt`
and `late loss` check failure after a prefix. `reported only` shows how an
incorrect index length can pass an inventory and fail a stream.
The reader has no atomic snapshot of a changing repository.

## When an old backup goes

Nothing goes by itself. `backup` removes no snapshot, nor does `prune`, and `forget` with ids removes those that you name.
`forget --keep-last N` needs **N later snapshots of the same host and paths that count and stay**.
Adding `--keep-tag` can only subtract from that plan. Every removal, even before an interruption,
belongs to the original plan and has none of the requested tags. This is a per-command hold.
A snapshot counts unless marked incomplete or dated in the future. The mark can be the tag
`incomplete` or, since 0.9, a second mark in rattlic's `program_version`. A partial backup with
neither mark can still count. A hold by tag checks only the tags actually present.
Proxmox Backup Server and Kopia also exclude backups that did not finish.

**A file saved on a marked night can be the only copy.** Back up one group at a time with
the clock moving forward and the sources still. Before cleanup, make the last backup of each
group with the current rattlic. The [comparison](commands.md#incomplete-snapshots) includes
marked nights since the last unmarked check. If the comparison finds a newly unreadable file or a newly
empty source or mount point, an unaccepted gap marks the backup and holds the group.

That protection lasts while the gap is detected and unaccepted. A later run can see an ordinary
deletion instead. For example, an unreadable file can disappear from the directory listing.
Or you can approve the gap with a checked snapshot that lacks the entry or contents and is
dated at least as late as the copy that shows the gap. Once a new backup is unmarked, older
snapshots can expire under the usual rules.

**What else holds an old snapshot back**, even with N later backups:

- Set aside future dates. If the newest snapshot in the group is incomplete or was made by rattlic 0.4 or older,
  the whole group stays. Older versions could leave files out without a mark. With each disk mounted, run a new
  backup on that host with the same paths and [read its report](commands.md#incomplete-snapshots).
- **After a backup without a gap check**, even one small file can hold a snapshot. Ignore future dates when
  choosing the last backup. A restic snapshot does not record whether restic returned 3 for unreadable files.
  With no check on the last backup, take the snapshots old enough to go, newest first. At each missing regular
  file path, keep the first snapshot with that path unless its contents survive elsewhere in the group.
  Different files can keep different snapshots. This uses the stored path and the ordered list of piece ids.
  Only snapshots outside the age selection can supply a replacement. A future or marked snapshot cannot.
  A further hold, including a tag, cannot help another snapshot go.
- The newest snapshot in the group was [copied or rewritten](commands.md#incomplete-snapshots), so nobody compared
  it with what is here. Back up the same paths into this repository.
- The [last look](commands.md#forget) shows that at least half of its files or bytes would be lost. The report shows up to five `kept:` lines.
- It is from the future. These snapshots also count toward the five lines.
- Its parent has a later date. While the parent is present and not from the future,
  replacements must be newer than the parent too.
- A snapshot, an index file or a folder listing can't be read. Then `--keep-last` removes nothing at all.
  Nor does it, or `prune`, if two listings of `snapshots` differ in any name.

### What can still be lost

- **Less than half, even with status 0.** 1,000 files with distinct contents of one size are saved each night, and one day 400 of them are deleted by mistake. The next
  rattlic backups are not incomplete, since nobody can tell a mistake from a wish. After N of them the last snapshot with the 400 files goes. Check `disappearing:` in the trial run. If 500 were
  gone, it would stay. Half is our choice, and nothing proves that it is the right one for you.
- **A name or an older version.** Even after a restic backup, a copy elsewhere can cost the name.
  Another regular file at the same path can cost the old contents. Links and empty folders get no such protection.
  The check trusts the writer and tags in the snapshot. If rattlic 0.8 or older made it, replacing all tags with `restic tag --set` can erase
  `incomplete` and release a hold. Use [`tag --add`](commands.md#incomplete-snapshots) to add a label.
- **Two copies of a repository merged file by file.** After `cp` or `rsync` of a repository, backups into both
  copies, and then new files copied from one into the other, a snapshot can look as if it was compared with all that
  is here. `forget --keep-last` can then remove the only snapshot with a file, with status 0. `restic copy` does not
  do this.
- **A disk whose folder vanishes when you unmount it.** If you save the folder above it, the files look deleted.
  Give a folder on that disk a [backup of its own](nightly.md).
- **A file first saved with a date in the future.** Until the clock catches up, backups skip that snapshot
  in the comparison. The clock warning may be the only sign before the last copy goes.
- **A backup between two errors of the clock.** One night the clock is far ahead, and a later night it is set back. The snapshot of that later
  night can go too early. The older ones and the newest stay.
- **Bytes that changed under the same name.** If a program or a disk spoils a file and it keeps its size, it counts as there. After N nights only
  the spoiled one is left.

### What to do

- When the last backup of each group is by the current rattlic, you can run `forget --keep-last` after status 0 or 1.
  [A script for each night](nightly.md) does it.
- If two disks take turns and the absent one leaves an empty source folder, each switch can cause a mark.
  Give them separate [jobs and notes](nightly.md).
- Read the lines with `incomplete:` and `kept:`. Also look for `none goes for`, which can leave the status at 0 while the disk fills up.
- If you miss a file, look with `find` before N more nights have passed. The loss estimate alone gives no warning below half.
- Give files that you can't replace a backup of their own with a larger N, and keep a second copy on another disk.
- Run `check --read-data` once a week. A planned policy removal also checks indexed bytes.
  Before any such removal the real run flushes the repository under lock. A failed read or flush stops it with 2.
  Removal by ids without `--keep-last` bypasses both protections.
- `restic forget` knows none of these rules. Use the current rattlic for cleanup. Releases through 0.8 ignore the second mark even on newer snapshots.

## Promises

**Get files back**

| Promise | Held by | Where |
|---|---|---|
| Evidence made from a checked piece has its id and actual length. Each accepted step consumes the next matching id and adds that length without overflow. A refused step leaves the cursor unchanged. Completion requires exactly an empty remainder and agreement with any stated size. | proof | `Evidence`, `Candidate` in `store/src/verified.rt`, `Named`, `size_matches` |
| Only a passing candidate can be selected. It is selected exactly when there is no previous choice or its snapshot position is greater. | proof of the decision given the positions and the check result | `replace` in `store/src/verified.rt` |
| The scan combines index and header locations, distinguishes data from trees, checks complete paths and keeps the newest verified occurrence. Unreadable subtrees leave gaps. The printed command checks the selected paths and snapshot ids again and copies only those files. | tests for the scan, ordering, cache, digest, disk operations, output and command replay | `store/src/damaged.rs`, `tests/damaged.py` |
| Each readable node handed to the restore planner gives one job, in order, with its parent, name and action. Each folder occurrence adds its tree to the stack once with the next folder number. A link keeps its target. A partial file plan stops before the named unplaced blob | proof | `Prepared`, `Scheduled`, `Before`, `Pending::expand` |
| A file's parts cover its pieces once in order. Even an empty file has a final part. Given a complete plan and one checked write per piece, including the zeros of holes, the ranges cover exactly the file length and the bytes have the hashes in the tree | proof | `Partition`, `add_parts`, `Part::slice`, `write_of`, `size_of`, `whole-file` in `repository/lemmas/Ranges.antt` |
| The test for sharing a write accepts exactly equal ordered piece plans with room for another name in the saved link count | proof of the comparison, tests for device, inode, metadata and linking | `share_write`, `metadata.py` and `damage.py` |
| The file decision rejects missing, overlapping or misassigned ranges. It counts a file exactly when the plan is complete, any stated size agrees and all parts report successful reads and writes. Failed marks still require a line | proof | `judge`, `Filled`, `Marked` |
| Consistent hard links in the selection share an inode where supported, even if an ACL fails. Conflicting file contents are kept separate and named | tests | `check_links`, `check_identity`, `check_link_failure`, `check_alias_retry` and `check_shared_failure` in `metadata.py` |
| Restore checks the saved user and group numbers on the open entry itself and reports a mismatch | tests | `check_owners`, `check_denied_owner` and `check_invalid_owner` in `metadata.py` |
| An entry whose saved owner or group could not be set, and that stays with the restoring account, keeps the saved permissions of the owner and none for the group or others | tests, without root | `check_denied_owner` and `check_readable_without_root` in `metadata.py` |
| `restore` writes only into a new folder that is private to its account, or onto a disk that keeps no permissions, after it said that others can read the files; it then returns 1 | tests | `check_open_folder` in `metadata.py`, `mounts.py` on NTFS |
| Linux user attributes and POSIX access and default ACLs are written and read back. A lost access ACL must not turn the mask into rights for the whole group | tests | `check_attributes`, `check_bad_attributes`, `check_acl_failure` and `check_lost_acl` in `metadata.py` |
| SELinux labels alone don't keep `TARGET` from appearing, and one line counts them | tests | `check_labels` in `metadata.py` |
| Sticky and directory setgid bits survive. Omitting a saved device, pipe, socket or privileged bit prevents publication and names the path. A socket already skipped at backup imposes no obligation on restore | tests | `check_folder_mode`, `check_omissions` and `check_live_socket` in `metadata.py` |
| When the missing list is empty, publication requires no pending folders, one batch for the root plus one per folder, and as many reported files, folders, links and special entries in total as planned entries. The status decision succeeds exactly when both missing and fault lists are empty | proof of the checks on the supplied counts | `Pending::accounted`, `success` |
| With a stable target and its parents, status 0 means every file, folder and symbolic link under the selected path is in `TARGET`, with the named contents. A partial restore names what is missing, including a whole subtree by its folder | proofs above, tests for traversal, workers, disk operations, report and exit status | `check_parts` in `parts.py`, `check_damage` and `check_missing_size` in `damage.py`, `check_failed_part` in `trouble.py`, `check_with` in `restores.py` |
| Even if stopped, `restore` keeps files under `.damaged` names with at most owner access until all pieces are restored, any stated size agrees and the disk confirms the writes. A failed hard link to a damaged file gives no whole name | tests | `short_restore.py`, `check_damaged_names` in `damage.py`, `check_damaged_stop` in `trouble.py` |
| A damaged pack costs only the files that need it | tests | `try_damaged` in `damage.py` |
| With a stable parent and no other writer to the destination, `TARGET` appears only when all is in it. A pre-existing target is refused | tests | `check_stops` and `check_targets` in `trouble.py` |
| No repository, however forged, makes `restore` write outside its target | proof for the names, tests for disk operations | `HavePlainNames`, `check_hostile` in `damage.py`, `check_link_swap` in `trouble.py` |
| `restore`, `find` and `list` can follow paths longer than a single system call accepts. The restore filesystem must support that depth | tests | `check_deep` and `check_deeper` in `deep.py` |
| What `find` shows is in that snapshot, at that path | proof for paths in the decoded trees, tests for name decoding and output | `HasAtPath`; `check_history` in `find.py` |
| `find` misses nothing, or says what it could not search | tests | `check_history` and `check_damage` in `find.py` |
| `versions` gives each content a line or reports a gap. It combines sightings only for the same ordered piece ids | proof for name matches and each addition to the list, tests for paths, calls and lines | `matching`, `account`, `real`, `paths` and `damage` in `versions.py` |
| `versions` gives status 0 only after reading every listed snapshot | proof for comparing the lists of ids, tests for their source and the exit status | `complete`, `damage` in `versions.py` |
| If the export folder or a parent is moved and the final check cannot find the same folder at the given path, `versions --save` reports the change and returns 2 | tests | `versions.py` |
| `versions --save` replaces no existing file | proof for the two system call requests, tests for their use on Linux | `exclusive.rt`, `output` in `versions.py` |

The proofs start with the decoded entries and the selected parent. For file plans they tie the lengths to data
entries in the supplied index. A partial plan stops at a missing entry or an offset overflow.
Tests check the index against the repository. Rust opens the trees, matches folder numbers to directories and connects each job to
a worker and its report. Equal totals alone cannot detect counting one entry twice and skipping another.
We test the hash constant for a 512 KiB hole.
We rely on the disk to keep the bytes written, supply zeros in unwritten ranges of a new file and keep
distinct names distinct. The proofs do not cover permissions, times, or another writer changing the target.
A fatal error can stop the command before it lists individual losses.

**Make a backup**

| Promise | Held by | Where |
|---|---|---|
| After "complete", a power cut takes nothing of the snapshot | proof of the order, tests for `store` | `backup_steps_allowed`, `sync_before_report`; `check_power_cuts` in `interrupted.py` |
| `backup` changes and removes nothing that is there, apart from locks of programs that have ended, also if it is killed | tests | `check_kills_at_each_step` in `interrupted.py` |
| For each distinct name in a completed folder listing, the backup saves a node, records a missing entry or records a deliberate omission. The backup stops if answer names differ in number, order or spelling | proof for the ordered names and answers supplied, tests for listing, sorting, coalescing repeats and worker decisions | `account`, `not-silent`, `check_repeated_name` and `check_changing_files` in `interrupted.py` |
| For a tree that passes the read-back check, the decoded tree used in that check has the saved nodes in order, with the same names, content, attribute names and values, user and group numbers, inode and device ids, link counts except for folders and pipes, all twelve permission bits and modification times. Content here means file piece ids, child tree id, link target or the indication that a file is special | proof of agreement with one decoding and how it extends up a path. Tests for the decoding on restore, passing child ids and writing the checked bytes | `reads_back`, `at-leaf`, `through-folder` |
| An accepted snapshot has the root tree id and the ordered paths supplied for writing, in their UTF-8 spelling | proof of the check, tests for choosing the requests and spelling | `checked_snapshot`, `NamesTree`, `NamesPaths` |
| On a completed backup, each final missing entry has a `missing:` line and makes the status 1. Deliberate omissions have a `left out:` line and alone allow 0 | proof of adding entries to the reports, moving eligible recovery folders and deciding the status, tests for eligibility, sorting, printing and returning it | `account`, `report_recovery`, `has_problem`, `check_changing_files` in `interrupted.py` and `lost_and_found` in `history.py` |
| The backup names every [gap](commands.md#incomplete-snapshots) that marks it `incomplete`, including denied entries before the first unmarked snapshot | proof of the decision on a supplied comparison, tests for choosing and reporting it | `needs_mark`, `first_denial`, `unreadable`, `empty_source`, `devices`, `root_devices`, `many_gaps` and `relative` in `history.py` |
| The comparison includes marked nights after the last unmarked check, or all nights before the first such check, except future dates | proof of dates and groups, tests for selection | `counts`, `same_group`, `later_ones`, `rollback`, `first_night`, `vouching` and `disk_on_a_marked_night` in `history.py` |
| `--accept-missing ID` covers only gaps shared with a checked snapshot, and cannot excuse a gap against a snapshot dated later than ID | proof of the gap test, tests for dates and versions | `accepts`, `named_gaps`, `unreviewed_gap` and `stale_approval` in `history.py` |
| If the folder `snapshots` is missing although there are index files or packs, nothing is saved | proof of the decision, tests | `may_start_history`; `lost_folder` in `history.py` |
| If the second listing before a backup compares gaps lacks any earlier snapshot id, the backup stops before writing a snapshot. Another backup may add ids | tests | `missing_history` in `history.py` |
| With visible packs but no visible snapshot, `nightly.sh` stops before `backup` with status 2 | tests | `check_lost_snapshots` in `years.py` |
| If the last snapshot of the same host and paths is not older than the backup's start, a line with `fault:` says that the clock looks wrong | proof of the comparison, tests | `is_later`; `clock` in `history.py` |
| One line counts observed folders whose timestamps differ at recheck or whose recheck failed. The count alone does not change the status | proof of the comparison, tests | `folder_changed`; `moves` and `crossing` in `history.py` |
| A new snapshot relies on no pack that is missing, cut short or has a damaged header | tests | `check_damaged_packs` and `check_copies` in `backups.py` |
| restic restores our backups, and we restic's, with the same bytes | tests | `check_beside_restic` in `backups.py`, `check_with` in `restores.py` |

A saved file can also have a warning about a change or unreadable attributes. An explicitly requested path can add a
missing line even if it was deliberately left out. If a folder read fails part way through, the missing line names the
folder. An error at the root can stop the backup.

**Check**

| Promise | Held by | Where |
|---|---|---|
| Without a fault, each piece of each file has a place in the index. With `--read-data`, its bytes were read and are right | proof, and tests for what `store` lists and reads | `check` and `IsComplete`; `check_damage` in `damage.py` |

**Remove old backups**

| Promise | Held by | Where |
|---|---|---|
| `forget` with ids removes just those that you name | proof, and tests for how they are read | `only-named-ones-go`; `check_forget` in `removing.py` |
| [When the last copy of a path can go](#when-an-old-backup-goes), including files saved on marked nights | tests | `histories.py` and `check_history` in `years.py` |
| The plan with tag holds is a subset of the original plan and excludes every held id | proof per removal given the original decision and hold flag. Tests for tag matching and the final set | `unless_held`, `only-unheld-go` in `steps/lemmas/Forgotten.antt`, `check_holds` and `check_reviewed` in `removing.py` |
| With `--keep-last N`, each snapshot that goes has N later ones that count and stay, and loses less than half of its files and less than half of its bytes, or none | proof, for the dates, tags and sums that `store` hands over | `expire`, `gone-was-replaced` in `steps/lemmas/History.antt` |
| Given a proposed removal and the two flags, the review returns that removal exactly if the last backup checked for gaps or the candidate has no newest uncovered file. Otherwise it returns none. | Proof for that decision. Tests for the flags, order, paths, tree cache, application and report. | `after_review`, `unchecked-copies-stay` in `steps/lemmas/Forgotten.antt`, `retention.py`, `check_history` in `removing.py` |
| While the last snapshot of a host and paths that is not from the future is incomplete or by rattlic 0.4 or older, `--keep-last` removes none of them, and a line says so if one is due | tests | `first_night`, `older_last` and `one_bad_night` in `history.py`, `check_history` in `removing.py` |
| A snapshot never named for removal stays if every expiry used at least N and fewer than N later backups ever qualified to replace it | proof, for the same | `last-good-ones-stay` in `steps/lemmas/History.antt` |
| A backup made with the clock set back stays until one is made that is later than it and than the one before it, if that one is there and not from the future | proof, for the same | `parent-protects`, `tonight-stays` in `steps/lemmas/History.antt` |
| A file that only a future or incomplete snapshot still has counts as lost when an older one is due | tests | `check_uncounted_cover` in `removing.py` |
| Those dates, tags and sums are the ones in the repository | tests | `check_counting`, `check_parent`, `check_deletions`, `check_shrinking` and `check_history` in `removing.py` |
| After 60 nights of 0.4, two years of nights with one disk, a file that stays unreadable, wrong clocks, lost folders and a full disk cost none of the last 30 good snapshots, except between two errors of the clock | tests | all of `years.py` |
| If a folder listing can't be read, `--keep-last` removes nothing | tests | `check_unreadable` in `removing.py` |
| A snapshot whose host or paths are not UTF-8 goes only if it is named, since its group is not sure | proof, tests | `unclear-ones-stay`; `check_unclear_names` in `strange.py` |
| If an id is unknown or a snapshot can't be read, none goes | tests | `check_forget` in `removing.py` |
| If the starting checks pass and writers follow the [disk model](architecture.md#how-a-prune-ends-well-or-tells), `prune` preserves each piece that a snapshot needs | proof, and tests for `store` | `gone-had-nothing-needed`, `snapshots_stay_whole`; `check_random` in `pruning.py` |
| `prune` removes no snapshot | proof, and tests for `store` | `snapshots_stay`; `check_kills` in `stopping.py` |
| If `prune` can't read all that decides, or index files contradict each other, it removes nothing, and names the file | tests | `check_refusals` in `pruning.py`, `check_index_files` in `strange.py` |
| A pack that no index file names goes only if nothing in it is needed. If it can't be read, it stays, and the rest goes on | proof of the choice, tests | `unnamed_packs`; `check_unlisted_copies` and `check_stray_files` in `strange.py` |
| If two listings of `snapshots` differ in any name before a removal, `prune` and `forget` refuse it | proof for the comparison of snapshot ids, tests for the other names, reads and refusal | `same_snapshots` and `inventory` in `steps/src/inventory.rt`, `check_listings` and `check_substitution` in `pruning.py` |
| A copied snapshot, and one without a parent beside an older one of its group, is no check for gaps | proof of the decision on what `store` hands over, tests for choosing that | `compared_here`; `check_copied` and `check_origins` in `removing.py` |
| Each pack goes that has nothing needed, if its header can be read | proof for the supplied unnamed packs with a complete index list and nonempty needs, tests for the rest | `unnamed_packs`; `check_random` in `pruning.py` |
| The bytes that `prune` names as free, or as grown, are those on the disk | tests | `check_random` and `check_growth` in `pruning.py` |
| A `forget` that stops names the snapshots that went | tests | `check_stopped_forget` in `stopping.py` |
| If a pack or an index file is lost or damaged, `prune` names the command of restic that helps, and that costs nothing that could still be restored | tests | `check_ways_out` in `strange.py` |
| `--dry-run` removes no snapshots, packs or indexes. The plan can still fail, for example if the real run cannot flush the disk | tests | `check_random` in `pruning.py`, `check_keep_last` in `removing.py` |
| Nothing behind a symbolic link in the repository is removed | tests | `check_links` in `strange.py` |

**In a script**

| Promise | Held by | Where |
|---|---|---|
| 0 allows warnings, including unfinished snapshot files and a group held back in full. With 1 the command did what it could and lines with `affected:`, `fault:`, `missing:`, `incomplete:` or `kept:` say what is wrong | tests | `damaged.py`, `check_changing_files` in `interrupted.py`, `try_damaged` in `damage.py`, `check_stray_files` in `strange.py` |
| The command asks Linux to disable core dumps before reading credentials. If refused it warns and continues | test of process memory permissions and source inspection of the warning | `check_shield` in `terminal.py` |
| 2: the command stopped. Standard error says why. Earlier changes may remain. Also for a failed report if the repository did not change | tests | `check_refusals` in `pruning.py`, `check_closed_output` in `trouble.py` |
| 4: a repository change succeeded but the report could not be written | tests | `check_reports` in `removing.py` |
| 10, 11 and 12: no repository, locked, wrong password, as for restic | tests | `check_password_sources` in `repositories.py`, `check_locks_after_restart` in `strange.py`, `check_refusals` in `backups.py` |

The [nightly script](nightly.md) continues after 1 and returns the highest step status if
all three steps finish with 0 or 1. A higher status stops the job at that step. A failure
to save or deliver the final report gives 2 even if all three commands succeeded. The last
report and its problem list are replaced separately. A cut can leave the list one run behind.
See `tests/nightly.py`.

## The deletion step

**Proof.** From a sound start under the disk rules, any step that does not
forget a reported, still owed snapshot leaves it owed and durable with a
durable index entry and pack for every piece it needs.
See `kept_after_step` in `steps/lemmas/Model/Promise.antt`.

The model assumes fixed contents for each name, correct dependencies, flushes
and lock discipline. It allows any order of unsynced name changes at a cut.
It cannot tell whether the user wanted a deletion, whether the system calls
follow these rules or whether media still return those bytes. The expiry
decision has separate proofs above. The scan, status and restored bytes on
disk are tested. A scan cannot protect against damage after the read.

## From forget to prune

**Proof in the [disk model](architecture.md#how-a-prune-ends-well-or-tells).** Start with a snapshot whose
name is durable. If every request protects it and the checks before `prune` succeed, it stays durable,
with a durable index entry and pack for every tree and file piece it needs. This includes stopping
between two removals, a power cut and other programs following the same rules. A pack plan at any
step of this prune spares *every* copy of a needed piece in the pack descriptions it receives,
even one missing from the index.

No request may name that snapshot for explicit removal. Each time it comes up for expiry, at least
one reason must keep it. It has too few later replacements, fails a file or byte loss check, needs
review, has a tag hold, has an unclear host or path, or lies in the future. The proof uses the dates,
groups, counts, loss estimates and flags supplied by the program. It cannot decide that a file lost
with an expired snapshot should have stayed.

See the [statement](../steps/specs/LastCopy.antt) and [proof](../steps/lemmas/LastCopy.antt).
The two lists together must cover every visible snapshot. The [checked code](../steps/src/inventory.rt)
requires the same ids in order in both lists and in the named reads. It passes every answer to the walk.
The walk's guarantee applies when it succeeds. If both lists miss the same file, the comparison
cannot detect the omission. A writer that ignores the lock can add a file after the last check.

**Tested on disk.** The program must pair each name with the right read, supply all indexes and accurate
pack descriptions, follow the lock and flush rules and carry out only approved removals. The model assumes
fixed contents for each name and no conflicting tree texts with the same hash. A header can describe damaged
data. Run `check --read-data` to read the bytes. See `check_last_copy` and `check_only_good_copy` in
`tests/pruning.py`.

## Together

| Promise | Held by | Where |
|---|---|---|
| Under the [disk model](architecture.md#how-a-prune-ends-well-or-tells), interrupting a prune of an intact repository preserves the listed snapshots, including across a power cut | proof, and tests for `store` | `snapshots_stay_whole`, `snapshots_stay_whole_between`; `check_kills` and `check_power_cuts` in `stopping.py` |
| After an interrupted removal, `prune` can clean up what the remaining snapshots no longer need | tests | `check_kills` in `stopping.py` |
| After a restart or power cut too, for an old lock that the program can identify as stale on this machine | tests | `check_power_cuts` in `stopping.py`, `check_locks_after_restart` in `strange.py` |
| After a killed `backup`, the next `backup` can run. An unfinished snapshot can block cleanup | tests | `check_kills_at_each_step` in `interrupted.py`, `check_left_snapshots` in `strange.py` |
| Ctrl+C or a termination soon ends `backup`, `prune` and `forget`, and gives the lock back | tests | `check_signals` in `strange.py` and in `interrupted.py` |
| A backup beside a `prune`, also by restic or rattlic 0.3.0: one refuses, or both end well | proof of the rule, tests | `snapshots_stay_whole`; `check_others` in `stopping.py` |
| Concurrent backups of distinct paths can both finish with their files intact. Overlapping runs of the same group may miss each other in the gap comparison | tests | `check_together` in `interrupted.py` |
| A running `backup` or `prune` renews its lock while the disk responds and the renewal thread can run | tests, with a shorter time | all of `renewal.py` |
| If a lock check detects a lost lock, `backup` stops before writing its snapshot and `prune` stops before further removals. A loss after the check may go unnoticed | tests | `check_ignored_lock` in `stopping.py`, all of `renewal.py` |
| If two programs find the same dead lock, both go on | tests | `check_lock_that_two_remove` in `strange.py` |
| A reader that encounters a missing piece during removal reports trouble. An id absent from every listing can go unnoticed | tests | `check_readers` in `stopping.py`, `check_prune` in `trouble.py` |
| After each of restic's commands that write, both programs go on, also with our `forget` and `prune` | tests | `check_commands` in `commands.py` |

## What we rely on

- **Rattle's checker and compiler.** If they are wrong, the proofs may be.
- **SHA-256.** Two texts with one hash would be taken for the same.
- **The source file system.** We rely on directory reads giving all the names, `stat` reporting the right file and times,
  and reads returning that file's bytes. A live walk sees no single instant. A replacement before open can be saved in
  place of the earlier file. A move into a folder already read can escape the walk.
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
  itself or had a recorded device with no matching device recorded for its parent. Below a requested folder, a bind mount with the same device recorded for both
  can go unnoticed. Since `/` has no recorded device, a folder just below it that you emptied on purpose can also cause a mark, so check
  all the gaps before using the printed `--accept-missing` command. A file that is deleted before its folder is read looks like any
  deleted file. With an unmarked snapshot in the comparison, a file known to be absent from all those
  compared marks nothing. Until then an unreadable entry itself can mark the backup.
- **That old snapshots go while the last one is incomplete or by rattlic 0.4 or older.** Ignore future dates for this rule.
  Lowering N cannot lift the hold. If you need the space, use `list` and `find` to check each candidate before removing it by id.
  Different snapshots can hold the last copies of different files. If two users save the same paths on
  one host, run both jobs as a user who can read everything.
- **That `kept:` only comes when it matters.** If most of a backup was one large file that you made much smaller, the old snapshot stays too.
- **That a copy of the repository is whole.** If all files in `snapshots` are missing but the folder is there, it looks like a repository from which
  all was removed. Compare the ids with those of the original before you run `prune` on a copy.
- **That `check` alone finds changed bytes.** Only `--read-data` does.
- **One moment for all files.** Stop programs that write, or export a database first.
- **A target that others can write to.** `restore` follows no link that somebody puts in place of a folder. But another program can still move a
  folder or write into it. Restore into a place that only you can write to.
- **Snapshots that the disk or network share leaves out of every listing.** `prune` and `forget --keep-last` stop if the two sets of snapshot ids differ. If a
  snapshot is missing in the same way each time, `prune` can remove what only it needs.
- **Devices, pipes, sockets or privileged attributes** after `restore`. File capabilities,
  setuid and setgid on files are never installed. Skipping them now means status 1.
- **Original hole boundaries, access times or change times.** The tree stores file content
  without a hole map. Backup uses the modification time for access time. Linux sets change time.
- **That numeric owners mean the same accounts on another machine.** The new outer folder belongs to the user doing the restore.
- **A good copy of the repository made while a command writes.** Copy when nothing runs.
- **That a tag keeps a snapshot forever.** Even an incomplete one can go after enough later backups that count and stay, if the other checks pass. Other tags only hold a snapshot on runs of `forget --keep-last` that name them with `--keep-tag`.
- **`prune` on a full disk.** It needs room for its lock, and up to some megabytes for index files. Free some first.
- **That packs on a bind mount are only yours.** A symbolic link in the repository is refused, but a mount can't be told from a folder.
- **A message if there is far too little memory.** With a 220 MB address limit and one extra 300 MB index file,
  `check` reports the failed read and exits with 1. Policy removal and pruning refuse with 2.
  In the same test, `backup` saves a snapshot and `restore` finishes its target. Both report a fault and return 1.
  See `memory` in `tests/retention.py`. Smaller limits can prevent even `--version` from starting.
  Even when the index fits, there may be too little memory to process it. A signal can then end the command
  without a message. On a repository with 60,000 pieces under the same limit, we saw `check`, `backup` and
  `forget` stop this way. With a lower limit we saw it with `prune` and `restore` too. A write can leave a
  lock or new packs. Check the [lock](commands.md#backup) before trying again with more memory.
  Running on one CPU reduced the memory needed in this test. It gives no guarantee.
- **Repairs.** Use restic.
