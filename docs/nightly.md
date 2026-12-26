# Back up your home each night

Use [nightly.sh](nightly.sh) with **rattlic 0.5** on Linux. Never use
this script with 0.4. It can remove your last good copy. Keep another
copy of anything irreplaceable. A single disk can fail.

## Set up once

1. Put `rattlic` on your command path. Mount the backup disk, here at
   `/mnt/backup`. Choose a new folder on it. Keep the disk outside the
   folders you save.
2. Put the password on one line in a file only you can read, outside
   the backup. Keep it somewhere else too. You need it after a loss.
3. As the user who owns the files, run these commands. Replace the
   paths with yours. Skip `init` for an existing repository.

       export RESTIC_PASSWORD_FILE=/path/to/private-file
       rattlic init /mnt/backup/copies
       rattlic backup /mnt/backup/copies "$HOME"
       rattlic forget --dry-run --keep-last 30 /mnt/backup/copies
       rattlic prune --dry-run /mnt/backup/copies

Check what would go. Try a restore below before you automate removal.

## Each night

Close programs that write your files. Export databases first. Have
your scheduler run these lines, keep the output and alert you on
**any nonzero status** or a missed run.

    export RESTIC_PASSWORD_FILE=/path/to/private-file
    /path/to/nightly.sh /mnt/backup/copies "$HOME"

Add another folder after `"$HOME"` to save both. Each computer and
set of folders keeps its own last 30. The old set keeps its copies.
This job checks all stored data before removing anything. Allow time
for that. Keep other jobs off the disk while it runs. After a failed
manual restic backup, stop the job and check what was missed.

- **Status 1** means read the log. A changing file may be a mix.
  Cleanup still runs after a partial backup. A failed check stops it.
  Read every `missing:` line. Reconnect a missing disk or fix access
  and run again. A gap can hold up removal until you fix it. Only
  after rescuing what you need, use the suggested `--accept-missing ID`
  command if you mean to let those older copies go. Check the clock
  if dates look wrong. Choose by id when restoring.
- **`kept:`** means a large loss may be about to become permanent.
  Stop and check. The safeguard looks for at least half the files
  or half the bytes gone. Smaller deletions can expire silently.
  Only remove a snapshot by id if you know you no longer need it.
- **Other failures** stop the job. Check the mount, clock and free
  space. On a full disk move unrelated files off first. Never delete
  files inside the repository. Shared packs can keep old data even
  after cleanup. Check free space regularly.

## Get a file back

Stop the job. Set the password file as above. Pick an id that had
the file. Restore into a new folder on a sound disk.

    rattlic find /mnt/backup/copies 'part of the name'
    rattlic restore /mnt/backup/copies ID /path/to/new-folder

Open the files. Even a successful restore can only return what was
saved that night. Try an earlier id if necessary.
