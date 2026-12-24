use crate::error::Error;
use crate::folder::{Packs, Repository, names};
use crate::work::in_parallel;
use repository::{Blob, Damage, Id, Index, Kind, Pack, Walk, is_named, missing};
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
    /// Lists every fault, and does not stop at the first.
    pub fn check(&self, depth: Depth) -> Report {
        let mut faults = Vec::new();
        // Snapshots are listed first. So the index has all blobs of each one, also if a backup ends at this moment.
        let snapshots = self.readable_snapshots(&mut faults);
        let packs = merged(self.readable_packs(&mut faults));
        let index = Index::new(&packs);

        let found = in_parallel(&packs, || Packs::new(self), |reader, pack| reader.check(pack, depth));
        faults.extend(found.into_iter().flatten());
        let unlisted_packs = self.unlisted_packs(&packs, &mut faults);

        let mut walk = Walk::new();
        for found in &snapshots {
            walk.add(&found.snapshot.tree);
        }
        let mut reader = Packs::new(self);
        let mut trees = 0;
        while let Some(tree) = walk.next() {
            trees += 1;
            match reader.tree(&index, &tree) {
                Ok(nodes) => {
                    faults.extend(missing(&nodes, &index).iter().map(|blob| Error::unlisted(Kind::Data, blob)));
                    walk.follow(&nodes);
                }
                Err(fault) => faults.push(fault),
            }
        }
        Report { faults, snapshots: snapshots.len(), trees, packs: packs.len(), unlisted_packs }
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
                Ok(names) => count += names.iter().filter(|name| !listed.contains(*name)).count(),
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
    fn check(&mut self, pack: &Pack, depth: Depth) -> Vec<Error> {
        let mut faults = Vec::new();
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
                if let Err(fault) = self.blob_in(&pack.id, blob) {
                    faults.push(fault);
                }
            }
        }
        faults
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
