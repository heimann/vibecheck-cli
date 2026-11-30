#!/bin/sh
# The `tests` check: `cargo test --workspace --locked`, leaving out each
# integration-test file that a claim in claims.toml runs in full, as
# `cargo test -p <package> --test <name> --locked` on its own or as one step
# of an `&&` chain. verify runs every claim's test on this same code as a
# required step with its own log, so each test still runs once, and running
# those files here too only doubled the time. The list is read from this
# commit's claims.toml every run, so a removed or changed claim puts its file
# back here at once. A file name two packages share is left out only when
# both are claimed. What is left out is printed first, so the log says it.
set -eu
args=$(cargo metadata --locked --no-deps --format-version 1 | python3 -I -c '
import json, re, shlex, sys, tomllib
meta = json.load(sys.stdin)
members = set(meta["workspace_members"])
tests = {}  # test target name -> packages that have one
for p in meta["packages"]:
    if p["id"] in members:
        for t in p["targets"]:
            if t["kind"] == ["test"] and t.get("test", True):
                tests.setdefault(t["name"], set()).add(p["name"])
try:
    with open("claims.toml", "rb") as f:
        claims = tomllib.load(f).get("claim", [])
except FileNotFoundError:
    claims = []
whole = re.compile(r"cargo test -p (\S+) --test (\S+) --locked")
claimed = {}  # name -> packages a claim runs it for
for c in claims:
    run = c.get("test", {}).get("run", "")
    for step in run.split("&&"):
        m = whole.fullmatch(step.strip())
        if m:
            claimed.setdefault(m.group(2), set()).add(m.group(1))
left = sorted(n for n, pkgs in tests.items() if pkgs <= claimed.get(n, set()))
keep = sorted(n for n in tests if n not in left)
print("left to their claims: " + (" ".join(left) or "none"), file=sys.stderr)
print(" ".join("--test " + shlex.quote(n) for n in keep))
')
echo "+ cargo test --workspace --locked --lib --bins $args"
# shellcheck disable=SC2086 # args is a list of --test <name> words
cargo test --workspace --locked --lib --bins $args
echo "+ cargo test --workspace --locked --doc"
cargo test --workspace --locked --doc
