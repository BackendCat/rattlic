# How it is built

What a user may rely on is in [the promises](guarantees.md). This page says how they are kept.

        password                 the repository's folder                      the target's folder
           |                (what writes and removes: see below)                      ^
           v                               |                                           |
    +------------------------------------------------------------------------------------------------+
    |  programs/rattlic            arguments, password, texts, exit status                           |
    |  store                       all system calls, threads, order of work                 TESTED   |
    +------------------------------------------------------------------------------------------------+
           | encrypted bytes          ^ texts and pieces             | "open the      ^ next tree,
           v                          | that have their name         |  pack here"    | faults, plan
    +----------------------------------------------+   +---------------------------------------------+
    |  unpacking       open_blob          PROVED   |   |  repository    check, find, search, PROVED  |
    |                                              |   |                plan                         |
    |                  open_file          TESTED   |   |                index, times, links  TESTED  |
    +----------------------------------------------+   +---------------------------------------------+
           |                          |                    |            |              |
           v                          v                    v            v              v
    +----------------+   +--------------------+   +------------+   +----------+   +--------------------+
    |  third_party/  |   |  sealing/          |   |  json      |   | encoding |   |  hashing/cost      |
    |  zstd_decoder  |   |  aes, poly1305     |   |            |   | hex,     |   |  sha256, kdf       |
    |  PROVED: no    |   |  PROVED            |   |  PROVED    |   | Base64   |   |  PROVED            |
    |  overflow      |   |                    |   |            |   | PROVED   |   |                    |
    +----------------+   +--------------------+   +------------+   +----------+   +--------------------+

