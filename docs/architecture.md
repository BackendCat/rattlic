# How it is built

        password                 the repository's folder                      the target's folder
           |                    (only opened for reading)                              ^
           v                               |                                           |
    +------------------------------------------------------------------------------------------------+
    |  programs/snapshot_store     arguments, password, texts, exit status                           |
    |  store                       all system calls, threads, order of work                 TESTED   |
    +------------------------------------------------------------------------------------------------+
           | encrypted bytes          ^ texts and pieces             | "open the      ^ next tree,
           v                          | that have their name         |  pack here"    | faults, plan
    +----------------------------------------------+   +---------------------------------------------+
    |  unpacking       open_blob, open_file        |   |  repository    check, index, trees, plan    |
    |                  PROVED                      |   |                snapshots, key files PROVED  |
    +----------------------------------------------+   +---------------------------------------------+
           |                          |                    |            |              |
           v                          v                    v            v              v
    +----------------+   +--------------------+   +------------+   +----------+   +--------------------+
    |  third_party/  |   |  sealing/          |   |  json      |   | encoding |   |  hashing/          |
    |  zstd_decoder  |   |  aes, poly1305     |   |            |   | hex,     |   |  sha256, kdf       |
    |  PROVED: no    |   |  PROVED            |   |  PROVED    |   | Base64   |   |  PROVED            |
    |  overflow      |   |                    |   |            |   | PROVED   |   |                    |
    +----------------+   +--------------------+   +------------+   +----------+   +--------------------+

One rule shapes this: what decides does no input or output, and what does input or output decides as little as possible.
Rattle can prove things about functions from values to values. About a disk it can only say which call was made and what
it answered. So `store` fetches bytes and `repository` says what they mean.

## The way of a piece of a file

1. `store` reads the snapshot and the index files. Each has the SHA-256 of its bytes as its name, and that is compared
   first.
2. `repository` puts the index in order. For a name, it gives the places: pack, offset and length.
3. `store` reads those bytes. `unpacking` checks the authenticator, decrypts, unpacks, hashes, and gives a `Named`.
4. A `Named` is bytes together with their hash. It can be made in one way only, by comparing the two. So everything
   behind this step can rely on it, and nothing is hashed twice.
5. `store` writes it to the place in the file that `plan` gave.

What `aes`, `poly1305`, `zstd_decoder` and the index do before step 4 can only be wrong in one harmless way: the hash
does not fit, and a fault is told, or the program stops. That is why it is enough to prove of the decoder that its
arithmetic stays in range and that it only computes, and not that its bytes are right. For snapshot and index files the
hash is that of the encrypted bytes. There the decoder's bytes count, and only tests stand behind them.

## How `check` knows

`repository::check` owns the whole loop: from the snapshots' trees to the trees below them, each tree once. It gets its
bytes through the trait `Store`, which may answer anything, also something else each time. So its promise does not
depend on the disk. It gives a list of faults, and promises for the empty one that nothing was skipped.

With `--read-data`, `store` first reads all packs, one for each thread. Of each piece it keeps only a `Seen`, the name
of bytes that had it. `check` then looks for every piece of every file among them.

## How `restore` ends well or tells

1. It walks over each distinct tree once and adds up entries and bytes. A tree that is used a thousand times is read
   once and counted a thousand times, so a forged repository is seen through at once. The sum is compared with what the
   target's file system has free.
2. It makes `TARGET.incomplete`, and in it all folders and empty files.
3. Threads fill the files. A lost piece leaves zeros and is noted. An error that would hit every file, such as a full
   disk, ends the restore.
4. Only now it makes the links. Before, no link existed that a write could follow out of the target.
5. Times and permissions of folders come last, from the inside out, since making something in a folder changes its time.
6. `syncfs` waits until all is on the disk, and tells of any write that failed. Then the folder gets its name.

## Why the crates are cut like this

One open goal keeps a whole crate from its verdict, so a crate holds only what belongs together. `unpacking` is the only
one that uses the decoder, and `repository` can be proved, read and used without it.

`hashing` and `sealing` know nothing of each other or of restic. The one thing that restic does in its own way, a
Poly1305 whose nonce is encrypted with AES-128, is put together in `repository/src/sealed.rt`.

## Where to read the promises

| Question | Read |
|---|---|
| What does "no faults" mean? | `check` in `repository/src/check.rt`, `IsComplete` in `repository/specs/Lib.antt` |
| Is what I get what I stored? | `restored-is-stored`, at the end of `repository/lemmas/Restored.antt` |
| What does a piece's name guarantee? | `open_blob` in `unpacking/src/lib.rt`, `Named` in `repository/src/blob.rt` |
| What is JSON here? | `Writes` in `json/specs/Lib.antt`, and `one_reading` in `json/lemmas/OneReading.antt` |
| What may each function do besides computing? | `specs/Allows.antt` in each crate |
