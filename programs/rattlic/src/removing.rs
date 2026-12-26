//! The commands that remove something: `forget` and `prune`.

use crate::{Failure, LEAST_DIGITS, as_faults, chosen, counted, described, digits, open, print};
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;
use store::{Chosen, Held, Kept, LOCK_RENEWAL_SECONDS, Snapshots, Unwanted, quoted};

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

    let renewal = Duration::from_secs(LOCK_RENEWAL_SECONDS);
    let chosen = if is_trial { repository.unwanted(&unwanted)? } else { repository.forget(&unwanted, renewal)? };
    let Chosen { going: found, unclear, held } = chosen;
    let what = if is_trial { "would be removed" } else { "removed" };
    let mut lines: Vec<String> = found.iter().map(|found| format!("{what}: {}", described(found, digits))).collect();
    if !unclear.is_empty() {
        let why = "since their host or paths are no UTF-8, so nobody can tell which ones belong together";
        lines.push(format!("{}, {why}. Name the ones that shall go", stay(unclear.len(), "snapshot")));
    }
    let path = folder.as_os_str().as_bytes();
    let separator = if path.starts_with(b"--") { "-- " } else { "" };
    let command = format!("rattlic forget {separator}{}", quoted(path));
    let mut kept = 0;
    for (one, reason) in &held {
        let why = match reason {
            Held::Incomplete { count, since } => {
                let paths: Vec<_> = one.snapshot.paths.iter().map(|path| quoted(path)).collect();
                let separator = if path.starts_with(b"--") || paths.iter().any(|p| p.starts_with("--")) { "-- " } else { "" };
                let how_many = counted(*count, "incomplete snapshot");
                let host = quoted(&one.snapshot.hostname);
                let command = format!("rattlic backup --accept-missing {} {separator}{} {}", one.id, quoted(path), paths.join(" "));
                lines.push(format!("{how_many} since {since} on {host}. Nothing expires in this group. Restore access and back up again. If the gaps in the latest marked snapshot are intended, run {command}"));
                continue;
            }
            _ if kept >= 5 => {
                kept += 1;
                continue;
            }
            Held::Future => "dated in the future, check the clock".to_string(),
            Held::Missing(measured) => {
                let loss = measured.loss;
                let names: Vec<_> = measured.examples.iter().map(|path| quoted(path.as_os_str().as_bytes())).collect();
                format!("{} of {} files ({} of {} bytes) missing, including {}",
                    loss.lost_files, loss.files, loss.lost_bytes, loss.bytes, names.join(", "))
            }
        };
        kept += 1;
        lines.push(format!("kept: {}  {why}. To remove it: {command} {}", described(one, digits), one.id));
    }
    if kept > 5 {
        lines.push(format!("{} more kept. Run again after reviewing those above", kept - 5));
    }
    let end = format!("{} {what}", counted(found.len(), "snapshot"));
    lines.push(end.clone());
    if !is_trial && !found.is_empty() {
        lines.push("what only they needed is still there: `rattlic prune` removes the packs that hold nothing else".to_string());
    }
    // They are gone by now, so whoever reads only the error must learn how it ended.
    print(&lines).map_err(|error| format!("{error}\nthis is about the report. The end was: {end}"))?;
    Ok(kept > 0)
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
    print(&lines).map_err(|error| format!("{error}\nthis is about the report. The end was: {end}"))?;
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
