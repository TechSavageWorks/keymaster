#!/usr/bin/env python3
"""Compares two take-apart runs, the version before and the new one.

    CASES=apart Keymaster --review before model.stl ...   (the version before)
    CASES=apart Keymaster --review after  model.stl ...   (the new one)
    scripts/compare_apart.py before/review.tsv after/review.tsv

Fails when a model got worse, or when a click takes something else than on the whole model.
"""

import re
import sys
from collections import defaultdict

BAD = ("OPEN", "VOLUME", "FLECKS", "LOOSE", "CRUMBS", "OVERLAP", "CATCHES", "STUCK-SAID", "FEATHER", "ROUGH", "OUT", "JAGGED", "NOKEY", "SKIN", "REFUSED", "PANIC")


def read(path):
    """By model: clicks asked and changed, the flags of every cut, and which picks had changed."""
    out = defaultdict(lambda: {"asked": 0, "changed": 0, "cuts": {}, "picks": set()})
    for line in open(path, encoding="utf-8"):
        f = line.rstrip("\n").split("\t")
        if len(f) < 6 or f[1] != "apart":
            continue
        m = out[f[0]]
        if f[4] == "SUM":
            n = re.match(r"(\d+) of (\d+) spots", f[5])
            m["changed"] += int(n[1])
            m["asked"] += int(n[2])
        elif f[4] == "PICK":
            m["picks"].add(f[2])
        elif f[4] != "NOTE":
            m["cuts"][f[2]] = {x for x in f[4].split(",") if x in BAD}
    return out


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    before, after = read(sys.argv[1]), read(sys.argv[2])
    worse = False
    for name in sorted(after):
        b, a = before[name] if name in before else None, after[name]
        was = f"{b['changed']} of {b['asked']}" if b else "not run"
        print(f"{name}: clicks that changed {was}, now {a['changed']} of {a['asked']}")
        worse |= a["changed"] > 0 or a["asked"] == 0
        # Another part was cut off where the pick had changed, so those say nothing about the cut.
        same = [k for k in a["cuts"] if b and k in b["cuts"] and k not in b["picks"] and k not in a["picks"]]
        new = {k: a["cuts"][k] - b["cuts"][k] for k in same}
        gone = sum(1 for k in same if b["cuts"][k] - a["cuts"][k])
        up = [k for k in same if new[k]]
        flagged = sum(1 for k in a["cuts"] if a["cuts"][k])
        print(f"  {len(a['cuts'])} cuts, {flagged} flagged; of {len(same)} that were the same before, {len(up)} got a new flag and {gone} lost one")
        for k in up:
            worse = True
            print(f"    WORSE {k}: {', '.join(sorted(new[k]))}")
    missing = sorted(set(before) - set(after))
    if missing:
        print("Not run again:", ", ".join(missing))
    if worse or missing or not after:
        sys.exit("Look at every line that changed or is worse before a release.")


if __name__ == "__main__":
    main()
