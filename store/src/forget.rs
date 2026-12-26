//! Forgetting snapshots.

use crate::error::Error;
use crate::folder::{Found, Repository, Snapshots};
use crate::lock::Sharing;
use crate::remove::Removed;
use crate::texts::Maker;
use encoding::from_hex;
use repository::{INCOMPLETE, Id};
use std::collections::BTreeSet;
use std::time::Duration;
use steps::{Removal, Taken, all_but_last, is_unclear, these};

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
        let Snapshots { found, faults, .. } = self.snapshots();
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }
        let removals = match unwanted {
            Unwanted::These(ids) => {
                if let Some(id) = ids.iter().find(|id| !found.iter().any(|found| found.id == **id)) {
                    return Err(Error::NoSuchSnapshot(id.clone()));
                }
                these(&ids.iter().map(|id| id_of(id)).collect::<Vec<Id>>())
            }
            Unwanted::AllButLast(count) => all_but_last(*count, &found.iter().map(taken).collect::<Vec<Taken>>()),
        };
        let gone: BTreeSet<Id> = removals.iter().map(|removal| *removal.id()).collect();
        let (going, staying): (Vec<Found>, Vec<Found>) = found.into_iter().partition(|found| gone.contains(&id_of(&found.id)));
        let is_grouped = matches!(unwanted, Unwanted::AllButLast(_));
        let unclear = staying.into_iter().filter(|found| is_grouped && is_unclear(&taken(found))).collect();
        Ok((Chosen { going, unclear }, removals))
    }
}

fn taken(found: &Found) -> Taken {
    let snapshot = &found.snapshot;
    let mut paths = snapshot.paths.clone();
    paths.sort();
    let marked = snapshot.tags.iter().any(|tag| tag.as_slice() == INCOMPLETE.as_bytes());
    Taken { id: id_of(&found.id), time: snapshot.time, marked, host: snapshot.hostname.clone(), paths }
}

/// The id of a snapshot that was found, whose digits are therefore right.
fn id_of(digits: &str) -> Id {
    from_hex(digits.as_bytes()).and_then(|bytes| Id::try_from(bytes.as_slice()).ok()).expect("an id has 64 digits")
}
