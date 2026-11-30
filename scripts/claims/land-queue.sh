#!/bin/sh
# Claims `landings-in-line-verify-at-once` and `land-says-why-without-a-ticket`
# (claims.toml). Runs scripts/land.sh from this checkout against a throwaway
# remote, with three clones landing at once and a stand-in `vibecheck verify`
# that records when it ran, on which base, and writes a proof commit like the
# real one. Kept in its own file so vibecheck can copy it onto the old code
# and see it fail there.
set -u
mode=${1:-}
case "$mode" in queue | ticket | rejoin | wait | blocked) ;; *) echo "usage: land-queue.sh queue|ticket|rejoin|wait|blocked" >&2; exit 4 ;; esac
root=$(pwd)
tmp=$(mktemp -d)
pids=""
cleanup() {
  for p in $pids; do kill -CONT "$p" 2>/dev/null; kill "$p" 2>/dev/null; done
  rm -rf "$tmp"
}
trap cleanup EXIT
fail() {
  echo "CLAIM-FAILED: $*"
  for f in "$tmp"/out-*; do
    [ -f "$f" ] && { echo "--- $f"; cat "$f"; }
  done
  exit 1
}
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$tmp/gitconfig"
git config --global user.name "land test"
git config --global user.email "land@test.invalid"
git config --global init.defaultBranch main
git config --global advice.detachedHead false
export LAND_POLL_SECS=1 EVENTS="$tmp/events" VERIFY_SECS=6
: >"$EVENTS"

mkdir -p "$tmp/bin"
cat >"$tmp/bin/vibecheck" <<'EOF'
#!/bin/sh
# Stand-in for `vibecheck verify --base <rev>`: fails when the tree has FAIL.
[ "$1" = verify ] && [ "$2" = --base ] || exit 4
base=$(git rev-parse "$3")
head=$(git rev-parse HEAD)
me=$(basename "$(pwd)")
t() { python3 -I -c 'import time; print(time.time())'; }
echo "start $me $$ $(t) $base $head" >>"$EVENTS"
sleep "$VERIFY_SECS"
# A change marked SLOW takes three times as long.
git cat-file -e HEAD:SLOW 2>/dev/null && sleep $((VERIFY_SECS * 2))
result=pass
git cat-file -e HEAD:FAIL 2>/dev/null && result=fail
mkdir -p ".vibecheck/out/$head"
printf '{"subject":{"base_commit":"%s","head_commit":"%s"},"result":"%s"}\n' \
  "$base" "$head" "$result" >".vibecheck/out/$head/attestation.json"
git add -f ".vibecheck/out/$head" && git commit -q -m "vibecheck: $result for $(echo "$head" | cut -c1-12)"
echo "end $me $$ $(t) $result" >>"$EVENTS"
if [ "$result" = pass ]; then echo "vibecheck: PASS"; exit 0; fi
echo "vibecheck: FAIL"
exit 1
EOF
chmod +x "$tmp/bin/vibecheck"
PATH="$tmp/bin:$PATH"

# A remote whose main has this checkout's landing scripts.
new_remote() {
  rm -rf "$tmp/remote.git" "$tmp/seed" "$tmp"/c? "$tmp"/out-*
  : >"$EVENTS"
  git init -q --bare "$tmp/remote.git"
  git init -q "$tmp/seed"
  mkdir -p "$tmp/seed/scripts"
  cp "$root/scripts/land.sh" "$root/scripts/claims-guard.py" "$root/scripts/claims-merge.py" "$tmp/seed/scripts/"
  echo base >"$tmp/seed/README"
  (cd "$tmp/seed" && git add -A && git commit -q -m base &&
    git remote add origin "$tmp/remote.git" && git push -q origin main) || fail "could not make the remote"
}

# Clone $1 with one commit adding file $2.
clone() {
  git clone -q "$tmp/remote.git" "$tmp/$1" || fail "could not clone"
  (cd "$tmp/$1" && echo "$1" >"$2" && git add "$2" && git commit -q -m "$1 adds $2") || fail "could not commit"
}

