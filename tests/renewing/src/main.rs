//! Makes a backup as `rattlic backup` does, but writes its lock again every second, so that a test need not wait for minutes.
//! Usage: renewing REPOSITORY PATH, with the password in RESTIC_PASSWORD. It ends with 2 if there is no snapshot to rely on.

use std::env;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use store::{Error, Repository};

const RENEWAL: Duration = Duration::from_secs(1);

fn main() -> ExitCode {
    let places: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    match back_up(&places) {
        Ok(id) => {
            println!("complete: snapshot {id}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

fn back_up(places: &[PathBuf]) -> Result<String, Error> {
    let password = env::var_os("RESTIC_PASSWORD").unwrap_or_default().into_vec();
    let backup = Repository::open(&places[0], &password)?.backup(&places[1..], RENEWAL, |_, _| {})?;
    Ok(backup.id)
}
