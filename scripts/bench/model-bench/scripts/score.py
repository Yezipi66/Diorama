#!/usr/bin/env python3
"""把一份 suite JSON 用指定 backend 跑一遍,输出与 Rust suite_eval 同格式的 transcript。

输出直接喂给 retrieval-lab 的 lab.py —— 判据、口径、表格全部复用,
不为「换模型」另造一套评分标准。

⭐ 词法通道与嵌入模型无关,所以从一份 Rust transcript 原样搬过来(--lex-from),
   这样「+词法 RRF」那几行在三个模型之间才是可比的。不给就不印 LEX 行。

用法:
  score.py --suite <suite.json> --backend e5 --models <models_root>
           --out <transcript.txt> [--lex-from <rust_transcript.txt>] [--threads 4]
"""
from __future__ import annotations
import argparse
import json
import pathlib
import re
import sys
import time
import numpy as np
import backends as B


def load_suite(p):
    s = json.loads(pathlib.Path(p).read_text(encoding="utf-8"))
    docs = []                       # [(id, text, scope_key)]
    for key, sc in s["scopes"].items():
        for m in sc["memories"]:
            docs.append((m["id"], m["text"], key))
    probes = []
    for st in s["sets"]:
        for pr in st["probes"]:
            probes.append((st["id"], pr))
    return docs, probes


def load_lex(path):
    out = {}
    if not path:
        return out
    rx = re.compile(r"SUITE-LEX set=(\S+) id=(\S+) lex_order=\[(.*)\]")
    for line in pathlib.Path(path).read_text(encoding="utf-8",
                                             errors="replace").splitlines():
        m = rx.search(line)
        if m:
            out[m.group(2)] = m.group(3)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite", required=True)
    ap.add_argument("--backend", required=True)
    ap.add_argument("--models", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--lex-from", default=None)
    ap.add_argument("--threads", type=int, default=4)
    a = ap.parse_args()

    docs, probes = load_suite(a.suite)
    lex = load_lex(a.lex_from)
    if lex:
        have = sum(1 for _, pr in probes if pr["id"] in lex)
        print("  词法序: 从 %s 搬来 %d/%d 条" % (pathlib.Path(a.lex_from).name,
                                                have, len(probes)))
    else:
        print("  ⚠ 未提供 --lex-from,不印 LEX 行 ⇒ lab.py 的「+词法」行将等同纯语义")

    t0 = time.perf_counter()
    be = B.build(a.backend, a.models, a.threads)
    load_ms = (time.perf_counter() - t0) * 1000.0
    print("  加载 %-20s dim=%-5d %.0f ms" % (be.name, be.dim, load_ms))

    texts = [t for _, t, _ in docs]
    t0 = time.perf_counter()
    D = be.encode(texts, False)
    doc_ms = (time.perf_counter() - t0) * 1000.0
    if D.shape != (len(docs), be.dim):
        sys.exit("FATAL: 文档矩阵形状 %s,期望 (%d,%d)" % (D.shape, len(docs), be.dim))

    ids = [i for i, _, _ in docs]
    lines = ["SUITE-BEGIN label=%s backend=Python model=%s dim=%d docs=%d probes=%d "
             "producer=python-scorer" % (be.name, be.name, be.dim, len(docs), len(probes))]

    # 预热一次再计时(CPU 首次推理含图优化/线程池启动)
    be.encode([probes[0][1]["query"]], True)
    q_ms = []
    for set_id, pr in probes:
        t0 = time.perf_counter()
        qv = be.encode([pr["query"]], True)[0]
        q_ms.append((time.perf_counter() - t0) * 1000.0)
        sims = D @ qv
        order = np.argsort(-sims, kind="stable")          # 同分按语料原序,与 Rust 一致
        ranked = ",".join("%s:%.4f" % (ids[i], sims[i]) for i in order)
        lines.append("SUITE-SIM set=%s id=%s ranked=[%s]" % (set_id, pr["id"], ranked))
        gold = ", ".join('"%s"' % g for g in pr.get("gold", []))
        lines.append('SUITE-PROBE set=%s id=%s empty=%s gold=[%s] top1=Some("%s") '
                     "top1_sim=%.4f" % (set_id, pr["id"],
                                        "true" if pr.get("expect_empty") else "false",
                                        gold, ids[order[0]], sims[order[0]]))
        if pr["id"] in lex:
            lines.append("SUITE-LEX set=%s id=%s lex_order=[%s]"
                         % (set_id, pr["id"], lex[pr["id"]]))

    q_ms.sort()
    p50, p95 = q_ms[len(q_ms) // 2], q_ms[int(len(q_ms) * 0.95)]
    lines.append("SUITE-TIME load_ms=%.0f docs=%d docs_ms=%.0f per_doc_ms=%.1f "
                 "query_p50_ms=%.1f query_p95_ms=%.1f"
                 % (load_ms, len(docs), doc_ms, doc_ms / len(docs), p50, p95))
    lines.append("SUITE-END label=%s probes=%d/%d" % (be.name, len(probes), len(probes)))

    pathlib.Path(a.out).write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("  文档 %d 条 %.0f ms (%.1f ms/条) | 查询 p50 %.1f ms  p95 %.1f ms"
          % (len(docs), doc_ms, doc_ms / len(docs), p50, p95))
    print("  -> %s" % a.out)


if __name__ == "__main__":
    main()
