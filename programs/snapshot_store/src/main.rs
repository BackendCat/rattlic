//! Lists the snapshots of a repository made by restic, checks it, and restores from it.

use std::env;
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use store::{Depth, Error, Found, LeftOut, Missing, Report, Repository, Restored, Room, Snapshots, quoted};

const USAGE: &str = "\
usage: snapshot_store snapshots [--full-ids] REPOSITORY
       snapshot_store check [--read-data] REPOSITORY
       snapshot_store restore [--skip-space-check] REPOSITORY SNAPSHOT TARGET

SNAPSHOT is the start of a snapshot's id, or `latest` for the last of all hosts and paths.
TARGET is a folder that does not exist yet.
The password comes from the file that RESTIC_PASSWORD_FILE names, from RESTIC_PASSWORD, or from the first line of the input.
Names and paths are printed as a shell takes them.
Nothing is written into the repository.

ends with 0  all is well, and all was done
          1  it was done as far as possible, and lines that start with `fault:` or `missing:` say what is wrong
          2  it was not done, or not all of it, and the standard error says why and what is there
         10  the same: there is no repository
         12  the same: the password is wrong";

/// How the program ends, as `USAGE` says. 10 and 12 mean the same for restic.
const FAULTS: u8 = 1;
const NOT_DONE: u8 = 2;
const NO_REPOSITORY: u8 = 10;
const WRONG_PASSWORD: u8 = 12;

/// Why it was not done, and how the program ends.
struct Failure {
    message: String,
    status: u8,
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
            Error::WrongPassword => WRONG_PASSWORD,
            _ => NOT_DONE,
        };
        let message = if let Error::NoRoom(..) = error {
            format!("{error}\nif it can take more, because it compresses, add `--skip-space-check`")
        } else {
            error.to_string()
        };
        Failure { message, status }
    }
}

/// Of a snapshot's id.
const ID_DIGITS: usize = 64;
const LEAST_DIGITS: usize = 8;

/// The bytes of a `struct termios`, the place of its local flags in there, and the flag that shows what is typed.
const SETTINGS_BYTES: usize = 36;
const LOCAL_FLAGS: usize = 12;
const ECHO: u8 = 8;
const TCGETS: u32 = 0x5401;

fn main() -> ExitCode {
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    match run(&arguments) {
        Ok(are_faults) => ExitCode::from(if are_faults { FAULTS } else { 0 }),
        Err(Failure { message, status }) => {
            eprintln!("{message}");
            ExitCode::from(status)
        }
    }
}

/// Does what is asked, and says whether it had to print a line that starts with `fault:` or `missing:`.
fn run(arguments: &[OsString]) -> Result<bool, Failure> {
    let words: Vec<&[u8]> = arguments.iter().map(|argument| argument.as_encoded_bytes()).collect();
    match words[..] {
        [b"snapshots", b"--full-ids", _] => print_snapshots(&open(&arguments[2])?.snapshots(), ID_DIGITS),
        [b"snapshots", _] => print_snapshots(&open(&arguments[1])?.snapshots(), LEAST_DIGITS),
        [b"check", b"--read-data", _] => print_report(&open(&arguments[2])?.check(Depth::Everything)),
        [b"check", _] => print_report(&open(&arguments[1])?.check(Depth::Structure)),
        [b"restore", b"--skip-space-check", _, _, _] => restore(&arguments[2..], Room::BytesUnchecked),
        [b"restore", _, _, _] => restore(&arguments[1..], Room::Checked),
        [b"help" | b"--help" | b"-h"] => {
            print(&USAGE.lines().map(str::to_string).collect::<Vec<_>>())?;
            Ok(false)
        }
        _ => Err(USAGE.to_string().into()),
    }
}

/// The arguments are the repository, the snapshot and the target.
fn restore(arguments: &[OsString], room: Room) -> Result<bool, Failure> {
    let repository = open(&arguments[0])?;
    let snapshots = repository.snapshots();
    let found = chosen(&snapshots, arguments[1].as_encoded_bytes())?;
    print(&[format!("restoring {}", described(found, digits(&snapshots.ids, LEAST_DIGITS)))])?;
    let mut restored = repository.restore(found, Path::new(&arguments[2]), room)?;
    restored.faults.extend(snapshots.faults);
    print_restored(&restored)
}

fn open(folder: &OsString) -> Result<Repository, Failure> {
    Ok(Repository::open(Path::new(folder), &password()?)?)
}

