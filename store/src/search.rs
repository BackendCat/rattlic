//! Looking for a file or a folder whose snapshot nobody remembers.

use crate::error::Error;
use crate::folder::{Found, Packs, Repository};
use crate::list::Entry;
use crate::listing::WholeIndex;
use repository::{Id, Listings, Matches, Unsearched};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

impl Repository {
    /// Gives `tell` each entry whose own name has `name` in it, with the newest snapshot that has it so, and how many older ones do.
    /// The versions at one path come together, the newest first. `found` has the oldest snapshot first. Capitals don't matter.
    /// Afterwards it says what could not be read.
    pub fn find(&self, found: &[Found], name: &[u8], mut tell: impl FnMut(Entry, &Found, usize)) -> Vec<Error> {
        let mut faults = Vec::new();
        let WholeIndex { index, unread, .. } = self.whole_index(&mut faults);
        let newest_first: Vec<&Found> = found.iter().rev().collect();
        let roots: Vec<Id> = newest_first.iter().map(|found| found.snapshot.tree).collect();
        let mut in_trees = Vec::new();
        let listings = Listings::read(&mut Packs::new(self), &index, &roots, name, &mut in_trees);
        let searched = listings.search(&roots);

        for Matches { folder, versions } in &searched.matches {
            let folder = path_of(folder);
            for version in versions {
                let path = folder.join(OsStr::from_bytes(&version.node.name));
                tell(Entry::new(&path, version.node, &index), newest_first[version.first], version.count - 1);
            }
        }
        let in_trees: Vec<(Id, Arc<Error>)> = in_trees.into_iter().map(|(tree, fault)| (tree, Arc::new(Error::from(fault)))).collect();
        for Unsearched { folder, tree, first, count } in &searched.unsearched {
            for (_, fault) in in_trees.iter().filter(|(faulty, _)| faulty == tree) {
                let in_folder = Error::Unlistable(path_of(folder), Arc::clone(fault));
                faults.push(Error::InSnapshots(newest_first[*first].id.clone(), count - 1, Box::new(in_folder)));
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
