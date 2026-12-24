//! Putting blobs into packs and packs into index files.

use crate::error::{Error, hex};
use crate::folder::Repository;
use crate::lock::Watch;
use crate::open_folder::OpenFolder;
use crate::seal::seal;
use crate::texts;
use repository::{Blob, Id, Kind, Pack, open_header};
use sha256::sha256;
use std::mem;
use std::sync::Mutex;
use steps::Steps;

/// A pack is closed when it has so many bytes, as restic does it.
const PACK_BYTES: usize = 16 << 20;
/// An index file is written for so many packs or blobs. What it lists need not be stored again if the backup is cut off later.
const PACKS_LISTED: usize = 64;
const BLOBS_LISTED: usize = 50_000;

pub(crate) struct Packer<'a> {
    repository: &'a Repository,
    watch: &'a Watch,
    state: Mutex<State>,
}

struct State {
    steps: Steps,
    files: NewPack,
    trees: NewPack,
    added: u64,
}

/// The sealed blobs of a pack that is not written yet.
#[derive(Default)]
struct NewPack {
    bytes: Vec<u8>,
    blobs: Vec<Blob>,
}

impl<'a> Packer<'a> {
    /// `packs` are those that the index files list and that are there.
    pub(crate) fn new(repository: &'a Repository, watch: &'a Watch, packs: &[Pack]) -> Packer<'a> {
        let state = State { steps: Steps::new(packs), files: NewPack::default(), trees: NewPack::default(), added: 0 };
        Packer { repository, watch, state: Mutex::new(state) }
    }

    /// Gives the blob's name, and stores it if the repository does not have it.
    pub(crate) fn add(&self, kind: Kind, plain: &[u8]) -> Result<Id, Error> {
        self.watch.go_on()?;
        let id = sha256(plain);
        if !self.state.lock().unwrap().steps.need(kind, &id) {
            return Ok(id);
        }
        let sealed = seal(&self.repository.keys, plain)?;
        let length = u32::try_from(sealed.len()).map_err(|_| Error::Unreadable("a listing of more than 4 GiB"))?;
        let full = {
            let mut state = self.state.lock().unwrap();
            let pack = if kind == Kind::Data { &mut state.files } else { &mut state.trees };
            pack.blobs.push(Blob { kind, id, offset: pack.bytes.len() as u64, length, plain_length: None });
            pack.bytes.extend_from_slice(&sealed);
            if pack.bytes.len() < PACK_BYTES {
                return Ok(id);
            }
            mem::take(pack)
        };
        self.store(full)?;
        Ok(id)
    }

    fn store(&self, pack: NewPack) -> Result<(), Error> {
        let NewPack { mut bytes, blobs } = pack;
        if blobs.is_empty() {
            return Ok(());
        }
        let header = seal(&self.repository.keys, &header(&blobs))?;
        if !open_header(&header, &self.repository.keys).is_ok_and(|read| read == blobs) {
            return Err(Error::Unreadable("a pack's header"));
        }
        bytes.extend_from_slice(&header);
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        let folder = format!("data/{}", &hex(&sha256(&bytes))[..2]);
        let id = self.repository.save_named(&folder, &bytes)?;

        let mut state = self.state.lock().unwrap();
        state.added += bytes.len() as u64;
        state.steps.pack_is_safe(Pack { id, blobs });
        let packs = state.steps.packs_to_list();
        if packs.len() >= PACKS_LISTED || packs.iter().map(|pack| pack.blobs.len()).sum::<usize>() >= BLOBS_LISTED {
            self.list(&mut state.steps)?;
        }
        Ok(())
    }

    fn list(&self, steps: &mut Steps) -> Result<(), Error> {
        let packs = steps.packs_to_list();
        if packs.is_empty() {
            return Ok(());
        }
        let text = texts::index(packs);
        if !repository::read_index(&text).is_some_and(|read| are_same(&read, packs)) {
            return Err(Error::Unreadable("an index file"));
        }
        self.repository.save_sealed("index", &text)?;
        steps.index_is_written();
        Ok(())
    }

    /// Stores what is left, and gives the steps when each blob is listed, with the number of bytes that were added.
    pub(crate) fn finish(self) -> Result<(Steps, u64), Error> {
        let (files, trees) = {
            let mut state = self.state.lock().unwrap();
            (mem::take(&mut state.files), mem::take(&mut state.trees))
        };
        self.store(files)?;
        self.store(trees)?;
        let mut state = self.state.lock().unwrap();
        self.list(&mut state.steps)?;
        // Also if this backup wrote none: another one that still runs may have written what is relied on here.
        let index = self.repository.folder.join("index");
        OpenFolder::at(&index).and_then(|folder| folder.sync_names()).map_err(|error| Error::File(index, error))?;
        state.steps.index_is_safe();
        drop(state);
        let State { steps, added, .. } = self.state.into_inner().unwrap();
        Ok((steps, added))
    }
}

fn header(blobs: &[Blob]) -> Vec<u8> {
    let mut header = Vec::new();
    for blob in blobs {
        header.push(if blob.kind == Kind::Data { 0 } else { 1 });
        header.extend_from_slice(&blob.length.to_le_bytes());
        header.extend_from_slice(&blob.id);
    }
    header
}

fn are_same(read: &[Pack], packs: &[Pack]) -> bool {
    read.len() == packs.len() && read.iter().zip(packs).all(|(one, other)| one.id == other.id && one.blobs == other.blobs)
}
