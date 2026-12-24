use encoding::to_hex;
use repository::{Damage, Id, Kind};
use std::path::{Path, PathBuf};
use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    /// A system call on this path failed.
    File(PathBuf, io::Error),
    /// This file of the repository is not what restic wrote.
    Damaged(PathBuf, &'static str),
    /// The same for a blob in this pack.
    DamagedBlob(PathBuf, String, &'static str),
    /// No index file names a pack that holds this blob.
    Unlisted(&'static str, String),
    /// This tree has its own hash, but is not in restic's format, or names a file by more than one part of a path.
    BadTree(String),
    /// This blob is longer or shorter than an index file says.
    WrongLength(String),
    /// What stopped the restoring of this file or folder.
    Restoring(PathBuf, Box<Error>),
    /// The password opens none of the key files.
    WrongPassword,
    /// The config names a version of the format other than 1 and 2.
    UnknownVersion,
}

impl Error {
    pub(crate) fn damaged(path: PathBuf, damage: Damage) -> Error {
        Error::Damaged(path, reason(damage))
    }

    pub(crate) fn damaged_blob(pack: PathBuf, blob: &Id, damage: Damage) -> Error {
        Error::DamagedBlob(pack, hex(blob), reason(damage))
    }

    pub(crate) fn at(self, path: &Path) -> Error {
        Error::Restoring(path.to_path_buf(), Box::new(self))
    }

    pub(crate) fn unlisted(kind: Kind, blob: &Id) -> Error {
        let kind = if kind == Kind::Data { "data" } else { "tree" };
        Error::Unlisted(kind, hex(blob))
    }
}

fn reason(damage: Damage) -> &'static str {
    match damage {
        Damage::Misnamed => "its bytes don't have the hash that is its name",
        Damage::Unsealed => "its bytes were changed after they were encrypted, or are encrypted with another key",
        Damage::Packed => "its bytes can't be unpacked",
        Damage::Malformed => "its content is not in restic's format",
    }
}

pub(crate) fn hex(id: &[u8]) -> String {
    String::from_utf8(to_hex(id)).unwrap()
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::File(path, error) => write!(f, "{}: {error}", path.display()),
            Error::Damaged(path, reason) => write!(f, "{} is damaged: {reason}", path.display()),
            Error::DamagedBlob(pack, blob, reason) => {
                write!(f, "blob {blob} in {} is damaged: {reason}", pack.display())
            }
            Error::Unlisted(kind, blob) => write!(f, "{kind} blob {blob} is missing: no index file names it"),
            Error::BadTree(blob) => {
                write!(f, "tree {blob} is not in restic's format, or has a name that is no single part of a path")
            }
            Error::WrongLength(blob) => write!(f, "blob {blob} has another length than an index file says"),
            Error::Restoring(path, error) => write!(f, "{} can't be restored: {error}", path.display()),
            Error::WrongPassword => write!(f, "the password opens none of the repository's keys"),
            Error::UnknownVersion => write!(f, "the repository has a version of the format other than 1 and 2"),
        }
    }
}
