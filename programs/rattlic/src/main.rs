//! Makes restic repositories and backups in them, lists their snapshots, checks them, restores from them, and removes old ones.

mod damaged;
mod password;
mod removing;
mod versions;

use password::{new_password, password};
use reader::{Answer, Catalog, Reader};
use removing::{forget, prune};
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::ops::ControlFlow;
use std::os::linux;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use store::{
    Backup, Depth, Entry, EntryKind, Error, Found, Gap, Hit, LOCK_RENEWAL_SECONDS, LeftOut, Mark, Missing, ODD_ENTRY, Report,
    Repository, Restored, Room, Skipped, Snapshots, Unsaved, in_words, in_words_exactly, quoted,
};

const VERSION: &str = "0.10.0";

const USAGE: &str = "\
usage: rattlic init REPOSITORY
       rattlic backup [--accept-missing ID] REPOSITORY PATH...
       rattlic snapshots [--full-ids] REPOSITORY
       rattlic find REPOSITORY NAME
       rattlic versions [--also PATH]... [--read-data] [--save ID|all --to FOLDER] REPOSITORY PATH
       rattlic list [--host HOST] REPOSITORY SNAPSHOT [PATH]
       rattlic check [--read-data] REPOSITORY
       rattlic damaged [--save DIGEST --to FOLDER] REPOSITORY
       rattlic restore [--host HOST] [--skip-space-check] [--path PATH] REPOSITORY SNAPSHOT TARGET
       rattlic forget [--dry-run] REPOSITORY SNAPSHOT...
       rattlic forget [--dry-run] --keep-last N [--keep-tag NAME]... REPOSITORY
       rattlic forget [--dry-run] --keep-last N [--keep-tag NAME]... -- REPOSITORY SNAPSHOT...
       rattlic prune [--dry-run] REPOSITORY
       rattlic --version

REPOSITORY is the folder that holds `config`. Only `init` takes a new one.
NAME is the name of a file or a folder, or a part of it, in capitals or small letters. All snapshots are searched.
SNAPSHOT is the start of a snapshot's id, or `latest` for the last of all hosts and paths, or of HOST.
PATH is a file or a folder of the snapshot, as `list` prints it. Where optional, omitting it means all. What follows `--` is no option.
`versions` needs a file path from `find`. It follows links inside each snapshot and checks pack headers.
Give old paths with `--also`. Use `--read-data` to verify the bytes of all versions.
Use `--save all` or `--save ID` with the full 64 digits at the start of a version line. Each copy is checked.
`--to FOLDER` can make a folder outside the repository if its parent exists. Existing files stay.
After `--also` or `--to`, use ./ for names starting with --.
`damaged` reads all data and lists affected file paths with their newest verified copy, if any.
Use the printed command to save those contents by snapshot in a new folder. A changed selection stops the copy.
For `backup` give a path on this machine. The program reads its contents too.
`backup` checks missing entries and empty folders against earlier backups of the same host and paths.
Read `left out:` too. A disk's lost+found may hold files recovered by fsck.
It tags the snapshot `incomplete` for gaps it finds or cannot rule out. Read every gap before using `--accept-missing ID`.
`forget` removes the snapshots named by 8 digits of their ids or more. With `--keep-last N`, a snapshot needs N later
ones of the same host and paths to replace it. Future snapshots stay and do not count. Of the rest, incomplete ones
do not count. If the newest is incomplete or by rattlic 0.4 or older, the whole group stays. A snapshot also stays
if at least half its files or bytes would be lost.
After a backup without a gap check, the newest copy of a missing file also stays unless its contents survive elsewhere.
With `--keep-last`, repeat `--keep-tag NAME` to spare any snapshot with a matching literal tag. If any
requested tag is absent from the repository, nothing goes and the status is 2.
Both forms show regular file paths disappearing from each group and their newest snapshot. Use `--dry-run`
for all paths instead of the first five. A change of contents at the same path is not shown.
What they needed is still there. `prune` removes the packs that hold nothing needed, and leaves unneeded data in the others, so to get
rid of a secret use `restic prune --max-unused 0`. Neither can be undone. `--dry-run` only says what would be removed. Never run them
beside rustic, which has no lock. `backup` has one, and the other commands have none: if one of those says that a file is not there,
and `prune` ran at the same time, run it again.
TARGET is a folder that does not exist yet. What is restored is put into it.
The password comes from the file that RESTIC_PASSWORD_FILE names, from RESTIC_PASSWORD, or from the first line of the input.
On a terminal, `init` asks for it once more. `rattlic.sh`, which lies beside the program, hides what is typed.
Names and paths are printed as a shell takes them.
Only `init`, `backup`, `forget` and `prune` change the repository. `backup` changes and removes nothing that is in it.

