//! Where the password comes from.

use std::env;
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use store::quoted;

const FILE: &str = "RESTIC_PASSWORD_FILE";
const VARIABLE: &str = "RESTIC_PASSWORD";

/// The bytes of a `struct termios`, the place of its local flags in there, and the flag that shows what is typed.
const SETTINGS_BYTES: usize = 36;
const LOCAL_FLAGS: usize = 12;
const ECHO: u8 = 8;
const TCGETS: u32 = 0x5401;

/// The password, from the same places in the same order as restic has them.
pub fn password() -> Result<Vec<u8>, String> {
    read_password(false)
}

fn read_password(new: bool) -> Result<Vec<u8>, String> {
    if let Some(path) = set(FILE) {
        let path = PathBuf::from(path);
        let text = std::fs::read(&path).map_err(|error| format!("{}: {error}", quoted(path.as_os_str().as_bytes())))?;
        return Ok(password_in(&text));
    }
    if let Some(password) = set(VARIABLE) {
        return Ok(password.into_vec());
    }
    typed_password("password: ", new)
}

/// The same for a new repository. On a terminal it is asked for once more, since nobody saw a mistake in it. That holds for the
/// variable too: a shell's `read -s` filled it. What is in a file can be looked at.
pub fn new_password() -> Result<Vec<u8>, String> {
    let first = read_password(true)?;
    if first.is_empty() {
        return Err("the password is empty, and restic opens no such repository without a special option".to_string());
    }
    if set(FILE).is_some() || !io::stdin().is_terminal() || typed_password("the new password once more: ", true)? == first {
        return Ok(first);
    }
    let first_one = if set(VARIABLE).is_some() { format!("the one in {VARIABLE}") } else { "the first one".to_string() };
    Err(format!("this is not {first_one}, so nothing was made"))
}

/// A variable without a value counts as none, as for restic.
fn set(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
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

fn typed_password(prompt: &str, new: bool) -> Result<Vec<u8>, String> {
    // The standard library can read a terminal's settings but not change them.
    if io::stdin().is_terminal() && shows_what_is_typed() {
        return Err("the terminal would show the password. Run `rattlic.sh` in place of `rattlic`, which hides it".to_string());
    }
    typed_line(prompt, new).map_err(|error| format!("the password can't be read: {error}"))
}

/// One line, without its end.
// `tests/secret_time.txt` follows the password from where this function returns it.
#[inline(never)]
fn typed_line(prompt: &str, new: bool) -> io::Result<Vec<u8>> {
    let is_terminal = io::stdin().is_terminal();
    if is_terminal {
        write!(io::stderr(), "{prompt}")?;
    }
    let mut line = Vec::new();
    io::stdin().lock().read_until(b'\n', &mut line)?;
    if is_terminal {
        // It only ends the line of the prompt.
        let _ = writeln!(io::stderr());
        // Linux can discard the end of both entries and still deliver 4095 bytes and a newline.
        if new && line.len() >= 4096 {
            return Err(io::Error::other("the terminal may have cut the password short. Use RESTIC_PASSWORD_FILE. Nothing was made"));
        }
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
