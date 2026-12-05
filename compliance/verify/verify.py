#!/usr/bin/env python3
"""Checks a vibecheck audit pack offline, using only the Python standard library.

    python3 verify.py <pack> [--exporter-key B64] [--producer-key B64]... [--repo DIR]

It does not trust anything the pack says about itself. It re-checks every
signature and hash, recomputes every pass or fail from the recorded exit
codes, recomputes each commit's status and every control result, and fails
if the pack claims more than it can confirm. Exit 0 means every check held.

Ed25519 is the RFC 8032 reference algorithm, checked against an RFC test
vector at start-up. It also rejects small-order keys and points, like the
strict check vibecheck uses.
"""

import argparse
import base64
import hashlib
import json
import os
import re
import subprocess
import sys

# ---------------------------------------------------------------- ed25519 (RFC 8032)

P = 2**255 - 19
Q = 2**252 + 27742317777372353535851937790883648493


def _inv(x):
    return pow(x, P - 2, P)


D = -121665 * _inv(121666) % P
SQRT_M1 = pow(2, (P - 1) // 4, P)
IDENTITY = (0, 1, 1, 0)


def _add(a, b):
    x = (a[1] - a[0]) * (b[1] - b[0]) % P
    y = (a[1] + a[0]) * (b[1] + b[0]) % P
    c = 2 * a[3] * b[3] * D % P
    d = 2 * a[2] * b[2] % P
    e, f, g, h = y - x, d - c, d + c, y + x
    return (e * f % P, g * h % P, f * g % P, e * h % P)


def _mul(s, pt):
    acc = IDENTITY
    while s > 0:
        if s & 1:
            acc = _add(acc, pt)
        pt = _add(pt, pt)
        s >>= 1
    return acc


def _equal(a, b):
    return (a[0] * b[2] - b[0] * a[2]) % P == 0 and (a[1] * b[2] - b[1] * a[2]) % P == 0


def _recover_x(y, sign):
    if y >= P:
        return None
    x2 = (y * y - 1) * _inv(D * y * y + 1) % P
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (P + 3) // 8, P)
    if (x * x - x2) % P != 0:
        x = x * SQRT_M1 % P
    if (x * x - x2) % P != 0:
        return None
    if (x & 1) != sign:
        x = P - x
    return x


_GY = 4 * _inv(5) % P
_GX = _recover_x(_GY, 0)
G = (_GX, _GY, 1, _GX * _GY % P)


def _decompress(s):
    if len(s) != 32:
        return None
    y = int.from_bytes(s, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x = _recover_x(y, sign)
    if x is None:
        return None
    pt = (x, y, 1, x * y % P)
    if _equal(_mul(8, pt), IDENTITY):
        return None  # small order: rejected, as verify_strict does
    return pt


def ed25519_verify(public, message, signature):
    if len(public) != 32 or len(signature) != 64:
        return False
    a = _decompress(public)
    r = _decompress(signature[:32])
    if a is None or r is None:
        return False
    s = int.from_bytes(signature[32:], "little")
    if s >= Q:
        return False
    h = int.from_bytes(hashlib.sha512(signature[:32] + public + message).digest(), "little") % Q
    return _equal(_mul(s, G), _add(r, _mul(h, a)))


def _self_test():
    pub = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    sig = bytes.fromhex(
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    )
    bad = sig[:63] + bytes([sig[63] ^ 1])
    if not ed25519_verify(pub, b"", sig) or ed25519_verify(pub, b"", bad) or ed25519_verify(pub, b"x", sig):
        sys.exit("verify.py: ed25519 self-test failed; this Python cannot be trusted to check signatures")


# ---------------------------------------------------------------- helpers

PAYLOAD_TYPE = "application/vnd.in-toto+json"
STATEMENT_TYPE = "https://in-toto.io/Statement/v1"
MANIFEST, MANIFEST_DSSE, EXPORTER_KEY = "manifest.json", "manifest.dsse.json", "exporter.pub"


class Failure(Exception):
    pass


def sha256(b):
    return hashlib.sha256(b).hexdigest()


def canonical(value):
    """vibecheck's canonical JSON: keys sorted, no whitespace, integers only."""
    stack = [value]
    while stack:
        v = stack.pop()
        if isinstance(v, float):
            raise Failure("JSON holds a non-integer number")
        if isinstance(v, dict):
            stack.extend(v.values())
        elif isinstance(v, list):
            stack.extend(v)
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def load_canonical(data, what):
    try:
        value = json.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, ValueError) as e:
        raise Failure(f"{what} is not JSON: {e}")
    if canonical(value) + b"\n" != data:
        raise Failure(f"{what} is not in canonical form, so it was edited")
    return value


def b64(s):
    try:
        return base64.b64decode(s, validate=True)
    except (ValueError, TypeError):
        try:
            return base64.urlsafe_b64decode(s)
        except (ValueError, TypeError):
            raise Failure("bad base64")


def pae(payload_type, payload):
    t = payload_type.encode()
    return b"DSSEv1 %d %s %d %s" % (len(t), t, len(payload), payload)


def open_envelope(env, public, what):
    if set(env) != {"payload", "payloadType", "signatures"} or env["payloadType"] != PAYLOAD_TYPE:
        raise Failure(f"{what} is not a DSSE envelope of an in-toto statement")
    payload = b64(env["payload"])
    sigs = env["signatures"]
    if not isinstance(sigs, list) or not any(ed25519_verify(public, pae(PAYLOAD_TYPE, payload), b64(s.get("sig", ""))) for s in sigs):
        raise Failure(f"{what}: no signature by the exporter key")
    statement = json.loads(payload)
    if statement.get("_type") != STATEMENT_TYPE:
        raise Failure(f"{what}: not an in-toto v1 statement")
    return payload, statement


# ---------------------------------------------------------------- the vibecheck record rules

STEP_KEYS = {"id", "kind", "command", "required", "exit_code", "signal", "timed_out",
             "log_limit_exceeded", "duration_ms", "log_path", "log_sha256"}
BUNDLE_KEYS = {"schema", "subject", "change", "environment", "agent", "setup", "checks",
               "result", "started_at", "finished_at", "signature"}
CLAIMS_KEYS = {"set_up", "file_sha256", "base_file_sha256", "reason", "base_setup", "base_unchanged",
               "new", "kept", "removed", "evidence"}
NEW_KEYS = {"id", "says", "claim_sha256", "deps_sha256", "files", "fails_with", "before", "matched_line", "after"}
KEPT_KEYS = {"id", "says", "claim_sha256", "deps_sha256", "added", "changes", "after"}
KEPT_OPTIONAL = {"old_test", "touched_count", "touched", "rerun"}
KEPT_RERUN_KEYS = {"fails_with", "before", "matched_line"}
ORIGIN_KEYS = {"commit", "setup", "unchanged"}
SKIPPED_KEYS = {"id", "kind", "command", "required", "when_changed"}
UNTESTED_KEYS = {"id", "says", "claim_sha256", "changes"}


def keys_ok(obj, required, optional=frozenset()):
    """Exactly the required keys, plus any of the optional ones (written only when set)."""
    return isinstance(obj, dict) and required <= set(obj) <= required | set(optional)


def kept_holds(k):
    """crates/vibecheck-core bundle::holds: its test passes, and so does the base's version if the change edited it."""
    return succeeded(k["after"]) and (k.get("old_test") is None or succeeded(k["old_test"]))


def shown_again(c, k):
    """bundle::KeptRecord::shown_again: the change edited the kept claim's test, and the new test failed on the
    old code the way a new claim's test must, while both its tests pass now."""
    r = k.get("rerun")
    if not kept_holds(k) or r is None:
        return False
    # Run on the claim's origin (the code from before its behavior) when the change edited only the test.
    o = r.get("origin")
    old = c if o is None else {"base_unchanged": o["unchanged"], "base_setup": o["setup"]}
    return failed_on_base(old, r["before"], r["fails_with"], r["matched_line"])


def old_cases_only(c):
    """Kept claims that pass only for the cases their test already had: the change touched code they depend on,
    and did not show them again with an edited test that fails on the old code."""
    return [k["id"] for k in c["kept"]
            if kept_holds(k) and k.get("touched_count", 0) > 0 and not shown_again(c, k)]


def succeeded(step):
    return (step["exit_code"] == 0 and step["signal"] is None
            and not step["timed_out"] and not step["log_limit_exceeded"])


def failed_on_base(c, b, fails_with, matched_line):
    return (c["base_unchanged"] and all(succeeded(s) for s in c["base_setup"])
            and isinstance(b["exit_code"], int) and b["exit_code"] != 0 and b["signal"] is None
            and not b["timed_out"] and not b["log_limit_exceeded"]
            and bool(fails_with) and matched_line is not None and fails_with in matched_line)


def failed_before(c, n):
    return failed_on_base(c, n["before"], n["fails_with"], n["matched_line"])


def base_runs(c):
    """Every test run on the old code, with the claim id, its run, and the line it quotes: new claims, then reruns."""
    runs = [(n["id"], n["before"], n["matched_line"]) for n in c["new"]]
    return runs + [(k["id"], k["rerun"]["before"], k["rerun"]["matched_line"]) for k in c["kept"] if k.get("rerun")]


def claims_evidence(checks_pass, c):
    """The proved rule in crates/vibecheck-result (compute_outcome), restated."""
    new, kept = c["new"], c["kept"]
    if not checks_pass or not all(succeeded(n["after"]) for n in new) or not all(kept_holds(k) for k in kept):
        return None
    if not c["set_up"]:
        return "not_set_up" if not new and not kept else None
    # A kept claim shown again counts as one more new claim that failed on the old code (bundle::compute_verdict).
    if new or any(shown_again(c, k) for k in kept):
        return "shown" if all(failed_before(c, n) for n in new) else None
    return "not_shown" if c["reason"] is not None else None


def all_steps(b):
    steps = b["setup"] + b["checks"]
    c = b.get("claims")
    if c:
        steps += c["base_setup"] + [n["before"] for n in c["new"]] + [n["after"] for n in c["new"]]
        steps += [k["after"] for k in c["kept"]] + [k["old_test"] for k in c["kept"] if k.get("old_test")]
        steps += [k["rerun"]["before"] for k in c["kept"] if k.get("rerun")]
        steps += [s for k in c["kept"] if k.get("rerun") and k["rerun"].get("origin") for s in k["rerun"]["origin"]["setup"]]
    return steps


def computed_result(b):
    steps = b["setup"] + b["checks"]
    required = [s for s in steps if s["required"]]
    checks_pass = bool(b["environment"]["clean_worktree"] and required
                       and all(s["exit_code"] == 0 and not s["timed_out"] and not s["log_limit_exceeded"]
                               for s in required))
    if "claims" not in b:
        return ("pass" if checks_pass else "fail"), None
    evidence = claims_evidence(checks_pass, b["claims"])
    return ("pass" if evidence else "fail"), evidence


def name_matches(pattern, name):
    """crates/vibecheck-core claims.rs name_matches: `*` and `?` within one path name."""
    reach = [[False] * (len(name) + 1) for _ in range(len(pattern) + 1)]
    reach[0][0] = True
    for i, c in enumerate(pattern):
        for j in range(len(name) + 1):
            if not reach[i][j]:
                continue
            if c == "*":
                for t in range(j, len(name) + 1):
                    reach[i + 1][t] = True
            elif j < len(name) and (c == "?" or name[j] == c):
                reach[i + 1][j + 1] = True
    return reach[len(pattern)][len(name)]


def path_matches(pattern, path):
    """claims.rs path_matches: a plain path matches itself and what is under it; `**` spans directories."""
    if "*" not in pattern and "?" not in pattern:
        return path == pattern or path.startswith(pattern + "/")
    ps, ss = pattern.split("/"), path.split("/")
    reach = [[False] * (len(ss) + 1) for _ in range(len(ps) + 1)]
    reach[0][0] = True
    for i, p in enumerate(ps):
        for j in range(len(ss) + 1):
            if not reach[i][j]:
                continue
            if p == "**":
                for t in range(j, len(ss) + 1):
                    reach[i + 1][t] = True
            elif j < len(ss) and name_matches(p, ss[j]):
                reach[i + 1][j + 1] = True
    return reach[len(ps)][len(ss)]


def plain_glob(f):
    """claims.rs is_plain_path(f, glob = true)."""
    segments = f.split("/")
    return (bool(f) and len(f) <= 4096 and all(x not in ("", ".", "..") for x in segments)
            and all(" " < ch < "\x7f" and ch not in "\\[]" for ch in f)
            and not f.startswith(":") and segments[0] not in (".git", ".vibecheck"))


def check_skipped(b):
    """validate.rs check_skipped: a skip counts for nothing, and is by the rule only when vibecheck.toml did not
    change and no changed path matches the check's patterns; anything else could hide a check that should have run."""
    skipped = b.get("skipped", [])
    if "skipped" in b and not skipped:
        raise Failure("an empty skipped list is written only by leaving it out")
    if skipped and b["change"]["config_changed"]:
        raise Failure("checks were skipped although vibecheck.toml changed")
    seen = {c["id"] for c in b["checks"]}
    for s in skipped:
        if not keys_ok(s, SKIPPED_KEYS) or not isinstance(s["when_changed"], list):
            raise Failure("a skipped check has unknown or missing fields")
        if s["id"] in seen:
            raise Failure(f"check id {s['id']} appears twice")
        seen.add(s["id"])
        w = s["when_changed"]
        if not w or len(w) > 64 or any(not isinstance(x, str) or x == "**" or not plain_glob(x) for x in w):
            raise Failure(f"{s['id']}: skipped with invalid when_changed")
        if any(path_matches(x, p) for p in b["change"]["paths"] for x in w):
            raise Failure(f"{s['id']}: skipped although a changed path matches its when_changed")


def check_bundle(directory, data, producer_keys):
    """Returns the bundle if it counts, or raises Failure with why not."""
    b = load_canonical(data, "attestation.json")
    if b.get("schema") == "vibecheck/attestation/v0":
        if set(b) - {"session", "skipped"} != BUNDLE_KEYS:
            raise Failure("not a vibecheck/attestation/v0 bundle with exactly the known fields")
    elif b.get("schema") == "vibecheck/attestation/v1":
        c = b.get("claims")
        if set(b) - {"session", "skipped"} != BUNDLE_KEYS | {"claims"} or not keys_ok(c, CLAIMS_KEYS, {"untested"}):
            raise Failure("not a vibecheck/attestation/v1 bundle with exactly the known fields")
        if (any(set(n) != NEW_KEYS for n in c["new"]) or not all(keys_ok(k, KEPT_KEYS, KEPT_OPTIONAL) for k in c["kept"])
                or not all(keys_ok(u, UNTESTED_KEYS) for u in c.get("untested", []))):
            raise Failure("a claim record has unknown or missing fields")
        for k in c["kept"]:
            n, listed = k.get("touched_count", 0), k.get("touched", [])
            if (not isinstance(n, int) or n < 0 or len(listed) > 20 or len(listed) > n
                    or (len(listed) < 20 and len(listed) != n)):
                raise Failure(f"claim {k['id']}: touched files and their count disagree")
            r = k.get("rerun")
            if r is not None:
                if not keys_ok(r, KEPT_RERUN_KEYS, {"origin"}) or not isinstance(r["fails_with"], str) or not r["fails_with"]:
                    raise Failure(f"claim {k['id']}: its run on the old code has unknown or missing fields")
                if k.get("old_test") is None:
                    raise Failure(f"claim {k['id']}: a run on the old code without an edited test")
                # crates/vibecheck-core validate.rs: on the base when the change touched the claim's code,
                # on its origin when it did not.
                o = r.get("origin")
                if o is None and n == 0:
                    raise Failure(f"claim {k['id']}: a base run of a test whose code the change did not touch")
                if o is not None:
                    if n > 0:
                        raise Failure(f"claim {k['id']}: an origin run although the change touched the claim's code")
                    if (not keys_ok(o, ORIGIN_KEYS) or not isinstance(o["unchanged"], bool)
                            or not isinstance(o["commit"], str) or len(o["commit"]) not in (40, 64)
                            or any(ch not in "0123456789abcdef" for ch in o["commit"])):
                        raise Failure(f"claim {k['id']}: its origin run is malformed")
                    for i, step in enumerate(o["setup"]):
                        if step.get("log_path") != f"logs/origin/{o['commit']}/setup/{i + 1}.log":
                            raise Failure(f"claim {k['id']}: origin setup step {i + 1} has the wrong log path")
                    if r["before"].get("log_path") != f"logs/claims/origin/{k['id']}.log":
                        raise Failure(f"claim {k['id']}: its origin run has the wrong log path")
        if (not c["new"] and not any(k.get("rerun") and k["rerun"].get("origin") is None for k in c["kept"])
                and c["base_setup"]):
            raise Failure("base setup recorded with no claim run on the base")
    else:
        raise Failure(f"unknown schema {b.get('schema')!r}")
    sig = b["signature"]
    if set(sig) != {"alg", "key_id", "public_key", "sig"} or sig["alg"] != "ed25519":
        raise Failure("unknown signature form")
    public = b64(sig["public_key"])
    if sha256(public) != sig["key_id"]:
        raise Failure("key_id is not the SHA-256 of the public key")
    if producer_keys is not None and sig["key_id"] not in producer_keys:
        raise Failure(f"signed by key {sig['key_id'][:12]}, which you did not list with --producer-key")
    unsigned = {k: v for k, v in b.items() if k != "signature"}
    if not ed25519_verify(public, canonical(unsigned), b64(sig["sig"])):
        raise Failure("producer signature does not match the record")
    check_session_block(b, sig["key_id"])
    check_skipped(b)
    steps = all_steps(b)
    if not b["checks"] or any(set(s) != STEP_KEYS for s in steps):
        raise Failure("steps are missing or have unknown fields")
    result, evidence = computed_result(b)
    if result != b["result"]:
        raise Failure(f"record says {b['result']} but its steps give {result}")
    if "claims" in b and b["claims"]["evidence"] != evidence:
        raise Failure(f"record says the change is {b['claims']['evidence']} but its runs give {evidence}")
    if b["environment"]["dirty"] or not b["environment"]["clean_worktree"]:
        raise Failure("the run was not clean, so it attests nothing")
    for s in steps:
        path = s["log_path"]
        if not path.startswith("logs/") or ".." in path.split("/"):
            raise Failure(f"log path {path!r} is outside logs/")
        try:
            with open(os.path.join(directory, path), "rb") as f:
                log = f.read()
        except OSError:
            raise Failure(f"log {path} is missing")
        if sha256(log) != s["log_sha256"]:
            raise Failure(f"log {path} does not match its hash")
    for cid, before, line in base_runs(b["claims"]) if b.get("claims") else []:
        if line is None:
            continue
        with open(os.path.join(directory, before["log_path"]), "rb") as f:
            lines = f.read().decode("utf-8", errors="replace").split("\n")
        if "\n" in line or not any(line in l for l in lines):
            raise Failure(f"claim {cid}: the failure line it quotes is not in its old-code log")
    return b


# ---------------------------------------------------------------- ledger receipts (vibecheck/receipt/v0)

WORDS = {"canonical_form", "producer_signature", "outcome_recomputed", "logs_hashed",
         "tree_matches", "claim_matches_repo", "re_ran"}


# evidence.rs NP_GUIDE and check_guide, with limits.rs's bounds. The guide is the reviewer's words: checked
# for shape, never read by any outcome.
NP_GUIDE = "that the guide reads the change rightly: it is the reviewer's own words, and no outcome counts it"


def review_guide(g):
    def text(s, most):
        return isinstance(s, str) and s.strip() != "" and len(s) <= most

    def line(n):
        return type(n) is int and 1 <= n <= 4 * 1024 * 1024

    exact(g, {"summary", "stops"}, "review guide")
    if not text(g["summary"], 400):
        raise Failure("review guide summary must be 1 to 400 characters")
    if not isinstance(g["stops"], list) or not 1 <= len(g["stops"]) <= 8:
        raise Failure("review guide must have 1 to 8 stops")
    for st in g["stops"]:
        exact(st, {"path", "start_line", "end_line", "title", "why", "claims"}, "review guide stop")
        p = st["path"]
        if not isinstance(p, str) or not p or len(p.encode()) > 4096 or p.startswith("/") \
                or any(seg in ("", ".", "..") for seg in p.split("/")):
            raise Failure(f"review guide stop path {p!r} is not a repo path")
        if not line(st["start_line"]) or not line(st["end_line"]) or st["start_line"] > st["end_line"]:
            raise Failure(f"review guide stop in {p} needs lines 1 to 4194304 with start_line <= end_line")
        if not text(st["title"], 80) or not text(st["why"], 600):
            raise Failure(f"review guide stop in {p} needs a title of 1 to 80 and a why of 1 to 600 characters")
        ids = st["claims"]
        if not isinstance(ids, list) or len(ids) > 16 or len(set(map(str, ids))) != len(ids) or not all(
                isinstance(i, str) and re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,63}", i) and not i.startswith("setup-")
                for i in ids):
            raise Failure(f"review guide stop in {p} names claims that are not 0 to 16 distinct claim ids")


