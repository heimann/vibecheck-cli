"""Refuses a landing whose rebase changed claims it did not mean to.

Usage: claims-guard.py <main> <mine-base> <mine-tip> <landed>, each a path to
that commit's claims.toml (an empty file when it has none).

A claim this landing meant to change is one that differs between mine-base
and mine-tip. Every other claim on main must reach the landed result exactly
as main has it, and every claim this landing meant to change must land
exactly as mine-tip has it. Anything else, such as a merge that dropped or
reworded another thread's claim, exits 1 with the claim ids.
"""
import sys
import tomllib


def claims(path):
    with open(path, "rb") as f:
        data = tomllib.load(f)
    out = {}
    for c in data.get("claim", []):
        out[c["id"]] = c
    return out


def main():
    main_c, base_c, tip_c, landed_c = (claims(p) for p in sys.argv[1:5])
    intended = {i for i in base_c.keys() | tip_c.keys() if base_c.get(i) != tip_c.get(i)}
    problems = []
    for i in sorted(main_c.keys() | tip_c.keys() | landed_c.keys()):
        want = tip_c.get(i) if i in intended else main_c.get(i)
        got = landed_c.get(i)
        if got == want:
            continue
        if i in intended:
            problems.append(f"{i}: your change to it did not land as you wrote it")
        elif got is None:
            problems.append(f"{i}: the rebase dropped another thread's claim")
        elif want is None:
            problems.append(f"{i}: the rebase added a claim neither main nor you have")
        else:
            problems.append(f"{i}: the rebase changed another thread's claim")
    for p in problems:
        print(f"land: claims.toml: {p}", file=sys.stderr)
    sys.exit(1 if problems else 0)


main()
