#!/bin/sh
# Calls banned in product code under src/, tests excluded. Run by
# check-structure.sh. Each ban's exceptions live in scripts/bans/<name>.txt,
# one path per line with its reason; an entry whose file no longer
# matches fails too, so the lists only shrink.
set -eu
cd "$(dirname "$0")/.."

product=$(mktemp)
trap 'rm -f "$product"' EXIT

# Files compiled only for tests: `#[cfg(test)] mod name;` declares name.rs
# beside its parent; `mod.rs`, `lib.rs` and `main.rs` own their folder.
tests_only=$(grep -rn -A1 '^#\[cfg(test)\]' src |
    sed -n 's/^\(.*\)\.rs-[0-9]*-\(pub[^ ]* \)\{0,1\}mod \([a-z0-9_]*\);$/\1\/\3.rs/p' |
    sed 's#/mod/#/#; s#^src/lib/#src/#; s#^src/main/#src/#')

# Every product line as path:line:text, skipping `#[cfg(test)] mod x { ... }`
# blocks, which rustfmt closes with `}` in column 0.
find src -name '*.rs' | sort | grep -vxF "$tests_only" | xargs awk '
    FNR == 1 { cut = 0; last = "" }
    cut { if (/^\}/) cut = 0; next }
    /^(pub[^ ]* )?mod [a-z0-9_]+ \{/ && last ~ /^#\[cfg\(test\)\]/ { cut = 1; next }
    { last = $0; print FILENAME ":" FNR ":" $0 }
' > "$product"

status=0

# ban NAME REGEX MESSAGE
ban() {
    allowed=$(sed 's/#.*//' "scripts/bans/$1.txt" | awk 'NF { print $1 }')
    hits=$(grep -P -- "$2" "$product" || true)
    found=$(printf '%s\n' "$hits" | awk -F: -v allowed="$allowed" '
        BEGIN { n = split(allowed, list, "\n"); for (i = 1; i <= n; i++) ok[list[i]] = 1 }
        NF && !($1 in ok)')
    if [ -n "$found" ]; then
        printf '%s\n' "$found" >&2
        echo "Banned ($1): $3" >&2
        status=1
    fi
    for path in $allowed; do
        if ! printf '%s\n' "$hits" | grep -q "^$path:"; then
            echo "scripts/bans/$1.txt lists $path, which no longer matches. Remove the line." >&2
            status=1
        fi
    done
}

ban keys '\.bind_keys\(' \
    'add the binding to ROWS in src/ui/keymap.rs; keymap::apply binds the table.'

ban timers '\bsleep\(|thread::sleep|Timer::(after|interval|at)\b|\.timer\(' \
    "don't wait on a clock for something to be ready. Await the task, channel or event that signals it. If waiting is the module's job, list it in scripts/bans/timers.txt with the reason."

ban shells 'Command::new\("(/usr)?(/bin/)?(sh|bash|dash|zsh|fish)"\)|"-c"' \
    'run the program itself: Command::new(program).args([...]) with each value as its own argument.'

ban shadows '(?<!-> )BoxShadow \{|\.shadow_(2xs|xs|sm|md|lg|xl|2xl)\(' \
    'use a shadow from src/ui/surface.rs (sheet, raise, float, print, ring), or add the new one there.'

exit $status