def exact(v, keys, name):
    if not isinstance(v, dict) or set(v) != set(keys):
        raise Failure(f"{name} must have exactly: {', '.join(sorted(keys))}")


def signed_by(v, name):
    """Checks v's signature envelope over v without it; returns the key id."""
    sig = v["signature"]
    exact(sig, {"alg", "key_id", "public_key", "sig"}, name + ".signature")
    public = b64(sig["public_key"])
    if sig["alg"] != "ed25519" or sha256(public) != sig["key_id"]:
        raise Failure(f"{name}: bad signature envelope")
    if not ed25519_verify(public, canonical({k: x for k, x in v.items() if k != "signature"}), b64(sig["sig"])):
        raise Failure(f"{name}: signature does not match")
    return sig["key_id"]


def verify_inclusion(leaf, index, size, path, root):
    """RFC 9162 section 2.1.3.2."""
    if index >= size:
        return False
    fn, sn, r = index, size - 1, leaf
    for p in path:
        if sn == 0:
            return False
        if fn & 1 or fn == sn:
            r = hashlib.sha256(b"\x01" + p + r).digest()
            while fn & 1 == 0 and fn != 0:
                fn >>= 1
                sn >>= 1
        else:
            r = hashlib.sha256(b"\x01" + r + p).digest()
        fn >>= 1
        sn >>= 1
    return sn == 0 and r == root


