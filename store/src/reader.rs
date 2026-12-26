//! Read-only capabilities. Never expose the underlying Repository, even by reference.

use crate::error::{Error, hex};
use crate::folder::{Found, Packs, Repository, Snapshots, Top, names};
use crate::list::{Entry, children};
use crate::listing::WholeIndex;
use crate::transfer::{check_size, transfer};
use repository::{Content, Keys, Named, Node, complete};
use std::io;
use std::ops::ControlFlow;
use std::path::Path;

pub struct Reader(Repository);

pub use crate::answers::{Answer, Page, Pages, Receipt};
pub use crate::read_error::ReadError;

pub struct Catalog {
    /// Oldest first.
    pub found: Vec<Found>,
    /// Includes unreadable names. Sorted by full id.
    pub ids: Vec<String>,
}

fn reasons(faults: Vec<Error>) -> Vec<ReadError> {
    faults.into_iter().map(ReadError::new).collect()
}

impl Reader {
    pub fn open(folder: &Path, password: &[u8]) -> Result<Reader, ReadError> {
        Repository::open(folder, password).map(Reader).map_err(ReadError::new)
    }

    pub fn with_key(folder: &Path, keys: Keys) -> Result<Reader, ReadError> {
        Repository::with_key(folder, keys).map(Reader).map_err(ReadError::new)
    }

    pub fn snapshots(&self) -> Answer<Catalog> {
        let Snapshots { found, ids, unfinished, mut faults } = self.0.snapshots();
        let mut read: Vec<&str> = found.iter().map(|item| item.id.as_str()).collect();
        read.sort_unstable();
        match names(&self.0.folder.join("snapshots")) {
            Ok(mut now) => {
                let odd = faults.iter().filter_map(|error| match error {
                    Error::OddName(path) => Some(path),
                    _ => None,
                });
                now.unfinished.extend(now.left_behind);
                now.unfinished.sort();
                if !now.ids.iter().map(|id| hex(id)).eq(ids.iter().cloned())
                    || now.unfinished != unfinished || !now.others.iter().eq(odd)
                {
                    faults.push(Error::Changed);
                }
            }
            Err(error) => faults.push(error),
        }
        let whole = complete(ids.concat().as_bytes(), read.concat().as_bytes(), unfinished.len(), faults.len());
        let catalog = Catalog { found, ids };
        if whole {
            Answer::Complete(catalog)
        } else {
            faults.extend(unfinished.into_iter().map(Error::UnfinishedSnapshot));
            if faults.is_empty() {
                faults.push(Error::Changed);
            }
            Answer::Partial(catalog, reasons(faults))
        }
    }

    /// The immediate children only. Callers must choose a positive page size.
    pub fn tree(&self, id: &str, path: &Path, limit: usize) -> Result<Answer<Pages>, ReadError> {
        if limit == 0 {
            return Err(ReadError::new(Error::Reading(path.to_path_buf(), "zero page size".to_string())));
        }
        Ok(match self.folder(id, path)? {
            Answer::Complete(nodes) => Answer::Complete(Pages { nodes, limit }),
            Answer::Partial(nodes, faults) => Answer::Partial(Pages { nodes, limit }, faults),
        })
    }

    /// Every immediate child in stored order. A damaged listing can still have readable children.
    pub fn folder(&self, id: &str, path: &Path) -> Result<Answer<Vec<Node>>, ReadError> {
        let found = self.0.snapshot(id).map_err(ReadError::new)?;
        let mut faults = Vec::new();
        let WholeIndex { index, unread, .. } = self.0.whole_index(&mut faults);
        let tree = match self.0.read_top(&found, path, &index).map_err(ReadError::new)? {
            Top::Tree(tree) => tree,
            Top::One(node) => match node.content {
                Content::Folder(tree) => tree,
                _ => return Err(ReadError::new(Error::Reading(path.to_path_buf(), "expected a folder".to_string()))),
            },
        };
        let nodes = children(&mut Packs::new(&self.0), &index, &tree, path, &mut faults);
        if !faults.is_empty() {
            faults.extend(unread);
        }
        Ok(Answer::new(nodes, reasons(faults)))
    }

    /// Logical file sizes from metadata. Breaking early always leaves a partial answer.
    pub fn inventory(
        &self,
        id: &str,
        from: &Path,
        mut tell: impl FnMut(Entry) -> ControlFlow<()>,
    ) -> Result<Answer<()>, ReadError> {
        let found = self.0.snapshot(id).map_err(ReadError::new)?;
        let faults = self.0.walk(&found, from, |path, node, index, faults| {
            let step = tell(Entry::new(path, node, index, faults));
            if step.is_break() {
                faults.push(Error::Reading(path.to_path_buf(), "consumer stopped".to_string()));
            }
            step
        }).map_err(ReadError::new)?;
        Ok(Answer::new((), reasons(faults)))
    }

    /// A prefix is provisional. On any error discard it, even if the byte count looks right.
    pub fn stream(
        &self,
        id: &str,
        path: &Path,
        take: impl FnMut(&Named) -> io::Result<()>,
    ) -> Result<Receipt, ReadError> {
        let found = self.0.snapshot(id).map_err(ReadError::new)?;
        let index = self.0.whole_index(&mut Vec::new()).index;
        if let Top::One(node) = self.0.read_top(&found, path, &index).map_err(ReadError::new)?
            && let Content::File(pieces) = node.content
        {
            transfer(&mut Packs::new(&self.0), &index, &pieces, |size| check_size(node.size, size), take)
                .map(Receipt)
                .map_err(|why| ReadError::new(Error::Reading(path.to_path_buf(), why)))
        } else {
            Err(ReadError::new(Error::Reading(path.to_path_buf(), "expected a regular file".to_string())))
        }
    }
}
