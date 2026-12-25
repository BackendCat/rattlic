//! Links in a repository, which may lead to files that another repository needs too.

use crate::error::Error;
use crate::folder::Repository;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Whether this is a folder, also behind a link. Nothing at all is none, but an error is no answer.
pub(crate) fn is_folder(path: &Path) -> Result<bool, Error> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::File(path.to_path_buf(), error)),
    }
}

/// The paths of all that lies in this folder.
pub(crate) fn paths_in(folder: &Path) -> Result<Vec<PathBuf>, Error> {
    let read = || -> io::Result<Vec<_>> { fs::read_dir(folder)?.map(|entry| Ok(entry?.path())).collect() };
    read().map_err(|error| Error::File(folder.to_path_buf(), error))
}

impl Repository {
    /// Fails if there is a symbolic link below the repository's folder, down to its packs. The folder itself may be behind one.
    pub(crate) fn refuse_links(&self) -> Result<(), Error> {
        let data = self.folder.join("data");
        let mut folders = vec![self.folder.clone()];
        while let Some(folder) = folders.pop() {
            for path in paths_in(&folder)? {
                let metadata = match path.symlink_metadata() {
                    Ok(metadata) => metadata,
                    // Another program's lock may go at any moment.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(Error::File(path, error)),
                };
                if metadata.is_symlink() {
                    return Err(Error::LinkInside(path));
                }
                if metadata.is_dir() && (folder == self.folder || folder == data) {
                    folders.push(path);
                }
            }
        }
        Ok(())
    }
}
