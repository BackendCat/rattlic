//! Linux attributes on pinned files. Never address a symlink through its name.

use crate::open_folder::done;
use crate::path_text::path_text;
use repository::Attribute;
use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::linux;

const ACCESS: &[u8] = b"system.posix_acl_access";
const DEFAULT: &[u8] = b"system.posix_acl_default";
/// What SELinux may do with a file. The system gives one to each new file.
pub(crate) const LABEL: &[u8] = b"security.selinux";
const ENODATA: i32 = 61;
const ENOTSUP: i32 = 95;

/// Clear both inherited ACLs on the new outer folder before it has children.
/// The saved default ACLs go on only after the last child has been created. `may_have_none` says that the file system is
/// of a kind that may have no access lists at all, so that it is enough if it says so.
pub(crate) fn clear_inherited(file: &File, may_have_none: bool) -> io::Result<()> {
    let fd = file.as_raw_fd() as u32;
    for attribute in [DEFAULT, ACCESS] {
        let name = path_text(attribute)?;
        // A failed lookup alone is no evidence that a default list cannot be inherited.
        let cleared = match done(linux::fremovexattr(fd, &name)) {
            Ok(()) => true,
            Err(error) if error.raw_os_error() == Some(ENODATA) => true,
            Err(error) if error.raw_os_error() == Some(ENOTSUP) => false,
            Err(error) => return Err(error),
        };
        match done(linux::fgetxattr(fd, &name, &mut [0; 256])) {
            Err(error) if error.raw_os_error() == Some(ENODATA) => (),
            Err(error) if error.raw_os_error() == Some(ENOTSUP) && (cleared || may_have_none) => (),
            Err(error) => return Err(error),
            Ok(()) => return Err(io::Error::other("the file system kept an inherited access list")),
        }
    }
    Ok(())
}

/// Whether an access ACL supplies the mode, and any other failures. An outer error means
/// the mode cannot be trusted. Without the ACL the mask would belong to the group itself.
pub(crate) fn apply(file: &File, attributes: Option<&[Attribute]>) -> io::Result<(bool, Option<io::Error>)> {
    let attributes = attributes.ok_or_else(|| io::Error::other("cannot read the saved attributes"))?;
    let mut names = BTreeSet::new();
    for a in attributes {
        if !names.insert(&a.name) {
            return Err(io::Error::other(format!("repeated name {:?}", String::from_utf8_lossy(&a.name))));
        }
    }
    // A read-only access ACL can bar the owner from setting even a user attribute.
    let access = attributes.iter().find(|a| a.name == ACCESS);
    let mut failures = Vec::new();
    let mut lost_access = false;
    for a in attributes.iter().filter(|a| a.name != ACCESS).chain(access) {
        if let Err(error) = put(file.as_raw_fd() as u32, &a.name, &a.value) {
            failures.push(format!("{:?}: {error}", String::from_utf8_lossy(&a.name)));
            lost_access |= a.name == ACCESS;
        }
    }
    if lost_access {
        return Err(io::Error::other(failures.join(", ")));
    }
    Ok((access.is_some(), (!failures.is_empty()).then(|| io::Error::other(failures.join(", ")))))
}

fn put(fd: u32, name: &[u8], value: &[u8]) -> io::Result<()> {
    // In particular, a snapshot cannot install file capabilities.
    if !name.starts_with(b"user.") && name != ACCESS && name != DEFAULT {
        return Err(io::Error::other("this namespace is not restored"));
    }
    let name = path_text(name)?;
    if value.is_empty() {
        done(linux::fsetxattr(fd, &name, None, 0, 0))?;
    } else {
        done(linux::fsetxattr(fd, &name, Some(value), value.len(), 0))?;
    }
    let mut kept = vec![0; value.len().max(1)];
    let n = linux::fgetxattr(fd, &name, &mut kept);
    done(n)?;
    if n as usize != value.len() || &kept[..value.len()] != value {
        return Err(io::Error::other("the file system did not keep this value"));
    }
    Ok(())
}
