use crate::error::Error;
use crate::folder::{Found, Packs, Repository};
use crate::work::in_parallel;
use repository::{Content, Id, Index, Node, Piece, Time, plan};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

/// `open`'s flags to get a link itself, and not what it leads to.
const O_PATH: i32 = 0o10000000;
const O_NOFOLLOW: i32 = 0o400000;

/// A thread takes about this many bytes of a file at once.
const PART_BYTES: u64 = 16 << 20;

/// What was restored, and what was not although the snapshot has it. No owners are restored, which is not listed.
#[derive(Default)]
pub struct Restored {
    pub files: usize,
    pub folders: usize,
    pub links: usize,
    pub bytes: u64,
    pub left_out: Vec<(PathBuf, LeftOut)>,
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
    finish: Finish,
    parts_left: AtomicUsize,
}

/// Some pieces of the file with the number `file`.
struct Part {
    file: usize,
    start: usize,
    end: usize,
}

#[derive(Default)]
struct Work {
    files: Vec<FileToFill>,
    parts: Vec<Part>,
    folders: Vec<(PathBuf, Finish)>,
    links: Vec<(PathBuf, Vec<u8>, Time)>,
}

impl Repository {
    /// Makes the folder `target`, which must not exist, and restores into it. `Ok` means that every byte had the hash that
    /// names it, and that the system says all is on the disk. After an error, what was restored so far stays there.
    pub fn restore(&self, found: &Found, target: &Path) -> Result<Restored, Error> {
        let index = self.index()?;
        make_folder(target)?;
        // Opened first, since `syncfs` only tells of failed writes from then on.
        let root = File::open(target).map_err(|error| Error::File(target.to_path_buf(), error))?;

        let mut restored = Restored::default();
        let work = self.make_entries(&index, &found.snapshot.tree, target, &mut restored)?;
        self.fill(&index, &work)?;

        // No link is there before all files are written, so none can lead a write out of the folder.
        for (path, leads_to, modified) in &work.links {
            make_link(path, leads_to, *modified).map_err(|error| Error::File(path.clone(), error))?;
        }
        // The last were made inside the first, and their times change with what is made in them.
        for (path, finish) in work.folders.iter().rev() {
            File::open(path).and_then(|folder| finish.apply(&folder)).map_err(|error| Error::File(path.clone(), error))?;
        }
        sync(&root).map_err(|error| Error::File(target.to_path_buf(), error))?;
        Ok(restored)
    }

    /// Makes all folders, and all files without their content.
    fn make_entries(&self, index: &Index, root: &Id, target: &Path, restored: &mut Restored) -> Result<Work, Error> {
        let mut reader = Packs::new(self);
        let mut work = Work::default();
        let mut waiting = vec![(target.to_path_buf(), *root)];
        while let Some((folder, tree)) = waiting.pop() {
            for node in reader.tree(index, &tree).map_err(|error| error.at(&folder))? {
                let path = folder.join(OsStr::from_bytes(&node.name));
                let finish = Finish { permissions: node.permissions, modified: node.modified };
                restored.list(&path, &node);
                match node.content {
                    Content::File(blobs) => {
                        let pieces = plan(&blobs, index)
                            .map_err(|blob| Error::unlisted(repository::Kind::Data, &blob).at(&path))?;
                        let file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path);
                        let file = file.map_err(|error| Error::File(path.clone(), error))?;
                        if pieces.is_empty() {
                            finish.apply(&file).map_err(|error| Error::File(path.clone(), error))?;
                        }
                        restored.files += 1;
                        restored.bytes += pieces.iter().map(|piece| piece.length as u64).sum::<u64>();
                        work.add_file(path, pieces, finish);
                    }
                    Content::Folder(tree) => {
                        make_folder(&path)?;
                        restored.folders += 1;
                        work.folders.push((path.clone(), finish));
                        waiting.push((path, tree));
                    }
                    Content::Link(leads_to) => {
                        restored.links += 1;
                        work.links.push((path, leads_to, node.modified));
                    }
                    Content::Special => {}
                }
            }
        }
        Ok(work)
    }

    fn fill(&self, index: &Index, work: &Work) -> Result<(), Error> {
        let has_failed = AtomicBool::new(false);
        let results = in_parallel(&work.parts, || Packs::new(self), |reader, part| {
            if has_failed.load(Ordering::Relaxed) {
                return Ok(());
            }
            let result = work.files[part.file].fill(reader, index, part);
            if result.is_err() {
                has_failed.store(true, Ordering::Relaxed);
            }
            result
        });
        results.into_iter().collect()
    }
}

