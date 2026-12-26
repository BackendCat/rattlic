//! Read-only capabilities. Never expose the underlying Repository, even by reference.

use crate::error::{Error, hex};
use crate::folder::{Found, Packs, Repository, Snapshots, Top, names};
use crate::list::{Entry, children};
use crate::listing::WholeIndex;
use crate::transfer::{check_size, transfer};
use repository::{Content, Keys, Named, Node, complete, page};
use std::io;
use std::ops::ControlFlow;
use std::path::Path;

pub struct Reader(Repository);

/// The known part stays available, even when a damaged entry would otherwise hide its siblings.
pub enum Answer<T> {
    Complete(T),
    Partial(T, Vec<Error>),
}

impl<T> Answer<T> {
    fn new(value: T, faults: Vec<Error>) -> Self {
        if faults.is_empty() { Answer::Complete(value) } else { Answer::Partial(value, faults) }
    }

    pub fn require(self) -> Result<T, Vec<Error>> {
        match self {
            Answer::Complete(value) => Ok(value),
            Answer::Partial(_, faults) => Err(faults),
        }
    }
}

pub struct Catalog {
    /// Oldest first.
    pub found: Vec<Found>,
    /// Includes unreadable names. Sorted by full id.
    pub ids: Vec<String>,
}

/// One decoded directory. A page borrows it. No re-read on a page turn.
pub struct Pages {
    nodes: Vec<Node>,
    limit: usize,
}

impl Pages {
    /// The offset is an entry number, starting at zero.
    pub fn page(&self, start: usize) -> Option<&[Node]> {
        page(&self.nodes, start, self.limit)
    }
}

impl Reader {
    pub fn open(folder: &Path, password: &[u8]) -> Result<Reader, Error> {
        Repository::open(folder, password).map(Reader)
    }

    pub fn with_key(folder: &Path, keys: Keys) -> Result<Reader, Error> {
        Repository::with_key(folder, keys).map(Reader)
    }

    pub fn snapshots(&self) -> Answer<Catalog> {
        let Snapshots { found, ids, unfinished, mut faults } = self.0.snapshots();
        let mut read: Vec<&str> = found.iter().map(|item| item.id.as_str()).collect();
        read.sort_unstable();
        match names(&self.0.folder.join("snapshots")) {
            Ok(now) if now.ids.iter().map(|id| hex(id)).eq(ids.iter().cloned())
                && now.others.is_empty() && now.unfinished.len() + now.left_behind.len() == unfinished.len() => {}
            Ok(_) => faults.push(Error::Changed),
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
            Answer::Partial(catalog, faults)
        }
    }

    /// The immediate children only. Callers must choose a positive page size.
    pub fn tree(&self, id: &str, path: &Path, limit: usize) -> Result<Answer<Pages>, Error> {
        if limit == 0 {
            return Err(Error::Reading(path.to_path_buf(), "zero page size".to_string()));
        }
        let found = self.0.snapshot(id)?;
        let mut faults = Vec::new();
        let WholeIndex { index, unread, .. } = self.0.whole_index(&mut faults);
        let tree = match self.0.top(&found, path, &index)? {
            Top::Tree(tree) => tree,
            Top::One(node) => match node.content {
                Content::Folder(tree) => tree,
                _ => return Err(Error::Reading(path.to_path_buf(), "expected a folder".to_string())),
            },
        };
        let nodes = children(&mut Packs::new(&self.0), &index, &tree, path, &mut faults);
        if !faults.is_empty() {
            faults.extend(unread);
        }
        Ok(Answer::new(Pages { nodes, limit }, faults))
    }

    /// Logical file sizes from metadata. Breaking early always leaves a partial answer.
    pub fn inventory(
        &self,
        id: &str,
        from: &Path,
        mut tell: impl FnMut(Entry) -> ControlFlow<()>,
    ) -> Result<Answer<()>, Error> {
        let found = self.0.snapshot(id)?;
        let faults = self.0.walk(&found, from, |path, node, index, faults| {
            let step = tell(Entry::describe(path, node, index, Some(faults)));
            if step.is_break() {
                faults.push(Error::Reading(path.to_path_buf(), "consumer stopped".to_string()));
            }
            step
        })?;
        Ok(Answer::new((), faults))
    }

    /// A prefix is provisional. On any error discard it, even if the byte count looks right.
    pub fn stream(
        &self,
        id: &str,
        path: &Path,
        take: impl FnMut(&Named) -> io::Result<()>,
    ) -> Result<u64, Error> {
        let found = self.0.snapshot(id)?;
        let index = self.0.whole_index(&mut Vec::new()).index;
        if let Top::One(node) = self.0.top(&found, path, &index)?
            && let Content::File(pieces) = node.content
        {
            transfer(&mut Packs::new(&self.0), &index, &pieces, |size| check_size(node.size, size), take)
                .map_err(|why| Error::Reading(path.to_path_buf(), why))
        } else {
            Err(Error::Reading(path.to_path_buf(), "expected a regular file".to_string()))
        }
    }
}
