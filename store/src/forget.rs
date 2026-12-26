//! Forgetting snapshots.

use crate::error::{Error, hex};
use crate::quoted::quoted;
use crate::folder::{Found, Packs, Repository, Snapshots};
use crate::history::{Times, id_of, taken};
use crate::lock::Sharing;
use crate::loss::{Coverage, Disappearing, Measured};
use crate::maker::now;
use crate::remove::Removed;
use crate::texts::Maker;
use repository::Id;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use steps::{Removal, Taken, expire, is_later, is_old, is_unclear, these};

/// Which snapshots shall go.
pub enum Unwanted {
    /// Those with these ids, which are given in full.
    These(BTreeSet<String>),
    /// All but the last ones of each group with the same host and paths.
    AllButLast(usize, BTreeSet<Vec<u8>>),
}

/// Snapshots, the oldest first.
pub struct Chosen {
    /// Those that go.
    pub going: Vec<Found>,
    /// Those of which nobody can say what group they are in. They stay, unless they were named.
    pub unclear: Vec<Found>,
    pub tagged: Vec<String>,
    pub disappearing: Vec<Disappearing>,
    pub held: Vec<(Found, Held)>,
}

pub enum Held {
    Future,
    Incomplete { count: usize, since: String },
    /// Made by rattlic 0.4 or older, which did not always say what it lacked.
    Older,
    Missing(Measured),
}

impl Repository {
    /// The snapshots that `forget` would remove. This changes nothing, and so takes no lock.
    pub fn unwanted(&self, unwanted: &Unwanted) -> Result<Chosen, Error> {
        self.refuse_links()?;
        Ok(self.chosen(unwanted)?.0)
    }

    /// Removes these snapshots, and waits until that is so on the disk. What only they needed stays until `prune`. No other thread may
    /// run yet, as for `backup`.
    pub fn forget(&self, unwanted: &Unwanted, renewal: Duration) -> Result<Chosen, Error> {
        self.refuse_links()?;
        let maker = Maker::here().map_err(Error::NoMachine)?;
        let (mut removed, mut names) = (Removed::default(), Vec::new());
        let ended = self.under_lock(Sharing::Alone, &maker, renewal, |_, _| {}, |lock, watch| {
            let (chosen, removals) = self.chosen(unwanted)?;
            names.extend(removals.iter().map(|removal| *removal.id()));
            self.remove(&removals, lock, watch, &mut removed)?;
            Ok(chosen)
        })?;
        // They go in this order.
        names.truncate(removed.files);
        ended.after_removing().map_err(|error| Error::ForgetStopped(names, Box::new(error)))
    }

