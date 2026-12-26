//! Looking for a file or a folder whose snapshot nobody remembers.

use crate::error::Error;
use crate::folder::{Found, Packs, Repository};
use crate::list::Entry;
use crate::listing::WholeIndex;
use repository::{Content, Id, Listings, Search, Searched, Unsearched};
use std::ffi::OsStr;
use std::fmt;
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// An entry that has the name, the same in one or more snapshots.
pub struct Hit<'a> {
    pub entry: Entry<'a>,
    /// How many files a folder has in it and below it. `None` if a part of it can't be read, or if this is no folder.
    pub files: Option<usize>,
    /// No snapshot that has it was made later.
    pub newest: &'a Found,
    pub others: Others,
    /// Its name, or that of a folder above it, is there twice, so that the path doesn't say which one is meant.
    pub is_twice: bool,
}

/// How many other snapshots have the same.
#[derive(Clone, Copy, Debug)]
pub struct Others {
    pub count: usize,
    /// If not, there may be more.
    pub is_exact: bool,
}

impl fmt::Display for Others {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", if self.is_exact { "" } else { "at least " }, self.count)
    }
}

impl Repository {
    /// Gives `tell` each entry whose own name has `name` in it, whatever the case of its letters, until `tell` breaks. Those with one
    /// path come together, that of the newest snapshot first. `found` has the oldest snapshot first.
    /// Afterwards it says what could not be read.
    pub fn find(&self, found: &[Found], name: &[u8], mut tell: impl FnMut(Hit) -> ControlFlow<()>) -> Vec<Error> {
        let mut faults = Vec::new();
        let WholeIndex { index, unread, .. } = self.whole_index(&mut faults);
        let newest_first: Vec<&Found> = found.iter().rev().collect();
        let roots: Vec<Id> = newest_first.iter().map(|found| found.snapshot.tree).collect();
        let mut in_trees = Vec::new();
        let listings = Listings::read(&mut Packs::new(self), &index, &roots, name, &mut in_trees);
        let in_trees: Vec<(Id, Arc<Error>)> = in_trees.into_iter().map(|(tree, fault)| (tree, Arc::new(Error::from(fault)))).collect();

        let mut search = Search::new(&listings, &roots);
        while let Some(Searched { folder, versions, unsearched }) = search.next() {
            let folder = path_of(&folder);
            for version in versions {
                let path = folder.join(OsStr::from_bytes(&version.node.name));
                let hit = Hit {
                    entry: Entry::new(&path, version.node, &index, &mut faults),
                    files: if let Content::Folder(tree) = &version.node.content { search.files_below(tree) } else { None },
                    newest: newest_first[version.first],
                    others: Others { count: version.count - 1, is_exact: !version.is_twice },
                    is_twice: version.is_twice,
                };
                if tell(hit).is_break() {
                    return faults;
                }
            }
            for Unsearched { tree, first, count, is_twice } in unsearched {
                let others = Others { count: count - 1, is_exact: !is_twice };
                for (_, fault) in in_trees.iter().filter(|(faulty, _)| *faulty == tree) {
                    let in_folder = Error::Unlistable(folder.clone(), Arc::clone(fault));
                    faults.push(Error::InSnapshots(newest_first[first].id.clone(), others, Box::new(in_folder)));
                }
            }
        }
        if !faults.is_empty() {
            faults.extend(unread);
        }
        faults
    }
}

fn path_of(names: &[Vec<u8>]) -> PathBuf {
    let mut path = Path::new("/").to_path_buf();
    path.extend(names.iter().map(|name| OsStr::from_bytes(name)));
    path
}
