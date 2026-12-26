//! Where each blob lies: what the index files say, and what packs say that no index file names.

use crate::error::{Error, hex};
use crate::folder::{Packs, Repository, names};
use crate::links::{is_folder, paths_in};
use crate::work::in_parallel;
use repository::{Blob, Id, Index, Kind, Pack, Store};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct WholeIndex {
    pub(crate) index: Index,
    /// How many packs no index file names.
    pub(crate) unlisted_packs: usize,
    /// Why others of those could not be read, or have a name that nobody finds. That only matters if something is missing.
    pub(crate) unread: Vec<Error>,
}

impl Repository {
    /// The packs that no index file names. A backup that was cut off leaves such packs, and so does a lost index file.
    pub(crate) fn unlisted_packs(&self, listed: &[Pack], faults: &mut Vec<Error>) -> Vec<Id> {
        let listed: BTreeSet<Id> = listed.iter().map(|pack| pack.id).collect();
        let data = self.folder.join("data");
        let folders = paths_in(&data).unwrap_or_else(|fault| {
            faults.push(fault);
            Vec::new()
        });
        let mut unlisted = Vec::new();
        for folder in folders {
            let names = match is_folder(&folder) {
                Ok(true) => names(&folder),
                // Another program may keep a file of its own there.
                Ok(false) => continue,
                Err(fault) => Err(fault),
            };
            match names {
                Ok(names) => {
                    unlisted.extend(names.ids.into_iter().filter(|name| !listed.contains(name)));
                    faults.extend(names.others.into_iter().map(Error::OddName));
                }
                Err(fault) => faults.push(fault),
            }
        }
        unlisted
    }

    /// What these packs say themselves of the blobs in them.
    pub(crate) fn described(&self, packs: &[Id], faults: &mut Vec<Error>) -> Vec<Pack> {
        let mut described = Vec::new();
        for (id, header) in packs.iter().zip(in_parallel(packs, || Packs::new(self), |reader, pack| reader.header(pack))) {
            match header {
                Ok((blobs, _)) => described.push(Pack { id: *id, blobs }),
                Err(fault) => faults.push(fault),
            }
        }
        described
    }

    /// The index of all that is there, for a restore: what the index files say, and the packs that they don't name.
    pub(crate) fn whole_index(&self, faults: &mut Vec<Error>) -> WholeIndex {
        self.with_unlisted(self.readable_packs(faults), faults)
    }

    pub(crate) fn with_unlisted(&self, mut packs: Vec<Pack>, faults: &mut Vec<Error>) -> WholeIndex {
        let mut unread = Vec::new();
        let unlisted = self.unlisted_packs(&packs, &mut unread);
        let unlisted = self.described(&unlisted, &mut unread);
        let unlisted_packs = unlisted.len();
        packs.extend(unlisted);
        WholeIndex { index: self.index(&packs, faults), unlisted_packs, unread }
    }

    /// The index of these packs. If two places give a blob different lengths, the blob itself decides, since the pieces of a
    /// file lie one behind the other. If none of them can be read, the index does not have it.
    pub(crate) fn index(&self, packs: &[Pack], faults: &mut Vec<Error>) -> Index {
        let index = Index::new(packs);
        let is_data = |blob: &Blob| blob.kind == Kind::Data;
        let mut lengths: BTreeMap<Id, Option<u32>> = BTreeMap::new();
        for both in index.places().windows(2) {
            let (one, next) = (&both[0].blob, &both[1].blob);
            if one.id != next.id || !is_data(one) || !is_data(next) || one.opened_length() == next.opened_length() {
                continue;
            }
            if !lengths.contains_key(&one.id) {
                let mut reader = Packs::new(self);
                let opened = index.find(Kind::Data, &one.id).iter().find_map(|place| reader.open(place).ok());
                lengths.insert(one.id, opened.map(|blob| blob.bytes().len() as u32));
                faults.push(Error::TwoLengths(hex(&one.id)));
            }
        }
        if lengths.is_empty() {
            return index;
        }
        let is_right = |blob: &&Blob| {
            !is_data(blob) || lengths.get(&blob.id).is_none_or(|length| *length == Some(blob.opened_length()))
        };
        let settled = packs.iter().map(|pack| Pack { id: pack.id, blobs: pack.blobs.iter().filter(is_right).copied().collect() });
        Index::new(&settled.collect::<Vec<_>>())
    }
}
