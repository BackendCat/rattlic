# Read a snapshot from another Rattle program

Build a standalone caller and check it on a disposable backup. The caller
accepts the password through a pipe. Its only dependencies are the public
reader and Rattle's standard library. It lists a folder, walks a snapshot
and copies a file. [The interface](library.md) explains which results
can be partial and how to handle a value the compiler says is lost.

Use x86-64 Linux, Bash, Bazelisk as `bazel`, restic and this source tree.
Use the [same Rattle build as rattlic](../README.md#build-it-yourself).
You also need [passhash at 6b1ea95](https://github.com/BackendCat/passhash/tree/6b1ea952a0d8c188460449b521560f891eab5dfa).
Set `RATTLIC`, `RATTLE` and `PASSHASH` to the absolute paths of their
respective folders containing MODULE.bazel. Begin in an empty folder.

```bash
set -euo pipefail
cp "$RATTLIC/.bazelversion" .
cp -R "$RATTLIC/examples/reading/src" "$RATTLIC/examples/reading/proofs" .
cat > MODULE.bazel <<END
module(name = "browse")
bazel_dep(name = "rattle")
local_path_override(module_name = "rattle", path = "$RATTLE")
bazel_dep(name = "passhash", version = "0.3.0")
local_path_override(module_name = "passhash", path = "$PASSHASH")
bazel_dep(name = "rattlic")
local_path_override(module_name = "rattlic", path = "$RATTLIC")
END
cat > BUILD.bazel <<'END'
load("@rattle//bazel:rules.bzl", "rattle_binary")
rattle_binary(
    name = "reading",
    deps = ["@rattlic//reader", "@rattle//library/std"],
)
END
cat > .bazelrc <<END
build --incompatible_strict_action_env
build --sandbox_default_allow_network=false
try-import $RATTLE/user.bazelrc
END
bazel build //:reading
```

The build also checks [the caller's proofs](../examples/reading/src/checked.rt).
Try the binary in a temporary folder. Only restic creates a repository here.
The password is public. Use only the sample file.

```bash
program="$PWD/bazel-bin/reading"
restic_program=${RESTIC_PROGRAM:-$(command -v restic)}
(
  sample=$(mktemp -d)
  echo "Sample folder is $sample"
  cd "$sample"
  export RESTIC_REPOSITORY="$PWD/example"
  export RESTIC_PASSWORD="example only"
  printf 'read me' > note
  "${restic_program:?}" --no-cache init
  "${restic_program:?}" --no-cache backup note
  function read_example() {
    printf %s "$RESTIC_PASSWORD" | "${program:?}" "$RESTIC_REPOSITORY" "$@"
  }
  catalog=$(read_example catalog)
  id=${catalog%% *}
  read_example folder "$id" /
  read_example inventory "$id" /
  if read_example stream "$id" /note > pending; then
    cmp note pending
    mv pending received
  else
    echo 'The copy failed. Do not use pending.' >&2
    exit 1
  fi
)
```

The folder has one child, `note` (bytes `[110, 111, 116, 101]`). To view
one page at a time, replace `read_example folder "$id" /` with
`read_example tree "$id" / 10`. The example follows every page.
The inventory reports `Some(7)` from metadata. A successful stream
writes `read me` to standard output and `complete 7` to standard error.
The demo prints path bytes as numbers so a name
with a newline cannot start a new row. Exit 1 means some results are
missing. Exit 2 means the request failed. Discard any stream on either
error, even if the output already has the expected length. The temporary
folder holds the sample backup and the copy. The demo leaves it in place.
