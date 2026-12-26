//! What the earlier snapshots of the same host and paths have that this one lacks.

use crate::error::Error;
use crate::folder::{Found, Packs, Repository, Snapshots};
use crate::requests::Requests;
use crate::source::{Saved, Unsaved};
use rattlic_encoding::from_hex;
use repository::{Content, INCOMPLETE, Id, Index, Node, Pack, Snapshot, Time, Tree, open_tree};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use steps::backup::{Earlier, accepts, needs_mark};
use steps::{Dates, Taken, compared_here, counts, is_later, later_ones, same_group};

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
    /// Its comparison for gaps speaks for the snapshots of this repository.
    pub(crate) fn has_judged(&self) -> bool {
        self.snapshot.has_judged && !self.from_elsewhere
    }

    pub fn incomplete(&self) -> bool {
        incomplete(&self.snapshot)
    }
}

pub(crate) fn incomplete(snapshot: &Snapshot) -> bool {
    snapshot.made_incomplete || snapshot.tags.iter().any(|tag| tag.as_slice() == INCOMPLETE.as_bytes())
}

/// `found` is all that could be read, and `ids` all that was listed.
pub(crate) fn mark_from_elsewhere(found: &mut [Found], ids: &[Id]) {
    let all: Vec<Taken> = found.iter().map(taken).collect();
    let natives: Vec<&Taken> = all.iter().zip(&*found).filter(|(_, one)| !one.snapshot.copied).map(|(taken, _)| taken).collect();
    let mut elsewhere = BTreeSet::new();
    // Again while one more is found, since a parent can be dated after its child.
    loop {
        let known = elsewhere.len();
        for (one, taken) in found.iter_mut().zip(&all) {
            let parent_is_here = taken.parent.map(|parent| ids.binary_search(&parent).is_ok());
            let has_older = natives.iter().any(|other| same_group(other, taken) && is_later(&taken.time, &other.time));
            let relied = one.snapshot.trusted_copies && taken.parent.is_some_and(|parent| elsewhere.contains(&parent));
            one.from_elsewhere = !compared_here(parent_is_here, one.snapshot.copied, has_older, relied);
            if one.from_elsewhere {
                elsewhere.insert(taken.id);
            }
        }
        if elsewhere.len() == known {
            break;
        }
    }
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
    /// The latest complete judgments, including any protected by a clock change.
    /// Each later snapshot can hold the only copy of a path, even if marked.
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
        let mut previous: Vec<_> = group.iter().filter(|(_, one)| !is_later(&one.time, &this.time)).collect();
        let times = Times::of(&snapshots.found);
        // Only an unmarked snapshot that checked for gaps can speak for earlier ones.
        let judges = |found: &Found, one: &Taken| found.has_judged() && counts(one, &this.time);
        let judged = previous.iter().rfind(|(found, one)| judges(found, one)).map(|(found, _)| taken(found));
        let judged = judged.as_slice();
        let is_replaced = |one: &Taken| later_ones(times.dates(this.time, one), one, judged) > 0;

        let mut named = accept.and_then(|start| {
            let mut ids = snapshots.ids.iter().filter(|id| id.starts_with(start));
            let only = ids.next().filter(|_| ids.next().is_none());
            // Other writers may have left a disk out without ever naming it.
            let named = only.and_then(|id| group.iter().find(|(found, _)| found.id == *id && found.has_judged()));
            if named.is_none() {
                faults.push(Error::NotAccepted(start.to_string()));
            }
            named
        });
        // Otherwise an option that stays in a script could hide the loss of a file that was added later.
        let expired = named.take_if(|(_, one)| is_replaced(one));
        previous.retain(|(found, one)| {
            if judges(found, one) { !is_replaced(one) } else { judged.iter().all(|last| is_later(&one.time, &last.time)) }
        });
        History {
            last: group.last().map(|(found, _)| *found),
            previous: previous.into_iter().map(|(found, _)| *found).collect(),
            accept: named.map(|(found, _)| *found),
            expired: expired.map(|(found, _)| *found),
            uncertain,
        }
    }
}

