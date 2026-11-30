#!/usr/bin/env python3
"""Regeneration experiment: delete a module, regenerate it from its claims,
and measure whether the claims decide if the new code is acceptable.

    regen.py prepare SUBJECT ROUND OUT [--sentences-only]
        Write a crate for a regenerating agent: the module's public interface
        with every body removed, its claims, and (unless --sentences-only) the
        claims' tests. Nothing else from the original goes in.
    regen.py judge SUBJECT CANDIDATE.rs [--round R] [--inputs N]
        Run every round's claims against a regenerated module, then run it
        beside the original on N generated inputs and list each difference.
        When a round's claims forced a fix to the original, that round keeps
        the fixed original as claims/<round>/reference.rs and new code is
        compared with it instead.
    regen.py record SUBJECT ROUND CONDITION CANDIDATE.rs [--inputs N]
        Judge, and keep the candidate and its judgment under runs/.
    regen.py rejudge [SUBJECT ...] [--inputs N]
        Judge every kept candidate again, such as after adding a round.
    regen.py selftest [SUBJECT ...]
        The original passes every claim and differs from itself nowhere; the
        empty interface fails every claim.
    regen.py report
        Summarize runs/ into results.md.

Needs cargo (the toolchain in the repo's rust-toolchain.toml) and Python 3.11+.
"""

import argparse
import fcntl
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

import mixsubject

ROOT = Path(__file__).resolve().parent
SUBJECTS = ROOT / "subjects"
RUNS = ROOT / "runs"
WORK = Path(os.environ.get("REGEN_WORK", "/tmp/regen-work"))
DEFAULT_INPUTS = 20_000
# Differences in error wording are allowed: no claim fixes the text of an
# error. They are counted and shown, but declared, so they never break. This is
# what a claim's `[claim.compare] declared = [...]` says in contract 3.
DECLARED = {"error_text"}
CATEGORY_WORDS = {
    "error_text": "both reject, with different error text",
    "value": "both accept, with different results",
    "accepts_rejected": "new code accepts input the original rejects",
    "rejects_accepted": "new code rejects input the original accepts",
    "candidate_panics": "new code crashes where the original does not",
    "reference_panics": "original crashes where the new code does not",
    **mixsubject.CATEGORY_WORDS,
}


def subject(name):
    d = SUBJECTS / name
    if not (d / "subject.toml").is_file():
        sys.exit(f"unknown subject {name!r}; have {sorted(p.name for p in SUBJECTS.iterdir())}")
    meta = tomllib.loads((d / "subject.toml").read_text())
    meta["dir"] = d
    meta["name"] = name
    meta["rounds"] = sorted(p.name for p in (d / "claims").iterdir() if p.is_dir())
    meta.setdefault("kind", "rust")
    meta["ext"] = ".ex" if meta["kind"] == "mix" else ".rs"
    return meta


def strip_tests(raw):
    """claims.toml with every [claim.test] table removed: the sentences only."""
    return re.sub(r"\[claim\.test\]\n(?:[a-z_]+ = .*\n)*", "", raw)


def claims_of(meta, rnd):
    return tomllib.loads((meta["dir"] / "claims" / rnd / "claims.toml").read_text())["claim"]


def cargo_toml(deps, bin_target=False):
    lines = ["[package]", 'name = "subject"', 'version = "0.0.0"', 'edition = "2021"', "publish = false", ""]
    if bin_target:
        lines += ["[[bin]]", 'name = "compare"', 'path = "src/main.rs"', ""]
    lines += ["[dependencies]", *deps, "", "# Its own workspace, so the parent repo's never claims it.", "[workspace]", ""]
    lines += ["[profile.release]", "overflow-checks = true", ""]
    return "\n".join(lines)


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def prepare(args):
    meta = subject(args.subject)
    if args.round not in meta["rounds"]:
        sys.exit(f"{args.subject} has rounds {meta['rounds']}")
    out = Path(args.out)
    if out.exists() and any(out.iterdir()):
        sys.exit(f"{out} is not empty")
    claims = claims_of(meta, args.round)
    if meta["kind"] == "mix":
        partition = "_" + re.sub(r"[^a-z0-9]", "_", out.name.lower())
        mixsubject.prepare(meta, args.round, out, args.sentences_only, WORK, strip_tests)
        write(out / "TASK.md", mixsubject.task_text(meta, claims, args.sentences_only, partition))
        print(out)
        return
    write(out / "Cargo.toml", cargo_toml(meta["dependencies"]))
    write(out / "src" / "lib.rs", (meta["dir"] / "interface.rs").read_text())
    raw = (meta["dir"] / "claims" / args.round / "claims.toml").read_text()
    if args.sentences_only:
        raw = strip_tests(raw)
    else:
        write(out / "tests" / "claims.rs", (meta["dir"] / "claims" / args.round / "claims.rs").read_text())
    write(out / "claims.toml", raw)
    listed = "\n".join(f"- `{c['id']}`: {c['says']}" for c in claims)
    tests_line = (
        "Each claim's test is in `tests/claims.rs`; `cargo test` runs them."
        if not args.sentences_only
        else "The claims have tests, but you are not given them; they will be run against your code afterwards."
    )
    write(
        out / "TASK.md",
        f"""# Regenerate this module

`src/lib.rs` is a Rust module whose function bodies were deleted. Write them
so that every claim below holds. Keep every public item exactly as declared
(names, signatures, types, derives, constants); add private items as you like.
Only the crates already in `Cargo.toml` are available. Do not change
`Cargo.toml`, `claims.toml`, or anything under `tests/`.

{tests_line}

## Claims

{listed}
""",
    )
    print(out)


