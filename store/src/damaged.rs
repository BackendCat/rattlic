//! File contents that cannot be recovered, and the last readable version of each path.

use crate::check::merged;
use crate::error::{Error, hex};
use crate::open_folder::{Identity, OpenFolder};
use crate::transfer::{check_size, transfer};
use crate::folder::{Found, Packs, Repository, Snapshots, names};
use crate::verified::{Candidate, Evidence, replace};
use crate::work::in_parallel;
use repository::{Blob, Content, Fault, Id, Index, Kind, Pack, readable};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct History {
    hurt: bool,
    copy: Option<CopyAt>,
}

struct CopyAt {
    at: usize,
    pieces: Vec<Id>,
    size: Option<u64>,
}

/// Only regular files with a known failed occurrence. Unknown parts of the listing are separate.
pub struct Damaged<'a> {
    repository: &'a Repository,
    index: Index,
    snapshots: Snapshots,
    files: BTreeMap<PathBuf, History>,
    pub faults: Vec<Error>,
    /// An unreadable or ambiguous directory. Identical subtrees at this path are reported once.
    pub gaps: Vec<(PathBuf, String, Error)>,
    changed: bool,
}

impl Damaged<'_> {
    pub fn snapshots(&self) -> &Snapshots {
        &self.snapshots
    }

    /// One row per path, with the newest snapshot that passed the content check, if any.
    pub fn affected(&self) -> impl Iterator<Item = (&Path, Option<&Found>)> {
        self.files.iter().map(|(path, history)| (path.as_path(), history.copy.as_ref().map(|copy| &self.snapshots.found[copy.at])))
    }
}

impl Repository {
    /// Read all packs, including those omitted from a surviving index. A bad pack can still hold good bytes.
    pub fn damaged(&self) -> Damaged<'_> {
        // An unfinished name counts too, since a copy into the repository may be under way.
        // Without the folder, pack headers still lead to the files.
        let index_names = || names(&self.folder.join("index")).ok();
        let before = index_names();
        let (snapshots, snapshot_names) = self.listed_snapshots();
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
                            if replace(history.copy.as_ref().map(|copy| copy.at), at, whole) {
                                history.copy = Some(CopyAt { at, pieces, size: node.size });
                            }
                        }
                        Content::Link(_) | Content::Special => {}
                    }
                }
            }
        }
        files.retain(|_, history| history.hurt);
        let changed = index_names() != before || !self.snapshot_names().is_ok_and(|after| after == snapshot_names);
        Damaged { repository: self, index, snapshots, files, faults, gaps, changed }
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

impl Damaged<'_> {
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// Fixed-width snapshot ids bind the trees. NUL terminates each raw path, which cannot contain NUL.
    pub fn selection(&self) -> Option<String> {
        if self.changed {
            return None;
        }
        let mut bytes = Vec::new();
        for (path, found) in self.affected() {
            if let Some(found) = found {
                bytes.extend_from_slice(found.id.as_bytes());
                bytes.extend_from_slice(path.as_os_str().as_bytes());
                bytes.push(0);
            }
        }
        (!bytes.is_empty()).then(|| hex(&sha256::sha256(&bytes)))
    }

    /// Save only the verified selections of this scan. Reopen the bytes before publishing each file.
    pub fn save(&self, digest: &str, target: &Path) -> Result<usize, String> {
        if self.selection().as_deref() != Some(digest) {
            return Err("the selection changed or the digest is wrong. Run damaged again and inspect the list".to_string());
        }
        let mut reader = Packs::new(self.repository);
        let mut made = BTreeMap::new();
        let mut count = 0;
        self.repository.recover_into(target, |root| {
            for (path, history) in &self.files {
                let Some(copy) = &history.copy else { continue };
                let snapshot = &self.snapshots.found[copy.at].id;
                let relative = Path::new(snapshot).join(path.strip_prefix("/").unwrap());
                let mut write = || {
                    let parent = parent_of(root, relative.parent().unwrap(), &mut made).map_err(|error| error.to_string())?;
                    let name = Path::new(relative.file_name().unwrap());
                    // Only full snapshot ids go here. No selected name can be mistaken for a partial file.
                    let staged = Path::new(".file.incomplete");
                    let mut file = root.stage_version(staged).map_err(|error| error.to_string())?;
                    let identity = Identity::of(&file.metadata().map_err(|error| error.to_string())?);
                    transfer(&mut reader, &self.index, &copy.pieces, |size| check_size(copy.size, size),
                             |piece| file.write_all(piece.bytes()))?;
                    file.sync_all().map_err(|error| error.to_string())?;
                    root.publish_into(staged, &parent, name, identity).map_err(|error| error.to_string())
                };
                write().map_err(|error| format!("{}: {error}", crate::quoted(relative.as_os_str().as_bytes())))?;
                count += 1;
            }
            Ok(())
        })?;
        Ok(count)
    }
}

/// Directories may be shared only when this run made them and the same directory is still there.
fn parent_of(root: &OpenFolder, path: &Path, made: &mut BTreeMap<PathBuf, Identity>) -> io::Result<OpenFolder> {
    let mut folder = root.folder(Path::new("."))?;
    let mut here = PathBuf::new();
    for part in path.components() {
        let name = Path::new(part.as_os_str());
        here.push(name);
        if let Some(expected) = made.get(&here) {
            folder = folder.folder(name)?;
            if folder.identity()? != *expected {
                return Err(io::Error::other("a folder was exchanged"));
            }
        } else {
            folder.make_folder(name, 0o700)?;
            folder = folder.folder(name)?;
            made.insert(here.clone(), folder.identity()?);
        }
    }
    Ok(folder)
}