/// What this snapshot lacks, or has empty.
struct Asked<'a> {
    path: &'a PathBuf,
    empty: bool,
    requested: bool,
    accepted_through: Option<Time>,
    gap: Option<Gap>,
}

impl Asked<'_> {
    /// What one earlier snapshot says of it. Only one that surely has it takes the place of an answer that is there.
    fn answer(&mut self, earlier: Earlier, found: Option<&Found>) {
        let uncertain = matches!(earlier, Earlier::Unknown);
        // An approval cannot cover a file first saved or recovered after the named backup.
        let accepted = self.accepted_through.is_some_and(|time| found.is_none_or(|old| !is_later(&old.snapshot.time, &time)));
        if needs_mark(earlier, self.empty, self.requested, accepted) && (self.gap.is_none() || !uncertain) {
            self.gap = Some(Gap { previous: found.map(|found| found.id.clone()), path: self.path.clone(), empty: self.empty, uncertain });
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

/// Looks up gaps in one earlier snapshot. The last folder and those around it are kept, since the next gap often lies in one of them.
struct Lookup<'a> {
    repository: &'a Repository,
    index: &'a Index,
    requests: &'a Requests,
    found: &'a Found,
    folders: Vec<Folder>,
}

impl Repository {
    pub(crate) fn compare(&self, history: History<'_>, requests: &Requests, saved: &mut Saved, packs: &[Pack], faults: &mut Vec<Error>) -> Option<Mark> {
        let History { previous, accept, expired, uncertain, .. } = history;
        // A marked night alone cannot establish that a missing entry was never saved.
        let no_baseline = previous.iter().all(|found| found.incomplete());
        let missing = saved.missing.iter().filter_map(|(path, what)| match what {
            Unsaved::Entry(_) | Unsaved::LeftOut | Unsaved::Replaced => Some((path, false)),
            Unsaved::Changed | Unsaved::Attributes(_) => None,
        });
        let mut candidates = missing.chain(saved.empty.iter().map(|path| (path, true))).peekable();
        candidates.peek()?;

        let index = &Index::new(packs);
        let lookup = |found| Lookup { repository: self, index, requests, found, folders: Vec::new() };
        let mut accept = accept.map(lookup);
        let mut asked = Vec::new();
        for (path, empty) in candidates {
            let accepted_through = accept.as_mut().and_then(|named| {
                accepts(named.earlier(path, empty, true, faults), empty).then_some(named.found.snapshot.time)
            });
            asked.push(Asked { path, empty, requested: requests.contains_key(path), accepted_through, gap: None });
        }
        // The newest first, and one after the other, so that the memory holds a folder of only one of them.
        let mut seen = BTreeSet::new();
        for found in previous.into_iter().rev() {
            // The same tree and path convention would give the same answers. An older
            // copy cannot show a newer gap, and an approval covers at least as much.
            if !seen.insert((found.snapshot.tree, found.snapshot.by_rattlic)) {
                continue;
            }
            let mut earlier = lookup(found);
            for one in asked.iter_mut().filter(|one| one.gap.as_ref().is_none_or(|gap| gap.uncertain)) {
                let answer = earlier.earlier(one.path, one.empty, false, faults);
                if !matches!(answer, Earlier::Absent) {
                    saved.recovery.remove(one.path);
                }
                one.answer(answer, Some(found));
            }
        }
        if uncertain {
            saved.recovery.clear();
            asked.iter_mut().for_each(|one| one.answer(Earlier::Unknown, None));
        }
        // Until the first unmarked night, a denied entry is a gap in its own right.
        // An empty folder can be intentional. A root-only recovery folder has its own notice.
        if no_baseline && !uncertain {
            for one in &mut asked {
                if !one.empty && one.gap.is_none() && !saved.recovery.contains(one.path)
                    && needs_mark(Earlier::Unknown, false, one.requested, one.accepted_through.is_some())
                {
                    one.gap = Some(Gap { previous: None, path: one.path.clone(), empty: false, uncertain: false });
                }
            }
        }
        let gaps: Vec<_> = asked.into_iter().filter_map(|one| one.gap).collect();
        if gaps.is_empty() { None } else { Some(Mark { gaps, expired: expired.map(|named| named.id.clone()) }) }
    }
}

impl Lookup<'_> {
    /// `accepting` also asks of a folder below the requested ones whether it was empty.
    fn earlier(&mut self, path: &Path, empty: bool, accepting: bool, faults: &mut Vec<Error>) -> Earlier {
        if let Some(above) = path.parent() {
            self.enter(above, faults);
        }
        let mut or_unknown = |answer: Result<Earlier, Error>| {
            answer.unwrap_or_else(|fault| {
                faults.push(fault);
                Earlier::Unknown
            })
        };
        let Some(name) = path.file_name() else {
            return or_unknown(self.content(&self.found.snapshot.tree, false));
        };
        let requested = self.requests.contains_key(path);
        let Some(folder) = self.folders.last() else { return Earlier::Unknown };
        let node = match folder.entries.get(name.as_bytes()) {
            Some(Some(node)) => node,
            other => return self.without(path, other.is_some(), folder.otherwise),
        };
        if !empty {
            return Earlier::Present;
        }
        let Content::Folder(tree) = &node.content else { return Earlier::Nonempty(false) };
        let mount = node.device_id.is_some() && node.device_id != folder.device;
        if accepting || requested || mount { or_unknown(self.content(tree, mount)) } else { Earlier::Present }
    }

    /// What it means that there is no entry for this path that can be read.
    fn without(&self, path: &Path, is_odd: bool, otherwise: Earlier) -> Earlier {
        // Only rattlic always saves the full path. Another program may have saved the same folder as `photos`.
        let is_elsewhere = self.requests.contains_key(path) && !self.found.snapshot.by_rattlic;
        if is_odd || is_elsewhere { Earlier::Unknown } else { otherwise }
    }

    fn content(&self, tree: &Id, mount: bool) -> Result<Earlier, Error> {
        let Tree { nodes, odd } = open_tree(&mut Packs::new(self.repository), self.index, tree)?;
        Ok(if nodes.is_empty() && odd.is_empty() { Earlier::Empty } else { Earlier::Nonempty(mount) })
    }

    /// Makes this folder the last one.
    fn enter(&mut self, path: &Path, faults: &mut Vec<Error>) {
        while self.folders.last().is_some_and(|last| !path.starts_with(&last.path)) {
            self.folders.pop();
        }
        if self.folders.last().is_none_or(|last| last.path != path) {
            let folder = self.read(path, faults);
            self.folders.push(folder);
        }
    }

    /// A fault is told once, and not for each name in the folder.
    fn read(&mut self, path: &Path, faults: &mut Vec<Error>) -> Folder {
        let mut folder = Folder { path: path.to_path_buf(), device: None, entries: BTreeMap::new(), otherwise: Earlier::Absent };
        let mut tree = self.found.snapshot.tree;
        if let (Some(above), Some(name)) = (path.parent(), path.file_name()) {
            self.enter(above, faults);
            let Some(above) = self.folders.last() else { return folder };
            match above.entries.get(name.as_bytes()) {
                Some(Some(Node { content: Content::Folder(below), device_id, .. })) => (tree, folder.device) = (*below, *device_id),
                Some(Some(_)) => return folder,
                other => {
                    folder.otherwise = self.without(path, other.is_some(), above.otherwise);
                    return folder;
                }
            }
        }
        let Tree { nodes, odd } = match open_tree(&mut Packs::new(self.repository), self.index, &tree) {
            Ok(tree) => tree,
            Err(fault) => {
                faults.push(fault.into());
                folder.otherwise = Earlier::Unknown;
                return folder;
            }
        };
        for node in nodes {
            folder.entries.entry(node.name.clone()).and_modify(|other| *other = None).or_insert(Some(node));
        }
        folder.entries.extend(odd.into_iter().filter_map(|odd| Some((odd.name?, None))));
        folder
    }
}
