//! Checks repositories of restic, restores from them, makes them, and makes backups. Only `create` and `backup` write into a
//! repository, and only `backup` takes a lock.
//!
//! This crate makes the system calls. What the bytes of a repository mean is decided in the crate `repository`, which has
//! contracts and does no IO.

mod backup;
mod check;
mod create;
mod error;
mod folder;
mod life;
mod list;
mod listing;
mod lock;
mod maker;
mod open_folder;
mod packer;
mod path_text;
mod printable;
mod quoted;
mod requests;
mod restore;
mod room;
mod save;
mod seal;
mod search;
mod source;
mod texts;
mod work;
mod zone;

pub use backup::Backup;
pub use check::{Depth, Report};
pub use error::{Error, ODD_ENTRY};
pub use folder::{Found, Repository, Snapshots};
pub use list::{Entry, EntryKind, in_words, in_words_exactly};
pub use lock::LOCK_RENEWAL_SECONDS;
pub use quoted::quoted;
pub use restore::{LeftOut, Missing, Restored};
pub use room::Room;
pub use search::{Hit, Others};
pub use source::{Saved, Skipped, Unsaved};