ENTRY_V0_KEYS = {"document_schema", "document_sha256", "ledger_checked", "not_checked", "producer_key_id",
                 "received_at", "schema", "subject", "submitter"}
RERUN_KEYS = {"differences", "finished_at", "not_rerun", "of_entry", "outcome", "reason", "started_at", "steps",
              "validate", "vibecheck_sha256", "worker_bundle_sha256", "worker_key_id"}
RERUN_OUTCOMES = {"agrees", "disagrees", "could_not_run"}


def check_rerun(e, doc):
    """vibecheck/ledger-entry/v1: the ledger re-ran the document. Returns the rerun object."""
    rr = e["rerun"]
    exact(rr, RERUN_KEYS, "entry.rerun")
    if rr["outcome"] not in RERUN_OUTCOMES:
        raise Failure(f"unknown re-run outcome {rr['outcome']!r}")
    # The both-ways rule: re_ran is checked exactly when the re-run agrees.
    if ("re_ran" in e["ledger_checked"]) != (rr["outcome"] == "agrees"):
        raise Failure("re_ran is listed as checked when the re-run did not agree, or the other way round")
    if not rr["not_rerun"]:
        raise Failure("entry.rerun.not_rerun is empty")
    if rr["outcome"] == "agrees":
        if rr["differences"] or not all(step.get("agrees") is True for step in rr["steps"]):
            raise Failure("re-run says it agrees but lists differences")
        if e["subject"].get("tree_hash") != doc["subject"]["tree_hash"]:
            raise Failure("re-run agrees about different code than the record attests")
    return rr


def check_receipt(data, document):
    """Returns (ledger key id, ledger_checked, rerun or None) if the receipt is valid for document."""
    rc = load_canonical(data, "receipt.json")
    exact(rc, {"entry", "inclusion_proof", "schema", "signature", "tree_head"}, "receipt")
    if rc["schema"] != "vibecheck/receipt/v0":
        raise Failure("receipt schema is not vibecheck/receipt/v0")
    key = signed_by(rc, "receipt")
    head = rc["tree_head"]
    exact(head, {"issued_at", "ledger_id", "root", "schema", "signature", "size"}, "tree_head")
    if head["schema"] != "vibecheck/tree-head/v0" or signed_by(head, "tree_head") != key or head["ledger_id"] != key:
        raise Failure("tree head is not signed by the receipt's key")
    e = rc["entry"]
    if e.get("schema") == "vibecheck/ledger-entry/v1":
        exact(e, ENTRY_V0_KEYS | {"rerun"}, "entry")
    elif e.get("schema") == "vibecheck/ledger-entry/v0":
        exact(e, ENTRY_V0_KEYS, "entry")
    else:
        raise Failure(f"unknown ledger entry schema {e.get('schema')!r}")
    doc = json.loads(document)
    if (e["document_sha256"] != sha256(document)
            or e["document_schema"] != doc["schema"] or e["producer_key_id"] != doc["signature"]["key_id"]):
        raise Failure("receipt is for a different record")
    words = list(e["ledger_checked"]) + list(e["not_checked"])
    if len(words) != len(WORDS) or set(words) != WORDS:
        raise Failure("ledger_checked and not_checked do not split the fixed list of words")
    rerun = check_rerun(e, doc) if e["schema"] == "vibecheck/ledger-entry/v1" else None
    if rerun is None and "re_ran" in e["ledger_checked"]:
        raise Failure("re_ran is listed as checked on an entry with no re-run")
    proof = rc["inclusion_proof"]
    exact(proof, {"hashes", "leaf_index", "tree_size"}, "inclusion_proof")
    if proof["tree_size"] != head["size"]:
        raise Failure("inclusion proof is for a different tree size")
    leaf = hashlib.sha256(b"\x00" + canonical(e)).digest()
    path = [bytes.fromhex(h) for h in proof["hashes"]]
    if not verify_inclusion(leaf, proof["leaf_index"], proof["tree_size"], path, bytes.fromhex(head["root"])):
        raise Failure("inclusion proof does not lead to the tree head's root")
    return key, list(e["ledger_checked"]), rerun


# ---------------------------------------------------------------- simulation records (simulation/src/report.rs, judge.rs)

SIM_REPORT, SIM_RERUN, SIM_INPUTS = "vibecheck-sim-report: ", "vibecheck-sim-rerun: ", "vibecheck-inputs: "


def is_checkpoint(n):
    k = 1
    while k < n:
        k *= 10
    return k == n


def parse_sim_report(lines):
    """vibecheck/sim-report/v1 lines, read whole and in order, or Failure: a report that cannot be read shows nothing."""
    open_, done, order = {}, {}, []
    for raw in lines:
        if not raw.strip():
            continue
        try:
            line = json.loads(raw)
        except ValueError as e:
            raise Failure(f"simulation report line is not JSON: {e}")
        t, name = line.get("t"), line.get("property")
        if t == "start":
            exact(line, {"t", "property", "runner", "seed", "cases"}, "report start")
            if name in open_ or name in done or not name:
                raise Failure(f"property {name!r} started twice")
            if not (isinstance(line["seed"], str) and line["seed"].isdigit() and len(line["seed"]) <= 20):
                raise Failure("simulation seed is not a decimal number")
            open_[name] = {"runner": line["runner"], "seed": line["seed"], "regressions": [], "failures": 0}
            order.append(name)
        elif t in ("regression", "failure", "end"):
            if name not in open_:
                raise Failure(f"report line for property {name!r}, which is not running")
            p = open_[name]
            if t == "regression":
                if not set(line) <= {"t", "property", "id", "outcome", "message"} or \
                        line.get("outcome") not in ("pass", "fail", "discard"):
                    raise Failure("bad regression line")
                p["regressions"].append((line["id"], line["outcome"]))
            elif t == "failure":
                exact(line, {"t", "property", "seed", "case", "input", "shrinks", "replay", "message"}, "report failure")
                p["failures"] += 1
            else:
                exact(line, {"t", "property", "passed", "discarded", "failed", "labels", "digest", "checkpoints"},
                      "report end")
                if line["failed"] != p["failures"]:
                    raise Failure(f"property {name!r} says {line['failed']} failed but reported {p['failures']}")
                reached = line["passed"] + line["failed"]
                if any(c > reached for c in line["labels"].values()):
                    raise Failure("a label counts more cases than ran")
                points = {}
                for k, v in line["checkpoints"].items():
                    if not k.isdigit() or not is_checkpoint(int(k)) or int(k) > reached:
                        raise Failure(f"bad checkpoint {k!r}")
                    points[int(k)] = v
                k = 1
                while k <= reached:
                    if k not in points:
                        raise Failure(f"checkpoint {k} is missing")
                    k *= 10
                p.update(end=line, points=points)
                done[name] = open_.pop(name)
        else:
            raise Failure(f"unknown report line type {t!r}")
    if open_:
        raise Failure("a property started but never ended")
    return [(n, done[n]) for n in order]


def sim_summary(log):
    """judge::summarize: (inputs, report) from a driver log alone."""
    text = log.decode("utf-8")
    first = parse_sim_report([l[len(SIM_REPORT):] for l in text.splitlines() if l.startswith(SIM_REPORT)])
    rerun_lines = [l[len(SIM_RERUN):] for l in text.splitlines() if l.startswith(SIM_RERUN)]
    rerun = dict(parse_sim_report(rerun_lines)) if rerun_lines else None
    props = [{"name": n, "runner": p["runner"], "seed": p["seed"], "passed": p["end"]["passed"],
              "discarded": p["end"]["discarded"], "labels": p["end"]["labels"], "digest": p["end"]["digest"]}
             for n, p in first]
    replayed = sum(1 for _, p in first for _, o in p["regressions"] if o == "pass")
    if rerun is None:
        det = {"checked_cases": 0, "matched": False}
    else:
        checked, ok = 0, bool(first)
        for n, p in first:
            if p["end"]["failed"]:
                continue
            r = rerun.get(n)
            if r is None or r["failures"]:
                ok = False
                continue
            reached = r["end"]["passed"] + r["end"]["failed"]
            if r["seed"] == p["seed"] and reached > 0 and p["points"].get(reached) == r["end"]["digest"]:
                checked += r["end"]["passed"]
            else:
                ok = False
        det = {"checked_cases": checked, "matched": ok}
    report = {"properties": props, "regressions_replayed": replayed, "determinism": det}
    return sum(p["passed"] for p in props), report, first


