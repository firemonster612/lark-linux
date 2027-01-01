#!/bin/sh
# Structure rules from AGENTS.md that a check can carry. Run by `make quick`.
set -eu
cd "$(dirname "$0")/.."

MAX_LINES=1200

status=0
for file in $(find src -name '*.rs'); do
    lines=$(wc -l < "$file")
    if [ "$lines" -gt "$MAX_LINES" ]; then
        echo "$file has $lines lines (limit $MAX_LINES). Split it into modules named for each job." >&2
        status=1
    fi
    case "$(basename "$file" .rs)" in
        helper | helpers | util | utils | common | misc | manager)
            echo "$file is named for a kind of code. Name it for what it does." >&2
            status=1
            ;;
    esac
done

# No lint suppressions; fix the cause instead.
if grep -rnE '#!?\[(cfg_attr\(.*)?(allow|expect)\(' src >&2; then
    echo "src has the lint suppressions above. Fix the lint instead." >&2
    status=1
fi
scripts/check-banned-calls.sh || status=1
exit $status
