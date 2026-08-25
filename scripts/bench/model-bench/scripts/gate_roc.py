#!/usr/bin/env python3
"""闸门分离度 —— 补 lab.py 表3 的账。不跑模型,只重算已有 transcript。

⛔ 为什么要有这个:
   我在 model-bench 的判读规则里预登记了一条
       「有模型让 empty_max < gold_max ==> 闸门还有救」
   三个新模型全都满足了,但它们的**零误开火点全部只命中 1/30**。
   那条规则只看了 max 的相对位置,**没看这个位置有没有实用价值** ——
   「有一道 gold 恰好比所有负例高」和「闸门能用」是两回事。
   按它下结论会得到一个假捷报。这里换成两个有产品意义的判据。

⭐ 判据一 · AUC = P(随机一道该答题 的 top1_sim > 随机一道该沉默题 的)
   **无量纲,所以可以跨模型比**。相似度绝对值不能比(e5 的 0.89 和
   bge 的 0.71 不是同一把尺),AUC 可以。
     0.50 = 抛硬币   0.80 = 明显有信号   1.00 = 完美可分

⭐ 判据二 · 固定误开火预算下的召回
   产品问的从来不是「有没有完美阈值」,而是
   「我最多容忍误开火 b 道,能记起多少?」

用法: gate_roc.py <transcript ...> --suite <suite.json>
"""
from __future__ import annotations
import sys
import pathlib

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import lab  # noqa: E402  复用已验证过的 parser,不另写一份


def auc(pos, neg):
    """Mann-Whitney。并列算半分。"""
    if not pos or not neg:
        return float("nan")
    w = 0.0
    for p in pos:
        for n in neg:
            w += 1.0 if p > n else (0.5 if p == n else 0.0)
    return w / (len(pos) * len(neg))


def recall_at_budget(gold, empty, budgets=(0, 1, 2, 3, 5)):
    """在「最多误开火 b 道」的约束下,最多能命中几道。"""
    out = []
    cands = sorted(set(gold + empty), reverse=True)
    for b in budgets:
        best = 0
        for t in cands:
            ff = sum(1 for x in empty if x >= t)
            if ff <= b:
                best = max(best, sum(1 for x in gold if x >= t))
        out.append((b, best))
    return out


def main():
    args = [a for a in sys.argv[1:]]
    suite = None
    if "--suite" in args:
        i = args.index("--suite")
        suite = args[i + 1]
        del args[i:i + 2]
    if not args or suite is None:
        print(__doc__)
        return 2

    import json
    sj = json.loads(pathlib.Path(suite).read_text(encoding="utf-8"))
    # 类别从 probe 的 note 里 [xxx] 前缀读,和 lab.py 同一套。
    import re
    cat, disputed = {}, set()
    for s in sj["sets"]:
        for p in s["probes"]:
            m = re.match(r"\s*\[([a-z-]+)\]", p.get("note", "") or "")
            if m:
                cat[p["id"]] = m.group(1)
                if m.group(1) == "cross-scope":
                    disputed.add(p["id"])

    runs = []
    for a in args:
        r, err = lab.parse(a)
        if r is None:
            print("跳过 %s: %s" % (a, err))
            continue
        runs.append((pathlib.Path(a).stem, r))
    if not runs:
        print("没有可用 transcript")
        return 1

    print("=" * 88)
    print("表A  闸门分离度 AUC -- 无量纲,可跨模型比。相似度绝对值不可比,这个可以。")
    print("=" * 88)
    print("  %-22s %8s %10s %12s %12s" %
          ("backend", "总AUC", "adjacent", "referential", "legacy"))
    print("  " + "-" * 70)
    rows = []
    for name, run in runs:
        g, e = [], {}
        for pid, p in run["pr"].items():
            if pid in disputed:
                continue
            s = run["sims"][pid][0][1]
            if p["empty"]:
                e.setdefault(cat.get(pid, "legacy"), []).append(s)
            else:
                g.append(s)
        alle = [x for v in e.values() for x in v]
        row = (name, auc(g, alle),
               auc(g, e.get("adjacent", [])),
               auc(g, e.get("referential", [])),
               auc(g, e.get("legacy", [])))
        rows.append(row + (g, e, alle))
        fmt = lambda v: "   --   " if v != v else "%8.3f" % v   # noqa: E731
        print("  %-22s %s %s %s %s"
              % (name, fmt(row[1]), fmt(row[2])[:10].rjust(10),
                 fmt(row[3]).rjust(12), fmt(row[4]).rjust(12)))
    print()
    print("  ⭐ adjacent 那列才是命门 —— 同一个实体、问的属性不在文本里。")
    print("     referential / legacy 是送分题,总 AUC 会被它们抬高。")

    print()
    print("=" * 88)
    print("表B  固定误开火预算下的召回 -- 「最多误开火 b 道,能记起几道?」")
    print("=" * 88)
    ng, ne = len(rows[0][5]), len(rows[0][7])
    print("  该答 %d 道 / 该沉默 %d 道(已排除 cross-scope %d 道)"
          % (ng, ne, len(disputed)))
    print()
    print("  %-22s %s" % ("backend",
                          "  ".join("b=%-4d" % b for b in (0, 1, 2, 3, 5))))
    print("  " + "-" * 60)
    zero = {}
    for name, _a, _b, _c, _d, g, e, alle in rows:
        rb = recall_at_budget(g, alle)
        zero[name] = dict(rb)[0]
        print("  %-22s %s" % (name,
                              "  ".join("%2d/%-4d" % (v, len(g)) for _, v in rb)))
    print()
    # ⛔ 结论必须从数据算,不许写死。上一版我印了「b=0 那列全是个位数」,
    #    换一份 transcript 就当场变成假话(旧 36 题套件上是 24/30)。
    best = max(zero.values())
    print("  b=0(零误开火)最好的一个: %d/%d" % (best, ng))
    if best < ng * 0.5:
        print("  ⛔ 不到一半 ==> 「零误开火」不是可用工作点,别再围着它调阈值。")
        print("     该看的是 b=2~3 时够不够高。")
    else:
        print("  ⭐ 超过一半 ==> 零误开火在这份数据上还真有戏,值得单独看。")

    print()
    print("=" * 88)
    print("表C  adjacent 负例落在 gold 区间的什么位置(0=gold最低分, 1=gold最高分)")
    print("=" * 88)
    print("  这是形状诊断:整体重叠救不了,长尾几个可以靠判官/规则单独处理。")
    print()
    print("  %-22s %10s %10s %10s %8s" %
          ("backend", "adj中位", "adj最高", "gold跨度", "越界数"))
    print("  " + "-" * 66)
    for name, _a, _b, _c, _d, g, e, alle in rows:
        adj = sorted(e.get("adjacent", []))
        if not adj or not g:
            continue
        lo, hi = min(g), max(g)
        span = hi - lo
        def pos(x):
            return (x - lo) / span if span > 1e-12 else float("nan")
        med = adj[len(adj) // 2]
        over = sum(1 for x in adj if x > hi)
        print("  %-22s %10.2f %10.2f %10.4f %8d"
              % (name, pos(med), pos(adj[-1]), span, over))
    print()
    print("  ⭐ adj中位 越接近 0 越好(负例整体被压到 gold 区间底部)。")
    print("     接近 0.5 = 负例和 gold 混在一起,**形状本身就是坏的**。")
    print("     越界数 = 比最高分 gold 还高的负例个数,>0 则零误开火数学上不可能。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
