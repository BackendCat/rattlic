#!/bin/bash
# Builds the program without proofs, runs its tests, and removes all that they wrote, also when one fails or is interrupted.
# Usage: tests/run.sh [NAME]..., where a name is readings, trouble, damage, repositories, compare or restores. Without one, all are run.
# They need Python 3.14, restic, and 2 GB in TMPDIR, or 100 MB without `restores`.
set -euo pipefail

cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- readings trouble damage repositories compare restores
tools/unproved.sh programs/snapshot_store
tools/unproved.sh tests/driver
program=$PWD/.scratch/unproved/snapshot_store
driver=$PWD/.scratch/unproved/driver

TMPDIR=$(mktemp -d "${TMPDIR:-/tmp}/snapshot_store.XXXXXX")
export TMPDIR
# Some restored folders may not be written to by their owner.
trap 'chmod -R u+rwx "${TMPDIR:?}"; rm -rf "${TMPDIR:?}"' EXIT
trap 'exit 130' INT TERM HUP

for name; do
  case $name in
    compare) python3 tests/compare.py "$driver" ;;
    repositories) python3 tests/repositories.py "$driver" "$program" ;;
    readings | trouble | damage | restores) python3 "tests/$name.py" "$program" ;;
    *) echo "there is no test $name" >&2; exit 2 ;;
  esac
done
