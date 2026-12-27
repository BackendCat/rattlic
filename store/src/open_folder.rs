//! An open folder, and what is made in it. Paths start in the folder that was opened, whatever name it has by now.

use crate::path_text::path_text;
use std::fs::logged::Names;
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::linux;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// Flags of `open`. Each call here has the last two: no terminal takes the program over, and no other program gets the file.
const O_WRONLY: u32 = 0o1;
const O_CREAT: u32 = 0o100;
const O_EXCL: u32 = 0o200;
const O_NONBLOCK: u32 = 0o4000;
const O_DIRECTORY: u32 = 0o200000;
const O_NOFOLLOW: u32 = 0o400000;
const O_PATH: u32 = 0o10000000;
const O_NOCTTY: u32 = 0o400;
const O_CLOEXEC: u32 = 0o2000000;

const RENAME_NOREPLACE: u32 = 1;
const AT_REMOVEDIR: u32 = 0x200;

const EEXIST: i32 = 17;
const EINVAL: i32 = 22;
const ENOSYS: i32 = 38;
const EOPNOTSUPP: i32 = 95;

pub(crate) struct OpenFolder {
    file: File,
}

/// Which file or folder it is on this machine, by whatever path one gets to it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Identity {
    device: u64,
    inode: u64,
}

impl Identity {
    pub(crate) fn of(folder: &Metadata) -> Identity {
        Identity { device: folder.dev(), inode: folder.ino() }
    }
}

impl OpenFolder {
    pub(crate) fn at(path: &Path) -> io::Result<OpenFolder> {
        let file = OpenOptions::new().read(true).custom_flags(O_DIRECTORY as i32).open(path)?;
        Ok(OpenFolder { file })
    }

    /// A restore destination may have several components. O_NOFOLLOW checks just one per call.
    pub(crate) fn destination(path: &Path) -> io::Result<OpenFolder> {
        let mut here = Self::on_the_way(Path::new("."))?;
        for part in path.components() {
            let file = here.entry(Path::new(part.as_os_str()))?;
            if !file.metadata()?.is_dir() {
                return Err(io::Error::other("a part of the target path is a link or is not a folder"));
            }
            here = Self { file };
        }
        here.folder(Path::new("."))
    }

    /// Link the entry itself, even for a symlink. Never replace an existing name.
    pub(crate) fn hard_link(&self, name: &Path, expected: Identity, to: &OpenFolder, new: &Path) -> io::Result<()> {
        let check = |folder: &OpenFolder, name: &Path| {
            if Identity::of(&folder.entry(name)?.metadata()?) != expected {
                return Err(io::Error::other("the entry was exchanged"));
            }
            Ok(())
        };
        check(self, name)?;
        let old = path_text(name.as_os_str().as_bytes())?;
        let dest = path_text(new.as_os_str().as_bytes())?;
        done(linux::linkat(self.descriptor(), &old, to.descriptor(), &dest, 0))?;
        check(to, new)?;
        check(self, name)
    }

    /// A folder that need not be readable, since only one name in it is looked up.
    pub(crate) fn on_the_way(path: &Path) -> io::Result<OpenFolder> {
        let file = OpenOptions::new().read(true).custom_flags((O_PATH | O_DIRECTORY) as i32).open(path)?;
        Ok(OpenFolder { file })
    }

    pub(crate) fn folder(&self, path: &Path) -> io::Result<OpenFolder> {
        let answer = linux::openat(self.descriptor(), &path_text(path.as_os_str().as_bytes())?, O_DIRECTORY | O_NOFOLLOW | O_NOCTTY | O_CLOEXEC, 0);
        Ok(OpenFolder { file: opened(answer)? })
    }

    /// The folder that this one lies in. It is this one itself at the top.
    fn above(&self) -> io::Result<OpenFolder> {
        let answer = linux::openat(self.descriptor(), b"..\0", O_PATH | O_DIRECTORY | O_NOCTTY | O_CLOEXEC, 0);
        Ok(OpenFolder { file: opened(answer)? })
    }

