#!/bin/sh
# Back up, remove old copies and report problems. Read nightly.md before use.
[ $# -ge 3 ] || { echo 'usage: nightly.sh NOTES REPOSITORY PATH...' >&2; exit 2; }
notes=$1 repository=$2
shift 2
export LC_ALL=C
umask 077
unset CDPATH

fail() {
    (echo "nightly: $1" >&2)
    exit 2
}

# Use a private folder outside anyone else's control. Never follow a notes file link.
case $notes in -*) notes=./$notes ;; esac
while [ "${notes%/}" != "$notes" ]; do notes=${notes%/}; done
mkdir -p -- "$notes" && [ ! -L "$notes" ] &&
    [ "$(stat -c %u:%a -- "$notes")" = "$(id -u):700" ] ||
    fail "use a private notes folder you own (mode 700)"
for file in "$notes/report" "$notes/problems"; do
    if [ -e "$file" ] || [ -L "$file" ]; then
        [ -f "$file" ] && [ ! -L "$file" ] && [ -r "$file" ] && [ "$(stat -c %h "$file")" = 1 ] ||
            fail "expected an ordinary readable file without links at $file"
    fi
done
before=$notes/problems
[ -f "$before" ] || before=/dev/null
sort -cu "$before" || fail "cannot use the previous problem list"
work=$(mktemp -d "$notes/.nightly.XXXXXXXX") || fail "cannot record in $notes"
trap '(cd "$work" && rm -f report lines problems first); rmdir "$work"' EXIT
report=$work/report
worst=0

# A cut backup can leave temporary files beside the snapshots and packs.
has_id() {
    for file do
        id=${file##*/}
        case $id in *[!0-9a-f]*) continue ;; esac
        [ "${#id}" -eq 64 ] && [ -f "$file" ] && return 0
    done
    return 1
}

if ! has_id "$repository"/snapshots/* && has_id "$repository"/data/*/*; then
    cat <<'END' || fail "stopped before backup, delivery failed"
nightly: packs but no snapshot. Run restic recover -r REPOSITORY first.
If the first backup was interrupted, run rattlic backup REPOSITORY PATH... once by hand instead.
END
    exit 2
fi

# A failed redirection must never look like a step that returned 1.
step() {
    { rattlic "$@"; status=$?; } >>"$report" 2>&1 || fail "cannot open the report"
    if [ "$status" -gt 1 ]; then
        # Let cat take any broken pipe, even if the step wrote nothing.
        cat "$report" - <<END || (echo "nightly: stopped with status $status, delivery failed" >&2)
nightly: stopped with status $status
END
        exit "$status"
    fi
    [ "$status" -le "$worst" ] || worst=$status
    sync -d "$report" || fail "cannot record $1"
}

step backup -- "$repository" "$@"
step forget --keep-last 30 -- "$repository"
step prune -- "$repository"

# Check each command separately. A pipeline could hide the first failure.
summary() {
    sed -nE '/^kept: .* would be lost, as from .*\. To remove it: rattlic forget -- / {
        s/^kept: .* would be lost, as from /kept: files would be lost, as from /
        s/\. To remove it: rattlic forget -- .*//
    }
        /^(fault|incomplete|kept|missing):/p' "$report" >"$work/lines" &&
    sort -u "$work/lines" >"$work/problems" || return 1
    [ -s "$work/problems" ] || return 0
    count=$(wc -l <"$work/problems") &&
    comm -23 "$work/problems" "$before" >"$work/first" &&
    comm -12 "$work/problems" "$before" >>"$work/first" &&
    echo "nightly: $count problems. The first three, new ones before known ones:" >>"$report" &&
    head -n 3 "$work/first" >>"$report"
}

summary && sync -d "$report" "$work/problems" || fail "cannot finish the report"
mv -fT "$report" "$notes/report" || fail "cannot replace $notes/report"
mv -fT "$work/problems" "$notes/problems" || fail "report saved at $notes/report, cannot replace the problem list"
cat "$notes/report" || fail "report saved at $notes/report, delivery failed (highest step status $worst)"
exit "$worst"
