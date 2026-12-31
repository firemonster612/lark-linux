#!/bin/sh
# Each property test has a sync.json beside it naming the test, the files it
# covers and their SHA-256 hashes. Fails when a covered file's contents no
# longer match, so a change to covered code also revisits its test.
#
#   scripts/check-property-sync.sh                    check every sync.json
#   scripts/check-property-sync.sh update <sync.json> record current hashes
set -eu
cd "$(dirname "$0")/.."

hash() { sha256sum "$1" | cut -d' ' -f1; }

if [ "${1-}" = update ]; then
    sync=$2
    tmp=$(mktemp)
    jq -r '.covered | keys[]' "$sync" | while read -r file; do
        printf '%s\t%s\n' "$file" "$(hash "$file")"
    done | jq -R -s --slurpfile old "$sync" \
        '$old[0] + {covered: (split("\n") | map(select(. != "") | split("\t") | {(.[0]): .[1]}) | add)}' >"$tmp"
    mv "$tmp" "$sync"
    exit
fi

status=0
for sync in $(find src -name sync.json); do
    check=$(jq -r .check "$sync")
    jq -r '.covered | to_entries[] | "\(.key) \(.value)"' "$sync" | {
        drift=0
        while read -r file want; do
            if [ ! -f "$file" ] || [ "$(hash "$file")" != "$want" ]; then
                echo "$check covers $file, which changed since $sync was recorded." >&2
                drift=1
            fi
        done
        if [ $drift = 1 ]; then
            echo "Update $check to match, run it, then: scripts/check-property-sync.sh update $sync" >&2
        fi
        exit $drift
    } || status=1
done
exit $status
