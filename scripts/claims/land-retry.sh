#!/bin/sh
# Claim `land-retries-a-refused-push` (claims.toml). Runs scripts/land.sh from
# this checkout against a throwaway remote that refuses the first push to
# main with no reason, as GitHub does with "(failed)" when pushes collide,
# and a stand-in `vibecheck verify` that passes and writes a proof commit
# like the real one.
# Kept in its own file so vibecheck can copy it onto the old code and see it
# fail there.
set -u
root=$(pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail() {
  echo "CLAIM-FAILED: $*"
  [ -f "$tmp/out" ] && cat "$tmp/out"
  exit 1
}
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$tmp/gitconfig"
git config --global user.name "land test"
git config --global user.email "land@test.invalid"
git config --global init.defaultBranch main
git config --global advice.detachedHead false

mkdir -p "$tmp/bin"
cat >"$tmp/bin/vibecheck" <<'EOF'
#!/bin/sh
[ "$1" = verify ] && [ "$2" = --base ] || exit 4
base=$(git rev-parse "$3")
head=$(git rev-parse HEAD)
mkdir -p ".vibecheck/out/$head"
printf '{"subject":{"base_commit":"%s","head_commit":"%s"},"result":"pass"}\n' \
  "$base" "$head" >".vibecheck/out/$head/attestation.json"
git add -f ".vibecheck/out/$head" && git commit -q -m "vibecheck: pass for $(echo "$head" | cut -c1-12)"
echo "vibecheck: PASS"
EOF
chmod +x "$tmp/bin/vibecheck"
PATH="$tmp/bin:$PATH"

git init -q --bare "$tmp/remote.git"
cat >"$tmp/remote.git/hooks/pre-receive" <<'EOF'
#!/bin/sh
while read old new ref; do
  if [ "$ref" = refs/heads/main ] && [ ! -e refused-once ]; then
    touch refused-once
    exit 1
  fi
done
exit 0
EOF
chmod +x "$tmp/remote.git/hooks/pre-receive"
git init -q "$tmp/seed"
mkdir -p "$tmp/seed/scripts"
cp "$root/scripts/land.sh" "$root/scripts/claims-guard.py" "$root/scripts/claims-merge.py" "$tmp/seed/scripts/"
(cd "$tmp/seed" && echo base >README && git add -A && git commit -q -m base &&
  git remote add origin "$tmp/remote.git") || fail "could not make the repo"
# The seed's first push to main is the one refused; let it through by hand.
touch "$tmp/remote.git/refused-once"
git -C "$tmp/seed" push -q origin main || fail "could not seed the remote"
rm "$tmp/remote.git/refused-once"

git clone -q "$tmp/remote.git" "$tmp/c1" || fail "could not clone"
(cd "$tmp/c1" && echo change >change && git add change && git commit -q -m change) || fail "could not commit"
(cd "$tmp/c1" && LAND_LOG="$tmp/log" LAND_RETRY_SECS=0 sh scripts/land.sh) >"$tmp/out" 2>&1
rc=$?
[ "$rc" -eq 0 ] || fail "land.sh exited $rc after the remote refused its push once; it should push again and exit 0"
git -C "$tmp/seed" fetch -q origin main
git -C "$tmp/seed" cat-file -e origin/main:change 2>/dev/null || fail "the change did not reach main"
grep -q "pre-receive hook declined" "$tmp/out" || fail "land.sh did not print the remote's refusal"
echo "land: a refused push was printed and retried"
