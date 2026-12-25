//! The lock of a running program. Backups share theirs, and what removes something has one alone.

use crate::error::{Error, hex};
use crate::folder::{Repository, names, read};
use crate::life::Life;
use crate::maker::{now, since_boot};
use crate::open_folder::{OpenFolder, done};
use crate::quoted::quoted;
use crate::texts::{self, Maker};
use json::Value;
use repository::{Id, Time, read_time};
use std::io;
use std::os::fd::AsRawFd;
use std::os::linux;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::signal::{Signal, Signals};
use std::thread;
use std::time::{Duration, Instant};
use unpacking::open_file;

const LOCK_SH: u32 = 1;
const LOCK_EX: u32 = 2;
const LOCK_NB: u32 = 4;
const EWOULDBLOCK: i32 = 11;

/// Two programs that lock at the same moment see each other's file after this time. restic waits as long.
const SETTLING_MILLISECONDS: u64 = 200;
/// How often the lock is written again. restic takes one for left behind when it is 30 minutes old, and does the same.
pub const LOCK_RENEWAL_SECONDS: u64 = 5 * 60;
const LEFT_BEHIND_SECONDS: i64 = 30 * 60;
/// A program doesn't rely on its own lock when that has missed so many renewals, which is after 25 minutes.
const MISSED_RENEWALS: u32 = 5;
/// How long the watching thread sleeps before it looks whether the work is done.
const GLANCE: u32 = 50;
/// How often a backup says how far it is.
const PROGRESS_SECONDS: u64 = 3;
const POLLIN: u8 = 1;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Sharing {
    /// Others may add to the repository meanwhile.
    Shared,
    /// Nobody else may use it.
    Alone,
}

/// Both locks: the file that restic knows, and Linux's own on the repository's folder, which ends with the process.
pub(crate) struct Lock<'a> {
    repository: &'a Repository,
    maker: &'a Maker,
    sharing: Sharing,
    renewal: Duration,
    file: Mutex<LockFile>,
    _folder: OpenFolder,
}

struct LockFile {
    name: Id,
    /// When its time was taken, by the clock of `since_boot`.
    written: Duration,
}

/// What was done under a lock, and how the lock ended.
pub(crate) struct Ended<T> {
    pub(crate) done: Result<T, Error>,
    /// Why the work was told to stop, if it was.
    pub(crate) reason: Option<Error>,
    pub(crate) released: Result<(), Error>,
}

/// Stops the watching thread also when the work ends early.
struct Watched<'a>(&'a Watch);

impl Drop for Watched<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Repository {
    /// Does the work while the repository is locked, and writes the lock again after each `renewal`. No other thread may run yet, since
    /// the signals that end a program are taken from here on.
    pub(crate) fn under_lock<T>(
        &self,
        sharing: Sharing,
        maker: &Maker,
        renewal: Duration,
        progress: impl Fn(usize, u64) + Sync,
        work: impl FnOnce(&Lock, &Watch) -> Result<T, Error>,
    ) -> Result<Ended<T>, Error> {
        let signals = Signals::new(&[Signal::Hangup, Signal::Interrupt, Signal::Terminate]).map_err(Error::NoMachine)?;
        let lock = Lock::take(self, sharing, maker, renewal)?;
        let watch = Watch::new(self);
        let done = thread::scope(|scope| {
            let _watched = Watched(&watch);
            scope.spawn(|| watch.keep(&lock, &signals, &progress));
            work(&lock, &watch)
        });
        let released = lock.release();
        Ok(Ended { done, reason: watch.reason(), released })
    }

