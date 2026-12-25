//! Removing files of the repository.

use crate::error::{Error, hex};
use crate::folder::Repository;
use crate::lock::{Ended, Lock, Watch};
use crate::open_folder::OpenFolder;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use steps::{Removal, Stored};

/// What is gone from the repository.
#[derive(Clone, Copy, Debug, Default)]
pub struct Removed {
    pub files: usize,
    pub bytes: u64,
}

impl Removed {
    pub(crate) fn add(&mut self, bytes: u64) {
        self.files += 1;
        self.bytes += bytes;
    }
}

impl Repository {
    /// Removes these files, and waits until the disk has forgotten their names. No other function removes a file that a snapshot could
    /// need. `removed` counts what went also if this fails.
    pub(crate) fn remove(&self, removals: &[Removal], lock: &Lock, watch: &Watch, removed: &mut Removed) -> Result<(), Error> {
        let mut folders = BTreeSet::new();
        for removal in removals {
            watch.go_on()?;
            lock.expect_held()?;
            let path = self.path_of(removal);
            removed.add(remove_file(&path)?);
            folders.extend(path.parent().map(Path::to_path_buf));
        }
        for folder in folders {
            self.sync_folder(folder)?;
        }
        Ok(())
    }

    fn path_of(&self, removal: &Removal) -> PathBuf {
        match removal.stored() {
            Stored::Snapshot => self.folder.join("snapshots").join(hex(removal.id())),
            Stored::Index => self.folder.join("index").join(hex(removal.id())),
            Stored::Pack => self.pack_path(removal.id()),
        }
    }

    pub(crate) fn sync_folder(&self, path: PathBuf) -> Result<(), Error> {
        OpenFolder::at(&path).and_then(|folder| folder.sync_names()).map_err(|error| Error::File(path, error))
    }
}

/// Gives the size that the file had.
fn remove_file(path: &Path) -> Result<u64, Error> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Ok(0) };
    let removed = path.symlink_metadata().and_then(|metadata| {
        OpenFolder::at(folder)?.remove_file(Path::new(name))?;
        Ok(metadata.len())
    });
    removed.map_err(|error| Error::File(path.to_path_buf(), error))
}

impl<T> Ended<T> {
    /// How a work ended that removed so much.
    pub(crate) fn after_removing(self, removed: Removed) -> Result<T, Error> {
        let error = match (self.done, self.reason, self.released) {
            // A signal that came when all was done changes nothing.
            (Ok(done), None | Some(Error::Interrupted), Ok(())) => return Ok(done),
            (Ok(_), _, Err(error)) | (Ok(_), Some(error), Ok(())) => error,
            (Err(error), reason, _) => reason.unwrap_or(error),
        };
        Err(Error::RemovalStopped(removed, Box::new(error)))
    }
}
