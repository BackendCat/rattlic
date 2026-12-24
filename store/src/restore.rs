use crate::error::Error;
use crate::folder::{Found, Packs, Repository};
use crate::room::{Extent, Room};
use crate::work::in_parallel;
use repository::{Content, Id, Index, Kind, Piece, Time, open_tree, plan, size_of};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

/// `open`'s flags to get a link itself, and not what it leads to.
const O_PATH: i32 = 0o10000000;
const O_NOFOLLOW: i32 = 0o400000;

/// A thread takes about this many bytes of a file at once.
const PART_BYTES: u64 = 16 << 20;

/// restic cuts a run of zeros into pieces of this length, whose hash this is.
const HOLE_BYTES: u32 = 512 << 10;
const HOLE: Id = [
    0x07, 0x85, 0x4d, 0x2f, 0xef, 0x29, 0x7a, 0x06, 0xba, 0x81, 0x68, 0x5e, 0x66, 0x0c, 0x33, 0x2d, 0xe3, 0x6d, 0x5d, 0x18, 0xd5,
    0x46, 0x92, 0x7d, 0x30, 0xda, 0xad, 0x6d, 0x7f, 0xda, 0x15, 0x41,
];

/// The errors of a system call that say something of one entry, such as a name that the file system can't have. After any
/// other, such as a full disk, there is no use in going on.
const ABOUT_ONE_ENTRY: [i32; 9] = [EPERM, EACCES, EEXIST, EINVAL, EFBIG, ENAMETOOLONG, ELOOP, EILSEQ, EOPNOTSUPP];
const EPERM: i32 = 1;
const EACCES: i32 = 13;
const EEXIST: i32 = 17;
const EINVAL: i32 = 22;
const EFBIG: i32 = 27;
const ENAMETOOLONG: i32 = 36;
const ELOOP: i32 = 40;
const EILSEQ: i32 = 84;
const EOPNOTSUPP: i32 = 95;

/// What was restored, and all that was not although the snapshot has it.
pub struct Restored {
    /// Where it is: the target, or if something is missing the folder beside it whose name ends in `.incomplete`.
    pub folder: PathBuf,
    /// Those that are whole.
    pub files: usize,
    pub folders: usize,
    pub links: usize,
    pub bytes: u64,
    /// What could not be restored. Here and below, paths start in the folder.
    pub missing: Vec<(PathBuf, Missing)>,
    /// What is wrong with index files, and whether another program changed the repository. Nothing needs to be missing then.
    pub faults: Vec<Error>,
    /// What this program never restores.
    pub left_out: Vec<(PathBuf, LeftOut)>,
    /// How many entries belonged to another user and group than the restored ones. No owner is restored.
    pub owners: BTreeMap<(u32, u32), usize>,
}

