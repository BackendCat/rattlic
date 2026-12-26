use crate::quoted::quoted;
use crate::remove::Removed;
use crate::search::Others;
use rattlic_encoding::to_hex;
use repository::{Damage, Fault, Id, Kind, Odd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fmt, io};

/// Why something can't be done, or what is wrong with the repository.
#[derive(Debug)]
pub enum Error {
    /// A system call on this path failed.
    File(PathBuf, io::Error),
    /// This file of the repository is not what restic wrote.
    Damaged(PathBuf, &'static str),
    /// The same for a blob in this pack.
    DamagedBlob(PathBuf, String, &'static str),
    /// This file of the repository has a name that restic gives to none, such as a hash in capitals.
    OddName(PathBuf),
    /// Nothing says which pack holds this blob, or all that do say something wrong. The text is what the user knows it as.
    Unlisted(&'static str, String),
    /// A file needs this blob, and no pack that was read has it undamaged.
    Unseen(String),
    /// This tree has its own hash, but is not in restic's format.
    BadTree(String),
    /// These entries of this tree are not in restic's format, or have a name that is no single part of a path.
    OddEntries(String, Vec<String>),
    /// In this tree, this name does not come after the one before it.
    Unordered(String, Vec<u8>),
    /// Two entries of this tree have this name.
    RepeatedName(String, Vec<u8>),
    /// The file with this name in this tree has a size, and it is not that of its blobs.
    WrongSize(String, Vec<u8>),
    /// Index files or packs give this blob more than one length.
    TwoLengths(String),
    /// Files were added or removed while the repository was read.
    Changed,
    /// Two listings of the snapshots differ, so either can lack one that is there.
    UnsureSnapshots,
    /// The folder has no `config`.
    NoRepository(PathBuf),
    /// The folder has no key file, so no password can be right.
    NoKeys(PathBuf),
    /// The password opens none of the key files.
    WrongPassword,
    /// The config names a version of the format other than 1 and 2.
    UnknownVersion,
    /// The snapshot has nothing at this path.
    NoSuchPath(PathBuf),
    /// A read-only request could not be completed at this path.
    Reading(PathBuf, String),
    /// The listing of this folder of the snapshot has this fault. Many folders may have one listing.
    Unlistable(PathBuf, Arc<Error>),
    /// This is so in the snapshot with this id, and in so many others.
    InSnapshots(String, Others, Box<Error>),
    /// Nothing is restored to a place where something is.
    TargetExists(PathBuf),
    InsideRepository(PathBuf),
    /// The bytes that are needed, and those that are free for the target.
    NoRoom(u64, u64),
    /// The same for files, folders and links.
    TooManyEntries(u64, u64),
    TooMuchToCount,
    /// The restore ended because of the error, and what it had written is in this folder.
    Stopped(PathBuf, Box<Error>, Vec<(PathBuf, PathBuf)>),
    /// All was restored into the first folder, and that could not get the second name.
    Unnamed(PathBuf, PathBuf, io::Error),
    /// Another program gave this name to another folder than the restored one.
    Moved(PathBuf),
    /// All was restored into this folder, but the system does not confirm that its name is on the disk.
    Unsure(PathBuf, io::Error),
    /// A repository is there already, so none is made.
    IsRepository(PathBuf),
    /// Something else is there.
    NotEmpty(PathBuf),
    /// Another program holds a lock that this one can't stand beside. The text says which one, and the path where the lock is.
    Locked(String, Option<PathBuf>),
    /// The lock at this path is of a program of this machine that ran before the last start, and it is not old enough to be removed.
    LockedBefore(String, PathBuf),
    /// This lock says nothing of its owner.
    BrokenLock(PathBuf),
    /// The lock was removed while it was needed, so files that a backup relied on may be gone, or a prune was not alone.
    LockLost,
    /// A signal asked the program to end.
    Interrupted,
    /// The system gave no random bytes.
    NoRandom(io::Error),
    /// The system does not say who runs the program, or refuses to wait for signals.
    NoMachine(io::Error),
    /// The time zone of this name, or the file that says it, can't be read.
    NoZone(PathBuf),
    /// What the program made can't be read back. The text says what.
    Unreadable(&'static str),
    /// This path is a symbolic link to the other one.
    IsLink(PathBuf, PathBuf),
    /// The first path lies in the second one, behind a link. The third is the first one without links.
    BehindLink(PathBuf, PathBuf, PathBuf),
    /// The path has `..` in it, or is empty.
    NoPlainPath(PathBuf),
    /// The backup ended because of the error, and made no snapshot.
    NoSnapshot(Box<Error>),
    /// The backup was about to end, so its snapshot may be there. But it may be lost in a power cut, or lack something.
    UnsureSnapshot(Box<Error>),
    /// A file that was named a moment before, or in an index file.
    Gone(PathBuf),
    /// An index file that says more than which packs there are.
    MoreInIndex(PathBuf),
    /// The first index file describes the pack, which comes last, otherwise than the second one, or than the pack itself.
    Undecided(PathBuf, Option<PathBuf>, PathBuf),
    /// The error, and what helps.
    Advised(Box<Error>, String),
    /// A symbolic link in the repository.
    LinkInside(PathBuf),
    /// A file that may be a snapshot when it is whole, so nobody knows what it needs.
    UnfinishedSnapshot(PathBuf),
    /// So nothing is needed, and all would be removed.
    NoSnapshots,
    /// The new index files would say something else than the old ones, or lack something that is needed.
    Unsaid,
    /// No snapshot has this id.
    NoSuchSnapshot(String),
    UnknownTags(Vec<String>),
    NotChosen(Vec<String>),
    NotAccepted(String),
    /// What removes files ended because of the error, when so much was gone.
    PruneStopped(Removed, Box<Error>),
    /// The snapshots that are gone.
    ForgetStopped(Vec<Id>, Box<Error>),
}

impl Error {
    pub(crate) fn damaged(path: PathBuf, damage: Damage) -> Error {
        Error::Damaged(path, reason(damage))
    }

    pub(crate) fn damaged_blob(pack: PathBuf, blob: &Id, damage: Damage) -> Error {
        Error::DamagedBlob(pack, hex(blob), reason(damage))
    }

    pub(crate) fn unlisted(kind: Kind, blob: &Id) -> Error {
        let kind = if kind == Kind::Data { "piece of a file" } else { "folder listing" };
        Error::Unlisted(kind, hex(blob))
    }
}

impl From<Fault<Error>> for Error {
    fn from(fault: Fault<Error>) -> Error {
        match fault {
            Fault::Unlisted(kind, blob) => Error::unlisted(kind, &blob),
            Fault::Unread(error) => error,
            Fault::BadTree(tree) => Error::BadTree(hex(&tree)),
            Fault::Odd(tree, odd) => Error::OddEntries(hex(&tree), odd.iter().map(entry).collect()),
            Fault::Unordered(tree, name) => Error::Unordered(hex(&tree), name),
            Fault::Unseen(blob) => Error::Unseen(hex(&blob)),
            Fault::Repeated(tree, name) => Error::RepeatedName(hex(&tree), name),
            Fault::WrongSize(tree, name) => Error::WrongSize(hex(&tree), name),
        }
    }
}

/// All entries of such a listing are printed.
fn hides_nothing(error: &Error) -> bool {
    matches!(error, Error::RepeatedName(..))
}

fn reason(damage: Damage) -> &'static str {
    match damage {
        Damage::Misnamed => "its bytes don't have the hash that is its name",
        Damage::Unsealed => "its bytes were changed after they were encrypted, or are encrypted with another key",
        Damage::Packed => "its bytes can't be unpacked",
        Damage::Length => "it has another length than its index file says",
        Damage::Malformed => "its content is not in restic's format",
    }
}

pub(crate) fn hex(id: &[u8]) -> String {
    String::from_utf8(to_hex(id)).unwrap()
}

/// The way out if index files are wrong. Without the option, restic only looks at the packs' sizes.
const INDEX_REPAIR: &str = "`restic repair index --read-all-packs` writes the index files anew from what the packs say themselves";

/// What is wrong with an entry that can't be read.
pub const ODD_ENTRY: &str = "not in restic's format, or has a name that is no single part of a path";

pub(crate) fn entry(odd: &Odd) -> String {
    match &odd.name {
        Some(name) => format!("entry {}, called {}", odd.number, quoted(name)),
        None => format!("entry {}, without a name", odd.number),
    }
}

fn shown(path: &Path) -> String {
    quoted(path.as_os_str().as_bytes())
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::File(path, error) => write!(f, "{}: {error}", shown(path)),
            Error::Damaged(path, reason) => write!(f, "{} is damaged: {reason}", shown(path)),
            Error::DamagedBlob(pack, blob, reason) => {
                write!(f, "piece {blob} in {} is damaged: {reason}", shown(pack))
            }
            Error::OddName(path) => {
                write!(f, "{} was not read: its name is not one that restic gives, which has 64 digits and small letters: move it away", shown(path))
            }
            Error::Unlisted(kind, blob) => write!(f, "{kind} {blob} is missing: no pack is known to hold it"),
            Error::Unseen(blob) => write!(f, "piece {blob} is missing: a file needs it, and no copy that an index file names is undamaged"),
            Error::BadTree(tree) => write!(f, "folder listing {tree} is not in restic's format"),
            Error::OddEntries(tree, entries) => {
                write!(f, "folder listing {tree} has something in it that is {ODD_ENTRY}: {}", entries.join("; "))
            }
            Error::Unordered(tree, name) => {
                write!(f, "folder listing {tree} has the name {} out of order: a restore here is right, but restic may refuse it", quoted(name))
            }
            Error::RepeatedName(tree, name) => {
                write!(f, "folder listing {tree} has the name {} twice", quoted(name))
            }
            Error::WrongSize(tree, name) => {
                write!(f, "folder listing {tree} has another size for the file {} than its pieces have", quoted(name))
            }
            Error::TwoLengths(blob) => {
                write!(f, "piece {blob} has two lengths in the index files or packs: only one that its bytes confirm is used")
            }
            Error::Changed => {
                write!(f, "the repository was changed while it was read, which may be the cause: try again when nothing else uses it")
            }
            Error::UnsureSnapshots => write!(
                f,
                "the folder `snapshots` was listed twice, and the names differ: another program changed it, or its disk or network share leaves names out. \
                 Try again when nothing else uses the repository"
            ),
            Error::NoRepository(path) => write!(f, "{} is no repository: it has no file `config`. Check that the disk is mounted and the folder is right. Do not run `init` to open a backup.", shown(path)),
            Error::NoKeys(path) => write!(f, "{} has no key file, so no password can open the repository", shown(path)),
            Error::WrongPassword => write!(f, "the password opens none of the repository's keys"),
            Error::UnknownVersion => write!(f, "the repository has a version of the format other than 1 and 2"),
            Error::Reading(path, why) => write!(f, "{}: {why}", shown(path)),
            Error::NoSuchPath(path) => write!(f, "the snapshot has no {}: `list` prints what it has", shown(path)),
            Error::Unlistable(folder, error) if hides_nothing(error) => write!(f, "in {}, {error}", shown(folder)),
            Error::Unlistable(folder, error) => write!(f, "what is in {} can't be read: {error}", shown(folder)),
            Error::InSnapshots(id, Others { count: 0, .. }, error) => write!(f, "in snapshot {id}, {error}"),
            Error::InSnapshots(id, others, error) => {
                write!(f, "in snapshot {id} and {others} other{}, {error}", if others.count == 1 { "" } else { "s" })
            }
            Error::TargetExists(path) => {
                write!(f, "{} is there already: keep it, and name another target", shown(path))
            }
            Error::InsideRepository(path) => write!(f, "{} lies in the repository itself", shown(path)),
            Error::NoRoom(needed, free) => {
                write!(f, "the snapshot needs {needed} bytes, and the target's file system has {free} free")
            }
            Error::TooMuchToCount => write!(f, "a snapshot has more files or bytes than can be counted"),
            Error::TooManyEntries(needed, free) => {
                write!(f, "the snapshot has {needed} files, folders and links, and the target's file system has room for {free}")
            }
            Error::Stopped(folder, error, unfinished) => {
                write!(f, "the restore stopped, and what it wrote is in {}: {error}", shown(folder))?;
                for (saved, actual) in unfinished {
                    write!(f, "\nunfinished: {}, on disk: {}", shown(saved), shown(actual))?;
                }
                Ok(())
            }
            Error::Unnamed(folder, target, error) => {
                let (folder, target) = (shown(folder), shown(target));
                write!(f, "all was restored and is on the disk in {folder}, but that could not be renamed to {target}: {error}")
            }
            Error::Moved(path) => {
                let path = shown(path);
                write!(f, "{path} is not the restored folder: another program renamed that one, and all was restored into it")
            }
            Error::Unsure(folder, error) => {
                write!(f, "all was restored into {}, but the system does not confirm its name: {error}. If a parent was moved, look in the original folder", shown(folder))
            }
            Error::IsRepository(path) => write!(f, "{} is a repository already", shown(path)),
            Error::NotEmpty(path) => {
                write!(f, "{} is not empty, and a repository gets a folder of its own. If an `init` was cut off there, remove what it left", shown(path))
            }
            Error::Locked(owner, None) => write!(f, "the repository is locked by {owner}: try again when that has ended"),
            Error::Locked(owner, Some(path)) => {
                let way_out = "Only if you are sure that it does not run any more, on any machine, remove its lock";
                write!(f, "the repository is locked by {owner}: try again when that has ended. {way_out} {}", shown(path))
            }
            Error::LockedBefore(owner, path) => {
                let way_out = "Try again when its lock is 30 minutes old: then it goes by itself";
                write!(f, "the repository is locked by {owner}, before this machine was started anew. {way_out}. It is {}", shown(path))
            }
            Error::BrokenLock(path) => {
                let way_out = "If no other program uses the repository, `restic unlock --remove-all` removes it";
                write!(f, "the lock {} is damaged, so nobody knows whose it is. {way_out}", shown(path))
            }
            Error::LockLost => {
                let danger = "so the two may have worked at the same time, and files that are needed may be gone";
                write!(f, "another program removed this program's lock, {danger}: run `check`. If it has faults, {INDEX_REPAIR}, and run it again")
            }
            Error::Interrupted => write!(f, "a signal asked the program to end"),
            Error::NoRandom(error) => write!(f, "the system gives no random bytes: {error}"),
            Error::NoMachine(error) => write!(f, "the system does not answer: {error}"),
            Error::NoZone(name) => write!(f, "the time zone {} can't be read, so times are written in UTC", shown(name)),
            Error::Unreadable(what) => {
                write!(f, "{what} can't be read back, so it was not saved: the machine's memory may be broken, or this is a mistake in rattlic")
            }
            Error::IsLink(path, leads_to) => {
                write!(f, "{} is a link, and only the link would be saved: name what it leads to, {}", shown(path), shown(leads_to))
            }
            Error::BehindLink(path, outer, leads_to) => {
                let (path, outer, leads_to) = (shown(path), shown(outer), shown(leads_to));
                write!(f, "{path} lies in {outer}, but behind a link, and only the link would be saved: name {leads_to} instead of it")
            }
            Error::NoPlainPath(path) => write!(f, "{} is no path that names one place: give it without `..`", shown(path)),
            Error::NoSnapshot(error) if matches!(error.as_ref(), Error::File(..)) => {
                write!(f, "{error}. The backup stopped, and there is no new snapshot")
            }
            Error::NoSnapshot(error) => write!(f, "the backup stopped, and there is no new snapshot: {error}"),
            Error::UnsureSnapshot(error) => {
                write!(f, "the backup failed at its end. If it left a snapshot, don't rely on that, and make another backup: {error}")
            }
            Error::Gone(path) => {
                write!(f, "{} is not there. If another program removed old backups in the meantime, run this again, and a restore into another target", shown(path))
            }
            Error::MoreInIndex(path) => {
                let cause = "as those of rustic do about packs that it will remove: let that finish its `prune`, or";
                write!(f, "{} says more than an index file of restic, {cause} {INDEX_REPAIR}", shown(path))
            }
            Error::Undecided(file, Some(other), pack) if other == file => {
                write!(f, "{} says more than once what is in {}, and not the same: {INDEX_REPAIR}", shown(file), shown(pack))
            }
            Error::Undecided(file, other, pack) => {
                let other = other.as_ref().map_or("the pack itself".to_string(), |other| shown(other));
                write!(f, "{} and {other} differ about what is in {}: {INDEX_REPAIR}", shown(file), shown(pack))
            }
            Error::Advised(error, advice) => write!(f, "{error}. {advice}"),
            Error::LinkInside(path) => {
                write!(f, "{} is a symbolic link, and what it leads to may belong to another repository too: put that itself in its place", shown(path))
            }
            Error::UnfinishedSnapshot(path) => {
                write!(f, "{} may become a snapshot when it is whole: wait until it is copied, or remove it if nobody writes it any more", shown(path))
            }
            Error::NoSnapshots => {
                write!(f, "there is no snapshot, so all would be removed. If that is what you want, remove the repository's folder")
            }
            Error::Unsaid => write!(f, "the new index files would not say what the old ones do: this is a mistake in rattlic"),
            Error::NotAccepted(id) => write!(f, "`--accept-missing {id}` needs a readable snapshot of this host and paths checked by rattlic 0.5 or later, so nothing was accepted. For any gaps the command below gives the right id"),
            Error::UnknownTags(tags) => write!(f, "no snapshot has these requested tags: {}", tags.join(", ")),
            Error::NotChosen(ids) => write!(f, "nothing goes, since `--keep-last` does not choose {}. Run the trial again", ids.join(", ")),
            Error::NoSuchSnapshot(id) => write!(f, "there is no snapshot {id}"),
            Error::ForgetStopped(gone, error) if gone.is_empty() => write!(f, "nothing was removed: {error}"),
            Error::ForgetStopped(gone, error) => {
                let gone: Vec<String> = gone.iter().map(|id| hex(&id[..4])).collect();
                write!(f, "it stopped when these snapshots were removed: {}. {error}", gone.join(", "))
            }
            Error::PruneStopped(Removed { files: 0, .. }, error) => write!(f, "nothing was removed: {error}"),
            Error::PruneStopped(Removed { files, bytes }, error) => {
                write!(f, "it stopped when {files} files with {bytes} bytes were removed, and it can be started again: {error}")
            }
        }
    }
}
