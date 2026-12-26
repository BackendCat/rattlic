//! The supported read-only surface. No Repository, writable target, or lock handle.
pub use repository::{Content, Id, Keys, Named, Node, Snapshot, Time};
pub use store::{Entry, EntryKind, Found};
pub use store::reader::{Answer, Catalog, Page, Pages, ReadError as Error, Reader, Receipt};
