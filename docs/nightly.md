# Back up your files each night

This is for one Linux computer, one backup disk, and rattlic 0.9 or later. **Update every writer and cleanup job before scheduling [nightly.sh](nightly.sh).**
On 0.5.0 a missing pack can cost the last whole copy during cleanup. Before scheduling the job, update each computer and back up
[each old set of paths](guarantees.md#when-an-old-backup-goes) once with the disks mounted. One disk can fail or be stolen, so keep a second
copy of what you can't replace.

**Already scheduled a copy?** Replace the file your scheduler runs with the new [nightly.sh](nightly.sh).
Updating the rattlic program alone leaves an old script in place. Put back any local changes,
especially tag holds, before the next run. Check the notes folder and its contents first.

## Set up once

1. Put `rattlic` and `nightly.sh` on your command path. Mount the backup disk, here at `/mnt/backup`.
2. Put the password on one line in a file that only you can read on the computer. This is plain text.
   A KeePass file cannot serve as `RESTIC_PASSWORD_FILE`. Keep the password [where you can get it after losing
   the computer](../README.md#make-a-backup) too.
3. Make the first backup by hand as the user who owns the files.

       export RESTIC_PASSWORD_FILE=/path/to/private-file
       rattlic init /mnt/backup/copies
       rattlic backup /mnt/backup/copies "$HOME"

4. Get a file back as shown below, before you rely on it.

## Two lines for your scheduler

Each night:

    nightly.sh "$HOME/.local/state/nightly-home" /mnt/backup/copies "$HOME"

Use a separate private notes folder for each job, under a path only you control. Run one copy at a time.
The script creates the folder if absent. If you already have one, check that you own it and set its mode to 700
with `chmod 700 "$HOME/.local/state/nightly-home"`. Use ordinary files without links for `report` and `problems`.
Keep enough room for the old report and the new one. The script uses GNU coreutils.

The job runs `backup`, `forget --keep-last 30` and `prune`. More folders
to save go to the end of the line. Adding a path starts a new group. Each run can remove snapshots from **every group** in the repository, including old groups.
**The script has no tag holds.** If you rely on a tag, add `--keep-tag NAME` before the `--` in the `forget` step in every
cleanup script before scheduling it. A trial with that option leaves no hold for the next run.
If restic writes to it, pause the jobs until you have backed up each affected group again with rattlic
and checked the report. Even a successful restic run can save an empty mount point.

**To review before removal**, schedule just `rattlic backup` and run cleanup separately.
The script prints its report after `prune` on a normal run. By then it can be too late to use
`restic recover`. The final problem list omits disappearing paths. Pause all cleanup jobs first.

    rattlic forget --dry-run --keep-last 30 /mnt/backup/copies

Read `disappearing:` and restore any files you need. The trial reserves nothing.
The list holds only until the next backup. Run the trial again after any change.
To remove just those snapshots, use the printed command with the full ids after you check them.
Keep `--keep-last` and any tag rules in that command. It checks that each id still qualifies.
Ids alone bypass the rules. Read the result before running `prune`.
If files went by mistake, try `restic recover -r /mnt/backup/copies` before pruning.
[Find the new id and path](commands.md#forget) to restore from. Keep the reports private.

Give a disk that is sometimes away its own job and notes. Run it at a different hour.
Back up a folder on that disk so its absence stops the job.

    nightly.sh "$HOME/.local/state/nightly-disk" /mnt/backup/copies "/media/NAME/DISK/files"

When the disk is away and `files` is missing, this job stops with status 2 and the home job still runs.
If you back up `/media/NAME` and the mount point itself vanishes, the files look deleted.

From 0.6, check `left out:` even after status 0. If permission is denied on a root-only
`lost+found` at the filesystem root or a change of device, rattlic can report it under `left out:`.
This applies only if you did not request it directly and it is absent from every snapshot
checked for gaps in this group. Even an earlier empty folder counts as present.
Check the folder as root for files recovered by fsck. The short problem list omits this line.

Once a week, at an hour when the other does not run:

    rattlic check --read-data /mnt/backup/copies

This reads every byte, which takes about three hours for each terabyte at 100 MB a second. From version 0.8.0 on, a night with a planned
expiry also reads all indexed packs under the exclusive lock. A fault stops the script before deletion
and prune. Earlier versions, nights without expiry and removal by ids alone can miss changed bytes. If the scan
does not fit between backups, schedule backups alone and run policy cleanup less often.

All jobs need `RESTIC_PASSWORD_FILE`. Let the scheduler tell you of **any status that is not 0**, and of a night without a run.

**Put the few files that you can't replace into a backup of their own**, with a line of its own for just their folder, so that a busy
log can't stand in their way.

## What it tells you

Read the last complete report with `cat "$HOME/.local/state/nightly-home/report"`, using the notes folder
from the scheduled command. It includes up to three problems at the end. New problems come first.
A run that stops before finishing its report leaves the earlier one in place. Check the job output for the reason.

- `missing:` something could not be saved, or changed while it was read. A log that is written at night gives this each time.
- `incomplete:` the backup found a gap or could not rule one out. Mount the disk or allow the reading again.
  Read all the gaps before using the [approval command](commands.md#incomplete-snapshots).
  It makes a new backup and can excuse matching gaps through the date of the named snapshot.
- `kept:` a file has no replacement after an unchecked backup, the snapshot is from the future,
  or at least half its files or bytes would be lost. Check the source and the clock or
  recover the files before deciding whether to remove it. [Smaller losses can go unnoticed](guarantees.md#what-can-still-be-lost).
- `none goes for`, with the paths, in the report: of the snapshots not in the future, the newest in this group is incomplete
  or by rattlic 0.4 or older. The status can be 0. Run the suggested backup on that computer and read its full report before accepting any loss.
- `fault:` check the clock and run `rattlic check --read-data /mnt/backup/copies`. If it names a damaged pack, stop the jobs.
  You need restic. Use the file name at the end of the damaged pack's path for `ID`. Use the original files for the backup.

      restic -r /mnt/backup/copies repair packs ID
      rattlic backup /mnt/backup/copies "$HOME"
      rattlic check --read-data /mnt/backup/copies

  Don't run `restic repair snapshots --forget` as restic suggests. It removes damaged data from old snapshots.
  If the last check still reports missing pieces, the originals may be gone or changed. Run
  `rattlic restore REPOSITORY ID TARGET` with an affected snapshot's id and a new folder as `TARGET`.
  It names the damaged files. If you have a second copy, back up those files from it.

With status 1 all three steps ran. A step with a higher status stops the job and keeps its status,
even if printing the reason fails. An interruption can leave a private `.nightly.*` folder with partial output.

**Status 2.** A step may have stopped, or the script could not record or deliver the report.
Check standard error. A recording error stops the job before the next step. The script replaces
`report` first and then `problems`. If the second replacement fails or the job is cut between them,
the next comparison can use an older problem list.

**Report saved, delivery failed.** Read the saved file above. All three steps ran. A snapshot may have
been added, old snapshots removed and their data pruned. Send the saved file again if needed.
Do not rerun the job to get another copy of the report.

**Status 4.** A step changed the repository but could not write its report. The script stops there and returns 4.
Fix the log destination first. Check `rattlic snapshots /mnt/backup/copies` and the standard error if available.
A backup may already be there, even an incomplete one. Do not retry automatically.
Repeated copies count separately and can push the last different snapshot out of the group.

**Backup interrupted?** If `forget` asks you to remove a temporary file, remove only the file it names,
and only while neither rattlic nor restic is using the repository.

**Disk full?** Both commands below need room for a lock. If no space is left, move other files off the disk first.
Never delete repository files to make room. If you can give up snapshots with 20 later backups that count in each group, run

    rattlic forget --keep-last 20 /mnt/backup/copies
    rattlic prune /mnt/backup/copies

Then try the nightly job again.

## Get a file back

    rattlic find /mnt/backup/copies 'part of the name'
    rattlic restore --path '/home/me/letter' /mnt/backup/copies ID /path/to/new-folder

`find` prints the ids. Take one from before the trouble, and open the file to see that it is the right one.
