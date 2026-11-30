#!/bin/sh
# Lands your commits on main without losing the push race.
#
#   scripts/land.sh [--remote <name>] [--build] [<ref>] [-- <verify args>...]
#
# A merge queue for agents on separate machines. You take a ticket (branch
# `landing-queue/<time>-<id>`); tickets sort by the time they were taken.
# Every landing in line verifies at the same time, on its own machine: it
# rebases the commits on <ref> (default HEAD) that main lacks, dropping old
# `vibecheck: pass for` proof commits, onto the landing directly ahead of
# it, or onto main when none is ahead, and runs `vibecheck verify --base
# <that commit>`. Its ticket publishes the rebased commits and, once verify
# passes, the proof commit, so the landing behind can build on them.
#
# Each landing is verified on its own, against the exact commit before it,
# so every claim keeps its own outcome and every pushed landing has its own
# pass proof. When what is ahead changes (a landing ahead failed, left or
# rebased, or main moved), the landings behind it rebase and verify again.
# A landing that fails because of the one ahead of it is not blamed: it
# waits for that one's outcome first.
#
# The landing at the front pushes once it has passed on the latest main,
# together with the passed landings directly behind it (a train): their
# commits in line order, then their proof commits. It waits, up to 45
# minutes, for the landings behind it that are verifying on top of it, since
# pushing alone would make them start over. A landing whose commits do not
# apply on top of the one ahead moves to the back of the line when others
# are behind it, rather than hold them up. The
# push happens under a lock (branch `landing-lock`) and is never forced, so
# a lost race fails rather than corrupting main. A push the remote refuses
# while main has not moved is retried, and the remote's words are printed. --build uses vibecheck built
# from the commits being landed (for this repo). Arguments after -- go to
# verify, such as --nothing-to-show "<why>".
#
# A ticket not re-signed for 5 minutes loses its place for good, so a
# landing that comes back after its machine was paused takes a new ticket at
# the back, and never makes the landings behind it start over.
#
# Waits until the queue ahead has not moved for 45 minutes. Older copies of
# this script in line are waited for, as before; they hold the lock while
# they verify, so a lock counts as abandoned only after 60 minutes.
#
# Exit codes: 0 pushed, 1 verify failed (logs: /tmp/vibecheck-land.log, or
# $LAND_LOG),
# 2 rebase conflict, 3 could not take a ticket or get the lock, 4 other error.
set -u
# Run from a copy: the checkouts below replace this file.
if [ -z "${LAND_SH_COPY:-}" ]; then
  copy=$(mktemp) || exit 4
  cp "$0" "$copy" || exit 4
  LAND_SH_COPY=$copy exec sh "$copy" "$@"
fi
remote=origin
build=false
ref=HEAD
while [ $# -gt 0 ]; do
  case "$1" in
    --remote) remote=$2; shift 2 ;;
    --build) build=true; shift ;;
    --) shift; break ;;
    *) ref=$1; shift ;;
  esac
done
log=${LAND_LOG:-/tmp/vibecheck-land.log}
lock=refs/heads/landing-lock
stale_secs=3600
wait_secs=2700
train_secs=${LAND_TRAIN_SECS:-2700}
poll=${LAND_POLL_SECS:-10}
# A ticket is re-signed this often, and one not re-signed for dead_secs
# belongs to a landing that died or was paused.
beat_secs=${LAND_BEAT_SECS:-60}
dead_secs=${LAND_DEAD_SECS:-300}
who="${AMP_THREAD_URL:-$(hostname)} pid $$"
cd "$(git rev-parse --show-toplevel)" || exit 4
if [ -n "$(git status --porcelain)" ]; then
  echo "land: commit or stash your changes first" >&2
  exit 4
