//! Forgetting snapshots.

use crate::error::Error;
use crate::folder::{Found, Packs, Repository, Snapshots};
use crate::lock::Sharing;
use crate::loss::{Coverage, Measured};
use crate::maker::now;
use crate::remove::Removed;
use crate::texts::Maker;
use encoding::from_hex;
use repository::{INCOMPLETE, Id};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use steps::{Dates, Removal, Taken, expire, is_later, is_old, is_unclear, these};

/// Which snapshots shall go.
pub enum Unwanted {
    /// Those with these ids, which are given in full.
    These(BTreeSet<String>),
    /// All but the last ones of each group with the same host and paths.
    AllButLast(usize),
}

/// Snapshots, the oldest first.
pub struct Chosen {
    /// Those that go.
    pub going: Vec<Found>,
    /// Those of which nobody can say what group they are in. They stay, unless they were named.
    pub unclear: Vec<Found>,
    pub held: Vec<(Found, Held)>,
}

pub enum Held {
    Future,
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
        let mut reasons = BTreeMap::new();
        let removals = match unwanted {
            Unwanted::These(ids) => {
                if let Some(id) = ids.iter().find(|id| !found.iter().any(|found| found.id == **id)) {
                    return Err(Error::NoSuchSnapshot(id.clone()));
                }
                these(&ids.iter().map(|id| id_of(id)).collect::<Vec<Id>>())
            }
            Unwanted::AllButLast(count) => {
                if let Some(path) = unfinished.into_iter().next() {
                    return Err(Error::UnfinishedSnapshot(path));
                }
                self.expiring(*count, &found, &mut reasons)?
            }
        };
        let gone: BTreeSet<Id> = removals.iter().map(|removal| *removal.id()).collect();
        let mut chosen = Chosen { going: Vec::new(), unclear: Vec::new(), held: Vec::new() };
        for one in found {
            let id = id_of(&one.id);
            if gone.contains(&id) {
                chosen.going.push(one);
            } else if let Some(reason) = reasons.remove(&id) {
                chosen.held.push((one, reason));
            } else if matches!(unwanted, Unwanted::AllButLast(_)) && is_unclear(&taken(&one)) {
                chosen.unclear.push(one);
            }
        }
        Ok((chosen, removals))
    }

    fn expiring(&self, count: usize, found: &[Found], held: &mut BTreeMap<Id, Held>) -> Result<Vec<Removal>, Error> {
        let now = now();
        let mut groups: BTreeMap<_, Vec<Taken>> = BTreeMap::new();
        let mut trees = BTreeMap::new();
        let mut times = BTreeMap::new();
        for snapshot in found {
            let one = taken(snapshot);
            if is_later(&one.time, &now) {
                held.insert(one.id, Held::Future);
            }
            times.insert(one.id, one.time);
            trees.insert(one.id, snapshot.snapshot.tree);
            groups.entry((one.host.clone(), one.paths.clone())).or_default().push(one);
        }

        let dates = |one: &Taken| Dates { now, parent: one.parent.and_then(|id| times.get(&id).copied()) };
        let mut faults = Vec::new();
        let packs = self.readable_packs(&mut faults);
        let index = self.index(&packs, &mut faults);
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }

        let mut reader = Packs::new(self);
        let mut removals = Vec::new();
        for group in groups.into_values() {
            let old: BTreeSet<Id> = group.iter().filter(|one| is_old(count, dates(one), one, &group)).map(|one| one.id).collect();
            let (candidates, staying): (Vec<_>, Vec<_>) = group.into_iter().partition(|one| old.contains(&one.id));

            // A candidate saved by the last look must not help another candidate go.
            let mut coverage = Coverage::default();
            for one in &staying {
                coverage.measure(&mut reader, &index, trees[&one.id], true)?;
            }
            for one in &candidates {
                let measured = coverage.measure(&mut reader, &index, trees[&one.id], false)?;
                match expire(count, dates(one), one, &staying, measured.loss) {
                    Some(removal) => removals.push(removal),
                    None => {
                        held.insert(one.id, Held::Missing(measured));
                    }
                }
            }
        }
        Ok(removals)
    }
}

pub(crate) fn taken(found: &Found) -> Taken {
    let snapshot = &found.snapshot;
    let mut paths = snapshot.paths.clone();
    paths.sort();
    let marked = snapshot.tags.iter().any(|tag| tag.as_slice() == INCOMPLETE.as_bytes());
    Taken { id: id_of(&found.id), time: snapshot.time, parent: snapshot.parent, marked, host: snapshot.hostname.clone(), paths }
}

/// The id of a snapshot that was found, whose digits are therefore right.
fn id_of(digits: &str) -> Id {
    from_hex(digits.as_bytes()).and_then(|bytes| Id::try_from(bytes.as_slice()).ok()).expect("an id has 64 digits")
}
