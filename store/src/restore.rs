use crate::error::{Error, entry};
use crate::folder::{Found, Packs, Repository, Top};
use crate::listing::WholeIndex;
use crate::open_folder::{Identity, OpenFolder};
use crate::room::{Extent, Free, Room};
use crate::work::in_parallel;
use repository::restore::{Action, Part, Pending, Receipt, add_parts, is_hole, judge, success, write_of};
use repository::{Content, Id, Index, Kind, Piece, Time, Tree, Unplaced, open_tree, size_of};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

/// Reopening a branch should not take one descriptor per level, or one walk from the root per level.
const RECENT_FOLDERS: usize = 32;

/// The errors of a system call that say something of one entry, such as a name that the file system can't have. After any
/// other, such as a full disk, there is no use in going on.
const ABOUT_ONE_ENTRY: [i32; 9] = [EPERM, EACCES, EEXIST, EINVAL, EFBIG, ENAMETOOLONG, ELOOP, EILSEQ, EOPNOTSUPP];
const EPERM: i32 = 1;
const EACCES: i32 = 13;
const EEXIST: i32 = 17;
const EINVAL: i32 = 22;
const EFBIG: i32 = 27;
const ENOSPC: i32 = 28;
const EROFS: i32 = 30;
const ENAMETOOLONG: i32 = 36;
const ELOOP: i32 = 40;
const EILSEQ: i32 = 84;
const EOPNOTSUPP: i32 = 95;
const EDQUOT: i32 = 122;

/// What was restored, and all that was not although the snapshot has it.
pub struct Restored {
    /// Where it is: the target, or if something is missing the folder beside it whose name ends in `.incomplete`.
    pub folder: PathBuf,
    /// Those whose content is whole, even if their permissions or their time could not be set.
    pub files: usize,
    pub folders: usize,
    pub links: usize,
    pub bytes: u64,
    /// What could not be restored. Here and below, paths start in the folder.
    pub missing: Vec<(PathBuf, Missing)>,
    /// Saved path to the name kept on disk for each unfinished file.
    pub damaged: BTreeMap<PathBuf, PathBuf>,
    /// What is wrong with index files, and whether another program changed the repository. Nothing needs to be missing then.
    pub faults: Vec<Error>,
    /// Packs that no index file names. What they hold was used too.
    pub unlisted_packs: usize,
    /// What this program never restores.
    pub left_out: Vec<(PathBuf, LeftOut)>,
    /// How many entries belonged to another user and group than the restored ones. No owner is restored.
    pub owners: BTreeMap<(u32, u32), usize>,
}

