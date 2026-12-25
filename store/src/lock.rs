//! The lock of a running backup, which other backups share and `prune` respects.

use crate::error::{Error, hex};
use crate::folder::{Repository, names, read};
use crate::maker::now;
use crate::open_folder::{OpenFolder, done};
use crate::quoted::quoted;
use crate::texts::{self, Maker};
use json::Value;
use repository::Id;
use std::io;
use std::os::fd::AsRawFd;
use std::os::linux;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::signal::{Signal, Signals};
use std::thread;
use std::time::{Duration, Instant};
use unpacking::open_file;

const LOCK_SH: u32 = 1;
const LOCK_NB: u32 = 4;
const EWOULDBLOCK: i32 = 11;

/// Two programs that lock at the same moment see each other's file after this time. restic waits as long.
const SETTLING_MILLISECONDS: u64 = 200;
/// How often a backup writes its lock again. restic takes one for left behind when it is 30 minutes old, and does the same.
pub const LOCK_RENEWAL: Duration = Duration::from_secs(5 * 60);
/// How long the watching thread sleeps before it looks whether the work is done.
const GLANCE: u32 = 50;
/// How often a backup says how far it is.
const PROGRESS: Duration = Duration::from_secs(3);
const POLLIN: u8 = 1;

/// Both locks: the file that restic knows, and Linux's own on the repository's folder, which ends with the process.
pub(crate) struct Lock<'a> {
    repository: &'a Repository,
    maker: &'a Maker,
    /// The name of the lock's file.
    file: Mutex<Id>,
    _folder: OpenFolder,
}

impl<'a> Lock<'a> {
    pub(crate) fn take(repository: &'a Repository, maker: &'a Maker) -> Result<Lock<'a>, Error> {
        let failed = |error| Error::File(repository.folder.clone(), error);
        let folder = OpenFolder::at(&repository.folder).map_err(failed)?;
        done(linux::flock(folder.as_file().as_raw_fd() as u32, LOCK_SH | LOCK_NB)).map_err(|error| {
            if error.raw_os_error() == Some(EWOULDBLOCK) { Error::Locked("another program".to_string()) } else { failed(error) }
        })?;
        refuse_exclusive(repository)?;
        let file = repository.save_sealed("locks", &texts::lock(&now(), maker))?;
        let lock = Lock { repository, maker, file: Mutex::new(file), _folder: folder };
        thread::sleep(Duration::from_millis(SETTLING_MILLISECONDS));
        match refuse_exclusive(repository) {
            Ok(()) => Ok(lock),
            Err(error) => {
                lock.release()?;
                Err(error)
            }
        }
    }

    /// Writes the lock again with the time of now, and removes the old one. If that is gone, the new one is no proof that the
    /// repository was locked all the time, so it goes too, and `release` finds nothing.
    fn renew(&self) -> Result<(), Error> {
        let mut file = self.file.lock().unwrap();
        let new = self.repository.save_sealed("locks", &texts::lock(&now(), self.maker))?;
        if let Err(error) = self.remove(&file) {
            // The first error says more, and restic takes such a lock away.
            let _ = self.remove(&new);
            return Err(error);
        }
        *file = new;
        Ok(())
    }

    /// Fails if the lock is not there any more. Then another program could remove files that this one relied on.
    pub(crate) fn expect_held(&self) -> Result<(), Error> {
        let path = self.repository.folder.join("locks").join(hex(&*self.file.lock().unwrap()));
        path.symlink_metadata().map(|_| ()).map_err(|error| lost_or_failed(&path, error))
    }

    /// Fails like `expect_held`: whoever took the lock away may have done so at any moment before.
    pub(crate) fn release(self) -> Result<(), Error> {
        self.remove(&self.file.lock().unwrap())
    }

    fn remove(&self, file: &Id) -> Result<(), Error> {
        let folder = self.repository.folder.join("locks");
        let name = hex(file);
        let removed = OpenFolder::at(&folder).and_then(|open| open.remove_file(Path::new(&name)));
        removed.map_err(|error| lost_or_failed(&folder.join(&name), error))
    }
}

fn lost_or_failed(path: &Path, error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound { Error::LockLost } else { Error::File(path.to_path_buf(), error) }
}

