#!/bin/bash
# Makes the files of a release in `.scratch/release/`: an archive with the program and all licences, and its SHA-256.
# It publishes nothing.
# Usage: tools/release.sh VERSION [PROGRAM]
# PROGRAM is what a build with all proofs made. Without it, that build is done first. What `tools/unproved.sh` makes is not
# for a release, and this script can't tell the two apart.
set -euo pipefail

cd "$(dirname "$0")/.."
version=$1
if [[ -n $(git status --porcelain) ]]; then
  echo "there are changes without a commit, so nobody could make the same release" >&2
  exit 1
fi
if [[ $# -lt 2 ]]; then
  bazel build //programs/rattlic
fi
program=${2:-bazel-bin/programs/rattlic/rattlic}
# Whoever has lost a disk may start it in a rescue system that has no libraries.
if [[ $(file -bL "$program") != *static* ]]; then
  echo "$program needs libraries of the system" >&2
  exit 1
fi
if [[ $("$program" --version) != "rattlic $version" ]]; then
  echo "$program says that it is $("$program" --version)" >&2
  exit 1
fi

name=rattlic-$version-linux-x86_64
out=.scratch/release
rm -rf "${out:?}/$name"
mkdir -p "$out/$name"
install -m 755 "$program" "$out/$name/rattlic"
install -m 755 programs/rattlic/rattlic.sh "$out/$name/"
tools/licenses.sh > "$out/$name/LICENSES-OF-OTHERS.txt"
install -m 644 LICENSE "$out/$name/"

# The README names the archive's hash, so a commit of the README alone must not change the archive.
committed=$(git log -1 --format=%ct -- . ':!README.md')

cd $out
# Two runs give the same archive.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$committed" -c "$name" | gzip -n9 > "$name.tar.gz"
rm -rf "${name:?}"
sha256sum "$name.tar.gz" | tee "$name.tar.gz.sha256"
