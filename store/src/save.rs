//! Writing a file into the repository so that its name stands for a whole file, also after a power cut.

use crate::error::{Error, hex};
use crate::folder::Repository;
use crate::links::{is_folder, paths_in};
use crate::open_folder::OpenFolder;
use crate::seal::{random, seal};
use repository::Id;
use sha256::sha256;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// What restic gives its files and folders, and what its group gets besides if it may read the config.
const FILE_MODE: u32 = 0o400;
const FOLDER_MODE: u32 = 0o700;
const GROUP_READS: u32 = 0o040;
const GROUP_USES: u32 = 0o070;

/// Writes it under another name, waits until it is on the disk, renames it, and waits until its name is there too. If a wait
/// fails, it is not tried again: Linux tells of a lost write only once.
pub(crate) fn save(folder: &OpenFolder, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
    let unfinished = format!("{name}-tmp-{}", hex(&random::<8>()?));
    let unfinished = Path::new(&unfinished);
    let mut file = folder.new_file(unfinished, mode)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all()).and_then(|()| folder.rename(unfinished, Path::new(name)));
    if let Err(error) = written {
        // If it stays, `check` and restic know such names.
        let _ = folder.remove_file(unfinished);
        return Err(error);
    }
    folder.sync_names()
}

impl Repository {
    /// Before the first pack, so even a stopped backup leaves a place for snapshots.
    pub(crate) fn prepare_history(&self) -> Result<(), Error> {
        let snapshots = self.folder.join("snapshots");
        let index = self.folder.join("index");
        let data = self.folder.join("data");
        let exists = is_folder(&snapshots)?;
        if exists && (is_folder(&data)? && is_folder(&index)? || !paths_in(&snapshots)?.is_empty()) {
            return Ok(());
        }
        let has_index = is_folder(&index)? && !paths_in(&index)?.is_empty();
        let mut faults = Vec::new();
        let has_pack = is_folder(&data)? && !self.unlisted_packs(&[], &mut faults).is_empty();
        if !steps::backup::may_start_history(has_index, has_pack) {
            if exists {
                return Ok(());
            }
            return Err(Error::Damaged(snapshots, "the snapshots folder is missing but indexes or packs remain. Recover the folder before backing up or pruning, or start a new repository"));
        }
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }
        for path in [data, index, snapshots] {
            self.folder_to_fill(&path).map_err(|error| Error::File(path, error))?;
        }
        Ok(())
    }

    /// Saves a file that has its hash as its name, in this folder of the repository.
    pub(crate) fn save_named(&self, folder: &str, bytes: &[u8]) -> Result<Id, Error> {
        let id = sha256(bytes);
        let path = self.folder.join(folder);
        // Never recreate a snapshots folder that went away during the walk.
        let destination = if folder == "snapshots" {
            OpenFolder::at(&path).and_then(|open| Ok((open, self.modes()?.0)))
        } else {
            self.folder_to_fill(&path)
        };
        let saved = destination.and_then(|(open, mode)| save(&open, &hex(&id), bytes, mode));
        saved.map_err(|error| Error::File(path.join(hex(&id)), error))?;
        Ok(id)
    }

    /// The same for a text that is sealed first.
    pub(crate) fn save_sealed(&self, folder: &str, text: &[u8]) -> Result<Id, Error> {
        self.save_named(folder, &seal(&self.keys, text)?)
    }

    /// Waits until all files of the repository are on the disk, with their names and those of all folders on the way. Whoever made or
    /// removed one may have been stopped before it did so, and `cp` never does it.
    pub(crate) fn sync_found(&self) -> Result<(), Error> {
        OpenFolder::at(&self.folder).and_then(|folder| folder.sync()).map_err(|error| Error::File(self.folder.clone(), error))?;
        // The call above does not reach the server behind a network file system, and stops at a link to another disk.
        let mut paths = paths_in(&self.folder)?;
        paths.extend(paths_in(&self.folder.join("data"))?);
        paths.push(self.folder.clone());
        for path in paths {
            self.go_on()?;
            if is_folder(&path)? {
                self.sync_folder(path)?;
            }
        }
        Ok(())
    }

    /// The folder and the mode of its files. A copy of a repository may lack folders that had no file.
    fn folder_to_fill(&self, path: &Path) -> io::Result<(OpenFolder, u32)> {
        let (file_mode, folder_mode) = self.modes()?;
        let above = OpenFolder::at(path.parent().unwrap_or(path))?;
        match above.make_folder(Path::new(path.file_name().unwrap_or_default()), folder_mode) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            // Also if it was there: whoever made it may have been stopped before it did this, or is about to do it.
            _ => above.sync_names()?,
        }
        Ok((OpenFolder::at(path)?, file_mode))
    }

    fn modes(&self) -> io::Result<(u32, u32)> {
        let group_reads = fs::metadata(self.folder.join("config"))?.mode() & GROUP_READS != 0;
        Ok(if group_reads { (FILE_MODE | GROUP_READS, FOLDER_MODE | GROUP_USES) } else { (FILE_MODE, FOLDER_MODE) })
    }
}
