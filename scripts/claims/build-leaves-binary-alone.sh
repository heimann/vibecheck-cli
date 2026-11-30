#!/bin/sh
# Claim `rebuild-leaves-the-binary-alone` (claims.toml). Builds a tiny crate
# that uses this checkout's crates/vibecheck/build.rs, from a linked git
# worktree like the ones verify runs claims in, twice with nothing changed:
# the second build must not relink the binary, since a test starting it at
# that moment finds it missing. A new commit must still rebuild it with the
# new commit in its version.
# Kept in its own file so vibecheck can copy it onto the old code and see it
# fail there.
set -u
root=$(pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail() {
  echo "CLAIM-FAILED: $*"
  exit 1
}
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$tmp/gitconfig"
git config --global user.name "build test"
git config --global user.email "build@test.invalid"
export CARGO_TARGET_DIR="$tmp/target"

mkdir -p "$tmp/main/src"
cd "$tmp/main" || fail "no scratch repo"
cp "$root/crates/vibecheck/build.rs" build.rs || fail "no crates/vibecheck/build.rs"
cp "$root/rust-toolchain.toml" . || fail "no rust-toolchain.toml"
cat >Cargo.toml <<'EOF'
[package]
name = "stamp"
version = "0.0.0"
edition = "2021"
build = "build.rs"

[workspace]
EOF
echo 'fn main() { println!("{}", env!("VIBECHECK_BUILD_COMMIT")); }' >src/main.rs
git init -q -b main . && git add -A && git commit -qm init || fail "git init"
git worktree add -q -b side "$tmp/wt" || fail "git worktree add"
cd "$tmp/wt" || fail "no worktree"

build() { cargo build --offline 2>&1; }
build >"$tmp/first" || fail "first build failed: $(cat "$tmp/first")"
before=$(stat -c %i "$CARGO_TARGET_DIR/debug/stamp")
build >"$tmp/second" || fail "second build failed: $(cat "$tmp/second")"
after=$(stat -c %i "$CARGO_TARGET_DIR/debug/stamp")
if grep -q Compiling "$tmp/second" || [ "$before" != "$after" ]; then
  fail "a build with nothing changed relinked the binary: $(cat "$tmp/second")"
fi

# Control: a new commit still reaches the version.
git commit -q --allow-empty -m next || fail "commit"
build >"$tmp/third" || fail "build after a commit failed: $(cat "$tmp/third")"
want=$(git rev-parse --short=12 HEAD)
got=$("$CARGO_TARGET_DIR/debug/stamp")
[ "$got" = "$want" ] || fail "after a commit the binary says $got, not $want"
echo "rebuild: nothing changed leaves the binary alone; a new commit stamps $want"