ends with 0  all is well, and all was done, also if `find` or a `versions` list finds nothing
          1  it was done as far as possible, and lines that start with `affected:`, `fault:`, `missing:`, `incomplete:` or `kept:` say what is wrong
          2  it was not done, or not all of it, and the standard error says why and what is there
          4  the repository changed but the report could not be written. Check before repeating
         10  there is no repository
         11  another program has locked the repository
         12  the password is wrong";

/// How the program ends, as `USAGE` says. 10 to 12 mean the same for restic.
const FAULTS: u8 = 1;
const NOT_DONE: u8 = 2;
const REPORT_LOST: u8 = 4;
const NO_REPOSITORY: u8 = 10;
const LOCKED: u8 = 11;
const WRONG_PASSWORD: u8 = 12;

/// Why it was not done, and how the program ends.
struct Failure {
    message: String,
    status: u8,
}

impl Failure {
    fn report(message: String, changed: bool) -> Self {
        Failure { message, status: if changed { REPORT_LOST } else { NOT_DONE } }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Failure {
        Failure { message, status: NOT_DONE }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        let status = match error {
            Error::NoRepository(_) => NO_REPOSITORY,
            Error::Locked(..) | Error::LockedBefore(..) => LOCKED,
            Error::WrongPassword => WRONG_PASSWORD,
            _ => NOT_DONE,
        };
        let mut message = error.to_string();
        if matches!(error, Error::NoRoom(..) | Error::TooManyEntries(..)) {
            message.push_str("\ntry a larger disk or restore one file or folder with `--path PATH`");
        }
        if matches!(error, Error::NoRoom(..)) {
            message.push_str("\nif it can take more, because it compresses, add `--skip-space-check`");
        }
        Failure { message, status }
    }
}

/// The snapshot that was made last.
const LATEST: &str = "latest";

/// The options without a value.
const FLAGS: [&[u8]; 5] = [b"--help", b"--full-ids", b"--read-data", b"--skip-space-check", b"--dry-run"];
/// Of a kind that can have very many. What follows is counted.
const MOST_LINES: usize = 5;
/// Of a snapshot's id.
const ID_DIGITS: usize = 64;
const LEAST_DIGITS: usize = 8;

/// Linux's number for the setting that says whether a crash of this process may leave a file of its memory.
const SET_DUMPABLE: u32 = 4;

fn main() -> ExitCode {
    // Before a secret is in memory. It also keeps the user's other programs from reading that.
    if linux::prctl_set_dumpable(SET_DUMPABLE, 0) != 0 {
        // A backup matters more than that.
        let _ = say("the system does not let this program protect its memory, so a crash could write keys to the disk");
    }
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    match run(&arguments) {
        Ok(are_faults) => ExitCode::from(if are_faults { FAULTS } else { 0 }),
        Err(Failure { message, status }) => {
            // If that fails too, the status still tells.
            let _ = say(&message);
            ExitCode::from(status)
        }
    }
}

/// What stands behind the command: the options, in any place, and the others in their order.
#[derive(Default)]
struct Given<'a> {
    also: Vec<&'a Path>,
    save: Option<&'a str>,
    to: Option<&'a Path>,
    flags: Vec<&'a [u8]>,
    path: Option<&'a Path>,
    host: Option<&'a [u8]>,
    accept_missing: Option<&'a str>,
    keep_last: Option<&'a [u8]>,
    keep_tags: BTreeSet<Vec<u8>>,
    places: Vec<&'a Path>,
    // Every place stands after the `--`.
    has_only_places_after_end: bool,
}

impl<'a> Given<'a> {
    fn read(arguments: &'a [OsString]) -> Option<Given<'a>> {
        let mut given = Given::default();
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            match argument.as_bytes() {
                b"--" => {
                    given.has_only_places_after_end = given.places.is_empty();
                    given.places.extend(arguments.by_ref().map(Path::new));
                }
                b"--also" => given.also.push(Path::new(arguments.next()?)),
                b"--save" if given.save.is_none() => given.save = Some(arguments.next()?.to_str()?),
                b"--to" if given.to.is_none() => given.to = Some(Path::new(arguments.next()?)),
                b"--path" if given.path.is_none() => given.path = Some(Path::new(arguments.next()?)),
                b"--host" if given.host.is_none() => given.host = Some(arguments.next()?.as_bytes()),
                b"--accept-missing" if given.accept_missing.is_none() => given.accept_missing = Some(arguments.next()?.to_str()?),
                b"--keep-last" if given.keep_last.is_none() => given.keep_last = Some(arguments.next()?.as_bytes()),
                b"--keep-tag" => {
                    let tag = arguments.next()?.as_bytes();
                    // A missing value must not turn a trial into an actual removal.
                    if tag.is_empty() || tag.starts_with(b"--") {
                        return None;
                    }
                    given.keep_tags.insert(tag.to_vec());
                }
                flag if flag.starts_with(b"--") => given.flags.push(flag),
                _ => given.places.push(Path::new(argument)),
            }
        }
        Some(given)
    }
}

