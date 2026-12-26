//! Distinct contents at one or more literal snapshot paths. No search of unrelated subtrees.

use crate::error::{Error, hex};
use crate::folder::{Packs, Repository, Snapshots, names};
use crate::open_folder::{Identity, OpenFolder};
use crate::quoted;
use crate::transfer::transfer;
use repository::{Blob, Content, Id, Index, Kind, Node, Tree, account, complete, matching, open_tree};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Positions in Snapshots::found, oldest first. A return to the same bytes extends the interval.
pub struct FileVersion {
    pub first: usize,
    pub last: usize,
    pub path: PathBuf,
    pub size: Option<u64>,
    pub id: String,
    pub problem: Option<String>,
    pieces: Vec<Id>,
    stated_sizes: BTreeSet<u64>,
}

impl FileVersion {
    /// A usable copy need not match the size recorded in its latest snapshot.
    pub fn conflicting_sizes(&self) -> bool {
        self.stated_sizes.len() > 1
    }
}

pub struct Versions {
    pub copies: Vec<FileVersion>,
    pub faults: Vec<String>,
    pub complete: bool,
    index: Index,
}

struct Lookup<'a> {
    reader: Packs<'a>,
    index: &'a Index,
    // Keep the matches only. A shared folder at the end of many different paths can be large.
    entries: BTreeMap<(Id, Vec<u8>), Arc<Vec<Node>>>,
}

impl Lookup<'_> {
    fn entries(&mut self, tree: Id, name: &[u8], faults: &mut Vec<String>) -> Result<Arc<Vec<Node>>, Error> {
        let key = (tree, name.to_vec());
        if let Some(found) = self.entries.get(&key) {
            return Ok(Arc::clone(found));
        }
        let Tree { nodes, odd } = open_tree(&mut self.reader, self.index, &tree)?;
        if !odd.is_empty() {
            faults.push(Error::from(repository::Fault::Odd(tree, odd)).to_string());
        }
        let found = Arc::new(matching(nodes, name));
        self.entries.insert(key, Arc::clone(&found));
        Ok(found)
    }

    /// Resolve a link against its containing directory, never against the live file system.
    fn files(&mut self, root: Id, path: &Path, faults: &mut Vec<String>) -> Result<Arc<Vec<Node>>, String> {
        let mut folders = vec![root];
        let mut pending = parts(path.as_os_str().as_bytes(), false);
        let mut links = 0;
        while let Some((name, in_link)) = pending.pop() {
            if name == b"." {
                continue;
            }
            if name == b".." {
                if folders.len() == 1 {
                    return Err("path goes above the snapshot root".to_string());
                }
                folders.pop();
                continue;
            }
            let tree = *folders.last().unwrap();
            let found = self.entries(tree, &name, faults).map_err(|e| e.to_string())?;
            if found.is_empty() {
                // A missing child of a resolved directory link is an ordinary absence.
                if in_link {
                    return Err("link target absent from the snapshot".to_string());
                }
                return Ok(found);
            }
            if found.len() != 1 {
                let error = Error::RepeatedName(hex(&tree), name).to_string();
                if !pending.is_empty() {
                    return Err(error);
                }
                faults.push(error);
                return Ok(found);
            }
            match &found[0].content {
                Content::File(_) if pending.is_empty() => return Ok(found),
                Content::Folder(id) => folders.push(*id),
                Content::Link(to) => {
                    links += 1;
                    if links > 40 || to.is_empty() || to.contains(&0) {
                        return Err("invalid link or more than 40 links".to_string());
                    }
                    if to.starts_with(b"/") {
                        folders.truncate(1);
                    }
                    if to.ends_with(b"/") {
                        pending.push((b".".to_vec(), true));
                    }
                    pending.extend(parts(to, true));
                }
                _ => return Err("expected a regular file or a folder on the way".to_string()),
            }
        }
        Err("a folder, expected a regular file".to_string())
    }
}

fn parts(path: &[u8], in_link: bool) -> Vec<(Vec<u8>, bool)> {
    path.split(|b| *b == b'/').rev().filter(|part| !part.is_empty()).map(|part| (part.to_vec(), in_link)).collect()
}

