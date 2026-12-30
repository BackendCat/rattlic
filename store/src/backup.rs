//! Making a backup.

use crate::check::merged;
use crate::error::{Error, hex};
use crate::folder::{Packs, Repository, names};
use crate::history::{History, Mark, incomplete};
use crate::links::is_folder;
use crate::lock::{Ended, Sharing};
use crate::maker::now;
use crate::open_folder::OpenFolder;
use crate::packer::Packer;
use crate::requests::{names_from_top, requests};
use crate::source::{Saved, Source};
use crate::texts::{self, Maker};
use crate::work::in_parallel;
use chunking::Cutter;
use repository::{Id, Pack};
use std::collections::BTreeSet;
use std::mem::take;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use steps::{Taken, is_later};

/// A snapshot that is on the disk with all that it needs.
pub struct Backup {
    pub id: String,
    pub saved: Saved,
    /// A snapshot already there whose time is at least this backup's start.
    pub clock: Option<String>,
    /// There was no snapshot, though the index lists packs. Older ones may be lost, and `prune` would remove their files.
    pub lost_history: bool,
    pub mark: Option<Mark>,
    /// How many bytes the repository grew by, without index files.
    pub added: u64,
    /// Files of the repository that can't be read. Nothing in this snapshot relies on them.
    pub faults: Vec<Error>,
    /// Why the times in the snapshot are in UTC, if the time zone can't be read.
    pub zone_fault: Option<Error>,
}

impl Backup {
    /// The CLI returns 1 for a completed backup with any of these problems.
    pub fn has_problem(&self) -> bool {
        steps::saved::has_problem(&self.saved.missing, self.mark.is_some(), self.clock.is_some(), !self.faults.is_empty())
    }
}

impl Repository {
    /// Saves these files and folders, and writes the lock again after each `renewal`, which should be `LOCK_RENEWAL_SECONDS`. No other
    /// thread may run yet, since the signals that end a program are taken from here on. Every few seconds, `progress` gets the
    /// number of files that were read so far, and that of the bytes.
    pub fn backup(&self, paths: &[PathBuf], accept_missing: Option<&str>, renewal: Duration, progress: impl Fn(usize, u64) + Sync) -> Result<Backup, Error> {
        let requests = requests(paths)?;
        let from_top = names_from_top(&requests)?;
        let repository = self.folders()?;
        for place in requests.keys() {
            let (folder, open) = if is_folder(place)? {
                (place.as_path(), OpenFolder::at(place))
            } else {
                let above = place.parent().unwrap_or(place);
                (above, OpenFolder::on_the_way(above))
            };
            let open = open.map_err(|error| Error::File(folder.to_path_buf(), error))?;
            if open.lies_in(|above| repository.contains(&above)).map_err(|error| Error::File(folder.to_path_buf(), error))? {
                return Err(Error::InsideRepository(place.clone()));
            }
        }
        let polynomial = self.polynomial()?;
        let maker = Maker::here().map_err(Error::NoMachine)?;

        let ended = self.under_lock(Sharing::Shared, &maker, renewal, progress, |lock, watch| {
            self.prepare_history()?;

            // Take the time after listing. Another backup may finish before this one does.
            // Expiry can trust this comparison for many nights. A shared lock permits
            // another backup to add a snapshot, but none of the earlier ids can go.
            let before = names(&self.folder.join("snapshots"))?;
            let mut snapshots = self.snapshots();
            if before.ids.iter().any(|id| snapshots.ids.binary_search(&hex(id)).is_err()) {
                // A failed directory read also gives an empty list. Keep the disk's reason.
                return Err(snapshots.faults.into_iter().next().unwrap_or(Error::UnsureSnapshots));
            }
            let started = now();
            let written = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned().into_bytes();
            let named: Vec<_> = requests.keys().map(|place| written(place.as_os_str().as_bytes())).collect();
            let mut paths = named.clone();
            paths.sort();
            // It gets its id when it is written.
            let this = Taken { id: Id::default(), time: started, parent: None, marked: false, host: written(&maker.hostname), paths };
            let mut faults = take(&mut snapshots.faults);
            let history = History::new(&snapshots, &this, accept_missing, &mut faults);
            let parent = history.last.map(|last| last.id.as_str());
            let clock = history.last.filter(|last| !is_later(&started, &last.snapshot.time)).map(|last| last.id.clone());

            let packs = self.usable_packs(&mut faults);
            let lost_history = before.ids.is_empty() && !packs.is_empty();
            self.sync_found()?;
            let packer = Packer::new(self, watch, &packs);
            let source = Source::new(&packer, watch, Cutter::new(&polynomial), &maker.zone, repository, &requests);
            let top = source.top(&from_top)?;
            let mut saved = source.finish();
            let (mut steps, added) = packer.finish()?;

            if !steps.may_write_snapshot() {
                return Err(Error::Unreadable("a piece that this backup needs"));
            }
            let mark = self.compare(history, &requests, &mut saved, &packs, &mut faults);
            saved.report_recovery_folders();
            saved.check_folders();
            watch.go_on()?;
            lock.expect_held()?;
            let text = texts::snapshot(&started, &top, &named, &maker, parent, mark.is_some());
            let matches = |snapshot: repository::Snapshot| {
                snapshot.time == started && snapshot.has_judged
                    && snapshot.parent.map(|id| hex(&id)).as_deref() == parent && incomplete(&snapshot) == mark.is_some()
            };
            if !steps::saved::checked_snapshot(&text, &top, &named).is_some_and(matches) {
                return Err(Error::Unreadable("the snapshot"));
            }
            let id = self.save_sealed("snapshots", &text).map_err(|error| Error::UnsureSnapshot(Box::new(error)))?;
            steps.snapshot_is_written();
            steps.snapshot_is_safe();
            if !steps.may_report() {
                return Err(Error::Unreadable("the snapshot"));
            }
            Ok((hex(&id), saved, clock, lost_history, mark, added, faults))
        })?;
        let Ended { done, reason, released } = ended;
        match (done, reason, released) {
            // A signal that came when the snapshot was there already changes nothing.
            (Ok((id, saved, clock, lost_history, mark, added, faults)), None | Some(Error::Interrupted), Ok(())) => {
                Ok(Backup { id, saved, clock, lost_history, mark, added, faults, zone_fault: maker.zone_fault })
            }
            (Ok(_), _, Err(error)) | (Ok(_), Some(error), Ok(())) => Err(Error::UnsureSnapshot(Box::new(error))),
            (Err(error @ Error::UnsureSnapshot(_)), _, _) => Err(error),
            (Err(error), reason, _) => Err(Error::NoSnapshot(Box::new(reason.unwrap_or(error)))),
        }
    }

    /// The packs that the index files list, if their own headers can be read and give the same blobs and size. What lies in them is
    /// not read. A blob in any other pack is stored again.
    fn usable_packs(&self, faults: &mut Vec<Error>) -> Vec<Pack> {
        let packs = merged(self.readable_packs(faults));
        let checked = in_parallel(&packs, || Packs::new(self), |reader, pack| reader.check_header(pack));
        let mut usable = Vec::new();
        for (pack, checked) in packs.into_iter().zip(checked) {
            match checked {
                Ok(()) => usable.push(pack),
                Err(fault) => faults.push(fault),
            }
        }
        usable
    }
}
