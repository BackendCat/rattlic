#!/bin/sh
# For rattlic 0.5. Read nightly.md before enabling automatic removal.
set -eu
if [ "$#" -lt 2 ]; then
    echo 'usage: nightly.sh REPOSITORY HOME [OTHER_FOLDER...]' >&2
    exit 2
fi
repo=$1
shift
log=$(mktemp -d) || exit 2
trap 'rm -rf -- "$log"' EXIT
trap 'exit 2' HUP INT TERM
worst=0
warnings=

run() {
    code=0
    # Open the log before starting the command. A redirection error must
    # never look like a partial backup that permits cleanup.
    { rattlic "$@" || code=$?; } >>"$log/output" 2>&1
    if [ "$code" -gt 1 ]; then
        cat "$log/output" || exit 2
        echo "nightly: $1 stopped with status $code" >&2
        exit "$code"
    fi
    if [ "$code" -eq 1 ]; then
        worst=1
        warnings="$warnings $1"
    fi
}

run backup "$repo" "$@"
run check --read-data "$repo"
if [ "$code" -eq 0 ]; then
    run forget --keep-last 30 "$repo"
    run prune "$repo"
fi

# Keep the whole report. Repeat up to three warnings after routine counts.
awk -v warnings="$warnings" '
    { print }
    /^missing:/ { if (!first) first = $0; last = $0 }
    /^kept:/ && !kept { kept = $0 }
    END {
        if (!warnings) exit
        if (first) print first
        if (last != first) print last
        if (kept) print kept
        if (warnings ~ / check/) print "nightly: check failed. Nothing was removed."
        else if (!first || last == first || !kept) print "nightly: see warnings from" warnings
    }
' "$log/output" || exit 2
exit "$worst"