tickets() {
  git ls-remote "$tmp/remote.git" 'refs/heads/landing-queue/*' | wc -l
}

# Starts the landings one after another, each once the one before is in line.
land_all() {
  pids=""
  n=0
  for c in "$@"; do
    (cd "$tmp/$c" && LAND_LOG="$tmp/log-$c" exec sh scripts/land.sh) >"$tmp/out-$c" 2>&1 &
    pids="$pids $!"
    n=$((n + 1))
    i=0
    while [ "$(tickets)" -lt "$n" ]; do
      i=$((i + 1))
      [ "$i" -gt 100 ] && fail "$c never took a ticket"
      sleep 0.1
    done
    sleep 1.1
  done
}

# Waits for landing $1 (pid $2) and checks its exit code is $3.
expect_exit() {
  i=0
  while kill -0 "$2" 2>/dev/null; do
    i=$((i + 1))
    [ "$i" -gt 1200 ] && fail "$1 still landing after 120 s"
    sleep 0.1
  done
  wait "$2"
  rc=$?
  [ "$rc" -eq "$3" ] || fail "$1 exited $rc, expected $3"
}

# Every bundle on main says base = the commit right before its landing's
# commit, head = that commit; prints one line per landed head.
check_bases() {
  main=$(git -C "$tmp/remote.git" rev-parse main)
  git -C "$tmp/seed" fetch -q origin main
  for f in $(git -C "$tmp/seed" ls-tree -r --name-only "$main" .vibecheck/out); do
    git -C "$tmp/seed" show "$main:$f" | python3 -I -c '
import json, subprocess, sys
s = json.load(sys.stdin)["subject"]
parent = subprocess.run(["git", "-C", sys.argv[1], "rev-parse", s["head_commit"] + "^"],
    capture_output=True, text=True).stdout.strip()
onmain = subprocess.run(["git", "-C", sys.argv[1], "merge-base", "--is-ancestor", s["head_commit"], sys.argv[2]]).returncode == 0
if parent != s["base_commit"] or not onmain:
    print("bad"); sys.exit(1)
print(s["head_commit"])
' "$tmp/seed" "$main" || fail "a proof on main was not made against the commit right before its landing"
  done
}

# The ticket claim: a remote that refuses the ticket. land.sh must say so,
# not exit silently.
if [ "$mode" = ticket ]; then
  new_remote
  printf '#!/bin/sh\nwhile read old new ref; do case "$ref" in refs/heads/landing-queue/*) echo "no tickets here" >&2; exit 1;; esac; done\n' \
    >"$tmp/remote.git/hooks/pre-receive"
  chmod +x "$tmp/remote.git/hooks/pre-receive"
  clone c1 file-c1
  (cd "$tmp/c1" && LAND_LOG="$tmp/log-c1" LAND_RETRY_SECS=0 sh scripts/land.sh) >"$tmp/out-c1" 2>&1
  rc=$?
  [ "$rc" -eq 3 ] || fail "land.sh exited $rc when the remote refused its ticket, expected 3"
  grep -q "could not push the queue ticket" "$tmp/out-c1" || fail "land.sh did not say it could not take a ticket"
  echo "land: a refused ticket is reported"
  exit 0
fi