impl Repository {
    /// Compare all snapshot times and ordered blob ids. A bad tree cannot suppress other roots.
    pub fn versions(&self, snapshots: &Snapshots, paths: &[&Path], read_data: bool) -> Versions {
        let mut errors = Vec::new();
        let mut packs = self.readable_packs(&mut errors);
        let unlisted = self.unlisted_packs(&packs, &mut errors);
        packs.extend(self.described(&unlisted, &mut errors));
        // Repository::index reads data to settle conflicting lengths. Here only --read-data may do so.
        let mut ends = BTreeMap::<Id, u64>::new();
        for pack in &packs {
            let end = ends.entry(pack.id).or_default();
            for blob in &pack.blobs {
                *end = (*end).max(blob.offset.saturating_add(u64::from(blob.length)));
            }
        }
        let index = Index::new(&packs);
        drop(packs);
        let mut faults: Vec<String> = errors.iter().chain(&snapshots.faults).map(Error::to_string).collect();
        let mut lookup = Lookup { reader: Packs::new(self), index: &index, entries: BTreeMap::new() };
        let mut rows = Vec::new();
        let mut copies: Vec<FileVersion> = Vec::new();
        let mut read = Vec::new();
        for (i, found) in snapshots.found.iter().enumerate() {
            for &path in paths {
                let entries = match lookup.files(found.snapshot.tree, path, &mut faults) {
                    Ok(entries) => entries,
                    Err(error) => {
                        faults.push(format!("{} in {}: {error}", quoted(path.as_os_str().as_bytes()), found.id));
                        continue;
                    }
                };
                for node in entries.iter() {
                    let Content::File(pieces) = &node.content else { continue };
                    let row = account(&mut rows, pieces.clone());
                    if row == copies.len() {
                        copies.push(FileVersion {
                            first: i, last: i, path: path.to_path_buf(), size: None, stated_sizes: BTreeSet::new(),
                            id: hex(&sha256::sha256(&pieces.iter().flatten().copied().collect::<Vec<_>>())), problem: None, pieces: Vec::new(),
                        });
                    }
                    let copy = &mut copies[row];
                    if let Some(size) = node.size && copy.stated_sizes.insert(size) {
                        if let Some(first) = copy.size {
                            faults.push(format!("{} in {}: sizes {first} and {size} for the same pieces", copy.id, found.id));
                        }
                        copy.size = (copy.stated_sizes.len() == 1).then_some(size);
                    }
                    copy.last = i;
                    copy.path = path.to_path_buf();
                }
            }
            read.push(found.id.as_str());
        }
        drop(lookup);
        let mut reader = Packs::new(self);
        let mut headers = BTreeMap::new();
        for (copy, pieces) in copies.iter_mut().zip(rows) {
            copy.pieces = pieces;
            let check = if read_data {
                transfer(&mut reader, &index, &copy.pieces, |size| check_size(copy, size), |_| Ok(()))
            } else {
                inspect(&mut reader, &index, copy, &ends, &mut headers)
            };
            match check {
                Ok(size) => copy.size = Some(size),
                Err(error) => {
                    faults.push(format!("{}: {error}", copy.id));
                    copy.problem = Some(error);
                }
            }
        }
        copies.sort_by_key(|copy| std::cmp::Reverse(copy.last));
        match names(&self.folder.join("snapshots")) {
            Ok(now) if now.ids.iter().map(|id| hex(id)).eq(snapshots.ids.iter().cloned())
                && now.others.is_empty() && now.unfinished.is_empty() && now.left_behind.is_empty() => {}
            Ok(_) => faults.push("snapshot listing changed or has unfinished or unknown names".to_string()),
            Err(error) => faults.push(error.to_string()),
        }
        // Names are exactly 64 hex digits. Compare the whole list, including multiplicities.
        read.sort_unstable();
        let complete = complete(snapshots.ids.concat().as_bytes(), read.concat().as_bytes(), snapshots.unfinished.len(), faults.len());
        Versions { copies, faults, complete, index }
    }
}

/// A header is evidence of a place, never evidence that the bytes are still good.
fn inspect(
    reader: &mut Packs,
    index: &Index,
    copy: &FileVersion,
    ends: &BTreeMap<Id, u64>,
    headers: &mut BTreeMap<Id, Result<BTreeMap<u64, Blob>, String>>,
) -> Result<u64, String> {
    let mut size = 0u64;
    for id in &copy.pieces {
        let mut problem = None;
        let mut length = None;
        for place in index.find(Kind::Data, id) {
            if !headers.contains_key(&place.pack) {
                let header = reader.sound_header_after(&place.pack, ends[&place.pack])
                    .map(|blobs| blobs.into_iter().map(|blob| (blob.offset, blob)).collect())
                    .map_err(|e| e.to_string());
                headers.insert(place.pack, header);
            }
            match &headers[&place.pack] {
                Ok(header) if header.get(&place.blob.offset) == Some(&place.blob) => {
                    let bytes = place.blob.opened_length();
                    if length.is_some_and(|n| n != bytes) {
                        return Err(Error::TwoLengths(hex(id)).to_string());
                    }
                    length = Some(bytes);
                }
                Ok(_) => problem = Some(format!("pack {} disagrees with its index", hex(&place.pack))),
                Err(error) => problem = Some(error.clone()),
            }
        }
        let bytes = length.ok_or_else(|| problem.unwrap_or_else(|| format!("piece {} has no place", hex(id))))?;
        size = size.checked_add(u64::from(bytes)).ok_or("file size overflow")?;
    }
    check_size(copy, size)
}

