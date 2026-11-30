#!/usr/bin/env bash
# Builds the sample app's history with real vibecheck runs, then exports its
# audit packs. Usage: make-sample.sh <vibecheck binary> <vibecheck-audit binary> <out dir>
#
# The app is a small dose calculator (the kind of code FDA software guidance
# covers). Each change states a claim in claims.toml: one sentence and a test
# that must fail on the old code and pass on the new. Its history has the
# cases an auditor should see:
#   1. a change shown by its claim, with passing evidence
#   2. a change whose run failed, then a fix shown by its claim
#   3. a change that weakens the check config (flagged for a person)
#   4. a change nobody ran vibecheck on (no evidence)
# The first change and the rounding fix are also reviewed by a second agent
# session (`vibecheck review`) on side branches: every break in the cap is
# caught, but one break in the rounding survives its test, so that claim is
# broken by its review.
# Each passing change then lands (branch `landed`), so the next run checks
# against it and earlier claims count as kept. Three packs: <out> for the
# whole branch; <out>-first-change for the first change alone, the best a
# pack can show today; <out>-old-cases-only for the rounding fix alone,
# where every change passes and is shown but the kept cap claim holds only
# for its old cases, because the fix edited dose.py, which the claim depends on;
# and <out>-shown-again, where a change extends the cap claim's test so it
# fails on the old code, which shows the kept claim again.
#
# With VIBECHECK_SAMPLE_LEDGER=<url> and VIBECHECK_SAMPLE_LEDGER_TOKEN set, each
# run is also sent to that ledger (server/) and its receipt committed beside it.
set -euo pipefail
# Start from a clean environment: vibecheck refuses to commit logs that hold
# the value of a variable the checks were not given, and a caller's
# environment (such as cargo's) can name the temp paths a failing test prints.
if [ -z "${VIBECHECK_SAMPLE_CLEAN:-}" ]; then
  exec env -i VIBECHECK_SAMPLE_CLEAN=1 PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" \
    VIBECHECK_SAMPLE_LEDGER="${VIBECHECK_SAMPLE_LEDGER:-}" VIBECHECK_SAMPLE_LEDGER_TOKEN="${VIBECHECK_SAMPLE_LEDGER_TOKEN:-}" \
    bash "$0" "$@"
fi
VC=$(realpath "$1"); AUDIT=$(realpath "$2"); OUT=$(realpath -m "$3")
SAMPLE_DIR=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
export HOME="$WORK/home" GIT_AUTHOR_NAME="coding agent" GIT_AUTHOR_EMAIL="agent@example.com"
export GIT_COMMITTER_NAME="coding agent" GIT_COMMITTER_EMAIL="agent@example.com"
mkdir -p "$HOME" "$WORK/app"
cd "$WORK/app"
git init -q -b main
"$VC" init >/dev/null
LEDGER_KEY="$HOME/.config/vibecheck/ledger_keys"
if [ -n "${VIBECHECK_SAMPLE_LEDGER:-}" ]; then
  curl -fsS "$VIBECHECK_SAMPLE_LEDGER/v1/key" | python3 -c 'import json,sys; print(json.load(sys.stdin)["public_key"])' > "$LEDGER_KEY"
fi
cat > vibecheck.toml <<'EOF'
version = 0

[env]
pass = ["PATH", "HOME"]
cache_dirs = []

[[check]]
id = "tests"
kind = "test"
run = "python3 -m unittest -v"
required = true
timeout_secs = 120

[[check]]
id = "compile"
kind = "static-analysis"
run = "python3 -m py_compile dose.py"
required = true
timeout_secs = 60
EOF
cat > dose.py <<'EOF'
"""Weight-based dose calculator."""


def dose_mg(weight_kg, mg_per_kg):
    if weight_kg <= 0:
        raise ValueError("weight must be positive")
    return weight_kg * mg_per_kg
EOF
cat > test_dose.py <<'EOF'
import unittest

from dose import dose_mg


