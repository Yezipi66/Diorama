#!/usr/bin/env python3
"""
run_body.py -- 「body 写入规范 × 类目锚」6 臂跑测驱动。

⭐ 零 Rust 改动:直接复用 anchor-multi 的 backends / rank / pooling_gate /
   profiles,只换语料。跑法、池化闸、模型 profile 全部沿用已验证的那一套。

用法:
    python3 run_body.py                       # 用默认模型集
    python3 run_body.py --models e5,bge       # 指定模型
    python3 run_body.py --stub                # ⛔ 只验逻辑,结论无效

前置:
    python3 make_bodyvariants.py <base_suite.json> <out_dir>
    for a in ...; do python3 ../anchor-syn/leakguard2.py <base> <out_dir>/suite_$a.json; done
"""
import argparse
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
MULTI = os.path.normpath(os.path.join(HERE, "..", "anchor-multi"))
sys.path.insert(0, HERE)
sys.path.insert(0, MULTI)

import verdict_body as V                       # noqa: E402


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


def split_sets(path, want):
    """把一份 suite 拆成「只含指定 set」的 (mems, probes, scope_of)。"""
    import rank as R
    with open(path, encoding="utf-8") as f:
        s = json.load(f)
    s["sets"] = [st for st in s["sets"] if (st["id"] in want) == True]
    tmp = path + ".__%s.json" % "".join(sorted(want))
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(s, f, ensure_ascii=False)
    try:
        return R.load_suite(tmp)
    finally:
        os.unlink(tmp)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite-dir")
    ap.add_argument("--models", default=None)
    ap.add_argument("--model-root")
    ap.add_argument("--out")
    ap.add_argument("--stub", action="store_true")
    a = ap.parse_args()

    import backends as B
    import pooling_gate
    import rank as R
    from profiles import PROFILES, REAL_KEYS

    root = find_root()
    suite_dir = a.suite_dir or (os.path.join(root, "target", "retrieval_lab_body")
                                if root else None)
    model_root = a.model_root or (os.path.join(root, "models") if root else None)

    if not suite_dir or not os.path.isdir(suite_dir):
        print("FATAL: 找不到语料目录。先跑 make_bodyvariants.py,或用 --suite-dir 指定。",
              file=sys.stderr)
        return 2

    keys = ["stub"] if a.stub else [k.strip() for k in
                                    (a.models or ",".join(REAL_KEYS)).split(",") if k.strip()]
    if a.stub:
        print("⛔ STUB 模式:确定性哈希,不是语义。只验逻辑,结论无效。\n")

    suites, suites_mp = {}, {}
    for arm in V.ARMS:
        p = os.path.join(suite_dir, "suite_%s.json" % arm)
        if not os.path.isfile(p):
            print("FATAL: 缺语料 %s" % p, file=sys.stderr)
            return 2
        suites[arm] = split_sets(p, {"A", "B", "C"})
        mp = split_sets(p, {"D"})
        if R.answerable(mp[1]):
            suites_mp[arm] = mp

    mems0, probes0, _ = suites["b0_base"]
    print("语料      : %s (%d 臂)" % (suite_dir, len(suites)))
    print("老口径    : %d 条记忆, %d 道题(该答 %d 道 => 1 题 %.2f 点)"
          % (len(mems0), len(probes0), len(R.answerable(probes0)),
             100.0 / max(1, len(R.answerable(probes0)))))
    if suites_mp:
        n_mp = len(R.answerable(suites_mp["b0_base"][1]))
        print("D 组多方  : 该答 %d 道 => 1 题 %.1f 点(⛔ 单独报)"
              % (n_mp, 100.0 / max(1, n_mp)))

    print("\n=== 1/3 池化 + 维度闸 ===")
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

    results, mp_results = {}, {}
    for p in profs:
        print("\n=== 2/3 %s ===" % p.name)
        try:
            inner = B.build(p, model_root or "")
        except Exception as e:
            print("  ⛔ 加载失败,跳过: %s" % e)
            continue
        bk = B.CachedBackend(inner)
        hits, hits3, mp_hits = {}, {}, {}
        for arm in V.ARMS:
            mems, probes, _ = suites[arm]
            t0 = time.perf_counter()
            h = R.hit_at_k(R.rank_all(bk, mems, probes), probes)
            hits[arm], hits3[arm] = h[1], h[3]
            line = "  %-14s hit@1 %5.1f%%  hit@3 %5.1f%%" % (arm, h[1], h[3])
            if arm in suites_mp:
                m_mems, m_probes, _ = suites_mp[arm]
                hm = R.hit_at_k(R.rank_all(bk, m_mems, m_probes), m_probes)
                mp_hits[arm] = hm[1]
                line += "   | D组 hit@1 %5.1f%%" % hm[1]
            print(line + "   (%.1fs)" % (time.perf_counter() - t0))
        print("  向量缓存命中 %d / 计算 %d" % (bk.hits, bk.misses))
        results[p.key] = {"name": p.name, "hits": hits, "hits3": hits3}
        if mp_hits:
            mp_results[p.key] = {"name": p.name, "hits": mp_hits}

    if not results:
        print("FATAL: 没有任何模型跑成功", file=sys.stderr)
        return 1

    if mp_results:
        mp_results["_n"] = len(R.answerable(suites_mp["b0_base"][1]))

    print("\n=== 3/3 判读 ===\n")
    txt = V.report(results, mp_results or None)
    print(txt)
    if a.stub:
        print("\n⛔ 重申:以上为 STUB 模式产物,数字无语义含义,不得引用。")
    if a.out:
        with open(a.out, "w", encoding="utf-8") as f:
            f.write(txt + "\n")
        print("\n已写入 %s" % a.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
