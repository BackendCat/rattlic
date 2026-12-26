//! Reasons a reader can act on. Other faults still carry the full diagnostic.

use crate::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
enum Reason {
    NoRepository,
    WrongPassword,
    NoSuchPath,
    Changed,
    Unfinished(PathBuf),
    Other,
}

#[derive(Debug)]
pub struct ReadError {
    reason: Reason,
    message: String,
}

impl ReadError {
    pub(crate) fn new(error: Error) -> Self {
        let message = error.to_string();
        let reason = match error {
            Error::NoRepository(_) => Reason::NoRepository,
            Error::WrongPassword => Reason::WrongPassword,
            Error::NoSuchPath(_) => Reason::NoSuchPath,
            Error::Changed => Reason::Changed,
            Error::UnfinishedSnapshot(path) => Reason::Unfinished(path),
            _ => Reason::Other,
        };
        Self { reason, message }
    }

    pub fn no_repository(&self) -> bool {
        matches!(self.reason, Reason::NoRepository)
    }

    pub fn wrong_password(&self) -> bool {
        matches!(self.reason, Reason::WrongPassword)
    }

    pub fn no_such_path(&self) -> bool {
        matches!(self.reason, Reason::NoSuchPath)
    }

    pub fn changed(&self) -> bool {
        matches!(self.reason, Reason::Changed)
    }

    pub fn unfinished_snapshot(&self) -> Option<&Path> {
        match &self.reason {
            Reason::Unfinished(path) => Some(path),
            _ => None,
        }
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
