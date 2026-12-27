//! Removing what no snapshot needs any more.

use crate::error::{Error, hex};
use crate::folder::{Names, Packs, Repository, names};
use crate::links::{is_folder, paths_in};
use crate::lock::{Lock, Sharing, Watch};
use crate::packer::are_same;
use crate::remove::Removed;
use crate::texts::{self, Maker};
use crate::work::in_parallel;
use repository::{Blob, Id, Pack, key, read_index};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::take;
use std::path::Path;
use std::time::Duration;
use steps::{Cleaning, IndexFile, inventory};

/// How many blobs a new index file lists at most, but for those of its last pack.
const BLOBS_LISTED: usize = 50_000;
/// What sealing adds to a file.
const SEAL_BYTES: u64 = 32;

/// What a prune did, or would do.
#[derive(Debug, Default)]
pub struct Pruned {
    pub packs: Removed,
    pub index_files: Removed,
    /// The size of the index files that say what is still true of those that went.
    pub written: u64,
    /// The size of what no snapshot needs in the packs that also have something that is needed. That stays.
    pub unneeded: u64,
    /// The packs that no index file names, and that stay since they have a copy of something that is needed.
    pub copies: Kept,
    /// Why nobody knows what is in the other packs that no index file names. They stay too.
    pub faults: Vec<Error>,
}

/// Files that stay.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kept {
    pub files: usize,
    pub bytes: u64,
}

/// What is there, before anything changes.
struct Survey {
    cleaning: Cleaning,
    /// Every name in the folder of the snapshots.
    listing: Names,
    /// Each pack that is where a reader looks for it, as its own header describes it.
    packs: Vec<Pack>,
    faults: Vec<Error>,
}

/// Which index files go.
struct Plan {
    /// They only name packs with nothing that is needed.
    idle: Vec<Id>,
    /// They name such packs and others.
    mixed: Vec<Id>,
    /// What the new index files say: all that only the mixed ones say of the packs that stay.
    new_files: Vec<Vec<Pack>>,
    /// The packs that have something needed.
    wanted: BTreeSet<Id>,
    unneeded: u64,
}

impl Repository {
    /// What `prune` would do. This changes nothing, and so takes no lock.
    pub fn prunable(&self) -> Result<Pruned, Error> {
        self.refuse_links()?;
        let Survey { cleaning, packs, faults, .. } = self.survey()?;
        let plan = plan(&cleaning, &packs)?;
        let mut pruned = Pruned { unneeded: plan.unneeded, copies: self.copies(&cleaning, &plan)?, faults, ..Pruned::default() };
        for file in plan.idle.iter().chain(&plan.mixed) {
            pruned.index_files.add(self.size(&["index", &hex(file)])?);
        }
        for pack in packs.iter().filter(|pack| !plan.wanted.contains(&pack.id)) {
            pruned.packs.add(self.pack_size(&pack.id)?);
        }
        pruned.written = plan.new_files.iter().map(|packs| texts::index(packs).len() as u64 + SEAL_BYTES).sum();
        Ok(pruned)
    }

    /// Removes the packs that hold nothing that a snapshot needs. If anything can't be read that says what is needed, nothing is
    /// removed. No other thread may run yet, as for `backup`.
    pub fn prune(&self, renewal: Duration) -> Result<Pruned, Error> {
        self.refuse_links()?;
        let maker = Maker::here().map_err(Error::NoMachine)?;
        let mut pruned = Pruned::default();
        let ended = self.under_lock(Sharing::Alone, &maker, renewal, |_, _| {}, |lock, watch| {
            // What another program wrote or removed may not be on the disk yet, and after a power cut it would be otherwise.
            self.sync_found()?;
            let mut survey = self.survey()?;
            let plan = plan(&survey.cleaning, &survey.packs)?;
            pruned.unneeded = plan.unneeded;
            pruned.copies = self.copies(&survey.cleaning, &plan)?;
            pruned.faults = take(&mut survey.faults);
            // Nothing has to be written for this, so it also makes room on a full disk.
            self.clear(&mut survey, &plan.idle, lock, watch, &mut pruned)?;
            if !plan.mixed.is_empty() {
                // Known since the plan was made, but some index files are gone since.
                if !survey.cleaning.may_write(&plan.new_files) {
                    return Err(Error::Unsaid);
                }
                for packs in plan.new_files {
                    watch.go_on()?;
                    let (id, size) = self.save_index(&packs)?;
                    pruned.written += size;
                    survey.cleaning.index_is_written(IndexFile { id, packs });
                }
                self.list_index(&mut survey.cleaning)?;
                self.clear(&mut survey, &plan.mixed, lock, watch, &mut pruned)?;
            }
            Ok(())
        })?;
        ended.after_removing().map_err(|error| {
            let removed = Removed {
                files: pruned.packs.files + pruned.index_files.files,
                bytes: pruned.packs.bytes + pruned.index_files.bytes,
            };
            Error::PruneStopped(removed, Box::new(error))
        })?;
        Ok(pruned)
    }