impl Work {
    fn add_file(&mut self, path: PathBuf, pieces: Vec<Piece>, finish: Finish) {
        let mut parts = 0;
        let mut start = 0;
        for i in 0..pieces.len() {
            let end = pieces[i].offset + pieces[i].length as u64;
            if end - pieces[start].offset >= PART_BYTES || i + 1 == pieces.len() {
                self.parts.push(Part { file: self.files.len(), start, end: i + 1 });
                start = i + 1;
                parts += 1;
            }
        }
        self.files.push(FileToFill { path, pieces, finish, parts_left: AtomicUsize::new(parts) });
    }
}

impl FileToFill {
    fn fill(&self, reader: &mut Packs, index: &Index, part: &Part) -> Result<(), Error> {
        let in_file = |error| Error::File(self.path.clone(), error);
        let file = OpenOptions::new().write(true).open(&self.path).map_err(in_file)?;
        for piece in &self.pieces[part.start..part.end] {
            let content = reader.piece(index, piece).map_err(|error| error.at(&self.path))?;
            file.write_all_at(&content, piece.offset).map_err(in_file)?;
        }
        if self.parts_left.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.finish.apply(&file).map_err(in_file)?;
        }
        Ok(())
    }
}

impl Finish {
    fn apply(&self, file: &File) -> io::Result<()> {
        file.set_permissions(Permissions::from_mode(self.permissions))?;
        set_modified(file, self.modified)
    }
}

impl Restored {
    fn list(&mut self, path: &Path, node: &Node) {
        let is_special = match node.content {
            Content::Special => true,
            _ => false,
        };
        let extras = node.extras;
        for (is_there, what) in [
            (is_special, LeftOut::Special),
            (extras.attributes && !is_special, LeftOut::Attributes),
            (extras.hard_linked, LeftOut::HardLink),
            (extras.special_bits && !is_special, LeftOut::SpecialBits),
        ] {
            if is_there {
                self.left_out.push((path.to_path_buf(), what));
            }
        }
    }
}

fn make_folder(path: &Path) -> Result<(), Error> {
    DirBuilder::new().mode(0o700).create(path).map_err(|error| Error::File(path.to_path_buf(), error))
}

fn make_link(path: &Path, leads_to: &[u8], modified: Time) -> io::Result<()> {
    symlink(OsStr::from_bytes(leads_to), path)?;
    let link = OpenOptions::new().read(true).custom_flags(O_PATH | O_NOFOLLOW).open(path)?;
    set_modified(&link, modified)
}

fn set_modified(file: &File, time: Time) -> io::Result<()> {
    let seconds = Duration::from_secs(time.seconds.unsigned_abs());
    let whole = if time.seconds < 0 { UNIX_EPOCH.checked_sub(seconds) } else { UNIX_EPOCH.checked_add(seconds) };
    let time = whole.and_then(|whole| whole.checked_add(Duration::from_nanos(time.nanoseconds as u64)));
    file.set_modified(time.ok_or(io::ErrorKind::InvalidInput)?)
}

/// Waits until all that was written to the file system of `file` is on the disk.
fn sync(file: &File) -> io::Result<()> {
    let answer = std::os::linux::syncfs(file.as_raw_fd() as u32);
    if answer < 0 { Err(io::Error::from_raw_os_error(-answer as i32)) } else { Ok(()) }
}