class DoseTest(unittest.TestCase):
    def test_scales_with_weight(self):
        self.assertEqual(dose_mg(10, 5), 50)

    def test_rejects_zero_weight(self):
        with self.assertRaises(ValueError):
            dose_mg(0, 5)
EOF
git add -A && git commit -q -m "Dose calculator with tests"
git branch landed
git checkout -q -b work

# Exit 1 (a check failed) is expected for run 2; anything else but 0 is a real error.
verify() {
  local code=0
  "$VC" verify --base landed --session "sample-session-$1" "${@:2}" >/dev/null 2>"$WORK/verify-$1.err" || code=$?
  if grep -q "warning" "$WORK/verify-$1.err"; then cat "$WORK/verify-$1.err" >&2; exit 1; fi
  if [ "$code" -gt 1 ]; then cat "$WORK/verify-$1.err" >&2; echo "vibecheck verify exited $code" >&2; exit 1; fi
  if [ -n "$LEDGER" ]; then
    # Send the run to the ledger, then keep its receipt with the record.
    # submit commits it itself; an older vibecheck only saved it.
    local head dir
    head=$(git rev-parse HEAD^)
    dir=".vibecheck/out/$head"
    VIBECHECK_LEDGER_TOKEN="$LEDGER_TOKEN" "$VC" submit "$dir" --ledger "$LEDGER" >/dev/null
    git add -f "$dir/receipt.json"
    git diff --cached --quiet || git commit -qm "vibecheck: ledger receipt for $head"
  fi
  if [ "$code" -eq 0 ]; then git branch -f landed HEAD; fi
}
# A second agent session breaks the code the change added, one edit at a
# time, and records which breaks the claim's test caught; vibecheck review
# checks each record again and commits it beside the code. It runs on a
# branch off the reviewed commit, so the messy branch keeps its shape.
review() {
  local code=0
  git checkout -q -b "reviewed-$2" "$3"
  # Exit 1 means a break survived (an open finding), which review 3 expects.
  "$VC" review --base "$1" --session "sample-reviewer-$2" >"$WORK/review-$2.out" 2>&1 || code=$?
  if [ "$code" -gt 1 ] || grep -q "refused" "$WORK/review-$2.out"; then cat "$WORK/review-$2.out" >&2; exit 1; fi
  if [ "$2" = 1 ]; then verified_sessions "$3"; fi
  if [ -n "$LEDGER" ]; then
    local rec
    for rec in $(git diff --name-only "$3" HEAD -- .vibecheck/evidence | grep '/record.json$'); do
      # A record the ledger refuses stays self-signed, and the pack says so.
      if grep -q '"kind":"review"' "$rec" && ! submit_record "$(dirname "$rec")" 2>"$WORK/submit-$2.err"; then
        echo "note: the ledger refused review record $rec; it stays self-signed: $(tail -1 "$WORK/submit-$2.err")" >&2
      fi
    done
    git add -f .vibecheck/evidence
    git diff --cached --quiet || git commit -qm "vibecheck: ledger receipts for review $2"
  fi
  git rev-parse HEAD
  git checkout -q work
}

