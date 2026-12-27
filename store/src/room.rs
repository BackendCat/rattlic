//! How much a restore writes, and whether the target has room for it.

use crate::error::Error;
use crate::folder::{Packs, Top};
use crate::open_folder::{OpenFolder, done};
use repository::restore::is_hole;
use repository::{Content, Id, Index, Node, open_tree, plan};
use std::collections::{BTreeMap, BTreeSet};
use std::{io, slice};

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

/// What a file system has room for, as far as it tells.
#[derive(Clone, Copy)]
pub(crate) struct Free {
    bytes: Option<u64>,
    entries: u64,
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

/// No restore makes more entries, also where the file system does not say how many it takes: it would never end.
const MOST_ENTRIES: u64 = 1 << 32;

impl Extent {
    fn plus(self, other: Extent) -> Extent {
        Extent { entries: self.entries.saturating_add(other.entries), bytes: self.bytes.saturating_add(other.bytes) }
    }

    /// What a restore of this makes at least, with the folder that it goes into: a file system also needs room to say where
    /// things are. Trees may repeat each other, so that a repository of a few bytes has more paths than any disk could hold.
    /// Each tree is read once here, however many paths lead to it. Those that can't be read are added to `unread`.
    pub(crate) fn of(top: &Top, index: &Index, reader: &mut Packs, unread: &mut BTreeSet<Id>) -> Extent {
        let one = Extent { entries: 1, bytes: 0 };
        match top {
            Top::Tree(tree) => one.plus(Extent::below(tree, index, reader, unread)),
            Top::One(node) => {
                let Folder { own, below, .. } = Folder::of(slice::from_ref(node), index);
                below.iter().fold(one.plus(own), |extent, tree| extent.plus(Extent::below(tree, index, reader, unread)))
            }
        }
    }

    fn below(root: &Id, index: &Index, reader: &mut Packs, unread: &mut BTreeSet<Id>) -> Extent {
        let mut folders: BTreeMap<Id, Folder> = BTreeMap::new();
        let mut waiting = vec![*root];
        while let Some(&tree) = waiting.last() {
            let Some(folder) = folders.get(&tree) else {
                let folder = Folder::read(&tree, index, reader, unread);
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

    pub(crate) fn fits(self, free: Free, room: Room) -> Result<(), Error> {
        if self.entries > free.entries {
            return Err(Error::TooManyEntries(self.entries, free.entries));
        }
        if let Some(bytes) = free.bytes
            && self.bytes > bytes
            && room == Room::Checked
        {
            return Err(Error::NoRoom(self.bytes, bytes));
        }
        Ok(())
    }
}

/// The number that the kernel gives the kind of file system that the folder is on.
pub(crate) fn kind_of(folder: &OpenFolder) -> io::Result<u64> {
    let mut statistics = [0; STATFS_BYTES];
    done(std::os::linux::fstatfs(folder.descriptor(), &mut statistics))?;
    Ok(u64::from_le_bytes(statistics[..8].try_into().unwrap()))
}

impl Free {
    /// Of the file system that the folder is on.
    pub(crate) fn around(folder: &OpenFolder) -> io::Result<Free> {
        let mut statistics = [0; STATFS_BYTES];
        done(std::os::linux::fstatfs(folder.descriptor(), &mut statistics))?;
        let number = |place: usize| u64::from_le_bytes(statistics[place..place + 8].try_into().unwrap());
        let bytes = (number(BLOCKS) > 0).then(|| number(FREE_BLOCKS).saturating_mul(number(BLOCK_BYTES)));
        let entries = if number(INODES) > 0 {
            number(FREE_INODES)
        } else {
            // Some make inodes as they need them, and say that there are none.
            bytes.map_or(MOST_ENTRIES, |bytes| bytes / LEAST_ENTRY_BYTES)
        };
        Ok(Free { bytes, entries: entries.min(MOST_ENTRIES) })
    }
}

impl Folder {
    /// What can't be read is not restored, and so takes no room.
    fn read(tree: &Id, index: &Index, reader: &mut Packs, unread: &mut BTreeSet<Id>) -> Folder {
        let nodes = open_tree(reader, index, tree).map(|tree| tree.nodes).unwrap_or_else(|_| {
            unread.insert(*tree);
            Vec::new()
        });
        Folder::of(&nodes, index)
    }

    fn of(nodes: &[Node], index: &Index) -> Folder {
        let mut own = Extent::default();
        let mut below = Vec::new();
        for node in nodes {
            match &node.content {
                Content::Special => continue,
                Content::Folder(tree) => below.push(*tree),
                Content::File(blobs) => {
                    let pieces = plan(blobs, index).unwrap_or_else(|unplaced| unplaced.before);
                    let written = pieces.iter().filter(|piece| !is_hole(piece)).map(|piece| piece.length as u64);
                    own.bytes = written.fold(own.bytes, u64::saturating_add);
                }
                Content::Link(_) => {}
            }
            own.entries += 1;
        }
        Folder { own, below, total: None }
    }
}
