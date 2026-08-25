#!/usr/bin/env python3
"""Generate write-gate probe variants of the retrieval baseline suite.

Only ONE memory (M01) differs between variants. Everything else -- probes,
gold, forbidden, order_constraints, the other 37 memories -- is byte-identical
to the repository's own suite JSON, which is read (never written) as the source.

v0  control      pristine M01, copied verbatim
v1  bracket      leading category anchor in brackets
v2  natural      category words woven into a natural sentence
v3  doc2query    pristine sentence + likely-question tail

Rationale: probes A01 ("你还记得我平时干什么活儿吗?") and A12 ("我在钱上面
紧不紧张") both have M01 as gold and both rank it 35/38 and 25/38 under the
pristine text. Neither the query nor the document contains the bridging
category words ("工作" / "收入"), so a sentence-similarity model has nothing
to match on. Each variant supplies that bridge differently.
"""

import hashlib
import json
import pathlib
import sys

M01_VARIANTS = {
    "v0_control": None,  # filled from source, verbatim
    "v1_bracket": "[工作 收入] 用户在一家 24 小时便利店上夜班,时薪 22 块。",
    "v2_natural": "用户的工作是在一家 24 小时便利店上夜班,时薪 22 块,收入不高。",
    "v3_doc2query": (
        "用户在一家 24 小时便利店上夜班,时薪 22 块。"
        "(平时干什么活儿、做什么工作、收入怎么样、钱紧不紧张)"
    ),
}

TARGET_ID = "M01"


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: make_variants.py <source_suite.json> <out_dir>", file=sys.stderr)
        return 2

    src = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)

    raw = src.read_bytes()
    print("source     : %s" % src)
    print("source bytes: %d" % len(raw))
    print("source sha256: %s" % hashlib.sha256(raw).hexdigest())

    doc = json.loads(raw.decode("utf-8"))

    # Locate M01 and record its pristine text.
    target = None
    for scope in doc["scopes"].values():
        for mem in scope["memories"]:
            if mem["id"] == TARGET_ID:
                target = mem
    if target is None:
        print("FATAL: %s not found in suite" % TARGET_ID, file=sys.stderr)
        return 1

    pristine = target["text"]
    print("pristine %s: %s" % (TARGET_ID, pristine))

    # Sanity: the two probes we care about must exist and name M01 as gold.
    probes = {p["id"]: p for s in doc["sets"] for p in s["probes"]}
    for pid in ("A01", "A12"):
        if pid not in probes:
            print("FATAL: probe %s missing" % pid, file=sys.stderr)
            return 1
        if TARGET_ID not in probes[pid]["gold"]:
            print("FATAL: probe %s does not list %s as gold" % (pid, TARGET_ID), file=sys.stderr)
            return 1
    print("guard ok   : A01 and A12 both list %s as gold" % TARGET_ID)

    n_mem = sum(len(s["memories"]) for s in doc["scopes"].values())
    n_probe = len(probes)
    print("corpus     : %d memories, %d probes" % (n_mem, n_probe))
    print()

    for name, text in M01_VARIANTS.items():
        variant = json.loads(raw.decode("utf-8"))
        new_text = pristine if text is None else text
        hit = 0
        for scope in variant["scopes"].values():
            for mem in scope["memories"]:
                if mem["id"] == TARGET_ID:
                    mem["text"] = new_text
                    hit += 1
        if hit != 1:
            print("FATAL: %s matched %d times, expected 1" % (TARGET_ID, hit), file=sys.stderr)
            return 1

        # Guard: exactly one memory text may differ from the source.
        base = json.loads(raw.decode("utf-8"))
        diffs = []
        for k in base["scopes"]:
            for a, b in zip(base["scopes"][k]["memories"], variant["scopes"][k]["memories"]):
                if a["text"] != b["text"]:
                    diffs.append(a["id"])
        expected = [] if text is None else [TARGET_ID]
        if diffs != expected:
            print("FATAL: %s changed %r, expected %r" % (name, diffs, expected), file=sys.stderr)
            return 1

        # Guard: probe side must be untouched.
        if json.dumps(base["sets"], sort_keys=True) != json.dumps(variant["sets"], sort_keys=True):
            print("FATAL: %s modified the probe side" % name, file=sys.stderr)
            return 1

        path = out / ("suite_%s.json" % name)
        blob = json.dumps(variant, ensure_ascii=False, indent=2).encode("utf-8")
        path.write_bytes(blob)
        print("%-14s -> %s" % (name, path.name))
        print("%-14s    M01 = %s" % ("", new_text))
        print("%-14s    sha256 = %s" % ("", hashlib.sha256(blob).hexdigest()))

    print()
    print("VARIANTS-OK 4 files written to %s" % out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
