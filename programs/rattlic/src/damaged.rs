use super::{Failure, as_faults, as_unfinished, open, print, quoted, shown};
use std::path::Path;
use store::in_words_exactly;

pub(super) fn run(folder: &Path) -> Result<bool, Failure> {
    let report = open(folder)?.damaged();
    let snapshots = report.snapshots();
    let mut lines = Vec::new();
    if snapshots.found.windows(2).any(|pair| pair[0].snapshot.hostname != pair[1].snapshot.hostname) {
        lines.push("Several hosts share this repository. Paths are compared across hosts. Check the host beside each copy.".to_string());
    }
    let mut count = 0;
    for (path, choice) in report.affected() {
        let source = match choice {
            Some(found) => format!("{}  {}  {}", in_words_exactly(&found.snapshot.time), found.id, quoted(&found.snapshot.hostname)),
            None => "no verified copy".to_string(),
        };
        lines.push(format!("affected: {}  {source}", shown(path)));
        count += 1;
    }
    if count == 0 {
        lines.push("No damaged regular files found in the entries that could be read.".to_string());
    }
    for (path, id, fault) in &report.gaps {
        lines.push(format!("incomplete: {} in {id}: {fault}", shown(path)));
    }
    lines.extend(as_unfinished(&snapshots.unfinished));
    lines.extend(as_faults(&snapshots.faults));
    lines.extend(as_faults(&report.faults));
    let incomplete = !report.gaps.is_empty() || !snapshots.faults.is_empty() || !snapshots.unfinished.is_empty() || report.changed;
    if report.changed {
        lines.push("fault: the repository listing changed during the scan. Run again on a quiet copy.".to_string());
    }
    if incomplete {
        lines.push("The list is incomplete. Other files and newer copies may be hidden.".to_string());
    }
    print(&lines)?;
    Ok(count != 0 || incomplete || !report.faults.is_empty())
}