`hashing/cost` checks the scrypt parameters before a key is derived. The table and blocks must fit in 1 GiB.
`sha256` and `kdf` come from [passhash](https://github.com/BackendCat/passhash).

Two more crates serve what changes a repository, and use the standard library, `steps` also `repository`: `chunking` cuts
files into pieces, and `steps` knows which file may be written or removed next. Both are PROVED, as far as "How a backup ends
well or tells" and "How a prune ends well or tells" say.

TESTED inside a proved crate means that these functions compute, keep their arithmetic in range, and promise nothing of
their result. In `repository` those are `read_index`, the reading of escaped names (`unquoted`), of times and of the
targets of links. "How far the promises go", below, says what holds of the others.

One rule shapes this: what decides does no input or output, and what does input or output decides as little as
possible. Rattle can prove things about functions from values to values. About a disk it can only say which call was
made and what it answered. So `store` fetches bytes and `repository` says what they mean.

## The way of a piece of a file

1. `store` reads the snapshot and the index files. Each has the SHA-256 of its bytes as its name, and that is compared
   first. For a restore it also reads the headers of the packs that no index file names.
2. `repository` puts the index in order. For a name, it gives the places: pack, offset and length. If two places give
   a piece two lengths, `store` opens them, and the one whose bytes have the name decides.
3. `store` reads those bytes. `unpacking` checks the authenticator, decrypts, unpacks, compares the length, hashes,
   and gives a `Named`.
4. A `Named` is bytes together with their hash. It can be made in one way only, by comparing the two, and everything
   behind this step can rely on it.
5. `store` writes it to the place in the file that `plan` gave.

A `Named` lives as long as one reading. Folder listings are read, and so hashed, more than once: a restore needs them
to measure and again to make the folders, and a deep check meets them in their pack, by their place in the index, and
on the way from the snapshot. So one damaged pack can give several faults. Each is a report of one reading, not a
count of what is lost.

What `aes`, `poly1305`, `zstd_decoder` and the index do before step 4 can only be wrong in one harmless way: the hash
does not fit, and a fault is told, or the program stops. That is why it is enough to prove of the decoder that its
arithmetic stays in range and that it only computes, and not that its bytes are right. For snapshot and index files
the hash is that of the encrypted bytes. There the decoder's bytes count, and only tests stand behind them. An index
entry that nothing needs can be read wrongly without a word.

## How far the promises go

**`check`** (`repository/src/check.rt`) owns the whole loop: from the snapshots' trees to the trees below them, each
tree once. It gets its bytes through the trait `Store`, which may answer anything, also something else each time. If
it ends with an empty list of faults, then there is a list of tree ids that has the root of each snapshot that was
given, and for each of them

- a text with that hash, which is a folder listing in the sense of `WritesTree`: each of its entries was read,
- the trees of all folders in it are in the list too,
- each piece of each file has a place in the given index, and
- if a list of `Seen` was given, its id is among them. A `Seen` can only be made from bytes that had the hash.

That is `IsComplete` in `repository/specs/Lib.antt`. It does not say that these bytes are on a disk, now or later, nor
how many snapshots there are. `store/src/check.rs` makes the inputs: it lists the snapshots, reads the index files,
and with `--read-data` reads all packs, one for each thread, and keeps a `Seen` of each piece. That a file's size fits
its pieces is checked too, and it is proved only that this check takes no other fault away.

**Two readings** (`restored-is-stored` in `repository/lemmas/Restored.antt`) are two ways to follow one root tree id.
They have the same folders in the same order, with the same bytes in the regular files, or two of the hashed texts
differ and have one SHA-256. That holds where each entry of these folders could be read. Links and special files are one thing there. Names, rights, times, sizes and the targets
of links are not in the statement, nor is the folder that was once backed up.

**`read_tree`** (`repository/src/tree.rt`) goes on behind an entry that it can't read. `ReadsTree` says that each entry is
one of the nodes or one of the odd ones, both in their order, so none is dropped without a word. `restore` lists the
odd ones as missing, and `check` has a fault for them. Which name and number an odd one is given is only tested.

**`find`** (`repository/src/find.rt`) gives an entry only if `IsAtPath` holds: the first name is in a listing with the
hash of the snapshot's tree, the next one in a listing with the hash that this entry has, and so on. It refuses a name
that is in a listing twice, or that an odd entry has, and that is only tested.

**`Search::next`** (`repository/src/search.rt`), behind the command `find`, gives entries together with the names that
lead to them and the number of a snapshot. `HasAtPath` says that `IsAtPath` holds for these names from the tree of that
snapshot. That no entry is missed, that no other snapshot with the same version is newer, how many others have it, how
many files a folder has, and that a name fits are only tested, against folders whose content the tests noted when restic
saved them.

**`open_blob`** (`unpacking/src/lib.rt`) gives bytes only if they have the hash, and the length if one was given. It
does not say that it succeeds for every sound input, or that it ends. `open_file`, for index and snapshot files,
promises neither.

**Names** that `read_tree` lets through are not empty, not `.` or `..`, and have no `/` and no zero byte. That is a
statement about texts. Where a link leads, what is mounted where, and what other programs rename is outside of it.

**The formats** are the parts that restic uses: hexadecimal in small letters, Base64 with padding and without line
breaks, and JSON up to a depth of 64 and without halves of surrogate pairs, of which each text has one reading only
(`json/lemmas/OneReading.antt`). A name that is there twice, or that differs from a known one only in capitals, is
refused by `repository/src/fields.rt`, since other readers choose differently there.

## How `restore` ends well or tells

1. It walks over each distinct tree once and adds up entries and bytes. A tree that is used a thousand times is read
   once and counted a thousand times, so a forged repository is seen through at once. The sum is compared with what
   the target's file system has free. It is an estimate, since each file system has its own needs. A tree that can't
   be read then, and can be read later, is measured before it is unpacked.
2. It opens the parent and makes `TARGET.incomplete` in it. Below that, every lookup gives one name to an open
   folder. As in backup, `OpenFolder::folder` refuses to follow a link. Whole paths are built for messages only.
3. It makes folders and empty files. Each file starts under a free `.damaged` name outside the saved list.
   Each entry remembers its name and the number of its parent. Only a few folders stay open, whatever the depth.
   The others are opened again by name, from an open ancestor or the root of the restore. Threads fill the files,
   checking the device and inode and refusing a file with another hard link. A lost piece leaves zeros and is noted.
   The last writer sets the size, permissions and time. After `syncfs`, the caller checks the file and range of each
   answer against the work it gave out. A whole file gets its name by a rename that refuses replacement or, where
   that is unavailable, by making a hard link and removing the first name. A full disk ends the restore.
4. Only now it makes the links. The time of a link is set on the link itself.
5. Times and permissions of folders come last, from the inside out, since making something in a folder changes its
   time. They are read back, because some file systems keep another time and report no error. If a folder is gone by
   then, or a link is in its place, the restore ends and `TARGET` does not appear.
6. `syncfs` waits until all is on the disk, and tells of any write that failed. Then the folder gets its name, in a
   call that fails if something has that name by now.

Between the last look at `TARGET.incomplete` and that call, someone who may write to the folder around it can still
exchange it. The program looks again afterwards, and says so.

## How a backup ends well or tells

1. It takes a shared lock: a file in `locks/`, which restic knows, and Linux's `flock` on the repository's folder, which ends
   with the process. If a lock that excludes others is there, it refuses. A thread writes the lock file again every five
   minutes, since restic takes one that is 30 minutes old for left behind. Where the lock is needed, it is looked at, and first
   written again if its last time is 25 minutes ago, by a clock that also runs while the machine sleeps.
   A lock of rattlic's is dead if its process has ended on this machine, or if the machine started anew since and the lock is 30 minutes old.
2. It reads all index files, and the header at the end of each pack that they name. If that can't be read, or doesn't agree
   with the index file and the pack's size, what is in the pack counts as not saved. What lies in the other packs is
   trusted. Then it syncs these files, their folders and the folders above them in the repository, since whoever made them
   may not have done it: a backup that was killed, or `cp`.
3. `chunking` cuts each file where restic cuts it. A piece that is in no index file goes into a pack. `store` encrypts it,
   opens it again, and compares. A pack is closed at 16 MiB or 50,000 pieces, and an index file is written for each 64 packs or
   50,000 pieces, so that a backup that is killed need not start again. A folder's listing is read again by the reader that a restore uses.
4. Each file of the repository is first written under a name that restic passes over, then synced, then renamed in a call that
   fails if the name is taken (on a mount without such a call, after a look), and then its folder is synced, and before that the folder above, also if another run made
   the folder. Packs come first, then the index files that name them, then the snapshot.
5. `steps` is told of each of these, and is asked before the snapshot is written and before "complete" is printed.
6. The lock file is removed. If it was gone already, a `prune` may have run, and the backup is not reported as made.

**`steps`** (`steps/src/lib.rt`) has the order as a theorem, `backup_steps_allowed` in `steps/lemmas/Order.antt`, over any
sequence of calls: an index file that this run writes lists only packs that were synced before, and a snapshot is allowed only
if each piece that `steps` was asked for (`need`) is in an index file that was synced before. `sync_before_report` says that "complete" is allowed only after such
a snapshot was synced. Both speak of what `store` tells. Of index files that were there before, nothing is proved but that they list the piece. That
their packs were synced, that `store` asks for every piece that the snapshot has, and that it tells the truth are tested: the program is killed at each
call that writes, each of these calls is made to fail, and the calls of one run are replayed up to each point, with all
that was not synced lost. The files and folders that the run found count as not synced when it starts.

What was asked for is looked at once at the start, and again when all is read: each `PATH` must have been saved, as the same
file or folder that it was, or it is named. The program does not keep them open for that, since a shell's `*` may stand for
more files than a program may open.

**Comparing backups.** `store/src/history.rs` selects the [earlier snapshots](commands.md#incomplete-snapshots)
and checks missing entries and empty directories, newest snapshot first. It looks up each distinct root tree
only once per path convention. A known gap takes precedence over an uncertain answer. The snapshot reader
uses the prefix `rattlic ` (including the space) in `program_version` to recognize writers that check gaps.
Older releases wrote just `rattlic`. An incomplete
snapshot has the word `incomplete` after the version too, since `restic tag` rewrites the tags and keeps the version. The proofs of `accepts` and `needs_mark` cover individual answers.
Tests cover which answers are requested, the approval date and the tag written to disk.

**`chunking`** (`chunks_join` in `chunking/lemmas/Joined.antt`): the pieces of a file, one after the other, are the bytes that
were read. Where each of them ends is proved too (`IsFirstPiece` in `chunking/specs/Lib.antt`): at the first place, from
512 KiB on, where the fingerprint has its 20 low bits zero, or at 8 MiB, or at the end of the file. The fingerprint at a
place is the rest of the last 64 bytes, taken as a polynomial, after the division by the repository's own. That this is what
restic does is not proved. One can compare the definition with restic's code by eye, and the tests compare the pieces: lengths
from restic itself, and backups by both programs that read the same files anew.

**The JSON writer** (`decode_encode` in `json/lemmas/WriteRead.antt`): what it writes is read back as the same value. Which
values a backup writes, so which name, time or right, is tested against restic's restore.

## How a prune ends well or tells

`forget` removes snapshots, and `prune` what no snapshot needs. The order of `prune` is what keeps the others whole:

1. It refuses a repository with a symbolic link in it. Then it takes a lock that excludes all others: the file that restic knows, and
   `flock`. Before each removal it looks whether the lock is still there.
2. It syncs the whole repository. Else a power cut could bring back a snapshot that another program has removed, after its
   packs went.
3. Only now it lists the snapshots and index files, and reads all of them, all folder listings that the snapshots need, and the
   headers of all packs. If anything is missing, damaged or unknown, or an index file and a header differ, it ends. Only a pack that no index file
   names may be unreadable: it stays. The new index files of step 5 are made and checked now, before anything goes, and in a dry run too.
4. Index files that only name packs without anything needed go, their folder is synced and listed again, and then the packs go that no index
   file names and whose headers have nothing needed. This writes nothing, so it makes room.
5. For index files that name such packs and others, new ones are written, which say the same of the others. The folder is
   synced and listed, and only then the old ones go. After another sync and listing go the packs that nothing names now.
6. A program that ignores the lock may still have made a snapshot, and a network share can leave a name out of one listing. The names
   are listed twice in 3 and again before the removal batches in 4 and 5. If they differ, it stops.
   `forget` lists them twice before it chooses and again before it removes anything. The comparison of ids is proved.
   No comparison can find a name that every listing missed or a change after the final check.

**What is proved.** `steps` decides what goes. `Cleaning` in `steps/src/prune.rt` gives the lists of files to remove, and
`forget.rt` those of snapshots. A `Removal` can be made nowhere else.

- With ids, `forget` removes only named snapshots (`only-named-ones-go`). With `--keep-last` it removes only those that
  `expire` gives (`only-old-ones-go`), excluding unclear groups (`unclear-ones-stay` in `steps/lemmas/Forgotten.antt`).
  The additional hold for a group whose newest snapshot (ignoring future dates) is incomplete or by rattlic 0.4 or older
  is tested in `store`. For the other groups, `store` asks `is_old` which snapshots may go and measures what the others
  cover. `expire` checks the loss and counts only replacements that stay.
- What follows from that over a whole history is in `steps/lemmas/History.antt`. A history (`steps/specs/History.antt`) starts empty and is a
  list of saves, removals by `expire`, and removals by name, with any times in any order, since clocks go wrong. The sums are what `store`
  says: that they are right is tested.
- The [cleanup theorem](guarantees.md#from-forget-to-prune) starts before `forget`. Under its conditions
  the snapshot survives until the prune. In step 3, `inventory` in `steps/src/inventory.rt` accepts exactly when the ids
  in both lists and in the named reads agree in order. Its `walk` passes all the answers to `repository::needs` and
  gives the result to `Cleaning`. The proof derives the snapshot part of `HasRead` from this and the assumptions below.
- What each function of `Cleaning` lets go is all that was asked for and may go, each once (`exact`), and it refuses only for a reason
  that its contract names (`reasons`, `refused`). So a program that does nothing would break the contracts too. That a prune as a whole comes to its end is only tested.
- In any sequence of calls of `Cleaning`, every place that an index file gave for something needed is still given at the end, so
  all copies stay, and no pack that went had such a place (`steps/lemmas/Cleaned.antt`).
- `steps/specs/Disk.antt` and `Protocol.antt` describe a disk on which each change of a name may be lost by a power cut until
  its folder is synced, and any number of programs that take locks, add, remove, stop and start. Every run of `prune`, also one that is stopped
  among its removals, is a run of this model (`core_follows_model` and `prune_steps_allowed` in `steps/lemmas/Cleanup.antt`). It
  may start from what any program has left, if it passes the checks of step 3 (`foreign_store_is_good`). From then on, whatever backups,
  restores, prunes and power cuts follow by the rules of the model, each snapshot that is there finds all that it needs, and the prune
  took none away (`snapshots_stay_whole` and `snapshots_stay` in `steps/lemmas/Foreign.antt`). The same holds between any two of its steps, also when
  it refuses there (`snapshots_stay_whole_between`).

**What it rests on**, besides [what all promises rely on](guarantees.md#what-we-rely-on), and only tests cover:

- `store` holds the lock, syncs before it lists, compares the other names and removes only the given files.
- Each visible snapshot occurs in at least one of the two lists. Each named read belongs to its id
  (`Observed` in `steps/specs/LastCopy.antt`).
- The index files and the packs they name satisfy `IndexReads` in `steps/specs/Cleanup.antt`. This includes reading
  every index file and checking the pack headers. It does not check all the data in the packs.

`tests/stopping.py` checks this from outside. It compares the order of the system calls, kills the program at each call that
changes something, lets each of them fail, cuts the power after each, with all that was not synced kept or lost in every combination, and starts
a backup of ours and of restic's at each. After each of these the rest is checked by rattlic, and by restic in part of them.
`tests/pruning.py` compares what goes with a plain computation of what is needed, for repositories made at random.

## How `find` searches

It reads each distinct folder listing once, however many snapshots have it, and keeps the folders and the entries whose
name fits. Then it goes down from all snapshots at once, path by path, and prints what it finds on the way. At each path
it looks at each distinct listing once. So a hundred snapshots of one unchanged folder cost as much as one. All entries
that it keeps are in memory at the same time: [what that takes](commands.md#find). As with `list`, a forged repository
that unfolds into more paths than anybody can wait for keeps it busy.

**A version** of a file is its pieces, that of a link its target, and that of a folder its listing, each with the size
and the time in seconds. A listing has the names of the listings below it, so a folder is another version if anything
below it changed. Its time says less: a file that is gone changes the time of its own folder, and not of those above.
Whoever knows only the name of a folder above must see that there are two, and the number of files says which one has
more. Two entries of files that differ only in permissions, owner or a fraction of a second are one version. Versions at
one path are put together across hosts.

**Capitals and small letters.** Two names are compared after each letter was made small and then a capital. The tests
compare the result for each character with Unicode's full case folding, as Python has it. There is one difference: the
Turkish i without a dot is the same as i here, because both have the capital I. Neither rule makes an accent that is
written in one character the same as one that is written in two. A line too many costs a glance, but a file that is
there and not found might be given up.

**A name that is there twice** in a listing, which restic never writes, can't be named by a path. Such entries, and
those below such a folder, are kept apart from others and are marked. Both entries come from the same snapshots, so
their numbers are not added, and what is told is the least number.

**What can't be searched** is told for each folder, with the newest snapshot and the number of others that have it so,
and the status is 1. If nothing is found and all could be read, the status is 0, as with restic: the search was done.
`grep` ends with 1 then, but here 1 says that something is damaged.

## Where a restore goes

**Room** is estimated before anything is written, and the restore stops if there is less. That also stops a forged
repository of a few kilobytes that unfolds into more files than any disk can hold. With `--skip-space-check`, files,
folders and links are still counted. Each name has to fit on the disk. A snapshot path can be longer than
a single system call accepts.

**Rights.** If the folder around the target has a default access list, new files get it: look at the rights before you
share them. Keep the destination private. An open folder stays the same object if somebody moves it.
No check of its name can stop a writer from moving it again.

**The repository** is not written to by a restore. The target must not lie in it. That is checked by device and inode, which some
network and overlay mounts hide. If a `prune` runs at the same time, the restore says what is missing, and often,
but not always, that the repository changed.

**Threads.** Each holds one piece of a file, or one pack during `check --read-data`.

## Why the crates are cut like this

One open goal keeps a whole crate from its verdict, so a crate holds only what belongs together. `unpacking` is the
only one that uses the decoder, and `repository` can be proved, read and used without it.

`hashing` and `sealing` know nothing of each other or of restic. The one thing that restic does in its own way, a
Poly1305 whose nonce is encrypted with AES-128, is put together in `repository/src/sealed.rt`.

In `sealing/aes`, counter mode builds eight consecutive big-endian counters at a time.
The AVX2 code in `specs/Permute.antt` encrypts them in four registers. Each half of a
register holds one block. The shuffles select bytes in registers. Memory addresses and
loop counts depend only on public values. The proof covers the result, not timing.
`proofs/Machine.antt` connects the instruction sequence to FIPS 197. The portable
body of `transform` calls the original four-block cipher twice.

To compare the proved binary with the standard vectors and Python's `cryptography`,
build `//sealing/aes/tests:ctr` and run
`python3 sealing/aes/tests/counter.py bazel-bin/sealing/aes/tests/ctr`.

## Where to read the promises

| Question | Read |
|---|---|
| What does "no faults" mean? | `check` in `repository/src/check.rt`, `IsComplete` in `repository/specs/Lib.antt` |
| Is what I get what I stored? | `restored-is-stored`, at the end of `repository/lemmas/Restored.antt` |
| What does a piece's name guarantee? | `open_blob` in `unpacking/src/lib.rt`, `Named` in `repository/src/blob.rt` |
| What may a backup do, and when? | `MayList`, `MayAppear` and `MayReport` in `steps/specs/Lib.antt`, and `steps/lemmas/Order.antt` |
| Does a prune leave my snapshots whole? | `snapshots_stay_whole` in `steps/lemmas/Foreign.antt`, `Needs` and `HasRead` in `steps/specs/Cleanup.antt` |
| Which snapshots does `forget` remove? | `steps/lemmas/Forgotten.antt`, `steps/lemmas/History.antt`, `expire` in `steps/src/forget.rt` |
| When is a snapshot incomplete? | `needs_mark` in `steps/specs/Backup.antt`. What it is asked comes from `store/src/history.rs`, which is tested |
| Where does a piece end? | `IsFirstPiece` in `chunking/specs/Lib.antt`, `first_piece` in `chunking/src/cutter.rt` |
| What is JSON here? | `Writes` in `json/specs/Lib.antt`, and `one_reading` in `json/lemmas/OneReading.antt` |
| What may each function do besides computing? | `specs/Allows.antt` in each crate |