    /// All that decides what is needed. The first thing that is wrong ends this. Only a pack that no index file names may be broken,
    /// since no snapshot is known to rely on it, and it would stop every prune.
    fn survey(&self) -> Result<Survey, Error> {
        let listing = self.snapshot_names()?;
        // What a killed program of this kind left is not among these, since it never said that there is a snapshot.
        first(listing.unfinished.iter().cloned().map(Error::UnfinishedSnapshot).collect())?;
        let again = self.snapshot_names()?;
        first(again.others.iter().cloned().map(Error::OddName).collect())?;
        let mut opened = Vec::with_capacity(again.ids.len());
        for id in &again.ids {
            opened.push(self.open_snapshot(id)?);
        }
        if !listing.same_other_names(&again) {
            return Err(Error::UnsureSnapshots);
        }
        let read = inventory(&listing.ids, &again.ids, opened).ok_or(Error::UnsureSnapshots)?;
        if listing.ids.is_empty() {
            return Err(Error::NoSnapshots);
        }

        let files = self.index_files().map_err(with_way_out)?;
        let named: BTreeSet<Id> = files.iter().flat_map(|file| &file.packs).map(|pack| pack.id).collect();
        let named: Vec<Id> = named.into_iter().collect();
        let mut packs = Vec::new();
        for (id, header) in named.iter().zip(in_parallel(&named, || Packs::new(self), |reader, pack| reader.sound_header(pack))) {
            packs.push(Pack { id: *id, blobs: header.map_err(with_way_out)? });
        }
        self.expect_agreement(&files, &packs)?;
        let mut faults = Vec::new();
        let index = self.index(&packs, &mut faults);
        first(faults)?;
        let cleaning = read.walk(files, &index, &mut Packs::new(self)).map_err(|fault| with_way_out(fault.into()))?;

        let mut unnamed = self.present_packs()?;
        unnamed.retain(|pack| named.binary_search(pack).is_err());
        let mut faults = Vec::new();
        packs.extend(self.described(&unnamed, &mut faults));
        // A signal is no fault of the packs that were not read because of it.
        self.go_on()?;
        Ok(Survey { cleaning, listing, packs, faults })
    }

    /// Fails if an index file describes a pack otherwise than that does itself. An empty description beside a full one is no harm.
    fn expect_agreement(&self, files: &[IndexFile], packs: &[Pack]) -> Result<(), Error> {
        let headers: BTreeMap<Id, Vec<Blob>> = packs.iter().map(|pack| (pack.id, in_order(&pack.blobs))).collect();
        let mut described = BTreeSet::new();
        let mut empty = Vec::new();
        let differ = |file: &IndexFile, pack: &Pack| {
            let is_other = |one: &Pack| one.id == pack.id && in_order(&one.blobs) != in_order(&pack.blobs);
            let other = files.iter().find(|file| file.packs.iter().any(is_other));
            let path = |file: &IndexFile| self.folder.join("index").join(hex(&file.id));
            Err(Error::Undecided(path(file), other.map(path), self.pack_path(&pack.id)))
        };
        for file in files {
            for pack in &file.packs {
                if in_order(&pack.blobs) == headers[&pack.id] {
                    described.insert(pack.id);
                } else if pack.blobs.is_empty() {
                    empty.push((file, pack));
                } else {
                    return differ(file, pack);
                }
            }
        }
        match empty.into_iter().find(|(_, pack)| !described.contains(&pack.id)) {
            Some((file, pack)) => differ(file, pack),
            None => Ok(()),
        }
    }

    fn copies(&self, cleaning: &Cleaning, plan: &Plan) -> Result<Kept, Error> {
        let named: BTreeSet<Id> = cleaning.files().iter().flat_map(|file| &file.packs).map(|pack| pack.id).collect();
        let mut copies = Kept::default();
        for pack in plan.wanted.difference(&named) {
            copies.files += 1;
            copies.bytes += self.pack_size(pack)?;
        }
        Ok(copies)
    }