# ---------------------------------------------------------------- per-claim evidence records (vibecheck/evidence/v1)

RECORD_KEYS = {"schema", "kind", "claim", "subject", "outcome", "strength", "produced_by", "produced_at",
               "body", "logs", "not_proven", "signature"}
LADDER = {"checked": 0, "shown": 1, "shown_broadly": 2}

# ---------------------------------------------------------------- sessions (crates/vibecheck-core session.rs)

SESSION_STATEMENT_KEYS = {"schema", "session_id", "public_key", "key_id", "team", "account", "kind", "issued_at",
                          "expires_at", "ledger_id", "signature"}
NOT_PROVEN_PEOPLE = ("that different sessions are different people or different machines, "
                     "or that one session never saw the other's context")
NOT_PROVEN_WINDOW = "that the record was made while its session was valid"


def _time_ok(t):
    return (isinstance(t, str) and len(t) == 24 and t[4] == t[7] == "-" and t[10] == "T" and t[13] == t[16] == ":"
            and t[19] == "." and t[23] == "Z" and all(t[i].isdigit() for i in range(24) if i not in (4, 7, 10, 13, 16, 19, 23)))


def check_session_block(doc, producer_key_id):
    """session::check_block: the statement's own signature and shape, and the session's signature over the
    document. None when there is no block; raises when a block does not check out. Trusts no ledger."""
    if "session" not in doc:
        return None
    block = doc["session"]
    exact(block, {"statement", "sig"}, "session")
    st = block["statement"]
    exact(st, SESSION_STATEMENT_KEYS, "session.statement")
    if st["schema"] != "vibecheck/session/v0":
        raise Failure("session.statement.schema is not vibecheck/session/v0")
    public = b64(st["public_key"])
    if len(public) != 32 or base64.b64encode(public).decode() != st["public_key"] or sha256(public) != st["key_id"]:
        raise Failure("session.statement.key_id is not the SHA-256 of its public key")
    if st["key_id"] == producer_key_id:
        raise Failure("the session key is the producer key; it must be its own key")
    if not (_time_ok(st["issued_at"]) and _time_ok(st["expires_at"]) and st["issued_at"] < st["expires_at"]):
        raise Failure("session.statement times are not an RFC 3339 UTC window")
    if signed_by(st, "session.statement") != st["ledger_id"]:
        raise Failure("session.statement.ledger_id is not the key that signed it")
    message = {k: v for k, v in doc.items() if k != "signature"}
    message["session"] = {"statement": st}
    if not ed25519_verify(public, canonical(message), b64(block["sig"])):
        raise Failure("the session signature does not match the document")
    return st


def verified_session(doc, producer_key_id, pinned):
    """session::verified: the session id when the block checks out and a ledger key the reader pinned issued it."""
    try:
        st = check_session_block(doc, producer_key_id)
    except Failure:
        return None
    return st["session_id"] if st is not None and pinned and st["ledger_id"] in pinned else None


def same_change(bundle, r):
    """The carried run bundle is the author's run for the reviewed change (evidence.rs author_session): the
    same code tree, which leaves out the commits that only hold vibecheck's own records, and the same base
    when the review names one."""
    base = r["subject"].get("base_commit")
    return bundle["subject"]["tree_hash"] == r["subject"]["tree_hash"] and \
        (base is None or bundle["subject"]["base_commit"] == base)


def author_session(r, logs, pinned):
    """evidence.rs author_session: the author's session, from the run bundle a review carries. A bundle that is
    listed but is not authentic, or is not the run for the reviewed change, makes the record invalid."""
    ab = r["body"].get("author_bundle")
    if ab is None:
        return None
    exact(ab, {"log_path", "log_sha256"}, "review author_bundle")
    if not any(l["path"] == ab["log_path"] and l["sha256"] == ab["log_sha256"] for l in r["logs"]):
        raise Failure("review author_bundle is not a log the record lists")
    data = logs[ab["log_path"]]
    b = load_canonical(data, "review author_bundle")
    keys = BUNDLE_KEYS | ({"claims"} if b.get("schema") == "vibecheck/attestation/v1" else set())
    if b.get("schema") not in ("vibecheck/attestation/v0", "vibecheck/attestation/v1") or \
            set(b) - {"session", "skipped"} != keys:
        raise Failure("review author_bundle is not a vibecheck run bundle")
    key = signed_by(b, "review author_bundle")
    check_session_block(b, key)
    if computed_result(b)[0] != b["result"]:
        raise Failure("review author_bundle says a result its steps do not give")
    if not same_change(b, r):
        raise Failure("review author_bundle is not the run for the reviewed code and base")
    return verified_session(b, key, pinned)


def meets(have, need):
    """crates/vibecheck-core Strength::meets: checked < shown < shown_broadly; the others stand alone."""
    if have in LADDER and need in LADDER:
        return LADDER[have] >= LADDER[need]
    return have == need


def failed_by_itself(step):
    return (isinstance(step["exit_code"], int) and step["exit_code"] != 0 and step["signal"] is None
            and not step["timed_out"] and not step["log_limit_exceeded"])


def step_outcome(step, label):
    if succeeded(step):
        return "holds", label
    return ("broken", None) if failed_by_itself(step) else ("inconclusive", None)


EXIT_ONLY = ("which assertion caught a break where only the test's exit code shows it failed; "
             "its log does not say")


def _counted(line, prefix):
    rest = line[len(prefix):].strip() if line.startswith(prefix) else ""
    return rest.isdigit() and int(rest) > 0


def _exunit_failures(line):
    for sep in (" tests, ", " test, "):
        if sep in line:
            words = line.split(sep, 1)[1].split()
            return (len(words) >= 2 and words[0].isdigit() and int(words[0]) > 0
                    and words[1].rstrip(",").startswith("failure"))
    return False


def _pytest_failed(line):
    if not line.startswith("="):
        return False
    for part in line.replace("=", ",").split(","):
        w = part.split()
        if len(w) >= 2 and w[0].isdigit() and int(w[0]) > 0 and w[1] == "failed":
            return True
    return False


def has_failure_summary(log):
    """crates/vibecheck-core verdict.rs: lines a test runner prints only when a test failed."""
    for raw in log.splitlines():
        l = raw.strip()
        if (l.startswith("test result: FAILED") or _counted(l, "# fail ") or _counted(l, "\u2139 fail ")
                or _exunit_failures(l) or (l.startswith("Tests:") and " failed" in l) or _pytest_failed(l)
                or l.startswith("FAILED (failures=") or l.startswith("FAILED (errors=")
                or l.startswith("FAIL\t") or l == "FAIL"):
            return True
    return False


BUILD_ERRORS = ("error[E", "error: could not compile", "== Compilation error", "(CompileError)",
                "(SyntaxError)", "(TokenMissingError)", "SyntaxError:", "ERR_MODULE_NOT_FOUND", "error TS",
                "IndentationError:", "[build failed]", "ERROR collecting")


def has_build_error(log):
    return any(m in log for m in BUILD_ERRORS)


def clean_run_usable(exit_code, timed_out, log):
    return exit_code == 0 and not timed_out and not has_failure_summary(log) and not has_build_error(log)


def break_verdict(ended, clean, log, clean_log):
    """crates/vibecheck-core verdict.rs `verdict`: one rule for every reader."""
    if ended["timed_out"] or ended["changed_tracked"] or not clean_run_usable(
            clean["exit_code"], clean["timed_out"], clean_log):
        return "unclear"
    code = ended["exit_code"]
    if code == 0:
        return "survived"
    if not isinstance(code, int) or not 1 <= code < 128:
        return "unclear"
    return "did_not_build" if has_build_error(log) else "killed"


def recomputable(b):
    """Only a review that states its clean run has kills anyone can recompute."""
    return b.get("clean") is not None


