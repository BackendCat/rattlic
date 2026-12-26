//! Reading the files of the machine for a backup.

use crate::error::Error;
use crate::lock::Watch;
use crate::maker::names_in;
use crate::open_folder::{Identity, OpenFolder, done};
use crate::packer::Packer;
use crate::path_text::path_text;
use crate::requests::{Requests, Thing};
use crate::texts::{self, FIRST_SECOND, LAST_SECOND, NewContent, NewNode, S_IFBLK, S_IFCHR, S_IFDIR, S_IFIFO, S_IFLNK, S_IFMT, S_IFREG, S_IFSOCK};
use crate::work::in_parallel;
use crate::zone::Zone;
use chunking::{Cutter, LARGEST, Uncut};
use repository::{Content, Id, Kind, Time, read_tree};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::linux;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

/// So many bytes are read at once.
const READ_BYTES: u64 = 1 << 20;
/// Linux allows a link no more than 4095 bytes.
const LINK_BYTES: usize = 4096;
/// The most that Linux allows for the names of a file's attributes together, and for the value of each.
const ATTRIBUTE_BYTES: usize = 64 << 10;
const EACCES: i32 = 13;
const ENOTSUP: i32 = 95;
/// Each of the folders that lie in each other is open meanwhile, and Linux gives a program 1024 open files.
const DEEPEST: usize = 900;

/// The size of a `struct statfs`, and what it starts with for `/proc` and `/sys`.
const STATFS_BYTES: usize = 120;
const PROC: u64 = 0x9fa0;
const SYSFS: u64 = 0x62656572;

/// What was read of the machine.
#[derive(Default)]
pub struct Saved {
    pub files: usize,
    pub folders: usize,
    pub changed_folders: usize,
    observed: Vec<(PathBuf, Time, Time)>,
    /// Until the comparison with earlier snapshots, these still count as missing.
    pub(crate) recovery: BTreeSet<PathBuf>,
    pub(crate) empty: Vec<PathBuf>,
    pub links: usize,
    pub specials: usize,
    /// Of all files.
    pub bytes: u64,
    /// What could not be read, or not well.
    pub missing: Vec<(PathBuf, Unsaved)>,
    /// What a backup leaves out on purpose.
    pub left_out: Vec<(PathBuf, Skipped)>,
}

impl Saved {
    /// Change only the report, after the decision about gaps.
    pub(crate) fn report_recovery_folders(&mut self) {
        if self.recovery.is_empty() {
            return;
        }
        self.missing.retain(|(path, what)| {
            if self.recovery.contains(path) && matches!(what, Unsaved::Entry(error) if error.raw_os_error() == Some(EACCES)) {
                self.left_out.push((path.clone(), Skipped::Recovery));
                return false;
            }
            true
        });
        self.left_out.sort_by(|one, other| one.0.cmp(&other.0));
    }

    /// A move into a folder already closed can escape both listings.
    pub(crate) fn check_folders(&mut self) {
        for (path, written, status) in std::mem::take(&mut self.observed) {
            if !folder_now(&path).is_ok_and(|after| {
                !steps::backup::folder_changed(&written, &modified(&after), &status, &changed(&after))
            }) {
                self.changed_folders += 1;
            }
        }
    }
}

fn folder_now(path: &Path) -> io::Result<Metadata> {
    if path.as_os_str().as_bytes().len() < 4096 {
        return fs::symlink_metadata(path);
    }
    // A path longer than Linux accepts can still be saved by opening one folder at a time.
    let mut folder = OpenFolder::on_the_way(Path::new("/"))?;
    for name in path.iter().skip(1) {
        folder = folder.folder(Path::new(name))?;
    }
    folder.as_file().metadata()
}

#[derive(Debug)]
pub enum Unsaved {
    /// Nothing of it is in the snapshot.
    Entry(io::Error),
    /// The file is there, but may be a mix of what it was at several moments.
    Changed,
    /// It was asked for, and nothing of it is in the snapshot.
    LeftOut,
    /// It was asked for, and something else got its name while the backup ran. One of the two is in the snapshot.
    Replaced,
    /// It is there without its extended attributes, or without some of them.
    Attributes(io::Error),
}

