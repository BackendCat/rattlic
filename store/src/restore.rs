use crate::attributes;
use crate::error::{Error, entry};
use crate::folder::{Found, Packs, Repository, Top};
use crate::listing::WholeIndex;
use crate::open_folder::{Identity, OpenFolder, done};
use crate::room::{Extent, Free, Room, kind_of};
use crate::work::in_parallel;
use repository::restore::{Action, Part, Pending, Receipt, add_parts, is_hole, judge, share_write, success, write_of};
use repository::{Content, Id, Index, Kind, Named, Piece, Time, Tree, Unplaced, open_tree, size_of};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::linux;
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

/// The kinds of file system on which a folder may not be private although it was asked for. FAT and exFAT keep no owners
/// and permissions. NTFS, SMB and FUSE keep them or not, as they were mounted.
const MSDOS: u64 = 0x4d44;
const EXFAT: u64 = 0x2011_bab0;
const NTFS: [u64; 2] = [0x7366_746e, 0x5346_544e];
const SMB: [u64; 2] = [0xff53_4d42, 0xfe53_4d42];
const FUSE: u64 = 0x6573_5546;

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
    /// Failures grouped by the requested user and group.
    pub owners: BTreeMap<(u32, u32), usize>,
    /// How many entries had an SELinux label. A new file gets its own from the system, so nothing is missing.
    pub labels: usize,
    /// The disk keeps no permissions, so no owner and no permissions were set.
    pub open_disk: bool,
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
    Attributes(io::Error),
    Owner((u32, u32), io::Error),
    Omitted(LeftOut),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LeftOut {
    /// A device, socket or pipe. Nothing is made in its place.
    Special,
    /// A bit that could give privileges, or a bit on a symlink.
    SpecialBits,
}

/// What is set when nothing is written to a file or folder any more.
#[derive(Clone, PartialEq)]
struct Finish {
    extras: repository::Extras,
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

struct Symlink {
    place: Place,
    leads_to: Vec<u8>,
    finish: Finish,
    aliases: Vec<Place>,
}

#[derive(Clone, Copy)]
enum First {
    File(usize),
    Link(usize),
}

struct FileToFill {
    identity: Identity,
    place: Place,
    pieces: Vec<Piece>,
    /// The blob behind the pieces, if nothing says how long it is.
    unplaced: Option<Id>,
    /// What the snapshot says of its size.
    size: Option<u64>,
    finish: Finish,
    parts_left: AtomicUsize,
    staged: PathBuf,
    published: bool,
}

/// What went wrong with a part, and did not stop the restore.
#[derive(Default)]
struct PartEnd {
    unread: usize,
    first: Option<Error>,
    unwritten: Option<io::Error>,
    failed_before_last: bool,
    unmarked: Option<Missing>,
}

#[derive(Default)]
struct Work {
    files: Vec<FileToFill>,
    parts: Vec<Part>,
    folders: Vec<Folder>,
    links: Vec<Symlink>,
    aliases: Vec<(Place, usize)>,
    reserved: BTreeMap<Option<usize>, BTreeSet<Vec<u8>>>,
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
    open_disk: bool,
    may_have_no_lists: bool,
}

impl Repository {
    /// Restores what `from` leads to in the snapshot, with its own name, or all if that is empty, into the folder `target`, which
    /// must not exist. It appears under this name only when all is restored and the system says that it is on the disk. Until
    /// then it has the name `target.incomplete`, and keeps that if something is missing or an error stops the restore. Every
    /// byte that is written had the hash that names it.
    ///
    /// The new folder must be private: this account's, with no rights for others. The one exception is a disk that keeps no
    /// permissions of its own, of which `on_open_disk` tells before anything is written into the folder. That is taken for
    /// true only of the kinds of file system above, if the new folder looks like the one that it lies in and a change of
    /// its permissions changes nothing. On every other kind, such as ext4, btrfs, XFS and tmpfs, a folder that is not
    /// private is refused. Not covered: a mount of these kinds that claims to have changed nothing but lets others in by
    /// rules of its own, such as a server's, is as private as that server makes it.
    pub fn restore(&self, found: &Found, from: &Path, target: &Path, room: Room, on_open_disk: impl Fn())
        -> Result<Restored, Error> {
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
        let kind = kind_of(&folder).map_err(|error| in_file(path, error))?;
        let open_disk = keeps_no_permissions(kind, &folder, &target.parent).map_err(|error| in_file(path, error))?;
        if open_disk {
            on_open_disk();
        }
        let may_have_no_lists = kind == FUSE || NTFS.contains(&kind) || SMB.contains(&kind);
        let root = Root { folder, path, room, unmeasured, single, open_disk, may_have_no_lists };
        let mut restored = Restored::new(path, faults, unlisted_packs);
        restored.open_disk = open_disk;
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
            target.publish(&root.folder, OpenFolder::rename)?;
            restored.folder = target.path;
        } else {
            restored.faults.extend(unread);
            if self.listing() != listing {
                restored.faults.push(Error::Changed);
            }
        }
        Ok(restored)
    }