/// Does what is asked, and says whether it had to print a line that starts with `fault:` or `missing:`.
fn run(arguments: &[OsString]) -> Result<bool, Failure> {
    let usage = || Failure::from(USAGE.to_string());
    let (command, others) = arguments.split_first().ok_or_else(usage)?;
    if command.as_bytes().starts_with(b"--") && !matches!(command.as_bytes(), b"--help" | b"--version") {
        return Err(format!("give {} behind the command", quoted(command.as_bytes())).into());
    }
    let given = Given::read(others).ok_or_else(usage)?;
    let is_help = matches!(command.as_bytes(), b"help" | b"--help" | b"-h") && others.is_empty();
    if is_help || given.flags.contains(&&b"--help"[..]) {
        print(&[USAGE.to_string()])?;
        return Ok(false);
    }
    if let Some(option) = given.flags.iter().find(|flag| !FLAGS.contains(flag)) {
        // An option with a value lands among the flags only the second time.
        if matches!(*option, b"--path" | b"--host" | b"--keep-last" | b"--accept-missing") {
            return Err(format!("{} can be given once", quoted(option)).into());
        }
        return Err(format!("there is no option {}: `rattlic --help` prints all", quoted(option)).into());
    }
    // A script may give a variable that has no value, and does not mean all by it.
    if given.path.is_some_and(is_empty) || command == "list" && given.places.get(2).copied().is_some_and(is_empty) {
        return Err("PATH is empty: name something, or give `/` for all".to_string().into());
    }
    if given.save.is_some() != given.to.is_some()
        || command != "versions" && !given.also.is_empty()
        || command != "versions" && command != "damaged" && given.save.is_some()
    {
        return Err(usage());
    }
    if given.host.is_some() && command != "list" && command != "restore" {
        return Err(usage());
    }
    if given.keep_last.is_some() && command != "forget" || !given.keep_tags.is_empty() && given.keep_last.is_none() {
        return Err(usage());
    }
    if let Some(id) = given.accept_missing
        && (command != "backup" || !(LEAST_DIGITS..=ID_DIGITS).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(usage());
    }
    match (command.as_bytes(), &given.flags[..], given.path, &given.places[..]) {
        (b"init", [], None, [folder]) => init(folder),
        (b"backup", [], None, [folder, paths @ ..]) if !paths.is_empty() => backup(folder, paths, given.accept_missing),
        (b"snapshots", [], None, [folder]) => print_snapshots(folder, LEAST_DIGITS),
        (b"snapshots", [b"--full-ids"], None, [folder]) => print_snapshots(folder, ID_DIGITS),
        (b"versions", flags @ ([] | [b"--read-data"]), None, [folder, path]) => {
            if given.also.iter().chain(given.to.iter()).any(|p| p.as_os_str().as_bytes().starts_with(b"--")) {
                return Err("give a path after --also or --to. Use ./ for names starting with --".to_string().into());
            }
            let mut paths = vec![*path];
            paths.extend(given.also);
            versions::run(folder, &paths, !flags.is_empty(), given.save.zip(given.to))
        }
        (b"find", [], None, [folder, name]) => find(folder, name.as_os_str().as_bytes()),
        (b"list", [], None, [folder, snapshot]) => list(folder, snapshot, given.host, Path::new("/")),
        (b"list", [], None, [folder, snapshot, path]) => list(folder, snapshot, given.host, path),
        (b"damaged", [], None, [folder]) => damaged::run(folder, given.save.zip(given.to)),
        (b"check", [], None, [folder]) => print_report(&open(folder)?.check(Depth::Structure), false),
        (b"check", [b"--read-data"], None, [folder]) => print_report(&open(folder)?.check(Depth::Everything), true),
        (b"restore", flags @ ([] | [b"--skip-space-check"]), path, [folder, snapshot, target]) => {
            let room = if flags.is_empty() { Room::Checked } else { Room::BytesUnchecked };
            restore(folder, snapshot, given.host, path.unwrap_or(Path::new("/")), target, room)
        }
        // Up to 0.7 ids beside --keep-last were refused. So this needs the `--` before them that a trial prints, and an old mistake removes nothing.
        (b"forget", flags @ ([] | [b"--dry-run"]), None, [folder, ids @ ..])
            if ids.is_empty() == given.keep_last.is_some() || !ids.is_empty() && given.has_only_places_after_end =>
        {
            forget(folder, ids, given.keep_last, given.keep_tags, !flags.is_empty())
        }
        (b"prune", flags @ ([] | [b"--dry-run"]), None, [folder]) => prune(folder, !flags.is_empty()),
        (b"--version", [], None, []) => {
            print(&[format!("rattlic {VERSION}")])?;
            Ok(false)
        }
        _ => Err(usage()),
    }
}

