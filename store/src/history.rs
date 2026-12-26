//! What the earlier snapshots of the same host and paths have that this one lacks.

use crate::error::Error;
use crate::folder::{Found, Packs, Repository, Snapshots, Top};
use crate::requests::Requests;
use crate::source::{Saved, Unsaved};
use encoding::from_hex;
use repository::{Content, INCOMPLETE, Id, Index, Node, Pack, Snapshot, Time, Tree, open_tree};
use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use steps::backup::{Earlier, accepts, needs_mark};
use steps::{Dates, Taken, counts, later_ones, same_group};

pub struct Mark {
    pub gaps: Vec<Gap>,
    /// The snapshot that was named to accept its gaps, if a later one counts. It accepts nothing any more then.
    pub expired: Option<String>,
}

pub struct Gap {
    /// The snapshot that has it, if it is known.
    pub previous: Option<String>,
    pub path: PathBuf,
    pub empty: bool,
    /// Nobody can say whether the snapshot has it.
    pub uncertain: bool,
}

impl Found {
    pub fn incomplete(&self) -> bool {
        incomplete(&self.snapshot)
    }
}

pub(crate) fn incomplete(snapshot: &Snapshot) -> bool {
    snapshot.tags.iter().any(|tag| tag.as_slice() == INCOMPLETE.as_bytes())
}

pub(crate) fn taken(found: &Found) -> Taken {
    let snapshot = &found.snapshot;
    let mut paths = snapshot.paths.clone();
    paths.sort();
    let (time, parent, marked, host) = (snapshot.time, snapshot.parent, found.incomplete(), snapshot.hostname.clone());
    Taken { id: id_of(&found.id), time, parent, marked, host, paths }
}

/// The id of a snapshot that was found, whose digits are therefore right.
pub(crate) fn id_of(digits: &str) -> Id {
    from_hex(digits.as_bytes()).and_then(|bytes| Id::try_from(bytes.as_slice()).ok()).expect("an id has 64 digits")
}

/// When each snapshot was made, to find the times of their parents.
pub(crate) struct Times(BTreeMap<Id, Time>);

impl Times {
    pub(crate) fn of(found: &[Found]) -> Times {
        Times(found.iter().map(|found| (id_of(&found.id), found.snapshot.time)).collect())
    }

    pub(crate) fn dates(&self, now: Time, one: &Taken) -> Dates {
        Dates { now, parent: one.parent.and_then(|id| self.0.get(&id).copied()) }
    }
}

/// What a new backup is compared with.
pub(crate) struct History<'a> {
    /// The last snapshot of this host and paths by time, whatever it lacks.
    pub(crate) last: Option<&'a Found>,
    /// Those that count and have no later one: two after a backup with the clock set back, since each may be the only one with a file.
    previous: Vec<&'a Found>,
    accept: Option<&'a Found>,
    expired: Option<&'a Found>,
    /// A snapshot that can't be read may be one of them.
    uncertain: bool,
}

impl<'a> History<'a> {
    /// `accept` is the start of an id, and `faults` has what is wrong with the snapshots that can't be read.
    pub(crate) fn new(snapshots: &'a Snapshots, this: &Taken, accept: Option<&str>, faults: &mut Vec<Error>) -> History<'a> {
        let uncertain = !faults.is_empty();
        let group: Vec<_> = snapshots.found.iter().map(|found| (found, taken(found))).filter(|(_, one)| same_group(one, this)).collect();
        let mut previous: Vec<_> = group.iter().filter(|(_, one)| counts(one, &this.time)).collect();
        // A partial backup by another writer can lack a mark.
        if previous.iter().any(|(found, _)| found.snapshot.by_rattlic) {
            previous.retain(|(found, _)| found.snapshot.by_rattlic);
        }
        let times = Times::of(&snapshots.found);
        // If any of them is later than one, so is the last.
        let newest: Vec<Taken> = previous.last().map(|(found, _)| taken(found)).into_iter().collect();
        let is_replaced = |one: &Taken| later_ones(times.dates(this.time, one), one, &newest) > 0;

        let mut named = accept.and_then(|start| {
            let mut ids = snapshots.ids.iter().filter(|id| id.starts_with(start));
            let only = ids.next().filter(|_| ids.next().is_none());
            let named = only.and_then(|id| group.iter().find(|(found, _)| found.id == *id));
            if named.is_none() {
                faults.push(Error::NotAccepted(start.to_string()));
            }
            named
        });
        // Otherwise an option that stays in a script could hide the loss of a file that was added later.
        let by_rattlic = previous.last().is_some_and(|(found, _)| found.snapshot.by_rattlic);
        let expired = named.take_if(|(_, one)| by_rattlic && is_replaced(one));
        previous.retain(|(_, one)| !is_replaced(one));
        History {
            last: group.last().map(|(found, _)| *found),
            previous: previous.into_iter().map(|(found, _)| *found).collect(),
            accept: named.map(|(found, _)| *found),
            expired: expired.map(|(found, _)| *found),
            uncertain,
        }
    }
}

/// A folder as an earlier snapshot has it.
struct Folder {
    path: PathBuf,
    device: Option<u64>,
    /// None in place of an entry that can't be read or whose name is there twice.
    entries: BTreeMap<Vec<u8>, Option<Node>>,
    /// What it means if a name is not in it.
    otherwise: Earlier,
}

/// Looks up gaps in one earlier snapshot. The last folder is kept, since many gaps can lie in one.
struct Lookup<'a> {
    repository: &'a Repository,
    index: &'a Index,
    requests: &'a Requests,
    found: &'a Found,
    folder: Option<Folder>,
}