#[derive(Debug, Clone, Copy)]
pub enum Skipped {
    Socket,
    /// Linux makes up what is in there.
    System,
    Recovery,
    Repository,
}

pub(crate) struct Source<'a> {
    pub(crate) packer: &'a Packer<'a>,
    pub(crate) watch: &'a Watch,
    cutter: Cutter,
    zone: &'a Zone,
    users: BTreeMap<u32, Vec<u8>>,
    groups: BTreeMap<u32, Vec<u8>>,
    /// The folders of the repository, which are not saved into itself.
    repository: BTreeSet<Identity>,
    requests: &'a Requests,
    /// What was saved of them.
    requested: Mutex<Requests>,
    /// Files with several names.
    linked: Mutex<BTreeMap<Identity, Linked>>,
    saved: Mutex<Saved>,
}

struct Linked {
    names: Vec<PathBuf>,
    /// What was read by the first name.
    content: (Vec<Id>, u64),
    is_same_by_all: bool,
}

/// Why something was not saved.
enum Failure {
    /// The rest can still be saved.
    Here(io::Error),
    Everywhere(Error),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Failure {
        Failure::Here(error)
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        Failure::Everywhere(error)
    }
}

/// What was found under a name.
enum Entry {
    Node(NewNode),
    Folder,
    Nothing,
}