pub enum Missing {
    /// It could not be made, so it is not there, nor is what was in it.
    Entry(io::Error),
    /// The file was written but could not take its saved name.
    Name(io::Error),
    /// The repository does not have its content. A folder is there and empty, a file is not there.
    Content(Error),
    /// This entry of the folder could not be read. The others don't depend on it.
    Skipped(String),
    /// An earlier part could not be written. A later part may be intact.
    Part(io::Error),
    /// The file could not be written to its end.
    End(io::Error),
    /// The file has zeros in place of so many pieces out of so many. The error is that of the first one.
    Pieces(usize, usize, Error),
    /// The file ends at this place, since the length of the piece that follows is not known.
    Rest(u64, Error),
    /// The snapshot says that the file had the first size, and all that it has of it is of the second.
    Size(u64, u64),
    /// Its permissions or its time.
    Marks(io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LeftOut {
    /// A device, socket or pipe. Nothing is made in its place.
    Special,
    /// Extended attributes.
    Attributes,
    /// The file has other names. Each is restored as a file of its own.
    HardLink,
    /// The setuid, setgid or sticky bit.
    SpecialBits,
}

/// What is set when nothing is written to a file or folder any more.
#[derive(Clone, Copy)]
struct Finish {
    permissions: u32,
    modified: Time,
}

/// Only the name goes to the system. The parent is a position in Work::folders, or None at the root.
struct Place {
    parent: Option<usize>,
    name: PathBuf,
}

struct Folder {
    place: Place,
    // Keep the planned number even if creation failed. No child of this folder may then be made.
    finish: Option<Finish>,
}

/// A deep tree can have more levels than the process may hold open.
struct RecentFolders {
    keep: usize,
    folders: Vec<(usize, OpenFolder)>,
}

struct FileToFill {
    place: Place,
    pieces: Vec<Piece>,
    /// The blob behind the pieces, if nothing says how long it is.
    unplaced: Option<Id>,
    /// What the snapshot says of its size.
    size: Option<u64>,
    finish: Finish,
    parts_left: AtomicUsize,
    staged: PathBuf,
    identity: Identity,
    published: bool,
}

/// What went wrong with a part, and did not stop the restore.
#[derive(Default)]
struct PartEnd {
    unread: usize,
    first: Option<Error>,
    unwritten: Option<io::Error>,
    failed_before_last: bool,
    unmarked: Option<io::Error>,
}

#[derive(Default)]
struct Work {
    files: Vec<FileToFill>,
    parts: Vec<Part>,
    folders: Vec<Folder>,
    links: Vec<(Place, Vec<u8>, Time)>,
}

/// Where the restored folder will be. Its names are looked up in the folder that was open from the start, so nothing is made
/// elsewhere if another program renames things above it.
struct Target {
    parent: OpenFolder,
    path: PathBuf,
    incomplete: PathBuf,
}

/// The folder that a restore writes to, and the path that it had at first, for messages.
struct Root<'a> {
    folder: OpenFolder,
    path: &'a Path,
    room: Room,
    /// Trees that could not be read when it was looked how much room the restore needs.
    unmeasured: BTreeSet<Id>,
    single: Option<(&'a Found, &'a Path)>,
}

impl Repository {
    /// Restores what `from` leads to in the snapshot, with its own name, or all if that is empty, into the folder `target`, which
    /// must not exist. It appears under this name only when all is restored and the system says that it is on the disk. Until
    /// then it has the name `target.incomplete`, and keeps that if something is missing or an error stops the restore. Every
    /// byte that is written had the hash that names it.
    pub fn restore(&self, found: &Found, from: &Path, target: &Path, room: Room) -> Result<Restored, Error> {
        let target = self.target(target)?;
        let listing = self.listing();
        let mut faults = Vec::new();
        let WholeIndex { index, unlisted_packs, unread } = self.whole_index(&mut faults);
        let top = self.top(found, from, &index)?;
        let mut unmeasured = BTreeSet::new();
        let extent = Extent::of(&top, &index, &mut Packs::new(self), &mut unmeasured);
        extent.fits(Free::around(&target.parent).map_err(|error| in_file(&target.path, error))?, room)?;

        let path = &target.incomplete;
        target.parent.make_folder(name_of(path), 0o700).map_err(|error| in_file(path, error))?;
        // `sync` tells of all writes that fail from here on.
        let folder = target.parent.folder(name_of(path)).map_err(|error| in_file(path, error))?;
        let single = matches!(&top, Top::One(_)).then_some((found, from));
        let root = Root { folder, path, room, unmeasured, single };
        let mut restored = Restored::new(path, faults, unlisted_packs);
        let mut work = Work::default();
        if let Err(error) = self.write(&index, top, &root, &mut restored, &mut work) {
            let unfinished = work.files.iter().filter(|file| !file.published).map(|file| {
                let saved = file.place.path(&work.folders);
                let actual = saved.with_file_name(&file.staged);
                (from.parent().unwrap_or(Path::new("")).join(saved), actual)
            }).collect();
            return Err(Error::Stopped(path.clone(), Box::new(error), unfinished));
        }

        if restored.missing.is_empty() {
            target.publish(&root.folder)?;
            restored.folder = target.path;
        } else {
            restored.faults.extend(unread);
            if self.listing() != listing {
                restored.faults.push(Error::Changed);
            }
        }
        Ok(restored)
    }