fi
tip=$(git rev-parse "$ref") || exit 4
# claims.toml merges claim by claim (scripts/claims-merge.py, named in
# .gitattributes), so two threads that each add a claim do not conflict. The
# driver is copied now, before any checkout can change it.
# The rule is given here too, so it applies on a main without .gitattributes.
merger=$(mktemp)
attrs=$(mktemp)
guard=$(mktemp)
cp scripts/claims-merge.py "$merger" || exit 4
cp scripts/claims-guard.py "$guard" || exit 4
echo "claims.toml merge=claims" >"$attrs"
branch=$(git symbolic-ref -q --short HEAD || true)
empty_tree=$(git hash-object -t tree /dev/null)
mine=""
ticket=""
# This landing: waiting (nothing to verify yet), verifying, passed, unsure
# (failed on top of a landing whose own outcome is not known yet), failed.
state=waiting
base=""
head=""
proof=""
started=0
passed_at=0
job=""
phase=""
blocked=""
beat=0
# When this landing last re-signed its ticket.
last_ok=0
# Tickets seen dead. A dead ticket lost its place: if its landing comes back,
# it is not counted ahead, so it cannot make the landings behind it start over.
gone=""
# Push without the landings behind, after their proofs did not stack.
solo=false

release() {
  if [ -n "$job" ]; then
    kill "$job" 2>/dev/null
    wait "$job" 2>/dev/null
    job=""
  fi
  rm -f "$merger" "$attrs" "$guard" "$LAND_SH_COPY"
  if [ -n "$ticket" ]; then
    git push -q "$remote" ":$ticket" 2>/dev/null || true
    ticket=""
  fi
  if [ -n "$branch" ] && [ "$(git symbolic-ref -q --short HEAD || true)" != "$branch" ]; then
    git cherry-pick --abort 2>/dev/null
    git checkout -q -f "$branch" 2>/dev/null || true
  fi
  if [ -n "$mine" ]; then
    git push -q --force-with-lease="$lock:$mine" "$remote" ":$lock" 2>/dev/null ||
      echo "land: could not release the lock; it expires in $((stale_secs / 60)) minutes" >&2
    mine=""
  fi
}
trap release EXIT
trap 'exit 4' INT TERM

short() {
  echo "$1" | cut -c1-12
}

# The ticket's name keeps its place in line; its commit says when its owner
# was last alive, and what it is verifying. A landing re-signs it every
# minute and whenever its state changes; a ticket not re-signed for 5
# minutes belongs to a landing that died. Its parents carry the rebased
# commits and the proof, so the landings behind can fetch them.
heartbeat() {
  now=$(date +%s)
  [ "${1:-}" != now ] && [ $((now - beat)) -lt "$beat_secs" ] && return 0
  parents=""
  [ -n "$head" ] && parents="-p $head"
  [ -n "$proof" ] && parents="$parents -p $proof"
  # shellcheck disable=SC2086 # parents is a list of -p <sha> words
  token=$(printf 'landing ticket for %s alive %s\n\nland-queue 2\nstate %s\nbase %s\nhead %s\nproof %s\nstarted %s\n' \
    "$who" "$now" "$state" "$base" "$head" "$proof" "$started" | git commit-tree "$empty_tree" $parents) || return 1
  if ! err=$(git push -q -f "$remote" "$token:$ticket" 2>&1); then
    echo "land: could not re-sign the queue ticket $ticket on $remote: $err" >&2
    # Try again on the next pass, not a minute later.
    beat=0
    return 1
  fi
  beat=$now
  last_ok=$now
}

# GitHub refuses some pushes at random, so the first push is tried 3 times.
take_ticket() {
  ticket="refs/heads/landing-queue/$(date +%s)-$(short "$tip")-$$"
  for try in 1 2 3; do
    heartbeat now && return 0
    [ "$try" -lt 3 ] && sleep $((try * ${LAND_RETRY_SECS:-5}))
  done
  echo "land: could not push the queue ticket $ticket to $remote, so this landing is not in line" >&2
  ticket=""
  return 1
}

field() {
  git log -1 --format=%B "$1" | sed -n "s/^$2 //p" | head -n 1
}

