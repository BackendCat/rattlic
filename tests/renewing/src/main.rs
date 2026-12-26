//! Makes a backup as `rattlic backup` does, or without a path prunes as `rattlic prune` does, but writes its lock again every second,
//! so that a test need not wait for minutes.
//! Usage: renewing REPOSITORY [PATH], with the password in RESTIC_PASSWORD. It ends with 2 if that failed.

use std::env;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use store::{Error, Repository};

const RENEWAL: Duration = Duration::from_secs(1);

fn main() -> ExitCode {
    let places: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    match run(&places) {
        Ok(end) => {
            println!("{end}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

fn run(places: &[PathBuf]) -> Result<String, Error> {
    let password = env::var_os("RESTIC_PASSWORD").unwrap_or_default().into_vec();
    let repository = Repository::open(&places[0], &password)?;
    if places.len() == 1 {
        return Ok(format!("{} packs removed", repository.prune(RENEWAL)?.packs.files));
    }
    Ok(format!("complete: snapshot {}", repository.backup(&places[1..], None, RENEWAL, |_, _| {})?.id))
}