pub enum Missing {
    /// It could not be made, so it is not there, nor is what was in it.
    Entry(io::Error),
    /// The repository does not have its content. A folder is there and empty, a file is not there.
    Content(Error),
    /// The file could not be written to its end.
    End(io::Error),
    /// The file has zeros in place of so many pieces out of so many. The error is that of the first one.
    Pieces(usize, usize, Error),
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

struct FileToFill {
    path: PathBuf,
    pieces: Vec<Piece>,
    /// What the snapshot says of its size.
    size: Option<u64>,
    finish: Finish,
    parts_left: AtomicUsize,
}

/// Some pieces of the file with the number `file`.
struct Part {
    file: usize,
    start: usize,
    end: usize,
}

/// What went wrong with a part, and did not stop the restore.
#[derive(Default)]
struct PartEnd {
    unread: usize,
    first: Option<Error>,
    unwritten: Option<io::Error>,
    unmarked: Option<io::Error>,
}

#[derive(Default)]
struct Work {
    files: Vec<FileToFill>,
    parts: Vec<Part>,
    folders: Vec<(PathBuf, Finish)>,
    links: Vec<(PathBuf, Vec<u8>, Time)>,
}

impl Repository {
    /// Restores into the folder `target`, which must not exist. It appears under this name only when all is restored and the
    /// system says that it is on the disk. Until then it has the name `target.incomplete`, and keeps that if something is
    /// missing or an error stops the restore. Every byte that is written had the hash that names it.
    pub fn restore(&self, found: &Found, target: &Path, room: Room) -> Result<Restored, Error> {
        let (parent, incomplete) = self.places(target)?;
        let listing = self.listing();
        let mut faults = Vec::new();
        let index = Index::new(&self.readable_packs(&mut faults));
        Extent::of(&found.snapshot.tree, &index, &mut Packs::new(self)).fits(&parent, room)?;

        make_folder(&incomplete).map_err(|error| in_file(&incomplete, error))?;
        // Opened first, since `syncfs` only tells of failed writes from then on.
        let root = File::open(&incomplete).map_err(|error| in_file(&incomplete, error))?;
        let owner = root.metadata().map(|it| (it.uid(), it.gid())).map_err(|error| in_file(&incomplete, error))?;
        let mut restored = Restored::new(&incomplete, faults);
        let work = self.make_entries(&index, &found.snapshot.tree, owner, &mut restored)?;
        self.fill(&index, &work, &mut restored)?;

        // No link is there before all files are written, so none can lead a write out of the folder.
        for (path, leads_to, modified) in work.links {
            if let Err(error) = symlink(OsStr::from_bytes(&leads_to), &path) {
                restored.miss(&path, error, Missing::Entry)?;
                continue;
            }
            restored.links += 1;
            if let Err(error) = mark_link(&path, modified) {
                restored.miss(&path, error, Missing::Marks)?;
            }
        }
        // The last were made inside the first, and their times change with what is made in them.
        for (path, finish) in work.folders.into_iter().rev() {
            if let Err(error) = File::open(&path).and_then(|folder| finish.apply(&folder)) {
                restored.miss(&path, error, Missing::Marks)?;
            }
        }
        sync(&root).map_err(|error| in_file(&incomplete, error))?;

        if restored.missing.is_empty() {
            fs::rename(&incomplete, target).map_err(|error| in_file(target, error))?;
            sync(&root).map_err(|error| in_file(target, error))?;
            restored.folder = target.to_path_buf();
        } else if self.listing() != listing {
            restored.faults.push(Error::Changed);
        }
        Ok(restored)
    }

    /// The folder in which the target will be, and the target's name until it is complete.
    fn places(&self, target: &Path) -> Result<(PathBuf, PathBuf), Error> {
        let is_there = |path: &Path| match path.symlink_metadata() {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(in_file(path, error)),
        };
        let Some(name) = target.file_name() else { return Err(Error::TargetExists(target.to_path_buf())) };
        if is_there(target)? {
            return Err(Error::TargetExists(target.to_path_buf()));
        }
        let mut longer = OsString::from(name);
        longer.push(".incomplete");
        let incomplete = target.with_file_name(longer);
        if is_there(&incomplete)? {
            return Err(Error::Leftover(incomplete));
        }

        let parent = match target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let real = |path: &Path| path.canonicalize().map_err(|error| in_file(path, error));
        let parent = real(parent)?;
        if parent.starts_with(real(&self.folder)?) {
            return Err(Error::InsideRepository(target.to_path_buf()));
        }
        Ok((parent, incomplete))
    }

