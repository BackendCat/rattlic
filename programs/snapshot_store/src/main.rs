//! Lists the snapshots of a repository made by restic, checks it, and restores from it.

use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use store::{Depth, Found, LeftOut, Report, Repository, Restored};

const USAGE: &str = "\
usage: snapshot_store snapshots REPOSITORY
       snapshot_store check [--read-data] REPOSITORY
       snapshot_store restore REPOSITORY SNAPSHOT TARGET

SNAPSHOT is the start of a snapshot's name, or `latest`. TARGET is a folder that does not exist yet.
The password comes from RESTIC_PASSWORD, from the file that RESTIC_PASSWORD_FILE names, or from the standard input.
Nothing is written into the repository. It ends with 0 if all is well, with 1 if `check` finds a fault, and with 2 if it
can't do what it was asked.";

/// The bytes of a `struct termios`, the place of its local flags in there, and the flag that shows what is typed.
const SETTINGS_BYTES: usize = 36;
const LOCAL_FLAGS: usize = 12;
const ECHO: u8 = 8;
const TCGETS: u32 = 0x5401;

fn main() -> ExitCode {
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    match run(&arguments) {
        Ok(code) => code,
        Err(message) => {
            for line in message.lines() {
                eprintln!("{}", visible(line));
            }
            ExitCode::from(2)
        }
    }
}

fn run(arguments: &[OsString]) -> Result<ExitCode, String> {
    let words: Vec<&[u8]> = arguments.iter().map(|argument| argument.as_encoded_bytes()).collect();
    match words[..] {
        [b"snapshots", _] => {
            print_snapshots(&open(&arguments[1])?.snapshots().map_err(told)?)?;
            Ok(ExitCode::SUCCESS)
        }
        [b"check", b"--read-data", _] => print_report(&open(&arguments[2])?.check(Depth::Everything)),
        [b"check", _] => print_report(&open(&arguments[1])?.check(Depth::Structure)),
        [b"restore", _, wanted, _] => {
            let repository = open(&arguments[1])?;
            let snapshots = repository.snapshots().map_err(told)?;
            let restored = repository.restore(chosen(&snapshots, wanted)?, Path::new(&arguments[3])).map_err(told)?;
            print_restored(&restored)?;
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(USAGE.to_string()),
    }
}

fn told(error: store::Error) -> String {
    error.to_string()
}

fn open(folder: &OsString) -> Result<Repository, String> {
    Repository::open(Path::new(folder), &password()?).map_err(told)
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

fn chosen<'a>(snapshots: &'a [Found], wanted: &[u8]) -> Result<&'a Found, String> {
    let name = String::from_utf8_lossy(wanted);
    if wanted == b"latest" {
        return snapshots.last().ok_or_else(|| "the repository has no snapshot".to_string());
    }
    let mut fitting = snapshots.iter().filter(|found| !wanted.is_empty() && found.id.as_bytes().starts_with(wanted));
    match (fitting.next(), fitting.next()) {
        (Some(found), None) => Ok(found),
        (Some(_), Some(_)) => Err(format!("more than one snapshot's name starts with {name}")),
        (None, _) => Err(format!("there is no snapshot {name}")),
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

fn print_snapshots(snapshots: &[Found]) -> Result<(), String> {
    let mut lines = Vec::new();
    for found in snapshots {
        let snapshot = &found.snapshot;
        let paths: Vec<_> = snapshot.paths.iter().map(|path| String::from_utf8_lossy(path)).collect();
        let time = String::from_utf8_lossy(&snapshot.written_time);
        let host = String::from_utf8_lossy(&snapshot.hostname);
        lines.push(format!("{}  {time}  {host}  {}", &found.id[..8], paths.join(" ")));
    }
    lines.push(format!("{} snapshots", snapshots.len()));
    print(&lines)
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

fn print_report(report: &Report) -> Result<ExitCode, String> {
    let mut lines: Vec<String> = report.faults.iter().map(|fault| format!("{fault}")).collect();
    lines.push(format!("{} snapshots, {} trees and {} packs checked", report.snapshots, report.trees, report.packs));
    if report.unlisted_packs > 0 {
        lines.push(format!("{} packs are in no index file, which does no harm", report.unlisted_packs));
    }
    let is_sound = report.faults.is_empty();
    lines.push(if is_sound { "no faults".to_string() } else { format!("{} faults", report.faults.len()) });
    print(&lines)?;
    Ok(if is_sound { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

fn print_restored(restored: &Restored) -> Result<(), String> {
    let mut lines = Vec::new();
    for (path, what) in &restored.left_out {
        let what = match what {
            LeftOut::Special => "a device, socket or pipe is not restored",
            LeftOut::Attributes => "its extended attributes are not restored",
            LeftOut::HardLink => "it had other names, and is restored as a file of its own",
            LeftOut::SpecialBits => "its setuid, setgid or sticky bit is not restored",
        };
        lines.push(format!("{}: {what}", path.display()));
    }
    let Restored { files, folders, links, bytes, .. } = restored;
    lines.push(format!("{files} files with {bytes} bytes, {folders} folders and {links} links restored"));
    print(&lines)
}
