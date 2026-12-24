#!/bin/bash
# Compiles a program and the packages that it uses without proofs, optimized, into `.scratch/unproved/`.
# Usage: tools/unproved.sh FOLDER [CRATE]..., with the crates in the order in which they use each other.
# The compiler's checkout is `.cache/upstream`, where `bazel build --output_groups=code` has built the library.
set -euo pipefail

cd "$(dirname "$0")/.."
upstream=.cache/upstream/rattle
library=(core os access heap global alloc std)
out=.scratch/unproved
mkdir -p $out

interfaces=()
for crate in "${library[@]}"; do
  interfaces+=("$crate=$upstream/bazel-bin/library/$crate/$crate.rti")
done

folder=$1
program=$(basename "$folder")
shift
below=core,std
roots=()
for crate in "$@"; do
  name=$(basename "$crate")
  roots+=("$name=$(ls "$crate"/src/lib.r[st]),$below")
  below+=,$name
done

"${RATTLE_COMPILER:-$upstream/build/rattle}" build --unproved -O3 --whole-program --crate-name "$program" \
  --output "$out/$program" --library-crates "$(IFS=,; echo "${library[*]}")" "${interfaces[@]}" \
  "${roots[@]}" "$program=$(ls "$folder"/src/main.r[st]),$below"