impl Repository {
    pub(crate) fn compare(&self, history: History<'_>, requests: &Requests, saved: &Saved, packs: &[Pack], faults: &mut Vec<Error>) -> Option<Mark> {
        let History { previous, accept, expired, uncertain, .. } = history;
        if previous.is_empty() && !uncertain {
            return None;
        }
        let missing = saved.missing.iter().filter_map(|(path, what)| match what {
            Unsaved::Entry(_) | Unsaved::LeftOut | Unsaved::Replaced => Some((path, false)),
            Unsaved::Changed | Unsaved::Attributes(_) => None,
        });
        let mut candidates = missing.chain(saved.empty.iter().map(|path| (path, true))).peekable();
        candidates.peek()?;

        let index = &Index::new(packs);
        let lookup = |found| Lookup { repository: self, index, requests, found, folder: None };
        let mut accept = accept.map(lookup);
        let mut previous: Vec<_> = previous.into_iter().rev().map(lookup).collect();
        let mut gaps = Vec::new();
        for (path, empty) in candidates {
            let requested = requests.contains_key(path);
            let accepted = accept.as_mut().is_some_and(|named| accepts(named.earlier(path, empty, true, faults), empty));
            let mut gap = None;
            for last in &mut previous {
                let earlier = last.earlier(path, empty, false, faults);
                let unknown = matches!(earlier, Earlier::Unknown);
                if needs_mark(earlier, empty, requested, accepted) && (gap.is_none() || !unknown) {
                    gap = Some(Gap { previous: Some(last.found.id.clone()), path: path.clone(), empty, uncertain: unknown });
                }
            }
            if uncertain && gap.is_none() && needs_mark(Earlier::Unknown, empty, requested, accepted) {
                gap = Some(Gap { previous: None, path: path.clone(), empty, uncertain: true });
            }
            gaps.extend(gap);
        }
        if gaps.is_empty() { None } else { Some(Mark { gaps, expired: expired.map(|named| named.id.clone()) }) }
    }
}

impl Lookup<'_> {
    /// `accepting` also asks of a folder below the requested ones whether it was empty.
    fn earlier(&mut self, path: &Path, empty: bool, accepting: bool, faults: &mut Vec<Error>) -> Earlier {
        let mut or_unknown = |answer: Result<Earlier, Error>| {
            answer.unwrap_or_else(|fault| {
                faults.push(fault);
                Earlier::Unknown
            })
        };
        let (Some(above), Some(name)) = (path.parent(), path.file_name()) else {
            return or_unknown(self.content(&self.found.snapshot.tree, false));
        };
        let requested = self.requests.contains_key(path);
        if self.folder.as_ref().is_none_or(|folder| folder.path != above) {
            let mut folder = Folder { path: above.to_path_buf(), device: None, entries: BTreeMap::new(), otherwise: Earlier::Absent };
            // The fault is told once, and not for each name in the folder.
            folder.otherwise = or_unknown(self.read(&mut folder));
            self.folder = Some(folder);
        }
        let Some(folder) = &self.folder else { return Earlier::Unknown };
        let node = match folder.entries.get(name.as_bytes()) {
            Some(Some(node)) => node,
            Some(None) => return Earlier::Unknown,
            // Only rattlic always saves the full path. Another program may have saved the same folder as `photos`.
            None if requested && !self.found.snapshot.by_rattlic => return Earlier::Unknown,
            None => return folder.otherwise,
        };
        if !empty {
            return Earlier::Present;
        }
        let Content::Folder(tree) = &node.content else { return Earlier::Nonempty(false) };
        let mount = matches!((node.device_id, folder.device), (Some(own), Some(above)) if own != above);
        if accepting || requested || mount { or_unknown(self.content(tree, mount)) } else { Earlier::Present }
    }

    fn content(&self, tree: &Id, mount: bool) -> Result<Earlier, Error> {
        let Tree { nodes, odd } = open_tree(&mut Packs::new(self.repository), self.index, tree)?;
        Ok(if nodes.is_empty() && odd.is_empty() { Earlier::Empty } else { Earlier::Nonempty(mount) })
    }

    /// Gives what it means if a name is not in the folder.
    fn read(&self, folder: &mut Folder) -> Result<Earlier, Error> {
        let tree = match self.top(&folder.path)? {
            Some(Top::Tree(tree)) => tree,
            Some(Top::One(Node { content: Content::Folder(tree), device_id, .. })) => {
                folder.device = device_id;
                tree
            }
            _ => {
                for root in folder.path.ancestors().filter(|root| self.requests.contains_key(*root)) {
                    if !self.found.snapshot.by_rattlic && self.top(root)?.is_none() {
                        return Ok(Earlier::Unknown);
                    }
                }
                return Ok(Earlier::Absent);
            }
        };
        let Tree { nodes, odd } = open_tree(&mut Packs::new(self.repository), self.index, &tree)?;
        for node in nodes {
            folder.entries.entry(node.name.clone()).and_modify(|other| *other = None).or_insert(Some(node));
        }
        folder.entries.extend(odd.into_iter().filter_map(|odd| Some((odd.name?, None))));
        Ok(Earlier::Absent)
    }

    fn top(&self, path: &Path) -> Result<Option<Top>, Error> {
        match self.repository.top(self.found, path, self.index) {
            Err(Error::NoSuchPath(_)) => Ok(None),
            top => top.map(Some),
        }
    }
}