def lock(name):
    WORK.mkdir(parents=True, exist_ok=True)
    f = open(WORK / f"{name}.lock", "w")
    fcntl.flock(f, fcntl.LOCK_EX)
    return f


def run(cmd, cwd, timeout, target):
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_TERM_COLOR="never")
    try:
        p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired as e:
        return None, e.stdout or "", e.stderr or ""


def run_claims(meta, rnd, lib_src):
    """Each claim of one round on this code: passes, fails, or did not compile."""
    crate = WORK / meta["name"] / "tests"
    write(crate / "Cargo.toml", cargo_toml(meta["dependencies"]))
    write(crate / "src" / "lib.rs", lib_src)
    write(crate / "tests" / "claims.rs", (meta["dir"] / "claims" / rnd / "claims.rs").read_text())
    code, out, err = run(
        ["cargo", "test", "--quiet", "--test", "claims", "--", "--test-threads=1", "--format=pretty"],
        crate,
        900,
        WORK / meta["name"] / "target-tests",
    )
    seen = dict(re.findall(r"^test (\S+) \.\.\. (ok|FAILED)", out, re.M))
    result = {}
    for c in claims_of(meta, rnd):
        fn = c["id"].replace("-", "_")
        if code is None:
            result[c["id"]] = "timed_out"
        elif fn in seen:
            result[c["id"]] = "passes" if seen[fn] == "ok" else "fails"
        elif "error[E" in err or "could not compile" in err:
            result[c["id"]] = "does_not_compile"
        else:
            result[c["id"]] = "missing"
    return result


def reference_for(meta, rnd):
    """The code new code is compared with: the original, or the original with
    the fixes a round's claims forced (claims/<round>/reference.rs)."""
    fixed = meta["dir"] / "claims" / rnd / f"reference{meta['ext']}"
    return fixed if fixed.is_file() else meta["dir"] / f"reference{meta['ext']}"


def summarize(meta, rnd, total, lines):
    by_cat = {}
    for d in lines:
        entry = by_cat.setdefault(d["category"], {"count": 0, "first_index": d["index"], "examples": []})
        entry["count"] += 1
        if len(entry["examples"]) < 3:
            entry["examples"].append({k: d[k] for k in ("input", "reference", "candidate")})
    # The body of a contract 3 `comparison` evidence record.
    body = {
        "inputs": total,
        "called": meta["called"],
        "differences": [
            {
                "input_sha256": hashlib.sha256(d["input"].encode()).hexdigest(),
                "category": d["category"],
                "declared": d["category"] in DECLARED,
            }
            for d in lines
        ],
    }
    return {"inputs": total, "reference": str(reference_for(meta, rnd).relative_to(ROOT)), "categories": by_cat,
            "comparison_body": body}


def run_compare(meta, lib_src, n, rnd):
    if meta["kind"] == "mix":
        got = mixsubject.compare(meta, lib_src, n, reference_for(meta, rnd).read_text(), WORK)
        if isinstance(got, dict):
            return got
        return summarize(meta, rnd, *got)
    crate = WORK / meta["name"] / "compare"
    write(crate / "Cargo.toml", cargo_toml(meta["dependencies"], bin_target=True))
    write(crate / "src" / "main.rs", (ROOT / "tool" / "driver.rs").read_text())
    write(crate / "src" / "compare.rs", (meta["dir"] / "compare.rs").read_text())
    write(crate / "src" / "reference.rs", reference_for(meta, rnd).read_text())
    write(crate / "src" / "candidate.rs", lib_src)
    code, out, err = run(
        ["cargo", "run", "--quiet", "--release", "--bin", "compare", "--", str(n)],
        crate,
        1800,
        WORK / meta["name"] / "target-compare",
    )
    if code != 0:
        return {"error": f"comparison did not run (exit {code}): {err[-2000:]}"}
    lines = [json.loads(line) for line in out.splitlines() if line.strip()]
    total = lines.pop()["inputs"]
    return summarize(meta, rnd, total, lines)