    /// The root, or where the device changes on the way up.
    pub(crate) fn is_mount(&self) -> io::Result<bool> {
        let here = self.identity()?;
        let above = self.above()?.identity()?;
        Ok(here == above || here.device != above.device)
    }

    /// Whether `is_one` holds for this folder or for one that it lies in.
    pub(crate) fn lies_in(&self, is_one: impl Fn(Identity) -> bool) -> io::Result<bool> {
        let mut identity = self.identity()?;
        let mut above = self.above()?;
        loop {
            if is_one(identity) {
                return Ok(true);
            }
            let next = above.identity()?;
            if next == identity {
                return Ok(false);
            }
            identity = next;
            above = above.above()?;
        }
    }

    pub(crate) fn identity(&self) -> io::Result<Identity> {
        Ok(Identity::of(&self.file.metadata()?))
    }

    /// Whether something has this name, be it a link that leads nowhere.
    pub(crate) fn has(&self, name: &Path) -> io::Result<bool> {
        match self.entry(name) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// What has this name, and not what it leads to. Only its marks can be read and set.
    pub(crate) fn entry(&self, path: &Path) -> io::Result<File> {
        opened(linux::openat(self.descriptor(), &path_text(path.as_os_str().as_bytes())?, O_PATH | O_NOFOLLOW | O_NOCTTY | O_CLOEXEC, 0))
    }

    /// Fails if something has this name.
    pub(crate) fn make_folder(&self, path: &Path, mode: u32) -> io::Result<()> {
        done(linux::mkdirat(self.descriptor(), &path_text(path.as_os_str().as_bytes())?, mode))
    }

    /// An empty file to write to. Fails if something has this name.
    pub(crate) fn stage_version(&self, name: &Path) -> io::Result<File> {
        opened(crate::exclusive::create(self.descriptor(), &path_text(name.as_os_str().as_bytes())?))
    }

    pub(crate) fn publish_version(&self, old: &Path, new: &Path) -> io::Result<()> {
        let from = path_text(old.as_os_str().as_bytes())?;
        let to = path_text(new.as_os_str().as_bytes())?;
        done(crate::exclusive::publish(self.descriptor(), &from, &to))
    }

    /// An empty file to write to. Fails if something has this name.
    pub(crate) fn new_file(&self, path: &Path, mode: u32) -> io::Result<File> {
        let flags = O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_NOCTTY | O_CLOEXEC;
        opened(linux::openat(self.descriptor(), &path_text(path.as_os_str().as_bytes())?, flags, mode))
    }

    /// A file that was made before, to write to it. With another hard link, the bytes would show up outside this folder too.
    /// Some mounts count no links at all. A pipe in its place must not hold up the restore.
    pub(crate) fn file(&self, name: &Path, expected: Identity) -> io::Result<File> {
        let flags = O_WRONLY | O_NONBLOCK | O_NOFOLLOW | O_NOCTTY | O_CLOEXEC;
        let file = opened(linux::openat(self.descriptor(), &path_text(name.as_os_str().as_bytes())?, flags, 0))?;
        let metadata = file.metadata()?;
        if Identity::of(&metadata) != expected {
            return Err(io::Error::other("the restored file was replaced"));
        }
        if metadata.nlink() > 1 {
            return Err(io::Error::other("the restored file has another name too, by a hard link"));
        }
        Ok(file)
    }

    /// A file to read. It does not wait, as opening a pipe would.
    pub(crate) fn file_to_read(&self, path: &Path) -> io::Result<File> {
        let flags = O_NONBLOCK | O_NOFOLLOW | O_NOCTTY | O_CLOEXEC;
        opened(linux::openat(self.descriptor(), &path_text(path.as_os_str().as_bytes())?, flags, 0))
    }

    pub(crate) fn make_link(&self, leads_to: &[u8], path: &Path) -> io::Result<()> {
        done(linux::symlinkat(&path_text(leads_to)?, self.descriptor(), &path_text(path.as_os_str().as_bytes())?))
    }

    /// Fails if something has the new name.
    ///
    /// NFS, NTFS by `ntfs-3g` and a mount of `rclone` can't promise that in one step. There, a name that another program takes
    /// between the look and the renaming is lost to this one. In a repository that does no harm, since a file's name is the hash
    /// of what is in it, and `config` is only written into folders that this program made. For a restored folder it can only
    /// strike one that is empty.
    pub(crate) fn rename(&self, old: &Path, new: &Path) -> io::Result<()> {
        match self.rename_exclusive(old, self, new) {
            Err(error) if matches!(error.raw_os_error(), Some(EINVAL | ENOSYS)) => {}
            answer => return answer,
        }
        if self.has(new)? {
            return Err(io::Error::from_raw_os_error(EEXIST));
        }
        let (from, to) = (path_text(old.as_os_str().as_bytes())?, path_text(new.as_os_str().as_bytes())?);
        done(linux::renameat(self.descriptor(), &from, self.descriptor(), &to))
    }

    /// A restored file must never replace another file. Where rename can't refuse an occupied name,
    /// a hard link can. Both names then refer to the same whole file until the old name is removed.
    pub(crate) fn publish_file(&self, old: &Path, new: &Path, expected: Identity) -> io::Result<()> {
        self.publish_into(old, self, new, expected)
    }

    pub(crate) fn publish_into(&self, old: &Path, to: &OpenFolder, new: &Path, expected: Identity) -> io::Result<()> {
        match self.rename_exclusive(old, to, new) {
            Ok(()) => {
                if Identity::of(&to.entry(new)?.metadata()?) != expected {
                    return Err(io::Error::other("the restored file was exchanged"));
                }
                Ok(())
            }
            Err(error) if matches!(error.raw_os_error(), Some(EINVAL | ENOSYS | EOPNOTSUPP)) => {
                // Check both names before removing the only copy we wrote.
                self.hard_link(old, expected, to, new)?;
                self.remove_file(old)
            }
            Err(error) => Err(error),
        }
    }

    fn rename_exclusive(&self, old: &Path, destination: &OpenFolder, new: &Path) -> io::Result<()> {
        let (from, to) = (path_text(old.as_os_str().as_bytes())?, path_text(new.as_os_str().as_bytes())?);
        done(linux::renameat2(self.descriptor(), &from, destination.descriptor(), &to, RENAME_NOREPLACE))
    }

    pub(crate) fn remove_file(&self, name: &Path) -> io::Result<()> {
        done(linux::unlinkat(self.descriptor(), &path_text(name.as_os_str().as_bytes())?, 0))
    }

    /// Fails if something is in it.
    pub(crate) fn remove_folder(&self, name: &Path) -> io::Result<()> {
        done(linux::unlinkat(self.descriptor(), &path_text(name.as_os_str().as_bytes())?, AT_REMOVEDIR))
    }

    /// The names of all that lies in this folder, in the order of their bytes.
    pub(crate) fn names(&self) -> io::Result<Vec<Vec<u8>>> {
        let mut names = Vec::new();
        loop {
            let mut entries = vec![0; 32 << 10];
            let count = linux::getdents64(self.descriptor(), &mut entries, 32 << 10);
            done(count)?;
            if count == 0 {
                break;
            }
            names.extend(Names::new(&entries[..count as usize]).filter(|name| *name != b"." && *name != b"..").map(<[u8]>::to_vec));
        }
        names.sort();
        Ok(names)
    }

    /// Waits until the names in this folder are on the disk.
    pub(crate) fn sync_names(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    /// Waits until all that was written to this file system is on the disk. It tells of any write that failed since this folder was
    /// opened.
    pub(crate) fn sync(&self) -> io::Result<()> {
        done(linux::syncfs(self.descriptor()))
    }

    pub(crate) fn as_file(&self) -> &File {
        &self.file
    }

    pub(crate) fn descriptor(&self) -> u32 {
        self.file.as_raw_fd() as u32
    }
}

pub(crate) fn done(answer: isize) -> io::Result<()> {
    if answer < 0 { Err(io::Error::from_raw_os_error(-answer as i32)) } else { Ok(()) }
}

fn opened(answer: isize) -> io::Result<File> {
    done(answer)?;
    // The call gave this descriptor to nobody else.
    Ok(unsafe { File::from_raw_fd(answer as i32) })
}
