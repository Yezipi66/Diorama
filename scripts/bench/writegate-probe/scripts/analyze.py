#!/usr/bin/env python3
"""Compare write-gate probe runs.

Reads one `cargo test -- --nocapture` transcript per variant, keeps only the
REAL-model run (the section after the LAST `SUITE-BEGIN`, since the stub run
prints first), and reports the numbers that decide whether write-side category
anchoring is worth building.

Headline  : rank of M01 for probes A01 and A12 (pristine = 35/38 and 25/38).
Guardrail : whether the edited M01 became a "magnet" that intrudes into the
            top-3 of probes where it is NOT gold. A variant that fixes A01 by
            polluting ten other probes is a regression, not a win.
"""

import pathlib
import re
import statistics as st
import sys

SIM_RE = re.compile(r"SUITE-SIM set=(\S+) id=(\S+) ranked=\[(.*)\]")
PROBE_RE = re.compile(r"SUITE-PROBE set=(\S+) id=(\S+) empty=(\S+) gold=\[(.*?)\]")
END_RE = re.compile(r"SUITE-END.*order_pass=(\d+)/(\d+)")
TARGET = "M01"


def parse(path):
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    begins = [i for i, l in enumerate(lines) if "SUITE-BEGIN" in l]
    if not begins:
        return None
    tail = lines[begins[-1]:]
    label = "?"
    m = re.search(r"label=(\S+)", tail[0])
    if m:
        label = m.group(1)
    else:
        m = re.search(r"label=(\S+)", "\n".join(tail[:40]))
        if m:
            label = m.group(1)

    # HARD GATE. The stub backend is a deterministic hash, NOT a model. Its
    # numbers look plausible and mean nothing. Never, ever fall back to it.
    if len(begins) < 2 or "stub" in label.lower():
        return {"__stub__": True, "label": label, "begins": len(begins)}
    sims, probes, order = {}, {}, None
    for l in tail:
        m = SIM_RE.search(l)
        if m:
            sims[m.group(2)] = [
                (x.split(":")[0], float(x.split(":")[1])) for x in m.group(3).split(",")
            ]
        m = PROBE_RE.search(l)
        if m:
            probes[m.group(2)] = {
                "empty": m.group(3) == "true",
                "gold": re.findall(r'"([^"]+)"', m.group(4)),
            }
        m = END_RE.search(l)
        if m:
            order = (int(m.group(1)), int(m.group(2)))
    if not sims:
        return None
    return {"label": label, "sims": sims, "probes": probes, "order": order}


def rank_of(run, probe, doc):
    ids = [d for d, _ in run["sims"][probe]]
    return ids.index(doc) + 1 if doc in ids else None


def summarize(run):
    sims, probes = run["sims"], run["probes"]
    gold = [p for p in probes if not probes[p]["empty"]]
    empty = [p for p in probes if probes[p]["empty"]]
    out = {}
    for k in (1, 3, 5, 8):
        hit = sum(
            1
            for p in gold
            if all(g in [d for d, _ in sims[p][:k]] for g in probes[p]["gold"])
        )
        out["r@%d" % k] = hit / len(gold) if gold else 0.0
    out["a01"] = rank_of(run, "A01", TARGET) if "A01" in sims else None
    out["a12"] = rank_of(run, "A12", TARGET) if "A12" in sims else None
    # Magnet guard: probes where M01 is NOT gold but sits in top-3.
    out["magnet"] = sorted(
        p
        for p in probes
        if TARGET not in probes[p]["gold"]
        and p in sims
        and TARGET in [d for d, _ in sims[p][:3]]
    )
    # Gate signal: top1 similarity of the expect_empty probes vs the gold ones.
    gt = [sims[p][0][1] for p in gold if p in sims]
    et = [sims[p][0][1] for p in empty if p in sims]
    out["gold_top1_min"] = min(gt) if gt else None
    out["empty_top1_max"] = max(et) if et else None
    out["order"] = run["order"]
    out["n_gold"] = len(gold)
    return out