# Fetches main and the queue. Sets main, the live tickets ahead of this one
# (`ahead`, nearest last), the one directly ahead (`prev`, with prev_state,
# prev_head, prev_new), and the live tickets behind (`behind`, in order).
# Tickets of landings already on main, or that failed, are not counted.
scan() {
  if ! err=$(git fetch -q --prune "$remote" main "+refs/heads/landing-queue/*:refs/landing-queue/*" \
    "+refs/heads/landing-lock*:refs/landing-seen/landing-lock*" 2>&1); then
    echo "land: could not fetch main and the queue from $remote: $err" >&2
    return 1
  fi
  main=$(git rev-parse "$remote/main") || return 1
  now=$(date +%s)
  # Someone else is pushing, or an older copy of this script is verifying
  # under the lock: main is about to move.
  locked=false
  held=$(git rev-parse -q --verify refs/landing-seen/landing-lock 2>/dev/null || true)
  if [ -n "$held" ] && [ "$held" != "$mine" ]; then
    since=$(git log -1 --format=%s "$held" | sed -n 's/.* since \([0-9]*\)$/\1/p')
    [ -n "$since" ] && [ $((now - since)) -le "$stale_secs" ] && locked=true
  fi
  ahead=""
  behind=""
  seen=false
  for t in $(git for-each-ref --format='%(refname)' refs/landing-queue/ | sort); do
    if [ "refs/heads/${t#refs/}" = "$ticket" ]; then
      seen=true
      continue
    fi
    alive=$(git log -1 --format=%s "$t" | sed -n 's/.* alive \([0-9]*\)$/\1/p')
    # A ticket dead for an hour belongs to a landing that was killed.
    if [ -n "$alive" ] && [ $((now - alive)) -gt 3600 ]; then
      git push -q "$remote" ":refs/heads/${t#refs/}" 2>/dev/null || true
      continue
    fi
    case " $gone " in *" $t "*) continue ;; esac
    if [ -z "$alive" ] || [ $((now - alive)) -gt "$dead_secs" ]; then
      gone="$gone $t"
      continue
    fi
    s=$(field "$t" state)
    [ "$s" = failed ] && continue
    h=$(field "$t" head)
    if [ "$s" = passed ] && [ -n "$h" ] && git merge-base --is-ancestor "$h" "$main" 2>/dev/null; then
      continue
    fi
    if $seen; then
      behind="$behind $t"
    else
      ahead="$ahead $t"
    fi
  done
  set -- $ahead
  nahead=$#
  prev=""
  prev_state=""
  prev_head=""
  prev_new=false
  if [ "$nahead" -gt 0 ]; then
    eval "prev=\${$#}"
    if [ "$(field "$prev" land-queue)" = 2 ]; then
      prev_new=true
      prev_state=$(field "$prev" state)
      prev_head=$(field "$prev" head)
    fi
  fi
}

claims_at() {
  git show "$1:claims.toml" >"$2" 2>/dev/null || : >"$2"
}

check_claims() {
  dir=$(mktemp -d)
  claims_at "$1" "$dir/main"
  claims_at "$2" "$dir/base"
  claims_at "$3" "$dir/tip"
  claims_at "$4" "$dir/landed"
  python3 -I "$guard" "$dir/main" "$dir/base" "$dir/tip" "$dir/landed"
  ok=$?
  rm -rf "$dir"
  return $ok
}

stop_job() {
  if [ -n "$job" ]; then
    kill "$job" 2>/dev/null
    wait "$job" 2>/dev/null
    job=""
  fi
}

# Rebases this landing's commits onto $1. Returns 0 when there is something
# to verify, 1 when it does not apply there (or the claims guard refused),
# and exits when that is final: on main, a conflict or a changed claim is
# this landing's own.
rebase_onto() {
  onto=$1
  git checkout -q --detach "$onto" || exit 4
  for c in $(git rev-list --reverse --no-merges --right-only --cherry-pick "$main...$tip"); do
    case "$(git log -1 --format=%s "$c")" in
      "vibecheck: pass for "* | "vibecheck: fail for "*) continue ;;
    esac
    if ! git -c core.attributesFile="$attrs" -c merge.claims.name="claims by id" \
      -c merge.claims.driver="python3 -I $merger %O %A %B" \
      cherry-pick "$c" >/dev/null 2>&1; then
      git cherry-pick --abort 2>/dev/null || git reset -q --hard
      if [ "$onto" = "$main" ]; then
        echo "land: $c does not apply on $remote/main; rebase it yourself" >&2
        exit 2
      fi
      echo "land: $(short "$c") does not apply on top of the landing ahead; waiting for it to land"
      return 1
    fi
  done
  if [ "$(git rev-parse HEAD)" = "$onto" ]; then
    echo "land: nothing to land: $remote/main already has these changes" >&2
    exit 4
  fi
  # A merge must never drop or change another thread's claim: every claim
  # you did not change lands exactly as the commit below has it, and yours
  # as you wrote.
  if ! check_claims "$onto" "$(git merge-base "$tip" "$onto")" "$tip" HEAD; then
    if [ "$onto" = "$main" ]; then
      echo "land: the rebase changed claims.toml in a way you did not; fix it by hand and run again" >&2
      exit 2
    fi
    echo "land: on top of the landing ahead, the rebase would change its claims; waiting for it to land"
    return 1
  fi
  return 0
}