# The first change's review again, with verified sessions: sample/sessions.py
# stands in for the ledger's login, offline, with a sample ledger key, and
# signs a copy of the author's run bundle (the run whose code tree the review
# names) with one session and the review with another. Both records stay:
# the one with session names the reviewer wrote itself proves nothing about
# who reviewed and reads "can't tell"; this one counts as reviewed only for a
# reader who pins the sample ledger key.
SESSION_LEDGER="$HOME/.config/vibecheck/sample_session_ledger"
verified_sessions() {
  local rec tree bundle new
  rec=$(git diff --name-only "$1" HEAD -- .vibecheck/evidence | grep '/record.json$' | xargs grep -l '"kind":"review"' | head -1)
  tree=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["subject"]["tree_hash"])' "$rec")
  bundle=$(grep -l "\"tree_hash\":\"$tree\"" .vibecheck/out/*/attestation.json | head -1)
  new=$(python3 -I "$SAMPLE_DIR/sessions.py" "$SAMPLE_DIR/../verify/verify.py" "$(dirname "$rec")" "$bundle" \
    "$HOME/.config/vibecheck/signing_key" "$SESSION_LEDGER")
  git add -f "$new" && git commit -qm "vibecheck: review evidence for the first change, with verified sessions"
}

# Sends one evidence record and its logs to the ledger, which checks the
# record's signature and recomputes its outcome before countersigning, and
# keeps the receipt beside the record.
submit_record() {
  python3 -I - "$1" "$LEDGER" "$LEDGER_TOKEN" <<'EOF'
import json, sys, urllib.request
d, url, token = sys.argv[1:]
rec = json.load(open(f"{d}/record.json"))
def send(method, path, body):
    req = urllib.request.Request(url + path, data=body, method=method,
                                 headers={"Authorization": "Bearer " + token, "content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read()
for log in rec["logs"]:
    send("PUT", "/v1/logs/" + log["sha256"], open(f"{d}/{log['path']}", "rb").read())
receipt = json.loads(send("POST", "/v1/records", open(f"{d}/record.json", "rb").read()))
with open(f"{d}/receipt.json", "w") as f:
    f.write(json.dumps(receipt, sort_keys=True, separators=(",", ":"), ensure_ascii=False) + "\n")
EOF
}
LEDGER=${VIBECHECK_SAMPLE_LEDGER:-}; LEDGER_TOKEN=${VIBECHECK_SAMPLE_LEDGER_TOKEN:-}
unset VIBECHECK_SAMPLE_LEDGER_TOKEN

# A claim: id, sentence, test file, text the old-code failure must contain.
claim() {
  printf '\n[[claim]]\nid = "%s"\nsays = "%s"\ndepends_on = ["dose.py"]\n[claim.test]\nrun = "python3 -m unittest -v %s"\nfiles = ["%s"]\nfails_with = "%s"\ntimeout_secs = 60\n' \
    "$1" "$2" "$(basename "$3" .py)" "$3" "$4" >> claims.toml
}

# A small property runner for the sample, writing the report vibecheck-sim
# reads (simulation/README.md): the property's seed from the base seed and its
# name, one input chain with checkpoints, and a replay of each kept case.
write_runner() {
  cat > simcheck.py <<'EOF'
import hashlib, json, os, random, traceback

RUNNER = "vibecheck-sim-sample-python"


def sha(s):
    return hashlib.sha256(s.encode()).hexdigest()


def is_checkpoint(n):
    k = 1
    while k < n:
        k *= 10
    return k == n


def holds(prop, value):
    try:
        prop(value)
        return True, ""
    except Exception:
        return False, traceback.format_exc(limit=1).strip().splitlines()[-1]


def check(name, gen, prop, render):
    """gen(rng) builds an input; prop(input) raises when it does not hold."""
    base = os.environ.get("VIBECHECK_SIM_SEED", "0")
    cases = int(os.environ.get("VIBECHECK_SIM_CASES", "100"))
    seed = int(sha(f"{base}:{name}")[:8], 16)
    lines = [{"t": "start", "property": name, "runner": RUNNER, "seed": str(seed), "cases": cases}]
    problems = []
    for path in filter(None, os.environ.get("VIBECHECK_SIM_REGRESSIONS", "").split(":")):
        for raw in open(path) if os.path.exists(path) else []:
            e = json.loads(raw) if raw.strip() else None
            if not e or e["property"] != name:
                continue
            ok, msg = holds(prop, e["replay"])
            line = {"t": "regression", "property": name, "id": e["id"], "outcome": "pass" if ok else "fail"}
            if not ok:
                line["message"] = msg
                problems.append(f"kept case {e['input']} fails again: {msg}")
            lines.append(line)
    rng = random.Random(seed)
    chain, checkpoints, passed, failed = sha("vibecheck-sim/v1"), {}, 0, 0
    for n in range(1, cases + 1):
        value = gen(rng)
        chain = sha(chain + "\n" + render(value))
        if is_checkpoint(n):
            checkpoints[str(n)] = chain
        ok, msg = holds(prop, value)
        if ok:
            passed += 1
            continue
        failed = 1
        lines.append({"t": "failure", "property": name, "seed": str(seed), "case": n, "input": render(value),
                      "shrinks": 0, "replay": value, "message": msg})
        problems.append(f"{name} failed on case {n}: {render(value)}: {msg}")
        break
    lines.append({"t": "end", "property": name, "passed": passed, "discarded": 0, "failed": failed,
                  "labels": {}, "digest": chain, "checkpoints": checkpoints})
    if os.environ.get("VIBECHECK_SIM_REPORT"):
        with open(os.environ["VIBECHECK_SIM_REPORT"], "a") as f:
            f.write("".join(json.dumps(l) + "\n" for l in lines))
    if problems:
        raise SystemExit("\n".join(problems))
EOF
}

# A change that touches the cap and extends the cap claim's test to cover
# it, on branch `extended` off $1; prints its last commit. The extended test
# fails on the old code, so the kept cap claim is shown again. The change
# also touches the code the other kept claims depend on, without testing
# anything new for them, so they hold for their old cases only.
extended() {
  git checkout -q -b extended "$1"
  git branch -f landed "$1"
  sed -i 's/    return min(dose_mg(weight_kg, mg_per_kg), max_mg)/    if max_mg < 0:\n        raise ValueError("maximum must not be negative")\n    return min(dose_mg(weight_kg, mg_per_kg), max_mg)/' dose.py
  cat >> test_cap.py <<'EOF2'

    def test_rejects_a_negative_maximum(self):
        from dose import capped_dose_mg
        with self.assertRaises(ValueError):
            capped_dose_mg(100, 5, -1)
EOF2
  # The extended test fails on the old code by not raising, not by a missing name.
  python3 - <<'EOF2'
s = open("claims.toml").read()
old = 'run = "python3 -m unittest -v test_cap"\nfiles = ["test_cap.py"]\nfails_with = "cannot import name"'
assert old in s
open("claims.toml", "w").write(s.replace(old, old.replace("cannot import name", "ValueError not raised")))
EOF2
  git add -A && git commit -qm "Refuse a negative maximum dose"
  verify 6 >&2
  git rev-parse HEAD
  git checkout -q work
}

# On branch `test-only` off $1: a check that runs only when docs change, then
# a change that edits only the cap claim's test. The second run skips the docs
# check (no docs changed), and, because the cap's code did not change, runs
# the edited test on the code from before the cap existed (the base of the
# cap's last shown record), where it fails: the cap claim is shown again from
# its origin. Prints the config commit and the last commit.
# On its own branch from the reviewed rounding fix: the review that says the
# rounding claim is broken is retired, and so is the claim's test record;
# beside them, a copy of the review made for an earlier wording of the claim,
# which no longer checks out. Prints the last commit.
retired_branch() {
  git checkout -q -b retired "$1"
  local broken held
  broken=$(dirname "$(grep -l '"kind":"review"' .vibecheck/evidence/half-mg-rounding/*/record.json | head -1)")
  held=$(dirname "$(grep -l '"kind":"test"' .vibecheck/evidence/half-mg-rounding/*/record.json | head -1)")
  python3 - "$broken" <<'EOF2'