fn is_empty(path: &Path) -> bool {
    path.as_os_str().is_empty()
}

fn init(folder: &Path) -> Result<bool, Failure> {
    let id = Repository::create(folder, &new_password()?)?;
    let made = format!("made: repository {} in {}", &id[..LEAST_DIGITS], shown(folder));
    let advice = "Without this password nobody can open the backup. Keep it where you can get it even if this computer is gone and the backup is still locked.";
    print(&[made.clone(), advice.to_string()])
        .map_err(|error| Failure::report(format!("{error}\n{made}\n{advice}"), true))?;
    Ok(false)
}

/// Says of each thing that is not in the snapshot what it is, and at the end which snapshot it is.
fn backup(folder: &Path, paths: &[&Path], accept_missing: Option<&str>) -> Result<bool, Failure> {
    let paths: Vec<PathBuf> = paths.iter().map(|path| path.to_path_buf()).collect();
    let repository = open(folder)?;
    // On one line, which is written over each time, and is empty again when the report comes.
    let is_watched = io::stderr().is_terminal();
    let on_line = |text: &str| {
        if is_watched {
            let _ = write!(io::stderr(), "\r{text}\x1b[K");
        }
    };
    let progress = |files, bytes| on_line(&format!("{} with {bytes} bytes read so far", counted(files, "file")));
    let backup = repository.backup(&paths, accept_missing, Duration::from_secs(LOCK_RENEWAL_SECONDS), progress);
    on_line("");
    let backup = backup?;
    let has_problem = backup.has_problem();
    let Backup { id, saved, clock, lost_history, mark, added, faults, zone_fault } = backup;
    let mut lines: Vec<String> = zone_fault.iter().map(Error::to_string).collect();
    if let Some(last) = &clock {
        lines.push(format!("fault: the clock looks wrong: snapshot {last} of this host and paths is as new as this backup or newer"));
    }
    if lost_history {
        let advice = "If there was one, run `restic recover` before the next `prune`, which removes its files";
        lines.push(format!("there were packs, but no snapshot. {advice}"));
    }
    if saved.changed_folders > 0 {
        let folders = counted(saved.changed_folders, "folder");
        lines.push(format!("{folders} changed during the backup, so a file that was moved meanwhile may not be in it"));
    }
    for (path, what) in &saved.left_out {
        let what = match what {
            Skipped::Socket => "a socket has nothing to save",
            Skipped::Recovery => "only root can see inside. Files recovered by fsck may be there",
            Skipped::System => "Linux makes up what is in there",
            Skipped::Repository => "this is the repository itself",
        };
        lines.push(format!("left out: {}: {what}", shown(path)));
    }
    lines.extend(as_faults(&faults));
    for (path, what) in &saved.missing {
        let path = shown(path);
        lines.push(match what {
            Unsaved::Entry(error) => format!("missing: {path}: {error}"),
            Unsaved::Changed => format!("missing: {path} as it was at one moment: it changed while it was read, and what was read is saved"),
            Unsaved::LeftOut => format!("missing: {path}: it was asked for, and is not in the snapshot"),
            Unsaved::Replaced => format!("missing: {path} as it was when the backup began: something else got its name, or it was removed"),
            Unsaved::Attributes(error) => format!("missing: extended attributes of {path}: {error}"),
        });
    }
    if let Some(Mark { gaps, expired }) = &mark {
        for Gap { previous, path, empty, uncertain } in gaps {
            if previous.is_none() && !*uncertain {
                lines.push(format!("incomplete: {} is not saved, and there is no earlier unmarked snapshot to compare", shown(path)));
                continue;
            }
            let now = if *empty { "is empty" } else { "is not saved" };
            let before = match (uncertain, empty) {
                (true, _) => "nobody can say what was there in",
                (false, true) => "had something in it in",
                (false, false) => "was in",
            };
            let previous = previous.as_ref().map_or("one that can't be read".to_string(), |id| format!("snapshot {id}"));
            lines.push(format!("incomplete: {} {now}, and {before} {previous}", shown(path)));
        }
        if let Some(old) = expired {
            lines.push(format!("`--accept-missing {old}` no longer accepts anything, since a later snapshot counts"));
        }
        let paths: Vec<_> = paths.iter().map(|path| shown(path)).collect();
        let why = "while this snapshot is the last one, `forget --keep-last` removes none of this host and paths, and the disk fills up";
        lines.push(format!("{why}. {}", way_on(folder, &id, &paths)));
    }
    let (files, folders, links) = (counted(saved.files, "file"), counted(saved.folders, "folder"), counted(saved.links, "link"));
    let specials = if saved.specials == 0 { String::new() } else { format!(" and {}", counted(saved.specials, "device or pipe")) };
    lines.push(format!("{files} with {} bytes, {folders}, {links}{specials} saved, and the repository grew by {added} bytes", saved.bytes));
    let start = match (&mark, saved.missing.is_empty()) {
        (None, true) => "complete",
        (None, false) => "NOT COMPLETE, as the lines say that start with `missing:`",
        (Some(_), _) => "NOT COMPLETE, as the lines say that start with `incomplete:`",
    };
    let end = format!("{start}: snapshot {}", &id[..LEAST_DIGITS]);
    lines.push(end.clone());
    // The snapshot is there by now, so whoever reads only the error must learn how it ended.
    print(&lines).map_err(|error| Failure::report(format!("{error}\nthis is about the report. The backup ended: {end}"), true))?;
    Ok(has_problem)
}

