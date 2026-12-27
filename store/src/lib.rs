//! Checks repositories of restic, restores from them, makes them, makes backups, and removes old ones. Only `create`, `backup`,
//! `forget` and `prune` change a repository, and all but the first lock it.
//!
//! This crate makes the system calls. What the bytes of a repository mean is decided in the crate `repository`, which has
//! contracts and does no IO.

mod answers;
mod attributes;
mod backup;
mod check;
mod create;
mod damaged;
mod error;
mod exclusive;
mod folder;
mod forget;
mod history;
mod life;
mod links;
mod list;
mod listing;
mod lock;
mod loss;
mod maker;
mod open_folder;
mod packer;
mod path_text;
mod printable;
mod progress;
mod prune;
mod quoted;
mod read_error;
pub mod reader;
mod remove;
mod requests;
mod restore;
mod room;
mod save;
mod seal;
mod search;
mod source;
mod texts;
mod transfer;
mod verified;
mod versions;
mod work;
mod zone;

pub use backup::Backup;
pub use history::{Gap, Mark};
pub use check::{Depth, Report};
pub use damaged::Damaged;
pub use error::{Error, ODD_ENTRY};
pub use folder::{Found, Repository, Snapshots};
pub use forget::{Chosen, Held, Unwanted};
pub use list::{Entry, EntryKind, in_words, in_words_exactly};
pub use loss::{Disappearing, Measured};
pub use lock::LOCK_RENEWAL_SECONDS;
pub use prune::{Kept, Pruned};
pub use quoted::quoted;
pub use remove::Removed;
pub use restore::{LeftOut, Missing, Restored};
pub use room::Room;
pub use search::{Hit, Others};
pub use source::{Saved, Skipped, Unsaved};
pub use versions::{FileVersion, Versions};
