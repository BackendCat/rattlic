//! Who runs the program, on which machine, and when.

use crate::life::Life;
use crate::open_folder::done;
use crate::texts::Maker;
use crate::zone::Zone;
use repository::Time;
use std::collections::BTreeMap;
use std::os::linux;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};

/// The parts of a `struct utsname`, of which the second is the host's name.
const UNAME_PART: usize = 65;
const UNAME_PARTS: usize = 6;
const CLOCK_BOOTTIME: u32 = 7;

impl Maker {
    pub(crate) fn here() -> io::Result<Maker> {
        let mut uname = [0; UNAME_PARTS * UNAME_PART];
        done(linux::uname(&mut uname))?;
        let hostname = uname[UNAME_PART..2 * UNAME_PART].split(|byte| *byte == 0).next().unwrap_or_default();
        let user = linux::getuid() as u32;
        let process = linux::getpid() as u32;
        let (zone, zone_fault) = Zone::here();
        Ok(Maker {
            hostname: hostname.to_vec(),
            username: names_in("/etc/passwd").remove(&user).unwrap_or_default(),
            user,
            group: linux::getgid() as u32,
            process,
            life: Life::of(process),
            zone,
            zone_fault,
        })
    }
}

/// The names of users or groups by their numbers, from a file with lines such as `name:x:1000:...`. Names that only another
/// service knows are not found, and then the number stands alone.
pub(crate) fn names_in(file: &str) -> BTreeMap<u32, Vec<u8>> {
    let mut names = BTreeMap::new();
    for line in fs::read(Path::new(file)).unwrap_or_default().split(|byte| *byte == b'\n') {
        let mut parts = line.split(|byte| *byte == b':');
        let (name, number) = (parts.next(), parts.nth(1));
        if let (Some(name), Some(number)) = (name, number.and_then(|number| str::from_utf8(number).ok()?.parse().ok())) {
            names.entry(number).or_insert(name.to_vec());
        }
    }
    names
}

/// The time since the machine started, in which it may also have slept.
pub(crate) fn since_boot() -> io::Result<Duration> {
    let mut time = [0; 16];
    done(linux::clock_gettime(CLOCK_BOOTTIME, &mut time))?;
    let number = |place: usize| u64::from_le_bytes(time[place..place + 8].try_into().unwrap());
    Ok(Duration::new(number(0), number(8) as u32))
}

pub(crate) fn now() -> Time {
    // A clock that stands before 1970 is wrong in any case.
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    Time { seconds: since.as_secs() as i64, nanoseconds: since.subsec_nanos() }
}
