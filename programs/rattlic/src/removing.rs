//! The commands that remove something: `forget` and `prune`.

use crate::{Failure, LEAST_DIGITS, MOST_LINES, as_faults, chosen, counted, described, digits, open, print, shown};
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;
use store::{Chosen, Held, Kept, LOCK_RENEWAL_SECONDS, Measured, Snapshots, Unwanted, quoted};

/// Has one line for each snapshot that goes. There are ids, or `keep_last` is given, or both.
pub fn forget(folder: &Path, ids: &[&Path], keep_last: Option<&[u8]>, tags: BTreeSet<Vec<u8>>, is_trial: bool) -> Result<bool, Failure> {
    let count = keep_last.map(count).transpose()?;
    let rule: Vec<_> = tags.iter().map(|tag| format!("--keep-tag {} ", quoted(tag))).collect();
    if ids.iter().any(|id| id.as_os_str().len() < LEAST_DIGITS) {
        return Err(format!("name each snapshot by the first {LEAST_DIGITS} digits of its id or more, as `snapshots` prints them").into());
    }
    let repository = open(folder)?;
    let snapshots = repository.snapshots();
    let digits = digits(&snapshots.ids, LEAST_DIGITS);
    let unwanted = match count {
        Some(count) => Unwanted::AllButLast(count, tags, if ids.is_empty() { None } else { Some(full_ids(&snapshots, ids)?) }),
        None => Unwanted::These(full_ids(&snapshots, ids)?),
    };

    let renewal = Duration::from_secs(LOCK_RENEWAL_SECONDS);
    let chosen = if is_trial { repository.unwanted(&unwanted)? } else { repository.forget(&unwanted, renewal)? };
    let Chosen { going: found, unclear, held, disappearing, damaged, tagged } = chosen;
    let what = if is_trial { "would be removed" } else { "removed" };
    let mut lines: Vec<String> = found.iter().map(|found| format!("{what}: {}", described(found, digits))).collect();
    if damaged {
        lines.insert(0, format!("warning: some copies counted here may be damaged. Run rattlic check --read-data -- {} first", shown(folder)));
    }
    for id in tagged {
        lines.push(format!("held by tag: {}", &id[..digits]));
    }
    if disappearing.iter().any(|group| group.matched_short_paths) {
        lines.push("warning: matched shorter paths. If you used restic backup ., check the original paths. Even a zero count can miss files".to_string());
    }
    let mut lost = false;
    let mut uncertain = false;
    for group in disappearing {
        let known = group.unreadable.is_empty() && group.differing.is_empty();
        if known && group.files.is_empty() {
            continue;
        }
        let paths: Vec<_> = group.paths.iter().map(|path| quoted(path)).collect();
        let which = format!("for {} on {}", paths.join(" "), quoted(&group.host));
        if known {
            lines.push(format!("disappearing: {} {which}", counted(group.files.len(), "file")));
        } else {
            uncertain = true;
            lines.push(format!("disappearing: count unknown {which}"));
            for id in &group.differing {
                lines.push(format!("disappearing: names differ in snapshot {}. Some paths may stay or be missing from this list", &id[..digits]));
            }
            for (id, stays) in &group.unreadable {
                let why = if *stays { "some files listed may stay" } else { "some files or newer copies may be missing from this list" };
                lines.push(format!("disappearing: unreadable listing in {}. {why}", &id[..digits]));
            }
        }
        lost |= !group.files.is_empty();
        let limit = if is_trial { group.files.len() } else { MOST_LINES };
        for (path, id) in group.files.iter().take(limit) {
            lines.push(format!("last in this group: {}  {}", &id[..digits], shown(path)));
        }
        if group.files.len() > limit {
            lines.push(format!("and {} more in this group", group.files.len() - limit));
        }
    }
    if !lost && !uncertain {
        lines.push("disappearing: 0 files in all groups".to_string());
    }
    if !is_trial && lost {
        lines.push(format!("These snapshot ids are gone. Before prune, restic recover -r {} can bring files back in a new snapshot", shown(folder)));
    }
    if !unclear.is_empty() {
        let why = "since their host or paths are no UTF-8, so nobody can tell which ones belong together";
        lines.push(format!("{}, {why}. Name the ones that shall go", stay(unclear.len(), "snapshot")));
    }
    let mut kept = Vec::new();
    for (one, reason) in &held {
        let paths: Vec<_> = one.snapshot.paths.iter().map(|path| quoted(path)).collect();
        let command = format!("rattlic backup -- {} {}", shown(folder), paths.join(" "));
        let none_goes = format!("none goes for {} on {}", paths.join(" "), quoted(&one.snapshot.hostname));
        let why = match reason {
            Held::Incomplete { count, since } => {
                let why = format!("{} since {since}", counted(*count, "incomplete snapshot"));
                let advice = "Run this backup there to see each gap and the command to accept them all";
                lines.push(format!("{none_goes}: {why}, and the disk fills up. {advice}:\n    {command}"));
                continue;
            }
            Held::Older => {
                let why = "rattlic 0.4 or older made the last snapshot, and may have left something out without a mark";
                lines.push(format!("{none_goes}: {why}. A backup with this version there finds that out:\n    {command}"));
                lines.push("if that computer is gone, look what the last one lacks, and remove older ones by their ids".to_string());
                continue;
            }
            Held::Elsewhere => {
                let why = "the last snapshot was copied or rewritten, or rests on such a one, so it may never have been compared with what is here";
                lines.push(format!("{none_goes}: {why}. Back up these paths into this repository, then forget again:\n    {command}"));
                continue;
            }
            Held::Future => "it is from the future, so check the clock".to_string(),
            Held::Unchecked(path) => {
                let why = "The latest backup has no gap check. Check the source before removing snapshot";
                kept.push(format!("kept: {}  No replacement for {}. {why} {}", described(one, digits), shown(path), one.id));
                continue;
            }
            Held::Missing(Measured { loss, examples }) => {
                let examples: Vec<_> = examples.iter().map(|path| shown(path)).collect();
                format!("{} of {} files ({} of {} bytes) would be lost, as from {}",
                    loss.lost_files, loss.files, loss.lost_bytes, loss.bytes, examples.join(", "))
            }
        };
        kept.push(format!("kept: {}  {why}. To remove it: rattlic forget -- {} {}", described(one, digits), shown(folder), one.id));
    }
    let more = kept.len().saturating_sub(MOST_LINES);
    let is_all_done = kept.is_empty();
    lines.extend(kept.into_iter().take(MOST_LINES));
    if more > 0 {
        lines.push(format!("and {more} more kept. They are named once these are gone"));
    }
    let end = format!("{} {what}", counted(found.len(), "snapshot"));
    lines.push(end.clone());
    if is_trial && let Some(count) = count {
        lines.push("This list holds only until the next backup. Check again after any change to the repository.".to_string());
        if !found.is_empty() {
            let ids: Vec<_> = found.iter().map(|one| one.id.as_str()).collect();
            lines.push("To remove just these, if the same rule still chooses each of them and all packs can be read:".to_string());
            lines.push(format!("    rattlic forget --keep-last {count} {}-- {} {}", rule.concat(), shown(folder), ids.join(" ")));
        }
    }
    if !is_trial && !found.is_empty() {
        lines.push("what only they needed is still there: `rattlic prune` removes the packs that hold nothing else".to_string());
    }
    // They are gone by now, so whoever reads only the error must learn how it ended.
    let changed = !is_trial && !found.is_empty();
    print(&lines).map_err(|error| Failure::report(format!("{error}\nthis is about the report. The end was: {end}"), changed))?;
    Ok(!is_all_done)
}