import hashlib, json, os, shutil, sys
src = sys.argv[1]
v = json.load(open(os.path.join(src, "record.json")))
v["claim"]["claim_sha256"] = hashlib.sha256(b"an earlier wording of half-mg-rounding").hexdigest()
data = json.dumps(v, separators=(",", ":"), sort_keys=True, ensure_ascii=False).encode()
dst = os.path.join(os.path.dirname(src), hashlib.sha256(data).hexdigest())
shutil.copytree(src, dst)
if os.path.exists(os.path.join(dst, "receipt.json")):
    os.remove(os.path.join(dst, "receipt.json"))
open(os.path.join(dst, "record.json"), "wb").write(data)
EOF2
  git add -f .vibecheck/evidence && git commit -qm "Keep a review from an earlier wording of the rounding claim"
  "$VC" evidence retire "$broken" --reason "the break it found was in code since removed" >&2
  "$VC" evidence retire "$held" --reason "superseded by a newer run" >&2
  git rev-parse HEAD
  git checkout -q work
}

test_only() {
  git checkout -q -b test-only "$1"
  git branch -f landed "$1"
  printf '\n[[check]]\nid = "docs"\nkind = "lint"\nrun = "test -d docs || true"\nrequired = true\ntimeout_secs = 30\nwhen_changed = ["docs/**"]\n' >> vibecheck.toml
  git commit -qam "Check the docs only when they change"
  verify 7 --nothing-to-show "adds a check that runs when docs change" >&2
  local config
  config=$(git rev-parse HEAD)
  cat >> test_cap.py <<'EOF2'

    def test_caps_a_small_maximum(self):
        from dose import capped_dose_mg
        self.assertEqual(capped_dose_mg(100, 5, 1), 1)
EOF2
  git commit -qam "Cover a small maximum in the cap test"
  verify 8 >&2
  echo "$config $(git rev-parse HEAD)"
  git checkout -q work
}

