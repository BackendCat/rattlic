//! Forgetting snapshots.

use crate::error::{Error, hex};
use crate::quoted::quoted;
use crate::folder::{Found, Names, Packs, Repository, Snapshots};
use crate::history::{Times, id_of, taken};
use crate::lock::Sharing;
use crate::loss::{Coverage, Disappearing, Measured};
use crate::maker::now;
use crate::remove::Removed;
use crate::search::Others;
use crate::texts::Maker;
use repository::{Content, Id, Index, Pack, open_tree};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use steps::{Removal, Taken, expire, is_later, is_old, is_unclear, these};

/// Which snapshots shall go.
pub enum Unwanted {
    /// Those with these ids, which are given in full.
    These(BTreeSet<String>),
    /// All but the last ones of each group with the same host and paths. With ids, which are given in full, just these go, and none
    /// if the rule does not choose each of them.
    AllButLast(usize, BTreeSet<Vec<u8>>, Option<BTreeSet<String>>),
}

/// Snapshots, the oldest first.
pub struct Chosen {
    /// Those that go.
    pub going: Vec<Found>,
    /// Those of which nobody can say what group they are in. They stay, unless they were named.
    pub unclear: Vec<Found>,
    pub damaged: bool,
    pub tagged: Vec<String>,
    pub disappearing: Vec<Disappearing>,
    pub held: Vec<(Found, Held)>,
}