    /// Lets these index files go, and then the packs that no index file names and that have nothing needed.
    fn clear(&self, survey: &mut Survey, gone: &[Id], lock: &Lock, watch: &Watch, pruned: &mut Pruned) -> Result<(), Error> {
        // Nobody should have made one, but a program that does not respect the lock may have.
        if self.snapshot_names()? != survey.listing {
            return Err(Error::UnsureSnapshots);
        }
        let removals = survey.cleaning.drop_indexes(gone).ok_or(Error::Unsaid)?;
        self.remove(&removals, lock, watch, &mut pruned.index_files)?;
        self.list_index(&mut survey.cleaning)?;
        let removals = survey.cleaning.unnamed_packs(&survey.packs).ok_or(Error::Changed)?;
        self.remove(&removals, lock, watch, &mut pruned.packs)?;
        let gone: BTreeSet<Id> = removals.iter().map(|removal| *removal.id()).collect();
        survey.packs.retain(|pack| !gone.contains(&pack.id));
        Ok(())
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
    pub(crate) fn present_packs(&self) -> Result<Vec<Id>, Error> {
        let mut present = Vec::new();
        for folder in paths_in(&self.folder.join("data"))? {
            if is_folder(&folder)? {
                let ids = names(&folder)?.ids.into_iter();
                present.extend(ids.filter(|id| self.pack_path(id).parent() == Some(folder.as_path())));
            }
        }
        Ok(present)
    }

    fn pack_size(&self, pack: &Id) -> Result<u64, Error> {
        self.size(&["data", &hex(pack)[..2], &hex(pack)])
    }

    fn size(&self, names: &[&str]) -> Result<u64, Error> {
        let mut path = self.folder.clone();
        path.extend(names);
        let size = path.symlink_metadata().map(|metadata| metadata.len());
        size.map_err(|error| Error::File(path, error))
    }
}

/// What to do if a pack that an index file names, or such a file, is lost or damaged.
pub(crate) fn with_way_out(error: Error) -> Error {
    let is_index = |file: &Path| file.parent().is_some_and(|folder| folder.ends_with("index"));
    let advice = match &error {
        Error::Damaged(file, _) if is_index(file) => "`restic repair index` writes the index files anew".to_string(),
        // To write the index files anew would lose the pieces in it that are whole: only an index file says where they are.
        Error::Damaged(pack, _) | Error::DamagedBlob(pack, ..) => {
            let pack = pack.file_name().unwrap_or_default().display();
            format!("`restic repair packs {pack}` saves what is whole in it again, and leaves a copy of it in the current folder")
        }
        Error::Gone(file) if !is_index(file) => "If it is not there then either, `restic repair index` takes it out of the index files".to_string(),
        Error::Unlisted(..) => "If an index file was lost, `restic repair index` makes it anew".to_string(),
        _ => return error,
    };
    Error::Advised(Box::new(error), advice)
}

fn first(faults: Vec<Error>) -> Result<(), Error> {
    faults.into_iter().next().map_or(Ok(()), Err)
}

/// `packs` are those that are there. Each index file says the same of them, or nothing. Fails if the new index files would not do.
fn plan(cleaning: &Cleaning, packs: &[Pack]) -> Result<Plan, Error> {
    let needed = cleaning.needed();
    let is_needed = |blob: &Blob| needed.contains(&key(blob.kind, &blob.id));
    let wanted: BTreeSet<Id> = packs.iter().filter(|pack| pack.blobs.iter().any(is_needed)).map(|pack| pack.id).collect();

    let (mut idle, mut mixed) = (Vec::new(), Vec::new());
    let (mut said, mut to_say) = (BTreeSet::new(), BTreeSet::new());
    for file in cleaning.files() {
        let full = file.packs.iter().filter(|pack| wanted.contains(&pack.id) && !pack.blobs.is_empty()).map(|pack| pack.id);
        if !file.packs.iter().any(|pack| wanted.contains(&pack.id)) {
            idle.push(file.id);
        } else if file.packs.iter().all(|pack| wanted.contains(&pack.id)) {
            said.extend(full);
        } else {
            mixed.push(file.id);
            to_say.extend(full);
        }
    }
    let unsaid = packs.iter().filter(|pack| to_say.contains(&pack.id) && !said.contains(&pack.id));
    let new_files = in_files(unsaid.map(|pack| Pack { id: pack.id, blobs: in_order(&pack.blobs) }).collect());
    // Before anything is removed, since nobody could finish it otherwise.
    if !cleaning.may_write(&new_files) {
        return Err(Error::Unsaid);
    }

    let staying = packs.iter().filter(|pack| said.contains(&pack.id) || to_say.contains(&pack.id));
    let unneeded = staying.flat_map(|pack| &pack.blobs).filter(|blob| !is_needed(blob)).map(|blob| blob.length as u64).sum();
    Ok(Plan { idle, mixed, new_files, wanted, unneeded })
}

/// The blobs as they lie in the pack, each once.
fn in_order(blobs: &[Blob]) -> Vec<Blob> {
    let mut blobs = blobs.to_vec();
    blobs.sort_by_key(|blob| blob.offset);
    blobs.dedup();
    blobs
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