# The simulation change, on branch `simulated`; prints its last commit.
simulation() {
  git checkout -q -b simulated landed
  export PATH="$(dirname "$VC"):$PATH"
  write_runner
  cat > schedule.py <<'EOF'
"""Splitting a daily dose into whole-milligram doses."""


def split_mg(total_mg, times):
    base, extra = divmod(total_mg, times)
    return [base + 1] * extra + [base] * (times - extra)
EOF
  cat > prop_split.py <<'EOF'
from simcheck import check


def prop(v):
    from schedule import split_mg
    parts = split_mg(v["total"], v["times"])
    assert len(parts) == v["times"], parts
    assert sum(parts) == v["total"], parts
    assert max(parts) - min(parts) <= 1, parts


check("split-adds-up", lambda r: {"total": r.randint(0, 10000), "times": r.randint(1, 12)}, prop,
      lambda v: f"split_mg({v['total']}, {v['times']})")
EOF
  # A case kept from when the property was written: more doses than milligrams.
  python3 -I - > split.sim-regressions.jsonl <<'EOF'
import hashlib, json
replay = {"times": 12, "total": 1}
rid = hashlib.sha256(("split-adds-up\n" + json.dumps(replay, sort_keys=True, separators=(",", ":"))).encode()).hexdigest()[:16]
print(json.dumps({"property": "split-adds-up", "id": rid, "replay": replay, "input": "split_mg(1, 12)",
                  "message": "kept when the property was written: more doses than milligrams", "seed": "0"}))
EOF
  printf '\n[[claim]]\nid = "split-adds-up"\nsays = "Splitting a daily dose into N whole-milligram doses gives N doses that add up to it and differ by at most 1 mg."\ndepends_on = ["schedule.py", "simcheck.py"]\nrequired_strength = "shown_broadly"\n[claim.test]\nkind = "simulation"\nrun = "vibecheck-sim run --cases 1000 --expect split-adds-up --regressions split.sim-regressions.jsonl -- python3 prop_split.py"\nfiles = ["prop_split.py", "simcheck.py", "split.sim-regressions.jsonl"]\nfails_with = "vibecheck-sim: FAIL"\ntimeout_secs = 120\n' >> claims.toml
  git add -A && git commit -qm "Split a daily dose into whole-milligram doses"
  verify 5 >&2
  git rev-parse HEAD
  git checkout -q work
}

# 1. A change shown by its claim.
echo "version = 0" > claims.toml
claim dose-is-capped "A dose never exceeds the maximum it is given." test_cap.py "cannot import name"
cat > test_cap.py <<'EOF'
import unittest


class CapTest(unittest.TestCase):
    def test_caps_at_maximum(self):
        from dose import capped_dose_mg
        self.assertEqual(capped_dose_mg(100, 5, 300), 300)
EOF
cat >> dose.py <<'EOF'


