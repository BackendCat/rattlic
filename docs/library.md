# Read a local restic repository

Use `@rattlic//reader` to browse a backup, measure its contents or read one
regular file. The handle has no operation to change, lock or remove anything.
It reads the same local format versions 1 and 2 as the program. See
[first use](first-use.md) for a complete build and [guarantees](guarantees.md#the-read-only-library)
for the proof boundary.

## Three callers

These are sketches for tasks the linked programs perform. They do not use
rattlic today. The application supplies its display, metrics and staging
functions, and converts both `Error` and `Vec<Error>` into its own errors.
[The working example](../examples/reading/src/main.rs) shows the imports,
control flow and error handling.

Import `reader::{Answer, Reader}`, `std::path::Path`, `std::ops::ControlFlow`
and `std::io::Write`. The folder and stored path are `&Path`, the password
is `&[u8]`, the snapshot id is `&str` and the page limit is `usize`.
Each `Found` has an `id: String`. Errors implement `Display` and `Debug`.

An inventory entry has a borrowed `path: &Path`, a `kind: EntryKind` and
a `size: Option<u64>`. Use `entry.path.to_path_buf()` to keep the name
after the callback. Wait for `require()` before showing a list as complete.
An outer `?` alone still leaves an `Answer` that can be partial.

[Restic Browser](https://github.com/emuell/restic-browser) shows one folder.
Keep the warning visible across page turns.

```rust
let reader = Reader::open(folder, password)?;
let pages = reader.tree(id, path, limit)?;
let pages = match pages {
    Answer::Complete(pages) => pages,
    Answer::Partial(pages, why) => {
        warn(why);
        pages
    }
};
let mut start = 0;
while let Some(nodes) = pages.page(start) {
    show(nodes);
    start += nodes.len();
}
```

[restic-exporter](https://github.com/ngosang/restic-exporter) collects
metrics. Count logical bytes stored across snapshots. Skip publication on
a read error or overflow. This counts even snapshots tagged incomplete.
To exclude tagged backups, check `backup.incomplete()` before counting.

```rust
let reader = Reader::open(folder, password)?;
let mut bytes = 0u64;
for backup in reader.snapshots().require()?.found {
    reader.inventory(&backup.id, Path::new("/"), |entry| {
        let Some(sum) = bytes.checked_add(entry.size.unwrap_or(0)) else { return ControlFlow::Break(()) };
        bytes = sum;
        ControlFlow::Continue(())
    })?.require()?;
}
publish(bytes);
```

[Backrest](https://github.com/garethgeorge/backrest) offers file recovery.
Stage the output in private storage outside the repository. Publish only
after checking the final result and finishing the output file. In
`publish`, check the flush of any buffered writer before making the
file visible. A write error can first appear on that flush.

```rust
let reader = Reader::with_key(folder, key)?;
let mut stage = private_stage()?;
let result = reader.stream(id, path, |piece| {
    let bytes = piece.bytes();
    stage.write_all(bytes)
});
match result {
    Ok(size) => publish(stage, size),
    Err(why) => discard(stage, why),
}
```

## What a result covers

`Reader::open(&Path, &[u8])` tries the supplied password bytes.
`Reader::with_key(&Path, Keys)` takes the already decoded repository key.
Its fields are `encryption` (32 bytes), `nonce` (the 16 bytes called `k` by
restic) and `r` (16 bytes). Both return `Result<Reader, Error>` and check
the encrypted config and format version. Neither prompts, reads an
environment variable nor prints the secret. The caller handles entry and
storage of credentials. Memory is not wiped on drop.

Use the entire lowercase snapshot id. A path starts at the stored root.
An empty path and `/` name that root. Components are Unix bytes. A link
is an entry and is never followed inside the snapshot.

| Call | What a complete answer covers |
| --- | --- |
| `snapshots() -> Answer<Catalog>` | `found` holds decoded snapshots oldest first. Each has an `id`, a `snapshot` and an `incomplete()` flag for the writer's tag. `ids` lists all recognized final names in id order, including damaged ones. A temporary name, failed lookup or observed change makes the catalog partial. |
| `tree(id, path, limit) -> Result<Answer<Pages>, Error>` | The immediate children of one folder, in stored order. Give a positive entry count. `page(start)` borrows a slice. Add its length to the zero-based offset until it returns `None`. A partial directory can have zero pages. Each node's optional size is the writer's claim. |
| `inventory(id, from, tell) -> Result<Answer<()>, Error>` | Calls `tell(Entry)` for a selected entry and its descendants, parent first. At the root it starts with the children. A file's size comes from its piece lengths and must agree with any recorded size. Unknown sizes on files give `None` and a fault. Other kinds have no size. `ControlFlow::Break(())` gives a partial result. |
| `stream(id, path, take) -> Result<u64, Error>` | Calls `take(&Named) -> io::Result<()>` once per verified piece in file order, including repetitions. Only `Ok(total)` commits the bytes. An empty file can succeed without a callback. An error can follow the last byte. |

`Err` means the operation failed. `Answer::Partial(value, faults)` gives
the known part and its reasons. Keep both together. `answer.require()`
returns only complete values and otherwise gives back the faults. A
catalog covers the snapshot files observed, even if a writer tagged a
backup incomplete. A deleted snapshot can leave no trace. A complete
inventory counts every path, including hard links and shared pieces.
Lengths come from the index or pack headers. If the snapshot gives
no size, an incorrect index length can go undetected. An inventory
makes no promise that the payloads can be read. Use `stream` to
check one file or `rattlic check --read-data` for the repository.

## Costs and concurrency

Use a stable folder and working directory. Repository files can be
symlinks. No lock or atomic view protects a series of calls. For a
consistent export, use a quiet copy. Opening verifies the config once.
Each tree, inventory or stream request reads the selected snapshot and
builds the index again. Paging holds one decoded directory in memory.
The inventory keeps pending siblings. Streaming keeps the piece ids and
decodes one piece at a time. Large indexes, wide trees and large pieces
still need memory. Treat paths, metadata and error text as private data.