# The rejoin claim: a landing that comes back to the line after its ticket
# died must not make the landing behind it start its verify over.
if [ "$mode" = rejoin ]; then
  export LAND_DEAD_SECS=4 LAND_BEAT_SECS=1 VERIFY_SECS=8
  t() { python3 -I -c 'import time; print(time.time())'; }
  # Prints the start time of $1's first verify that started after time $2.
  started_after() {
    i=0
    while :; do
      v=$(awk -v who="$1" -v after="$2" '$1 == "start" && $2 == who && $4 > after { print $4; exit }' "$EVENTS")
      [ -n "$v" ] && { echo "$v"; return 0; }
      i=$((i + 1))
      [ "$i" -gt 600 ] && return 1
      sleep 0.1
    done
  }
  # No verify of $1 started after time $2, and every one that started
  # between time $3 and $2 ended (none was stopped part way).
  no_restart() {
    python3 -I - "$EVENTS" "$1" "$2" "${3:-0}" <<'PY'
import sys
starts, ends = {}, set()
for line in open(sys.argv[1]):
    w = line.split()
    if w[1] != sys.argv[2]:
        continue
    if w[0] == "start":
        starts[w[2]] = float(w[3])
    else:
        ends.add(w[2])
after, since = float(sys.argv[3]), float(sys.argv[4])
late = [p for p, s in starts.items() if s > after]
cut = [p for p, s in starts.items() if since <= s <= after and p not in ends]
sys.exit(1 if late or cut else 0)
PY
  }

  # a. c1's machine pauses right after it took its ticket, long enough for
  # its ticket to die, and comes back while c2 is verifying on main.
  new_remote
  clone c1 file-c1
  clone c2 file-c2
  (cd "$tmp/c1" && LAND_LOG="$tmp/log-c1" exec sh scripts/land.sh) >"$tmp/out-c1" 2>&1 &
  p1=$!
  pids="$p1"
  i=0
  while [ "$(tickets)" -lt 1 ]; do
    i=$((i + 1)); [ "$i" -gt 100 ] && fail "c1 never took a ticket"; sleep 0.05
  done
  kill -STOP "$p1"
  stopped=$(t)
  # Tickets taken in the same second sort by commit, so c2 waits one.
  sleep 1.1
  (cd "$tmp/c2" && LAND_LOG="$tmp/log-c2" exec sh scripts/land.sh) >"$tmp/out-c2" 2>&1 &
  p2=$!
  pids="$p1 $p2"
  # Ticket times are whole seconds, so c2 may see c1 dead a little early.
  s2=$(started_after c2 "$(python3 -I -c "print($stopped + $LAND_DEAD_SECS - 1.5)")") || fail "c2 never verified on main while c1 was away"
  sleep 1
  back=$(t)
  kill -CONT "$p1"
  expect_exit c2 "$p2" 0
  expect_exit c1 "$p1" 0
  no_restart c2 "$back" "$s2" || fail "c2 started its verify over when c1 came back to the line"
  [ "$(check_bases | wc -l)" -eq 2 ] || fail "both landings did not reach main with their own proofs"

  # b. A dead ticket ahead, from an older copy of land.sh, comes back to life
  # while c1 is verifying.
  new_remote
  clone c1 file-c1
  et=$(git -C "$tmp/seed" hash-object -t tree /dev/null)
  old=refs/heads/landing-queue/1000000000-0ld0000-1
  sign() {
    c=$(git -C "$tmp/seed" commit-tree "$et" -m "landing ticket for old pid 1 alive $1")
    git -C "$tmp/seed" push -q -f origin "$c:$old" || fail "could not push the old ticket"
  }
  sign $(($(date +%s) - 60))
  land_all c1
  set -- $pids
  s1=$(started_after c1 0) || fail "c1 never verified"
  sign "$(date +%s)"
  back=$(t)
  expect_exit c1 "$1" 0
  no_restart c1 "$back" || fail "c1 started its verify over when an old ticket came back to life"
  echo "land: landings that come back to the line do not restart the ones behind"
  exit 0
fi

# Verify start times of landing $1, one per line.
starts_of() {
  awk -v who="$1" '$1 == "start" && $2 == who { print $4 }' "$EVENTS"
}

