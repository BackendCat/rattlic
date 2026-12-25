//! Making a backup.

use crate::check::merged;
use crate::error::{Error, hex};
use crate::folder::{Packs, Repository};
use crate::lock::{Lock, Watch};
use crate::maker::now;
use crate::open_folder::OpenFolder;
use crate::packer::Packer;
use crate::requests::{names_from_top, requests};
use crate::source::{Saved, Source};
use crate::texts::{self, Maker};
use crate::work::in_parallel;
use chunking::Cutter;
use repository::{Id, Pack, read_snapshot};
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::signal::{Signal, Signals};
use std::thread;
use std::time::Duration;

/// A snapshot that is on the disk with all that it needs.
pub struct Backup {
    pub id: String,
    pub saved: Saved,
    /// How many bytes the repository grew by, without index files.
    pub added: u64,
    /// Files of the repository that can't be read. Nothing in this snapshot relies on them.
    pub faults: Vec<Error>,
    /// Why the times in the snapshot are in UTC, if the time zone can't be read.
    pub zone_fault: Option<Error>,
}

/// Stops the watching thread also when this one ends early.
struct Watched<'a>(&'a Watch);

impl Drop for Watched<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Repository {
    /// Saves these files and folders, and writes the lock again after each `renewal`, which should be `LOCK_RENEWAL_SECONDS`. No other
    /// thread may run yet, since the signals that end a program are taken from here on. Every few seconds, `progress` gets the
    /// number of files that were read so far, and that of the bytes.
    pub fn backup(&self, paths: &[PathBuf], renewal: Duration, progress: impl Fn(usize, u64) + Sync) -> Result<Backup, Error> {
        let requests = requests(paths)?;
        let from_top = names_from_top(&requests)?;
        let repository = self.folders()?;
        for place in requests.keys() {
            let (folder, open) = if place.is_dir() {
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
        let signals = Signals::new(&[Signal::Hangup, Signal::Interrupt, Signal::Terminate]).map_err(Error::NoMachine)?;
        let polynomial = self.polynomial()?;
        let maker = Maker::here().map_err(Error::NoMachine)?;
        let lock = Lock::take(self, &maker)?;

        let watch = Watch::new();
        let written = thread::scope(|scope| {
            let _watched = Watched(&watch);
            scope.spawn(|| watch.keep(&lock, renewal, &signals, &progress));
            let mut faults = Vec::new();
            let packs = self.usable_packs(&mut faults);
            self.sync_found(&packs)?;
            let packer = Packer::new(self, &watch, &packs);
            let source = Source::new(&packer, &watch, Cutter::new(&polynomial), &maker.zone, repository, &requests);
            let started = now();
            let top = source.top(&from_top)?;
            let saved = source.finish();
            let (mut steps, added) = packer.finish()?;

            watch.go_on()?;
            lock.expect_held()?;
            if !steps.may_write_snapshot() {
                return Err(Error::Unreadable("a piece that this backup needs"));
            }
            let named: Vec<Vec<u8>> = requests.keys().map(|place| place.as_os_str().as_bytes().to_vec()).collect();
            let text = texts::snapshot(&started, &top, &named, &maker);
            if !read_snapshot(&text).is_some_and(|snapshot| snapshot.tree == top && snapshot.time == started) {
                return Err(Error::Unreadable("the snapshot"));
            }
            let id = self.save_sealed("snapshots", &text).map_err(|error| Error::UnsureSnapshot(Box::new(error)))?;
            steps.snapshot_is_written();
            steps.snapshot_is_safe();
            if !steps.may_report() {
                return Err(Error::Unreadable("the snapshot"));
            }
            Ok((hex(&id), saved, added, faults))
        });
        let released = lock.release();
        match (written, watch.reason(), released) {
            // A signal that came when the snapshot was there already changes nothing.
            (Ok((id, saved, added, faults)), None | Some(Error::Interrupted), Ok(())) => {
                Ok(Backup { id, saved, added, faults, zone_fault: maker.zone_fault })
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

    /// Waits until these packs and the index files are on the disk, with their names and those of all folders on the way. Whoever
    /// made them may have been stopped before it did so, and `cp` never does it.
    fn sync_found(&self, packs: &[Pack]) -> Result<(), Error> {
        OpenFolder::at(&self.folder).and_then(|folder| folder.sync()).map_err(|error| Error::File(self.folder.clone(), error))?;
        // The call above does not reach the server behind a network file system, and stops at a link to another disk.
        let mut folders = BTreeSet::from([self.folder.clone(), self.folder.join("keys")]);
        for pack in packs {
            folders.extend([self.folder.join("index"), self.folder.join("data")]);
            folders.extend(self.pack_path(&pack.id).parent().map(Path::to_path_buf));
        }
        for path in folders {
            OpenFolder::at(&path).and_then(|folder| folder.sync_names()).map_err(|error| Error::File(path, error))?;
        }
        Ok(())
    }
}
