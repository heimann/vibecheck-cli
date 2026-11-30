#!/usr/bin/env python3
"""A git merge driver for claims.toml: merges claim by claim, by id.

Usage (git fills these in): claims-merge.py <base> <ours> <theirs>
Writes the merge to <ours> and exits 0, or leaves <ours> alone and exits 1
(a conflict) when both sides changed the same claim or the header
differently, or the result does not parse. Claims new on either side are
kept: ours in order, then theirs. A claim one side removed and the other
left alone is removed. land.sh turns it on for its own cherry-picks;
claims-guard.py still checks the result afterwards.
"""

import re
import sys
import tomllib

ID = re.compile(r'^id\s*=\s*"([^"]+)"\s*$', re.M)


def split(text):
    """(header, [(id, block)]) where each block starts at a [[claim]] line."""
    parts = re.split(r"(?m)^(?=\[\[claim\]\]\s*$)", text)
    header, blocks = parts[0].rstrip("\n"), []
    for b in parts[1:]:
        m = ID.search(b)
        if not m:
            raise ValueError("a [[claim]] has no id line")
        blocks.append((m.group(1), b.rstrip("\n")))
    ids = [i for i, _ in blocks]
    if len(ids) != len(set(ids)):
        raise ValueError("a claim id appears twice")
    return header, blocks


def three_way(base, ours, theirs):
    if ours == theirs or theirs == base:
        return ours
    if ours == base:
        return theirs
    raise ValueError("both sides changed it")


def merge(base_t, ours_t, theirs_t):
    bh, bb = split(base_t)
    oh, ob = split(ours_t)
    th, tb = split(theirs_t)
    header = three_way(bh, oh, th)
    base, theirs = dict(bb), dict(tb)
    out = []
    for cid, block in ob:
        if cid in theirs:
            out.append(three_way(base.get(cid), block, theirs[cid]))
        elif cid in base:
            # Theirs removed it: keep the removal only if ours left it alone.
            if block != base[cid]:
                raise ValueError(f"claim {cid} removed on one side, changed on the other")
        else:
            out.append(block)
    ours_ids = {cid for cid, _ in ob}
    for cid, block in tb:
        if cid in ours_ids:
            continue
        if cid in base:
            if block != base[cid]:
                raise ValueError(f"claim {cid} removed on one side, changed on the other")
            continue
        out.append(block)
    text = "\n\n".join([header] + out) + "\n"
    tomllib.loads(text)
    return text


def main():
    base_p, ours_p, theirs_p = sys.argv[1:4]
    texts = []
    for p in (base_p, ours_p, theirs_p):
        with open(p, encoding="utf-8") as f:
            texts.append(f.read())
    try:
        merged = merge(*texts)
    except (ValueError, tomllib.TOMLDecodeError) as e:
        print(f"claims-merge: {e}; resolve claims.toml by hand", file=sys.stderr)
        sys.exit(1)
    with open(ours_p, "w", encoding="utf-8") as f:
        f.write(merged)


if __name__ == "__main__":
    main()