    fn target(&self, path: &Path) -> Result<Target, Error> {
        let Some(name) = path.file_name() else { return Err(Error::TargetExists(path.to_path_buf())) };
        let mut longer = OsString::from(name);
        longer.push(".incomplete");
        let above = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let parent = OpenFolder::at(above).map_err(|error| in_file(above, error))?;
        let target = Target { parent, path: path.to_path_buf(), incomplete: path.with_file_name(longer) };
        for path in [&target.path, &target.incomplete] {
            if target.parent.has(name_of(path)).map_err(|error| in_file(path, error))? {
                return Err(Error::TargetExists(path.clone()));
            }
        }
        let own = self.folders()?;
        if target.parent.lies_in(|folder| own.contains(&folder)).map_err(|error| in_file(above, error))? {
            return Err(Error::InsideRepository(target.path));
        }
        Ok(target)
    }

    /// Writes all, waits until it is on the disk, and lists what is missing.
    fn write(&self, index: &Index, top: Top, root: &Root, restored: &mut Restored, work: &mut Work) -> Result<(), Error> {
        let metadata = root.folder.as_file().metadata().map_err(|error| in_file(root.path, error))?;
        let pending = self.make_entries(index, top, root, (metadata.uid(), metadata.gid()), restored, work)?;
        self.fill(index, work, root, restored)?;

        // No link is made before all files are written.
        let mut open = RecentFolders::new(1);
        for (place, leads_to, modified) in &work.links {
            let folder = open.at(root, &work.folders, place.parent)?;
            if let Err(error) = folder.make_link(leads_to, &place.name) {
                let path = place.path(&work.folders);
                // A mount without links may answer with any error, `rclone mount` with EIO. The files are written by now.
                if matches!(error.raw_os_error(), Some(ENOSPC | EROFS | EDQUOT)) {
                    return Err(in_file(&root.path.join(path), error));
                }
                restored.add_missing(&path, Missing::Entry(error));
                continue;
            }
            restored.links += 1;
            if let Err(error) = folder.entry(&place.name).and_then(|link| set_modified(&link, *modified)) {
                restored.miss(root, &place.path(&work.folders), error, Missing::Marks)?;
            }
        }

        // A count cannot tell whether the links at the planned paths are there. Check before closing the folders.
        if restored.missing.is_empty() {
            for (place, _, _) in &work.links {
                let folder = open.at(root, &work.folders, place.parent)?;
                let metadata = folder.entry(&place.name).and_then(|link| link.metadata())
                    .map_err(|error| in_file(&root.path.join(place.path(&work.folders)), error))?;
                if !metadata.is_symlink() {
                    return Err(in_file(&root.path.join(place.path(&work.folders)), io::Error::other("expected a symbolic link")));
                }
            }
        }

        // Look up each name again, even if the folder is still open, so a link in its place is noticed before publication.
        // On the way back up, one walk from the root then serves several levels.
        let mut open = RecentFolders::new(RECENT_FOLDERS);
        for folder in work.folders.iter().rev() {
            let Some(finish) = &folder.finish else { continue };
            let parent = open.at(root, &work.folders, folder.place.parent)?;
            let child = parent.folder(&folder.place.name).map_err(|error| in_file(&root.path.join(folder.place.path(&work.folders)), error))?;
            if let Err(error) = finish.apply(child.as_file()) {
                restored.miss(root, &folder.place.path(&work.folders), error, Missing::Marks)?;
            }
        }
        if restored.missing.is_empty() {
            let special = restored.left_out.iter().filter(|(_, what)| *what == LeftOut::Special).count();
            if !pending.accounted(restored.files, restored.folders, restored.links, special) {
                return Err(in_file(root.path, io::Error::other("inconsistent restore counts")));
            }
        }
        root.folder.sync().map_err(|error| in_file(root.path, error))
    }