impl<'a> Source<'a> {
    pub(crate) fn new(
        packer: &'a Packer<'a>,
        watch: &'a Watch,
        cutter: Cutter,
        zone: &'a Zone,
        repository: BTreeSet<Identity>,
        requests: &'a Requests,
    ) -> Source<'a> {
        let (users, groups) = (names_in("/etc/passwd"), names_in("/etc/group"));
        let (requested, linked, saved) = (Mutex::default(), Mutex::default(), Mutex::default());
        Source { packer, watch, cutter, zone, users, groups, repository, requests, requested, linked, saved }
    }

    pub(crate) fn finish(self) -> Saved {
        let mut saved = self.saved.into_inner().unwrap();
        let mut requested = self.requested.into_inner().unwrap();
        for (path, asked) in self.requests {
            let what = match requested.remove(path) {
                Some(thing) if thing == *asked && Thing::at(path).is_ok_and(|now| now == *asked) => continue,
                Some(_) => Unsaved::Replaced,
                None if saved.missing.iter().any(|(missing, _)| missing == path) => continue,
                None => Unsaved::LeftOut,
            };
            saved.missing.push((path.clone(), what));
        }
        // restic restores one file for all names, so one of the contents would be lost.
        for linked in self.linked.into_inner().unwrap().into_values().filter(|linked| !linked.is_same_by_all) {
            for name in linked.names {
                if !saved.missing.iter().any(|(path, what)| *path == name && matches!(what, Unsaved::Changed)) {
                    saved.missing.push((name, Unsaved::Changed));
                }
            }
        }
        saved.missing.sort_by(|one, other| one.0.cmp(&other.0));
        saved.left_out.sort_by(|one, other| one.0.cmp(&other.0));
        saved
    }

    /// Saves these places, each given by the names that lead to it from `/`, and gives the tree of `/`. It has no other entries
    /// than those that lead to them. The places are in order, and none lies in another.
    pub(crate) fn top(&self, places: &[Vec<Vec<u8>>]) -> Result<Id, Error> {
        if places.iter().any(Vec::is_empty) {
            let root = Path::new("/");
            let id = OpenFolder::at(root).map_err(Failure::from).and_then(|folder| {
                let before = folder.as_file().metadata()?;
                self.note(root, &before);
                self.listing(&folder, root, 0, &before)
            });
            return id.map_err(|failure| match failure {
                Failure::Here(error) => Error::File(root.to_path_buf(), error),
                Failure::Everywhere(error) => error,
            });
        }
        self.leading_to(Path::new("/"), places)
    }

    fn leading_to(&self, above: &Path, places: &[Vec<Vec<u8>>]) -> Result<Id, Error> {
        let mut nodes = Vec::new();
        for group in places.chunk_by(|one, other| one[0] == other[0]) {
            let name = &group[0][0];
            let path = above.join(OsStr::from_bytes(name));
            let failed = |error| Error::File(path.clone(), error);
            if group[0].len() == 1 {
                let folder = OpenFolder::on_the_way(above).map_err(failed)?;
                nodes.extend(self.entries(&folder, above, vec![name.clone()], 0)?);
                continue;
            }
            // A link that leads to the place is saved as the folder that it stands for.
            let below: Vec<Vec<Vec<u8>>> = group.iter().map(|place| place[1..].to_vec()).collect();
            let tree = self.leading_to(&path, &below)?;
            let metadata = fs::metadata(&path).map_err(failed)?;
            let attributes = self.attributes(&path, &path);
            nodes.push(self.node(&path, NewContent::Folder(tree), &metadata, attributes));
        }
        self.save_tree(&nodes)
    }

    /// Saves all that lies in the folder, and gives its tree.
    fn listing(&self, folder: &OpenFolder, path: &Path, depth: usize, before: &Metadata) -> Result<Id, Failure> {
        if depth > DEEPEST {
            return Err(io::Error::other(format!("it lies in more than {DEEPEST} folders")).into());
        }
        // A changing folder can give the same name twice. Only one entry can be restored there.
        let mut names = folder.names()?;
        names.dedup();
        if names.is_empty() {
            self.saved.lock().unwrap().empty.push(path.to_path_buf());
        }
        let nodes = self.entries(folder, path, names, depth)?;
        self.saved.lock().unwrap().observed.push((path.to_path_buf(), modified(before), changed(before)));
        Ok(self.save_tree(&nodes)?)
    }

    /// The names are in order.
    fn entries(&self, folder: &OpenFolder, path: &Path, names: Vec<Vec<u8>>, depth: usize) -> Result<Vec<NewNode>, Error> {
        let entries = in_parallel(&names, || (), |(), name| {
            let path = path.join(OsStr::from_bytes(name));
            self.watch.go_on()?;
            self.or_missing(&path, self.entry(folder, name, &path)).map(|entry| entry.unwrap_or(Entry::Nothing))
        });
        let mut nodes = Vec::new();
        for (name, entry) in names.iter().zip(entries) {
            let path = path.join(OsStr::from_bytes(name));
            match entry? {
                Entry::Node(node) => nodes.push(node),
                Entry::Folder => nodes.extend(self.or_missing(&path, self.folder(folder, name, &path, depth))?.flatten()),
                Entry::Nothing => {}
            }
        }
        Ok(nodes)
    }

    fn or_missing<T>(&self, path: &Path, result: Result<T, Failure>) -> Result<Option<T>, Error> {
        match result {
            Ok(it) => Ok(Some(it)),
            Err(Failure::Here(error)) => {
                self.miss(path, Unsaved::Entry(error));
                Ok(None)
            }
            Err(Failure::Everywhere(error)) => Err(error),
        }
    }

    /// Saves whatever has this name, unless it is a folder.
    fn entry(&self, folder: &OpenFolder, name: &[u8], path: &Path) -> Result<Entry, Failure> {
        let entry = folder.entry(Path::new(OsStr::from_bytes(name)))?;
        let metadata = entry.metadata()?;
        let content = match metadata.mode() & S_IFMT {
            S_IFDIR => return Ok(Entry::Folder),
            S_IFSOCK => {
                self.skip(path, Skipped::Socket);
                return Ok(Entry::Nothing);
            }
            S_IFREG => {
                let file = folder.file_to_read(Path::new(OsStr::from_bytes(name)))?;
                return self.file(file, path).map(Entry::Node);
            }
            S_IFLNK => {
                self.saved.lock().unwrap().links += 1;
                NewContent::Link(leads_to(&entry)?)
            }
            S_IFCHR | S_IFBLK => NewContent::Device(metadata.rdev()),
            S_IFIFO => NewContent::Pipe,
            _ => return Err(io::Error::other("it is of a kind that Linux does not name").into()),
        };
        if !matches!(content, NewContent::Link(_)) {
            self.saved.lock().unwrap().specials += 1;
        }
        let attributes = self.attributes(&through(&entry), path);
        Ok(Entry::Node(self.node(path, content, &metadata, attributes)))
    }

    fn file(&self, mut file: File, path: &Path) -> Result<NewNode, Failure> {
        let before = file.metadata()?;
        if !before.is_file() {
            return Err(io::Error::other("it became something else while it was read").into());
        }
        let mut buffer = vec![0; before.len().saturating_add(1).min(READ_BYTES) as usize];
        let mut uncut = Uncut::new();
        let mut pieces = Vec::new();
        let mut size = 0;
        let mut is_whole = false;
        loop {
            // The cutter has to see as much as the longest piece may have.
            if uncut.len() < LARGEST {
                while !is_whole && uncut.len() < 2 * LARGEST {
                    self.watch.go_on()?;
                    let count = match file.read(&mut buffer) {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        count => count?,
                    };
                    uncut.push(&buffer[..count]);
                    size += count as u64;
                    self.watch.bytes.fetch_add(count as u64, Ordering::Relaxed);
                    is_whole = count == 0;
                }
            }
            let Some(piece) = uncut.next_piece(&self.cutter) else { break };
            pieces.push(self.packer.add(Kind::Data, &piece)?);
        }
        let after = file.metadata()?;
        let marks = |metadata: &Metadata| (metadata.len(), modified(metadata), changed(metadata));
        if marks(&before) != marks(&after) || size != before.len() {
            self.miss(path, Unsaved::Changed);
        }
        {
            let mut saved = self.saved.lock().unwrap();
            saved.files += 1;
            saved.bytes += size;
        }
        self.watch.files.fetch_add(1, Ordering::Relaxed);
        if before.nlink() > 1 {
            let content = (pieces.clone(), size);
            let mut linked = self.linked.lock().unwrap();
            let first = linked.entry(Identity::of(&before)).or_insert_with(|| Linked { names: Vec::new(), content: content.clone(), is_same_by_all: true });
            first.names.push(path.to_path_buf());
            first.is_same_by_all &= first.content == content;
        }
        let attributes = self.attributes(&through(&file), path);
        Ok(self.node(path, NewContent::File(pieces, size), &before, attributes))
    }

    /// `None` if it is left out.
    fn folder(&self, above: &OpenFolder, name: &[u8], path: &Path, depth: usize) -> Result<Option<NewNode>, Failure> {
        let child = Path::new(OsStr::from_bytes(name));
        let folder = match above.folder(child) {
            Ok(folder) => folder,
            Err(error) => {
                if name == b"lost+found" && error.raw_os_error() == Some(EACCES) && !self.requests.contains_key(path)
                    && above.is_mount().unwrap_or(false)
                    && above.entry(child).and_then(|file| file.metadata()).is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o044 == 0)
                {
                    self.saved.lock().unwrap().recovery.insert(path.to_path_buf());
                }
                return Err(Failure::Here(error));
            }
        };
        let metadata = folder.as_file().metadata()?;
        if self.repository.contains(&Identity::of(&metadata)) {
            self.skip(path, Skipped::Repository);
            return Ok(None);
        }
        if metadata.dev() != above.as_file().metadata()?.dev() && is_made_up(&folder)? {
            self.skip(path, Skipped::System);
            return Ok(None);
        }
        let tree = self.listing(&folder, path, depth + 1, &metadata)?;
        self.saved.lock().unwrap().folders += 1;
        let attributes = self.attributes(&through(folder.as_file()), path);
        Ok(Some(self.node(path, NewContent::Folder(tree), &metadata, attributes)))
    }

    /// The entry for what is all saved now.
    fn node(&self, path: &Path, content: NewContent, metadata: &Metadata, attributes: Vec<(String, Vec<u8>)>) -> NewNode {
        self.note(path, metadata);
        let name_of = |names: &BTreeMap<u32, Vec<u8>>, number| (number, names.get(&number).cloned().unwrap_or_default());
        NewNode {
            name: path.file_name().unwrap_or_default().as_bytes().to_vec(),
            content,
            mode: metadata.mode(),
            modified: modified(metadata),
            changed: changed(metadata),
            user: name_of(&self.users, metadata.uid()),
            group: name_of(&self.groups, metadata.gid()),
            inode: metadata.ino(),
            file_system: metadata.dev(),
            links: metadata.nlink(),
            attributes,
        }
    }

    /// Saves a listing, after the reader that a restore uses found each entry in it.
    fn save_tree(&self, nodes: &[NewNode]) -> Result<Id, Error> {
        let text = texts::tree(nodes, self.zone);
        let read = read_tree(&text).filter(|tree| tree.odd.is_empty() && tree.nodes.len() == nodes.len());
        let is_same = |(read, node): (&repository::Node, &NewNode)| {
            let is_content = match (&read.content, &node.content) {
                (Content::File(read), NewContent::File(pieces, _)) => read == pieces,
                (Content::Folder(read), NewContent::Folder(tree)) => read == tree,
                (Content::Link(read), NewContent::Link(leads_to)) => read == leads_to,
                (Content::Special, NewContent::Device(_) | NewContent::Pipe) => true,
                _ => false,
            };
            is_content && read.name == node.name && read.permissions == node.mode & 0o777 && read.modified == node.modified
        };
        if !read.is_some_and(|tree| tree.nodes.iter().zip(nodes).all(is_same)) {
            return Err(Error::Unreadable("the listing of a folder"));
        }
        self.packer.add(Kind::Tree, &text)
    }

    /// The extended attributes of what this path leads to, among them the access lists. The second path is its name for people.
    fn attributes(&self, file: &Path, path: &Path) -> Vec<(String, Vec<u8>)> {
        let mut attributes = Vec::new();
        let names = match read_attribute(file, None) {
            Ok(names) => names,
            Err(error) => {
                self.miss(path, Unsaved::Attributes(error));
                return attributes;
            }
        };
        for name in names.split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
            let as_text = str::from_utf8(name).map_err(|_| io::Error::other("the name of one is not UTF-8"));
            match as_text.and_then(|text| Ok((text.to_string(), read_attribute(file, Some(name))?))) {
                Ok(attribute) => attributes.push(attribute),
                Err(error) => self.miss(path, Unsaved::Attributes(error)),
            }
        }
        attributes
    }

    /// Remembers what was saved of a request.
    fn note(&self, path: &Path, metadata: &Metadata) {
        if self.requests.contains_key(path) {
            self.requested.lock().unwrap().insert(path.to_path_buf(), Thing::of(metadata));
        }
    }

    fn miss(&self, path: &Path, what: Unsaved) {
        self.saved.lock().unwrap().missing.push((path.to_path_buf(), what));
    }

    fn skip(&self, path: &Path, what: Skipped) {
        self.saved.lock().unwrap().left_out.push((path.to_path_buf(), what));
    }
}

