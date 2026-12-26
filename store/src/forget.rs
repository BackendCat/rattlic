//! Forgetting snapshots.

use crate::error::{Error, hex};
use crate::folder::{Found, Packs, Repository, Snapshots};
use crate::history::{Times, id_of, taken};
use crate::lock::Sharing;
use crate::loss::{Coverage, Measured};
use crate::maker::now;
use crate::remove::Removed;
use crate::search::Others;
use crate::texts::Maker;
use repository::{Id, Pack};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use steps::{Removal, Taken, expire, is_later, is_old, is_unclear, these};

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
                self.expiring(*count, &found, &mut reasons).map_err(with_way_out)?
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

    /// The loss estimate never opens packs that hold only file data, so a missing one has to be noticed by its name.
    fn check_pack_names(&self, packs: &[Pack]) -> Result<(), Error> {
        let present: BTreeSet<_> = self.present_packs()?.into_iter().collect();
        if let Some(pack) = packs.iter().find(|pack| !present.contains(&pack.id)) {
            return Err(Error::Gone(self.pack_path(&pack.id)));
        }
        Ok(())
    }

    fn expiring(&self, count: usize, found: &[Found], held: &mut BTreeMap<Id, Held>) -> Result<Vec<Removal>, Error> {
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
        self.check_pack_names(&packs)?;

        let mut reader = Packs::new(self);
        let mut removals = Vec::new();
        for mut group in groups.into_values() {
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
                let measured = coverage.measure(&mut reader, &index, snapshots[&one.id].tree, true);
                measured.map_err(|error| in_snapshot(&one.id, error))?;
            }
            for one in &candidates {
                let measured = coverage.measure(&mut reader, &index, snapshots[&one.id].tree, false);
                let measured = measured.map_err(|error| in_snapshot(&one.id, error))?;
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

/// How a job that runs every night gets on again after a loss that nobody can undo.
fn with_way_out(error: Error) -> Error {
    let advice = match &error {
        Error::Gone(_) => "None expires until this is repaired. If another copy of the repository has this pack, put it back. If not, run \
            `restic repair index`, then `rattlic backup` for each set of paths, which saves again what the sources still have",
        Error::InSnapshots(..) => "None expires until this is repaired. `restic repair index` helps if an index file was lost, and a new \
            `rattlic backup` of the same paths saves again what the sources still have. If this stays, that snapshot can't be whole any more: \
            restore what is left of it, then remove it with `rattlic forget REPOSITORY ID`",
        _ => return error,
    };
    Error::Advised(Box::new(error), advice.to_string())
}

/// Says which snapshot can't be whole, since only its id lets it be removed.
fn in_snapshot(id: &Id, error: Error) -> Error {
    match error {
        Error::Unlisted(..) => Error::InSnapshots(hex(id), Others { count: 0, is_exact: true }, Box::new(error)),
        _ => error,
    }
}
