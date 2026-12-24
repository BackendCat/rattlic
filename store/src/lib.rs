//! Checks repositories of restic and restores from them. It writes nothing into a repository, and takes no lock.
//!
//! This crate makes the system calls. What the bytes of a repository mean is decided in the crate `repository`, which has
//! contracts and does no IO.

mod check;
mod error;
mod folder;
mod list;
mod listing;
mod open_folder;
mod path_text;
mod quoted;
mod restore;
mod room;
mod search;
mod work;

pub use check::{Depth, Report};
pub use error::{Error, ODD_ENTRY};
pub use folder::{Found, Repository, Snapshots};
pub use list::{Entry, EntryKind, in_words, in_words_exactly};
pub use quoted::quoted;
pub use restore::{LeftOut, Missing, Restored};
pub use room::Room;
pub use search::{Hit, Others};