fn check_size(copy: &FileVersion, size: u64) -> Result<u64, String> {
    // If snapshots disagree, keep a recoverable version only when a stated size fits.
    if copy.conflicting_sizes() && !copy.stated_sizes.contains(&size) {
        return Err(format!("no snapshot size agrees with the {size} bytes in the pieces"));
    }
    crate::transfer::check_size(copy.size, size)
}

impl Repository {
    /// Make the destination if necessary. Never follow a link at its last component.
    fn destination(&self, target: &Path) -> Result<OpenFolder, Error> {
        let above = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let parent = OpenFolder::at(above).map_err(|e| Error::File(above.to_path_buf(), e))?;
        let own = self.folders()?;
        let outside = |folder: &OpenFolder| {
            if folder.lies_in(|id| own.contains(&id)).map_err(|e| Error::File(target.to_path_buf(), e))? {
                return Err(Error::InsideRepository(target.to_path_buf()));
            }
            Ok(())
        };
        outside(&parent)?;
        let failed = |e| Error::File(target.to_path_buf(), e);
        if target == Path::new(".") {
            return Ok(parent);
        }
        let name = Path::new(target.file_name().ok_or_else(|| Error::TargetExists(target.to_path_buf()))?);
        match parent.make_folder(name, 0o700) {
            Ok(()) => parent.sync_names().map_err(failed)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(failed(e)),
        }
        let folder = parent.folder(name).map_err(failed)?;
        outside(&folder)?;
        Ok(folder)
    }

    /// The id is for selection only. Grouping never uses a prefix or even the digest.
    /// If the destination cannot be confirmed after the last attempt, report the names in the original folder.
    pub fn save_versions(&self, versions: &Versions, choice: &str, target: &Path) -> Result<Vec<(String, Result<PathBuf, String>)>, String> {
        if versions.copies.is_empty() {
            return Err("no versions to save at these paths".to_string());
        }
        let selected: Vec<_> = versions.copies.iter().filter(|copy| choice == "all" || copy.id == choice).collect();
        if selected.is_empty() || (choice != "all" && selected.len() != 1) {
            return Err("give one full version id from this list, or all".to_string());
        }
        let folder = self.destination(target).map_err(|e| e.to_string())?;
        let mut reader = Packs::new(self);
        let mut results = Vec::new();
        for copy in selected {
            let result = save(&mut reader, &versions.index, copy, &folder);
            results.push((copy.id.clone(), result));
        }
        // A move during a later copy can invalidate every path, including the first.
        let same = folder.identity().and_then(|held| target.symlink_metadata().map(|now| Identity::of(&now) == held));
        let reason = match same {
            Ok(true) => return Ok(results.into_iter().map(|(id, result)| (id, result.map(|name| target.join(name)))).collect()),
            Ok(false) => "a different folder or file is there now".to_string(),
            Err(error) => error.to_string(),
        };
        let path = quoted(target.as_os_str().as_bytes());
        let mut report = format!("cannot confirm the export folder {path}: {reason}\n\
            Look for the names below in the original folder. It may have moved. Check its contents before retrying.");
        for (id, result) in results {
            match result {
                Ok(name) => report.push_str(&format!("\nwritten: {id}  {}", quoted(name.as_os_str().as_bytes()))),
                Err(error) => report.push_str(&format!("\nmissing: {id}  {error}")),
            }
        }
        Err(report)
    }
}

fn save(reader: &mut Packs, index: &Index, copy: &FileVersion, folder: &OpenFolder) -> Result<PathBuf, String> {
    let staged = PathBuf::from(format!(".{}.incomplete", copy.id));
    let mut name = OsString::from(format!("{}-", &copy.id[..16]));
    let original = copy.path.file_name().unwrap();
    if name.as_bytes().len() + original.as_bytes().len() <= 255 {
        name.push(original);
    } else {
        name.push("file");
        if let Some(extension) = copy.path.extension() && extension.as_bytes().len() < 230 {
            name.push(".");
            name.push(extension);
        }
    }
    let name = PathBuf::from(name);
    let mut file = folder.stage_version(&staged).map_err(|e| e.to_string())?;
    let result = transfer(reader, index, &copy.pieces, |size| check_size(copy, size), |piece| file.write_all(piece.bytes()))
        .and_then(|_| file.sync_all().map_err(|e| e.to_string()))
        .and_then(|_| folder.publish_version(&staged, &name).map_err(|e| e.to_string()));
    if let Err(error) = result {
        folder.remove_file(&staged).map_err(|e| format!("{error}, could not remove {}: {e}", quoted(staged.as_os_str().as_bytes())))?;
        return Err(format!("{}: {error}", quoted(name.as_os_str().as_bytes())));
    }
    folder.sync_names().map_err(|e| format!("{} was made but the folder did not sync: {e}", quoted(name.as_os_str().as_bytes())))?;
    Ok(name)
}
