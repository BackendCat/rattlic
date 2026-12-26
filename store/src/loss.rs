//! What the snapshots staying in one group cover. Read them all before comparing any of the others.

use crate::error::Error;
use crate::folder::Packs;
use repository::{Content, Fault, Id, Index, Kind, open_tree, plan, repeated_name, size_of};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use steps::Loss;

const EXAMPLES: usize = 3;

#[derive(Default)]
pub(crate) struct Coverage {
    // A truncated file covers only an empty file.
    nonempty: BTreeMap<PathBuf, bool>,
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
    pub(crate) fn measure(&mut self, reader: &mut Packs, index: &Index, root: Id, stays: bool) -> Result<Measured, Error> {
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
                        let lost = if stays {
                            *self.nonempty.entry(path.clone()).or_default() |= size > 0;
                            self.contents.insert(blobs);
                            false
                        } else {
                            let covered = self.nonempty.get(&path).is_some_and(|&has_bytes| has_bytes || size == 0);
                            !covered && !self.contents.contains(&blobs)
                        };
                        total.file(path, size, lost)?;
                    }
                }
            }
        }
        Ok(total)
    }
}

impl Measured {
    fn empty() -> Measured {
        Measured { loss: Loss { files: 0, bytes: 0, lost_files: 0, lost_bytes: 0 }, examples: Vec::new() }
    }

    fn file(&mut self, path: PathBuf, size: u64, lost: bool) -> Result<(), Error> {
        increase(&mut self.loss.files, 1)?;
        increase(&mut self.loss.bytes, size)?;
        if lost {
            increase(&mut self.loss.lost_files, 1)?;
            increase(&mut self.loss.lost_bytes, size)?;
            if self.examples.len() < EXAMPLES {
                self.examples.push(path);
            }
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