start_job() {
  if [ "$phase" = build ]; then
    (exec cargo build -q --release --locked -p vibecheck) >>"$log" 2>&1 &
  else
    vc=vibecheck
    $build && vc=./target/release/vibecheck
    (exec "$vc" verify --base "$base" "$@") >>"$log" 2>&1 &
  fi
  job=$!
}

# Takes the lock for the push. Returns 1 when someone else holds it.
take_lock() {
  now=$(date +%s)
  token=$(git commit-tree "$empty_tree" -m "landing lock held by $who since $now")
  if git push -q --force-with-lease="$lock:" "$remote" "$token:$lock" 2>/dev/null; then
    mine=$token
    return 0
  fi
  held=$(git ls-remote "$remote" "$lock" | cut -f1)
  if [ -n "$held" ] && git fetch -q "$remote" "$lock" 2>/dev/null; then
    since=$(git log -1 --format=%s "$held" | sed -n 's/.* since \([0-9]*\)$/\1/p')
    echo "land: at the front; waiting for: $(git log -1 --format=%s "$held")"
    if [ -n "$since" ] && [ $((now - since)) -gt "$stale_secs" ]; then
      echo "land: the lock is over $((stale_secs / 60)) minutes old; taking it over"
      if git push -q --force-with-lease="$lock:$held" "$remote" "$token:$lock" 2>/dev/null; then
        mine=$token
        return 0
      fi
    fi
  fi
  return 1
}

drop_lock() {
  git push -q --force-with-lease="$lock:$mine" "$remote" ":$lock" 2>/dev/null || true
  mine=""
}

# The proof commit $1 must add only .vibecheck/ files on top of $3, and its
# bundle must say pass for exactly base $2 and head $3.
proof_ok() {
  [ "$(git rev-parse "$1^")" = "$3" ] || return 1
  [ -z "$(git diff --name-only "$3" "$1" | grep -v '^\.vibecheck/')" ] || return 1
  git show "$1:.vibecheck/out/$3/attestation.json" 2>/dev/null | python3 -I -c '
import json, sys
b = json.load(sys.stdin)
s = b.get("subject", {})
sys.exit(0 if b.get("result") == "pass" and s.get("base_commit") == sys.argv[1] and s.get("head_commit") == sys.argv[2] else 1)
' "$2" "$3"
}

# The train: this landing, then each passed landing directly behind whose
# base is the head before it. Sets train_heads, train_proofs and `waiting`
# (true when the next one behind is still verifying on this train). Pushing
# without it would make it, and every landing behind it, verify again, since
# main would then end in this landing's proof, not the head they built on.
make_train() {
  train_heads=$head
  train_proofs=$proof
  last=$head
  waiting=false
  for t in $behind; do
    [ "$(field "$t" land-queue)" = 2 ] || break
    [ "$(field "$t" base)" = "$last" ] || break
    $solo && break
    s=$(field "$t" state)
    if [ "$s" = verifying ]; then
      waiting=true
      break
    fi
    [ "$s" = passed ] || break
    h=$(field "$t" head)
    p=$(field "$t" proof)
    git merge-base --is-ancestor "$last" "$h" 2>/dev/null || break
    proof_ok "$p" "$last" "$h" || break
    train_heads="$train_heads $h"
    train_proofs="$train_proofs $p"
    last=$h
  done
}

