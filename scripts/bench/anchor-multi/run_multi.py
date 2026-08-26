# -*- coding: utf-8 -*-
"""anchor-multi 主驱动。

零 Rust 改动:复用 anchor-syn 已生成的 6 份语料(也就不必重跑防泄漏),
只换模型重新排序。

用法:
    python3 run_multi.py [--suite-dir DIR] [--runs-dir DIR] [--models e5,bge,qwen]
                         [--stub] [--no-timing]
"""
import argparse
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import backends as B          # noqa: E402
import calib                  # noqa: E402
import lab                    # noqa: E402
import pooling_gate           # noqa: E402
import rank as R              # noqa: E402
import timing as T            # noqa: E402
import verdict_multi as V     # noqa: E402
from profiles import PROFILES, REAL_KEYS   # noqa: E402


def find_root(start=None):
    d = os.path.abspath(start or HERE)
    while True:
        if os.path.isfile(os.path.join(d, "Cargo.toml")) and \
           os.path.isdir(os.path.join(d, "crates")):
            return d
        nd = os.path.dirname(d)
        if nd == d:
            return None
        d = nd


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite-dir")
    ap.add_argument("--runs-dir")
    ap.add_argument("--models", default=",".join(REAL_KEYS))
    ap.add_argument("--model-root")
    ap.add_argument("--out")
    ap.add_argument("--calib-key", default="e5",
                    help="拿哪个模型去对 Rust transcript 校准。默认 e5"
                         "(Rust 侧目前只接了 e5)。改它只为在 fixture 里验这条线。")
    ap.add_argument("--stub", action="store_true",
                    help="用确定性哈希跑通整条链(无权重时验逻辑)。结论无效。")
    ap.add_argument("--no-timing", action="store_true")
    a = ap.parse_args()

    root = find_root()
    suite_dir = a.suite_dir or (os.path.join(root, "target", "retrieval_lab_syn") if root else None)
    runs_dir = a.runs_dir or (os.path.join(suite_dir, "runs") if suite_dir else None)
    model_root = a.model_root or (os.path.join(root, "models") if root else None)

    if not suite_dir or not os.path.isdir(suite_dir):
        print("FATAL: 找不到语料目录。先跑 anchor-syn/run_syn.sh,或用 --suite-dir 指定。",
              file=sys.stderr)
        return 2

    keys = ["stub"] if a.stub else [k.strip() for k in a.models.split(",") if k.strip()]
    if a.stub:
        print("⛔ STUB 模式:确定性哈希,不是语义。只验逻辑,结论无效。\n")

    # ---- 语料 ----
    suites = {}
    for arm in V.ARMS:
        p = os.path.join(suite_dir, "suite_%s.json" % arm)
        if not os.path.isfile(p):
            print("FATAL: 缺语料 %s" % p, file=sys.stderr)
            return 2
        suites[arm] = R.load_suite(p)
    print("语料      : %s (%d 臂)" % (suite_dir, len(suites)))
    mems0, probes0, _ = suites["w0_base"]
    print("记忆/题目 : %d 条记忆, %d 道题(其中该答 %d 道)"
          % (len(mems0), len(probes0), len(R.answerable(probes0))))

    # ---- 池化/维度闸 ----
    print("\n=== 1/5 池化 + 维度闸(拿盘上的 1_Pooling 验 profile) ===")
    profs = []
    for k in keys:
        p = PROFILES.get(k)
        if p is None:
            print("  ⛔ 未知模型 key: %s" % k)
            return 2
        try:
            status, detail = pooling_gate.verify(p, model_root or "")
            print("  %s %-24s %s" % ("✅" if status == "ok" else "⚠ ", p.name, detail))
            profs.append(p)
        except pooling_gate.PoolingMismatch as e:
            print("  ⛔ %s: %s" % (p.name, e))
            return 1
        except Exception as e:
            print("  ⚠  %s 跳过(目录/文件问题): %s" % (p.name, e))

    if not profs:
        print("FATAL: 没有可用模型", file=sys.stderr)
        return 2

    # ---- 逐模型跑 ----
    results, timings = {}, []
    for p in profs:
        print("\n=== 2/5 %s ===" % p.name)
        try:
            inner = B.build(p, model_root or "")
        except Exception as e:
            print("  ⛔ 加载失败,跳过: %s" % e)
            continue
        print("  加载耗时 %.2f s" % inner.load_seconds)
        bk = B.CachedBackend(inner)

        hits, hits3, ranked_by_arm = {}, {}, {}
        for arm in V.ARMS:
            mems, probes, _ = suites[arm]
            t0 = time.perf_counter()
            ranked = R.rank_all(bk, mems, probes)
            h = R.hit_at_k(ranked, probes)
            hits[arm] = h[1]
            hits3[arm] = h[3]
            ranked_by_arm[arm] = ranked
            print("  %-12s hit@1 %5.1f%%  hit@3 %5.1f%%   (%.1fs)"
                  % (arm, h[1], h[3], time.perf_counter() - t0))
        print("  向量缓存命中 %d / 计算 %d" % (bk.hits, bk.misses))

        results[p.key] = {"name": p.name, "hits": hits, "hits3": hits3,
                          "profile": p, "ranked": ranked_by_arm,
                          "load_s": inner.load_seconds}

        if not a.no_timing:
            sample = [m[1] for m in suites["w1_anchor"][0]]
            try:
                results[p.key]["timing"] = T.measure(inner, sample, is_query=False)
            except Exception as e:
                print("  ⚠ 耗时测量失败: %s" % e)

    if not results:
        print("FATAL: 没有任何模型跑成功", file=sys.stderr)
        return 2

    # ---- M0 校准闸(只对 e5,因为 Rust 侧只有 e5) ----
    print("\n=== 3/5 M0 校准闸 ===")
    calib_ok = None
    ck = a.calib_key
    if ck in results and runs_dir and os.path.isdir(runs_dir):
        runs = calib.find_runs(runs_dir)
        rows = []
        for arm in V.ARMS:
            if arm not in runs:
                print("  ⚠ 缺 Rust 运行记录: %s" % arm)
                continue
            run, err = lab.parse(runs[arm])
            if err:
                print("  ⚠ %s 解析失败: %s" % (arm, err))
                continue
            py = results[ck]["ranked"][arm]
            dis, md, pairs, ncom = calib.compare(run["sims"], py)
            mems, probes, _ = suites[arm]
            # Rust 侧的 hit@1 只在它印全了题的情况下才算,少一道就不算 ——
            # 拿残缺的 transcript 算出来的 hit@1 会凭空偏高,那比不算更糟。
            need = [p["id"] for p in R.answerable(probes)]
            if all(pid in run["sims"] for pid in need):
                rh = R.hit_at_k(run["sims"], probes)[1]
            else:
                rh = None
                print("  ⚠ %s 的 transcript 少了 %d 道该答题 => 不比 hit@1"
                      % (arm, sum(1 for pid in need if pid not in run["sims"])))
            rows.append((arm, dis, md, pairs, ncom, rh, results[ck]["hits"][arm]))
        if rows:
            calib_ok, text = calib.verdict(rows)
            print(text)
        else:
            print("  ⚠ 没有可用的 Rust 运行记录 => 校准闸**没跑**。")
    else:
        print("  ⚠ 没有 %s 的结果或没有 runs 目录 => 校准闸**没跑**。" % ck)
        print("     多模型对比在未校准的情况下只能当探索,不能当结论。")

    # ---- 判读 ----
    print("\n=== 4/5 判读 ===")
    if calib_ok is False:
        print("⛔⛔ 校准闸不过 —— 按规则不打印 M1/M2。")
        print("    在台架本身没被证明可信之前,比较模型是没有意义的。")
        return 1
    slim = {k: {"name": v["name"], "hits": v["hits"], "hits3": v["hits3"]}
            for k, v in results.items()}
    print(V.report(slim))

    # ---- 成本/收益 ----
    print("\n=== 5/5 成本 / 收益 ===")
    rows = []
    for k, v in results.items():
        if "timing" in v:
            rows.append((v["profile"], v["load_s"], v["timing"], v["hits"]["w1_anchor"]))
    if rows:
        print(T.fmt_table(rows))
    else:
        print("  (未测耗时)")

    out = a.out or os.path.join(suite_dir, "multi_results.json")
    with open(out, "w", encoding="utf-8") as f:
        json.dump({
            "stub": a.stub,
            "calib_ok": calib_ok,
            "models": {k: {"name": v["name"], "hits": v["hits"], "hits3": v["hits3"],
                           "load_s": v["load_s"], "timing": v.get("timing")}
                       for k, v in results.items()},
        }, f, ensure_ascii=False, indent=2)
    print("\n[written] %s" % out)
    print("MULTI-DONE")
    return 0


if __name__ == "__main__":
    sys.exit(main())
