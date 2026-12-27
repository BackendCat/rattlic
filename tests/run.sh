#!/bin/bash
# Builds the program without proofs, runs its tests, and removes all that they wrote, also when one fails or is interrupted.
# Usage: tests/run.sh [TEST]..., where a test is readings, reader, find, versions, damaged, deep, trouble, damage, metadata, repositories, terminal, backups, history, histories, interrupted, removing, retention, pruning, stopping, strange, parts, short_restore, renewal, mounts, zones, commands, compare, restores, fallback, settled, cuts, years or nightly. Without one, all are run.
# They need Python 3.14, restic, and 2 GB in TMPDIR, or 500 MB without `restores`. If RATTLIC_0_3 names the released program of version
# 0.3.0, `stopping` tries its backup beside a prune. RATTLIC_PROGRAM names a built program to test, such as that of a release.
# Without it, one is built without proofs. Set RATTLIC_0_4 to the path of rattlic 0.4.0 to include it in histories.
set -euo pipefail

unset CDPATH
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- readings reader find versions damaged deep trouble damage metadata repositories terminal backups history histories interrupted removing retention pruning stopping strange parts short_restore renewal mounts zones commands compare restores fallback settled cuts years nightly
[ -n "${RATTLIC_PROGRAM:-}" ] || tools/unproved.sh programs/rattlic
tools/unproved.sh tests/driver
tools/unproved.sh tests/renewing
program=${RATTLIC_PROGRAM:-$PWD/.scratch/unproved/rattlic}
driver=$PWD/.scratch/unproved/driver
renewing=$PWD/.scratch/unproved/renewing

TMPDIR=$(mktemp -d "${TMPDIR:-/tmp}/rattlic.XXXXXX")
export TMPDIR
# Use the same walk for a deep tree left by a failed test. Keep the test's exit status.
cleanup() {
  PYTHONPATH=tests python3 -c 'import helpers, os; helpers.remove(os.environ["TMPDIR"])' || :
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

for name; do
  case $name in
    nightly)
      python3 tests/nightly.py
      python3 tests/nightly.py "$program" ;;
    reader)
      tools/unproved.sh examples/reading
      python3 tests/reader.py "$PWD/.scratch/unproved/reading" ;;
    histories)
      RATTLIC_0_4= python3 tests/histories.py 675 1 "$program"
      RATTLIC_0_4= python3 tests/histories.py 2242 1 "$program"
      python3 tests/histories.py 2612 9 "$program" ;;
    compare) python3 tests/compare.py "$driver" ;;
    renewal) python3 tests/renewal.py "$renewing" ;;
    repositories) python3 tests/repositories.py "$driver" "$program" ;;
    readings | find | versions | damaged | deep | trouble | damage | metadata | terminal | backups | history | interrupted | removing | retention | pruning | stopping | strange | parts | short_restore | mounts | zones | commands | restores | fallback | settled | cuts | years) python3 "tests/$name.py" "$program" ;;
    *) echo "there is no test $name" >&2; exit 2 ;;
  esac
done
