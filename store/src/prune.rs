//! Removing what no snapshot needs any more.

use crate::check::merged;
use crate::error::{Error, hex};
use crate::folder::{Packs, Repository, Snapshots, names};
use crate::lock::{Lock, Sharing, Watch};
use crate::packer::are_same;
use crate::remove::Removed;
use crate::texts::{self, Maker};
use crate::work::in_parallel;
use repository::{Blob, Id, Pack, Snapshot, key, needs, read_index};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::time::Duration;
use steps::{Cleaning, IndexFile};

/// How many blobs a new index file lists at most, but for those of its last pack.
const BLOBS_LISTED: usize = 50_000;
/// What sealing adds to a file.
const SEAL_BYTES: u64 = 32;

/// What a prune did, or would do.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pruned {
    pub packs: Removed,
    pub index_files: Removed,
    /// The size of the index files that say what is still true of those that went.
    pub written: u64,
    /// The size of what no snapshot needs in the packs that also have something that is needed. That stays.
    pub unneeded: u64,
}

/// Which index files go.
struct Plan {
    /// They only name packs with nothing that is needed.
    idle: Vec<Id>,
    /// They name such packs and others.
    mixed: Vec<Id>,
    /// What only the mixed ones say of the packs that stay.
    unsaid: Vec<Pack>,
    wanted: BTreeSet<Id>,
    unneeded: u64,
}

impl Repository {
    /// What `prune` would do. This changes nothing, and so takes no lock.
    pub fn prunable(&self) -> Result<Pruned, Error> {
        let (cleaning, _) = self.survey()?;
        let plan = plan(&cleaning);
        let mut pruned = Pruned { unneeded: plan.unneeded, ..Pruned::default() };
        for file in plan.idle.iter().chain(&plan.mixed) {
            pruned.index_files.add(self.size(&["index", &hex(file)])?);
        }
        for pack in self.present_packs()? {
            if !plan.wanted.contains(&pack) {
                pruned.packs.add(self.size(&["data", &hex(&pack)[..2], &hex(&pack)])?);
            }
        }
        for packs in in_files(plan.unsaid) {
            pruned.written += texts::index(&packs).len() as u64 + SEAL_BYTES;
        }
        Ok(pruned)
    }

    /// Removes the packs that hold nothing that a snapshot needs. If anything can't be read that says what is needed, nothing is
    /// removed. No other thread may run yet, as for `backup`.
    pub fn prune(&self, renewal: Duration) -> Result<Pruned, Error> {
        let maker = Maker::here().map_err(Error::NoMachine)?;
        let mut pruned = Pruned::default();
        let ended = self.under_lock(Sharing::Alone, &maker, renewal, |_, _| {}, |lock, watch| {
            // What another program wrote or removed may not be on the disk yet, and after a power cut it would be otherwise.
            self.sync_found()?;
            let (mut cleaning, snapshots) = self.survey()?;
            let plan = plan(&cleaning);
            pruned.unneeded = plan.unneeded;
            // Nothing has to be written for this, so it also makes room on a full disk.
            self.clear(&mut cleaning, &plan.idle, &snapshots, lock, watch, &mut pruned)?;
            if !plan.mixed.is_empty() {
                let new_files = in_files(plan.unsaid);
                if !cleaning.may_write(&new_files) {
                    return Err(Error::Unsaid);
                }
                for packs in new_files {
                    watch.go_on()?;
                    let (id, size) = self.save_index(&packs)?;
                    pruned.written += size;
                    cleaning.index_is_written(IndexFile { id, packs });
                }
                self.list_index(&mut cleaning)?;
                self.clear(&mut cleaning, &plan.mixed, &snapshots, lock, watch, &mut pruned)?;
            }
            Ok(())
        })?;
        ended.after_removing(Removed {
            files: pruned.packs.files + pruned.index_files.files,
            bytes: pruned.packs.bytes + pruned.index_files.bytes,
        })?;
        Ok(pruned)
    }

    /// All that decides what is needed: the index files, what the snapshots need, and the names of the snapshots. The first thing that
    /// is wrong ends this.
    fn survey(&self) -> Result<(Cleaning, Vec<Id>), Error> {
        let names = names(&self.folder.join("snapshots"))?.ids;
        let Snapshots { found, unfinished, faults, .. } = self.snapshots();
        first(faults)?;
        first(unfinished.into_iter().map(Error::UnfinishedSnapshot).collect())?;
        if found.is_empty() {
            return Err(Error::NoSnapshots);
        }
        let snapshots: Vec<Snapshot> = found.into_iter().map(|found| found.snapshot).collect();

        let files = self.index_files()?;
        let copy = |pack: &Pack| Pack { id: pack.id, blobs: pack.blobs.clone() };
        let packs = merged(files.iter().flat_map(|file| file.packs.iter().map(copy)).collect());
        for checked in in_parallel(&packs, || Packs::new(self), |reader, pack| reader.check_header(pack)) {
            checked?;
        }
        let mut faults = Vec::new();
        let index = self.index(&packs, &mut faults);
        first(faults)?;
        let needed = needs(&snapshots, &index, &mut Packs::new(self))?;
        Ok((Cleaning::new(needed, files), names))
    }

