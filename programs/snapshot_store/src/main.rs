//! Lists the snapshots of a repository made by restic, checks it, and restores from it.

use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use store::{Depth, Error, Found, LeftOut, Missing, Report, Repository, Restored, Room, Snapshots};

const USAGE: &str = "\
usage: snapshot_store snapshots REPOSITORY
       snapshot_store check [--read-data] REPOSITORY
       snapshot_store restore [--skip-space-check] REPOSITORY SNAPSHOT TARGET

SNAPSHOT is the start of a snapshot's name, or `latest`. TARGET is a folder that does not exist yet.
The password comes from RESTIC_PASSWORD, from the file that RESTIC_PASSWORD_FILE names, or from the standard input.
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
            for line in message.lines() {
                eprintln!("{}", visible(line));
            }
            ExitCode::from(status)
        }
    }
}

/// Does what is asked, and says whether it had to print a line that starts with `fault:` or `missing:`.
fn run(arguments: &[OsString]) -> Result<bool, Failure> {
    let words: Vec<&[u8]> = arguments.iter().map(|argument| argument.as_encoded_bytes()).collect();
    match words[..] {
        [b"snapshots", _] => print_snapshots(&open(&arguments[1])?.snapshots()),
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
    print(&[format!("restoring {}", described(found))])?;
    let mut restored = repository.restore(found, Path::new(&arguments[2]), room)?;
    restored.faults.extend(snapshots.faults);
    print_restored(&restored)
}

fn open(folder: &OsString) -> Result<Repository, Failure> {
    Ok(Repository::open(Path::new(folder), &password()?)?)
}

/// The password as restic takes it: a line's end behind it does not belong to it, unless it comes from the variable.
fn password() -> Result<Vec<u8>, String> {
    if let Some(password) = env::var_os("RESTIC_PASSWORD") {
        return Ok(password.into_vec());
    }
    let mut text = match env::var_os("RESTIC_PASSWORD_FILE") {
        Some(path) => {
            let path = PathBuf::from(path);
            std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?
        }
        None => typed_password().map_err(|error| format!("the password can't be read: {error}"))?,
    };
    while let Some(b'\n' | b'\r') = text.last() {
        text.pop();
    }
    Ok(text)
}

fn typed_password() -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    if !io::stdin().is_terminal() {
        io::stdin().read_to_end(&mut text)?;
        return Ok(text);
    }
    // The standard library can read a terminal's settings but not change them.
    if shows_what_is_typed() {
        let message = "the terminal would show it. Run `read -rs RESTIC_PASSWORD; export RESTIC_PASSWORD` first";
        return Err(io::Error::other(message));
    }
    eprint!("password: ");
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    eprintln!();
    Ok(line.into_bytes())
}

fn shows_what_is_typed() -> bool {
    let mut settings = [0; SETTINGS_BYTES];
    std::os::linux::ioctl_tcgets(0, TCGETS, &mut settings) != 0 || settings[LOCAL_FLAGS] & ECHO != 0
}

fn chosen<'a>(snapshots: &'a Snapshots, wanted: &[u8]) -> Result<&'a Found, String> {
    let name = String::from_utf8_lossy(wanted);
    let Snapshots { found, faults } = snapshots;
    if wanted == b"latest" {
        if let Some(fault) = faults.first() {
            return Err(format!("{fault}\nit might be the latest snapshot, so name the one that you want: `snapshots` lists them"));
        }
        return found.last().ok_or_else(|| "the repository has no snapshot".to_string());
    }
    let mut fitting = found.iter().filter(|found| !wanted.is_empty() && found.id.as_bytes().starts_with(wanted));
    match (fitting.next(), fitting.next()) {
        (Some(found), None) => Ok(found),
        (Some(_), Some(_)) => Err(format!("more than one snapshot's name starts with {name}")),
        (None, _) if faults.is_empty() => Err(format!("there is no snapshot {name}")),
        (None, _) => Err(format!("there is no snapshot {name} among those that can be read")),
    }
}

/// Prints lines, and says if that fails, since a list that is cut short looks like a whole one.
fn print(lines: &[String]) -> Result<(), String> {
    let mut text = String::new();
    for line in lines {
        text.push_str(&visible(line));
        text.push('\n');
    }
    let mut output = io::stdout().lock();
    output.write_all(text.as_bytes()).and_then(|()| output.flush()).map_err(|error| format!("standard output: {error}"))
}

/// The start of its name, its time, host and paths.
fn described(found: &Found) -> String {
    let snapshot = &found.snapshot;
    let paths: Vec<_> = snapshot.paths.iter().map(|path| String::from_utf8_lossy(path)).collect();
    let time = String::from_utf8_lossy(&snapshot.written_time);
    let host = String::from_utf8_lossy(&snapshot.hostname);
    format!("{}  {time}  {host}  {}", &found.id[..8], paths.join(" "))
}

fn print_snapshots(snapshots: &Snapshots) -> Result<bool, Failure> {
    let Snapshots { found, faults } = snapshots;
    let mut lines: Vec<String> = found.iter().map(described).collect();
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

/// The text without characters that a terminal would obey, since names come from the repository.
fn visible(text: &str) -> String {
    let mut shown = String::new();
    for character in text.chars() {
        if character.is_control() {
            shown.push_str(&format!("{}", character.escape_default()));
        } else {
            shown.push(character);
        }
    }
    shown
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
        lines.push(format!("left out: {}: {what}", path.display()));
    }
    for ((user, group), count) in &restored.owners {
        lines.push(format!("left out: the owner of {count} of the entries, user {user} and group {group}"));
    }
    lines.extend(as_faults(&restored.faults));
    for (path, what) in &restored.missing {
        let path = if path.as_os_str().is_empty() { "the snapshot".to_string() } else { path.display().to_string() };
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
    let folder = restored.folder.display();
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
