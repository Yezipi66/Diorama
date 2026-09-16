#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""跑测驱动。⭐ 零 Rust 改动，直接复用 `anchor-multi` 的
backends / rank / pooling_gate / profiles —— 跑法、池化闸、模型 profile
全部沿用已经验过的那一套，⛔ 不在这里重写。

用法：
    python3 make_subj.py                       # 先造语料（含防泄漏闸门）
    python3 run_subj.py --models e5,bge --out report.md
    python3 run_subj.py --stub                 # ⛔ 只验逻辑，结论无效

⭐⭐ 两个口径都会跑：
    scoped = 只在 gold 的 home scope 内排 ⇒ **生产口径，主数字**
    open   = 全库一起排 ⇒ 干扰强度参考
理由见 `verdict_subj.py` 文件头。
"""
import argparse
import datetime
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
MULTI = os.path.normpath(os.path.join(HERE, "..", "anchor-multi"))
sys.path.insert(0, HERE)
sys.path.insert(0, MULTI)

import verdict_subj as V                                       # noqa: E402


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


def scope_filtered(ranked, probes, scope_of):
    """把每道题的排序裁到 gold 的 home scope 内。

    ⭐ 直接裁排好的表就行 —— cosine 的相对顺序不会因为删掉几行而变。
    """
    out = {}
    for p in probes:
        home = p.get("home_scope")
        rows = ranked.get(p["id"], [])
        out[p["id"]] = ([r for r in rows if scope_of.get(r[0]) == home]
                        if home else rows)
    return out


def split_cls(probes):
    return ({c: [p for p in probes if p.get("cls") == c] for c in ("A", "B")})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite-dir", default=None)
    ap.add_argument("--models", default=None)
    ap.add_argument("--model-root", default=None)
    ap.add_argument("--out", default=None)
    ap.add_argument("--stub", action="store_true")
    a = ap.parse_args()

    import backends as B
    import pooling_gate
    import rank as R
    from profiles import PROFILES, REAL_KEYS

    root = find_root()
    suite_dir = a.suite_dir or os.path.join(HERE, "out")
    model_root = a.model_root or (os.path.join(root, "models") if root else None)
    if not os.path.isdir(suite_dir):
        print("FATAL: 找不到语料目录 %s。先跑 make_subj.py。" % suite_dir,
              file=sys.stderr)
        return 2

    keys = ["stub"] if a.stub else [k.strip() for k in
                                    (a.models or ",".join(REAL_KEYS)).split(",")
                                    if k.strip()]
    if a.stub:
        print("⛔ STUB 模式：确定性哈希，不是语义。只验逻辑，结论无效。\n")

    loaded = {}
    for arm in V.ARMS:
        p = os.path.join(suite_dir, "suite_%s.json" % arm)
        if not os.path.isfile(p):
            print("FATAL: 缺语料 %s" % p, file=sys.stderr)
            return 2
        loaded[arm] = R.load_suite(p)

    mems, probes0, _ = loaded["s0_base"]
    cls0 = split_cls(probes0)
    n_a, n_b = len(cls0["A"]), len(cls0["B"])
    print("语料：%d 条记忆 / A 类 %d 题 + B 类 %d 题（一题 %.1f 点）/ %d 臂"
          % (len(mems), n_a, n_b, 100.0 / max(1, n_a), len(V.ARMS)))
    print("目录：%s" % suite_dir)

    print("\n=== 1/3 池化 + 维度闸 ===")
    profs, gate_lines = [], []
    for k in keys:
        p = PROFILES.get(k)
        if p is None:
            print("  ⛔ 未知模型 key: %s" % k)
            return 2
        try:
            status, detail = pooling_gate.verify(p, model_root or "")
            print("  %s %-24s %s" % ("✅" if status == "ok" else "⚠ ", p.name, detail))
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

    all_res, verdicts = {}, {}
    for p in profs:
        print("\n=== 2/3 %s ===" % p.name)
        try:
            inner = B.build(p, model_root or "")
        except Exception as e:
            print("  ⛔ 加载失败，跳过: %s" % e)
            continue
        bk = B.CachedBackend(inner)
        per_scope = {"scoped": {"A": {}, "B": {}}, "open": {"A": {}, "B": {}}}
        for arm in V.ARMS:
            am, aprobes, scope_of = loaded[arm]
            t0 = time.perf_counter()
            ranked = R.rank_all(bk, am, aprobes)
            sc = scope_filtered(ranked, aprobes, scope_of)
            byc = split_cls(aprobes)
            for cls in ("A", "B"):
                per_scope["open"][cls][arm] = V.metrics(ranked, byc[cls])
                per_scope["scoped"][cls][arm] = V.metrics(sc, byc[cls])
            m = per_scope["scoped"]
            print("  %-9s A: hit@1 %5.1f%% MRR %.3f | B: hit@1 %5.1f%% MRR %.3f  (%.1fs)"
                  % (arm, m["A"][arm]["h1"], m["A"][arm]["mrr"],
                     m["B"][arm]["h1"], m["B"][arm]["mrr"],
                     time.perf_counter() - t0))
        all_res[p.key] = (p.name, per_scope)
        verdicts[p.key] = V.decide(per_scope["scoped"])[0]
        print("  向量缓存命中 %d / 计算 %d" % (bk.hits, bk.misses))

    if not all_res:
        print("FATAL: 没有任何模型跑成功", file=sys.stderr)
        return 1

    leak_rows = _leak_rows(suite_dir)

    print("\n=== 3/3 判读 ===\n")
    parts = [V.report(name, ps, leak_rows, n_a, n_b)
             for _k, (name, ps) in all_res.items()]
    note = V.cross_model_note(verdicts)
    if note:
        parts.append(note)
    txt = "\n\n---\n\n".join(parts)
    print(txt)
    if a.stub:
        print("\n⛔ 重申：以上为 STUB 模式产物，数字无语义含义，不得引用。")

    if a.out:
        # ⛔⛔ STUB 警告和闸门告警**必须写进文件** —— 历史上真出过这个 bug：
        #     只 print 到终端，存档下来的 report.md 和真跑的长得一模一样。
        with open(a.out, "w", encoding="utf-8") as f:
            f.write(_provenance(a, keys, suite_dir, model_root, gate_lines))
            f.write(txt + "\n")
            if a.stub:
                f.write("\n⛔ 重申：STUB 产物，数字无语义含义，不得引用。\n")
        print("\n已写入 %s" % a.out)
    return 0


def _leak_rows(suite_dir):
    p = os.path.join(suite_dir, "leakguard.json")
    if not os.path.isfile(p):
        return ["⚠ 没找到 `leakguard.json` —— **闸门这一轮没跑过**。"
                "跑 `make_subj.py`（别加 `--skip-leakguard`）后重跑本脚本。"]
    with open(p, encoding="utf-8") as f:
        d = json.load(f)
    rows = []
    for arm, r in d.items():
        rows.append("`%s` → RC=%s（%s）" % (arm, r["rc"], r["tag"]))
        for ln in r.get("rows", []):
            rows.append("  · " + ln)
    return rows


def _provenance(a, keys, suite_dir, model_root, gate_lines):
    L = ["# subject-ref 报告 —— `subject_ref` 该不该进 `embedding_text()`", ""]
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
            L.append("- %s `%s` — %s" % ("✅" if status == "ok" else "⚠", name, detail))
        if any(s != "ok" for s, _, _ in gate_lines):
            L += ["", "⚠ 带 ⚠ 的模型**池化未经闸门验证**。池化选错不会报错，"
                      "只会安静地出垃圾 —— 表看着正常，数字全错。"]
        L.append("")
    L += ["---", "", ""]
    return "\n".join(L)


if __name__ == "__main__":
    sys.exit(main())