/// The path of an open file, also of one that was only opened to look at it, and so of a link itself.
fn through(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

/// The value of an attribute, or the names of all, each with a zero at its end. A file system without attributes has none.
fn read_attribute(file: &Path, name: Option<&[u8]>) -> io::Result<Vec<u8>> {
    let file = path_text(file.as_os_str().as_bytes())?;
    let name = name.map(path_text).transpose()?;
    let mut value = vec![0; ATTRIBUTE_BYTES];
    let count = match &name {
        Some(name) => linux::getxattr(&file, name, &mut value),
        None => linux::listxattr(&file, &mut value),
    };
    match done(count) {
        Ok(()) => {
            value.truncate(count as usize);
            Ok(value)
        }
        Err(error) if error.raw_os_error() == Some(ENOTSUP) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn leads_to(link: &File) -> io::Result<Vec<u8>> {
    let mut path = vec![0; LINK_BYTES];
    let count = linux::readlinkat(link.as_raw_fd() as u32, b"\0", &mut path, LINK_BYTES as u32);
    done(count)?;
    path.truncate(count as usize);
    Ok(path)
}

/// Whether the folder is one of `/proc` or `/sys`. They have files without end.
fn is_made_up(folder: &OpenFolder) -> io::Result<bool> {
    let mut about = [0; STATFS_BYTES];
    done(linux::fstatfs(folder.descriptor(), &mut about))?;
    let kind = u64::from_le_bytes(*about.first_chunk::<8>().expect("it is longer"));
    Ok(kind == PROC || kind == SYSFS)
}

fn modified(metadata: &Metadata) -> Time {
    writable(metadata.mtime(), metadata.mtime_nsec())
}

fn changed(metadata: &Metadata) -> Time {
    writable(metadata.ctime(), metadata.ctime_nsec())
}

/// The nearest time that the format has.
fn writable(seconds: i64, nanoseconds: i64) -> Time {
    Time { seconds: seconds.clamp(FIRST_SECOND, LAST_SECOND), nanoseconds: nanoseconds as u32 }
}
