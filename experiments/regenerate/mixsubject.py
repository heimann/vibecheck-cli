"""Subjects that are a module of an Elixir app in this repo (kind = "mix" in
subject.toml), such as Payments.Refunds in examples/payments.

The app is taken from git at the subject's source_commit, so later changes
to the app don't move the experiment. Claims run with the claim's own `run`
command inside a copy of the app; the comparison runs the subject's
compare_test.exs once with the original module and once with the new one and
compares their output line by line.

Needs Elixir, and Postgres on localhost with user and password `postgres`.
Each run gets its own database through MIX_TEST_PARTITION, so runs never
share one.
"""

import hashlib
import json
import os
import shutil
import subprocess
import tarfile
import io
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]

CATEGORY_WORDS = {
    "error_reason": "both refuse, for different reasons",
    "side_effects": "same results, different rows left behind",
}


def _run(cmd, cwd, env=None, timeout=900):
    full = dict(os.environ, MIX_ENV="test", **(env or {}))
    try:
        p = subprocess.run(cmd, cwd=cwd, env=full, capture_output=True, text=True, timeout=timeout, shell=isinstance(cmd, str))
        return p.returncode, p.stdout + p.stderr
    except subprocess.TimeoutExpired:
        return None, "timed out"


def base_app(meta, work):
    """The app at source_commit with its dependencies fetched and compiled,
    built once and copied from then on."""
    base = work / meta["name"] / f"base-{meta['source_commit'][:12]}"
    if (base / ".ready").is_file():
        return base
    if base.exists():
        shutil.rmtree(base)
    base.mkdir(parents=True)
    archive = subprocess.run(
        ["git", "-C", str(REPO), "archive", meta["source_commit"], meta["app"]],
        capture_output=True, check=True,
    ).stdout
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        tar.extractall(base / "tree", filter="data")
    app = base / "app"
    (base / "tree" / meta["app"]).rename(app)
    shutil.rmtree(base / "tree")
    for cmd in (["mix", "deps.get"], ["mix", "compile"]):
        code, out = _run(cmd, app)
        if code != 0:
            raise SystemExit(f"{' '.join(cmd)} failed in {app}:\n{out[-3000:]}")
    (base / ".ready").write_text("")
    return base


def copy_app(meta, work, dest, withhold=()):
    """A fresh copy of the base app at dest, leaving out `withhold` paths."""
    src = base_app(meta, work) / "app"
    if dest.exists():
        for child in dest.iterdir():
            if child.name in ("_build", "deps"):
                continue
            shutil.rmtree(child) if child.is_dir() else child.unlink()
    dest.mkdir(parents=True, exist_ok=True)
    skip = {Path(w) for w in withhold}
    for path in src.rglob("*"):
        rel = path.relative_to(src)
        if rel.parts[0] in ("_build", "deps") or any(rel == s or s in rel.parents for s in skip):
            continue
        target = dest / rel
        if path.is_dir():
            target.mkdir(parents=True, exist_ok=True)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, target)
    for d in ("deps", "_build"):
        if not (dest / d).exists():
            shutil.copytree(src / d, dest / d, symlinks=True)
    return dest


def round_files(meta, rnd):
    return meta["dir"] / "claims" / rnd / "files"


def prepare(meta, rnd, out, sentences_only, work, strip_tests):
    copy_app(meta, work, out, meta.get("withhold", []))
    # Keep the dependencies' builds but not the app's own: its compiled
    # modules include the original being regenerated.
    for app_build in (out / "_build").glob("*/lib/payments"):
        shutil.rmtree(app_build)
    (out / meta["module"]).write_text((meta["dir"] / "interface.ex").read_text())
    raw = (meta["dir"] / "claims" / rnd / "claims.toml").read_text()
    if sentences_only:
        raw = strip_tests(raw)
    else:
        files = round_files(meta, rnd)
        for f in files.rglob("*"):
            if f.is_file():
                target = out / f.relative_to(files)
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(f, target)
    (out / "claims.toml").write_text(raw)
    return raw


