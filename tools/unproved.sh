#!/bin/bash
# Compiles a program and the packages that it uses without proofs, optimized, into `.scratch/unproved/`.
# That is for tests only: in a build without proofs, even safe code can corrupt memory. Nobody's files should meet it.
# Usage: tools/unproved.sh FOLDER
# The compiler's checkout is `.cache/upstream`, where `bazel build --output_groups=code` has built the library.
# Use the passhash sources fetched by the proved build.
# RATTLE_LIBRARY names another folder with the built library.
set -euo pipefail

unset CDPATH
cd "$(dirname "$0")/.."
upstream=.cache/upstream/rattle
passhash=$(bazel info output_base)/external/passhash+
if [[ ! -d "$passhash/hashing" ]]; then
  echo "Build //programs/rattlic with Bazel first to fetch passhash." >&2
  exit 1
fi
library=(core os access heap global alloc std)
# In the order in which they use each other.
crates=(third_party/zstd_decoder "$passhash/hashing/sha256" "$passhash/hashing/kdf" hashing/cost
        encoding json sealing/poly1305 sealing/aes chunking repository unpacking steps store reader)
out=.scratch/unproved
mkdir -p $out

interfaces=()
for crate in "${library[@]}"; do
  interfaces+=("$crate=${RATTLE_LIBRARY:-$upstream/bazel-bin/library}/$crate/$crate.rti")
done

folder=$1
program=$(basename "$folder")
below=core,std
roots=()
for crate in "${crates[@]}"; do
  name=$(basename "$crate")
  case "$crate" in encoding|sealing/aes|sealing/poly1305) name=rattlic_$name ;; esac
  roots+=("$name=$(ls "$crate"/src/lib.r[st]),$below")
  below+=,$name
done

sizes=()
if [[ $program == rattlic ]]; then sizes=(--table-space 67108864); fi
"${RATTLE_COMPILER:-$upstream/build/rattle}" build --unproved "${sizes[@]}" -O3 --whole-program --crate-name "$program" \
  --output "$out/$program" --library-crates "$(IFS=,; echo "${library[*]}")" "${interfaces[@]}" \
  "${roots[@]}" "$program=$(ls "$folder"/src/main.r[st]),$below"