def record_outcome(r, logs):
    """The outcome and strength a record's body gives, by the contract's rules (crates/vibecheck-core evidence.rs)."""
    b, kind = r["body"], r["kind"]

    def log(path, digest):
        if not any(l["path"] == path and l["sha256"] == digest for l in r["logs"]) or path not in logs:
            raise Failure(f"{path} is not a log the record lists")
        return logs[path]

    if kind == "test":
        exact(b, {"after", "before", "fails_with", "matched_line"}, "test body")
        log(b["after"]["log_path"], b["after"]["log_sha256"])
        outcome, strength = step_outcome(b["after"], "checked")
        if b["before"] is None or outcome != "holds":
            return outcome, strength
        before = log(b["before"]["log_path"], b["before"]["log_sha256"])
        f, m = b["fails_with"], b["matched_line"]
        shown = (bool(f) and isinstance(m, str) and f in m and failed_by_itself(b["before"])
                 and any(l == m.encode() or l.rstrip(b"\r") == m.encode() for l in before.split(b"\n")))
        return "holds", "shown" if shown else "checked"
    if kind == "review":
        exact(b, {"mutants", "author_session", "reviewer_session", "same_session", "reviewer_notes"}
              | ({"clean"} if "clean" in b else set()) | ({"author_bundle"} if "author_bundle" in b else set())
              | ({"guide"} if "guide" in b else set()),
              "review body")
        if "guide" in b:
            review_guide(b["guide"])
            if NP_GUIDE not in r["not_proven"]:
                raise Failure(f"not_proven leaves out {NP_GUIDE!r}")
        killed = survived = exit_only = False
        clean = b.get("clean")
        clean_log = None if clean is None else log(clean["log_path"], clean["log_sha256"]).decode(
            "utf-8", "replace")
        for m in b["mutants"]:
            text = log(m["log_path"], m["log_sha256"]).decode("utf-8", "replace")
            line = m.get("line")  # 1-based, at most limits.rs MAX_MUTANT_LINE; absent in older records
            bad_line = line is not None and (type(line) is not int or not 1 <= line <= 4 * 1024 * 1024)
            if (m["result"] == "killed") != (m["killed_by"] is not None) or bad_line:
                raise Failure("review mutant is malformed")
            ended = m.get("ended")
            if (clean is None) != (ended is None):
                raise Failure("a review states how each break's run ended only with its clean run")
            if ended is not None:
                if break_verdict(ended, clean, text, clean_log) != m["result"]:
                    raise Failure(f"review says a break at {m['path']} was {m['result']}, "
                                  "but its logs do not give that")
                exit_only |= m["result"] == "killed" and not has_failure_summary(text)
            killed |= m["result"] == "killed" and clean is not None
            survived |= m["result"] == "survived"
        if exit_only and EXIT_ONLY not in r["not_proven"]:
            raise Failure(f"not_proven leaves out {EXIT_ONLY!r}")
        differ = b["author_session"] is not None and b["reviewer_session"] is not None \
            and b["author_session"] != b["reviewer_session"]
        if b["same_session"] == differ:
            raise Failure("review same_session does not follow from the two sessions")
        if survived:
            return "broken", None
        return ("holds", "reviewed") if killed and not b["same_session"] else ("inconclusive", None)
    if kind == "comparison":
        if len(b["differences"]) > b["inputs"]:
            raise Failure("comparison lists more differences than inputs")
        if any(not d["declared"] for d in b["differences"]):
            return "broken", None
        return ("holds", "shown_broadly") if b["inputs"] >= 100 else ("inconclusive", None)
    if kind == "runtime":
        if b["deployed_commit"] != r["subject"]["commit"]:
            raise Failure("runtime deployed_commit is not the record's commit")
        if b["observed_as_worded"] > b["observations"] or b["violations"] > b["observations"]:
            raise Failure("runtime body is malformed")
        for src in b["sources"]:
            env = json.loads(logs.get(src["log_path"], b"null") or b"null")
            if not isinstance(env, dict) or not {"payload", "public_key", "sig", "key_id"} <= set(env):
                raise Failure(f"runtime source {src['log_path']} is not the app's signed file")
            public = b64(env["public_key"])
            if sha256(public) != env["key_id"] or env["key_id"] != src["key_id"] \
                    or not ed25519_verify(public, env["payload"].encode(), b64(env["sig"])):
                raise Failure(f"runtime source {src['log_path']}: the app's signature does not check out")
        if b["violations"] > 0:
            return "broken", None
        if b["min_observations"] >= 1 and b["observed_as_worded"] >= b["min_observations"]:
            return "holds", "observed"
        return "inconclusive", None
    if kind == "simulation":
        exact(b, {"after", "inputs", "report"}, "simulation body")
        log_bytes = log(b["after"]["log_path"], b["after"]["log_sha256"])
        last = next((l for l in reversed(log_bytes.decode("utf-8").splitlines()) if l), "")
        if last != f"{SIM_INPUTS}{b['inputs']}":
            raise Failure("simulation inputs do not match the log's last line")
        inputs, report, _ = sim_summary(log_bytes)
        if inputs != b["inputs"] or report != b["report"]:
            raise Failure("simulation inputs or report differ from what the log gives")
        outcome, strength = step_outcome(b["after"], "shown_broadly")
        enough = inputs >= 100 and report["properties"] and report["determinism"]["matched"]
        if outcome == "holds" and not enough:
            return "inconclusive", None
        return outcome, strength
    if kind == "probe":
        exact(b, {"deployed_commit", "environment", "target", "plan_sha256", "plan_claim_sha256",
                  "transcript", "exchanges", "checks", "could_not_run"}, "probe body")
        if b["deployed_commit"] != r["subject"]["commit"]:
            raise Failure("probe deployed_commit is not the record's commit")
        if b["plan_claim_sha256"] != r["claim"]["claim_sha256"]:
            raise Failure("the probe plan was written for a different version of the claim")
        t = log(b["transcript"]["log_path"], b["transcript"]["log_sha256"])
        exchanges, checks, could_not = probe_summary(t)
        if exchanges != b["exchanges"] or checks != b["checks"] or could_not != b["could_not_run"]:
            raise Failure("probe exchanges, checks or could_not_run differ from what the transcript gives")
        if any(not c["passed"] for c in checks):
            return "broken", None
        if could_not is None and exchanges >= 1 and checks:
            return "holds", "probed"
        return "inconclusive", None
    if kind == "proof":
        exact(b, PROOF_KEYS, "proof body")
        text = log(b["after"]["log_path"], b["after"]["log_sha256"]).decode("utf-8", "replace")
        return proof_outcome(b, text)
    raise Failure(f"a {kind} record cannot be recomputed offline by this checker")


def probe_summary(log):
    """crates/vibecheck-core evidence.rs probe_summary: facts are unindented lines; app bytes are indented."""
    exchanges, checks, could_not = 0, [], None
    for line in log.decode("utf-8").splitlines():
        if line.startswith("vibecheck-probe-exchange: "):
            exchanges += 1
        elif line.startswith("vibecheck-probe-check: "):
            word, _, name = line[len("vibecheck-probe-check: "):].partition(" ")
            if word not in ("passed", "failed") or not name:
                raise Failure(f"probe transcript has a bad check line {line!r}")
            checks.append({"name": name, "passed": word == "passed"})
        elif line.startswith("vibecheck-probe-could-not-run: "):
            why = line[len("vibecheck-probe-could-not-run: "):]
            if could_not is not None or not why:
                raise Failure("probe transcript says more than once why it could not run")
            could_not = why
        elif line and not line.startswith((" ", "#")):
            raise Failure(f"probe transcript has an unindented line {line!r}")
    return exchanges, checks, could_not


# ---------------------------------------------------------------- proof records (evidence.rs proof_verdict, verus_log.rs)

PROOF_KEYS = {"after", "checker", "functions", "statement", "statement_sha256", "statement_pinned", "assumed",
              "unchecked", "inputs"}
CHECKER_KEYS = {"name", "version", "commit", "strict", "success", "verified", "errors"}
VERUS_START, VERUS_END = "--- verus --output-json ---", "--- end verus --output-json ---"
VERUS_STRICT = "+ cargo verus focus -- --no-cheating --output-json"
PROOF_NOT_PROVEN = ["that the environment was hermetic", "that this command checks a proof of the sentence",
                    "that the pinned statement means the sentence (a person read it)",
                    "that the proof checker, its solver and the compiler are correct"]


def verus_report(log):
    """verus_log::read: what Verus itself printed. Raises ValueError when the log holds no usable result."""
    strict = any(l.startswith(VERUS_STRICT) for l in log.splitlines())
    start = log.find(VERUS_START)
    if start < 0:
        raise ValueError("the log has no Verus JSON output")
    rest = log[start + len(VERUS_START):]
    end = rest.find(VERUS_END)
    if end < 0:
        raise ValueError("the Verus JSON output is cut off")
    try:
        out = json.loads(rest[:end].strip())
    except ValueError as e:
        raise ValueError(f"Verus printed JSON that does not parse: {e}")
    results = out.get("verification-results") if isinstance(out, dict) else None
    if not isinstance(results, dict):
        raise ValueError("Verus printed no verification results")

    def flag(k):
        v = results.get(k)
        return v if isinstance(v, bool) else None

    def count(k):
        v = results.get(k)
        return v if isinstance(v, int) and not isinstance(v, bool) and v >= 0 else None

    def text(k):
        v = (out.get("verus") or {}).get(k) if isinstance(out.get("verus"), dict) else None
        return v if isinstance(v, str) else ""

    functions = []
    times = out.get("times-ms")
    smt = times.get("smt") if isinstance(times, dict) else None
    modules = smt.get("smt-run-module-times") if isinstance(smt, dict) else None
    for m in modules if isinstance(modules, list) else []:
        breakdown = m.get("function-breakdown") if isinstance(m, dict) else None
        for f in breakdown if isinstance(breakdown, list) else []:
            if len(functions) == 100_000:
                raise ValueError("Verus listed more than 100000 functions")
            name, ok = (f.get("function"), f.get("success")) if isinstance(f, dict) else (None, None)
            if not isinstance(name, str):
                raise ValueError("a function has no name")
            if not isinstance(ok, bool):
                raise ValueError("a function has no result")
            functions.append((name, ok))
    success, verified, errors = flag("success"), count("verified"), count("errors")
    if success is None:
        raise ValueError("no success flag")
    if verified is None:
        raise ValueError("no verified count")
    if errors is None:
        raise ValueError("no error count")
    return {"strict": strict,
            "success": success and flag("encountered-error") is False and flag("encountered-vir-error") is False,
            "verified": verified, "errors": errors, "version": text("version"), "commit": text("commit"),
            "functions": functions}


def proof_outcome(b, log):
    """evidence.rs proof_verdict: proved only when Verus ran strictly, proved every function the claim names, and
    the statement proved is the one the claim pins. Anything else cannot tell; a body that says more than its
    log is refused."""
    if sha256(b["statement"].encode()) != b["statement_sha256"]:
        raise Failure("the proof statement does not match its hash")
    exact(b["checker"], CHECKER_KEYS, "proof checker")
    why = [] if succeeded(b["after"]) else ["the proof checker failed"]
    try:
        r = verus_report(log)
    except ValueError as e:
        if b["checker"]["success"] or any(f["proved"] for f in b["functions"]):
            raise Failure(f"the proof record claims results its log does not hold: {e}")
        why.append(f"no usable Verus result: {e}")
        r = None
    if r is not None:
        stated = {"name": "verus", "version": r["version"], "commit": r["commit"], "strict": r["strict"],
                  "success": r["success"], "verified": r["verified"], "errors": r["errors"]}
        if stated != b["checker"]:
            raise Failure("the proof checker summary does not match the log")
        for f in b["functions"]:
            exact(f, {"name", "proved"}, "proof function")
            seen = [ok for name, ok in r["functions"] if name == f["name"]]
            if f["proved"] != (bool(seen) and all(seen)):
                raise Failure(f"the proof result for {f['name']} does not match the log")
            if not f["proved"]:
                why.append(f"Verus did not prove {f['name']}")
        if not r["strict"]:
            why.append("Verus did not run in strict mode")
        if not (r["strict"] and r["success"] and r["errors"] == 0 and r["verified"] > 0):
            why.append("Verus reported errors or verified nothing")
    if not b["functions"]:
        why.append("the claim names no functions")
    if b["statement_pinned"] is None or b["statement_pinned"] != b["statement_sha256"]:
        why.append("the statement proved is not the one the claim pins")
    return ("inconclusive", None) if why else ("holds", "proved")