/// Fails if a lock is there that its owner does not share, or one that says nothing. An empty one is what a power cut leaves of
/// restic's, and restic passes over it too.
fn refuse_exclusive(repository: &Repository) -> Result<(), Error> {
    let folder = repository.folder.join("locks");
    let ids = match names(&folder) {
        Ok(names) => names.ids,
        // A copy of a repository may lack folders that had no file.
        Err(Error::File(_, error)) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for id in ids {
        let path = folder.join(hex(&id));
        let bytes = match read(&path) {
            Ok(bytes) if bytes.is_empty() => continue,
            Ok(bytes) => bytes,
            Err(Error::File(_, error)) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let text = open_file(&bytes, &repository.keys).ok().and_then(|text| String::from_utf8(text).ok());
        let lock = text.as_deref().and_then(json::read).ok_or(Error::BrokenLock(path))?;
        if !matches!(lock.member(b"exclusive"), Some(Value::Bool(false)) | None) {
            return Err(Error::Locked(owner(&lock)));
        }
    }
    Ok(())
}

fn owner(lock: &Value) -> String {
    let word = |name: &str| match lock.member(name.as_bytes()) {
        Some(Value::Text(word) | Value::Number(word)) => quoted(word),
        _ => "?".to_string(),
    };
    format!("process {} of {} on {}, since {}", word("pid"), word("username"), word("hostname"), word("time"))
}

/// Says to all threads of a backup whether they should stop, and counts what they have read.
pub(crate) struct Watch {
    pub(crate) files: AtomicUsize,
    pub(crate) bytes: AtomicU64,
    is_done: AtomicBool,
    should_stop: AtomicBool,
    reason: Mutex<Option<Error>>,
}

impl Watch {
    pub(crate) fn new() -> Watch {
        let (is_done, should_stop) = (AtomicBool::new(false), AtomicBool::new(false));
        Watch { files: AtomicUsize::new(0), bytes: AtomicU64::new(0), is_done, should_stop, reason: Mutex::new(None) }
    }

    pub(crate) fn go_on(&self) -> Result<(), Error> {
        if self.should_stop.load(Ordering::Relaxed) { Err(Error::Interrupted) } else { Ok(()) }
    }

    /// Why the threads were told to stop, if they were.
    pub(crate) fn reason(self) -> Option<Error> {
        self.reason.into_inner().unwrap()
    }

    pub(crate) fn end(&self) {
        self.is_done.store(true, Ordering::Relaxed);
    }

    fn stop(&self, reason: Error) {
        *self.reason.lock().unwrap() = Some(reason);
        self.should_stop.store(true, Ordering::Relaxed);
    }

    /// Renews the lock and waits for signals until `end` is called. After one that asks the program to end, the threads get to
    /// know it, so that the lock is removed. SIGHUP is taken and means nothing, since `restic unlock` sends it to see whether
    /// the lock's process is there. `progress` gets the counts from time to time.
    pub(crate) fn keep(&self, lock: &Lock, renewal: Duration, signals: &Signals, progress: impl Fn(usize, u64)) {
        let (mut renewed, mut told) = (Instant::now(), Instant::now());
        while !self.is_done.load(Ordering::Relaxed) {
            match next_signal(signals) {
                Ok(None | Some(Signal::Hangup)) => {}
                Ok(Some(_)) => self.stop(Error::Interrupted),
                Err(error) => return self.stop(Error::NoMachine(error)),
            }
            if renewed.elapsed() >= renewal {
                if let Err(error) = lock.renew() {
                    return self.stop(error);
                }
                renewed = Instant::now();
            }
            if told.elapsed() >= PROGRESS {
                progress(self.files.load(Ordering::Relaxed), self.bytes.load(Ordering::Relaxed));
                told = Instant::now();
            }
        }
    }
}

fn next_signal(signals: &Signals) -> io::Result<Option<Signal>> {
    let descriptor = signals.as_raw_fd().to_le_bytes();
    let mut wanted = [descriptor[0], descriptor[1], descriptor[2], descriptor[3], POLLIN, 0, 0, 0];
    let count = linux::poll(&mut wanted, 1, GLANCE);
    match done(count) {
        // A program that was stopped and goes on gets this.
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(error) => Err(error),
        Ok(()) if count == 0 => Ok(None),
        Ok(()) => signals.wait().map(Some),
    }
}