/// What to do about an incomplete snapshot. The command accepts the gaps of the one with this id.
fn way_on(folder: &Path, id: &str, paths: &[String]) -> String {
    let command = format!("rattlic backup --accept-missing {id} -- {} {}", shown(folder), paths.join(" "));
    format!("Bring back what is missing and run the backup again, or if you don't need it:\n    {command}")
}

fn restore(folder: &Path, snapshot: &Path, host: Option<&[u8]>, from: &Path, target: &Path, room: Room) -> Result<bool, Failure> {
    let repository = open(folder)?;
    let snapshots = repository.snapshots();
    let found = chosen(&snapshots, snapshot.as_os_str().as_bytes(), host)?;
    let what = format!("restoring {}", described(found, digits(&snapshots.ids, LEAST_DIGITS)));
    print(&[what].into_iter().chain(as_unfinished(&snapshots.unfinished)).collect::<Vec<_>>())?;
    // The report says it again in other words, so a line that can't be written here is not lost.
    let warn = || {
        let _ = print(&["This disk keeps no permissions: everybody who can open it can read the restored files.".to_string()]);
    };
    let mut restored = repository.restore(found, from, target, room, warn)?;
    restored.faults.extend(snapshots.faults);
    print_restored(&restored, from)
}

/// One line for each entry. They are printed as they are found, since there may be more than the memory holds.
fn list(folder: &Path, snapshot: &Path, host: Option<&[u8]>, from: &Path) -> Result<bool, Failure> {
    let repository = open(folder)?;
    let snapshots = repository.snapshots();
    let found = chosen(&snapshots, snapshot.as_os_str().as_bytes(), host)?;
    if snapshot == Path::new(LATEST) {
        say(&format!("listing {}", described(found, digits(&snapshots.ids, LEAST_DIGITS))))?;
    }
    let mut output = BufWriter::new(io::stdout().lock());
    let mut end = Ok(());
    let mut faults = repository.list(found, from, |entry| {
        end = writeln!(output, "{} {}", details(&entry, &size_of(&entry)), shown(entry.path));
        if end.is_ok() { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    })?;
    end.and_then(|()| output.flush()).map_err(unprinted)?;
    drop(output);
    faults.extend(snapshots.faults);
    print(&as_unfinished(&snapshots.unfinished).chain(as_faults(&faults)).collect::<Vec<_>>())?;
    Ok(!faults.is_empty())
}

/// An entry's kind, size and time.
fn details(entry: &Entry, size: &str) -> String {
    let kind = match entry.kind {
        EntryKind::File => "file",
        EntryKind::Folder => "folder",
        EntryKind::Link => "link",
        EntryKind::Special => "special",
    };
    format!("{kind:7} {size:>12} {}", entry.modified)
}

fn size_of(entry: &Entry) -> String {
    match (entry.kind, entry.reported_size) {
        (_, Some(size)) => size.to_string(),
        (EntryKind::File, None) => "unknown".to_string(),
        _ => "-".to_string(),
    }
}

/// Each path has a line, and below it one for each version, that of the newest snapshot first. So the first of them says
/// where to restore from, and a file that never changed has one, however many snapshots there are.
fn find(folder: &Path, name: &[u8]) -> Result<bool, Failure> {
    if name.is_empty() || name.contains(&b'/') {
        let why = "NAME is the name of one file or folder, or a part of it, so it is not empty and has no `/`";
        return Err(format!("{why}. For a path there is `list`").into());
    }
    let repository = open(folder)?;
    let snapshots = repository.snapshots();
    let digits = digits(&snapshots.ids, LEAST_DIGITS);
    let shared_seconds = shared_seconds(&snapshots.found);
    let mut output = BufWriter::new(io::stdout().lock());
    let mut end = Ok(());
    let mut last_path = PathBuf::new();
    let mut faults = repository.find(&snapshots.found, name, |hit| {
        if hit.entry.path != last_path {
            last_path = hit.entry.path.to_path_buf();
            end = writeln!(output, "{}", shown(&last_path));
        }
        if end.is_ok() {
            end = writeln!(output, "  {}", version(&hit, digits, &shared_seconds));
        }
        if end.is_ok() { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    });
    end.and_then(|()| output.flush()).map_err(unprinted)?;
    drop(output);
    faults.extend(snapshots.faults);
    let unread: Vec<String> = as_unfinished(&snapshots.unfinished).chain(as_faults(&faults)).collect();
    print(&unread)?;
    if last_path.as_os_str().is_empty() {
        say(&nothing_found(name, snapshots.found.len(), &unread))?;
    }
    Ok(!faults.is_empty())
}

fn version(hit: &Hit, digits: usize, shared_seconds: &BTreeSet<i64>) -> String {
    let Hit { entry, files, newest, others, is_twice } = hit;
    let size = files.map_or_else(|| size_of(entry), |files| counted(files, "file"));
    let snapshot = &newest.snapshot;
    let in_words = if shared_seconds.contains(&snapshot.time.seconds) { in_words_exactly } else { in_words };
    let (id, time, host) = (&newest.id[..digits], in_words(&snapshot.time), quoted(&snapshot.hostname));
    let mut line = format!("{} in {id} of {time} on {host}", details(entry, &size));
    if others.count > 0 {
        line.push_str(&format!(", and in {others} other snapshot{}", if others.count == 1 { "" } else { "s" }));
    }
    if *is_twice {
        line.push_str("; the path is there twice, so `restore --path` refuses it");
    }
    line
}

/// The seconds that more than one snapshot was made in. They are in the order of time.
fn shared_seconds(found: &[Found]) -> BTreeSet<i64> {
    let second = |found: &Found| found.snapshot.time.seconds;
    found.windows(2).filter(|both| second(&both[0]) == second(&both[1])).map(|both| second(&both[0])).collect()
}

/// `unread` has the lines that say what was not searched. Whoever sees only this must not take the name for lost.
fn nothing_found(name: &[u8], snapshots: usize, unread: &[String]) -> String {
    let name = quoted(name);
    let Some((first, more)) = unread.split_first() else {
        let searched = counted(snapshots, "snapshot");
        return format!("nothing found: no name in {searched} contains {name}\na shorter part of the name may find more");
    };
    let more = if more.is_empty() { String::new() } else { format!("\nand {} on standard output", counted(more.len(), "more line")) };
    format!("no name that could be read contains {name}, but not all could be read, so it may still be there:\n{first}{more}")
}

fn open(folder: &Path) -> Result<Repository, Failure> {
    Ok(Repository::open(folder, &password()?)?)
}

/// `host` is that of the latest one.
fn chosen<'a>(snapshots: &'a Snapshots, wanted: &[u8], host: Option<&[u8]>) -> Result<&'a Found, String> {
    let Snapshots { found, ids, unfinished, faults } = snapshots;
    let name_one = "name the one that you want: `snapshots` lists them";
    if wanted == LATEST.as_bytes() {
        let found: Vec<&Found> = found.iter().filter(|found| host.is_none_or(|host| found.snapshot.hostname == host)).collect();
        if let Some(fault) = faults.first() {
            return Err(format!("{fault}\nit might be the latest snapshot, so {name_one}"));
        }
        if let [.., other, last] = found.as_slice()
            && other.snapshot.time == last.snapshot.time
        {
            return Err(format!("{} and {} have the same time, so {name_one}", other.id, last.id));
        }
        return found.last().copied().ok_or_else(|| {
            let of_host = host.map_or(String::new(), |host| format!(" of the host {}", quoted(host)));
            let no_snapshot = format!("the repository has no snapshot{of_host}");
            [no_snapshot].into_iter().chain(as_unfinished(unfinished)).collect::<Vec<_>>().join("\n")
        });
    }
    let name = quoted(wanted);
    if host.is_some() {
        return Err(format!("`--host` is for `{LATEST}`, and not for {name}"));
    }
    let fitting: Vec<&String> = ids.iter().filter(|id| !wanted.is_empty() && id.as_bytes().starts_with(wanted)).collect();
    match fitting[..] {
        [] => Err(format!("there is no snapshot {name}")),
        [id] => match found.iter().find(|found| found.id == *id) {
            Some(found) => Ok(found),
            None => Err(format!("snapshot {id} can't be read, and `snapshots` says why")),
        },
        _ => Err(format!("more than one snapshot's id starts with {name}, so give more of it")),
    }
}

