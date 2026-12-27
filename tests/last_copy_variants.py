"""Prepare independent negative builds for LastCopy. Run from the source root.

python3 tests/last_copy_variants.py NEW_DIRECTORY
mkdir -p NEW_DIRECTORY/.cache/upstream
ln -s "$PWD/.cache/upstream/rattle" NEW_DIRECTORY/.cache/upstream/rattle
cd NEW_DIRECTORY
bazel build //programs/rattlic
bazel build --keep_going //variants/...

Use the Rattle checkout described in the README. The normal program must
build. For each steps or repository target check the diagnostic against
the changed decision. Broken syntax, a renamed proof term or an unrelated
failure does not count. Leave the specifications, proofs and tests alone.
The callers should build. Only test the safe caller variants on disposable
data. Do not run no_sync or late_writer.
"""

import shutil
import sys
from pathlib import Path


# One edit per target. These change a decision or the data passed on to the next one.
DECISIONS = {
    "named": ("forget", "Stored::Snapshot, id)", "Stored::Snapshot, [0; 32])"),
    "unclear": ("forget", "!is_unclear(this) &&", "is_unclear(this) &&"),
    "future": ("forget", "!is_later(&this.time, &dates.now)", "is_later(&this.time, &dates.now)"),
    "age": ("forget", "snapshots) >= count", "snapshots) <= count"),
    "files": ("forget", "little_lost(files, lost_files) &&", "(little_lost(files, lost_files) || lost_files > 0) &&"),
    "bytes": ("forget", "&& little_lost(bytes, lost_bytes)", "&& (little_lost(bytes, lost_bytes) || lost_bytes > 0)"),
    "review": ("forget", "checked || !uncovered", "checked || uncovered"),
    "hold": ("forget", "if held {", "if !held {"),
    "count": ("inventory", "    first == again", "    first.len() == again.len()"),
    "short": ("inventory", "    left.is_empty()", "    true"),
    "identity": ("inventory", "if *name != pair.0", "if *name == pair.0"),
    "scan": ("inventory", "same_snapshots(first, again)", "same_snapshots(first, first)"),
    "refuse": ("inventory", "|| !correspond", "|| correspond"),
    "roots": ("inventory", "snapshots.push(pair.1);", "if snapshots.is_empty() { snapshots.push(pair.1); }"),
    "walk": ("inventory", "needs(&self.snapshots,", "needs(&Vec::with_capacity(self.snapshots.len()),"),
    "indexes": ("inventory", "Cleaning::new(needed, files)", "Cleaning::new(needed, Vec::with_capacity(files.len()))"),
    "publish": ("lib", "self.is_index_safe && self.lists_all()", "self.lists_all()"),
    "report": ("lib", "self.is_snapshot_safe = false;", "self.is_snapshot_safe = true;"),
    "rewrite": ("prune", "if !entries.contains(&entry(&pack.id, blob)) {\n                return false;",
                "if !entries.contains(&entry(&pack.id, blob)) {\n                return true;"),
    "stale": ("prune", "self.files = kept;\n        self.is_whole = false;",
              "self.files = kept;\n        self.is_whole = true;"),
    "whole": ("prune", "self.files.push(file);\n        self.is_whole = false;",
              "self.files.push(file);\n        self.is_whole = true;"),
    "relist": ("prune", "&& are_listed(&self.files, ids)", "|| are_listed(&self.files, ids)"),
    "last_index": ("prune", "keeps_needed(&self.files, &self.needed, &gone)",
                   "keeps_needed(&self.files, &self.needed, &BTreeSet::new())"),
    "copies": ("prune", "holds_needed(&pack.blobs, &self.needed)",
               "holds_needed(&Vec::with_capacity(pack.blobs.len()), &self.needed)"),
    "pack": ("prune", "Stored::Pack, pack.id", "Stored::Index, pack.id"),
}

WALK = {
    "child": ("needs", "walk.follow(&nodes);", "walk.follow(&Vec::with_capacity(nodes.len()));"),
    "piece": ("needs", "needed.insert(key(Kind::Data, blob))", "needed.insert(key(Kind::Tree, blob))"),
    "tree": ("needs", "needed.insert(key(Kind::Tree, &tree))", "needed.insert(key(Kind::Data, &tree))"),
}

# The Rust callers are outside the proofs.
# check_last_copy detects the first eight, check_substitution the next two.
# check_power_cuts checks the order in early_read. check_listings checks late_error.
# The final two remove safety checks and are for compilation only.
CALLERS = {
    "lost_answer": ("prune", "for id in &again.ids {", "for id in again.ids.iter().skip(1) {"),
    "wrong_name": ("prune", "opened.push(self.open_snapshot(id)?);",
                   "opened.push(([0; 32], self.open_snapshot(id)?.1));"),
    "permuted": ("prune", "for id in &again.ids {", "for id in again.ids.iter().rev() {"),
    "empty": ("prune", "if listing.ids.is_empty()", "if !listing.ids.is_empty()"),
    "missing_request": ("forget", "self.remove(&removals,", "self.remove(&[],"),
    "no_clear": ("prune", "self.clear(&mut survey, &plan.idle,", "self.clear(&mut survey, &[],"),
    "no_unlink": ("remove", "for removal in removals {", "for removal in removals.iter().take(0) {"),
    "temporary": ("prune", "if !listing.same_other_names", "if listing.same_other_names"),
    "prune_error": ("prune", "opened).ok_or(Error::UnsureSnapshots)", "opened).ok_or(Error::NoSnapshots)"),
    "forget_error": ("forget", "if self.snapshot_names()? != listing {\n            return Err(Error::UnsureSnapshots);",
                     "if self.snapshot_names()? != listing {\n            return Err(Error::NoSnapshots);"),
    "early_read": ("prune", "self.sync_found()?;", "self.snapshot_names()?; self.sync_found()?;"),
    "late_error": ("prune", "survey.listing {\n            return Err(Error::UnsureSnapshots);",
                   "survey.listing {\n            return Err(Error::Changed);"),
    "no_sync": ("prune", "self.sync_found()?;", ""),
    "late_writer": ("prune", "if self.snapshot_names()? != survey.listing", "if false"),
}


def prepare(target):
    target.mkdir()
    for name in (".bazelrc", ".bazelignore", ".bazelversion", "MODULE.bazel", "LICENSE",
                 "chunking", "encoding", "hashing", "json", "programs", "reader", "repository",
                 "sealing", "steps", "store", "tests", "third_party", "tools", "unpacking"):
        entry = Path(name)
        if entry.resolve() in target.resolve().parents:
            raise ValueError("Choose a directory outside the copied tree")
        if entry.is_dir():
            shutil.copytree(entry, target / entry)
        else:
            shutil.copyfile(entry, target / entry)
    for group, crate, suffix in ((DECISIONS, "steps", "rt"), (WALK, "repository", "rt"),
                                 (CALLERS, "store", "rs")):
        for case, (module, before, after) in group.items():
            base = target / "variants" / case
            shutil.copytree(crate, base / crate)
            path = base / crate / "src" / f"{module}.{suffix}"
            text = path.read_text()
            if text.count(before) != 1:
                raise ValueError((case, path, before))
            path.write_text(text.replace(before, after))
            if group is CALLERS:
                for package in ("reader", "programs/rattlic"):
                    shutil.copytree(package, base / package)
                    build = base / package / "BUILD.bazel"
                    text = build.read_text()
                    for dependency in ("reader", "store"):
                        text = text.replace(f'"//{dependency}"', f'"//variants/{case}/{dependency}"')
                    build.write_text(text)


if __name__ == "__main__":
    prepare(Path(sys.argv[1]))