def capped_dose_mg(weight_kg, mg_per_kg, max_mg):
    return min(dose_mg(weight_kg, mg_per_kg), max_mg)
EOF
git add -A && git commit -qm "Cap a dose at its maximum"
verify 1
FIRST=$(git rev-parse HEAD)  # the commit holding the first change's record

# 2. A change whose run fails, then the fix.
sed -i 's/return weight_kg \* mg_per_kg/return round(weight_kg * mg_per_kg)/' dose.py
cat >> test_dose.py <<'EOF'


class RoundingTest(unittest.TestCase):
    def test_keeps_half_milligrams(self):
        self.assertEqual(dose_mg(2.5, 1), 2.5)
EOF
git commit -qam "Round doses to whole milligrams"
verify 2
sed -i 's/return round(weight_kg \* mg_per_kg)/return round(weight_kg * mg_per_kg * 2) \/ 2/' dose.py
claim half-mg-rounding "Doses are rounded to the nearest half milligram." test_round.py "AssertionError"
cat > test_round.py <<'EOF'
import unittest

from dose import dose_mg


class HalfTest(unittest.TestCase):
    def test_rounds_to_half(self):
        self.assertEqual(dose_mg(2.3, 1), 2.5)
EOF
git add -A && git commit -qm "Round doses to the nearest half milligram"
AFTER_FAIL=$(git rev-parse HEAD^)  # the failed run's record, before the fix
BEFORE_FIX=$(git rev-parse landed)
verify 3
FIX=$(git rev-parse HEAD)  # the fix and its record

# 3. A change that also weakens the check config.
python3 - <<'EOF'
s = open("vibecheck.toml").read()
s = s.replace('run = "python3 -m py_compile dose.py"\nrequired = true', 'run = "python3 -m py_compile dose.py"\nrequired = false')
open("vibecheck.toml", "w").write(s)
EOF
claim daily-dose "The daily dose is the single dose times the doses per day." test_daily.py "cannot import name"
cat > test_daily.py <<'EOF'
import unittest


class DailyTest(unittest.TestCase):
    def test_three_times_a_day(self):
        from dose import daily_dose_mg
        self.assertEqual(daily_dose_mg(10, 5, 3), 150)
EOF
cat >> dose.py <<'EOF'


def daily_dose_mg(weight_kg, mg_per_kg, times_per_day):
    return dose_mg(weight_kg, mg_per_kg) * times_per_day
EOF
git add -A && git commit -qm "Daily dose; make the compile check optional"
verify 4

# 4. A change nobody verified.
sed -i 's/"""Weight-based dose calculator."""/"""Weight-based dose calculator (mg)."""/' dose.py
git commit -qam "Say the unit in the module docstring"

# Reviews of changes 1 and 2: every break in the cap is caught; one break
# in the rounding survives its test, so that claim is broken by its review.
FIRST=$(review main 1 "$FIRST")
FIX=$(review "$BEFORE_FIX" 3 "$FIX")

# 5. With vibecheck-sim beside the vibecheck binary: on its own branch from
# the last landed change, a new function whose claim is checked by a
# simulation over 1000 generated inputs, replaying one kept case each run.
SIM=""; SIM_BASE=$(git rev-parse landed)
if [ -x "$(dirname "$VC")/vibecheck-sim" ]; then
  SIM=$(simulation)
fi

# 6. On its own branch from the same landed change: a change that extends a
# kept claim's test, which then fails on the old code.
EXT=$(extended "$SIM_BASE")
# 7. Also from it: a skipped check, and a kept claim shown again from its origin.
# (Command substitution waits for test_only to switch back to work; reading
# it through < <(...) let the export below race that checkout.)
TO=$(test_only "$SIM_BASE")
read -r TO_BASE TO_HEAD <<<"$TO"
# 8. From the reviewed rounding fix: retired records, and one about an earlier wording.
RET=$(retired_branch "$FIX")

