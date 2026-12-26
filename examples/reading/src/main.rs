//! A pipe supplies the password as bytes ending at EOF. Use made-up data only.
//! reading FOLDER catalog | reading FOLDER tree|inventory|stream ID PATH [LIMIT]
//! Only exit 0 commits stdout. The other modes exercise error handling in tests/reader.py.

mod checked;

use reader::{Answer, Error, Keys, Reader};
use std::env;
use std::io::{self, Read, Write};
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(why) => {
            eprintln!("{why}");
            ExitCode::from(2)
        }
    }
}

fn accept<T>(answer: Answer<T>) -> (T, bool) {
    match answer {
        Answer::Complete(value) => (value, true),
        Answer::Partial(value, faults) => {
            for why in faults {
                eprintln!("{why}");
            }
            (value, false)
        }
    }
}

fn run() -> Result<bool, Error> {
    let args: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let bad = || Error::Reading(PathBuf::new(), "expected FOLDER MODE [ID PATH [LIMIT]]".to_string());
    let [folder, mode, rest @ ..] = &args[..] else { return Err(bad()) };
    let mode = mode.to_str().ok_or_else(bad)?;
    let expected = match mode {
        "catalog" | "ids" | "require" | "key" | "wrong-key" => 0,
        "inventory" | "stop" | "stream" | "fail" => 2,
        "tree" => 3,
        _ => return Err(bad()),
    };
    if rest.len() != expected {
        return Err(bad());
    }
    let reader = if mode == "key" || mode == "wrong-key" {
        // The synthetic fixture from tests/forge.py.
        let first = if mode == "key" { b'e' } else { b'z' };
        Reader::with_key(folder, Keys { encryption: [first; 32], nonce: [b'k'; 16], r: [b'r'; 16] })?
    } else {
        let mut password = Vec::new();
        io::stdin().read_to_end(&mut password).map_err(|_| bad())?;
        Reader::open(folder, &password)?
    };
    if rest.is_empty() {
        let catalog = reader.snapshots();
        if mode == "require" {
            return Ok(catalog.require().is_ok());
        }
        let (catalog, whole) = accept(catalog);
        if mode == "ids" {
            for id in catalog.ids {
                println!("{id}");
            }
            return Ok(whole);
        }
        for item in catalog.found {
            println!("{} {}", item.id, item.incomplete());
        }
        return Ok(whole);
    }
    let [id, path, options @ ..] = rest else { return Err(bad()) };
    let id = id.to_str().ok_or_else(bad)?;
    match mode {
        "tree" => {
            let limit = options.first().and_then(|n| n.to_str()?.parse::<usize>().ok()).ok_or_else(bad)?;
            let (pages, whole) = accept(reader.tree(id, path, limit)?);
            let mut start = 0;
            while let Some(nodes) = checked::window(&pages, start) {
                println!("page {start}");
                for item in nodes {
                    println!("{:?}", item.name);
                }
                start += nodes.len();
            }
            Ok(whole)
        }
        "inventory" | "stop" => {
            let answer = reader.inventory(id, path, |entry| {
                println!("{:?} {:?}", entry.path.as_os_str().as_bytes(), entry.size);
                if mode == "stop" { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            })?;
            Ok(accept(answer).1)
        }
        "stream" | "fail" => {
            let size = reader.stream(id, path, |piece| {
                if mode == "fail" {
                    return Err(io::Error::other("sink closed"));
                }
                io::stdout().write_all(checked::payload(piece))
            })?;
            io::stdout().flush().map_err(|e| Error::Reading(path.clone(), format!("standard output: {e}")))?;
            eprintln!("complete {size}");
            Ok(true)
        }
        _ => Err(bad()),
    }
}