    /// A content-only recovery uses the same private root, location checks and final sync as restore.
    pub(crate) fn recover_into(&self, path: &Path, write: impl FnOnce(&OpenFolder) -> Result<(), String>) -> Result<(), String> {
        let target = self.target(path).map_err(|error| error.to_string())?;
        let path = &target.incomplete;
        let start = || {
            target.parent.make_folder(name_of(path), 0o700).map_err(|error| in_file(path, error))?;
            let folder = target.parent.folder(name_of(path)).map_err(|error| in_file(path, error))?;
            private(&folder, path, false)?;
            Ok::<_, Error>(folder)
        };
        let folder = start().map_err(|error| error.to_string())?;
        write(&folder).map_err(|error| format!("incomplete recovery in {}: {error}", crate::quoted(path.as_os_str().as_bytes())))?;
        folder.sync().map_err(|error| in_file(path, error).to_string())?;
        target.publish(&folder, OpenFolder::publish_version).map_err(|error| error.to_string())
    }

    fn target(&self, path: &Path) -> Result<Target, Error> {
        let Some(name) = path.file_name() else { return Err(Error::TargetExists(path.to_path_buf())) };
        let mut longer = OsString::from(name);
        longer.push(".incomplete");
        let above = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let parent = OpenFolder::destination(above).map_err(|error| in_file(above, error))?;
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
        if !root.open_disk {
            private(&root.folder, root.path, root.may_have_no_lists)?;
        }
        let pending = self.make_entries(index, top, root, restored, work)?;
        let marks = self.fill(index, work, 0, root, restored)?;

        // No link is made before all files are written.
        let mut open = RecentFolders::new(1);
        self.link_files(index, work, root, restored, &marks)?;
        let mut destinations = RecentFolders::new(1);
        for Symlink { place, leads_to, finish, aliases } in &work.links {
            // If sharing fails, recover the link target independently under each remaining name.
            let mut pending = vec![(place, aliases.as_slice())];
            while let Some((place, aliases)) = pending.pop() {
                let folder = open.at(root, &work.folders, place.parent)?;
                let made = folder.make_link(leads_to, &place.name).and_then(|()| folder.entry(&place.name));
                let link = match made {
                    Ok(link) => {
                        let failure = |error| in_file(&root.path.join(place.path(&work.folders)), error);
                        if crate::source::leads_to(&link).map_err(failure)? != *leads_to {
                            return Err(failure(io::Error::other("the link was exchanged")));
                        }
                        link
                    }
                    Err(error) => {
                        let path = place.path(&work.folders);
                        // A mount without links may answer with any error, `rclone mount` with EIO. The files are written by now.
                        if matches!(error.raw_os_error(), Some(ENOSPC | EROFS | EDQUOT)) {
                            return Err(in_file(&root.path.join(path), error));
                        }
                        restored.add_missing(&path, Missing::Entry(error));
                        for alias in aliases {
                            restored.hard_link(&alias.path(&work.folders), "the first symlink is missing");
                            pending.push((alias, &[]));
                        }
                        continue;
                    }
                };
                restored.links += 1;
                let identity = Identity::of(&link.metadata().map_err(|error| in_file(&root.path.join(place.path(&work.folders)), error))?);
                let mut shared = Vec::new();
                for alias in aliases {
                    let to = destinations.at(root, &work.folders, alias.parent)?;
                    match folder.hard_link(&place.name, identity, to, &alias.name) {
                        Ok(()) => {
                            restored.links += 1;
                            shared.push(alias);
                        }
                        Err(error) => {
                            restored.hard_link(&alias.path(&work.folders), error);
                            pending.push((alias, &[]));
                        }
                    }
                }
                if let Some(ids) = finish.extras.owner
                    && !root.open_disk
                    && let Err(error) = set_owner(&link, ids)
                {
                    for name in std::iter::once(place).chain(shared.iter().copied()) {
                        restored.add_missing(&name.path(&work.folders), Missing::Owner(ids, io::Error::other(error.to_string())));
                    }
                }
                if finish.extras.attributes.as_deref() != Some(&[]) {
                    for name in std::iter::once(place).chain(shared.iter().copied()) {
                        let error = io::Error::other("attributes on a symbolic link are not supported");
                        restored.add_missing(&name.path(&work.folders), Missing::Attributes(error));
                    }
                }
                if let Err(error) = set_modified(&link, finish.modified) {
                    for alias in shared {
                        restored.add_missing(&alias.path(&work.folders), Missing::Marks(io::Error::other(error.to_string())));
                    }
                    restored.miss(root, &place.path(&work.folders), error, Missing::Marks)?;
                }
            }
        }

        // A count cannot tell whether the planned links are still there.
        if restored.missing.is_empty() {
            for Symlink { place, aliases, .. } in &work.links {
                for name in std::iter::once(place).chain(aliases) {
                    let folder = open.at(root, &work.folders, name.parent)?;
                    let path = || root.path.join(name.path(&work.folders));
                    let metadata = folder.entry(&name.name).and_then(|link| link.metadata())
                        .map_err(|error| in_file(&path(), error))?;
                    if !metadata.is_symlink() {
                        return Err(in_file(&path(), io::Error::other("expected a symbolic link")));
                    }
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
            match finish.apply(child.as_file(), root.open_disk) {
                Ok(Some(what)) => restored.add_missing(&folder.place.path(&work.folders), what),
                Ok(None) => (),
                Err(error) => restored.miss(root, &folder.place.path(&work.folders), error, Missing::Marks)?,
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
        restored: &mut Restored,
        work: &mut Work,
    ) -> Result<Pending, Error> {
        let mut reader = Packs::new(self);
        let mut open = RecentFolders::new(RECENT_FOLDERS);
        let mut first = Some((None, top));
        let mut waiting = Pending::new();
        let mut groups: BTreeMap<(u64, u64), (First, u64)> = BTreeMap::new();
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
            // Reserve even skipped siblings for the independent retry of a failed hard link.
            work.reserved.insert(parent, names);
            let mut files = BTreeSet::new();
            for node in jobs {
                let name = Path::new(OsStr::from_bytes(&node.name));
                let place = || Place { parent: node.parent, name: name.to_path_buf() };
                let mut extras = node.extras;
                if let Some(attributes) = &mut extras.attributes {
                    let saved = attributes.len();
                    attributes.retain(|attribute| attribute.name != attributes::LABEL);
                    restored.labels += saved - attributes.len();
                }
                // The order returned by listxattr can differ between two names of the same inode.
                if extras.links > 1 && let Some(attributes) = &mut extras.attributes {
                    attributes.sort_by(|a, b| a.name.cmp(&b.name));
                }
                // Never install an executable with new privileges. Directory setgid and sticky govern sharing.
                let allowed = match &node.action {
                    Action::Descend(_) => 0o3000,
                    Action::Fill(..) => 0o1000,
                    _ => 0,
                };
                let omitted = extras.special_bits & !allowed != 0;
                let permissions = node.permissions | (extras.special_bits & allowed);
                let links = extras.links;
                let mut key = None;
                if extras.links > 1 && matches!(node.action, Action::Fill(..) | Action::Symlink(_)) {
                    if extras.inode == 0 || extras.device == 0 {
                        restored.hard_link(&place().path(&work.folders), "missing inode or device");
                    } else {
                        key = Some((extras.device, extras.inode));
                    }
                }
                let finish = Finish { permissions, modified: node.modified, extras };
                let first = key.and_then(|id| groups.get_mut(&id));
                let is_special = matches!(node.action, Action::LeaveOut);
                let made = match node.action {
                    Action::Fill(size, planned) => {
                        let (pieces, unplaced) = match planned {
                            Ok(pieces) => (pieces, None),
                            Err(Unplaced { blob, before }) => (before, Some(blob)),
                        };
                        if !files.insert(name.to_path_buf()) {
                            restored.miss(root, &place().path(&work.folders), io::Error::from_raw_os_error(EEXIST), Missing::Entry)?;
                            continue;
                        }
                        if let Some((item, used)) = first {
                            if let First::File(i) = *item {
                                let other = &work.files[i];
                                if other.finish == finish && other.size == size && unplaced.is_none() && other.unplaced.is_none()
                                    && share_write(&other.pieces, &pieces, *used, links)
                                {
                                    *used += 1;
                                    restored.list(|| place().path(&work.folders), false, omitted);
                                    work.aliases.push((place(), i));
                                    continue;
                                }
                            }
                            restored.hard_link(&place().path(&work.folders), "conflicting records");
                        }
                        let next = work.files.len();
                        let result = work.stage(folder, place(), pieces, unplaced, size, finish);
                        if result.is_ok() && let Some(id) = key {
                            groups.entry(id).or_insert((First::File(next), 1));
                        }
                        result
                    }
                    Action::Descend(_) => {
                        let made = folder.make_folder(name, 0o700);
                        let finish = made.as_ref().ok().map(|_| finish);
                        work.folders.push(Folder { place: place(), finish });
                        made.map(|()| restored.folders += 1)
                    }
                    Action::Symlink(leads_to) => {
                        if let Some((item, used)) = first {
                            if let First::Link(i) = *item {
                                let other = &mut work.links[i];
                                if *used < links && other.finish == finish && other.leads_to == leads_to {
                                    *used += 1;
                                    restored.list(|| place().path(&work.folders), false, omitted);
                                    other.aliases.push(place());
                                    continue;
                                }
                            }
                            restored.hard_link(&place().path(&work.folders), "conflicting records");
                        } else if let Some(id) = key {
                            groups.insert(id, (First::Link(work.links.len()), 1));
                        }
                        work.links.push(Symlink { place: place(), leads_to, finish, aliases: Vec::new() });
                        Ok(())
                    }
                    Action::LeaveOut => Ok(()),
                };
                match made {
                    Ok(()) => restored.list(|| place().path(&work.folders), is_special, omitted),
                    Err(error) => restored.miss(root, &place().path(&work.folders), error, Missing::Entry)?,
                }
            }
        }
        Ok(waiting)
    }

    /// Do not reopen a shared inode for writing. If the first write failed, recover each other name independently.
    fn link_files(&self, index: &Index, work: &mut Work, root: &Root, restored: &mut Restored,
                  marks: &BTreeMap<usize, usize>) -> Result<(), Error> {
        let mut sources = RecentFolders::new(1);
        let mut destinations = RecentFolders::new(1);
        let start = work.files.len();
        work.parts.clear();
        for (alias, i) in std::mem::take(&mut work.aliases) {
            let first = &work.files[i];
            let to = destinations.at(root, &work.folders, alias.parent)?;
            if !first.published {
                restored.hard_link(&alias.path(&work.folders), "the first file was not fully restored");
            } else {
                let source = sources.at(root, &work.folders, first.place.parent)?;
                match source.hard_link(&first.place.name, first.identity, to, &alias.name) {
                    Ok(()) => {
                        if let Some(&line) = marks.get(&i) {
                            let failure = match &restored.missing[line].1 {
                                Missing::Owner(ids, error) => Missing::Owner(*ids, io::Error::other(error.to_string())),
                                Missing::Attributes(error) => Missing::Attributes(io::Error::other(error.to_string())),
                                Missing::Marks(error) => Missing::Marks(io::Error::other(error.to_string())),
                                _ => return Err(in_file(root.path, io::Error::other("inconsistent file metadata report"))),
                            };
                            restored.add_missing(&alias.path(&work.folders), failure);
                        }
                        restored.files += 1;
                        restored.bytes += size_of(&first.pieces);
                        continue;
                    }
                    Err(error) => restored.hard_link(&alias.path(&work.folders), error),
                }
            }
            let path = alias.path(&work.folders);
            if let Err(error) = work.stage(to, alias, first.pieces.clone(), None, first.size, first.finish.clone()) {
                restored.miss(root, &path, error, Missing::Entry)?;
            }
        }
        if work.files.len() > start {
            self.fill(index, work, start, root, restored)?;
        }
        Ok(())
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

    /// For each whole file missing metadata, remember its report line for later hard links.
    fn fill(&self, index: &Index, work: &mut Work, start: usize, root: &Root, restored: &mut Restored) -> Result<BTreeMap<usize, usize>, Error> {
        let mut marks = BTreeMap::new();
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
            end.map(|(identity, part, result)| Some((identity, part, result.trouble()))).map_err(Box::new)
        });

        // A cancelled part cannot stand for success. Return the original error even if it sorted after a cancellation.
        let inconsistent = || in_file(root.path, io::Error::other("inconsistent restore results"));
        if has_failed.load(Ordering::Relaxed) {
            for end in ends {
                end.map_err(|error| *error)?;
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
        for (i, file) in work.files.iter_mut().enumerate().skip(start) {
            let mut whole = PartEnd::default();
            receipts.clear();
            while let Some(expected) = parts.next_if(|part| part.file == i) {
                let result = ends.next().ok_or_else(inconsistent)?.map_err(|error| *error)?;
                let (identity, part, trouble) = result.ok_or_else(inconsistent)?;
                if identity != file.identity || (part.file, part.start, part.end) != (expected.file, expected.start, expected.end) {
                    return Err(inconsistent());
                }
                let end = trouble.map_or_else(PartEnd::default, |end| *end);
                receipts.push(Receipt {
                    part,
                    read: end.first.is_none() && end.unread == 0,
                    written: end.unwritten.is_none(),
                    marked: true,
                });
                whole.add(end);
            }
            let written = size_of(&file.pieces);
            let decision = judge(i, file.pieces.len(), &receipts, file.unplaced.is_none(), file.size, written)
                .ok_or_else(inconsistent)?;
            if file.parts_left.load(Ordering::Acquire) != 0 {
                return Err(inconsistent());
            }
            let before = restored.missing.len();
            if decision.count {
                let folder = open.at(root, &work.folders, file.place.parent)?;
                let failure = |error| in_file(&root.path.join(file.place.path(&work.folders)), error);
                // Keep the owner and private mode until both the contents and the new name are certain.
                let ready = folder.file(&file.staged, file.identity).map_err(failure)?;
                if ready.metadata().map_err(failure)?.len() != written {
                    return Err(inconsistent());
                }
                match folder.publish_file(&file.staged, &file.place.name, file.identity) {
                    Ok(()) => {
                        file.published = true;
                        restored.files += 1;
                        restored.bytes += written;
                        whole.unmarked = match file.finish.apply(&ready, root.open_disk) {
                            Ok(missing) => missing,
                            Err(error) if is_about_one_entry(&error) => Some(Missing::Marks(error)),
                            Err(error) => return Err(failure(error)),
                        };
                        if whole.unmarked.is_some() {
                            marks.insert(i, before);
                            receipts.last_mut().ok_or_else(inconsistent)?.marked = false;
                        }
                    }
                    Err(error) => restored.miss(root, &file.place.path(&work.folders), error, Missing::Name)?,
                }
            }
            restored.add_file(file, whole, &work.folders, written);
            let report = judge(i, file.pieces.len(), &receipts, file.unplaced.is_none(), file.size, written)
                .ok_or_else(inconsistent)?;
            if (report.missing || !file.published) != (restored.missing.len() != before) {
                return Err(inconsistent());
            }
            if !file.published {
                let path = file.place.path(&work.folders);
                restored.damaged.insert(path.clone(), path.with_file_name(&file.staged));
            }
        }
        if parts.next().is_some() || ends.next().is_some() {
            return Err(inconsistent());
        }
        Ok(marks)
    }
}

fn private(folder: &OpenFolder, path: &Path, may_have_no_lists: bool) -> Result<(), Error> {
    let metadata = folder.as_file().metadata().map_err(|error| in_file(path, error))?;
    if metadata.mode() & 0o077 != 0 || metadata.uid() != linux::geteuid() as u32 {
        return Err(in_file(path, io::Error::other("the new folder is not private")));
    }
    attributes::clear_inherited(folder.as_file(), may_have_no_lists)
        .map_err(|error| in_file(path, error))?;
    Ok(())
}

impl Target {
    /// Gives the restored folder its name, if it is still the one with the other name.
    fn publish(&self, restored: &OpenFolder, rename: fn(&OpenFolder, &Path, &Path) -> io::Result<()>) -> Result<(), Error> {
        let name = name_of(&self.path);
        let incomplete = name_of(&self.incomplete);
        let is_restored = |name: &Path| Ok(self.parent.folder(name)?.identity()? == restored.identity()?);
        let unnamed = |error| Error::Unnamed(self.incomplete.clone(), self.path.clone(), error);
        if !is_restored(incomplete).map_err(unnamed)? {
            return Err(Error::Moved(self.incomplete.clone()));
        }
        rename(&self.parent, incomplete, name).map_err(unnamed)?;
        // Between the look and the renaming, another folder could still have come to that name.
        if !is_restored(name).map_err(|error| Error::Unsure(self.path.clone(), error))? {
            return Err(Error::Moved(self.path.clone()));
        }
        let unsure = |error| Error::Unsure(self.path.clone(), error);
        restored.sync().map_err(unsure)?;
        // The open parent may itself have moved, even during the last sync.
        let there = OpenFolder::destination(&self.path).and_then(|folder| folder.identity()).map_err(unsure)?;
        if there != restored.identity().map_err(unsure)? {
            return Err(Error::Moved(self.path.clone()));
        }
        Ok(())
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
        .filter(|name| name.windows(8).any(|part| part.eq_ignore_ascii_case(b".damaged")))
        .map(|name| name.to_ascii_lowercase()).collect()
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
            if !reserved.is_empty() && reserved.contains(&name.as_bytes().to_ascii_lowercase()) {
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

impl Work {
    fn stage(&mut self, folder: &OpenFolder, place: Place, pieces: Vec<Piece>, unplaced: Option<Id>, size: Option<u64>, finish: Finish) -> io::Result<()> {
        let file = self.files.len();
        let names = self.reserved.get(&place.parent).ok_or_else(|| io::Error::other("missing sibling names"))?;
        let (staged, created) = place.stage(folder, names, file)?;
        let identity = Identity::of(&created.metadata()?);
        // An empty file needs a part too, to set its length and marks.
        let parts_left = AtomicUsize::new(add_parts(&mut self.parts, file, &pieces));
        self.files.push(FileToFill { place, identity, pieces, unplaced, size, finish, parts_left, staged, published: false });
        Ok(())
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
        // Keep at most one verified small blob within this part.
        let mut previous: Option<Named> = None;
        for piece in pieces {
            if is_hole(piece) {
                continue;
            }
            let opened = match previous.take() {
                Some(blob) if blob.id() == &piece.blob => {
                    reader.repository.go_on()?;
                    Ok(blob)
                }
                _ => reader.piece(index, piece),
            };
            match opened {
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
                    if bytes.len() <= 1 << 20 {
                        previous = Some(blob);
                    }
                }
                Err(error) => {
                    end.unread += 1;
                    end.first.get_or_insert(error);
                }
            }
        }
        // Only the last writer sets the length. The caller decides the name and permissions after joining.
        if self.parts_left.fetch_sub(1, Ordering::AcqRel) == 1 {
            // Pieces that were not written may be the last.
            if let Err(error) = file.set_len(size_of(&self.pieces)) {
                end.unwritten = Some(if_it_is_the_file(error)?);
            }
        }
        Ok((self.identity, *part, end))
    }
}

impl PartEnd {
    // Workers return one result per part, even for empty files. Keep the
    // details only on failure. A cancellation still has no part at all.
    fn trouble(self) -> Option<Box<PartEnd>> {
        match self {
            PartEnd {
                unread: 0, first: None, unwritten: None, failed_before_last: false, unmarked: None,
            } => None,
            other => Some(Box::new(other)),
        }
    }

    fn add(&mut self, next: PartEnd) {
        self.unread += next.unread;
        self.first = self.first.take().or(next.first);
        self.unwritten = self.unwritten.take().or(next.unwritten);
        self.failed_before_last |= next.failed_before_last;
    }
}

/// The descriptor can also be an O_PATH handle to the link itself. No lookup by name.
fn set_owner(file: &File, ids: (u32, u32)) -> io::Result<()> {
    const AT_EMPTY_PATH: u32 = 0x1000;
    const AT_SYMLINK_NOFOLLOW: u32 = 0x100;
    let (user, group) = ids;
    if user == u32::MAX || group == u32::MAX {
        return Err(io::Error::other("invalid or missing user or group number"));
    }
    let before = file.metadata()?;
    if (before.uid(), before.gid()) == ids {
        return Ok(());
    }
    if before.uid() != user && !before.is_symlink() {
        // Do not transfer even temporary owner rights to the next account.
        file.set_permissions(Permissions::from_mode(0))?;
    }
    done(linux::fchownat(file.as_raw_fd() as u32, b"\0", user, group, AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW))?;
    let kept = file.metadata()?;
    if (kept.uid(), kept.gid()) != ids {
        return Err(io::Error::other(format!("the file system kept user {} and group {}", kept.uid(), kept.gid())));
    }
    Ok(())
}

impl Finish {
    fn apply(&self, file: &File, open_disk: bool) -> io::Result<Option<Missing>> {
        // Owners and permissions can't be set on such a disk, which was said once for all entries.
        if open_disk {
            let lost = attributes::apply(file, self.extras.attributes.as_deref()).map_or_else(Some, |(_, lost)| lost);
            set_modified(file, self.modified)?;
            return Ok(lost.map(Missing::Attributes));
        }
        if let Some(ids) = self.extras.owner {
            let made_by = file.metadata()?.uid();
            if let Err(error) = set_owner(file, ids) {
                // It stays with the account that restores, which gets the saved rights of an owner. Who the group and others
                // would be is unknown. A file system that gave it to somebody else gets no rights for them. The user number
                // of this process says nothing here, since a mount can show another one for what the process makes.
                let ours = file.metadata()?.uid() == made_by;
                file.set_permissions(Permissions::from_mode(if ours { self.permissions & 0o700 } else { 0 }))?;
                let time = set_modified(file, self.modified).err().map(|error| format!(". {error}")).unwrap_or_default();
                let why = format!("{error}. Only the owner's permissions were kept. Extended attributes were withheld{time}");
                return Ok(Some(Missing::Owner(ids, io::Error::other(why))));
            }
        }
        let acl = attributes::apply(file, self.extras.attributes.as_deref());
        let restricted = || file.set_permissions(Permissions::from_mode(self.permissions & 0o700));
        let (access, missing) = match acl {
            Err(error) => {
                restricted()?;
                return Ok(Some(Missing::Attributes(error)));
            }
            Ok(result) => result,
        };
        // chmod would change the ACL mask. Check what installing the ACL actually did.
        let mode = file.metadata()?.mode() & 0o7777;
        if access && mode & 0o777 != self.permissions & 0o777 {
            restricted()?;
            return Ok(Some(Missing::Attributes(io::Error::other("the access list disagrees with the saved permissions"))));
        }
        if mode != self.permissions {
            file.set_permissions(Permissions::from_mode(self.permissions))?;
        }
        let kept = file.metadata()?.mode() & 0o7777;
        if kept != self.permissions {
            restricted()?;
            return Err(io::Error::other(format!("the file system keeps {kept:03o} in place of {:03o}", self.permissions)));
        }
        set_modified(file, self.modified)?;
        Ok(missing.map(Missing::Attributes))
    }
}

impl Restored {
    /// Includes faults even when every file could be restored.
    pub fn succeeded(&self) -> bool {
        success(self.missing.len(), self.faults.len()) && !self.open_disk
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
            labels: 0,
            open_disk: false,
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

    fn hard_link(&mut self, path: &Path, error: impl std::fmt::Display) {
        self.add_missing(path, Missing::Entry(io::Error::other(format!("hard link: {error}"))));
    }

    fn add_missing(&mut self, path: &Path, what: Missing) {
        if let Missing::Owner(ids, _) = &what {
            *self.owners.entry(*ids).or_insert(0) += 1;
        }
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
            self.add_missing(&path(), error);
        }
    }

    fn list(&mut self, path: impl Fn() -> PathBuf, is_special: bool, omitted: bool) {
        for (is_there, what) in [
            (is_special, LeftOut::Special),
            (omitted && !is_special, LeftOut::SpecialBits),
        ] {
            if is_there {
                let path = path();
                self.add_missing(&path, Missing::Omitted(what));
                self.left_out.push((path, what));
            }
        }
    }
}

/// Whether the folder that was just made lies on a disk that keeps no permissions. A folder that somebody else put in its
/// place on a disk that does keep them must not pass: there, changing our own folder's permissions works, and changing
/// another's is refused.
fn keeps_no_permissions(kind: u64, folder: &OpenFolder, above: &OpenFolder) -> io::Result<bool> {
    let by_design = kind == MSDOS || kind == EXFAT;
    if !(by_design || kind == FUSE || NTFS.contains(&kind) || SMB.contains(&kind)) {
        return Ok(false);
    }
    let looks = |file: &File| file.metadata().map(|m| (m.dev(), m.uid(), m.gid(), m.mode() & 0o7777));
    let file = folder.as_file();
    let before = looks(file)?;
    let (device, user, group, mode) = looks(above.as_file())?;
    // A setgid bit of the folder above comes with the new one.
    if (before.0, before.1, before.2, before.3 & 0o777) != (device, user, group, mode & 0o777) {
        return Ok(false);
    }
    let other = if before.3 & 0o777 == 0o500 { 0o700 } else { 0o500 };
    let refused = match file.set_permissions(Permissions::from_mode(other)) {
        Ok(()) => false,
        Err(error) if error.raw_os_error() == Some(EPERM) => true,
        Err(error) => return Err(error),
    };
    if looks(file)? != before {
        file.set_permissions(Permissions::from_mode(before.3))?;
        return Ok(false);
    }
    Ok(!refused || by_design || before.1 == linux::geteuid() as u32)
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
