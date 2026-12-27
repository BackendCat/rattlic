use crate::error::Error;
use crate::folder::{Packs, Repository, Snapshots};
use crate::work::in_parallel;
use repository::{Blob, Checked, Damage, Id, Index, Named, Pack, Seen, Snapshot, is_named};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// In bytes. restic takes a pack with a longer one for damaged.
const LONGEST_HEADER: u64 = 16 << 20;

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
    /// As in `Snapshots`. That is no fault.
    pub unfinished: Vec<PathBuf>,
    pub trees: usize,
    pub packs: usize,
    /// Packs that no index file names, as a backup that was cut off leaves them. That is no fault.
    pub unlisted_packs: usize,
    /// Given if the snapshots lack something: what they still lack with those packs, which a restore uses too.
    pub still_missing: Option<Vec<Error>>,
}

impl Repository {
    /// Lists every fault, and does not stop at the first. What it means that there is none is said and proved at
    /// `repository::check`, for the part that follows the snapshots.
    pub fn check(&self, depth: Depth) -> Report {
        let listing = self.listing();
        // Snapshots are read first. So the index has all blobs of each one, also if a backup ends at this moment.
        let Snapshots { found, unfinished, mut faults, .. } = self.snapshots();
        let snapshots: Vec<Snapshot> = found.into_iter().map(|found| found.snapshot).collect();
        self.check_keys(&mut faults);
        let packs = merged(self.readable_packs(&mut faults));
        let unlisted = self.unlisted_packs(&packs, &mut faults);
        let index = self.index(&packs, &mut faults);

        let mut seen = self.check_packs(&packs, depth, &mut faults);
        let checked = self.follow(&snapshots, &index, &seen, depth);
        let (checked_packs, unlisted_packs) = (packs.len(), unlisted.len());
        let still_missing = if checked.faults.is_empty() || unlisted.is_empty() {
            None
        } else {
            // What is wrong with those packs only matters by what is missing then.
            let mut ignored = Vec::new();
            let more = self.described(&unlisted, &mut ignored);
            seen.extend(self.check_packs(&more, depth, &mut ignored));
            let all: Vec<Pack> = packs.into_iter().chain(more).collect();
            let index = self.index(&all, &mut ignored);
            Some(self.follow(&snapshots, &index, &seen, depth).faults.into_iter().map(Error::from).collect())
        };
        faults.extend(checked.faults.into_iter().map(Error::from));
        if !faults.is_empty() && self.listing() != listing {
            faults.push(Error::Changed);
        }
        Report {
            faults,
            snapshots: snapshots.len(),
            unfinished,
            trees: checked.trees,
            packs: checked_packs,
            unlisted_packs,
            still_missing,
        }
    }

    /// Check the very packs used to plan expiry. Keep only the first error per pack.
    pub(crate) fn verify_before_expiry(&self, packs: &[Pack]) -> Result<(), Error> {
        let checks = in_parallel(packs, || Packs::new(self), |reader, pack| {
            reader.check(pack, Depth::Everything).0.into_iter().next()
        });
        checks.into_iter().flatten().next().map_or(Ok(()), Err)
    }

    /// Gives the blobs that were read, if that was asked.
    fn check_packs(&self, packs: &[Pack], depth: Depth, faults: &mut Vec<Error>) -> Vec<Seen> {
        let mut seen = Vec::new();
        for (more_faults, more_seen) in in_parallel(packs, || Packs::new(self), |reader, pack| reader.check(pack, depth)) {
            faults.extend(more_faults);
            seen.extend(more_seen);
        }
        seen
    }

    fn follow(&self, snapshots: &[Snapshot], index: &Index, seen: &[Seen], depth: Depth) -> Checked<Error> {
        let data = if depth == Depth::Everything { Some(seen) } else { None };
        repository::check(snapshots, index, data, &mut Packs::new(self))
    }
}

/// Two index files may describe the same pack.
pub(crate) fn merged(packs: Vec<Pack>) -> Vec<Pack> {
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
            self.check_bytes(pack, |_, blob| seen.push(blob.seen()), |fault| faults.push(fault));
        }
        (faults, seen)
    }

    /// A failed pack hash still leaves independently verifiable pieces.
    pub(crate) fn check_bytes(&mut self, pack: &Pack, mut accept: impl FnMut(&Blob, &Named), mut report: impl FnMut(Error)) {
        match self.whole(&pack.id) {
            Ok(content) if !is_named(&pack.id, &content) => {
                report(Error::damaged(self.repository.pack_path(&pack.id), Damage::Misnamed));
            }
            Ok(_) => {}
            Err(fault) => report(fault),
        }
        for blob in &pack.blobs {
            match self.blob_in(&pack.id, blob) {
                Ok(opened) => accept(blob, &opened),
                Err(fault) => report(fault),
            }
        }
    }

    /// What the pack says itself, if restic takes its size and its header for right.
    pub(crate) fn sound_header(&mut self, pack: &Id) -> Result<Vec<Blob>, Error> {
        self.sound_header_after(pack, 0)
    }

    pub(crate) fn sound_header_after(&mut self, pack: &Id, minimum: u64) -> Result<Vec<Blob>, Error> {
        let (blobs, header) = self.header_after(pack, minimum)?;
        let fault = |reason| Err(Error::Damaged(self.repository.pack_path(pack), reason));
        if blobs.last().map_or(0, |last| last.offset + last.length as u64) != header.start {
            return fault("its size is not the one that its header gives");
        }
        if header.end - header.start > LONGEST_HEADER {
            return fault("its header is longer than 16 MiB, which restic does not read");
        }
        Ok(blobs)
    }

    /// Compares the pack's own header with what the index files say of it.
    pub(crate) fn check_header(&mut self, pack: &Pack) -> Result<(), Error> {
        let blobs = self.sound_header(&pack.id)?;
        let by_offset: BTreeMap<u64, &Blob> = blobs.iter().map(|blob| (blob.offset, blob)).collect();
        for blob in &pack.blobs {
            if by_offset.get(&blob.offset).is_none_or(|own| *own != blob) {
                return Err(Error::Damaged(self.repository.pack_path(&pack.id), "its header and an index file differ"));
            }
        }
        Ok(())
    }
}