    /// Makes all folders, and all files without their content.
    fn make_entries(
        &self,
        index: &Index,
        top: Top,
        root: &Root,
        owner: (u32, u32),
        restored: &mut Restored,
        work: &mut Work,
    ) -> Result<Pending, Error> {
        let mut reader = Packs::new(self);
        let mut open = RecentFolders::new(RECENT_FOLDERS);
        let mut first = Some((None, top));
        let mut waiting = Pending::new();
        while let Some((parent, top)) = first.take().or_else(|| waiting.next().map(|(i, tree)| (Some(i), Top::Tree(tree)))) {
            if parent.is_some_and(|i| work.folders[i].finish.is_none()) {
                continue;
            }
            let folder = open.at(root, &work.folders, parent)?;
            let mut names = BTreeSet::new();
            let nodes = match top {
                Top::One(node) => {
                    if let Some((found, from)) = root.single && matches!(&node.content, Content::File(..)) {
                        names = self.siblings(found, from, index)?;
                    }
                    vec![node]
                }
                Top::Tree(tree) => match open_tree(&mut reader, index, &tree) {
                    Ok(listing) => {
                        // Include links made later, special files and even skipped entries.
                        names = reserved(&listing);
                        let Tree { nodes, odd } = listing;
                        if root.unmeasured.contains(&tree) {
                            let free = Free::around(&root.folder).map_err(|error| in_file(root.path, error))?;
                            Extent::of(&Top::Tree(tree), index, &mut reader, &mut BTreeSet::new()).fits(free, root.room)?;
                        }
                        for odd in &odd {
                            restored.add_missing(&folder_path(&work.folders, parent), Missing::Skipped(entry(odd)));
                        }
                        nodes
                    }
                    Err(fault) => {
                        restored.add_missing(&folder_path(&work.folders, parent), Missing::Content(Error::from(fault)));
                        continue;
                    }
                },
            };
            let jobs = waiting.expand(parent, nodes, index, work.folders.len())
                .ok_or_else(|| in_file(root.path, io::Error::other("too many entries")))?;
            // A second occurrence of the same file would otherwise get a different staging name.
            let mut files = BTreeSet::new();
            for node in jobs {
                let name = Path::new(OsStr::from_bytes(&node.name));
                let place = || Place { parent: node.parent, name: name.to_path_buf() };
                let finish = Finish { permissions: node.permissions, modified: node.modified };
                let extras = node.extras;
                let is_special = matches!(node.action, Action::LeaveOut);
                let made = match node.action {
                    Action::Fill(size, planned) => {
                        let (pieces, unplaced) = match planned {
                            Ok(pieces) => (pieces, None),
                            Err(Unplaced { blob, before }) => (before, Some(blob)),
                        };
                        if !files.insert(name.to_path_buf()) {
                            Err(io::Error::from_raw_os_error(EEXIST))
                        } else {
                            match place().stage(folder, &names, work.files.len()) {
                                Err(error) => Err(error),
                                Ok((staged, created)) => {
                                    let metadata = created.metadata().map_err(|error| {
                                        let actual = place().path(&work.folders).with_file_name(&staged);
                                        in_file(&root.path.join(actual), error)
                                    })?;
                                    // Even an empty file gets one part to set its length and marks.
                                    let file = work.files.len();
                                    let parts_left = AtomicUsize::new(add_parts(&mut work.parts, file, &pieces));
                                    work.files.push(FileToFill {
                                        place: place(), pieces, unplaced, size, finish, parts_left, staged,
                                        identity: Identity::of(&metadata), published: false,
                                    });
                                    Ok(())
                                }
                            }
                        }
                    }
                    Action::Descend(_) => {
                        let made = folder.make_folder(name, 0o700);
                        let finish = made.as_ref().ok().map(|_| finish);
                        work.folders.push(Folder { place: place(), finish });
                        made.map(|()| restored.folders += 1)
                    }
                    Action::Symlink(leads_to) => {
                        work.links.push((place(), leads_to, node.modified));
                        Ok(())
                    }
                    Action::LeaveOut => Ok(()),
                };
                match made {
                    Ok(()) => restored.list(|| place().path(&work.folders), extras, is_special, owner),
                    Err(error) => restored.miss(root, &place().path(&work.folders), error, Missing::Entry)?,
                }
            }
        }
        Ok(waiting)
    }