/// Says what went, and how much room that gives.
pub fn prune(folder: &Path, is_trial: bool) -> Result<bool, Failure> {
    let repository = open(folder)?;
    let pruned = if is_trial { repository.prunable()? } else { repository.prune(Duration::from_secs(LOCK_RENEWAL_SECONDS))? };
    let what = if is_trial { "would be removed" } else { "removed" };
    let went = format!("{} and {}", counted(pruned.packs.files, "pack"), counted(pruned.index_files.files, "index file"));
    let removed = pruned.packs.bytes + pruned.index_files.bytes;
    let change = match (removed.checked_sub(pruned.written), is_trial) {
        (Some(freed), true) => format!("{freed} bytes would be free"),
        (Some(freed), false) => format!("{freed} bytes are free"),
        // New index files may be larger than all that goes.
        (None, true) => format!("and the repository would grow by {} bytes", pruned.written - removed),
        (None, false) => format!("and the repository grew by {} bytes", pruned.written - removed),
    };
    let end = format!("{went} {what}, {change}");
    let mut lines: Vec<String> = as_faults(&pruned.faults).map(|line| format!("{line}. No index file names it. {WAY_OUT}")).collect();
    let Kept { files, bytes } = pruned.copies;
    if files > 0 {
        let what = "that no index file names, with copies of something needed, as a killed backup leaves them";
        lines.push(format!("{} with {bytes} bytes {what}. {WAY_OUT}", stay(files, "pack")));
    }
    if pruned.unneeded > 0 {
        lines.push(format!("{} bytes that no snapshot needs stay, in packs that also hold something needed", pruned.unneeded));
    }
    lines.push(end.clone());
    let changed = !is_trial && (pruned.packs.files > 0 || pruned.index_files.files > 0 || pruned.written > 0);
    print(&lines).map_err(|error| Failure::report(format!("{error}\nthis is about the report. The end was: {end}"), changed))?;
    Ok(!pruned.faults.is_empty())
}

/// restic reads each pack that it relies on then, and knows which copies are good.
const WAY_OUT: &str = "If `restic check --read-data` finds no fault, `restic prune` removes such packs";

fn stay(count: usize, what: &str) -> String {
    format!("{}: {}", if count == 1 { "this stays" } else { "these stay" }, counted(count, what))
}

fn count(text: &[u8]) -> Result<usize, String> {
    let count = str::from_utf8(text).ok().and_then(|text| text.parse().ok());
    count.filter(|count| *count > 0).ok_or_else(|| "`--keep-last` takes a number from 1 on".to_string())
}

fn full_ids(snapshots: &Snapshots, ids: &[&Path]) -> Result<BTreeSet<String>, String> {
    let mut full = BTreeSet::new();
    for id in ids {
        full.insert(chosen(snapshots, id.as_os_str().as_bytes(), None)?.id.clone());
    }
    Ok(full)
}