def check_record(directory, data, producer_keys, ledger_keys=None):
    """Returns (record, producer key id) if the record checks out, or raises Failure with why not."""
    r = json.loads(data.decode("utf-8"))
    exact(r, RECORD_KEYS | ({"session"} if "session" in r else set()), "record")
    if r["schema"] != "vibecheck/evidence/v1":
        raise Failure("record schema is not vibecheck/evidence/v1")
    key = signed_by(r, "record")
    if r["kind"] == "probe" and (ledger_keys is None or key not in ledger_keys):
        # Independent only when a pinned ledger, not the team's agent, signed it.
        raise Failure("a probe record counts only when a team server key you pinned signed it")
    if r["kind"] != "probe" and producer_keys is not None and key not in producer_keys:
        raise Failure("record signed by a key you did not pin")
    logs = {}
    for l in r["logs"]:
        path = os.path.normpath(os.path.join(directory, l["path"]))
        if not path.startswith(os.path.normpath(directory) + os.sep):
            raise Failure(f"log path {l['path']!r} is not allowed")
        with open(path, "rb") as f:
            logs[l["path"]] = f.read()
        if sha256(logs[l["path"]]) != l["sha256"]:
            raise Failure(f"log {l['path']} does not hash to what the record says")
    outcome, strength = record_outcome(r, logs)
    if r["outcome"] != outcome or (outcome == "holds" and r["strength"] != strength):
        raise Failure(f"says {r['outcome']} / {r['strength']} but its body gives {outcome} / {strength}")
    if not r["not_proven"]:
        raise Failure("not_proven is empty")
    if r["kind"] == "proof":
        # A proof's trusted assumptions and unchecked code are named, not hidden.
        for line in PROOF_NOT_PROVEN + list(r["body"]["assumed"]) + list(r["body"]["unchecked"]):
            if line not in r["not_proven"]:
                raise Failure(f"not_proven leaves out {line!r}")
    pinned = ledger_keys or set()
    block = check_session_block(r, key)
    if block is not None:
        if NOT_PROVEN_PEOPLE not in r["not_proven"]:
            raise Failure(f"not_proven leaves out {NOT_PROVEN_PEOPLE!r}")
        if NOT_PROVEN_WINDOW not in r["not_proven"] and not received_in_window(directory, data, block, pinned):
            raise Failure(f"not_proven leaves out {NOT_PROVEN_WINDOW!r}")
        named = r["body"].get("reviewer_session") if r["kind"] == "review" else None
        if named is not None and named != block["session_id"]:
            raise Failure("review reviewer_session is not the session that signed it")
    if strength == "reviewed":
        # Reviewed means another session, and only sessions a pinned ledger issued say so; names the
        # reviewer wrote itself never do. The record stays valid, but for this reader it cannot tell.
        author = author_session(r, logs, pinned)
        reviewer = verified_session(r, key, pinned)
        if author is None or reviewer is None or author == reviewer:
            r = dict(r, outcome="inconclusive", strength=None)
    return r, key


def received_in_window(directory, data, statement, pinned):
    """A pinned ledger's receipt says it received the record while its session was valid."""
    path = os.path.join(directory, "receipt.json")
    if statement["ledger_id"] not in pinned or not os.path.exists(path):
        return False
    with open(path, "rb") as f:
        rc = f.read()
    try:
        key, _, _ = check_receipt(rc, data)
    except Failure:
        return False
    at = json.loads(rc)["entry"]["received_at"]
    return key in pinned and _time_ok(at) and statement["issued_at"] <= at < statement["expires_at"]


def about(r, kept, definition, tree):
    """A holding record for this claim, as defined, on this exact code, that the claim's own tables let count."""
    if r["outcome"] != "holds" or r["subject"]["tree_hash"] != tree:
        return False
    if (r["claim"]["id"], r["claim"]["claim_sha256"], r["subject"]["deps_sha256"]) != \
            (kept["id"], kept["claim_sha256"], kept["deps_sha256"]):
        return False
    if r["kind"] == "comparison":
        declared = (definition.get("compare") or {}).get("declared", [])
        if any(d["category"] not in declared for d in r["body"]["differences"]):
            return False
    if r["kind"] == "runtime":
        rt = definition.get("runtime") or {}
        b = r["body"]
        if b["environment"] != rt.get("environment", "production"):
            return False
        if b["observed_as_worded"] < max(rt.get("min_observations", 1), 1):
            return False
        if any(p not in b["probes"] for p in rt.get("probes", [])):
            return False
    if r["kind"] == "probe" and r["body"]["plan_claim_sha256"] != kept["claim_sha256"]:
        return False
    if r["kind"] == "review" and definition.get("review"):
        # Stricter than the gate: only exact paths or "**" count as inside.
        mutate = definition["review"]["mutate"]
        if not all("**" in mutate or m["path"] in mutate for m in r["body"]["mutants"]):
            return False
    return True


def clears(records, kept, definition, bundle):
    """gate/core graph.rs: a kept claim that held for its old cases only holds again when fresh
    evidence about the change clears the flag (its test shown against this run's base, or a review
    that caught breaks in a file the change touched) and the claim's strength is then met, or
    without that, when evidence other than its test meets the strength."""
    mine = [r for r in records if about(r, kept, definition, bundle["subject"]["tree_hash"])]
    base, touched = bundle["subject"]["base_commit"], kept.get("touched", [])
    by_test = any(r["kind"] == "test" and meets(r["strength"], "shown")
                  and r["subject"]["base_commit"] == base for r in mine)
    by_review = any(r["kind"] == "review" and recomputable(r["body"])
                    and any(m["result"] == "killed" and m["path"] in touched
                                                  for m in r["body"]["mutants"]) for r in mine)
    need = definition["required_strength"]
    if by_test or by_review:
        def label(r):
            return "shown" if by_review and not by_test and r["kind"] == "test" and r["strength"] == "checked" \
                else r["strength"]
        return any(meets(label(r), need) for r in mine)
    return any(r["kind"] not in ("test", "probe") and meets(r["strength"], need) for r in mine)


def breaks(r, entry):
    return (r["outcome"] == "broken" and r["claim"]["id"] == entry["id"]
            and r["claim"]["claim_sha256"] == entry["claim_sha256"]
            and r["subject"]["deps_sha256"] == entry["deps_sha256"])


# ---------------------------------------------------------------- git (only with --repo)

def git(repo, *args):
    out = subprocess.run(["git", "-C", repo, *args], capture_output=True, check=False)
    if out.returncode != 0:
        raise Failure(f"git {' '.join(args)}: {out.stderr.decode(errors='replace').strip()}")
    return out.stdout


def attested_tree(repo, commit):
    """The commit's tree without its top-level .vibecheck entry, hashed here, writing nothing."""
    full = git(repo, "rev-parse", "--verify", commit + "^{tree}").decode().strip()
    body, dropped = b"", False
    for entry in git(repo, "ls-tree", "-z", "--full-tree", full).split(b"\0"):
        if not entry:
            continue
        meta, name = entry.split(b"\t", 1)
        mode, _, oid = meta.split(b" ")
        if name == b".vibecheck":
            dropped = True
            continue
        body += mode.lstrip(b"0") + b" " + name + b"\0" + bytes.fromhex(oid.decode())
    if not dropped:
        return full
    algo = hashlib.sha1 if len(full) == 40 else hashlib.sha256
    return algo(b"tree %d\0" % len(body) + body).hexdigest()


# ---------------------------------------------------------------- the pack

