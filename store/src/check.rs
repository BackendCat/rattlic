use crate::error::Error;
use crate::folder::{Packs, Repository, Snapshots, names};
use crate::work::in_parallel;
use repository::{Blob, Damage, Id, Index, Pack, Seen, Snapshot, is_named};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

#[derive(Clone, Copy, PartialEq)]
pub enum Depth {
    /// Each snapshot, index file, tree and pack header is read, and each blob is in a pack that is there.
    Structure,
    /// All packs are also read in full, and each blob is opened.
    Everything,
}

/// What `check` saw. The repository is sound, as deep as was asked, if there are no faults.
pub struct Report {
    pub faults: Vec<Error>,
    pub snapshots: usize,
    pub trees: usize,
    pub packs: usize,
    /// Packs that no index file names, as a backup that was cut off leaves them. That is no fault.
    pub unlisted_packs: usize,
}

impl Repository {
    /// Lists every fault, and does not stop at the first. What it means that there is none is said and proved at
    /// `repository::check`, for the part that follows the snapshots.
    pub fn check(&self, depth: Depth) -> Report {
        let listing = self.listing();
        // Snapshots are read first. So the index has all blobs of each one, also if a backup ends at this moment.
        let Snapshots { found, mut faults } = self.snapshots();
        let snapshots: Vec<Snapshot> = found.into_iter().map(|found| found.snapshot).collect();
        self.check_keys(&mut faults);
        let packs = merged(self.readable_packs(&mut faults));
        let index = Index::new(&packs);

        let mut seen = Vec::new();
        for (more_faults, more_seen) in in_parallel(&packs, || Packs::new(self), |reader, pack| reader.check(pack, depth)) {
            faults.extend(more_faults);
            seen.extend(more_seen);
        }
        let unlisted_packs = self.unlisted_packs(&packs, &mut faults);

        let data = if depth == Depth::Everything { Some(seen.as_slice()) } else { None };
        let checked = repository::check(&snapshots, &index, data, &mut Packs::new(self));
        faults.extend(checked.faults.into_iter().map(Error::from));
        if !faults.is_empty() && self.listing() != listing {
            faults.push(Error::Changed);
        }
        Report { faults, snapshots: snapshots.len(), trees: checked.trees, packs: packs.len(), unlisted_packs }
    }

    fn unlisted_packs(&self, packs: &[Pack], faults: &mut Vec<Error>) -> usize {
        let listed: BTreeSet<Id> = packs.iter().map(|pack| pack.id).collect();
        let mut count = 0;
        let data = self.folder.join("data");
        let entries = match fs::read_dir(&data).and_then(|entries| entries.collect::<Result<Vec<_>, _>>()) {
            Ok(entries) => entries,
            Err(error) => {
                faults.push(Error::File(data, error));
                return 0;
            }
        };
        for entry in entries {
            // Another program may keep a file of its own there.
            if !entry.path().is_dir() {
                continue;
            }
            match names(&entry.path()) {
                Ok(names) => count += names.ids.iter().filter(|name| !listed.contains(*name)).count(),
                Err(fault) => faults.push(fault),
            }
        }
        count
    }
}

/// Two index files may describe the same pack.
fn merged(packs: Vec<Pack>) -> Vec<Pack> {
    let mut merged: BTreeMap<Id, Vec<Blob>> = BTreeMap::new();
    for pack in packs {
        merged.entry(pack.id).or_default().extend(pack.blobs);
    }
    merged.into_iter().map(|(id, blobs)| Pack { id, blobs }).collect()
}

impl Packs<'_> {
    /// What is wrong with the pack, and which blobs in it were read.
    fn check(&mut self, pack: &Pack, depth: Depth) -> (Vec<Error>, Vec<Seen>) {
        let mut faults = Vec::new();
        let mut seen = Vec::new();
        if let Err(fault) = self.check_header(pack) {
            faults.push(fault);
        }
        if depth == Depth::Everything {
            match self.whole(&pack.id) {
                Ok(content) if !is_named(&pack.id, &content) => {
                    faults.push(Error::damaged(self.repository.pack_path(&pack.id), Damage::Misnamed));
                }
                Ok(_) => {}
                Err(fault) => faults.push(fault),
            }
            for blob in &pack.blobs {
                match self.blob_in(&pack.id, blob) {
                    Ok(blob) => seen.push(blob.seen()),
                    Err(fault) => faults.push(fault),
                }
            }
        }
        (faults, seen)
    }

    /// Compares the pack's own header with what the index files say of it.
    fn check_header(&mut self, pack: &Pack) -> Result<(), Error> {
        let (blobs, end) = self.header(&pack.id)?;
        let fault = |reason| Err(Error::Damaged(self.repository.pack_path(&pack.id), reason));
        if blobs.last().map_or(0, |last| last.offset + last.length as u64) != end {
            return fault("its size is not the one that its header gives");
        }
        let by_offset: BTreeMap<u64, &Blob> = blobs.iter().map(|blob| (blob.offset, blob)).collect();
        for blob in &pack.blobs {
            if by_offset.get(&blob.offset).is_none_or(|own| *own != blob) {
                return fault("its header and an index file differ");
            }
        }
        Ok(())
    }
}
