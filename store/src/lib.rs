//! Checks repositories of restic and restores from them. It writes nothing into a repository, and takes no lock.
//!
//! This crate makes the system calls. What the bytes of a repository mean is decided in the crate `repository`, which has
//! contracts and does no IO.

mod check;
mod error;
mod folder;
mod restore;
mod work;

pub use check::{Depth, Report};
pub use error::Error;
pub use folder::{Found, Repository};
pub use restore::{LeftOut, Restored};
