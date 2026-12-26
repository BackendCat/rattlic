//! The paths that a backup was asked for.

use crate::error::Error;
use crate::open_folder::Identity;
use crate::texts::S_IFMT;
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// Each path from `/`, with what had it when the backup began.
pub(crate) type Requests = BTreeMap<PathBuf, Thing>;

/// Something in a file system, by whatever name. It is not kept open, since a shell's `*` may stand for more files than a program
/// may open. So after it was deleted, another one of the same kind may be taken for it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Thing {
    identity: Identity,
    kind: u32,
}

impl Thing {
    pub(crate) fn of(metadata: &Metadata) -> Thing {
        Thing { identity: Identity::of(metadata), kind: metadata.mode() & S_IFMT }
    }

    /// What has this path now, and not what it leads to.
    pub(crate) fn at(path: &Path) -> io::Result<Thing> {
        Ok(Thing::of(&path.symlink_metadata()?))
    }
}

/// A link among them is refused, since only the link would be saved.
pub(crate) fn requests(paths: &[PathBuf]) -> Result<Requests, Error> {
    let mut requests = Requests::new();
    for path in paths {
        let has_plain_names = path.components().all(|part| part != Component::ParentDir) && !path.as_os_str().is_empty();
        if !has_plain_names {
            return Err(Error::NoPlainPath(path.clone()));
        }
        let here = env::current_dir().map_err(|error| Error::File(PathBuf::from("."), error))?;
        let place: PathBuf = here.join(path).components().collect();
        let failed = |error: io::Error| Error::File(place.clone(), error);
        let metadata = place.symlink_metadata().map_err(failed)?;
        if metadata.is_symlink() {
            return Err(Error::IsLink(place.clone(), fs::canonicalize(&place).map_err(failed)?));
        }
        // A repeated PATH must not erase what had that name when we first looked.
        requests.entry(place).or_insert(Thing::of(&metadata));
    }
    Ok(requests)
}

/// The names that lead to each request, without those that lie in others. One that lies behind a link in another is refused, since
/// only the link would be saved.
pub(crate) fn names_from_top(requests: &Requests) -> Result<Vec<Vec<Vec<u8>>>, Error> {
    let mut outermost: Vec<&Path> = Vec::new();
    // What lies in a folder comes right after it.
    for path in requests.keys() {
        let Some(outer) = outermost.last().filter(|outer| path.starts_with(outer)) else {
            outermost.push(path);
            continue;
        };
        for above in path.ancestors().skip(1).take_while(|above| above != outer) {
            let failed = |error| Error::File(path.clone(), error);
            if above.symlink_metadata().map_err(failed)?.is_symlink() {
                return Err(Error::BehindLink(path.clone(), outer.to_path_buf(), fs::canonicalize(path).map_err(failed)?));
            }
        }
    }
    let names = |path: &Path| path.iter().skip(1).map(|name| name.as_bytes().to_vec()).collect();
    Ok(outermost.into_iter().map(names).collect())
}
