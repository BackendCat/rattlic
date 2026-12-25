//! Forgetting snapshots.

use crate::error::Error;
use crate::folder::{Found, Repository, Snapshots};
use crate::lock::Sharing;
use crate::remove::Removed;
use crate::texts::Maker;
use encoding::from_hex;
use repository::Id;
use std::collections::BTreeSet;
use std::time::Duration;
use steps::{Removal, Taken, all_but_last, these};

/// Which snapshots shall go.
pub enum Unwanted {
    /// Those with these ids, which are given in full.
    These(BTreeSet<String>),
    /// All but the last ones of each group with the same host and paths.
    AllButLast(usize),
}

impl Repository {
    /// The snapshots that `forget` would remove, the oldest first. This changes nothing, and so takes no lock.
    pub fn unwanted(&self, unwanted: &Unwanted) -> Result<Vec<Found>, Error> {
        Ok(self.chosen(unwanted)?.0)
    }

    /// Removes these snapshots, and waits until that is so on the disk. What only they needed stays until `prune`. No other thread may
    /// run yet, as for `backup`.
    pub fn forget(&self, unwanted: &Unwanted, renewal: Duration) -> Result<Vec<Found>, Error> {
        let maker = Maker::here().map_err(Error::NoMachine)?;
        let mut removed = Removed::default();
        let ended = self.under_lock(Sharing::Alone, &maker, renewal, |_, _| {}, |lock, watch| {
            let (found, removals) = self.chosen(unwanted)?;
            self.remove(&removals, lock, watch, &mut removed)?;
            Ok(found)
        })?;
        ended.after_removing(removed)
    }

    /// Fails if any snapshot can't be read, since that one might be among the last.
    fn chosen(&self, unwanted: &Unwanted) -> Result<(Vec<Found>, Vec<Removal>), Error> {
        let Snapshots { mut found, faults, .. } = self.snapshots();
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
        found.retain(|found| removals.iter().any(|removal| *removal.id() == id_of(&found.id)));
        Ok((found, removals))
    }
}

fn taken(found: &Found) -> Taken {
    let snapshot = &found.snapshot;
    let mut paths = snapshot.paths.clone();
    paths.sort();
    Taken { id: id_of(&found.id), time: snapshot.time, host: snapshot.hostname.clone(), paths }
}

/// The id of a snapshot that was found, whose digits are therefore right.
fn id_of(digits: &str) -> Id {
    from_hex(digits.as_bytes()).and_then(|bytes| Id::try_from(bytes.as_slice()).ok()).expect("an id has 64 digits")
}
