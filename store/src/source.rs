//! Reading the files of the machine for a backup.

use crate::error::Error;
use crate::lock::Watch;
use crate::maker::names_in;
use crate::open_folder::{Identity, OpenFolder, done};
use crate::packer::Packer;
use crate::path_text::path_text;
use crate::requests::{Requests, Thing};
use crate::texts::{self, FIRST_SECOND, LAST_SECOND, S_IFBLK, S_IFCHR, S_IFDIR, S_IFIFO, S_IFLNK, S_IFMT, S_IFREG, S_IFSOCK};
use crate::work::in_parallel;
use crate::zone::Zone;
use chunking::{Cutter, LARGEST, Uncut};
use repository::{Id, Kind, Named, Time};
use steps::saved::{Answer, EACCES, NewContent, NewNode, account, reads_back};
pub use steps::saved::{Skipped, Unsaved};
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
    pub(crate) recovery: steps::saved::RecoveryFolders,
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
        self.missing = steps::saved::report_recovery(&self.recovery, std::mem::take(&mut self.missing), &mut self.left_out);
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
    Done(Answer),
    Folder(Vec<u8>),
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
        let mut names = Vec::new();
        let mut answers = Vec::new();
        for group in places.chunk_by(|one, other| one[0] == other[0]) {
            let name = &group[0][0];
            names.push(name.clone());
            let path = above.join(OsStr::from_bytes(name));
            let failed = |error| Error::File(path.clone(), error);
            if group[0].len() == 1 {
                let folder = OpenFolder::on_the_way(above).map_err(failed)?;
                answers.extend(self.entries(&folder, above, std::slice::from_ref(name), 0)?);
                continue;
            }
            // A link that leads to the place is saved as the folder that it stands for.
            let below: Vec<Vec<Vec<u8>>> = group.iter().map(|place| place[1..].to_vec()).collect();
            let tree = self.leading_to(&path, &below)?;
            let folder = OpenFolder::on_the_way(&path).map_err(failed)?;
            let (metadata, attributes) = self.folder_marks(&folder, &path).map_err(failed)?;
            answers.push(Answer::Keep(self.node(&path, NewContent::Folder(tree), &metadata, attributes)));
        }
        self.save_tree(above, &names, answers)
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
        let answers = self.entries(folder, path, &names, depth)?;
        self.saved.lock().unwrap().observed.push((path.to_path_buf(), modified(before), changed(before)));
        Ok(self.save_tree(path, &names, answers)?)
    }

    /// Resolve folders on the walking thread, keeping the name that went to the worker.
    fn entries(&self, folder: &OpenFolder, path: &Path, names: &[Vec<u8>], depth: usize) -> Result<Vec<Answer>, Error> {
        let entries = in_parallel(names, || Box::new([0; ATTRIBUTE_BYTES]), |buffer, name| {
            self.watch.go_on()?;
            let child = path.join(OsStr::from_bytes(name));
            match self.entry(folder, name, &child, buffer) {
                Ok(entry) => Ok(entry),
                Err(Failure::Here(error)) => Ok(Entry::Done(Answer::Miss(name.clone(), error))),
                Err(Failure::Everywhere(error)) => Err(error),
            }
        });
        let mut answers = Vec::with_capacity(entries.len());
        for entry in entries {
            answers.push(match entry? {
                Entry::Done(answer) => answer,
                Entry::Folder(name) => {
                    let child = path.join(OsStr::from_bytes(&name));
                    match self.folder(folder, &name, &child, depth) {
                        Ok(answer) => answer,
                        Err(Failure::Here(error)) => Answer::Miss(name, error),
                        Err(Failure::Everywhere(error)) => return Err(error),
                    }
                }
            });
        }
        Ok(answers)
    }

    /// Saves whatever has this name, unless it is a folder.
    fn entry(&self, folder: &OpenFolder, name: &[u8], path: &Path, buffer: &mut [u8; ATTRIBUTE_BYTES]) -> Result<Entry, Failure> {
        let entry = folder.entry(Path::new(OsStr::from_bytes(name)))?;
        let metadata = entry.metadata()?;
        let content = match metadata.mode() & S_IFMT {
            S_IFDIR => return Ok(Entry::Folder(name.to_vec())),
            S_IFSOCK => return Ok(Entry::Done(Answer::Skip(name.to_vec(), Skipped::Socket))),
            S_IFREG => {
                let file = folder.file_to_read(Path::new(OsStr::from_bytes(name)))?;
                return Ok(Entry::Done(Answer::Keep(self.file(file, path, buffer)?)));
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
        let mut attributes = self.attributes(AttributeFile::Path(&through(&entry)), path, buffer);
        if attributes.changed(&metadata, &entry.metadata()?) {
            self.miss(path, Unsaved::Changed);
        }
        Ok(Entry::Done(Answer::Keep(self.node(path, content, &metadata, attributes))))
    }

    fn file(&self, mut file: File, path: &Path, attribute_buffer: &mut [u8; ATTRIBUTE_BYTES]) -> Result<NewNode, Failure> {
        let before = file.metadata()?;
        if !before.is_file() {
            return Err(io::Error::other("it became something else while it was read").into());
        }
        let mut buffer = vec![0; before.len().saturating_add(1).min(READ_BYTES) as usize];
        let mut uncut = Uncut::new();
        let mut previous = None;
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
            let named = Named::after(piece, previous.as_ref());
            pieces.push(self.packer.add(Kind::Data, &named)?);
            // Hold at most one small piece per reader. Still read and cut the entire file.
            previous = (named.bytes().len() <= 1 << 20).then_some(named);
        }
        let mut attributes = self.attributes(AttributeFile::Open(&file), path, attribute_buffer);
        let after = file.metadata()?;
        if attributes.changed(&before, &after) || before.len() != after.len() || modified(&before) != modified(&after) || size != before.len() {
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
        Ok(self.node(path, NewContent::File(pieces, size), &before, attributes))
    }

    fn folder(&self, above: &OpenFolder, name: &[u8], path: &Path, depth: usize) -> Result<Answer, Failure> {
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
            return Ok(Answer::Skip(name.to_vec(), Skipped::Repository));
        }
        if metadata.dev() != above.as_file().metadata()?.dev() && is_made_up(&folder)? {
            return Ok(Answer::Skip(name.to_vec(), Skipped::System));
        }
        let tree = self.listing(&folder, path, depth + 1, &metadata)?;
        self.saved.lock().unwrap().folders += 1;
        let (metadata, attributes) = self.folder_marks(&folder, path)?;
        Ok(Answer::Keep(self.node(path, NewContent::Folder(tree), &metadata, attributes)))
    }

    fn folder_marks(&self, folder: &OpenFolder, path: &Path) -> io::Result<(Metadata, Attributes)> {
        let file = folder.as_file();
        let before = file.metadata()?;
        let mut attributes = self.attributes(AttributeFile::Path(&through(file)), path, &mut Box::new([0; ATTRIBUTE_BYTES]));
        if attributes.changed(&before, &file.metadata()?) {
            self.miss(path, Unsaved::Changed);
        }
        Ok((before, attributes))
    }

    /// The entry for what is all saved now.
    fn node(&self, path: &Path, content: NewContent, metadata: &Metadata, attributes: Attributes) -> NewNode {
        self.note(path, metadata);
        let name_of = |names: &BTreeMap<u32, Vec<u8>>, number| (number, names.get(&number).cloned().unwrap_or_default());
        NewNode {
            name: path.file_name().unwrap_or_default().as_bytes().to_vec(),
            content,
            // Without the access ACL, the mask would give its rights to the whole owning group.
            mode: if attributes.lost_access { metadata.mode() & !0o7077 } else { metadata.mode() },
            modified: modified(metadata),
            changed: changed(metadata),
            user: name_of(&self.users, metadata.uid()),
            group: name_of(&self.groups, metadata.gid()),
            inode: metadata.ino(),
            file_system: metadata.dev(),
            links: metadata.nlink(),
            attributes: attributes.values,
        }
    }

    /// Saves a listing, after the reader that a restore uses found each entry in it.
    fn save_tree(&self, path: &Path, names: &[Vec<u8>], answers: Vec<Answer>) -> Result<Id, Error> {
        let nodes = {
            let mut saved = self.saved.lock().unwrap();
            let Saved { missing, left_out, .. } = &mut *saved;
            account(path, names, answers, missing, left_out).ok_or(Error::Unreadable("the listing of a folder"))?
        };
        let text = texts::tree(&nodes, self.zone);
        if !reads_back(&text, &nodes) {
            return Err(Error::Unreadable("the listing of a folder"));
        }
        self.packer.add(Kind::Tree, &Named::after(text, None))
    }

    /// The worker keeps the buffer between entries. Only the bytes returned by each call belong to this file.
    fn attributes(&self, file: AttributeFile<'_>, path: &Path, buffer: &mut [u8; ATTRIBUTE_BYTES]) -> Attributes {
        let mut attributes = Attributes::default();
        let names = match read_attribute(&file, None, buffer) {
            Ok(names) => names,
            Err(error) => {
                self.miss(path, Unsaved::Attributes(error));
                attributes.lost_access = true;
                return attributes;
            }
        };
        for name in names.split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
            let as_text = str::from_utf8(name).map_err(|_| io::Error::other("the name of one is not UTF-8"));
            match as_text.and_then(|_| read_attribute(&file, Some(name), buffer)) {
                Ok(value) => attributes.values.push(repository::Attribute { name: name.to_vec(), value }),
                Err(error) => {
                    attributes.lost_access |= name == b"system.posix_acl_access";
                    let error = io::Error::other(format!("{:?}: {error}", String::from_utf8_lossy(name)));
                    self.miss(path, Unsaved::Attributes(error));
                }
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
}

#[derive(Default)]
struct Attributes {
    values: Vec<repository::Attribute>,
    lost_access: bool,
}

impl Attributes {
    /// A mask read before an ACL disappeared is not a set of rights for the owning group.
    fn changed(&mut self, before: &Metadata, after: &Metadata) -> bool {
        let marks = |m: &Metadata| (m.ctime(), m.ctime_nsec(), m.mode(), m.uid(), m.gid());
        if marks(before) == marks(after) {
            return false;
        }
        self.values.clear();
        self.lost_access = true;
        true
    }
}

/// The path of an open file, also of one that was only opened to look at it, and so of a link itself.
fn through(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

/// Only a regular file opened for reading can use the descriptor here. O_PATH needs the path through /proc.
enum AttributeFile<'a> {
    Open(&'a File),
    Path(&'a Path),
}

/// The value of an attribute, or the names of all, each with a zero at its end.
fn read_attribute(file: &AttributeFile<'_>, name: Option<&[u8]>, buffer: &mut [u8; ATTRIBUTE_BYTES]) -> io::Result<Vec<u8>> {
    let name = name.map(path_text).transpose()?;
    let count = match file {
        AttributeFile::Open(file) => match &name {
            Some(name) => linux::fgetxattr(file.as_raw_fd() as u32, name, buffer),
            None => linux::flistxattr(file.as_raw_fd() as u32, buffer),
        },
        AttributeFile::Path(path) => {
            let file = path_text(path.as_os_str().as_bytes())?;
            match &name {
                Some(name) => linux::getxattr(&file, name, buffer),
                None => linux::listxattr(&file, buffer),
            }
        }
    };
    done(count)?;
    Ok(buffer[..count as usize].to_vec())
}

pub(crate) fn leads_to(link: &File) -> io::Result<Vec<u8>> {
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