/// The password, from the same places in the same order as restic has them.
fn password() -> Result<Vec<u8>, String> {
    let set = |name| env::var_os(name).filter(|value| !value.is_empty());
    if let Some(path) = set("RESTIC_PASSWORD_FILE") {
        let path = PathBuf::from(path);
        let text = std::fs::read(&path).map_err(|error| format!("{}: {error}", shown(&path)))?;
        return Ok(password_in(&text));
    }
    if let Some(password) = set("RESTIC_PASSWORD") {
        return Ok(password.into_vec());
    }
    typed_password().map_err(|error| format!("the password can't be read: {error}"))
}

/// The password in a file, as restic takes it: UTF-16 if it starts with the mark of that, and without spaces around it.
fn password_in(text: &[u8]) -> Vec<u8> {
    let from_utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, odd) = rest.as_chunks::<2>();
        let mut text = String::from_utf16_lossy(&pairs.iter().map(|pair| unit(*pair)).collect::<Vec<_>>());
        if !odd.is_empty() {
            text.push(char::REPLACEMENT_CHARACTER);
        }
        text.into_bytes()
    };
    let text = match text {
        [0xef, 0xbb, 0xbf, rest @ ..] => rest.to_vec(),
        [0xff, 0xfe, rest @ ..] => from_utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => from_utf16(rest, u16::from_be_bytes),
        _ => text.to_vec(),
    };
    let is_space = |bytes: &[u8]| match str::from_utf8(bytes) {
        Ok(text) => text.chars().count() == 1 && text.chars().all(char::is_whitespace),
        Err(_) => false,
    };
    // It need not be UTF-8, and a space has at most 3 bytes.
    let mut rest = text.as_slice();
    while let Some(end) = (1..=rest.len().min(3)).find(|end| is_space(&rest[..*end])) {
        rest = &rest[end..];
    }
    while let Some(count) = (1..=rest.len().min(3)).find(|count| is_space(&rest[rest.len() - count..])) {
        rest = &rest[..rest.len() - count];
    }
    rest.to_vec()
}

/// One line, without its end.
fn typed_password() -> io::Result<Vec<u8>> {
    let is_terminal = io::stdin().is_terminal();
    if is_terminal {
        // The standard library can read a terminal's settings but not change them.
        if shows_what_is_typed() {
            let message = "the terminal would show it. Run `read -rs RESTIC_PASSWORD; export RESTIC_PASSWORD` first";
            return Err(io::Error::other(message));
        }
        eprint!("password: ");
    }
    let mut line = Vec::new();
    io::stdin().lock().read_until(b'\n', &mut line)?;
    if is_terminal {
        eprintln!();
    }
    for end in [b'\n', b'\r'] {
        if line.last() == Some(&end) {
            line.pop();
        }
    }
    Ok(line)
}

fn shows_what_is_typed() -> bool {
    let mut settings = [0; SETTINGS_BYTES];
    std::os::linux::ioctl_tcgets(0, TCGETS, &mut settings) != 0 || settings[LOCAL_FLAGS] & ECHO != 0
}

fn chosen<'a>(snapshots: &'a Snapshots, wanted: &[u8]) -> Result<&'a Found, String> {
    let Snapshots { found, ids, faults } = snapshots;
    let name_one = "name the one that you want: `snapshots` lists them";
    if wanted == b"latest" {
        if let Some(fault) = faults.first() {
            return Err(format!("{fault}\nit might be the latest snapshot, so {name_one}"));
        }
        if let [.., other, last] = found.as_slice()
            && other.snapshot.time == last.snapshot.time
        {
            return Err(format!("{} and {} have the same time, so {name_one}", other.id, last.id));
        }
        return found.last().ok_or_else(|| "the repository has no snapshot".to_string());
    }
    let name = quoted(wanted);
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
    output.write_all(text.as_bytes()).and_then(|()| output.flush()).map_err(|error| format!("standard output: {error}"))
}

/// So many digits of its id, its time, host and paths.
fn described(found: &Found, digits: usize) -> String {
    let snapshot = &found.snapshot;
    let paths: Vec<_> = snapshot.paths.iter().map(|path| quoted(path)).collect();
    let time = String::from_utf8_lossy(&snapshot.written_time);
    format!("{}  {time}  {}  {}", &found.id[..digits], quoted(&snapshot.hostname), paths.join(" "))
}

/// How many digits tell each of these ids from the others, and at least so many as are asked. The ids are in order.
fn digits(ids: &[String], least: usize) -> usize {
    let shared = |both: &[String]| both[0].bytes().zip(both[1].bytes()).take_while(|(one, other)| one == other).count();
    ids.windows(2).map(|both| shared(both) + 1).fold(least, usize::max)
}