def task_text(meta, claims, sentences_only, partition):
    listed = "\n".join(f"- `{c['id']}`: {' '.join(c['says'].split())}" for c in claims)
    if sentences_only:
        tests = ("The claims have tests, but you are not given them; they will be run against "
                 "your code afterwards. You may add your own tests under `test/`.")
    else:
        runs = "\n".join(f"    {c['test']['run']}" for c in claims if "test" in c)
        tests = f"Each claim's test is listed in `claims.toml`. Run them with:\n\n{runs}"
    return f"""# Regenerate this module

`{meta['module']}` in this Phoenix app has had its function bodies deleted.
Write them so that every claim below holds. Keep the module name and its
public functions (`create/2` and `list/1`) and what they return as the
module's docs say. Add private functions as you like. Do not change any other
file under `lib/`, `config/`, `priv/`, `mix.exs`, or `claims.toml`.

The app needs Postgres on localhost (user and password `postgres`). `mix test`
drops and recreates its database each run, so always set
`MIX_TEST_PARTITION={partition}` when you run it; that gives you a database no
one else uses.

{tests}

## Claims

{listed}
"""


def run_claims(meta, rnd, src, work, claims):
    app = copy_app(meta, work, work / meta["name"] / "judge")
    (app / meta["module"]).write_text(src)
    files = round_files(meta, rnd)
    for f in files.rglob("*"):
        if f.is_file():
            target = app / f.relative_to(files)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(f, target)
    result = {}
    for c in claims:
        t = c.get("test")
        if not t:
            result[c["id"]] = "missing"
            continue
        code, out = _run(t["run"], app, {"MIX_TEST_PARTITION": "_regen_judge"}, t.get("timeout_secs", 900))
        if code is None:
            result[c["id"]] = "timed_out"
        elif code == 0:
            result[c["id"]] = "passes"
        elif "== Compilation error" in out or "CompileError" in out:
            result[c["id"]] = "does_not_compile"
        else:
            result[c["id"]] = "fails"
    return result


def _compare_run(meta, src, n, work, label):
    app = copy_app(meta, work, work / meta["name"] / "judge")
    (app / meta["module"]).write_text(src)
    test = app / "test" / "regen" / "compare_test.exs"
    test.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(meta["dir"] / "compare_test.exs", test)
    out = work / meta["name"] / f"compare-{label}.jsonl"
    out.unlink(missing_ok=True)
    code, log = _run(
        ["mix", "test", "test/regen/compare_test.exs"], app,
        {"MIX_TEST_PARTITION": "_regen_judge", "REGEN_N": str(n), "REGEN_OUT": str(out)}, 1800,
    )
    if code != 0 or not out.is_file():
        return None, log
    return [json.loads(line) for line in out.read_text().splitlines()], log


def _reference_lines(meta, ref_src, n, work):
    """The original's output, cached by what produced it."""
    key = hashlib.sha256(
        (ref_src + (meta["dir"] / "compare_test.exs").read_text() + str(n) + meta["source_commit"]).encode()
    ).hexdigest()[:16]
    cache = work / meta["name"] / f"reference-{key}.json"
    if cache.is_file():
        return json.loads(cache.read_text()), ""
    lines, log = _compare_run(meta, ref_src, n, work, "reference")
    if lines is not None:
        cache.write_text(json.dumps(lines))
    return lines, log


def _category(r, c):
    """The first call where the two differ decides the category."""
    for rc, cc in zip(r["calls"], c["calls"]):
        if rc == cc:
            continue
        rk, ck = rc[1], cc[1]
        if rk == "raise" and ck == "raise":
            continue
        if ck == "raise":
            return "candidate_panics"
        if rk == "raise":
            return "reference_panics"
        if rk == "error" and ck == "error":
            return "error_reason"
        if rk == "error":
            return "accepts_rejected"
        if ck == "error":
            return "rejects_accepted"
        return "value"
    return None if r["after"] == c["after"] else "side_effects"


def compare(meta, src, n, ref_src, work):
    ref, log = _reference_lines(meta, ref_src, n, work)
    if ref is None:
        return {"error": f"comparison did not run with the original:\n{log[-2000:]}"}
    new, log = _compare_run(meta, src, n, work, "candidate")
    if new is None:
        return {"error": f"comparison did not run with the new code:\n{log[-2000:]}"}
    total = ref.pop()["inputs"]
    new.pop()
    diffs = []
    for r, c in zip(ref, new):
        cat = _category(r["result"], c["result"])
        if cat:
            diffs.append({
                "index": r["index"], "category": cat, "input": r["input"],
                "reference": json.dumps(r["result"]), "candidate": json.dumps(c["result"]),
            })
    return total, diffs


def claims_of(meta, rnd):
    return tomllib.loads((meta["dir"] / "claims" / rnd / "claims.toml").read_text())["claim"]
