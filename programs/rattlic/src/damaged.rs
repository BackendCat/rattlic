use super::{Failure, as_faults, as_unfinished, open, print, quoted, shown};
use std::env;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use store::in_words_exactly;

pub(super) fn run(folder: &Path, save: Option<(&str, &Path)>) -> Result<bool, Failure> {
    if let Some((digest, target)) = save
        && (digest.len() != super::ID_DIGITS || !digest.bytes().all(|b| b.is_ascii_hexdigit())
            || super::is_empty(target) || target.as_os_str().as_bytes().starts_with(b"--"))
    {
        return Err("give the full printed digest and a new folder after --to".to_string().into());
    }
    let repository = open(folder)?;
    let report = repository.damaged();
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
    let incomplete = !report.gaps.is_empty() || !snapshots.faults.is_empty() || !snapshots.unfinished.is_empty() || report.changed();
    if report.changed() {
        lines.push("fault: the repository listing changed during the scan. Run again on a quiet copy.".to_string());
    }
    if incomplete {
        lines.push("The list is incomplete. Other files and newer copies may be hidden.".to_string());
    }
    if save.is_none() && let Some(digest) = report.selection() {
        let program = env::current_exe().map_err(|error| error.to_string())?;
        let command = match env::var_os("RATTLIC_WRAPPER") {
            Some(wrapper) => format!("RATTLIC={} {}", shown(&program), shown(Path::new(&wrapper))),
            None => shown(&program),
        };
        lines.push("To copy the verified contents by snapshot into a new folder, run in this directory:".to_string());
        lines.push(format!("    {command} damaged --save {digest} --to recovered -- {}", shown(folder)));
    }
    print(&lines)?;
    if let Some((digest, target)) = save {
        let saved = report.save(digest, target)?;
        print(&[format!("saved: {saved} in {}", shown(target))])
            .map_err(|error| format!("{error}. Copies are already in {}.", shown(target)))?;
    }
    Ok(count != 0 || incomplete || !report.faults.is_empty())
}