/// Prints lines, and says if that fails, since a list that is cut short looks like a whole one.
fn print(lines: &[String]) -> Result<(), String> {
    let mut text = String::new();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    let mut output = io::stdout().lock();
    output.write_all(text.as_bytes()).and_then(|()| output.flush()).map_err(unprinted)
}

/// On the standard error. `eprintln!` would end the program with a signal if that can't be written, as on a full disk.
fn say(text: &str) -> Result<(), String> {
    writeln!(io::stderr(), "{text}").map_err(|error| format!("standard error: {error}"))
}

fn unprinted(error: io::Error) -> String {
    format!("standard output: {error}")
}

/// So many digits of its id, its time, host and paths.
fn described(found: &Found, digits: usize) -> String {
    let snapshot = &found.snapshot;
    let paths: Vec<_> = snapshot.paths.iter().map(|path| quoted(path)).collect();
    let time = String::from_utf8_lossy(&snapshot.written_time);
    let mark = if found.incomplete() { "  [incomplete]" } else { "" };
    format!("{}  {time}{mark}  {}  {}", &found.id[..digits], quoted(&snapshot.hostname), paths.join(" "))
}

/// How many digits tell each of these ids from the others, and at least so many as are asked. The ids are in order.
fn digits(ids: &[String], least: usize) -> usize {
    let shared = |both: &[String]| both[0].bytes().zip(both[1].bytes()).take_while(|(one, other)| one == other).count();
    ids.windows(2).map(|both| shared(both) + 1).fold(least, usize::max)
}