def main():
    if len(sys.argv) < 2:
        print("usage: analyze.py <out_dir>", file=sys.stderr)
        return 2
    d = pathlib.Path(sys.argv[1])
    files = sorted(d.glob("run_*.txt"))
    if not files:
        print("FATAL: no run_*.txt in %s" % d, file=sys.stderr)
        return 1

    rows = []
    stub = 0
    for f in files:
        run = parse(f)
        name = f.stem.replace("run_", "")
        if run is None:
            print("!! %-14s no SUITE-BEGIN at all in %s" % (name, f.name))
            stub += 1
            continue
        if run.get("__stub__"):
            print(
                "!! %-14s STUB ONLY (SUITE-BEGIN x%d, label=%s) -- real model did not run"
                % (name, run["begins"], run["label"])
            )
            stub += 1
            continue
        rows.append((name, run["label"], summarize(run)))

    if stub:
        print()
        print("=" * 74)
        print("FATAL: %d of %d run(s) produced NO real-model section." % (stub, len(files)))
        print("=" * 74)
        print("The stub backend is a deterministic hash, not an embedding model.")
        print("Its numbers are meaningless. Refusing to print any table.")
        print()
        print("Almost always this means HAREMCORE_E5_SMALL_MODEL_DIR points at a")
        print("path that does not exist (e.g. the placeholder /path/to/models/...).")
        print("Find the real one, then re-run:")
        print("  ls -d ~/*/*e5*small* /opt/*e5*small* 2>/dev/null")
        print("  grep -rn E5_SMALL_MODEL_DIR --include=*.sh --include=*.txt .")
        return 1

    if not rows:
        print("FATAL: no parsable run")
        return 1

    print("=" * 74)
    print("HEADLINE -- rank of %s (lower is better; 38 documents total)" % TARGET)
    print("=" * 74)
    print("%-14s %-10s %-22s %-22s" % ("variant", "backend", "A01 干什么活儿", "A12 钱上面紧不紧张"))
    base = rows[0][2]
    for name, label, s in rows:
        def fmt(cur, ref):
            if cur is None:
                return "n/a"
            if ref is None or cur == ref:
                return "%d / 38" % cur
            d = ref - cur
            return "%d / 38  (%+d 名)" % (cur, d)
        print("%-14s %-10s %-22s %-22s" % (name, label[:10], fmt(s["a01"], base["a01"]), fmt(s["a12"], base["a12"])))

    print()
    print("=" * 74)
    print("WHOLE-SUITE -- did the edit help or hurt everything else")
    print("=" * 74)
    print("%-14s %8s %8s %8s %8s %10s" % ("variant", "r@1", "r@3", "r@5", "r@8", "order"))
    for name, _, s in rows:
        o = "%d/%d" % s["order"] if s["order"] else "n/a"
        print(
            "%-14s %7.1f%% %7.1f%% %7.1f%% %7.1f%% %10s"
            % (name, 100 * s["r@1"], 100 * s["r@3"], 100 * s["r@5"], 100 * s["r@8"], o)
        )

    print()
    print("=" * 74)
    print("GUARDRAIL -- did %s become a magnet (top-3 where it is NOT gold)" % TARGET)
    print("=" * 74)
    for name, _, s in rows:
        n = len(s["magnet"])
        flag = "ok" if n <= len(base["magnet"]) else "WORSE"
        print("%-14s %2d probes  %-6s %s" % (name, n, flag, " ".join(s["magnet"]) or "-"))

    print()
    print("=" * 74)
    print("GATE SIGNAL -- top1_sim separability (gold min must exceed empty max)")
    print("=" * 74)
    for name, _, s in rows:
        gm, em = s["gold_top1_min"], s["empty_top1_max"]
        if gm is None or em is None:
            print("%-14s n/a" % name)
            continue
        print(
            "%-14s gold_min=%.4f  empty_max=%.4f  -> %s"
            % (name, gm, em, "separable" if gm > em else "overlap")
        )

    print()
    print("=" * 74)
    print("READING THE RESULT")
    print("=" * 74)
    print("  A01 climbs into top-8 and GUARDRAIL stays ok")
    print("     -> hypothesis holds; category anchoring alone is enough.")
    print("     -> build the write gate around the winning variant's shape.")
    print("  A01 barely moves in every variant")
    print("     -> hypothesis dead; the gap is not lexical bridging. Save weeks.")
    print("  A01 climbs but GUARDRAIL turns WORSE")
    print("     -> anchoring works but leaks; anchors must be a separate")
    print("        retrieval field, not concatenated into the body.")
    print("  Variants disagree a lot")
    print("     -> the SHAPE matters; that is itself the write-gate spec.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