    /// Makes all folders, and all files without their content.
    fn make_entries(&self, index: &Index, root: &Id, owner: (u32, u32), restored: &mut Restored) -> Result<Work, Error> {
        let mut reader = Packs::new(self);
        let mut work = Work::default();
        let mut waiting = vec![(restored.folder.clone(), *root)];
        while let Some((folder, tree)) = waiting.pop() {
            let nodes = match open_tree(&mut reader, index, &tree) {
                Ok(nodes) => nodes,
                Err(fault) => {
                    restored.add_missing(&folder, Missing::Content(Error::from(fault)));
                    continue;
                }
            };
            for node in nodes {
                let path = folder.join(OsStr::from_bytes(&node.name));
                let finish = Finish { permissions: node.permissions, modified: node.modified };
                let extras = node.extras;
                let is_special = match node.content {
                    Content::Special => true,
                    _ => false,
                };
                let made = match node.content {
                    Content::File(blobs) => match plan(&blobs, index) {
                        Ok(pieces) => make_file(&path).map(|()| work.add_file(path.clone(), pieces, node.size, finish)),
                        Err(blob) => {
                            restored.add_missing(&path, Missing::Content(Error::unlisted(Kind::Data, &blob)));
                            continue;
                        }
                    },
                    Content::Folder(tree) => make_folder(&path).map(|()| {
                        restored.folders += 1;
                        work.folders.push((path.clone(), finish));
                        waiting.push((path.clone(), tree));
                    }),
                    Content::Link(leads_to) => {
                        work.links.push((path.clone(), leads_to, node.modified));
                        Ok(())
                    }
                    Content::Special => Ok(()),
                };
                match made {
                    Ok(()) => restored.list(&path, extras, is_special, owner),
                    Err(error) => restored.miss(&path, error, Missing::Entry)?,
                }
            }
        }
        Ok(work)
    }

    fn fill(&self, index: &Index, work: &Work, restored: &mut Restored) -> Result<(), Error> {
        let has_failed = AtomicBool::new(false);
        let ends = in_parallel(&work.parts, || Packs::new(self), |reader, part| {
            if has_failed.load(Ordering::Relaxed) {
                return Ok(PartEnd::default());
            }
            let end = work.files[part.file].fill(reader, index, part);
            if end.is_err() {
                has_failed.store(true, Ordering::Relaxed);
            }
            end
        });

        // The parts of a file follow each other.
        let mut ends = work.parts.iter().zip(ends).peekable();
        for (i, file) in work.files.iter().enumerate() {
            let mut whole = PartEnd::default();
            while let Some((_, end)) = ends.next_if(|(part, _)| part.file == i) {
                whole.add(end?);
            }
            restored.add_file(file, whole);
        }
        Ok(())
    }
}

impl Work {
    /// A file without content has one part too, since a part's end is where a file is finished.
    fn add_file(&mut self, path: PathBuf, pieces: Vec<Piece>, size: Option<u64>, finish: Finish) {
        let file = self.files.len();
        let mut parts = 0;
        let mut start = 0;
        for i in 0..pieces.len() {
            if pieces[i].end() - pieces[start].offset >= PART_BYTES && i + 1 < pieces.len() {
                self.parts.push(Part { file, start, end: i + 1 });
                start = i + 1;
                parts += 1;
            }
        }
        self.parts.push(Part { file, start, end: pieces.len() });
        self.files.push(FileToFill { path, pieces, size, finish, parts_left: AtomicUsize::new(parts + 1) });
    }
}

impl FileToFill {
    fn fill(&self, reader: &mut Packs, index: &Index, part: &Part) -> Result<PartEnd, Error> {
        let file = OpenOptions::new().write(true).open(&self.path).map_err(|error| in_file(&self.path, error))?;
        let mut end = PartEnd::default();
        for piece in &self.pieces[part.start..part.end] {
            if is_hole(piece) {
                continue;
            }
            match reader.piece(index, piece) {
                Ok(blob) => {
                    if let Err(error) = file.write_all_at(blob.bytes(), piece.offset) {
                        end.unwritten = Some(self.if_it_is_the_file(error)?);
                        break;
                    }
                }
                Err(error) => {
                    end.unread += 1;
                    end.first.get_or_insert(error);
                }
            }
        }
        if self.parts_left.fetch_sub(1, Ordering::AcqRel) == 1 {
            // Pieces that were not written may be the last.
            if let Err(error) = file.set_len(size_of(&self.pieces)) {
                end.unwritten = Some(self.if_it_is_the_file(error)?);
            }
            if let Err(error) = self.finish.apply(&file) {
                end.unmarked = Some(self.if_it_is_the_file(error)?);
            }
        }
        Ok(end)
    }