# Pushes HEAD to main, never forced, printing whatever the remote says.
# GitHub sometimes refuses a push with only "(failed)" or "(Internal Server
# Error)" when other pushes reach the repo at the same moment (as the queue's
# tickets do every minute), so a refusal is retried while main is still
# where this landing was verified on; a refusal that did update main counts.
push_main() {
  pushed=$(git rev-parse HEAD)
  for try in 1 2 3 4 5; do
    if out=$(git push "$remote" HEAD:main 2>&1); then
      return 0
    fi
    echo "land: $remote refused the push to main (try $try of 5):" >&2
    printf '%s\n' "$out" | sed 's/^/land:   /' >&2
    git fetch -q "$remote" main || return 1
    now_main=$(git rev-parse "$remote/main")
    if [ "$now_main" = "$pushed" ]; then
      echo "land: main has the push all the same"
      return 0
    fi
    if [ "$now_main" != "$main" ]; then
      echo "land: main moved to $(short "$now_main") meanwhile; verifying again" >&2
      return 1
    fi
    sleep $((try * ${LAND_RETRY_SECS:-5}))
  done
  echo "land: $remote refused the push 5 times; see the messages above" >&2
  return 1
}

# Pushes the train: the last head carries every landing's commits, then
# each proof commit on top. Returns 1 to try again later.
push_train() {
  take_lock || return 1
  git fetch -q "$remote" main || { drop_lock; return 1; }
  if [ "$(git rev-parse "$remote/main")" != "$main" ]; then
    echo "land: main moved; verifying again on the new main"
    drop_lock
    return 1
  fi
  set -- $train_heads
  eval "last=\${$#}"
  git checkout -q --detach "$last" || exit 4
  for p in $train_proofs; do
    if ! git cherry-pick "$p" >/dev/null 2>&1; then
      git cherry-pick --abort 2>/dev/null || git reset -q --hard
      echo "land: proof commit $(short "$p") does not stack; pushing alone" >&2
      drop_lock
      solo=true
      return 1
    fi
  done
  if ! push_main; then
    drop_lock
    return 1
  fi
  set -- $train_heads
  echo "land: pushed $(git rev-parse --short HEAD) to $remote/main with $# landing(s)"
  if [ -n "$branch" ]; then
    git branch -q -f "$branch" HEAD && git checkout -q "$branch"
  fi
  drop_lock
  return 0
}

