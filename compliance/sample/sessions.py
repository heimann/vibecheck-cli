"""Gives the sample's first-change review two verified sessions, offline.

Usage: python3 -I sessions.py <verify.py> <review record dir> <author bundle> <producer key file> <ledger key file>

The sample runs without a ledger, so this file stands in for one: it makes
(or reuses) a sample ledger key and issues two session statements with it,
one for the author's run and one for the reviewer, as the ledger's login
does. It signs a copy of the author's run bundle with the author's session,
carries it in the review as a log named in body `author_bundle`, signs the
review with the reviewer's session, and re-signs both with the producer key,
in the order crates/vibecheck-core session.rs gives (session block first,
producer signature last). The new record goes beside the old one, under its
own hash, so the pack holds both: the self-named one, which proves nothing
about who reviewed, and this one. A pack reader counts it as reviewed only
when it pins the sample ledger key, and that key is the sample's own, not a
real ledger's: it shows the shape of the check, not that anyone signed in.
Prints the new record's directory.
"""

import base64
import datetime
import hashlib
import importlib.util
import json
import os
import shutil
import sys

spec = importlib.util.spec_from_file_location("vibecheck_verify", sys.argv[1])
v = importlib.util.module_from_spec(spec)
spec.loader.exec_module(v)


def _compress(pt):
    zinv = v._inv(pt[2])
    x, y = pt[0] * zinv % v.P, pt[1] * zinv % v.P
    return (y | ((x & 1) << 255)).to_bytes(32, "little")


def _expand(seed):
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little")
    a = (a & ((1 << 254) - 8)) | (1 << 254)
    return a, h[32:], _compress(v._mul(a, v.G))


def public(seed):
    return _expand(seed)[2]


def sign(seed, message):
    """Ed25519 (RFC 8032), checked against verify.py's own verifier before use."""
    a, prefix, pub = _expand(seed)
    r = int.from_bytes(hashlib.sha512(prefix + message).digest(), "little") % v.Q
    big_r = _compress(v._mul(r, v.G))
    h = int.from_bytes(hashlib.sha512(big_r + pub + message).digest(), "little") % v.Q
    sig = big_r + ((r + h * a) % v.Q).to_bytes(32, "little")
    assert v.ed25519_verify(pub, message, sig)
    return base64.b64encode(sig).decode()


def envelope(seed):
    pub = public(seed)
    return {"alg": "ed25519", "key_id": v.sha256(pub), "public_key": base64.b64encode(pub).decode(), "sig": ""}


def sign_doc(doc, seed):
    """Producer or ledger signature over the document without `signature`."""
    doc["signature"] = envelope(seed)
    doc["signature"]["sig"] = sign(seed, v.canonical({k: x for k, x in doc.items() if k != "signature"}))


def stamp(t):
    return t.strftime("%Y-%m-%dT%H:%M:%S.") + f"{t.microsecond // 1000:03d}Z"


def statement(ledger, session, session_id):
    now = datetime.datetime.now(datetime.timezone.utc)
    st = {"schema": "vibecheck/session/v0", "session_id": session_id,
          "public_key": base64.b64encode(public(session)).decode(), "key_id": v.sha256(public(session)),
          "team": "sample", "account": session_id, "kind": "agent",
          "issued_at": stamp(now - datetime.timedelta(hours=1)), "expires_at": stamp(now + datetime.timedelta(hours=12)),
          "ledger_id": v.sha256(public(ledger))}
    sign_doc(st, ledger)
    return st


def attach(doc, st, session):
    """session::attach: the session signs the document without `signature` and without `session.sig`."""
    message = {k: x for k, x in doc.items() if k != "signature"}
    message["session"] = {"statement": st}
    doc["session"] = {"statement": st, "sig": sign(session, v.canonical(message))}


def file_bytes(doc):
    return v.canonical(doc) + b"\n"


def main():
    record_dir, bundle_path, producer_file, ledger_file = sys.argv[2:6]
    producer = base64.b64decode(open(producer_file).read().strip())
    if not os.path.exists(ledger_file):
        with open(ledger_file, "w") as f:
            f.write(base64.b64encode(os.urandom(32)).decode() + "\n")
        with open(ledger_file + ".pub", "w") as f:
            f.write(base64.b64encode(public(base64.b64decode(open(ledger_file).read().strip()))).decode() + "\n")
    ledger = base64.b64decode(open(ledger_file).read().strip())
    author, reviewer = os.urandom(32), os.urandom(32)

    bundle = json.load(open(bundle_path))
    bundle.pop("session", None)
    attach(bundle, statement(ledger, author, "sample-author-session"), author)
    sign_doc(bundle, producer)
    bundle_bytes = file_bytes(bundle)

    r = json.load(open(os.path.join(record_dir, "record.json")))
    path = "logs/author-bundle.json"
    # The reviewer already carries the author's bundle when it found one
    # for this code; the signed-in copy replaces it.
    r["logs"] = [l for l in r["logs"] if l["path"] != path]
    r["logs"].append({"path": path, "sha256": v.sha256(bundle_bytes)})
    r["body"]["author_bundle"] = {"log_path": path, "log_sha256": v.sha256(bundle_bytes)}
    r["body"]["author_session"] = "sample-author-session"
    r["body"]["reviewer_session"] = "sample-reviewer-session"
    r["body"]["same_session"] = False
    r["not_proven"] += [v.NOT_PROVEN_PEOPLE, v.NOT_PROVEN_WINDOW]
    attach(r, statement(ledger, reviewer, "sample-reviewer-session"), reviewer)
    sign_doc(r, producer)
    data = file_bytes(r)

    out = os.path.join(os.path.dirname(record_dir.rstrip("/")), v.sha256(data))
    shutil.copytree(record_dir, out, ignore=shutil.ignore_patterns("receipt.json"))
    with open(os.path.join(out, path), "wb") as f:
        f.write(bundle_bytes)
    with open(os.path.join(out, "record.json"), "wb") as f:
        f.write(data)
    print(out)


main()
