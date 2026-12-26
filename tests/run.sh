#!/bin/bash
# Builds the program without proofs, runs its tests, and removes all that they wrote, also when one fails or is interrupted.
# Usage: tests/run.sh [TEST]..., where a test is readings, find, deep, trouble, damage, repositories, terminal, backups, history, interrupted, removing, pruning, stopping, strange, renewal, mounts, zones, commands, compare, restores or years. Without one, all are run.
# They need Python 3.14, restic, and 2 GB in TMPDIR, or 500 MB without `restores`. If RATTLIC_0_3 names the released program of version
# 0.3.0, `stopping` tries its backup beside a prune.
set -euo pipefail

cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- readings find deep trouble damage repositories terminal backups history interrupted removing pruning stopping strange renewal mounts zones commands compare restores years
tools/unproved.sh programs/rattlic
tools/unproved.sh tests/driver
tools/unproved.sh tests/renewing
program=$PWD/.scratch/unproved/rattlic
driver=$PWD/.scratch/unproved/driver
renewing=$PWD/.scratch/unproved/renewing

TMPDIR=$(mktemp -d "${TMPDIR:-/tmp}/rattlic.XXXXXX")
export TMPDIR
# Some restored folders may not be written to by their owner.
trap 'chmod -R u+rwx "${TMPDIR:?}"; rm -rf "${TMPDIR:?}"' EXIT
trap 'exit 130' INT TERM HUP

for name; do
  case $name in
    compare) python3 tests/compare.py "$driver" ;;
    renewal) python3 tests/renewal.py "$renewing" ;;
    repositories) python3 tests/repositories.py "$driver" "$program" ;;
    readings | find | deep | trouble | damage | terminal | backups | history | interrupted | removing | pruning | stopping | strange | mounts | zones | commands | restores | years) python3 "tests/$name.py" "$program" ;;
    *) echo "there is no test $name" >&2; exit 2 ;;
  esac
done
