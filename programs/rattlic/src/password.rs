//! Where the password comes from.

use std::env;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use store::quoted;

/// The bytes of a `struct termios`, the place of its local flags in there, and the flag that shows what is typed.
const SETTINGS_BYTES: usize = 36;
const LOCAL_FLAGS: usize = 12;
const ECHO: u8 = 8;
const TCGETS: u32 = 0x5401;

/// The password, from the same places in the same order as restic has them.
pub fn password() -> Result<Vec<u8>, String> {
    let set = |name| env::var_os(name).filter(|value| !value.is_empty());
    if let Some(path) = set("RESTIC_PASSWORD_FILE") {
        let path = PathBuf::from(path);
        let text = std::fs::read(&path).map_err(|error| format!("{}: {error}", quoted(path.as_os_str().as_bytes())))?;
        return Ok(password_in(&text));
    }
    if let Some(password) = set("RESTIC_PASSWORD") {
        return Ok(password.into_vec());
    }
    typed_password().map_err(|error| format!("the password can't be read: {error}"))
}

/// The same for a new repository. What is typed on a terminal is asked for twice, since nobody sees a mistake in it.
pub fn new_password() -> Result<Vec<u8>, String> {
    let first = password()?;
    if first.is_empty() {
        return Err("the password is empty, and restic opens no such repository without a special option".to_string());
    }
    let is_set = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    let is_typed = !is_set("RESTIC_PASSWORD_FILE") && !is_set("RESTIC_PASSWORD") && io::stdin().is_terminal();
    if is_typed && password()? != first {
        return Err("the two passwords differ, so nothing was made".to_string());
    }
    Ok(first)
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
            let message = "the terminal would show it. Run `IFS= read -rs RESTIC_PASSWORD; export RESTIC_PASSWORD` first";
            return Err(io::Error::other(message));
        }
        write!(io::stderr(), "password: ")?;
    }
    let mut line = Vec::new();
    io::stdin().lock().read_until(b'\n', &mut line)?;
    if is_terminal {
        // It only ends the line of the prompt.
        let _ = writeln!(io::stderr());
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
