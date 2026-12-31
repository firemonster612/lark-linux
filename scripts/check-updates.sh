#!/bin/sh
# Exercise the installer and updater with a disposable upstream and real Rust builds.
set -eu
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$work/home" XDG_CONFIG_HOME="$work/config" XDG_CACHE_HOME="$work/cache"
export CARGO_HOME="$work/cargo" GIT_ALLOW_PROTOCOL=file
export GIT_CONFIG_GLOBAL="$work/gitconfig" GIT_CONFIG_NOSYSTEM=1
# A parent make's command-line overrides would beat the disposable HOME.
unset MAKEFLAGS MAKEOVERRIDES MFLAGS GNUMAKEFLAGS MAKEFILES PREFIX DESTDIR PROFILE
unset CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR CARGO_BUILD_TARGET
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
mkdir -p "$HOME" "$work/upstream/src"
cp -r Makefile packaging scripts "$work/upstream/"
cd "$work/upstream"
git init -q -b stable
git config --global url."file://$PWD".insteadOf https://github.com/firemonster612/lark-linux.git
git config user.name "Update test"
git config user.email test@example.org
printf '[package]\nname="lark"\nversion="0.1.0"\nedition="2021"\n' > Cargo.toml
echo 'fn main() { println!("first"); }' > src/main.rs
cargo generate-lockfile --offline
git add .
git commit -qm first
first=$(git rev-parse HEAD)
make -s install-managed
app=$HOME/.local/bin/lark
updater=$HOME/.local/lib/lark
test "$("$app")" = first
inode=$(stat -c %i "$app")
"$updater/update"
test "$(stat -c %i "$app")" = "$inode"

echo 'compile_error!("broken release");' > src/main.rs
git commit -qam broken
if "$updater/update" > "$work/log" 2>&1; then exit 1; fi
grep -q 'broken release' "$work/log"
test "$(cat "$updater/revision")" = "$first"
test "$("$app")" = first

echo 'fn main() { println!("second"); }' > src/main.rs
git commit -qam second
"$updater/update"
test "$("$app")" = second
test "$(cat "$updater/revision")" = "$(git rev-parse HEAD)"

git branch -m next
git branch stable "$first"
if "$updater/update" > "$work/log" 2>&1; then exit 1; fi
grep -q 'Refusing' "$work/log"
test "$("$app")" = second
echo "Lark updates passed (unchanged, build failure, upgrade, rollback refused)"
