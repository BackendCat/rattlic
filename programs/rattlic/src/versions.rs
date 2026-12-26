use super::{Failure, ID_DIGITS, LEAST_DIGITS, as_unfinished, digits, is_empty, open, print, quoted, shown};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use store::in_words_exactly;

pub(super) fn run(folder: &Path, paths: &[&Path], read_data: bool, save: Option<(&str, &Path)>) -> Result<bool, Failure> {
    if paths.iter().any(|p| is_empty(p) || p.file_name().is_none() || p.as_os_str().as_bytes().ends_with(b"/")) {
        return Err("give a file path inside the snapshot, as in `find`".to_string().into());
    }
    let repository = open(folder)?;
    let snapshots = repository.snapshots();
    let versions = repository.versions(&snapshots, paths, read_data);
    let mut lines = Vec::new();
    if !read_data {
        lines.push("list based on pack headers only. Use --read-data to verify or --save to recover".to_string());
    }
    let width = digits(&snapshots.ids, LEAST_DIGITS).min(ID_DIGITS);
    for copy in &versions.copies {
        let first = &snapshots.found[copy.first];
        let last = &snapshots.found[copy.last];
        let size = copy.size.map_or("?".to_string(), |bytes| bytes.to_string());
        let state = match (read_data, copy.problem.is_some()) {
            (true, false) if copy.conflicting_sizes() => "conflicting sizes",
            (true, false) => "verified",
            (true, true) => "unreadable",
            (false, false) if !copy.conflicting_sizes() => "present (unchecked)",
            (false, _) => "missing or uncertain",
        };
        lines.push(format!("{}  first {}  last {}  {size} bytes  {state}  {} in {} on {}", copy.id,
            in_words_exactly(&first.snapshot.time), in_words_exactly(&last.snapshot.time), shown(&copy.path),
            &last.id[..width], quoted(&last.snapshot.hostname)));
    }
    if versions.copies.is_empty() {
        lines.push("no readable regular file found at these paths. Try `find` with part of the name".to_string());
    }
    lines.extend(as_unfinished(&snapshots.unfinished));
    lines.extend(versions.faults.iter().map(|fault| format!("fault: {fault}")));
    if !versions.complete && versions.faults.is_empty() && snapshots.unfinished.is_empty() {
        lines.push("fault: the snapshots searched differ from those listed. Some versions may be missing".to_string());
    }
    print(&lines)?;
    let mut failed = !versions.complete;
    if let Some((choice, target)) = save {
        for (id, result) in repository.save_versions(&versions, choice, target)? {
            let line = match result {
                Ok(path) => format!("saved: {id}  {}", shown(&path)),
                Err(error) => {
                    failed = true;
                    format!("missing: {id}  {error}")
                }
            };
            print(&[line]).map_err(|error| format!("{error}. Copies may already be in {}. Check the folder before retrying.", shown(target)))?;
        }
    }
    Ok(failed)
}