class Checker:
    def __init__(self, root, args):
        self.root = root
        self.args = args
        self.notes = []
        self.retired = {}
        self.problems = []

    def ledger_keys(self):
        """Pinned ledger key ids: --ledger-key, else the ones the pack lists (with a note)."""
        if self.args.ledger_key:
            return {sha256(b64(k)) for k in self.args.ledger_key}
        listed = load_canonical(self.read("summary.json"), "summary.json").get("ledger_key_ids") or []
        if not listed:
            return None
        note = "note: team server keys taken from the pack itself; pass --ledger-key to choose them yourself"
        if note not in self.notes:
            self.notes.append(note)
        return set(listed)

    def read(self, rel):
        with open(os.path.join(self.root, rel), "rb") as f:
            return f.read()

    def ok(self, line):
        self.notes.append("ok: " + line)

    def bad(self, line):
        self.problems.append(line)

    def manifest(self):
        public = b64(self.read(EXPORTER_KEY).decode().strip())
        if self.args.exporter_key and public != b64(self.args.exporter_key):
            raise Failure("exporter.pub is not the exporter key you gave")
        payload, statement = open_envelope(load_canonical(self.read(MANIFEST_DSSE), MANIFEST_DSSE), public, MANIFEST_DSSE)
        if payload + b"\n" != self.read(MANIFEST):
            raise Failure("manifest.json is not what the exporter signed")
        listed = {s["name"]: s["digest"]["sha256"] for s in statement["subject"]}
        present = set()
        for dirpath, _, files in os.walk(self.root):
            for name in files:
                present.add(os.path.relpath(os.path.join(dirpath, name), self.root).replace(os.sep, "/"))
        present -= {MANIFEST, MANIFEST_DSSE}
        if present != set(listed):
            extra, missing = sorted(present - set(listed)), sorted(set(listed) - present)
            raise Failure(f"files do not match the manifest: extra {extra[:5]}, missing {missing[:5]}")
        for name, digest in listed.items():
            if sha256(self.read(name)) != digest:
                raise Failure(f"{name} does not match the manifest")
        self.ok(f"signed by the signing key that made the pack ({sha256(public)[:12]}); all {len(listed)} files match, none extra")
        return public

    def bundles(self, producer_keys):
        accepted, rejected = {}, {}
        evidence = os.path.join(self.root, "evidence")
        for sha in sorted(os.listdir(evidence)) if os.path.isdir(evidence) else []:
            directory = os.path.join(evidence, sha)
            data = self.read(f"evidence/{sha}/attestation.json")
            if sha256(data) != sha:
                raise Failure(f"evidence/{sha} does not hold the record it is named for")
            try:
                accepted[sha] = check_bundle(directory, data, producer_keys)
            except Failure as e:
                rejected[sha] = str(e)
                continue
            names = ["receipt.json"] if os.path.exists(os.path.join(directory, "receipt.json")) else []
            if os.path.isdir(os.path.join(directory, "attempts")):
                names += [f"attempts/{n}" for n in sorted(os.listdir(os.path.join(directory, "attempts")))]
            found = []
            for name in names:
                try:
                    found.append((name, check_receipt(self.read(f"evidence/{sha}/{name}"), data)))
                except Failure as e:
                    self.bad(f"record {sha[:12]}: {name} does not check out: {e}")
            if found:
                self.choose_receipt(sha, found)
        self.ok(f"{len(accepted)} record{'' if len(accepted) == 1 else 's'} re-checked and counted, {len(rejected)} not counted, "
                f"{len(self.receipts)} with a valid team server receipt")
        return accepted, rejected

    def choose_receipt(self, sha, found):
        """The receipt that decides a run, by the exporter's rule: a pinned re-run that disagreed, then one
        that agreed, then one that could not run (a ledger retries only those), then a countersignature.
        Every other pinned re-run that could not run is an earlier failed attempt."""
        ledger = self.ledger_keys()
        def rank(r):
            if ledger is None or r[0] not in ledger:
                return 1
            if r[2] is None:
                return 2
            return {"disagrees": 5, "agrees": 4}.get(r[2]["outcome"], 3)
        best = max(range(len(found)), key=lambda i: (rank(found[i][1]), -i))
        if best != 0 and found[0][0] == "receipt.json":
            self.notes.append(f"note: record {sha[:12]}: {found[best][0]} says more than receipt.json and decides it")
        self.receipts[sha] = found[best][1]
        self.failed_attempts[sha] = sum(
            1 for i, (_, r) in enumerate(found)
            if i != best and rank(r) >= 2 and r[2] is not None and r[2]["outcome"] == "could_not_run")

    def records(self):
        """Per-claim evidence records the pack copied, each re-checked, with its ledger receipt; and claims.json's definitions."""
        doc = load_canonical(self.read("claims.json"), "claims.json")
        for sha, d in doc["definitions"].items():
            if sha256(canonical(d)) != sha:
                raise Failure(f"claims.json: the definition listed for {sha[:12]} does not hash to it")
        records, ledger, rank = {}, self.ledger_keys(), {"self-signed": 0, "countersigned": 1, "re-run": 2}
        listed = {r["record"]: r for r in doc["records"] if r["counted"]}
        root = os.path.join(self.root, "records")
        for sha in sorted(os.listdir(root)) if os.path.isdir(root) else []:
            directory = os.path.join(root, sha)
            data = self.read(f"records/{sha}/record.json")
            if sha256(data) != sha:
                raise Failure(f"records/{sha} does not hold the record it is named for")
            # A probe is independent only through a ledger key the reader chose;
            # keys the pack lists are the exporter's say-so, so they never count here.
            chosen = {sha256(b64(k)) for k in self.args.ledger_key} if self.args.ledger_key else None
            records[sha] = check_record(directory, data, self.producer, chosen)[0]
            # A probe only passes check_record when a chosen ledger key signed it.
            trust = "countersigned" if records[sha]["kind"] == "probe" else "self-signed"
            if os.path.exists(os.path.join(directory, "receipt.json")):
                try:
                    key, checked, rerun = check_receipt(self.read(f"records/{sha}/receipt.json"), data)
                except Failure as e:
                    raise Failure(f"record {sha[:12]}: receipt does not check out: {e}")
                if ledger is not None and key in ledger and {"producer_signature", "outcome_recomputed"} <= set(checked):
                    trust = "re-run" if "re_ran" in checked and rerun and rerun["outcome"] == "agrees" else "countersigned"
            mine = (records[sha]["outcome"], records[sha]["strength"])
            if sha in listed and (listed[sha]["outcome"], listed[sha]["strength"]) != mine \
                    and listed[sha]["outcome"] == "holds":
                raise Failure(f"claims.json says record {sha[:12]} holds ({listed[sha]['strength']}); this check "
                              f"finds {mine[0]}: a review counts as reviewed only from two sessions a team server key "
                              f"you pinned with --ledger-key issued")
            if sha in listed and rank[listed[sha]["trust"]] > rank[trust]:
                raise Failure(f"claims.json says record {sha[:12]} is {listed[sha]['trust']}; this check finds {trust}")
        if set(listed) != set(records):
            raise Failure("claims.json does not list exactly the records the pack holds")
        for r in doc["records"]:
            if r["found_at"].startswith(".vibecheck/retired/") != (r.get("retired") is not None):
                raise Failure(f"claims.json: {r['found_at']} is listed as retired only where it does not live there")
        # A retired record never counts as holding; one that says broken still counts as broken.
        self.retired = {sha: r["retired"]["reason"] for sha, r in listed.items() if r.get("retired") is not None}
        for sha, r in listed.items():
            counts = sha not in self.retired or records[sha]["outcome"] == "broken"
            if r.get("counts_for_claim", True) and not counts:
                raise Failure(f"claims.json counts retired record {sha[:12]} for its claim; only a retired record "
                              f"that says broken still counts")
        # Live records that do not check out, with what each says it is about, read here without checking.
        unchecked = []
        for r in doc["records"]:
            if r["counted"] or r.get("retired") is not None:
                continue
            loose = None
            if r.get("unchecked_record"):
                data = self.read(f"unchecked/{r['unchecked_record']}/record.json")
                if sha256(data) != r["unchecked_record"]:
                    raise Failure(f"unchecked/{r['unchecked_record']} does not hold the record it is named for")
                try:
                    v = json.loads(data)
                    loose = (v["claim"]["id"], v["claim"]["claim_sha256"], v["subject"]["deps_sha256"])
                    if not all(isinstance(x, str) for x in loose):
                        loose = None
                except (ValueError, KeyError, TypeError):
                    loose = None
            unchecked.append((r["found_at"], loose))
        retired_bad = [r for r in doc["records"] if r.get("retired") is not None and not r["counted"]]
        countersigned = sum(1 for r in listed.values() if r["trust"] != "self-signed")
        self.ok(f"{len(records)} claim records re-checked ({countersigned} countersigned by the team server), "
                f"{len(unchecked)} listed as not checking out")
        if self.retired or retired_bad:
            broken = sum(1 for sha in self.retired if records[sha]["outcome"] == "broken")
            self.ok(f"{len(self.retired) + len(retired_bad)} retired records: {broken} say broken and still count, "
                    f"{len(retired_bad)} cannot be checked, the rest count for nothing")
            for sha, reason in self.retired.items():
                self.notes.append(f"note: retired record {sha[:12]} said {records[sha]['outcome']}: "
                                  f"\"{reason or 'no reason given'}\"")
            for r in retired_bad:
                self.notes.append(f"note: retired record at {r['found_at']} cannot be checked ({r['why_not']}); it might "
                                  f"have said broken, and nothing reads it now: \"{r['retired']['reason'] or 'no reason given'}\"")
        return doc, records, unchecked

    def replays(self, doc, records):
        """With --repo: each simulation record's log replays, and passes, every case kept in the claim's
        regressions files at the record's commit. A run that skipped a saved case shows nothing about it."""
        n = 0
        for sha, r in records.items():
            if r["kind"] != "simulation" or r["outcome"] != "holds" or sha in self.retired:
                continue
            d = doc["definitions"].get(r["claim"]["claim_sha256"])
            if d is None:
                raise Failure(f"simulation record {sha[:12]}: its claim's definition is not in claims.json")
            log = open(os.path.join(self.root, "records", sha, r["body"]["after"]["log_path"]), "rb").read()
            passed = {(name, i) for name, p in sim_summary(log)[2] for i, o in p["regressions"] if o == "pass"}
            for path in (d.get("test") or {}).get("files", []):
                if not path.endswith(".sim-regressions.jsonl"):
                    continue
                kept = git(self.args.repo, "show", f"{r['subject']['commit']}:{path}").decode()
                for line in filter(str.strip, kept.splitlines()):
                    e = json.loads(line)
                    rid = sha256((e["property"] + "\n" + json.dumps(e["replay"], sort_keys=True, separators=(",", ":"),
                                                                 ensure_ascii=False)).encode())[:16]
                    if rid != e["id"]:
                        raise Failure(f"{path}: kept case {e['id']} does not match its replay data")
                    if (e["property"], e["id"]) not in passed:
                        raise Failure(f"simulation record {sha[:12]} did not replay and pass kept case {e['id']} of {path}")
                    n += 1
        if n:
            self.ok(f"every simulation record replayed and passed the {n} saved cases its claim keeps")

    def head_records(self, summary, doc):
        """With --repo: claims.json lists every record directory committed at the head."""
        out = git(self.args.repo, "ls-tree", "-r", "--name-only", "--full-tree", summary["head"], "--",
                  ".vibecheck/evidence", ".vibecheck/retired").decode().split("\n")
        live = {"/".join(p.split("/")[:4]) for p in out if p.count("/") >= 4 and p.startswith(".vibecheck/evidence/")}
        stray = {p for p in out if p.startswith(".vibecheck/evidence/") and p.count("/") < 4}
        retired = {"/".join(p.split("/")[:4]) for p in out if p.count("/") >= 4 and p.startswith(".vibecheck/retired/")}
        dirs = live | stray | retired
        found = {r["found_at"] for r in doc["records"]}
        if dirs != found:
            raise Failure("claims.json does not list every evidence record committed at the head")
        for r in doc["records"]:
            if r.get("retired") is not None:
                try:
                    text = git(self.args.repo, "show", f"{summary['head']}:{r['found_at']}/retired.txt")
                    reason = text.decode(errors="replace").strip()
                except Failure:
                    reason = None
                if reason != r["retired"]["reason"]:
                    raise Failure(f"claims.json gives {r['found_at']} another reason than its retired.txt")
            if r.get("unchecked_record"):
                data = git(self.args.repo, "show", f"{summary['head']}:{r['found_at']}/record.json")
                if sha256(data) != r["unchecked_record"]:
                    raise Failure(f"the record the pack copied for {r['found_at']} is not the one committed there")
        self.ok(f"claims.json lists all {len(dirs)} claim records committed at the head")

    def statements(self, public, accepted):
        for sha, b in accepted.items():
            subjects = [{"gitTree": b["subject"]["tree_hash"]}, {"gitCommit": b["subject"]["head_commit"]}]
            for kind in ("run", "test-result", "provenance"):
                rel = f"attestations/{sha}.{kind}.dsse.json"
                _, st = open_envelope(load_canonical(self.read(rel), rel), public, rel)
                digests = [s["digest"] for s in st["subject"]]
                if kind == "provenance":
                    if digests != [{"sha256": sha}]:
                        raise Failure(f"{rel} is not about record {sha}")
                elif digests != subjects:
                    raise Failure(f"{rel} names different code than record {sha}")
                if kind == "run" and st["predicate"]["attestation"] != b:
                    raise Failure(f"{rel} does not carry record {sha} unchanged")
                if kind == "test-result":
                    want = {"pass": ("PASSED", "WARNED"), "fail": ("FAILED",)}[b["result"]]
                    if st["predicate"]["result"] not in want:
                        raise Failure(f"{rel} says {st['predicate']['result']} but the record says {b['result']}")
        self.ok(f"{3 * len(accepted)} signed statements (in-toto) match their records")

    def commits(self, accepted, rejected):
        data = load_canonical(self.read("commits.json"), "commits.json")
        statuses = {}
        ledger = self.ledger_keys()
        def outcome(sha, b):
            r = self.receipts.get(sha)
            if r and ledger is not None and r[0] in ledger and r[2] and r[2]["outcome"] == "disagrees":
                return "fail"  # the ledger re-ran it and got a different answer
            return b["result"]
        for a in data["accepted"]:
            mine = self.failed_attempts.get(a["bundle"], 0)
            said = a.get("failed_rerun_attempts", 0)
            if said < mine and not self.args.ledger_key:
                self.bad(f"pack says record {a['bundle'][:12]} had {said} failed re-run attempts; this check finds {mine}")
            elif said != mine:
                self.notes.append(f"note: record {a['bundle'][:12]}: pack says {said} failed re-run attempts, "
                                  f"this check finds {mine} with the team server keys you pinned")
        for c in data["commits"]:
            runs = [outcome(sha, b) for sha, b in accepted.items() if b["subject"]["tree_hash"] == c["tree"]]
            passed = any(r == "pass" for r in runs)
            failed = any(r == "fail" for r in runs)
            mine = {(True, False): "verified", (True, True): "inconsistent",
                    (False, True): "failed", (False, False): "no-evidence"}[(passed, failed)]
            statuses[c["commit"]] = mine
            if c["status"] == "verified" and mine != "verified":
                self.bad(f"pack says commit {c['commit'][:12]} is verified; this check finds {mine}")
            elif c["status"] != mine:
                self.notes.append(f"note: commit {c['commit'][:12]}: pack says {c['status']}, this check finds {mine}")
        for r in data["rejected"]:
            if r["bundle"] in accepted:
                self.notes.append(f"note: record {r['bundle'][:12]} was not counted by the exporter; it checks out here")
        verified = sum(1 for s in statuses.values() if s == "verified")
        self.ok(f"{verified} of {len(statuses)} commits have a passed record for their exact code (recomputed)")
        return data, statuses

    def repo(self, data):
        summary = load_canonical(self.read("summary.json"), "summary.json")
        repo = self.args.repo
        listed = [c["commit"] for c in data["commits"]]
        actual = git(repo, "rev-list", "--reverse", "--topo-order", f"{summary['base']}..{summary['head']}").decode().split()
        if actual != listed:
            raise Failure("the pack's commit list is not exactly base..head in this repo")
        for c in data["commits"]:
            if attested_tree(repo, c["commit"]) != c["tree"]:
                raise Failure(f"commit {c['commit'][:12]} does not hold the code the pack lists for it")
        self.ok(f"every commit in {summary['base'][:12]}..{summary['head'][:12]} is listed, with the code git has for it")

    def controls(self, accepted, data, statuses):
        doc = load_canonical(self.read("controls.json"), "controls.json")
        counted = [b for b in accepted.values() if b["subject"]["tree_hash"] in {c["tree"] for c in data["commits"]}]
        keys = self.producer
        if keys is None:
            listed = load_canonical(self.read("summary.json"), "summary.json").get("producer_key_ids") or []
            keys = set(listed) if listed else None
            if keys is not None:
                self.notes.append("note: producer keys taken from the pack itself; pass --producer-key to choose them yourself")
        pinned = keys is not None and bool(counted) and all(b["signature"]["key_id"] in keys for b in counted)
        facts = {
            "every_change_verified": bool(statuses) and all(s == "verified" for s in statuses.values()),
            "no_config_change": all(not b["change"]["config_changed"] for b in counted),
            "producer_key_pinned": pinned,
            "human_approval_recorded": False,
        }
        ledger = self.ledger_keys()
        shas = [sha for sha, b in accepted.items() if b in counted]
        good = [self.receipts[s] for s in shas if s in self.receipts and ledger is not None and self.receipts[s][0] in ledger]
        facts["countersigned"] = bool(shas) and len(good) == len(shas)
        facts["independently_re_run"] = facts["countersigned"] and all(
            "re_ran" in r[1] and r[2] is not None and r[2]["outcome"] == "agrees" for r in good)
        claim_doc, records, unchecked = self.claim_records
        def run_shown(b):
            c = b.get("claims") or {}
            if c.get("evidence") != "shown":
                return False
            entries = c["new"] + c["kept"]
            # Retired records that say broken still break; nothing else retired counts.
            if any(breaks(r, e) for r in records.values() for e in entries):
                return False
            # A live record that does not check out might say broken, unless it says (unchecked) it is
            # about a claim defined at this code with another wording or other dependencies.
            here = {e["id"]: (e["claim_sha256"], e["deps_sha256"]) for e in entries}
            for _, loose in unchecked:
                if loose is None or loose[0] not in here or here[loose[0]] == (loose[1], loose[2]):
                    return False
            live = [r for sha, r in records.items() if sha not in self.retired]
            for k in c["kept"]:
                if k["id"] in old_cases_only(c):
                    d = claim_doc["definitions"].get(k["claim_sha256"])
                    if d is None or not clears(live, k, d, b):
                        return False
            return True
        facts["behavior_claims"] = facts["every_change_verified"] and all(
            run_shown(b) for b in counted if b["result"] == "pass")
        order = {"not_shown": 0, "partial": 1, "supported": 2}
        for name, claimed in doc["facts"].items():
            if claimed and not facts.get(name, False):
                self.bad(f"pack claims '{name}', which this check cannot confirm")
        for c in doc["controls"]:
            mine = c["ceiling"] if all(facts.get(f, False) for f in c["needs"]) else "not_shown"
            if order[c["level"]] > order[mine] or order[c["level"]] > order[c["ceiling"]]:
                self.bad(f"control {c['framework']} {c['id']!r}: pack says {c['level']}, this check finds {mine}")
            if not c["does_not_show"]:
                self.bad(f"control {c['id']!r} does not say what it does not show")
        shown = sum(1 for c in doc["controls"] if c["level"] == "supported")
        partial = sum(1 for c in doc["controls"] if c["level"] == "partial")
        rest = len(doc["controls"]) - shown - partial
        parts = [f"{n} {word}" for n, word in ((shown, "shown"), (partial, "partly shown"), (rest, "not shown")) if n]
        self.ok(f"{len(doc['controls'])} control results recomputed ({', '.join(parts)}); report.md says why")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("pack")
    ap.add_argument("--exporter-key", help="base64 ed25519 key the manifest must be signed by")
    ap.add_argument("--producer-key", action="append", help="base64 ed25519 key; only records it signed count")
    ap.add_argument("--ledger-key", action="append", help="base64 ed25519 team server key; only its receipts count")
    ap.add_argument("--repo", help="a clone of the repository, to check commits and their code")
    args = ap.parse_args()
    _self_test()
    producer = None
    if args.producer_key:
        producer = {sha256(b64(k)) for k in args.producer_key}
    ch = Checker(args.pack, args)
    ch.producer = producer
    ch.receipts = {}
    ch.failed_attempts = {}
    try:
        public = ch.manifest()
        accepted, rejected = ch.bundles(producer)
        ch.statements(public, accepted)
        data, statuses = ch.commits(accepted, rejected)
        ch.claim_records = ch.records()
        if args.repo:
            ch.repo(data)
            ch.head_records(load_canonical(ch.read("summary.json"), "summary.json"), ch.claim_records[0])
            ch.replays(ch.claim_records[0], ch.claim_records[1])
        else:
            ch.notes.append("note: without --repo, that each commit id holds the listed code is not checked")
        ch.controls(accepted, data, statuses)
    except (Failure, OSError, KeyError, TypeError, ValueError) as e:
        print("\n".join(ch.notes))
        print(f"INVALID: {e}")
        return 1
    if ch.problems:
        print("\n".join(ch.notes))
        for p in ch.problems:
            print(f"INVALID: {p}")
        return 1
    print("VALID: every signature, hash and recomputed result in this pack checks out")
    print("\n".join(ch.notes))
    return 0


if __name__ == "__main__":
    sys.exit(main())
