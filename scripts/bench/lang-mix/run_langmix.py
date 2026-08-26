#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""跑测驱动。⭐ 零 Rust 改动：直接复用 anchor-multi 的 backends / rank /
pooling_gate / profiles，只换语料 —— 跑法、池化闸、模型 profile 全部沿用
已验证的那一套。

用法：
    python3 make_langmix.py                  # 先造语料
    python3 run_langmix.py --models e5,bge
    python3 run_langmix.py --only V          # 只跑词表组
    python3 run_langmix.py --stub            # ⛔ 只验逻辑，结论无效

⛔ 组 V 与组 L 是**两个不同的文档宇宙**，本脚本分别建索引、分别报数，
   报表里那条横线不许跨。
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

import verdict_lang as V                                   # noqa: E402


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
    ap.add_argument("--models", default=None)
    ap.add_argument("--model-root")
    ap.add_argument("--out")
    ap.add_argument("--only", choices=["V", "L", "both"], default="both")
    ap.add_argument("--stub", action="store_true")
    a = ap.parse_args()

    import backends as B
    import pooling_gate
    import rank as R
    from profiles import PROFILES, REAL_KEYS

    root = find_root()
    suite_dir = a.suite_dir or (os.path.join(root, "target", "lang_mix")
                                if root else None)
    model_root = a.model_root or (os.path.join(root, "models") if root else None)
    if not suite_dir or not os.path.isdir(suite_dir):
        print("FATAL: 找不到语料目录。先跑 make_langmix.py，或用 --suite-dir 指定。",
              file=sys.stderr)
        return 2

    keys = ["stub"] if a.stub else [k.strip() for k in
                                    (a.models or ",".join(REAL_KEYS)).split(",")
                                    if k.strip()]
    if a.stub:
        print("⛔ STUB 模式：确定性哈希，不是语义。只验逻辑，结论无效。\n")

    groups = []
    if a.only in ("V", "both"):
        groups.append(("V", V.V_ARMS))
    if a.only in ("L", "both"):
        groups.append(("L", V.L_ARMS))

    loaded = {}
    for _, arms in groups:
        for arm in arms:
            p = os.path.join(suite_dir, "suite_%s.json" % arm)
            if not os.path.isfile(p):
                print("FATAL: 缺语料 %s" % p, file=sys.stderr)
                return 2
            loaded[arm] = R.load_suite(p)

    for gname, arms in groups:
        mems, probes, _ = loaded[arms[0]]
        n = len(R.answerable(probes))
        print("组 %s: %d 条记忆, %d 道题(该答 %d => 1 题 %.2f 点), %d 臂"
              % (gname, len(mems), len(probes), n,
                 100.0 / max(1, n), len(arms)))
    print("语料: %s" % suite_dir)

    print("\n=== 1/3 池化 + 维度闸 ===")
    profs = []
    gate_lines = []
    for k in keys:
        p = PROFILES.get(k)
        if p is None:
            print("  ⛔ 未知模型 key: %s" % k)
            return 2
        try:
            status, detail = pooling_gate.verify(p, model_root or "")
            print("  %s %-24s %s" % ("✅" if status == "ok" else "⚠ ", p.name, detail))
            # ⛔ 闸门告警必须进**存档文件**，不能只在终端一闪而过 ——
            #    半年后看 report.md 的人不会知道当时池化没验过。
            gate_lines.append((status, p.name, detail))
            profs.append(p)
        except pooling_gate.PoolingMismatch as e:
            print("  ⛔ %s: %s" % (p.name, e))
            return 1
        except Exception as e:
            print("  ⚠  %s 跳过(目录/文件问题): %s" % (p.name, e))
    if not profs:
        print("FATAL: 没有可用模型", file=sys.stderr)
        return 2

    res = {"V": {}, "L": {}}
    cross = {}
    forb = []
    for p in profs:
        print("\n=== 2/3 %s ===" % p.name)
        try:
            inner = B.build(p, model_root or "")
        except Exception as e:
            print("  ⛔ 加载失败，跳过: %s" % e)
            continue
        bk = B.CachedBackend(inner)
        for gname, arms in groups:
            hits, hits3 = {}, {}
            cross.setdefault(p.key, {})
            for arm in arms:
                mems, probes, scope_of = loaded[arm]
                t0 = time.perf_counter()
                ranked = R.rank_all(bk, mems, probes)
                h = R.hit_at_k(ranked, probes)
                hits[arm], hits3[arm] = h[1], h[3]
                print("  [%s] %-11s hit@1 %5.1f%%  hit@3 %5.1f%%   (%.1fs)"
                      % (gname, arm, h[1], h[3], time.perf_counter() - t0))
                if gname == "L":
                    cross[p.key][arm] = V.cross_detail(ranked, probes)
                    # ⛔ 以前 forb 不带模型名，两个模型的行混在一张表里分不开。
                    for pid, fid, rk, xs in V.forbidden_hits(
                            ranked, probes, scope_of):
                        forb.append((p.name, arm, pid, fid, rk, xs))
            res[gname][p.key] = {"name": p.name, "hits": hits, "hits3": hits3}
        print("  向量缓存命中 %d / 计算 %d" % (bk.hits, bk.misses))

    if not (res["V"] or res["L"]):
        print("FATAL: 没有任何模型跑成功", file=sys.stderr)
        return 1

    print("\n=== 3/3 判读 ===\n")
    parts = []
    if res["V"]:
        nv = len(R.answerable(loaded["v0_none"][1]))
        parts.append(V.report_v(res["V"], nv))
    if res["L"]:
        nl = len(R.answerable(loaded["l_none"][1]))
        parts.append(V.report_l(res["L"], nl, cross, forb))
    txt = "\n\n---\n\n".join(parts)
    print(txt)
    if a.stub:
        print("\n⛔ 重申：以上为 STUB 模式产物，数字无语义含义，不得引用。")
    if a.out:
        # ⛔⛔ 2026-08-26 修的一个真 bug：以前 STUB 警告**只 print 到终端，
        #     不写进文件** ⇒ `--stub` 跑出来的 report.md 和真跑的长得一模一样，
        #     存档下来就是一份会骗人的假数据。池化闸的告警同理。
        #     ⇒ 出处信息必须和数字**在同一个文件里**。
        with open(a.out, "w", encoding="utf-8") as f:
            f.write(_provenance(a, keys, suite_dir, model_root, gate_lines))
            f.write(txt + "\n")
        print("\n已写入 %s" % a.out)
    return 0