    fn siblings(&self, found: &Found, from: &Path, index: &Index) -> Result<BTreeSet<Vec<u8>>, Error> {
        let parent = from.parent().unwrap_or(Path::new(""));
        let id = match self.top(found, parent, index)? {
            Top::Tree(id) => id,
            Top::One(node) => match node.content {
                Content::Folder(id) => id,
                _ => return Err(Error::NoSuchPath(parent.to_path_buf())),
            },
        };
        Ok(reserved(&open_tree(&mut Packs::new(self), index, &id)?))
    }

    fn fill(&self, index: &Index, work: &mut Work, root: &Root, restored: &mut Restored) -> Result<(), Error> {
        let has_failed = AtomicBool::new(false);
        let ends = in_parallel(&work.parts, || (Packs::new(self), RecentFolders::new(1)), |(reader, open), part| {
            if has_failed.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let file = &work.files[part.file];
            let end = open.at(root, &work.folders, file.place.parent).and_then(|folder| {
                file.fill(reader, index, folder, part, || root.path.join(file.place.path(&work.folders)))
            });
            if end.is_err() {
                has_failed.store(true, Ordering::Relaxed);
            }
            end.map(Some)
        });

        // A cancelled part cannot stand for success. Return the original error even if it sorted after a cancellation.
        let inconsistent = || in_file(root.path, io::Error::other("inconsistent restore results"));
        if has_failed.load(Ordering::Relaxed) {
            for end in ends {
                end?;
            }
            return Err(inconsistent());
        }
        if ends.len() != work.parts.len() {
            return Err(inconsistent());
        }
        // A delayed write error can still arrive after every worker reported success.
        if !work.files.is_empty() {
            root.folder.sync().map_err(|error| in_file(root.path, error))?;
        }
        let mut open = RecentFolders::new(RECENT_FOLDERS);
        let mut ends = ends.into_iter();
        let mut receipts = Vec::new();
        let mut parts = work.parts.iter().peekable();
        for (i, file) in work.files.iter_mut().enumerate() {
            let mut whole = PartEnd::default();
            receipts.clear();
            while let Some(expected) = parts.next_if(|part| part.file == i) {
                let result = ends.next().ok_or_else(inconsistent)??;
                let (identity, part, end) = result.ok_or_else(inconsistent)?;
                if identity != file.identity || (part.file, part.start, part.end) != (expected.file, expected.start, expected.end) {
                    return Err(inconsistent());
                }
                receipts.push(Receipt {
                    part,
                    read: end.first.is_none() && end.unread == 0,
                    written: end.unwritten.is_none(),
                    marked: end.unmarked.is_none(),
                });
                whole.add(end);
            }
            let written = size_of(&file.pieces);
            let decision = judge(i, file.pieces.len(), &receipts, file.unplaced.is_none(), file.size, written)
                .ok_or_else(inconsistent)?;
            let before = restored.missing.len();
            restored.add_file(file, whole, &work.folders, written);
            if file.parts_left.load(Ordering::Acquire) != 0 || decision.missing != (restored.missing.len() != before) {
                return Err(inconsistent());
            }
            if decision.count {
                let folder = open.at(root, &work.folders, file.place.parent)?;
                let metadata = folder.entry(&file.staged).and_then(|entry| entry.metadata())
                    .map_err(|error| in_file(&root.path.join(file.place.path(&work.folders)), error))?;
                if Identity::of(&metadata) != file.identity || metadata.nlink() > 1 || metadata.len() != written {
                    return Err(inconsistent());
                }
                match folder.publish_file(&file.staged, &file.place.name) {
                    Ok(()) => {
                        file.published = true;
                        restored.files += 1;
                        restored.bytes += written;
                    }
                    Err(error) => restored.miss(root, &file.place.path(&work.folders), error, Missing::Name)?,
                }
            }
            if !file.published {
                let path = file.place.path(&work.folders);
                restored.damaged.insert(path.clone(), path.with_file_name(&file.staged));
            }
        }
        if parts.next().is_some() || ends.next().is_some() {
            return Err(inconsistent());
        }
        Ok(())
    }
}

impl Target {
    /// Gives the restored folder its name, if it is still the one with the other name.
    fn publish(&self, restored: &OpenFolder) -> Result<(), Error> {
        let name = name_of(&self.path);
        let incomplete = name_of(&self.incomplete);
        let is_restored = |name: &Path| Ok(self.parent.folder(name)?.identity()? == restored.identity()?);
        let unnamed = |error| Error::Unnamed(self.incomplete.clone(), self.path.clone(), error);
        if !is_restored(incomplete).map_err(unnamed)? {
            return Err(Error::Moved(self.incomplete.clone()));
        }
        self.parent.rename(incomplete, name).map_err(unnamed)?;
        // Between the look and the renaming, another folder could still have come to that name.
        if !is_restored(name).map_err(|error| Error::Unsure(self.path.clone(), error))? {
            return Err(Error::Moved(self.path.clone()));
        }
        restored.sync().map_err(|error| Error::Unsure(self.path.clone(), error))
    }
}

/// The last part of a path that has one.
fn name_of(path: &Path) -> &Path {
    Path::new(path.file_name().unwrap_or_default())
}

/// Paths are for messages only. Keeping a copy for each entry would cost the square of the depth.
fn folder_path(folders: &[Folder], mut at: Option<usize>) -> PathBuf {
    let mut names = Vec::new();
    while let Some(i) = at {
        names.push(&folders[i].place.name);
        at = folders[i].place.parent;
    }
    names.into_iter().rev().collect()
}

/// Keep only names that could collide with a suffix.
fn reserved(tree: &Tree) -> BTreeSet<Vec<u8>> {
    tree.nodes.iter().map(|node| &node.name).chain(tree.odd.iter().filter_map(|odd| odd.name.as_ref()))
        .filter(|name| name.windows(8).any(|part| part == b".damaged")).cloned().collect()
}

impl Place {
    /// Use the warning name from the first open. Even a kill between writes must leave it in place.
    fn stage(&self, folder: &OpenFolder, reserved: &BTreeSet<Vec<u8>>, file: usize) -> io::Result<(PathBuf, File)> {
        let mut short = false;
        let mut number = 1usize;
        loop {
            let mut name = if short { OsString::from(format!("file-{file}")) } else { self.name.clone().into_os_string() };
            name.push(".damaged");
            if number > 1 {
                name.push(format!("-{number}"));
            }
            number += 1;
            if reserved.contains(name.as_bytes()) {
                continue;
            }
            match folder.new_file(Path::new(&name), 0o600) {
                Err(error) if error.raw_os_error() == Some(EEXIST) => continue,
                Err(error) if !short && error.raw_os_error() == Some(ENAMETOOLONG) => {
                    short = true;
                    number = 1;
                }
                Err(error) => return Err(error),
                Ok(created) => return Ok((PathBuf::from(name), created)),
            }
        }
    }

