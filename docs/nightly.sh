#!/bin/sh
# Backs up, removes what is old, and says at the end what is wrong. Read nightly.md before you use it.
# NOTES is a folder of its own for each job. It keeps the last report, so that a new problem can stand before a known one.
[ $# -ge 3 ] || { echo 'usage: nightly.sh NOTES REPOSITORY PATH...' >&2; exit 2; }
notes=$1 repository=$2
shift 2
mkdir -p -- "$notes" && : >"$notes/report" && touch "$notes/problems" || exit 2
export LC_ALL=C
worst=0

# The next step also follows a status 1. A file that changes while it is read gives that on most nights.
step() {
    rattlic "$@" >>"$notes/report" 2>&1
    status=$?
    [ "$status" -le "$worst" ] || worst=$status
    [ "$status" -le 1 ]
}

if step backup "$repository" "$@" && step forget --keep-last 30 "$repository" && step prune "$repository"; then
    cat "$notes/report"
    mv "$notes/problems" "$notes/before"
    # Without what differs each night although the problem is the same.
    sed -nE 's/^kept: .* would be lost/kept: files would be lost/; s/\. To remove it: .*//
        /^(fault|incomplete|kept|missing):/p' "$notes/report" | sort -u >"$notes/problems"
    [ ! -s "$notes/problems" ] || echo "nightly: $(wc -l <"$notes/problems") problems. The first three, new ones before known ones:"
    { comm -23 "$notes/problems" "$notes/before"; comm -12 "$notes/problems" "$notes/before"; } | head -n 3
else
    cat "$notes/report"
    echo "nightly: stopped with status $worst"
fi
exit "$worst"
