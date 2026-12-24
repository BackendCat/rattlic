#!/bin/bash
# Gives the project its name, once that is chosen: in all files, in the folder of the program, and in place of `NAME` in the
# README. Afterwards it removes itself.
# Usage: tools/rename.sh NEW_NAME
set -euo pipefail

cd "$(dirname "$0")/.."
new=${1:-}
# Rattle takes it as the name of a crate, and a shell as that of a command.
if [[ ! $new =~ ^[a-z][a-z0-9_]*$ ]]; then
  echo "the name needs small letters, digits and _ only, and a letter first" >&2
  exit 1
fi
if [[ -n $(git status --porcelain) ]]; then
  echo "there are changes without a commit" >&2
  exit 1
fi

git rm -q tools/rename.sh
git grep -lz -e snapshot_store | xargs -0 sed -i "s/snapshot_store/$new/g"
sed -i "s/\bNAME\b/$new/g" README.md
git mv programs/snapshot_store "programs/$new"
git add -A
git diff --cached --stat
echo "look at the changes, and commit them"