fn print_snapshots(folder: &Path, least_digits: usize) -> Result<bool, Failure> {
    let (Catalog { found, ids }, problems) = match Reader::open(folder, &password()?).map_err(|error| {
        let status = if error.no_repository() { NO_REPOSITORY } else if error.wrong_password() { WRONG_PASSWORD } else { NOT_DONE };
        Failure { message: error.to_string(), status }
    })?.snapshots() {
        Answer::Complete(catalog) => (catalog, Vec::new()),
        Answer::Partial(catalog, faults) => (catalog, faults),
    };
    // As before, the CLI warns about temporary files without changing its status.
    let mut unfinished = Vec::new();
    let mut faults = Vec::new();
    for problem in problems {
        match problem.unfinished_snapshot() {
            Some(path) => unfinished.push(path.to_path_buf()),
            None => faults.push(problem),
        }
    }
    let digits = digits(&ids, least_digits);
    let mut lines: Vec<String> = found.iter().map(|found| described(found, digits)).collect();
    lines.push(counted(found.len(), "snapshot"));
    lines.extend(as_unfinished(&unfinished));
    lines.extend(as_faults(&faults));
    print(&lines)?;
    Ok(!faults.is_empty())
}

fn counted(count: usize, what: &str) -> String {
    if count == 1 { format!("1 {what}") } else { format!("{count} {what}s") }
}

/// Each on a line that starts in one way, whatever command was given.
fn as_faults<T: std::fmt::Display>(faults: &[T]) -> impl Iterator<Item = String> + '_ {
    faults.iter().map(|fault| format!("fault: {fault}"))
}

/// Snapshots that may be there and are not looked at. That changes no status, since a backup that was cut off leaves such files.
fn as_unfinished(files: &[PathBuf]) -> impl Iterator<Item = String> + '_ {
    let why = "a file has such a name until it is whole. If the repository was copied, this may be its last snapshot";
    files.iter().map(move |file| format!("not finished: {}: {why}", shown(file)))
}

fn shown(path: &Path) -> String {
    quoted(path.as_os_str().as_bytes())
}

fn print_report(report: &Report, is_deep: bool) -> Result<bool, Failure> {
    let mut lines: Vec<String> = as_unfinished(&report.unfinished).chain(as_faults(&report.faults)).collect();
    let snapshots = counted(report.snapshots, "snapshot");
    let listings = counted(report.trees, "folder listing");
    lines.push(format!("{snapshots}, {listings} and {} checked", counted(report.packs, "pack")));
    if report.unlisted_packs > 0 {
        lines.push(format!("{} in no index file, and so not counted", counted(report.unlisted_packs, "pack")));
    }
    if !is_deep {
        lines.push("the data of the files was not read: `--read-data` does that".to_string());
    }
    // A first backup that was cut off leaves the same, so it is no fault.
    if report.snapshots == 0 && report.packs + report.unlisted_packs > 0 {
        let advice = "If there was one, run `restic recover` before the next `backup` and `prune`, which can remove its files";
        lines.push(format!("there are packs, but no snapshot to restore. {advice}"));
    }
    let is_sound = report.faults.is_empty();
    if is_sound {
        lines.push("This checks what was saved. It cannot tell which files the backup missed.".to_string());
    }
    lines.push(if is_sound { "no faults".to_string() } else { counted(report.faults.len(), "fault") });
    // This comes last, since it can be better news than the number of faults.
    if let Some(still_missing) = &report.still_missing {
        lines.push("`restore` uses those packs too. With them, this is missing:".to_string());
        lines.extend(if still_missing.is_empty() {
            vec!["  nothing".to_string()]
        } else {
            still_missing.iter().map(|fault| format!("  {fault}")).collect()
        });
    }
    print(&lines)?;
    Ok(!is_sound)
}