fn print_snapshots(snapshots: &Snapshots, least_digits: usize) -> Result<bool, Failure> {
    let Snapshots { found, ids, faults } = snapshots;
    let digits = digits(ids, least_digits);
    let mut lines: Vec<String> = found.iter().map(|found| described(found, digits)).collect();
    lines.push(counted(found.len(), "snapshot"));
    lines.extend(as_faults(faults));
    print(&lines)?;
    Ok(!faults.is_empty())
}

fn counted(count: usize, what: &str) -> String {
    if count == 1 { format!("1 {what}") } else { format!("{count} {what}s") }
}

/// Each on a line that starts in one way, whatever command was given.
fn as_faults(faults: &[Error]) -> impl Iterator<Item = String> + '_ {
    faults.iter().map(|fault| format!("fault: {fault}"))
}

fn shown(path: &Path) -> String {
    quoted(path.as_os_str().as_bytes())
}

fn print_report(report: &Report) -> Result<bool, Failure> {
    let mut lines: Vec<String> = as_faults(&report.faults).collect();
    let snapshots = counted(report.snapshots, "snapshot");
    let trees = counted(report.trees, "tree");
    lines.push(format!("{snapshots}, {trees} and {} checked", counted(report.packs, "pack")));
    if report.unlisted_packs > 0 {
        lines.push(format!("{} in no index file, and so not counted", counted(report.unlisted_packs, "pack")));
    }
    if let Some(still_missing) = &report.still_missing {
        lines.push("`restore` uses those packs too. With them, this is missing:".to_string());
        lines.extend(if still_missing.is_empty() {
            vec!["  nothing".to_string()]
        } else {
            still_missing.iter().map(|fault| format!("  {fault}")).collect()
        });
    }
    let is_sound = report.faults.is_empty();
    lines.push(if is_sound { "no faults".to_string() } else { counted(report.faults.len(), "fault") });
    print(&lines)?;
    Ok(!is_sound)
}

/// Says of each thing in the snapshot that is not in the target what it is, and at the end where the target is.
fn print_restored(restored: &Restored) -> Result<bool, Failure> {
    let mut lines = Vec::new();
    for (path, what) in &restored.left_out {
        let what = match what {
            LeftOut::Special => "a device, socket or pipe is not restored",
            LeftOut::Attributes => "its extended attributes are not restored",
            LeftOut::HardLink => "it had other names, and is restored as a file of its own",
            LeftOut::SpecialBits => "its setuid, setgid or sticky bit is not restored",
        };
        lines.push(format!("left out: {}: {what}", shown(path)));
    }
    for ((user, group), count) in &restored.owners {
        lines.push(format!("left out: the owner of {count} of the entries, user {user} and group {group}"));
    }
    lines.extend(as_faults(&restored.faults));
    for (path, what) in &restored.missing {
        let path = if path.as_os_str().is_empty() { "the snapshot".to_string() } else { shown(path) };
        lines.push(match what {
            Missing::Entry(error) => format!("missing: {path}: {error}"),
            Missing::Content(error) => format!("missing: what was in {path}: {error}"),
            Missing::End(error) => format!("missing: the end of {path}: {error}"),
            Missing::Pieces(count, all, error) => {
                format!("missing: {count} of the {all} pieces of {path}, which has zeros there: {error}")
            }
            Missing::Rest(offset, error) => format!("missing: {path} from byte {offset} on, which is where it ends now: {error}"),
            Missing::Size(said, found) => {
                format!("missing: the size of {path}: it should have {said} bytes, and the snapshot has {found}, which are restored")
            }
            Missing::Marks(error) => format!("missing: the permissions or the time of {path}: {error}"),
        });
    }

    if restored.unlisted_packs > 0 {
        lines.push(format!("{} in no index file, which were used too", counted(restored.unlisted_packs, "pack")));
    }
    let files = counted(restored.files, "file");
    let folders = counted(restored.folders, "folder");
    let links = counted(restored.links, "link");
    lines.push(format!("{files} with {} bytes, {folders} and {links} restored", restored.bytes));
    let folder = shown(&restored.folder);
    let is_complete = restored.missing.is_empty();
    let end = if is_complete {
        format!("complete, but for what is said to be left out: {folder}")
    } else {
        format!("NOT COMPLETE, as the lines say that start with `missing:`: {folder}")
    };
    lines.push(end.clone());
    // The restore is done by now, so whoever reads only the error must learn how it ended.
    print(&lines).map_err(|error| format!("{error}\nthis is about the report. The restore ended: {end}"))?;
    Ok(!is_complete || !restored.faults.is_empty())
}