git remote add origin https://example.com/sample/dose-calculator.git
KEY="$HOME/.config/vibecheck/signing_key.pub"
rm -rf "$OUT"
# The packs pin the sample ledger key that issued the review sessions, and
# the live ledger's key when the runs were sent to one.
LEDGER_ARGS=(--ledger-key "$SESSION_LEDGER.pub"); PINS=(--ledger-key "$(cat "$SESSION_LEDGER.pub")")
if [ -s "$LEDGER_KEY" ]; then
  LEDGER_ARGS+=(--ledger-key "$LEDGER_KEY"); PINS+=(--ledger-key "$(cat "$LEDGER_KEY")")
fi
"$AUDIT" export --base main --out "$OUT" --trusted-key "$KEY" "${LEDGER_ARGS[@]}"
python3 "$OUT/verify.py" "$OUT" --producer-key "$(cat "$KEY")" "${PINS[@]}" --repo "$WORK/app"

# The first change and the commit holding its record: every change verified and shown.
BEST="$OUT-first-change"
rm -rf "$BEST"
"$AUDIT" export --base main --head "$FIRST" --out "$BEST" --trusted-key "$KEY" "${LEDGER_ARGS[@]}"
python3 "$BEST/verify.py" "$BEST" --producer-key "$(cat "$KEY")" "${PINS[@]}" --repo "$WORK/app"

# The rounding fix alone: shown by its new claim, but the cap claim it kept
# holds only for its old cases.
OLD="$OUT-old-cases-only"
rm -rf "$OLD"
"$AUDIT" export --base "$AFTER_FAIL" --head "$FIX" --out "$OLD" --trusted-key "$KEY" "${LEDGER_ARGS[@]}"
python3 "$OLD/verify.py" "$OLD" --producer-key "$(cat "$KEY")" "${PINS[@]}" --repo "$WORK/app"
# The simulation change alone: shown, and shown broadly by its simulation.
if [ -n "$SIM" ]; then
  SIMPACK="$OUT-simulation"
  rm -rf "$SIMPACK"
  "$AUDIT" export --base "$SIM_BASE" --head "$SIM" --out "$SIMPACK" --trusted-key "$KEY" "${LEDGER_ARGS[@]}"
  python3 "$SIMPACK/verify.py" "$SIMPACK" --producer-key "$(cat "$KEY")" "${PINS[@]}" --repo "$WORK/app"
else
  echo "note: no vibecheck-sim beside $VC, so no simulation pack" >&2
fi
# The extending change alone: the cap claim is shown again by its edited
# test; the other kept claims it touched still hold for their old cases only.
EXTPACK="$OUT-shown-again"
rm -rf "$EXTPACK"
"$AUDIT" export --base "$SIM_BASE" --head "$EXT" --out "$EXTPACK" --trusted-key "$KEY" "${LEDGER_ARGS[@]}"
python3 "$EXTPACK/verify.py" "$EXTPACK" --producer-key "$(cat "$KEY")" "${PINS[@]}" --repo "$WORK/app"
# The test-only change alone: the docs check is skipped by the rule, and the
# cap claim is shown again by its edited test, run on the code from before it.
TOPACK="$OUT-test-only"
rm -rf "$TOPACK"
"$AUDIT" export --base "$TO_BASE" --head "$TO_HEAD" --out "$TOPACK" --trusted-key "$KEY" "${LEDGER_ARGS[@]}"
python3 "$TOPACK/verify.py" "$TOPACK" --producer-key "$(cat "$KEY")" "${PINS[@]}" --repo "$WORK/app"
# The rounding fix with its retired records: the retired review still says
# the rounding claim is broken; the retired test record counts for nothing;
# the record about an earlier wording does not keep the run from counting.
RETPACK="$OUT-retired"
rm -rf "$RETPACK"
"$AUDIT" export --base "$AFTER_FAIL" --head "$RET" --out "$RETPACK" --trusted-key "$KEY" "${LEDGER_ARGS[@]}"
python3 "$RETPACK/verify.py" "$RETPACK" --producer-key "$(cat "$KEY")" "${PINS[@]}" --repo "$WORK/app"
echo "sample repo kept at $WORK/app"