    fn if_it_is_the_file(&self, error: io::Error) -> Result<io::Error, Error> {
        if is_about_one_entry(&error) { Ok(error) } else { Err(in_file(&self.path, error)) }
    }
}

impl PartEnd {
    fn add(&mut self, next: PartEnd) {
        self.unread += next.unread;
        self.first = self.first.take().or(next.first);
        self.unwritten = self.unwritten.take().or(next.unwritten);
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
    fn new(folder: &Path, faults: Vec<Error>) -> Restored {
        Restored {
            folder: folder.to_path_buf(),
            files: 0,
            folders: 0,
            links: 0,
            bytes: 0,
            missing: Vec::new(),
            faults,
            left_out: Vec::new(),
            owners: BTreeMap::new(),
        }
    }

    /// Lists what is missing because of this error, or gives the error back if it would stop every other entry too.
    fn miss(&mut self, path: &Path, error: io::Error, what: fn(io::Error) -> Missing) -> Result<(), Error> {
        if !is_about_one_entry(&error) {
            return Err(in_file(path, error));
        }
        self.add_missing(path, what(error));
        Ok(())
    }

    fn add_missing(&mut self, path: &Path, what: Missing) {
        self.missing.push((self.inner(path), what));
    }

    fn inner(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.folder).unwrap_or(path).to_path_buf()
    }

    fn add_file(&mut self, file: &FileToFill, end: PartEnd) {
        let written = size_of(&file.pieces);
        let size = file.size.unwrap_or(written);
        if end.first.is_none() && end.unwritten.is_none() && size == written {
            self.files += 1;
            self.bytes += written;
        }
        if size != written {
            self.add_missing(&file.path, Missing::Size(size, written));
        }
        if let Some(error) = end.first {
            self.add_missing(&file.path, Missing::Pieces(end.unread, file.pieces.len(), error));
        }
        if let Some(error) = end.unwritten {
            self.add_missing(&file.path, Missing::End(error));
        }
        if let Some(error) = end.unmarked {
            self.add_missing(&file.path, Missing::Marks(error));
        }
    }

    fn list(&mut self, path: &Path, extras: repository::Extras, is_special: bool, owner: (u32, u32)) {
        for (is_there, what) in [
            (is_special, LeftOut::Special),
            (extras.attributes && !is_special, LeftOut::Attributes),
            (extras.hard_linked, LeftOut::HardLink),
            (extras.special_bits && !is_special, LeftOut::SpecialBits),
        ] {
            if is_there {
                self.left_out.push((self.inner(path), what));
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

/// Whether the piece is zeros. A new file has them without being written, and they take no room.
pub(crate) fn is_hole(piece: &Piece) -> bool {
    piece.blob == HOLE && piece.length == HOLE_BYTES
}

fn is_about_one_entry(error: &io::Error) -> bool {
    error.raw_os_error().is_none_or(|code| ABOUT_ONE_ENTRY.contains(&code))
}

fn in_file(path: &Path, error: io::Error) -> Error {
    Error::File(path.to_path_buf(), error)
}

fn make_folder(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

fn make_file(path: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    Ok(())
}

fn mark_link(path: &Path, modified: Time) -> io::Result<()> {
    let link = OpenOptions::new().read(true).custom_flags(O_PATH | O_NOFOLLOW).open(path)?;
    set_modified(&link, modified)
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

/// Waits until all that was written to the file system of `file` is on the disk.
fn sync(file: &File) -> io::Result<()> {
    let answer = std::os::linux::syncfs(file.as_raw_fd() as u32);
    if answer < 0 { Err(io::Error::from_raw_os_error(-answer as i32)) } else { Ok(()) }
}
