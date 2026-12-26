//! The supported read-only surface. No Repository, writable target, or lock handle.
pub use repository::{Content, Id, Keys, Named, Node, Snapshot, Time, complete, page, size_matches};
pub use store::{Entry, EntryKind, Error, Found};
pub use store::reader::{Answer, Catalog, Pages, Reader};
