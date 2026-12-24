//! How much a restore writes, and whether the target has room for it.

use crate::error::Error;
use crate::folder::Packs;
use crate::restore::is_hole;
use repository::{Content, Id, Index, open_tree, plan};
use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

/// Whether a restore first compares what it will write with what is free.
#[derive(Clone, Copy, PartialEq)]
pub enum Room {
    Checked,
    /// For file systems that compress, where more fits than is free. Files, folders and links are still counted.
    BytesUnchecked,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Extent {
    entries: u64,
    bytes: u64,
}

struct Folder {
    own: Extent,
    below: Vec<Id>,
    /// With all that is below. None until all of that is known.
    total: Option<Extent>,
}

/// The size of a `struct statfs`, the places of its numbers of 8 bytes, and no file system's entry is smaller than FAT's.
const STATFS_BYTES: usize = 120;
const BLOCK_BYTES: usize = 8;
const BLOCKS: usize = 16;
const FREE_BLOCKS: usize = 32;
const INODES: usize = 40;
const FREE_INODES: usize = 48;
const LEAST_ENTRY_BYTES: u64 = 32;

impl Extent {
    fn plus(self, other: Extent) -> Extent {
        Extent { entries: self.entries.saturating_add(other.entries), bytes: self.bytes.saturating_add(other.bytes) }
    }

    /// What a restore of this tree makes at least. Trees may repeat each other, so that a repository of a few bytes has more
    /// paths than any disk could hold. Each tree is read once here, however many paths lead to it.
    pub(crate) fn of(root: &Id, index: &Index, reader: &mut Packs) -> Extent {
        let mut folders: BTreeMap<Id, Folder> = BTreeMap::new();
        let mut waiting = vec![*root];
        while let Some(&tree) = waiting.last() {
            let Some(folder) = folders.get(&tree) else {
                let folder = Folder::read(&tree, index, reader);
                waiting.extend(folder.below.iter().filter(|below| !folders.contains_key(*below)));
                folders.insert(tree, folder);
                continue;
            };
            waiting.pop();
            if folder.total.is_none() {
                // Only a tree that contains itself could lack its total here, and nobody can make one.
                let below = folder.below.iter().filter_map(|below| folders.get(below)?.total);
                let total = below.fold(folder.own, Extent::plus);
                folders.get_mut(&tree).unwrap().total = Some(total);
            }
        }
        folders.get(root).and_then(|folder| folder.total).unwrap_or_default()
    }

    /// `folder` is on the file system that is asked. One that does not tell its size has room.
    pub(crate) fn fits(self, folder: &Path, room: Room) -> Result<(), Error> {
        let statistics = statistics(folder).map_err(|error| Error::File(folder.to_path_buf(), error))?;
        let number = |place: usize| u64::from_le_bytes(statistics[place..place + 8].try_into().unwrap());
        if number(BLOCKS) == 0 {
            return Ok(());
        }
        let free_bytes = number(FREE_BLOCKS).saturating_mul(number(BLOCK_BYTES));
        // Some file systems make inodes as they need them, and say that there are none.
        let free_entries = if number(INODES) > 0 { number(FREE_INODES) } else { free_bytes / LEAST_ENTRY_BYTES };
        if self.entries > free_entries {
            return Err(Error::TooManyEntries(self.entries, free_entries));
        }
        if self.bytes > free_bytes && room == Room::Checked {
            return Err(Error::NoRoom(self.bytes, free_bytes));
        }
        Ok(())
    }
}

impl Folder {
    /// What can't be read is not restored, and so takes no room.
    fn read(tree: &Id, index: &Index, reader: &mut Packs) -> Folder {
        let nodes = open_tree(reader, index, tree).unwrap_or_default();
        let mut own = Extent { entries: nodes.len() as u64, bytes: 0 };
        let mut below = Vec::new();
        for node in &nodes {
            match &node.content {
                Content::Folder(tree) => below.push(*tree),
                Content::File(blobs) => {
                    let pieces = plan(blobs, index).unwrap_or_default();
                    let written = pieces.iter().filter(|piece| !is_hole(piece)).map(|piece| piece.length as u64);
                    own.bytes = written.fold(own.bytes, u64::saturating_add);
                }
                _ => {}
            }
        }
        Folder { own, below, total: None }
    }
}

fn statistics(folder: &Path) -> io::Result<[u8; STATFS_BYTES]> {
    let folder = File::open(folder)?;
    let mut statistics = [0; STATFS_BYTES];
    let answer = std::os::linux::fstatfs(folder.as_raw_fd() as u32, &mut statistics);
    if answer < 0 { Err(io::Error::from_raw_os_error(-answer as i32)) } else { Ok(statistics) }
}
