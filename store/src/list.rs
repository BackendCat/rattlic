//! What a snapshot has, for people who look for a path in it.

use crate::error::Error;
use crate::folder::{Found, Packs, Repository, Top};
use crate::listing::WholeIndex;
use repository::{Content, Fault, Node, Tree, open_tree, plan, repeated_name, size_of};
use std::ffi::OsStr;
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub struct Entry<'a> {
    /// From the snapshot's root, and ready to be given to `restore`.
    pub path: &'a Path,
    pub kind: EntryKind,
    /// A file's.
    pub size: Option<u64>,
    /// In UTC, to the second.
    pub modified: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum EntryKind {
    File,
    Folder,
    Link,
    Special,
}

impl Repository {
    /// Gives `tell` what `from` leads to in the snapshot and all below it, each folder before what is in it, until `tell` breaks.
    /// Afterwards it says what could not be read.
    pub fn list(
        &self,
        found: &Found,
        from: &Path,
        mut tell: impl FnMut(Entry) -> ControlFlow<()>,
    ) -> Result<Vec<Error>, Error> {
        let mut faults = Vec::new();
        let WholeIndex { index, unread, .. } = self.whole_index(&mut faults);
        let mut reader = Packs::new(self);
        let top = self.top(found, from, &index)?;
        let mut folder: PathBuf = Path::new("/").join(from).components().collect();
        if let Top::One(_) = top {
            folder.pop();
        }

        let mut waiting = Vec::new();
        let mut next = Some((folder, top));
        loop {
            if let Some((folder, top)) = next.take() {
                let nodes = match top {
                    Top::One(node) => vec![node],
                    Top::Tree(tree) => match open_tree(&mut reader, &index, &tree) {
                        Ok(Tree { nodes, odd }) => {
                            if !odd.is_empty() {
                                let odd = Error::from(Fault::Odd(tree, odd));
                                faults.push(Error::Unlistable(folder.clone(), Box::new(odd)));
                            }
                            faults.extend(repeated_name(&nodes).map(|name| Error::from(Fault::Repeated(tree, name))));
                            nodes
                        }
                        Err(fault) => {
                            faults.push(Error::Unlistable(folder.clone(), Box::new(Error::from(fault))));
                            Vec::new()
                        }
                    },
                };
                waiting.extend(nodes.into_iter().rev().map(|node| (folder.join(OsStr::from_bytes(&node.name)), node)));
            }
            let Some((path, node)) = waiting.pop() else {
                if !faults.is_empty() {
                    faults.extend(unread);
                }
                return Ok(faults);
            };
            let (kind, size) = match &node.content {
                Content::File(blobs) => {
                    let pieces = plan(blobs, &index).unwrap_or_else(|unplaced| unplaced.before);
                    (EntryKind::File, Some(node.size.unwrap_or(size_of(&pieces))))
                }
                Content::Folder(_) => (EntryKind::Folder, None),
                Content::Link(_) => (EntryKind::Link, None),
                Content::Special => (EntryKind::Special, None),
            };
            if tell(Entry { path: &path, kind, size, modified: in_words(&node) }).is_break() {
                return Ok(faults);
            }
            if let Content::Folder(tree) = node.content {
                next = Some((path, Top::Tree(tree)));
            }
        }
    }
}

/// The time of the entry, such as `2026-01-02T03:04:05Z`.
fn in_words(node: &Node) -> String {
    let seconds = node.modified.seconds;
    let (days, second) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    // Years are counted from March, so that a leap day comes last, and in rounds of 400, after which the calendar repeats.
    let days = days + 719468;
    let (round, day) = (days.div_euclid(146097), days.rem_euclid(146097));
    let year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (year, month) = if month < 10 { (year, month + 3) } else { (year + 1, month - 9) };
    let year = round * 400 + year;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", second / 3600, second / 60 % 60, second % 60)
}