take_ticket || exit 3
: >"$log"
moved=$(date +%s)
said=""
was=""
while :; do
  sleep_for=$poll
  # Passed in this pass: decide on the push only after a fresh look at the
  # queue, so a landing behind that just started verifying is seen.
  fresh=false
  # Away longer than a ticket lives, as when the machine was paused: the
  # landings behind took this one for dead and moved on, so it goes to the
  # back of the line rather than make them start over.
  now=$(date +%s)
  if [ "$last_ok" -gt 0 ] && [ $((now - last_ok)) -gt "$dead_secs" ]; then
    echo "land: this landing was away for $(((now - last_ok) / 60)) minute(s) and lost its place; taking a new ticket"
    git push -q "$remote" ":$ticket" 2>/dev/null || true
    take_ticket || exit 3
  fi
  heartbeat || true
  if ! scan; then
    sleep "$poll"
    continue
  fi
  now=$(date +%s)
  picture="$main $ahead $prev_state $prev_head"
  if [ "$picture" != "$was" ] || [ -n "$job" ]; then
    moved=$now
    was=$picture
  fi
  if [ $((now - moved)) -gt "$wait_secs" ]; then
    echo "land: gave up: the queue ahead has not moved for $((wait_secs / 60)) minutes" >&2
    exit 3
  fi

  # Landed in a train pushed by the landing ahead.
  if [ "$state" = passed ] && git merge-base --is-ancestor "$head" "$main" &&
    git log --format=%s "$head..$main" | grep -q "^vibecheck: pass for $(short "$head")"; then
    echo "land: landed with the landing ahead; $remote/main is now $(short "$main")"
    if [ -n "$branch" ]; then
      git checkout -q --detach "$main" && git branch -q -f "$branch" "$main" && git checkout -q "$branch"
    fi
    exit 0
  fi

  # What to build on: main when nothing is ahead, the head of the landing
  # directly ahead when it is rebased, otherwise nothing yet. While someone
  # else holds the lock, main is about to move: start nothing new.
  want=""
  if [ "$nahead" -eq 0 ] && $locked; then
    want=$base
  elif [ "$nahead" -eq 0 ]; then
    want=$main
  elif $prev_new && [ -n "$prev_head" ] && { [ "$prev_state" = verifying ] || [ "$prev_state" = passed ]; }; then
    want=$prev_head
  fi

  if [ "$want" != "$base" ] && { [ -n "$base" ] || [ "$want" != "$blocked" ]; }; then
    stop_job
    state=waiting
    base=""
    head=""
    proof=""
    if [ -n "$want" ] && [ "$want" != "$blocked" ]; then
      if rebase_onto "$want"; then
        base=$want
        head=$(git rev-parse HEAD)
        state=verifying
        started=$now
        blocked=""
        : >"$log"
        if $build; then phase=build; else phase=verify; fi
        start_job "$@"
        if [ "$nahead" -eq 0 ]; then
          echo "land: verifying on $remote/main $(short "$main")"
        else
          echo "land: verifying on top of the $nahead landing(s) ahead"
        fi
      else
        blocked=$want
      fi
    fi
    heartbeat now || true
  fi

  # Blocked on the landing ahead: waiting here would hold up every landing
  # behind this one, which can only build on a landing that has a head.
  if [ "$state" = waiting ] && [ -n "$blocked" ] && [ -n "$behind" ]; then
    echo "land: moving to the back of the line, so the landings behind are not held up"
    git push -q "$remote" ":$ticket" 2>/dev/null || true
    take_ticket || exit 3
    blocked=""
  fi

  if [ "$state" = waiting ] && [ "$said" != "$beat" ]; then
    echo "land: waiting in line: $nahead landing(s) ahead"
    said=$beat
  fi

  # The job finished.
  if [ -n "$job" ] && ! kill -0 "$job" 2>/dev/null; then
    wait "$job"
    rc=$?
    job=""
    if [ "$phase" = build ]; then
      [ "$rc" -eq 0 ] || { echo "land: cargo build failed; see $log" >&2; exit 4; }
      phase=verify
      start_job "$@"
    elif [ "$rc" -eq 0 ]; then
      grep -m1 '^vibecheck: \(PASS\|FAIL\)' "$log"
      proof=$(git rev-parse HEAD)
      if ! proof_ok "$proof" "$base" "$head"; then
        echo "land: verify passed but left no proof commit for $(short "$head"); see $log" >&2
        exit 4
      fi
      state=passed
      passed_at=$now
      fresh=true
      heartbeat now || true
    else
      grep -m1 '^vibecheck: \(PASS\|FAIL\)' "$log"
      state=unsure
      heartbeat now || true
    fi
  fi

  # A failure counts as this landing's own only when what it was built on
  # is main or a landing that passed; otherwise wait for that one's outcome.
  if [ "$state" = unsure ]; then
    if [ "$base" = "$main" ] || [ "$prev_state" = passed ]; then
      state=failed
      heartbeat now || true
      echo "land: verify failed; see $log" >&2
      exit 1
    fi
    if [ "$said" != "$beat" ]; then
      echo "land: verify failed on top of the landing ahead, which is still verifying; waiting for its outcome"
      said=$beat
    fi
  fi

  if [ "$state" = passed ] && ! $fresh && [ "$nahead" -eq 0 ] && [ "$base" = "$main" ]; then
    make_train
    if $waiting && [ $((now - passed_at)) -lt "$train_secs" ]; then
      if [ "$said" != "$beat" ]; then
        echo "land: passed; waiting for the landing behind, which is verifying on top of this one"
        said=$beat
      fi
    elif push_train; then
      exit 0
    fi
  fi
  sleep "$sleep_for"
done