    fn path(&self, folders: &[Folder]) -> PathBuf {
        folder_path(folders, self.parent).join(&self.name)
    }
}

impl RecentFolders {
    fn new(keep: usize) -> RecentFolders {
        RecentFolders { keep, folders: Vec::new() }
    }

    /// Start at the nearest open ancestor. A folder number belongs to a single path, even for repeated trees.
    fn at<'a>(&'a mut self, root: &'a Root, folders: &[Folder], mut at: Option<usize>) -> Result<&'a OpenFolder, Error> {
        let mut below = Vec::new();
        let mut start = None;
        while let Some(i) = at {
            if let Some(index) = self.folders.iter().rposition(|(number, _)| *number == i) {
                start = Some(index);
                break;
            }
            below.push(i);
            at = folders[i].place.parent;
        }
        for i in below.into_iter().rev() {
            let parent = self.get(&root.folder, start);
            let folder = parent.folder(&folders[i].place.name).map_err(|error| in_file(&root.path.join(folder_path(folders, Some(i))), error))?;
            if self.folders.len() == self.keep {
                self.folders.remove(0);
            }
            start = Some(self.folders.len());
            self.folders.push((i, folder));
        }
        Ok(self.get(&root.folder, start))
    }

    fn get<'a>(&'a self, root: &'a OpenFolder, index: Option<usize>) -> &'a OpenFolder {
        index.map_or(root, |i| &self.folders[i].1)
    }
}

impl FileToFill {
    fn fill(&self, reader: &mut Packs, index: &Index, folder: &OpenFolder, part: &Part,
            path: impl Fn() -> PathBuf) -> Result<(Identity, Part, PartEnd), Error> {
        let if_it_is_the_file = |error: io::Error| {
            if is_about_one_entry(&error) { Ok(error) } else { Err(in_file(&path(), error)) }
        };
        let file = folder.file(&self.staged, self.identity).map_err(|error| in_file(&path(), error))?;

        let mut end = PartEnd::default();
        let pieces = part.slice(&self.pieces).ok_or_else(|| in_file(&path(), io::Error::other("invalid part range")))?;
        for piece in pieces {
            if is_hole(piece) {
                continue;
            }
            match reader.piece(index, piece) {
                Ok(blob) => {
                    let Some((offset, bytes)) = write_of(piece, &blob) else {
                        end.unread += 1;
                        end.first.get_or_insert(Error::TwoLengths(crate::error::hex(&piece.blob)));
                        continue;
                    };
                    if let Err(error) = file.write_all_at(bytes, offset) {
                        end.unwritten = Some(if_it_is_the_file(error)?);
                        end.failed_before_last = part.end < self.pieces.len();
                        break;
                    }
                }
                Err(error) => {
                    end.unread += 1;
                    end.first.get_or_insert(error);
                }
            }
        }
        // Only the last writer sets the length and marks. The caller decides the name after joining.
        if self.parts_left.fetch_sub(1, Ordering::AcqRel) == 1 {
            // Pieces that were not written may be the last.
            if let Err(error) = file.set_len(size_of(&self.pieces)) {
                end.unwritten = Some(if_it_is_the_file(error)?);
            }
            if let Err(error) = self.finish.apply(&file) {
                end.unmarked = Some(if_it_is_the_file(error)?);
            }
        }
        // Report the file opened here, as well as the range we were asked to write.
        Ok((self.identity, *part, end))
    }
}

impl PartEnd {
    fn add(&mut self, next: PartEnd) {
        self.unread += next.unread;
        self.first = self.first.take().or(next.first);
        self.unwritten = self.unwritten.take().or(next.unwritten);
        self.failed_before_last |= next.failed_before_last;
        self.unmarked = self.unmarked.take().or(next.unmarked);
    }
}

impl Finish {
    fn apply(&self, file: &File) -> io::Result<()> {
        file.set_permissions(Permissions::from_mode(self.permissions))?;
        let kept = file.metadata()?.mode() & 0o777;
        if kept != self.permissions {
            return Err(io::Error::other(format!("the file system keeps {kept:03o} in place of {:03o}", self.permissions)));
        }
        set_modified(file, self.modified)
    }
}

impl Restored {
    /// Includes faults even when every file could be restored.
    pub fn succeeded(&self) -> bool {
        success(self.missing.len(), self.faults.len())
    }

