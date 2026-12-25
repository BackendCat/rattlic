//! Making a backup.

use crate::check::merged;
use crate::error::{Error, hex};
use crate::folder::{Packs, Repository};
use crate::lock::{Lock, Watch};
use crate::maker::now;
use crate::open_folder::OpenFolder;
use crate::packer::Packer;
use crate::source::{Saved, Source};
use crate::texts::{self, Maker};
use crate::work::in_parallel;
use chunking::Cutter;
use repository::{Id, Pack, read_snapshot};
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::signal::{Signal, Signals};
use std::thread;

/// A snapshot that is on the disk with all that it needs.
pub struct Backup {
    pub id: String,
    pub saved: Saved,
    /// How many bytes the repository grew by, without index files.
    pub added: u64,
    /// Files of the repository that can't be read. Nothing in this snapshot relies on them.
    pub faults: Vec<Error>,
}

/// Stops the watching thread also when this one ends early.
struct Watched<'a>(&'a Watch);

impl Drop for Watched<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Repository {
    /// Saves these files and folders. No other thread may run yet, since the signals that end a program are taken from here on.
    pub fn backup(&self, paths: &[PathBuf]) -> Result<Backup, Error> {
        let places = places(paths)?;
        let repository = self.folders()?;
        for place in &places {
            let folder = if place.is_dir() { place.as_path() } else { place.parent().unwrap_or(place) };
            let open = OpenFolder::at(folder).map_err(|error| Error::File(folder.to_path_buf(), error))?;
            if open.lies_in(|above| repository.contains(&above)).map_err(|error| Error::File(folder.to_path_buf(), error))? {
                return Err(Error::InsideRepository(place.clone()));
            }
        }
        let signals = Signals::new(&[Signal::Hangup, Signal::Interrupt, Signal::Terminate]).map_err(Error::NoMachine)?;
        let polynomial = self.polynomial()?;
        let maker = Maker::here().map_err(Error::NoMachine)?;
        let lock = Lock::take(self, Maker::here().map_err(Error::NoMachine)?)?;

        let watch = Watch::new();
        let written = thread::scope(|scope| {
            let _watched = Watched(&watch);
            scope.spawn(|| watch.keep(&lock, &signals));
            let mut faults = Vec::new();
            let packs = self.usable_packs(&mut faults);
            self.sync_found(&packs)?;
            let packer = Packer::new(self, &watch, &packs);
            let source = Source::new(&packer, &watch, Cutter::new(&polynomial), repository);
            let started = now();
            let top = source.top(&names_from_top(&places))?;
            let saved = source.finish();
            let (mut steps, added) = packer.finish()?;

            watch.go_on()?;
            lock.expect_held()?;
            if !steps.may_write_snapshot() {
                return Err(Error::Unreadable("a piece that this backup needs"));
            }
            let named: Vec<Vec<u8>> = places.iter().map(|place| place.as_os_str().as_bytes().to_vec()).collect();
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
            Ok(Backup { id: hex(&id), saved, added, faults })
        });
        let released = lock.release();
        match (written, released) {
            (Ok(backup), Ok(())) => Ok(backup),
            (Ok(_), Err(error)) => Err(Error::UnsureSnapshot(Box::new(error))),
            (Err(error @ Error::UnsureSnapshot(_)), _) => Err(error),
            (Err(error), _) => Err(Error::NoSnapshot(Box::new(watch.reason().unwrap_or(error)))),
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

    /// Waits until the names of these packs and of the index files are on the disk, and those of all folders on the way. Whoever
    /// made them may have been stopped before it did so.
    fn sync_found(&self, packs: &[Pack]) -> Result<(), Error> {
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

/// The paths from `/`, in order, each once. A link among them is refused, since only the link would be saved.
fn places(paths: &[PathBuf]) -> Result<Vec<PathBuf>, Error> {
    let mut places = Vec::new();
    for path in paths {
        let has_plain_names = path.components().all(|part| part != Component::ParentDir) && !path.as_os_str().is_empty();
        if !has_plain_names {
            return Err(Error::NoPlainPath(path.clone()));
        }
        let here = env::current_dir().map_err(|error| Error::File(PathBuf::from("."), error))?;
        let place: PathBuf = here.join(path).components().collect();
        let failed = |error: io::Error| Error::File(place.clone(), error);
        if place.symlink_metadata().map_err(failed)?.is_symlink() {
            return Err(Error::IsLink(place.clone(), fs::canonicalize(&place).map_err(failed)?));
        }
        places.push(place);
    }
    places.sort();
    places.dedup();
    Ok(places)
}

/// The names that lead to each place, without places that lie in others.
fn names_from_top(places: &[PathBuf]) -> Vec<Vec<Vec<u8>>> {
    let is_inner = |place: &Path| places.iter().any(|other| place != other && place.starts_with(other));
    let names = |place: &PathBuf| place.iter().skip(1).map(|name| name.as_bytes().to_vec()).collect();
    places.iter().filter(|place| !is_inner(place)).map(names).collect()
}