# The wait claim: the front landing passes long before the slow one behind
# it, which is verifying on top of it. Pushing alone would make that one
# start over; the front waits and pushes both.
if [ "$mode" = wait ]; then
  export VERIFY_SECS=3
  new_remote
  clone c1 file-c1
  clone c2 SLOW
  land_all c1 c2
  set -- $pids
  expect_exit c1 "$1" 0
  expect_exit c2 "$2" 0
  grep -q "with 2 landing(s)" "$tmp/out-c1" || fail "the front landing pushed without the slow landing behind it"
  [ "$(starts_of c2 | wc -l)" -eq 1 ] || fail "the slow landing behind started its verify over"
  [ "$(check_bases | wc -l)" -eq 2 ] || fail "both landings did not reach main with their own proofs"
  echo "land: the front waits for the landing verifying behind it"
  exit 0
fi

# The blocked claim: c2 conflicts with c1 ahead of it. c3, behind c2, must
# not wait for c1 to land before it can verify.
if [ "$mode" = blocked ]; then
  new_remote
  clone c1 shared
  (cd "$tmp/c1" && echo slow >SLOW && git add SLOW && git commit -q --amend --no-edit) || fail "could not commit"
  clone c2 shared
  echo other >"$tmp/c2/shared" && (cd "$tmp/c2" && git commit -q -am "c2 changes shared") || fail "could not commit"
  clone c3 file-c3
  land_all c1 c2 c3
  set -- $pids
  expect_exit c1 "$1" 0
  expect_exit c3 "$3" 0
  expect_exit c2 "$2" 2
  c1_end=$(awk '$1 == "end" && $2 == "c1" { print $4; exit }' "$EVENTS")
  c3_start=$(starts_of c3 | head -n 1)
  python3 -I -c "import sys; sys.exit(0 if $c3_start < $c1_end else 1)" ||
    fail "the landing behind a blocked one waited for the front to land before verifying"
  [ "$(check_bases | wc -l)" -eq 2 ] || fail "the two landings that apply did not both reach main with their own proofs"
  [ "$(starts_of c3 | wc -l)" -eq 1 ] || fail "the landing behind verified more than once"
  echo "land: a landing that does not apply moves aside for the ones behind"
  exit 0
fi

# 1. Three landings in line, all passing.
new_remote
for c in c1 c2 c3; do clone "$c" "file-$c"; done
land_all c1 c2 c3
set -- $pids
expect_exit c1 "$1" 0
expect_exit c2 "$2" 0
expect_exit c3 "$3" 0
python3 -I - "$EVENTS" <<'EOF' || fail "landings in line verified one after another, not at the same time"
import sys
runs = {}
for line in open(sys.argv[1]):
    w = line.split()
    runs.setdefault((w[1], w[2]), {})[w[0]] = float(w[3])
def span(c):
    done = [r for (who, _), r in runs.items() if who == c and "end" in r]
    return min(r["start"] for r in done), max(r["end"] for r in done)
for a, b in (("c1", "c2"), ("c2", "c3")):
    if not span(b)[0] < span(a)[1]:
        sys.exit(1)
EOF
[ "$(check_bases | wc -l)" -eq 3 ] || fail "not every landing reached main with its own proof"
for c in c1 c2 c3; do
  git -C "$tmp/seed" cat-file -e "origin/main:file-$c" 2>/dev/null || fail "$c's change is not on main"
done

# 2. The middle landing fails: only it is held back, and the one behind it
# lands verified on top of the one ahead.
new_remote
clone c1 file-c1
clone c2 FAIL
clone c3 file-c3
land_all c1 c2 c3
set -- $pids
expect_exit c1 "$1" 0
expect_exit c2 "$2" 1
expect_exit c3 "$3" 0
[ "$(check_bases | wc -l)" -eq 2 ] || fail "the two passing landings did not both reach main with their own proofs"
git -C "$tmp/seed" cat-file -e origin/main:FAIL 2>/dev/null && fail "the failing landing reached main"
for c in c1 c3; do
  git -C "$tmp/seed" cat-file -e "origin/main:file-$c" 2>/dev/null || fail "$c's change is not on main"
done

echo "land queue: landings in line verified together, and only the failing one was held back"
