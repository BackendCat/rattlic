//! What a snapshot has, for people who look for a path in it.

use crate::error::Error;
use crate::folder::{Found, Packs, Repository, Top};
use crate::listing::WholeIndex;
use crate::progress::{Visit, Walk};
use crate::transfer::check_size;
use repository::{Content, Id, Index, Node, Readable, Time, plan, readable, size_of};
use std::ffi::OsStr;
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Entry<'a> {
    /// From the snapshot's root, and ready to be given to `restore`.
    pub path: &'a Path,
    pub kind: EntryKind,
    /// File length reported by the repository metadata. No payload check.
    pub reported_size: Option<u64>,
    /// In UTC, to the second.
    pub modified: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum EntryKind {
    File,
    Folder,
    Link,
    Special,
}

impl Repository {
    /// Gives `tell` what `from` leads to in the snapshot and all below it, each folder before what is in it, until `tell` breaks.
    /// Afterwards it says what could not be read.
    pub fn list(
        &self,
        found: &Found,
        from: &Path,
        mut tell: impl FnMut(Entry) -> ControlFlow<()>,
    ) -> Result<Vec<Error>, Error> {
        self.walk(found, from, |path, node, index, faults| tell(Entry::new(path, node, index, faults)))
    }

    /// For read requests a trailing slash selects only a directory.
    pub(crate) fn read_top(&self, found: &Found, path: &Path, index: &Index) -> Result<Top, Error> {
        let top = self.top(found, path, index)?;
        if path.as_os_str().as_bytes().ends_with(b"/")
            && let Top::One(node) = &top
            && !matches!(node.content, Content::Folder(_))
        {
            return Err(Error::Reading(path.to_path_buf(), "expected a folder after a trailing slash".to_string()));
        }
        Ok(top)
    }

    pub(crate) fn walk(
        &self,
        found: &Found,
        from: &Path,
        mut tell: impl FnMut(&Path, &Node, &Index, &mut Vec<Error>) -> ControlFlow<()>,
    ) -> Result<Vec<Error>, Error> {
        let mut faults = Vec::new();
        let WholeIndex { index, unread, .. } = self.whole_index(&mut faults);
        let mut reader = Packs::new(self);
        let top = self.read_top(found, from, &index)?;
        let mut folder: PathBuf = Path::new("/").join(from).components().collect();
        let nodes = match top {
            Top::One(node) => {
                folder.pop();
                vec![node]
            }
            Top::Tree(tree) => children(&mut reader, &index, &tree, &folder, &mut faults),
        };
        let mut walk = Walk::new(nodes);
        loop {
            match walk.next() {
                Visit::Done => break,
                Visit::Leave => {
                    folder.pop();
                }
                Visit::Entry(node) => {
                    folder.push(OsStr::from_bytes(&node.name));
                    if tell(&folder, &node, &index, &mut faults).is_break() {
                        return Ok(faults);
                    }
                    if let Content::Folder(tree) = node.content {
                        walk.enter(children(&mut reader, &index, &tree, &folder, &mut faults));
                    } else {
                        folder.pop();
                    }
                }
            }
        }
        if !faults.is_empty() {
            faults.extend(unread);
        }
        Ok(faults)
    }
}

pub(crate) fn children(reader: &mut Packs, index: &Index, tree: &Id, folder: &Path, faults: &mut Vec<Error>) -> Vec<Node> {
    let mut in_tree = Vec::new();
    let Readable { nodes, .. } = readable(reader, index, tree, &mut in_tree);
    let is_in_folder = |(_, fault)| Error::Unlistable(folder.to_path_buf(), Arc::new(Error::from(fault)));
    faults.extend(in_tree.into_iter().map(is_in_folder));
    nodes
}

impl<'a> Entry<'a> {
    pub(crate) fn new(path: &'a Path, node: &Node, index: &Index, faults: &mut Vec<Error>) -> Entry<'a> {
        let (kind, reported_size) = match &node.content {
            Content::File(blobs) => {
                let reported = plan(blobs, index)
                    .map_err(|gap| format!("no position or length for piece {}", crate::error::hex(&gap.blob)))
                    .and_then(|pieces| check_size(node.size, size_of(&pieces)));
                let size = match reported {
                    Ok(bytes) => Some(bytes),
                    Err(why) => {
                        faults.push(Error::Reading(path.to_path_buf(), why));
                        None
                    }
                };
                (EntryKind::File, size)
            }
            Content::Folder(_) => (EntryKind::Folder, None),
            Content::Link(_) => (EntryKind::Link, None),
            Content::Special => (EntryKind::Special, None),
        };
        Entry { path, kind, reported_size, modified: in_words(&node.modified) }
    }
}

/// As `in_words`, with the fraction of the second if there is one, such as `2026-01-02T03:04:05.067Z`.
pub fn in_words_exactly(time: &Time) -> String {
    let words = in_words(time);
    if time.nanoseconds == 0 {
        return words;
    }
    let fraction = format!("{:09}", time.nanoseconds);
    format!("{}.{}Z", words.trim_end_matches('Z'), fraction.trim_end_matches('0'))
}

/// In UTC and to the second, such as `2026-01-02T03:04:05Z`.
pub fn in_words(time: &Time) -> String {
    let seconds = time.seconds;
    let (days, second) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    let (year, month, day) = date(days);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", second / 3600, second / 60 % 60, second % 60)
}

/// Year, month and day of the Gregorian calendar, by the days since the start of 1970.
pub(crate) fn date(days: i64) -> (i64, i64, i64) {
    // Years are counted from March, so that a leap day comes last, and in rounds of 400, after which the calendar repeats.
    let days = days + 719468;
    let (round, day) = (days.div_euclid(146097), days.rem_euclid(146097));
    let year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (year, month) = if month < 10 { (year, month + 3) } else { (year + 1, month - 9) };
    (round * 400 + year, month, day)
}