    fn new(folder: &Path, faults: Vec<Error>, unlisted_packs: usize) -> Restored {
        Restored {
            folder: folder.to_path_buf(),
            files: 0,
            folders: 0,
            links: 0,
            bytes: 0,
            missing: Vec::new(),
            damaged: BTreeMap::new(),
            faults,
            unlisted_packs,
            left_out: Vec::new(),
            owners: BTreeMap::new(),
        }
    }

    /// Lists what is missing because of this error, or gives the error back if it would stop every other entry too.
    fn miss(&mut self, root: &Root, path: &Path, error: io::Error, what: fn(io::Error) -> Missing) -> Result<(), Error> {
        if !is_about_one_entry(&error) {
            return Err(in_file(&root.path.join(path), error));
        }
        self.add_missing(path, what(error));
        Ok(())
    }

    fn add_missing(&mut self, path: &Path, what: Missing) {
        self.missing.push((path.to_path_buf(), what));
    }

    fn add_file(&mut self, file: &FileToFill, end: PartEnd, folders: &[Folder], written: u64) {
        let path = || file.place.path(folders);
        let size = file.size.unwrap_or(written);
        if let Some(blob) = &file.unplaced {
            self.add_missing(&path(), Missing::Rest(written, Error::unlisted(Kind::Data, blob)));
        } else if size != written {
            self.add_missing(&path(), Missing::Size(size, written));
        }
        if let Some(error) = end.first {
            self.add_missing(&path(), Missing::Pieces(end.unread, file.pieces.len(), error));
        }
        if let Some(error) = end.unwritten {
            self.add_missing(&path(), if end.failed_before_last { Missing::Part(error) } else { Missing::End(error) });
        }
        if let Some(error) = end.unmarked {
            self.add_missing(&path(), Missing::Marks(error));
        }
    }