def _provenance(a, keys, suite_dir, model_root, gate_lines):
    """存档头 —— 数字和它的出处必须待在同一个文件里。"""
    import datetime
    L = ["# lang-mix 报告", ""]
    if a.stub:
        L += ["> ⛔⛔ **STUB 模式产物 —— 数字是确定性哈希，不是语义。**",
              "> 只用来验逻辑，**任何结论都无效，不得引用、不得存档为结果。**", ""]
    L += ["- 生成时间：%s" % datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
          "- 模型：`%s`%s" % (",".join(keys), "（stub）" if a.stub else ""),
          "- 语料目录：`%s`" % suite_dir,
          "- 模型根目录：`%s`" % (model_root or "(默认)"),
          ""]
    if gate_lines:
        L.append("**池化 + 维度闸**：")
        for status, name, detail in gate_lines:
            L.append("- %s `%s` — %s"
                     % ("✅" if status == "ok" else "⚠", name, detail))
        if any(s != "ok" for s, _, _ in gate_lines):
            L += ["",
                  "⚠ 上面带 ⚠ 的模型**池化未经闸门验证**。池化选错（如 cls 用成 "
                  "mean）不会报错，只会安静地出垃圾 —— 表看着完全正常，数字全错。"
                  "⇒ 读它的数之前，先确认**校准臂复现了历史值**（复现本身就是"
                  "池化没错的间接证据）。"]
        L.append("")
    L += ["---", "", ""]
    return "\n".join(L)


if __name__ == "__main__":
    sys.exit(main())
