//! Comparing gaps in the source with the snapshots that have no later replacement.

use crate::error::{Error, hex};
use crate::forget::taken;
use crate::folder::{Found, Packs, Repository, Top};
use crate::requests::Requests;
use crate::source::{Saved, Unsaved};
use repository::{Content, Fault, INCOMPLETE, Index, Pack, Snapshot, Time, open_tree};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use steps::backup::{Earlier, accepts, counts, needs_mark};
use steps::{Dates, later_ones};

pub struct Mark {
    pub gaps: Vec<Gap>,
    pub expired: Option<String>,
}

pub struct Gap {
    pub previous: Option<String>,
    pub path: PathBuf,
    pub empty: bool,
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

pub(crate) struct History<'a> {
    previous: Vec<&'a Found>,
    accept: Option<&'a Found>,
    expired: Option<&'a Found>,
    uncertain: bool,
}

impl<'a> History<'a> {
    /// A backup made with the clock set back may be the only one with a file.
    pub(crate) fn new(
        history: &[Found],
        group: impl Iterator<Item = &'a Found>,
        now: Time,
        mut accept: Option<&'a Found>,
        uncertain: bool,
    ) -> Self {
        let mut previous: Vec<_> = group.filter(|one| counts(&now, &one.snapshot.time, one.incomplete())).collect();
        // A partial backup by another writer can lack a mark.
        if previous.iter().any(|one| one.snapshot.by_rattlic) {
            previous.retain(|one| one.snapshot.by_rattlic);
        }
        let mut expired = None;
        if let Some(&last) = previous.last() {
            let times: BTreeMap<_, _> = history.iter().map(|one| (one.id.as_str(), one.snapshot.time)).collect();
            // All count and have the same group. If any time beats both dates, so does the greatest.
            let newest = [taken(last)];
            let replaced = |one: &Found| {
                let parent = one.snapshot.parent.and_then(|id| times.get(hex(&id).as_str()).copied());
                later_ones(Dates { now, parent }, &taken(one), &newest) != 0
            };
            // Otherwise an old approval could hide the loss of a file added after it.
            if last.snapshot.by_rattlic && accept.is_some_and(replaced) {
                expired = accept.take();
            }
            previous.retain(|one| !replaced(one));
        }
        Self { previous, accept, expired, uncertain }
    }
}

impl Repository {
    pub(crate) fn compare(
        &self,
        history: History<'_>,
        requests: &Requests,
        saved: &Saved,
        packs: &[Pack],
        faults: &mut Vec<Error>,
    ) -> Option<Mark> {
        let History { previous, accept, expired, uncertain } = history;
        if previous.is_empty() && !uncertain {
            return None;
        }
        let missing = saved.missing.iter().filter_map(|(path, what)| match what {
            Unsaved::Entry(_) | Unsaved::LeftOut | Unsaved::Replaced => Some((path, false)),
            Unsaved::Changed | Unsaved::Attributes(_) => None,
        });
        let mut candidates = missing.chain(saved.empty.iter().map(|path| (path, true))).peekable();
        candidates.peek()?;

        let index = Index::new(packs);
        let mut gaps = Vec::new();
        for (path, empty) in candidates {
            let requested = requests.contains_key(path);
            let mut gap = None;
            let accepted = accept.is_some_and(|named| match self.earlier(named, &index, requests, path, empty, true) {
                Ok(entry) => accepts(entry, empty),
                Err(fault) => {
                    faults.push(fault);
                    false
                }
            });
            for last in previous.iter().rev() {
                let earlier = self.earlier(last, &index, requests, path, empty, false).unwrap_or_else(|fault| {
                    faults.push(fault);
                    Earlier::Unknown
                });
                let unknown = matches!(earlier, Earlier::Unknown);
                if needs_mark(earlier, empty, requested, accepted) && (gap.is_none() || !unknown) {
                    gap = Some(Gap { previous: Some(last.id.clone()), path: path.clone(), empty, uncertain: unknown });
                }
            }
            if uncertain && gap.is_none() && needs_mark(Earlier::Unknown, empty, requested, accepted) {
                gap = Some(Gap { previous: None, path: path.clone(), empty, uncertain: true });
            }
            gaps.extend(gap);
        }
        if gaps.is_empty() {
            return None;
        }
        Some(Mark { gaps, expired: expired.map(|named| named.id.clone()) })
    }

    /// Follow just the names leading to this gap. A relative backup can have the right group but a different root.
    fn earlier(&self, last: &Found, index: &Index, requests: &Requests, path: &Path, empty: bool, accepting: bool) -> Result<Earlier, Error> {
        let entry = match self.top(last, path, index) {
            Ok(entry) => entry,
            Err(Error::NoSuchPath(_)) => {
                if !last.snapshot.by_rattlic {
                    for root in path.ancestors().filter(|root| requests.contains_key(*root)) {
                        match self.top(last, root, index) {
                            Err(Error::NoSuchPath(_)) => return Ok(Earlier::Unknown),
                            Err(fault) => return Err(fault),
                            Ok(_) => {}
                        }
                    }
                }
                return Ok(Earlier::Absent);
            }
            Err(fault) => return Err(fault),
        };
        if !empty {
            return Ok(Earlier::Present);
        }

        let (tree, mount) = match entry {
            Top::Tree(tree) => (tree, false),
            Top::One(node) => {
                let Content::Folder(tree) = node.content else { return Ok(Earlier::Nonempty(false)) };
                let mount = match (node.device_id, path.parent()) {
                    (Some(device), Some(parent)) if !requests.contains_key(path) => match self.top(last, parent, index)? {
                        Top::One(above) => above.device_id.is_some_and(|other| device != other),
                        Top::Tree(_) => false,
                    },
                    _ => false,
                };
                (tree, mount)
            }
        };
        if !accepting && !mount && !requests.contains_key(path) {
            return Ok(Earlier::Present);
        }
        let listing = open_tree(&mut Packs::new(self), index, &tree)?;
        if !listing.odd.is_empty() {
            return Err(Error::from(Fault::Odd(tree, listing.odd)));
        }
        Ok(if listing.nodes.is_empty() { Earlier::Empty } else { Earlier::Nonempty(mount) })
    }
}