/// Says of each thing in the snapshot that is not in the target what it is, and at the end where the target is.
fn print_restored(restored: &Restored, from: &Path) -> Result<bool, Failure> {
    let mut lines = Vec::new();
    let mut unwritten = BTreeSet::new();
    for (path, what) in &restored.missing {
        if matches!(what, Missing::Part(_) | Missing::End(_)) {
            unwritten.insert(path);
        }
    }
    for (path, what) in &restored.left_out {
        let what = match what {
            LeftOut::Special => "a device, socket or pipe is not restored",
            LeftOut::SpecialBits => "its setuid, setgid or sticky bit is not restored",
        };
        lines.push(format!("left out: {}: {what}", shown(path)));
    }
    for ((user, group), count) in &restored.owners {
        lines.push(format!("left out: the owner of {count} of the entries, user {user} and group {group}"));
    }
    if restored.labels > 0 {
        let advice = "The system labels new files itself. Run `restorecon -R` on them once they are in place";
        lines.push(format!("left out: the SELinux label of {} of the entries. {advice}", restored.labels));
    }
    if restored.open_disk {
        lines.push("left out: the owners and permissions of all entries: this disk keeps none".to_string());
    }
    lines.extend(as_faults(&restored.faults));
    for (path, what) in &restored.missing {
        let failed = unwritten.contains(path);
        let disk = restored.damaged.get(path).map(|name| {
            let saved = from.parent().unwrap_or(Path::new("")).join(path);
            let source = if saved == *path { String::new() } else { format!(", in snapshot: {}", shown(&saved)) };
            format!("{source}, on disk: {}", shown(name))
        });
        let path = if path.as_os_str().is_empty() { "the snapshot".to_string() } else { shown(path) };
        let mut line = match what {
            Missing::Entry(error) => format!("missing: {path}: {error}"),
            Missing::Name(error) => format!("missing: could not finish naming {path}: {error}"),
            Missing::Content(error) => format!("missing: what was in {path}: {error}"),
            Missing::Skipped(entry) => format!("missing: {entry}, in {path}: it is {ODD_ENTRY}"),
            Missing::Part(error) => format!("missing: part of {path}: {error}"),
            Missing::End(error) => format!("missing: the end of {path}: {error}"),
            Missing::Pieces(count, all, error) if failed => {
                format!("missing: {count} of the {all} pieces of {path} could not be read: {error}")
            }
            Missing::Pieces(count, all, error) => {
                format!("missing: {count} of the {all} pieces of {path}, which has zeros there: {error}")
            }
            Missing::Rest(offset, error) if failed => format!("missing: {path} from byte {offset} on: {error}"),
            Missing::Rest(offset, error) => format!("missing: {path} from byte {offset} on, which is where it ends now: {error}"),
            Missing::Size(said, found) => {
                format!("missing: the size of {path}: it should have {said} bytes, and the index accounts for {found}")
            }
            Missing::Omitted(LeftOut::Special) => format!("missing: {path}: a device, socket or pipe is not restored"),
            Missing::Omitted(LeftOut::SpecialBits) => format!("missing: special permission bits of {path}"),
            Missing::Owner((user, group), error) => format!("missing: the owner of {path}, user {user} and group {group}: {error}"),
            Missing::Attributes(error) => format!("missing: extended attributes of {path}: {error}"),
            Missing::Marks(error) => format!("missing: the permissions or the time of {path}: {error}"),
        };
        if let Some(disk) = disk {
            line.push_str(&disk);
        }
        lines.push(line);
    }

    if restored.unlisted_packs > 0 {
        lines.push(format!("{} in no index file, but used too", counted(restored.unlisted_packs, "pack")));
    }
    let files = counted(restored.files, "file");
    let folders = counted(restored.folders, "folder");
    let links = counted(restored.links, "link");
    let is_complete = restored.missing.is_empty();
    if is_complete {
        lines.push(format!("{files} with {} bytes, {folders} and {links} restored", restored.bytes));
    } else {
        let lacks_marks = restored.missing.iter().any(|(_, what)| matches!(what, Missing::Marks(_)));
        let apart = if restored.missing.iter().any(|(_, what)| matches!(what,
            Missing::Attributes(_) | Missing::Owner(..) | Missing::Omitted(LeftOut::SpecialBits))) {
            ", apart from file metadata"
        } else if lacks_marks {
            ", apart from permissions and times"
        } else {
            ""
        };
        lines.push(format!("{files} with {} bytes restored whole{apart}", restored.bytes));
        lines.push(format!("{folders} and {links} created"));
    }
    let folder = shown(&restored.folder);
    let end = if is_complete {
        format!("complete: {folder}")
    } else {
        format!("NOT COMPLETE, as the lines say that start with `missing:`: {folder}")
    };
    lines.push(end.clone());
    // The restore is done by now, so whoever reads only the error must learn how it ended.
    print(&lines).map_err(|error| format!("{error}\nthis is about the report. The restore ended: {end}"))?;
    Ok(!restored.succeeded())
}
