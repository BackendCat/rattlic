# Read a local restic repository

To list one folder, ask for all its children and require a complete answer
before displaying them. Use the full lowercase snapshot id.

```rust
let reader = Reader::open(folder, password)?;
let nodes = reader.folder(id, path)?.require()?;
show(&nodes);
```

[First use](first-use.md) builds a [working caller](../examples/reading/src/main.rs)
with `@rattlic//reader` and `@rattle//library/std`. It reads local restic
format versions 1 and 2. The handle has no operation to lock, change or
remove anything.

The sketches here use `reader::{Answer, Reader, Receipt}`, `std::path::Path`,
`std::ops::ControlFlow` and `std::io::Write`. Both paths are `&Path`.
The password is `&[u8]`, the id is `&str` and a page limit is `usize`.
The application provides `show(&[reader::Node])`, warnings, metrics and
private storage. Its error type accepts both `reader::Error` and
`Vec<reader::Error>`.

## When the compiler says a value is lost

```text
error: a value that can't be dropped is lost here; pass it on, or give its type `Drop` by a derive or a bound
```

The first `?` on `folder`, `tree` or `inventory` handles failure to carry
out the request. The remaining `Answer` can still have gaps. Call
`.require()?` to return the faults to your caller, or match both cases
as below. With `snapshots()`, go straight to `.require()?`. With
`stream`, use `let Receipt(bytes) = reader.stream(id, path, take)?;`.
The compiler requires an explicit decision. It cannot check whether
you display the warnings or publish bytes too soon.

`Error` implements `Display` and `Debug`. For specific actions use
`no_repository()`, `wrong_password()`, `no_such_path()` or `changed()`.
`unfinished_snapshot()` gives an optional path. Keep a fallback for all
other failures. The wording can change.

## Three ways to use the reader

These sketches illustrate tasks the linked programs perform. They do
not use rattlic today.

[Restic Browser](https://github.com/emuell/restic-browser) shows a folder.
For a paged display, keep any warning visible across page turns. Start
at offset zero and follow `next`. A single page can be just a preview.

```rust
let reader = Reader::open(folder, password)?;
let pages = match reader.tree(id, path, limit)? {
    Answer::Complete(pages) => pages,
    Answer::Partial(pages, why) => {
        warn(why);
        pages
    }
};
let mut start = 0;
while let Some(page) = pages.page(start) {
    show(page.nodes);
    let Some(next) = page.next else { break };
    start = next;
}
```

[restic-exporter](https://github.com/ngosang/restic-exporter) collects
metrics. Sum the lengths reported for every path in every snapshot.
This counts hard links, shared pieces and backups marked incomplete.
Check `backup.incomplete()` before counting to exclude marked backups.
An overflow stops the walk and makes `require()` fail.

```rust
let reader = Reader::open(folder, password)?;
let mut bytes = 0u64;
for backup in reader.snapshots().require()?.found {
    reader.inventory(&backup.id, Path::new("/"), |entry| {
        let Some(sum) = bytes.checked_add(entry.reported_size.unwrap_or(0)) else { return ControlFlow::Break(()) };
        bytes = sum;
        ControlFlow::Continue(())
    })?.require()?;
}
publish(bytes);
```

[Backrest](https://github.com/garethgeorge/backrest) offers file recovery.
Stage output privately outside the repository. A missing piece or a length
mismatch can cause failure even after the last write. In `publish`, check
the final flush and any required sync before making the file visible.
Discard the stage if either fails.

```rust
let reader = Reader::with_key(folder, key)?;
let mut stage = private_stage()?;
let result = reader.stream(id, path, |piece| {
    stage.write_all(piece.bytes())
});
match result {
    Ok(Receipt(size)) => publish(stage, size),
    Err(why) => discard(stage, why),
}
```

## What a result covers

`Reader::open(&Path, &[u8])` tries the supplied password bytes.
`Reader::with_key(&Path, Keys)` takes the decoded repository key.
Its fields are `encryption` (32 bytes), `nonce` (the 16 bytes called `k` by
restic) and `r` (16 bytes). Both return `Result<Reader, Error>` and check
the encrypted config and format version. Neither prompts, reads an
environment variable nor prints the secret. The caller handles entry and
storage of credentials. Memory is not wiped on drop.

Snapshot paths start at the stored root. An empty path and `/` name
that root. Components are Unix bytes. A trailing slash requires a folder.
The reader never follows a link inside the snapshot.

| Call | What a complete answer covers |
| --- | --- |
| `snapshots() -> Answer<Catalog>` | `found` holds decoded snapshots oldest first. Each has an `id: String`, a `snapshot` and an `incomplete()` flag set by the `incomplete` tag or the mark in `program_version`. `ids` lists recognized final names in id order, including damaged ones. A temporary name, failed lookup or observed change makes the catalog partial. |
| `folder(id, path) -> Result<Answer<Vec<Node>>, Error>` | All immediate children in stored order. A node's optional size is the writer's claim. |
| `tree(id, path, limit) -> Result<Answer<Pages>, Error>` | The same children with a positive page size. `page(start)` returns `None` past the last entry. Each `Page` borrows `nodes` and gives the next offset or `None` at the end. Even a partial folder can have zero pages. |
| `inventory(id, from, tell) -> Result<Answer<()>, Error>` | Calls `tell(Entry)` for the selected entry and its descendants, parent first. At the root it starts with the children. `ControlFlow::Break(())` always makes the answer partial. |
| `stream(id, path, take) -> Result<Receipt, Error>` | Calls `take(&Named) -> io::Result<()>` once per verified piece in file order, including repetitions. Success reports the total byte count as a `u64`. An empty file can succeed without a callback. |

An inventory entry has a borrowed `path: &Path`, `kind: EntryKind`,
`modified: String` in UTC and `reported_size: Option<u64>`. Copy the path
with `entry.path.to_path_buf()` to keep it after the callback. For a file,
the index or pack header lengths must agree with any recorded size. A gap
or disagreement gives `None` and a fault. Other kinds have no size.
If no size was recorded, an incorrect index length can pass unnoticed.
A complete inventory makes no promise that the payloads can be read.
Use `stream` for one file or `rattlic check --read-data` for the repository.

A complete catalog covers the snapshot files observed. A deleted snapshot
can leave no trace. Keep earlier ids if you need to detect a disappearance.

## Costs and concurrency

Use a stable folder and working directory. Repository files can be
symlinks. No lock or atomic view protects a series of calls. For a
consistent export, use a quiet copy. Opening verifies the config once.
Each folder, tree, inventory or stream request reads the selected snapshot
and builds the index again. Paging holds the entire decoded folder in
memory. The inventory keeps pending siblings. Streaming keeps the piece
ids and decodes one piece at a time. Large indexes, wide trees and large
pieces still need memory. Treat paths, metadata and error text as private
data. See the [guarantees](guarantees.md#the-read-only-library) for what
the proofs and tests cover.