    /// Fails if any snapshot can't be read, since that one might be among the last.
    fn chosen(&self, unwanted: &Unwanted) -> Result<(Chosen, Vec<Removal>), Error> {
        let Snapshots { found, faults, unfinished, .. } = self.snapshots();
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }
        let mut tagged = BTreeSet::new();
        let mut disappearing = Vec::new();
        let mut reasons = BTreeMap::new();
        let removals = match unwanted {
            Unwanted::These(ids) => {
                if let Some(id) = ids.iter().find(|id| !found.iter().any(|found| found.id == **id)) {
                    return Err(Error::NoSuchSnapshot(id.clone()));
                }
                disappearing = self.named_paths(&found, ids)?;
                these(&ids.iter().map(|id| id_of(id)).collect::<Vec<Id>>())
            }
            Unwanted::AllButLast(count, tags) => {
                if let Some(path) = unfinished.into_iter().next() {
                    return Err(Error::UnfinishedSnapshot(path));
                }
                let mut missing = tags.clone();
                for one in &found {
                    for tag in &one.snapshot.tags {
                        if tags.contains(tag) {
                            missing.remove(tag);
                            tagged.insert(id_of(&one.id));
                        }
                    }
                }
                if !missing.is_empty() {
                    return Err(Error::UnknownTags(missing.iter().map(|tag| quoted(tag)).collect()));
                }
                self.expiring(*count, &found, &tagged, &mut reasons, &mut disappearing).map_err(crate::prune::with_way_out)?
            }
        };
        let gone: BTreeSet<Id> = removals.iter().map(|removal| *removal.id()).collect();
        let tagged = tagged.iter().map(|id| hex(id)).collect();
        let mut chosen = Chosen { going: Vec::new(), unclear: Vec::new(), held: Vec::new(), disappearing, tagged };
        for one in found {
            let id = id_of(&one.id);
            if gone.contains(&id) {
                chosen.going.push(one);
            } else if let Some(reason) = reasons.remove(&id) {
                chosen.held.push((one, reason));
            } else if matches!(unwanted, Unwanted::AllButLast(..)) && is_unclear(&taken(&one)) {
                chosen.unclear.push(one);
            }
        }
        Ok((chosen, removals))
    }

    fn named_paths(&self, found: &[Found], ids: &BTreeSet<String>) -> Result<Vec<Disappearing>, Error> {
        let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for snapshot in found.iter().rev() {
            let one = taken(snapshot);
            groups.entry((one.host, one.paths)).or_default().push(snapshot);
        }
        let index = self.whole_index(&mut Vec::new()).index;
        let mut reader = Packs::new(self);
        let mut reports = Vec::new();
        for ((host, paths), group) in groups {
            if !group.iter().any(|one| ids.contains(&one.id)) {
                continue;
            }
            let mut coverage = Coverage::default();
            let mut unreadable = Vec::new();
            // First collect the newest removed copy. Then cross off every surviving name.
            for stays in [false, true] {
                let mut seen = BTreeSet::new();
                for one in group.iter().filter(|one| ids.contains(&one.id) != stays) {
                    if coverage.paths(&mut reader, &index, one.snapshot.tree, id_of(&one.id), stays, &mut seen).is_err() {
                        self.go_on()?;
                        unreadable.push((one.id.clone(), stays));
                    }
                }
            }
            reports.push(coverage.report(host, paths, unreadable));
        }
        Ok(reports)
    }

    fn expiring(
        &self, count: usize, found: &[Found], tagged: &BTreeSet<Id>,
        held: &mut BTreeMap<Id, Held>, reports: &mut Vec<Disappearing>,
    ) -> Result<Vec<Removal>, Error> {
        let now = now();
        let mut groups: BTreeMap<_, Vec<Taken>> = BTreeMap::new();
        let mut snapshots = BTreeMap::new();
        let times = Times::of(found);
        for snapshot in found {
            let one = taken(snapshot);
            if is_later(&one.time, &now) {
                held.insert(one.id, Held::Future);
            }
            snapshots.insert(one.id, &snapshot.snapshot);
            groups.entry((one.host.clone(), one.paths.clone())).or_default().push(one);
        }

        let dates = |one: &Taken| times.dates(now, one);
        let mut faults = Vec::new();
        let packs = self.readable_packs(&mut faults);
        let index = self.index(&packs, &mut faults);
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }

        let mut reader = Packs::new(self);
        let mut removals = Vec::new();
        for ((host, paths), mut group) in groups {
            // While the newest one is marked, nothing goes. Those before it may lack the same without a mark, if others made them. Nor does
            // anything go while rattlic 0.4 or older made the newest, since no backup has compared itself with those yet.
            let not_future = group.iter().rev().filter(|one| !is_later(&one.time, &now));
            let marked: Vec<Id> = not_future.take_while(|one| one.marked).map(|one| one.id).collect();
            let newest = group.iter().rfind(|one| !is_later(&one.time, &now)).map(|one| one.id);
            let is_older = newest.is_some_and(|id| snapshots[&id].by_rattlic && !snapshots[&id].has_judged);
            if !marked.is_empty() {
                group.iter_mut().for_each(|one| one.marked = false);
            }
            let mut old: BTreeSet<Id> = group.iter().filter(|one| is_old(count, dates(one), one, &group)).map(|one| one.id).collect();
            let since = marked.last().map(|first| String::from_utf8_lossy(&snapshots[first].written_time).into_owned());
            let hold = since.map(|since| Held::Incomplete { count: marked.len(), since }).or(is_older.then_some(Held::Older));
            if let (Some(newest), Some(hold), false) = (newest, hold, old.is_empty()) {
                held.insert(newest, hold);
                old.clear();
            }
            let (candidates, staying): (Vec<_>, Vec<_>) = group.into_iter().partition(|one| old.contains(&one.id));

            // A candidate saved by the last look must not help another candidate go.
            let mut coverage = Coverage::default();
            for one in &staying {
                coverage.measure(&mut reader, &index, snapshots[&one.id].tree, None)?;
            }
            let start = removals.len();
            let mut spared = Vec::new();
            for one in candidates.iter().rev() {
                let measured = coverage.measure(&mut reader, &index, snapshots[&one.id].tree, Some(one.id))?;
                match expire(count, dates(one), one, &staying, measured.loss) {
                    Some(planned) => match steps::unless_held(planned, tagged.contains(&one.id)) {
                        Some(removal) => removals.push(removal),
                        None => spared.push(one.id),
                    },
                    None => {
                        spared.push(one.id);
                        held.insert(one.id, Held::Missing(measured));
                    }
                }
            }
            // Keep the original removal order, including on interruption.
            removals[start..].reverse();
            if removals.len() == start {
                coverage = Coverage::default();
            }
            let mut seen = BTreeSet::new();
            for id in spared {
                if !coverage.has_paths() {
                    break;
                }
                coverage.paths(&mut reader, &index, snapshots[&id].tree, id, true, &mut seen)?;
            }
            reports.push(coverage.report(host, paths, Vec::new()));
        }
        Ok(removals)
    }
}
