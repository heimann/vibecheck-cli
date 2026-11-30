#!/bin/sh
# Claim `tests-check-leaves-out-only-what-claims-run-whole` (claims.toml).
# Runs scripts/workspace-tests.sh from this checkout in a scratch repo with a
# fake `cargo` that describes a two-package workspace and records each
# `cargo test` it is asked for. Kept in its own file so vibecheck can copy it
# onto the old code and see it fail there.
set -u
root=$(pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail() {
  echo "CLAIM-FAILED: $*"
  [ -f "$tmp/calls" ] && cat "$tmp/calls"
  exit 1
}
[ -f "$root/scripts/workspace-tests.sh" ] || fail "there is no scripts/workspace-tests.sh, so the tests check runs every claim's test file twice"
mkdir -p "$tmp/bin" "$tmp/repo"
cat >"$tmp/bin/cargo" <<'EOF'
#!/bin/sh
if [ "$1" = metadata ]; then
  cat <<'JSON'
{"workspace_members": ["a 0.1.0", "b 0.1.0"], "packages": [
 {"id": "a 0.1.0", "name": "a", "targets": [
   {"kind": ["lib"], "name": "a", "test": true},
   {"kind": ["test"], "name": "a1", "test": true},
   {"kind": ["test"], "name": "a2", "test": true},
   {"kind": ["test"], "name": "shared", "test": true}]},
 {"id": "b 0.1.0", "name": "b", "targets": [
   {"kind": ["test"], "name": "shared", "test": true},
   {"kind": ["test"], "name": "b1", "test": true}]}]}
JSON
  exit 0
fi
echo "$*" >>"$CALLS"
exit "${CARGO_EXIT:-0}"
EOF
chmod +x "$tmp/bin/cargo"
export PATH="$tmp/bin:$PATH" CALLS="$tmp/calls"
claim() {
  printf '[[claim]]\nid = "%s"\nsays = "x"\n[claim.test]\nrun = "%s"\nfiles = ["t"]\nfails_with = "CLAIM-FAILED"\n\n' "$1" "$2"
}
write_claims() {
  {
    echo "version = 0"
    claim whole "cargo test -p a --test a1 --locked"
    claim filtered "cargo test -p a --test a2 --locked only_this"
    claim chained "cargo build -p b --locked && cargo test -p b --test b1 --locked"
    claim one-of-two "cargo test -p a --test shared --locked"
    printf '[[claim]]\nid = "untested"\nsays = "y"\n'
  } >"$tmp/repo/claims.toml"
}
run() {
  : >"$tmp/calls"
  (cd "$tmp/repo" && sh "$root/scripts/workspace-tests.sh") >"$tmp/out" 2>&1
}

write_claims
run || fail "workspace-tests.sh failed when every cargo test passed: $(cat "$tmp/out")"
first=$(sed -n 1p "$tmp/calls")
[ "$first" = "test --workspace --locked --lib --bins --test a2 --test shared" ] ||
  fail "expected the workspace run to keep exactly a2 (claim filters it) and shared (b's is unclaimed), got: $first"
[ "$(sed -n 2p "$tmp/calls")" = "test --workspace --locked --doc" ] || fail "the doc tests did not run"
grep -q "left to their claims: a1 b1" "$tmp/out" || fail "the log does not say which files were left to claims"

# A claim that goes away puts its file back.
sed -i 's/--test a1 --locked/--test a1 --locked --nocapture/' "$tmp/repo/claims.toml"
run || fail "workspace-tests.sh failed"
sed -n 1p "$tmp/calls" | grep -q -- "--test a1 " || fail "a1 stayed out after its claim stopped running it whole"

# A failing cargo test fails the check.
write_claims
CARGO_EXIT=101 run && fail "workspace-tests.sh passed although cargo test failed"
echo "tests check: leaves out only the files claims run whole"