    /// Lets these index files go, and then the packs that no index file names.
    fn clear(
        &self,
        cleaning: &mut Cleaning,
        gone: &[Id],
        snapshots: &[Id],
        lock: &Lock,
        watch: &Watch,
        pruned: &mut Pruned,
    ) -> Result<(), Error> {
        // Nobody should have made one, but a program that does not respect the lock may have.
        if names(&self.folder.join("snapshots"))?.ids != snapshots {
            return Err(Error::Changed);
        }
        let removals = cleaning.drop_indexes(gone).ok_or(Error::Unsaid)?;
        self.remove(&removals, lock, watch, &mut pruned.index_files)?;
        self.list_index(cleaning)?;
        let removals = cleaning.unnamed_packs(&self.present_packs()?).ok_or(Error::Changed)?;
        self.remove(&removals, lock, watch, &mut pruned.packs)
    }

    /// Their folder was synced after the last change.
    fn list_index(&self, cleaning: &mut Cleaning) -> Result<(), Error> {
        let names = names(&self.folder.join("index"))?.ids;
        if cleaning.index_is_listed(&names) { Ok(()) } else { Err(Error::Changed) }
    }

    /// Gives the file's size too.
    fn save_index(&self, packs: &[Pack]) -> Result<(Id, u64), Error> {
        let text = texts::index(packs);
        if !read_index(&text).is_some_and(|read| are_same(&read, packs)) {
            return Err(Error::Unreadable("an index file"));
        }
        Ok((self.save_sealed("index", &text)?, text.len() as u64 + SEAL_BYTES))
    }

    /// The packs that are where a reader looks for them.
    fn present_packs(&self) -> Result<Vec<Id>, Error> {
        let data = self.folder.join("data");
        let read = || -> io::Result<Vec<_>> { fs::read_dir(&data)?.map(|entry| Ok(entry?.path())).collect() };
        let mut present = Vec::new();
        for folder in read().map_err(|error| Error::File(data.clone(), error))? {
            if folder.is_dir() {
                let ids = names(&folder)?.ids.into_iter();
                present.extend(ids.filter(|id| self.pack_path(id).parent() == Some(folder.as_path())));
            }
        }
        Ok(present)
    }

    fn size(&self, names: &[&str]) -> Result<u64, Error> {
        let mut path = self.folder.clone();
        path.extend(names);
        let size = path.symlink_metadata().map(|metadata| metadata.len());
        size.map_err(|error| Error::File(path, error))
    }
}

fn first(faults: Vec<Error>) -> Result<(), Error> {
    faults.into_iter().next().map_or(Ok(()), Err)
}

fn plan(cleaning: &Cleaning) -> Plan {
    let needed = cleaning.needed();
    let is_needed = |blob: &Blob| needed.contains(&key(blob.kind, &blob.id));
    let packs = || cleaning.files().iter().flat_map(|file| &file.packs);
    let wanted: BTreeSet<Id> = packs().filter(|pack| pack.blobs.iter().any(is_needed)).map(|pack| pack.id).collect();

    let (mut idle, mut mixed) = (Vec::new(), Vec::new());
    let mut said: BTreeMap<Id, &Pack> = BTreeMap::new();
    let mut to_say = Vec::new();
    for file in cleaning.files() {
        let count = file.packs.iter().filter(|pack| wanted.contains(&pack.id)).count();
        if count == 0 {
            idle.push(file.id);
        } else if count < file.packs.len() {
            mixed.push(file.id);
            to_say.extend(file.packs.iter().filter(|pack| wanted.contains(&pack.id)).map(distinct));
        } else {
            said.extend(file.packs.iter().map(|pack| (pack.id, pack)));
        }
    }
    let mut unsaid: Vec<Pack> = merged(to_say).iter().map(distinct).collect();
    unsaid.retain(|pack| said.get(&pack.id).is_none_or(|said| distinct(said).blobs != pack.blobs));

    let all: Vec<Pack> = merged(packs().filter(|pack| wanted.contains(&pack.id)).map(distinct).collect()).iter().map(distinct).collect();
    let unneeded = all.iter().flat_map(|pack| &pack.blobs).filter(|blob| !is_needed(blob)).map(|blob| blob.length as u64).sum();
    Plan { idle, mixed, unsaid, wanted, unneeded }
}

/// The pack with its blobs in their order. Two index files may both describe it, and then `merged` has each blob twice.
fn distinct(pack: &Pack) -> Pack {
    let mut blobs = pack.blobs.clone();
    blobs.sort_by_key(|blob| blob.offset);
    blobs.dedup();
    Pack { id: pack.id, blobs }
}

/// What each new index file lists.
fn in_files(packs: Vec<Pack>) -> Vec<Vec<Pack>> {
    let mut files: Vec<Vec<Pack>> = Vec::new();
    let mut count = BLOBS_LISTED;
    for pack in packs {
        if count >= BLOBS_LISTED {
            files.push(Vec::new());
            count = 0;
        }
        count += pack.blobs.len();
        files.last_mut().unwrap().push(pack);
    }
    files
}
