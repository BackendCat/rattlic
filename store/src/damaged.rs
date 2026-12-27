//! File contents that cannot be recovered, and the last readable version of each path.

use crate::check::merged;
use crate::error::Error;
use crate::folder::{Found, Packs, Repository, Snapshots};
use crate::verified::{Candidate, Evidence, replace};
use crate::work::in_parallel;
use repository::{Blob, Content, Fault, Id, Index, Kind, Pack, readable};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct History {
    hurt: bool,
    copy: Option<usize>,
}

/// Only regular files with a known failed occurrence. Unknown parts of the listing are separate.
pub struct Damaged {
    snapshots: Snapshots,
    files: BTreeMap<PathBuf, History>,
    pub faults: Vec<Error>,
    /// An unreadable or ambiguous directory. Identical subtrees at this path are reported once.
    pub gaps: Vec<(PathBuf, String, Error)>,
    pub changed: bool,
}

impl Damaged {
    pub fn snapshots(&self) -> &Snapshots {
        &self.snapshots
    }

    /// One row per path, with the newest snapshot that passed the content check, if any.
    pub fn affected(&self) -> impl Iterator<Item = (&Path, Option<&Found>)> {
        self.files.iter().map(|(path, history)| (path.as_path(), history.copy.map(|at| &self.snapshots.found[at])))
    }
}

impl Repository {
    /// Read all packs, including those omitted from a surviving index. A bad pack can still hold good bytes.
    pub fn damaged(&self) -> Damaged {
        let listing = self.listing();
        let (snapshots, names) = self.listed_snapshots();
        let mut faults = Vec::new();
        self.check_keys(&mut faults);
        let (index, data) = self.checked_pieces(&mut faults);
        let mut files: BTreeMap<PathBuf, History> = BTreeMap::new();
        let mut gaps = Vec::new();
        let mut seen = BTreeSet::new();
        let mut reader = Packs::new(self);
        // Later visits to the same tree here could only add an older occurrence.
        // A second mount point or a different ambiguity in an ancestor is a different visit.
        for (at, found) in snapshots.found.iter().enumerate().rev() {
            let mut stack = vec![(PathBuf::from("/"), found.snapshot.tree, false)];
            while let Some((folder, tree, ambiguous)) = stack.pop() {
                if !seen.insert((folder.clone(), tree, ambiguous)) {
                    continue;
                }
                let mut problems = Vec::new();
                let entries = readable(&mut reader, &index, &tree, &mut problems);
                for (_, problem) in problems {
                    if let Fault::Odd(_, odd) = &problem {
                        for name in odd.iter().filter_map(|entry| entry.file_name()) {
                            files.entry(folder.join(OsStr::from_bytes(name))).or_default().hurt = true;
                        }
                    }
                    gaps.push((folder.clone(), found.id.clone(), Error::from(problem)));
                }
                for node in entries.nodes {
                    let path = folder.join(OsStr::from_bytes(&node.name));
                    let uncertain = ambiguous || entries.twice.contains(&node.name);
                    match node.content {
                        Content::Folder(child) => stack.push((path, child, uncertain)),
                        Content::File(pieces) => {
                            let history = files.entry(path).or_default();
                            let mut file = Candidate::new(&pieces);
                            let whole = !uncertain
                                && pieces.iter().all(|id| data.get(id).is_some_and(|piece| file.take(piece)))
                                && file.whole(node.size);
                            history.hurt |= !whole;
                            if replace(history.copy, at, whole) {
                                history.copy = Some(at);
                            }
                        }
                        Content::Link(_) | Content::Special => {}
                    }
                }
            }
        }
        files.retain(|_, history| history.hurt);
        let changed = self.listing() != listing || !self.snapshot_names().is_ok_and(|after| after == names);
        Damaged { snapshots, files, faults, gaps, changed }
    }

    fn checked_pieces(&self, faults: &mut Vec<Error>) -> (Index, HashMap<Id, Evidence>) {
        let mut packs = merged(self.readable_packs(faults));
        let extra = self.unlisted_packs(&packs, faults);
        packs.extend(extra.into_iter().map(|id| Pack { id, blobs: Vec::new() }));
        let checked = in_parallel(&packs, || Packs::new(self), |reader, indexed| {
            let mut pack = Pack { id: indexed.id, blobs: indexed.blobs.clone() };
            // The surviving index can omit just one entry in a pack. Conversely, with a
            // damaged header an indexed offset may be the only way to read a piece.
            let mut problem = None;
            match reader.header(&pack.id) {
                Ok((header, _)) => {
                    let key = |b: &Blob| (b.offset, b.kind == Kind::Data, b.id, b.length, b.plain_length);
                    pack.blobs.sort_unstable_by_key(key);
                    pack.blobs.dedup();
                    if pack.blobs.is_empty() {
                        pack.blobs = header;
                    } else if pack.blobs != header {
                        problem = Some(Error::Damaged(self.pack_path(&pack.id), "its header and an index file differ"));
                        pack.blobs.extend(header);
                        pack.blobs.sort_unstable_by_key(key);
                        pack.blobs.dedup();
                    }
                }
                Err(fault) => problem = Some(fault),
            }
            let mut data = Vec::new();
            reader.check_bytes(&pack, |blob, opened| {
                if blob.kind == Kind::Data {
                    data.push((*opened.id(), Evidence::of(opened)));
                }
            }, |fault| {
                problem.get_or_insert(fault);
            });
            (pack, data, problem)
        });
        drop(packs);
        let mut places = Vec::new();
        let mut data = HashMap::new();
        for (pack, pieces, problem) in checked {
            places.push(pack);
            data.extend(pieces);
            faults.extend(problem);
        }
        (Index::new(&places), data)
    }
}
