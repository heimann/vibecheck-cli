#!/usr/bin/env python3
"""Drives a running payments app with concurrent realistic traffic and polls
GET /api/audit once a second. Prints one JSON summary: observations (audit
polls), violations, requests by outcome. Usage: traffic.py BASE_URL SECONDS"""
import json, random, sys, threading, time, urllib.request, urllib.error

base, seconds = sys.argv[1], float(sys.argv[2])
rng = random.Random(7)
lock = threading.Lock()
outcomes, samples = {}, []
stop = time.time() + seconds

def call(method, path, body=None, headers=None):
    req = urllib.request.Request(base + path, method=method, data=json.dumps(body).encode() if body is not None else None,
                                 headers={"content-type": "application/json", **(headers or {})})
    try:
        with urllib.request.urlopen(req, timeout=10) as r: return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e: return e.code, json.loads(e.read() or b"{}")

def count(k):
    with lock: outcomes[k] = outcomes.get(k, 0) + 1

merchants = [call("POST", "/api/merchants", {"name": f"m{i}"})[1]["id"] for i in range(5)]
charges, keys = [], []
CUR = {"USD": 2, "JPY": 0, "KWD": 3, "EUR": 2}

def fmt(minor, cur):
    e = CUR[cur]; s = str(minor).rjust(e + 1, "0")
    return s if e == 0 else s[:-e] + "." + s[-e:]

def worker(seed):
    r = random.Random(seed)
    while time.time() < stop:
        p = r.random()
        if p < 0.15 and keys:
            m, key, body = r.choice(keys)
            st, _ = call("POST", f"/api/merchants/{m}/charges", body, {"idempotency-key": key})
            count(f"retry {st}")
        elif p < 0.4 or not charges:
            m, cur = r.choice(merchants), r.choice(list(CUR)); amt = fmt(r.randint(1, 50000), cur)
            key = f"k{seed}-{r.randint(0, 10**9)}"
            st, b = call("POST", f"/api/merchants/{m}/charges", {"amount": amt, "currency": cur}, {"idempotency-key": key})
            count(f"charge {st}")
            if st == 201:
                with lock:
                    charges.append((b["id"], b["currency"]))
                    keys.append((m, key, {"amount": amt, "currency": cur}))
        elif p < 0.85:
            cid, cur = r.choice(charges)
            st, _ = call("POST", f"/api/charges/{cid}/refunds", {"amount": fmt(r.randint(1, 20000), cur)})
            count(f"refund {st}")
        else:
            st, _ = call("GET", f"/api/charges/{r.choice(charges)[0]}/refunds"); count(f"list {st}")

threads = [threading.Thread(target=worker, args=(i,)) for i in range(8)]
for t in threads: t.start()
observations, violations = 0, 0
while time.time() < stop:
    st, audit = call("GET", "/api/audit"); observations += 1
    if audit["violations"]:
        violations += len(audit["violations"])
        if len(samples) < 20: samples.extend(audit["violations"][: 20 - len(samples)])
    time.sleep(1)
for t in threads: t.join()
st, audit = call("GET", "/api/audit"); observations += 1; violations += len(audit["violations"])
print(json.dumps({"observations": observations, "violations": violations, "samples": samples,
                  "final_rows": audit["rows"], "requests": dict(sorted(outcomes.items()))}, indent=1))