    /// Fails if a lock is there that this one can't stand beside, or one that says nothing. One that a killed program of this kind left
    /// is removed.
    fn refuse_others(&self, sharing: Sharing, maker: &Maker, own: Option<Id>) -> Result<(), Error> {
        let folder = self.folder.join("locks");
        let ids = match names(&folder) {
            Ok(names) => names.ids,
            // A copy of a repository may lack folders that had no file.
            Err(Error::File(_, error)) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        for id in ids.into_iter().filter(|id| Some(*id) != own) {
            let path = folder.join(hex(&id));
            let bytes = match read(&path) {
                // A power cut leaves such a file of restic's, and restic passes over it too.
                Ok(bytes) if bytes.is_empty() && sharing == Sharing::Shared => continue,
                Ok(bytes) => bytes,
                Err(Error::File(_, error)) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let text = open_file(&bytes, &self.keys).ok().and_then(|text| String::from_utf8(text).ok());
            let lock = text.as_deref().and_then(json::read).ok_or_else(|| Error::BrokenLock(path.clone()))?;
            if is_left_behind(&lock, maker, &now()) {
                match self.remove_lock(&id) {
                    // Another program that found it too was faster.
                    Ok(()) | Err(Error::LockLost) => {}
                    Err(error) => return Err(error),
                }
            } else if sharing == Sharing::Alone || !matches!(lock.member(b"exclusive"), Some(Value::Bool(false)) | None) {
                let owner = owner(&lock);
                return Err(if is_from_before(&lock, maker) { Error::LockedBefore(owner, path) } else { Error::Locked(owner, Some(path)) });
            }
        }
        Ok(())
    }

    fn remove_lock(&self, file: &Id) -> Result<(), Error> {
        let folder = self.folder.join("locks");
        let name = hex(file);
        let removed = OpenFolder::at(&folder).and_then(|open| open.remove_file(Path::new(&name)));
        removed.map_err(|error| lost_or_failed(&folder.join(&name), error))
    }
}

impl<'a> Lock<'a> {
    fn take(repository: &'a Repository, sharing: Sharing, maker: &'a Maker, renewal: Duration) -> Result<Lock<'a>, Error> {
        let failed = |error| Error::File(repository.folder.clone(), error);
        let folder = OpenFolder::at(&repository.folder).map_err(failed)?;
        let operation = if sharing == Sharing::Alone { LOCK_EX } else { LOCK_SH };
        done(linux::flock(folder.descriptor(), operation | LOCK_NB)).map_err(|error| {
            if error.raw_os_error() == Some(EWOULDBLOCK) { Error::Locked("another program".to_string(), None) } else { failed(error) }
        })?;
        repository.refuse_others(sharing, maker, None)?;
        let file = LockFile::write(repository, sharing, maker)?;
        let name = file.name;
        let lock = Lock { repository, maker, sharing, renewal, file: Mutex::new(file), _folder: folder };
        thread::sleep(Duration::from_millis(SETTLING_MILLISECONDS));
        match repository.refuse_others(sharing, maker, Some(name)) {
            Ok(()) => Ok(lock),
            Err(error) => {
                lock.release()?;
                Err(error)
            }
        }
    }

    /// Writes the lock again with the time of now, and removes the old one. If that is gone, the new one is no proof that the
    /// repository was locked all the time, so it goes too, and `release` finds nothing.
    fn renew(&self, file: &mut LockFile) -> Result<(), Error> {
        let new = LockFile::write(self.repository, self.sharing, self.maker)?;
        if let Err(error) = self.repository.remove_lock(&file.name) {
            // The first error says more, and restic takes such a lock away.
            let _ = self.repository.remove_lock(&new.name);
            return Err(error);
        }
        *file = new;
        Ok(())
    }

    /// Fails if the lock is not there any more. Then others could remove files that this one relied on. Between this look and what
    /// follows, that can still happen. So a lock that others may soon take for left behind is renewed first, as after the machine slept.
    pub(crate) fn expect_held(&self) -> Result<(), Error> {
        self.renew_after(self.renewal * MISSED_RENEWALS)?;
        // Kept until the look is done, or the other thread could remove just this file and write another one.
        let file = self.file.lock().unwrap();
        let path = self.repository.folder.join("locks").join(hex(&file.name));
        path.symlink_metadata().map(|_| ()).map_err(|error| lost_or_failed(&path, error))
    }

    /// Renews the lock if it is as old as that.
    fn renew_after(&self, age: Duration) -> Result<(), Error> {
        let mut file = self.file.lock().unwrap();
        let now = since_boot().map_err(Error::NoMachine)?;
        if now.saturating_sub(file.written) >= age { self.renew(&mut file) } else { Ok(()) }
    }

    /// Fails like `expect_held`: whoever took the lock away may have done so at any moment before.
    fn release(self) -> Result<(), Error> {
        self.repository.remove_lock(&self.file.lock().unwrap().name)
    }
}

impl LockFile {
    fn write(repository: &Repository, sharing: Sharing, maker: &Maker) -> Result<LockFile, Error> {
        let written = since_boot().map_err(Error::NoMachine)?;
        Ok(LockFile { name: repository.save_sealed("locks", &texts::lock(&now(), sharing, maker))?, written })
    }
}

fn lost_or_failed(path: &Path, error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound { Error::LockLost } else { Error::File(path.to_path_buf(), error) }
}

/// Whether a program of this kind wrote the lock and has ended without removing it.
fn is_left_behind(lock: &Value, maker: &Maker, now: &Time) -> bool {
    let written = lock.member(b"time").and_then(Value::as_text).and_then(read_time);
    let is_old = written.is_some_and(|written| now.seconds.saturating_sub(written.seconds) >= LEFT_BEHIND_SECONDS);
    life(lock).zip(maker.life.as_ref()).is_some_and(|(life, ours)| life.is_over(ours)) || is_old && is_from_before(lock, maker)
}

/// Whether a program of this kind wrote the lock before this machine was started anew.
fn is_from_before(lock: &Value, maker: &Maker) -> bool {
    life(lock).zip(maker.life.as_ref()).is_some_and(|(life, ours)| life.was_before_restart(ours))
}

fn life(lock: &Value) -> Option<Life> {
    let process = lock.member(b"pid").and_then(Value::as_u64).and_then(|process| u32::try_from(process).ok())?;
    Life::read(lock.member(b"rattlic")?, process)
}

fn owner(lock: &Value) -> String {
    let word = |name: &str| match lock.member(name.as_bytes()) {
        Some(Value::Text(word) | Value::Number(word)) => quoted(word),
        _ => "?".to_string(),
    };
    format!("process {} of {} on {}, since {}", word("pid"), word("username"), word("hostname"), word("time"))
}

/// Says to all threads whether they should stop, and counts what they have read.
pub(crate) struct Watch {
    pub(crate) files: AtomicUsize,
    pub(crate) bytes: AtomicU64,
    is_done: AtomicBool,
    should_stop: Arc<AtomicBool>,
    reason: Mutex<Option<Error>>,
}

impl Watch {
    fn new(repository: &Repository) -> Watch {
        let (is_done, should_stop) = (AtomicBool::new(false), repository.should_stop.clone());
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
    pub(crate) fn keep(&self, lock: &Lock, signals: &Signals, progress: impl Fn(usize, u64)) {
        let mut told = Instant::now();
        while !self.is_done.load(Ordering::Relaxed) {
            match next_signal(signals) {
                Ok(None | Some(Signal::Hangup)) => {}
                Ok(Some(_)) => self.stop(Error::Interrupted),
                Err(error) => return self.stop(Error::NoMachine(error)),
            }
            if let Err(error) = lock.renew_after(lock.renewal) {
                return self.stop(error);
            }
            if told.elapsed().as_secs() >= PROGRESS_SECONDS {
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
