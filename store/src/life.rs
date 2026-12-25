//! What tells a process from every other one, so that the lock of one that was killed can be known for what it is.

use crate::error::hex;
use crate::open_folder::done;
use json::Value;
use sha256::sha256;
use std::fs::{self, File};
use std::os::fd::FromRawFd;
use std::os::linux;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const ESRCH: i32 = 3;
/// The place of the start in `/proc/PID/stat`, counted from what follows the program's name. The name itself may have spaces.
const START: usize = 19;

/// A process number alone says little: it is used again, and it means another process on another machine, after a restart, and in a
/// container.
#[derive(PartialEq)]
pub(crate) struct Life {
    pub(crate) process: u32,
    /// Linux makes a new one each time that the machine starts.
    pub(crate) boot: String,
    /// The number of the namespace in which the process has its number.
    pub(crate) namespace: u64,
    /// When the process started, in ticks since the machine did.
    pub(crate) start: u64,
    /// Stands for the machine, but doesn't tell its id. Not known if the system has none.
    pub(crate) machine: Option<String>,
}

impl Life {
    /// `None` if `/proc` does not say it all.
    pub(crate) fn of(process: u32) -> Option<Life> {
        let boot = fs::read_to_string(Path::new("/proc/sys/kernel/random/boot_id")).ok()?.trim().to_string();
        let namespace = fs::metadata(Path::new("/proc/self/ns/pid")).ok()?.ino();
        Some(Life { process, boot, namespace, start: start_of(process)?, machine: machine() })
    }

    /// Whether the process with this life has ended for certain. `ours` is that of the process that asks.
    pub(crate) fn is_over(&self, ours: &Life) -> bool {
        if self.boot != ours.boot || self.namespace != ours.namespace {
            return false;
        }
        match start_of(self.process) {
            Some(start) => start != self.start,
            // `/proc` may hide the processes of other users.
            None => is_nobody(self.process),
        }
    }

    /// Whether it lived on this machine before that started anew. A machine that was copied with its id looks the same, so this alone
    /// doesn't say that the process has ended.
    pub(crate) fn was_before_restart(&self, ours: &Life) -> bool {
        self.machine.is_some() && self.machine == ours.machine && self.boot != ours.boot
    }

    pub(crate) fn read(life: &Value, process: u32) -> Option<Life> {
        let number = |name: &[u8]| life.member(name)?.as_u64();
        let text = |name: &[u8]| String::from_utf8(life.member(name)?.as_text()?.to_vec()).ok();
        Some(Life { process, boot: text(b"boot")?, namespace: number(b"namespace")?, start: number(b"start")?, machine: text(b"machine") })
    }
}

/// The id itself is said to be a secret, so only a hash of it leaves the machine.
fn machine() -> Option<String> {
    let id = fs::read_to_string(Path::new("/etc/machine-id")).ok()?;
    let id = id.trim();
    let is_id = id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_id.then(|| hex(&sha256(format!("the machine of a lock of rattlic: {id}").as_bytes())))
}

fn start_of(process: u32) -> Option<u64> {
    let stat = fs::read_to_string(Path::new(&format!("/proc/{process}/stat"))).ok()?;
    stat.rsplit_once(')')?.1.split_ascii_whitespace().nth(START)?.parse().ok()
}

fn is_nobody(process: u32) -> bool {
    let answer = linux::pidfd_open(process, 0);
    match done(answer) {
        Ok(()) => {
            // The call gave this descriptor to nobody else.
            drop(unsafe { File::from_raw_fd(answer as i32) });
            false
        }
        Err(error) => error.raw_os_error() == Some(ESRCH),
    }
}