def similarity(meta, lib_src):
    """Share of the original's distinctive lines that appear verbatim in the
    candidate: a rough check that the agent did not copy the deleted code."""
    def lines(s):
        return {l.strip() for l in s.splitlines() if len(l.strip()) > 25 and not l.strip().startswith(("//", "#"))}

    ext = meta["ext"]
    ref = lines((meta["dir"] / f"reference{ext}").read_text()) - lines((meta["dir"] / f"interface{ext}").read_text())
    if not ref:
        return 0.0
    return round(len(ref & lines(lib_src)) / len(ref), 3)


def judge_source(meta, lib_src, n, rnd):
    n = n or meta.get("inputs", DEFAULT_INPUTS)
    with lock(meta["name"]):
        if meta["kind"] == "mix":
            claims = {r: mixsubject.run_claims(meta, r, lib_src, WORK, claims_of(meta, r)) for r in meta["rounds"]}
        else:
            claims = {r: run_claims(meta, r, lib_src) for r in meta["rounds"]}
        compare = run_compare(meta, lib_src, n, rnd)
    return {"claims": claims, "compare": compare, "copied_line_share": similarity(meta, lib_src)}


def verdict(j, rnd):
    passes = all(v == "passes" for v in j["claims"][rnd].values())
    cats = j["compare"].get("categories", {})
    undeclared = sum(v["count"] for k, v in cats.items() if k not in DECLARED)
    return passes, undeclared


def print_judgment(j):
    for rnd, res in j["claims"].items():
        bad = [k for k, v in res.items() if v != "passes"]
        print(f"claims {rnd}: {len(res) - len(bad)}/{len(res)} hold" + (f"; not: {', '.join(bad)}" if bad else ""))
    c = j["compare"]
    if "error" in c:
        print(c["error"])
        return
    print(f"compared on {c['inputs']} inputs")
    for cat, v in sorted(c["categories"].items()):
        tag = " (declared)" if cat in DECLARED else ""
        print(f"  {v['count']:>6}  {CATEGORY_WORDS[cat]}{tag}; first at input {v['first_index']}")
        ex = {k: " ".join(x.split()) for k, x in v["examples"][0].items()}
        print(f"          e.g. {ex['input'][:120]!r}\n          original: {ex['reference'][:160]}\n          new:      {ex['candidate'][:160]}")
    print(f"copied line share: {j['copied_line_share']}")


def judge(args):
    meta = subject(args.subject)
    rnd = args.round or meta["rounds"][-1]
    j = judge_source(meta, Path(args.candidate).read_text(), args.inputs, rnd)
    print(json.dumps(j, indent=1) if args.json else "", end="")
    if not args.json:
        print_judgment(j)


def record(args):
    meta = subject(args.subject)
    if args.round not in meta["rounds"]:
        sys.exit(f"{args.subject} has rounds {meta['rounds']}")
    src = Path(args.candidate).read_text()
    group = RUNS / meta["name"] / f"{args.round}-{args.condition}"
    group.mkdir(parents=True, exist_ok=True)
    k = 1 + max([int(p.name) for p in group.iterdir() if p.name.isdigit()], default=0)
    d = group / str(k)
    d.mkdir()
    (d / f"candidate{meta['ext']}").write_text(src)
    j = judge_source(meta, src, args.inputs, args.round)
    j.update(subject=meta["name"], round=args.round, condition=args.condition, attempt=k)
    body = j["compare"].pop("comparison_body", None)
    (d / "judgment.json").write_text(json.dumps(j, indent=1, sort_keys=True) + "\n")
    if body is not None:
        (d / "comparison.json").write_text(json.dumps(body, sort_keys=True, separators=(",", ":")) + "\n")
    print(d.relative_to(ROOT))
    print_judgment(j)


def rejudge(args):
    """Judge every kept candidate again, such as after adding a round of claims."""
    for jf in sorted(RUNS.glob("*/*/*/judgment.json")):
        if args.subjects and jf.parts[-4] not in args.subjects:
            continue
        old = json.loads(jf.read_text())
        meta = subject(old["subject"])
        j = judge_source(meta, (jf.parent / f"candidate{meta['ext']}").read_text(), args.inputs, old["round"])
        j.update({k: old[k] for k in ("subject", "round", "condition", "attempt")})
        body = j["compare"].pop("comparison_body", None)
        jf.write_text(json.dumps(j, indent=1, sort_keys=True) + "\n")
        if body is not None:
            (jf.parent / "comparison.json").write_text(json.dumps(body, sort_keys=True, separators=(",", ":")) + "\n")
        print(jf.parent.relative_to(ROOT))
        print_judgment(j)


