//! The commands that remove something: `forget` and `prune`.

use crate::{Failure, LEAST_DIGITS, chosen, counted, described, digits, open, print};
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;
use store::{LOCK_RENEWAL_SECONDS, Snapshots, Unwanted};

/// Has one line for each snapshot that goes. Either there are ids, or `keep_last` is given.
pub fn forget(folder: &Path, ids: &[&Path], keep_last: Option<&[u8]>, is_trial: bool) -> Result<bool, Failure> {
    let count = keep_last.map(count).transpose()?;
    if ids.iter().any(|id| id.as_os_str().len() < LEAST_DIGITS) {
        return Err(format!("name each snapshot by the first {LEAST_DIGITS} digits of its id or more, as `snapshots` prints them").into());
    }
    let repository = open(folder)?;
    let snapshots = repository.snapshots();
    let digits = digits(&snapshots.ids, LEAST_DIGITS);
    let unwanted = match count {
        Some(count) => Unwanted::AllButLast(count),
        None => Unwanted::These(full_ids(&snapshots, ids)?),
    };

    let found = if is_trial { repository.unwanted(&unwanted)? } else { repository.forget(&unwanted, Duration::from_secs(LOCK_RENEWAL_SECONDS))? };
    let what = if is_trial { "would be removed" } else { "removed" };
    let mut lines: Vec<String> = found.iter().map(|found| format!("{what}: {}", described(found, digits))).collect();
    let end = format!("{} {what}", counted(found.len(), "snapshot"));
    lines.push(end.clone());
    if !is_trial && !found.is_empty() {
        lines.push("what only they needed is still there, and `rattlic prune` removes it".to_string());
    }
    // They are gone by now, so whoever reads only the error must learn how it ended.
    print(&lines).map_err(|error| format!("{error}\nthis is about the report. The end was: {end}"))?;
    Ok(false)
}

/// Says what went, and how much room that gives.
pub fn prune(folder: &Path, is_trial: bool) -> Result<bool, Failure> {
    let repository = open(folder)?;
    let pruned = if is_trial { repository.prunable()? } else { repository.prune(Duration::from_secs(LOCK_RENEWAL_SECONDS))? };
    let what = if is_trial { "would be removed" } else { "removed" };
    let went = format!("{} and {}", counted(pruned.packs.files, "pack"), counted(pruned.index_files.files, "index file"));
    let freed = (pruned.packs.bytes + pruned.index_files.bytes).saturating_sub(pruned.written);
    let end = format!("{went} {what}, {freed} bytes {}", if is_trial { "would be free" } else { "are free" });
    let mut lines = Vec::new();
    if pruned.unneeded > 0 {
        lines.push(format!("{} bytes that no snapshot needs stay, in packs that also hold something needed", pruned.unneeded));
    }
    lines.push(end.clone());
    print(&lines).map_err(|error| format!("{error}\nthis is about the report. The end was: {end}"))?;
    Ok(false)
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