    fn list(&mut self, path: impl Fn() -> PathBuf, extras: repository::Extras, is_special: bool, owner: (u32, u32)) {
        for (is_there, what) in [
            (is_special, LeftOut::Special),
            (extras.attributes && !is_special, LeftOut::Attributes),
            (extras.hard_linked, LeftOut::HardLink),
            (extras.special_bits && !is_special, LeftOut::SpecialBits),
        ] {
            if is_there {
                self.left_out.push((path(), what));
            }
        }
        if let Some(other) = extras.owner
            && other != owner
            && !is_special
        {
            *self.owners.entry(other).or_insert(0) += 1;
        }
    }
}

fn is_about_one_entry(error: &io::Error) -> bool {
    error.raw_os_error().is_none_or(|code| ABOUT_ONE_ENTRY.contains(&code))
}

fn in_file(path: &Path, error: io::Error) -> Error {
    Error::File(path.to_path_buf(), error)
}

/// Fails also if the system says that it was done, but the file system has no such time and took another.
fn set_modified(file: &File, time: Time) -> io::Result<()> {
    let seconds = Duration::from_secs(time.seconds.unsigned_abs());
    let whole = if time.seconds < 0 { UNIX_EPOCH.checked_sub(seconds) } else { UNIX_EPOCH.checked_add(seconds) };
    let moment = whole.and_then(|whole| whole.checked_add(Duration::from_nanos(time.nanoseconds as u64)));
    file.set_modified(moment.ok_or(io::ErrorKind::InvalidInput)?)?;
    let kept = file.metadata()?;
    if (kept.mtime(), kept.mtime_nsec()) != (time.seconds, time.nanoseconds as i64) {
        return Err(io::Error::other("the file system can't keep this time, and has another in its place"));
    }
    Ok(())
}