def selftest(args):
    ok = True
    for name in args.subjects or sorted(p.name for p in SUBJECTS.iterdir()):
        meta = subject(name)
        for rnd in meta["rounds"]:
            ref = judge_source(meta, reference_for(meta, rnd).read_text(), args.inputs, rnd)
            empty = judge_source(meta, (meta["dir"] / f"interface{meta['ext']}").read_text(), 500, rnd)
            passes, undeclared = verdict(ref, rnd)
            cats = ref["compare"].get("categories", {"error": 1})
            fails = [k for k, v in empty["claims"][rnd].items() if v == "passes"]
            good = passes and not cats and not fails
            ok &= good
            print(f"{'ok  ' if good else 'FAIL'} {name} {rnd}: original holds every claim={passes}, "
                  f"differs from itself={bool(cats)}, claims the empty module passes={fails}")
    sys.exit(0 if ok else 1)


def report(args):
    rows = []
    for jf in sorted(RUNS.glob("*/*/*/judgment.json")):
        rows.append(json.loads(jf.read_text()))
    groups = {}
    for j in rows:
        groups.setdefault((j["subject"], j["round"], j["condition"]), []).append(j)
    out = [
        "# Regeneration results",
        "",
        "Generated by `regen.py report` from `runs/`. Each row is one group of",
        "regenerations from the same claims. \"Accepted\" means every claim of the",
        "round it was regenerated from holds. \"Different\" means it behaved",
        "differently from the original on at least one generated input, beyond",
        "error wording.",
        "",
        "| Module | Claims | Given | Tries | Accepted | Accepted but different | Different on later claims too |",
        "| --- | --- | --- | --- | --- | --- | --- |",
    ]
    for (s, rnd, cond), js in sorted(groups.items()):
        rounds = sorted(js[0]["claims"])
        later = [r for r in rounds if r > rnd]
        acc = [j for j in js if verdict(j, rnd)[0]]
        diff = [j for j in acc if verdict(j, rnd)[1] > 0]
        caught = ""
        if later:
            last = later[-1]
            caught_n = sum(1 for j in diff if not verdict(j, last)[0])
            caught = f"{caught_n} of {len(diff)} rejected by {last}'s claims"
        given = {"sentences": "sentences only", "wrong-test": "sentences + a wrong test"}.get(cond, "sentences + tests")
        out.append(f"| {s} | {rnd} | {given} | {len(js)} | {len(acc)} | {len(diff)} | {caught} |")
    out += ["", "## Every try", ""]
    out += ["| Try | Claims held (own round) | Claims held (each round) | Differences by kind | First difference at input | Copied lines |",
            "| --- | --- | --- | --- | --- | --- |"]
    for j in sorted(rows, key=lambda j: (j["subject"], j["round"], j["condition"], j["attempt"])):
        own = j["claims"][j["round"]]
        each = ", ".join(
            f"{r}: {sum(v == 'passes' for v in res.values())}/{len(res)}" for r, res in sorted(j["claims"].items())
        )
        cats = j["compare"].get("categories", {})
        kinds = ", ".join(f"{k} {v['count']}" for k, v in sorted(cats.items())) or "none"
        first = min([v["first_index"] for k, v in cats.items() if k not in DECLARED], default="")
        out.append(
            f"| {j['subject']}/{j['round']}-{j['condition']}/{j['attempt']} | "
            f"{sum(v == 'passes' for v in own.values())}/{len(own)} | {each} | {kinds} | {first} | {j['copied_line_share']} |"
        )
    (ROOT / "results.md").write_text("\n".join(out) + "\n")
    print("\n".join(out))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("prepare")
    p.add_argument("subject")
    p.add_argument("round")
    p.add_argument("out")
    p.add_argument("--sentences-only", action="store_true")
    p.set_defaults(f=prepare)
    p = sub.add_parser("judge")
    p.add_argument("subject")
    p.add_argument("candidate")
    p.add_argument("--inputs", type=int, default=None)
    p.add_argument("--round", help="compare with this round's reference (default: the latest)")
    p.add_argument("--json", action="store_true")
    p.set_defaults(f=judge)
    p = sub.add_parser("record")
    p.add_argument("subject")
    p.add_argument("round")
    p.add_argument("condition", choices=["full", "sentences", "wrong-test"])
    p.add_argument("candidate")
    p.add_argument("--inputs", type=int, default=None)
    p.set_defaults(f=record)
    p = sub.add_parser("rejudge")
    p.add_argument("subjects", nargs="*")
    p.add_argument("--inputs", type=int, default=None)
    p.set_defaults(f=rejudge)
    p = sub.add_parser("selftest")
    p.add_argument("subjects", nargs="*")
    p.add_argument("--inputs", type=int, default=None)
    p.set_defaults(f=selftest)
    p = sub.add_parser("report")
    p.set_defaults(f=report)
    args = ap.parse_args()
    args.f(args)


if __name__ == "__main__":
    main()