pub enum Held {
    Future,
    Incomplete { count: usize, since: String },
    /// Made by rattlic 0.4 or older, which did not always say what it lacked.
    Older,
    /// Copied or rewritten, so its comparison for gaps was not with this repository.
    Elsewhere,
    Missing(Measured),
    Unchecked(PathBuf),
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
            let (chosen, removals, listing) = self.chosen(unwanted)?;
            // A copy can still be in the page cache. Do not commit the loss of an
            // older snapshot before the replacements and their dependencies are durable.
            if matches!(unwanted, Unwanted::AllButLast(..)) && !removals.is_empty() {
                self.sync_found()?;
            }
            // A name that was left out before must not show up only when something is gone.
            if !removals.is_empty() && self.snapshot_names()? != listing {
                return Err(Error::UnsureSnapshots);
            }
            names.extend(removals.iter().map(|removal| *removal.id()));
            self.remove(&removals, lock, watch, &mut removed)?;
            Ok(chosen)
        })?;
        // They go in this order.
        names.truncate(removed.files);
        ended.after_removing().map_err(|error| Error::ForgetStopped(names, Box::new(error)))
    }

    /// Fails if any snapshot can't be read, since that one might be among the last.
    fn chosen(&self, unwanted: &Unwanted) -> Result<(Chosen, Vec<Removal>, Names), Error> {
        let (Snapshots { found, faults, unfinished, .. }, listing) = self.listed_snapshots();
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }
        // One that is left out can be the incomplete one that holds its group.
        if self.snapshot_names()? != listing {
            return Err(Error::UnsureSnapshots);
        }
        let mut damaged = false;
        let mut tagged = BTreeSet::new();
        let mut disappearing = Vec::new();
        let mut reasons = BTreeMap::new();
        let removals = match unwanted {
            Unwanted::These(ids) => {
                if let Some(id) = ids.iter().find(|id| !found.iter().any(|found| found.id == **id)) {
                    return Err(Error::NoSuchSnapshot(id.clone()));
                }
                (disappearing, damaged) = self.named_paths(&found, ids)?;
                these(&ids.iter().map(|id| id_of(id)).collect::<Vec<Id>>())
            }
            Unwanted::AllButLast(count, tags, only) => {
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
                let mut removals =
                    self.expiring(*count, &found, &tagged, &mut reasons, &mut disappearing).map_err(crate::prune::with_way_out)?;
                if let Some(only) = only {
                    let by_rule: BTreeSet<_> = removals.iter().map(|removal| hex(removal.id())).collect();
                    let others: Vec<_> = only.difference(&by_rule).cloned().collect();
                    if !others.is_empty() {
                        return Err(Error::NotChosen(others));
                    }
                    removals.retain(|removal| only.contains(&hex(removal.id())));
                    (disappearing, damaged) = self.named_paths(&found, only)?;
                }
                removals
            }
        };
        let gone: BTreeSet<Id> = removals.iter().map(|removal| *removal.id()).collect();
        let tagged = tagged.iter().map(|id| hex(id)).collect();
        let mut chosen = Chosen { going: Vec::new(), unclear: Vec::new(), held: Vec::new(), disappearing, damaged, tagged };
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
        Ok((chosen, removals, listing))
    }

    /// Check even packs that contain only file data. A directory or a short copy can have the right name.
    fn check_indexed_packs(&self, packs: &[Pack]) -> Result<(), Error> {
        let present: BTreeSet<_> = self.present_packs()?.into_iter().collect();
        if let Some(pack) = packs.iter().find(|pack| !present.contains(&pack.id)) {
            return Err(Error::Gone(self.pack_path(&pack.id)));
        }
        let mut reader = Packs::new(self);
        for pack in packs {
            reader.check_pack_length(pack)?;
        }
        Ok(())
    }

    fn named_paths(&self, found: &[Found], ids: &BTreeSet<String>) -> Result<(Vec<Disappearing>, bool), Error> {
        let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for snapshot in found.iter().rev() {
            let one = taken(snapshot);
            groups.entry((one.host, one.paths)).or_default().push(snapshot);
        }
        let mut faults = Vec::new();
        let packs = self.readable_packs(&mut faults);
        let missing = self.check_indexed_packs(&packs).is_err();
        let whole = self.with_unlisted(packs, &mut faults);
        let index = whole.index;
        let damaged = missing || !faults.is_empty() || !whole.unread.is_empty();
        let mut reader = Packs::new(self);
        let mut reports = Vec::new();
        for ((host, paths), group) in groups {
            if !group.iter().any(|one| ids.contains(&one.id)) {
                continue;
            }
            reports.push(self.group_paths(&mut reader, &index, host, paths, &group, |one| ids.contains(&one.id))?);
        }
        let damaged = damaged || reports.iter().any(|report| report.missing_data || !report.unreadable.is_empty());
        Ok((reports, damaged))
    }

    /// Newest first. Compare the same names across writers, but report the spelling that restore takes.
    fn group_paths(
        &self, reader: &mut Packs, index: &Index, host: Vec<u8>, paths: Vec<Vec<u8>>,
        group: &[&Found], goes: impl Fn(&Found) -> bool,
    ) -> Result<Disappearing, Error> {
        let mut coverage = Coverage::default();
        let mut unreadable = Vec::new();
        let mut matched_short_paths = false;
        let mut differing = Vec::new();
        // First collect the newest removed copy. Then cross off every surviving name.
        for stays in [false, true] {
            // A shared tree can be rooted differently in two snapshots.
            let mut visited = BTreeMap::new();
            for one in group.iter().filter(|one| goes(one) != stays) {
                let aliases = self.aliases(one, index).unwrap_or_else(|| {
                    differing.push(one.id.clone());
                    Vec::new()
                });
                matched_short_paths |= !aliases.is_empty();
                let seen = visited.entry(aliases.clone()).or_default();
                if coverage.paths(reader, index, one.snapshot.tree, id_of(&one.id), stays, seen, &aliases).is_err() {
                    self.go_on()?;
                    unreadable.push((one.id.clone(), stays));
                }
            }
        }
        let mut report = coverage.report(host, paths);
        report.unreadable = unreadable;
        report.matched_short_paths = matched_short_paths;
        report.differing = differing;
        Ok(report)
    }

    /// Restic can save /home/ada/photos as /ada/photos or /photos. A bare dot has no such prefix.
    fn aliases(&self, one: &Found, index: &Index) -> Option<Vec<(PathBuf, PathBuf)>> {
        let mut aliases = Vec::new();
        if one.snapshot.by_rattlic {
            return Some(aliases);
        }
        let mut used = BTreeMap::new();
        for bytes in &one.snapshot.paths {
            let full = Path::new(OsStr::from_bytes(bytes));
            let mut end = full.strip_prefix("/").ok()?;
            loop {
                let short = Path::new("/").join(end);
                match self.top(one, &short, index) {
                    Ok(_) => {
                        if used.insert(short.clone(), full).is_some_and(|other| other != full) {
                            return None;
                        }
                        if short != full {
                            aliases.push((short, full.to_path_buf()));
                        }
                        break;
                    }
                    Err(Error::NoSuchPath(_)) => {
                        let mut parts = end.components();
                        parts.next()?;
                        end = parts.as_path();
                        if end.as_os_str().is_empty() {
                            return None;
                        }
                    }
                    Err(_) => return None,
                }
            }
        }

        // A backup of dot can have a child named like the source. Every branch
        // must lead to a requested root, and nested matches must agree.
        let mut parents = BTreeSet::new();
        for (short, full) in &used {
            for parent in short.ancestors().skip(1) {
                if let Some(base) = used.get(parent) {
                    if base.join(short.strip_prefix(parent).ok()?) != *full {
                        return None;
                    }
                    break;
                }
                parents.insert(parent);
            }
        }
        let mut reader = Packs::new(self);
        let mut waiting = vec![(PathBuf::from("/"), one.snapshot.tree)];
        while let Some((folder, tree)) = waiting.pop() {
            if used.contains_key(&folder) {
                continue;
            }
            for node in open_tree(&mut reader, index, &tree).ok()?.nodes {
                let child = folder.join(OsStr::from_bytes(&node.name));
                if used.contains_key(&child) {
                    continue;
                }
                let Content::Folder(id) = node.content else { return None };
                if !parents.contains(child.as_path()) {
                    return None;
                }
                waiting.push((child, id));
            }
        }
        Some(aliases)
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
            snapshots.insert(one.id, snapshot);
            groups.entry((one.host.clone(), one.paths.clone())).or_default().push(one);
        }

        let dates = |one: &Taken| times.dates(now, one);
        let mut faults = Vec::new();
        let packs = self.readable_packs(&mut faults);
        let index = self.index(&packs, &mut faults);
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }
        self.check_indexed_packs(&packs).map_err(|error| match error {
            Error::Gone(_) => Error::Advised(Box::new(error), "No snapshot expires until this is repaired. If another copy has this pack, \
                put it back. Otherwise run `restic repair index`, then `rattlic backup` for each set of paths to save what remains".to_string()),
            _ => error,
        })?;

        let mut reader = Packs::new(self);
        let mut removals = Vec::new();
        for ((host, paths), mut group) in groups {
            // While the newest one is marked, nothing goes. Those before it may lack the same without a mark, if others made them. Nor does
            // anything go while rattlic 0.4 or older made the newest, since no backup has compared itself with those yet.
            let not_future = group.iter().rev().filter(|one| !is_later(&one.time, &now));
            let marked: Vec<Id> = not_future.take_while(|one| one.marked).map(|one| one.id).collect();
            let newest = group.iter().rfind(|one| !is_later(&one.time, &now)).map(|one| one.id);
            let checked = newest.is_some_and(|id| snapshots[&id].has_judged());
            let is_elsewhere = newest.is_some_and(|id| snapshots[&id].from_elsewhere && snapshots[&id].snapshot.has_judged);
            let is_older = newest.is_some_and(|id| snapshots[&id].snapshot.by_rattlic && !snapshots[&id].snapshot.has_judged);
            if !marked.is_empty() {
                group.iter_mut().for_each(|one| one.marked = false);
            }
            let mut old: BTreeSet<Id> = group.iter().filter(|one| is_old(count, dates(one), one, &group)).map(|one| one.id).collect();
            let since = marked.last().map(|first| String::from_utf8_lossy(&snapshots[first].snapshot.written_time).into_owned());
            let hold = since.map(|since| Held::Incomplete { count: marked.len(), since }).or(is_older.then_some(Held::Older)).or(is_elsewhere.then_some(Held::Elsewhere));
            if let (Some(newest), Some(hold), false) = (newest, hold, old.is_empty()) {
                held.insert(newest, hold);
                old.clear();
            }
            let members: Vec<_> = group.iter().rev().map(|one| snapshots[&one.id]).collect();
            let (candidates, staying): (Vec<_>, Vec<_>) = group.into_iter().partition(|one| old.contains(&one.id));

            // A candidate saved by the last look must not help another candidate go.
            // Nor may one that does not count: what it alone has can go with it later. It is read all the same, since a fault in it stops all.
            let mut coverage = Coverage::default();
            let mut uncounted = Coverage::default();
            let counts = |one: &Taken| !one.marked && !is_later(&one.time, &now);
            for one in &staying {
                let cover = if counts(one) { &mut coverage } else { &mut uncounted };
                cover.measure(&mut reader, &index, snapshots[&one.id].snapshot.tree, None)
                    .map_err(|error| in_snapshot(&one.id, error))?;
            }
            let start = removals.len();
            let mut spared = Vec::new();
            for one in candidates.iter().rev() {
                let measured = coverage.measure(&mut reader, &index, snapshots[&one.id].snapshot.tree, Some(one.id))
                    .map_err(|error| in_snapshot(&one.id, error))?;
                match expire(count, dates(one), one, &staying, measured.loss) {
                    Some(planned) => {
                        let path = coverage.uncovered.take();
                        let reviewed = steps::after_review(planned, checked, path.is_some());
                        if reviewed.is_none() && let Some(path) = path {
                            held.insert(one.id, Held::Unchecked(path));
                        }
                        match reviewed.and_then(|plan| steps::unless_held(plan, tagged.contains(&one.id))) {
                            Some(removal) => removals.push(removal),
                            None => spared.push(one.id),
                        }
                    }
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
            } else if members.iter().any(|one| !one.snapshot.by_rattlic) {
                // A relative name must never provide cover in the loss estimate above.
                drop(coverage);
                let gone: BTreeSet<_> = removals[start..].iter().map(|one| *one.id()).collect();
                reports.push(self.group_paths(&mut reader, &index, host, paths, &members, |one| gone.contains(&id_of(&one.id)))?);
                continue;
            }
            let mut seen = BTreeSet::new();
            for id in staying.iter().filter(|one| !counts(one)).map(|one| one.id).chain(spared) {
                if !coverage.has_paths() {
                    break;
                }
                coverage.paths(&mut reader, &index, snapshots[&id].snapshot.tree, id, true, &mut seen, &[])?;
            }
            reports.push(coverage.report(host, paths));
        }
        // Also in a trial. A real run holds the exclusive lock through the last unlink.
        if !removals.is_empty() {
            self.verify_before_expiry(&packs)?;
        }
        Ok(removals)
    }
}

/// Even after rebuilding the index and backing up again, an older snapshot can need a piece no source has.
fn in_snapshot(id: &Id, error: Error) -> Error {
    match error {
        Error::Unlisted(..) => {
            let cause = Error::InSnapshots(hex(id), Others { count: 0, is_exact: true }, Box::new(error));
            Error::Advised(Box::new(cause), "If an index file was lost, run `restic repair index`. Back up the same paths again with \
                `rattlic backup`. If the piece is still missing, restore what remains before considering `rattlic forget REPOSITORY ID`".to_string())
        }
        _ => error,
    }
}
