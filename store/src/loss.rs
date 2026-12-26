//! What the snapshots staying in one group cover. Read them all before comparing any of the others.

use crate::error::{Error, hex};
use crate::folder::Packs;
use repository::{Content, Fault, Id, Index, Kind, open_tree, plan, repeated_name, size_of};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use steps::Loss;

const EXAMPLES: usize = 3;

#[derive(Default)]
pub(crate) struct Coverage {
    largest: HashMap<OsString, u64>,
    // Candidates are read newest first. A shared subtree therefore needs only its first visit.
    last: BTreeMap<PathBuf, Id>,
    contents: BTreeSet<Vec<Id>>,
    // Equal trees at different paths can lose different files.
    measured: BTreeMap<(PathBuf, Id), Measured>,
}

#[derive(Clone)]
pub struct Measured {
    pub loss: Loss,
    pub examples: Vec<PathBuf>,
}

enum Work {
    Enter(PathBuf, Id),
    Leave(PathBuf, Id, Measured),
}

impl Coverage {
    pub(crate) fn measure(&mut self, reader: &mut Packs, index: &Index, root: Id, candidate: Option<Id>) -> Result<Measured, Error> {
        let mut waiting = vec![Work::Enter(PathBuf::from("/"), root)];
        let mut total = Measured::empty();
        while let Some(work) = waiting.pop() {
            reader.repository.go_on()?;
            let (folder, tree) = match work {
                Work::Leave(folder, tree, mut parent) => {
                    parent.add(&total)?;
                    self.measured.insert((folder, tree), total);
                    total = parent;
                    continue;
                }
                Work::Enter(folder, tree) => (folder, tree),
            };
            if let Some(known) = self.measured.get(&(folder.clone(), tree)) {
                total.add(known)?;
                continue;
            }

            let listing = open_tree(reader, index, &tree)?;
            if !listing.odd.is_empty() {
                return Err(Fault::Odd(tree, listing.odd).into());
            }
            if let Some(name) = repeated_name(&listing.nodes) {
                return Err(Fault::Repeated(tree, name).into());
            }
            waiting.push(Work::Leave(folder.clone(), tree, total));
            total = Measured::empty();
            for node in listing.nodes {
                let path = folder.join(OsStr::from_bytes(&node.name));
                match node.content {
                    Content::Folder(child) => waiting.push(Work::Enter(path, child)),
                    Content::Link(_) | Content::Special => {}
                    Content::File(blobs) => {
                        let pieces = plan(&blobs, index).map_err(|missing| Error::unlisted(Kind::Data, &missing.blob))?;
                        let size = size_of(&pieces);
                        if node.size.is_some_and(|written| written != size) {
                            return Err(Fault::WrongSize(tree, node.name).into());
                        }
                        let replacement = if let Some(id) = candidate {
                            let largest = self.largest.get(path.as_os_str()).copied();
                            if largest.is_none() {
                                self.last.entry(path.clone()).or_insert(id);
                            }
                            if self.contents.contains(&blobs) { Some(size) } else { largest }
                        } else {
                            let largest = self.largest.entry(path.as_os_str().to_owned()).or_default();
                            *largest = (*largest).max(size);
                            self.contents.insert(blobs);
                            Some(size)
                        };
                        total.file(path, size, replacement)?;
                    }
                }
            }
        }
        Ok(total)
    }
}

/// Regular file paths that have no surviving copy in this group.
pub struct Disappearing {
    pub host: Vec<u8>,
    pub paths: Vec<Vec<u8>>,
    pub files: BTreeMap<PathBuf, String>,
    pub unreadable: Vec<(String, bool)>,
}

impl Coverage {
    /// For named removals we also want the readable part of damaged trees. No size or data checks here.
    /// For automatic expiry only the candidates saved at the last look need this second visit.
    pub(crate) fn paths(
        &mut self, reader: &mut Packs, index: &Index, root: Id, id: Id, stays: bool,
        seen: &mut BTreeSet<(PathBuf, Id)>,
    ) -> Result<(), Error> {
        let mut waiting = vec![(PathBuf::from("/"), root)];
        let mut fault = None;
        while let Some((folder, tree)) = waiting.pop() {
            reader.repository.go_on()?;
            if !seen.insert((folder.clone(), tree)) {
                continue;
            }
            let listing = match open_tree(reader, index, &tree) {
                Ok(listing) => listing,
                Err(error) => {
                    fault = Some(error.into());
                    continue;
                }
            };
            if !listing.odd.is_empty() {
                fault = Some(Fault::Odd(tree, listing.odd).into());
            } else if let Some(name) = repeated_name(&listing.nodes) {
                fault = Some(Fault::Repeated(tree, name).into());
            }
            for node in listing.nodes {
                let path = folder.join(OsStr::from_bytes(&node.name));
                match node.content {
                    Content::Folder(child) => waiting.push((path, child)),
                    Content::File(_) if stays => { self.last.remove(&path); }
                    Content::File(_) => { self.last.entry(path).or_insert(id); }
                    Content::Link(_) | Content::Special => {}
                }
            }
        }
        if let Some(error) = fault {
            seen.clear();
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn report(self, host: Vec<u8>, paths: Vec<Vec<u8>>, unreadable: Vec<(String, bool)>) -> Disappearing {
        let files = self.last.into_iter().map(|(path, id)| (path, hex(&id))).collect();
        Disappearing { host, paths, files, unreadable }
    }

    pub(crate) fn has_paths(&self) -> bool {
        !self.last.is_empty()
    }
}

impl Measured {
    fn empty() -> Measured {
        Measured { loss: Loss { files: 0, bytes: 0, lost_files: 0, lost_bytes: 0 }, examples: Vec::new() }
    }

    fn file(&mut self, path: PathBuf, size: u64, replacement: Option<u64>) -> Result<(), Error> {
        increase(&mut self.loss.files, 1)?;
        increase(&mut self.loss.bytes, size)?;
        let missing = size.saturating_sub(replacement.unwrap_or(0));
        if replacement.is_none() {
            increase(&mut self.loss.lost_files, 1)?;
        }
        increase(&mut self.loss.lost_bytes, missing)?;
        if (replacement.is_none() || missing > 0) && self.examples.len() < EXAMPLES {
            self.examples.push(path);
        }
        Ok(())
    }

    fn add(&mut self, other: &Measured) -> Result<(), Error> {
        increase(&mut self.loss.files, other.loss.files)?;
        increase(&mut self.loss.bytes, other.loss.bytes)?;
        increase(&mut self.loss.lost_files, other.loss.lost_files)?;
        increase(&mut self.loss.lost_bytes, other.loss.lost_bytes)?;
        self.examples.extend(other.examples.iter().take(EXAMPLES - self.examples.len()).cloned());
        Ok(())
    }
}

fn increase(total: &mut u64, more: u64) -> Result<(), Error> {
    *total = total.checked_add(more).ok_or(Error::TooMuchToCount)?;
    Ok(())
}
