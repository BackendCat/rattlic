# Read a local restic repository

Three example callers. Their names describe use cases, not integrations.

[Restic Browser](https://github.com/emuell/restic-browser) shows one folder.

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
show(pages.page(0));
```

[restic-exporter](https://github.com/ngosang/restic-exporter) could count logical bytes.
Skip publication on any incomplete result.

```rust
let reader = Reader::open(folder, password)?;
let catalog = reader.snapshots().require()?;
let mut bytes = 0u64;
for backup in catalog.found {
    reader.inventory(&backup.id, Path::new("/"), |entry| {
        let Some(sum) = bytes.checked_add(entry.size.unwrap_or(0)) else { return ControlFlow::Break(()) };
        bytes = sum;
        ControlFlow::Continue(())
    })?.require()?;
}
publish(bytes);
```

[Backrest](https://github.com/garethgeorge/backrest) can stage one file for recovery.

```rust
let reader = Reader::with_key(folder, key)?;
let mut stage = private_stage()?;
let result = reader.stream(id, path, |piece| {
    stage.write_all(piece.bytes())
});
match result {
    Ok(size) => publish(stage, size),
    Err(why) => discard(stage, why),
}
```
