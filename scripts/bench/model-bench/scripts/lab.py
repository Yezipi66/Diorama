#!/usr/bin/env python3
"""
lab.py -- 从已有 transcript 离线重算检索策略。不跑模型,不改 Rust。

为什么能这么干:每条 `SUITE-SIM` 行印的是**全部 38 个文档的完整排名和相似度**,
`SUITE-LEX` 印的是词法通道的排序。也就是说一次真跑的产物里,
已经含有重排所需的全部信息 —— scope 过滤、topk 截断、词法融合、
闸门阈值,全都可以在离线重算,**每次 sweep 是毫秒级而不是 20 秒级**。

跑一次模型,能回答几十个策略问题。别再为每个想法重跑一遍 suite。

用法:
    lab.py <transcript.txt> [transcript2.txt ...] --suite <suite.json>
"""
import re
import sys
import json
import pathlib

SIM = re.compile(r"SUITE-SIM set=(\S+) id=(\S+) ranked=\[(.*)\]")
LEX = re.compile(r"SUITE-LEX set=(\S+) id=(\S+) lex_order=\[(.*)\]")
PROBE = re.compile(r"SUITE-PROBE set=(\S+) id=(\S+) empty=(\w+) gold=\[(.*?)\]")
BEGIN = re.compile(r"SUITE-BEGIN label=(\S+)")


def parse(path):
    lines = pathlib.Path(path).read_text(encoding="utf-8", errors="replace").splitlines()
    begins = [i for i, l in enumerate(lines) if "SUITE-BEGIN" in l]
    if not begins:
        return None, "文件里没有 SUITE-BEGIN"
    tail = lines[begins[-1]:]
    m = BEGIN.search(tail[0])
    label = m.group(1) if m else "?"
    # 硬闸:stub 是确定性哈希,不是模型。它的数字看着正常但毫无意义。
    #
    # Rust 的 suite_eval 一次跑两段(stub 在前、real 在后),所以「只有 1 段」
    # 就等于「real 段没生成」—— 上一轮就是这么被骗的,这条闸不能松。
    #
    # 但 model-bench 的 score.py 是纯 Python 打分器,压根没有 stub 阶段,
    # 天生只有 1 段。它必须显式自报 producer=python-scorer 才豁免段数检查;
    # label 含 stub 仍然一律拒绝,对谁都一样。
    py_producer = "producer=python-scorer" in tail[0]
    if "stub" in label.lower():
        return None, "stub 段 (label=%s) -- 真模型没跑" % label
    if len(begins) < 2 and not py_producer:
        return None, "只有 stub 段 (SUITE-BEGIN x%d, label=%s) -- 真模型没跑" % (len(begins), label)
    sims, lex, pr = {}, {}, {}
    for l in tail:
        m = SIM.search(l)
        if m:
            sims[m.group(2)] = [(x.split(":")[0], float(x.split(":")[1]))
                                for x in m.group(3).split(",")]
        m = LEX.search(l)
        if m:
            lex[m.group(2)] = re.findall(r'"([^"]+)"', m.group(3))
        m = PROBE.search(l)
        if m:
            pr[m.group(2)] = {"empty": m.group(3) == "true",
                              "gold": re.findall(r'"([^"]+)"', m.group(4))}
    if not sims:
        return None, "real 段里没有 SUITE-SIM 行"
    return {"label": label, "sims": sims, "lex": lex, "pr": pr}, None


def rank_universe(run, pid, scope_of, primary, use_lex, lex_w, rrf_k=60):
    sem = [d for d, _ in run["sims"][pid]]
    if scope_of:
        sem = [d for d in sem if scope_of.get(d) == primary]
    score = {d: 1.0 / (rrf_k + i) for i, d in enumerate(sem, 1)}
    if use_lex:
        for i, d in enumerate(run["lex"].get(pid, []), 1):
            if scope_of and scope_of.get(d) != primary:
                continue
            score[d] = score.get(d, 0.0) + lex_w / (rrf_k + i)
    return sorted(score, key=lambda d: -score[d])


def score_config(run, scope_of, primary, use_lex, lex_w=1.0):
    hit = {1: 0, 3: 0, 5: 0, 8: 0}
    allg = {1: 0, 3: 0, 5: 0, 8: 0}
    n = 0
    for pid, p in run["pr"].items():
        if p["empty"]:
            continue
        n += 1
        g = set(p["gold"])
        order = rank_universe(run, pid, scope_of, primary, use_lex, lex_w)
        for k in hit:
            if g & set(order[:k]):
                hit[k] += 1
            if g <= set(order[:k]):
                allg[k] += 1
    return hit, allg, n


def gate_table(run, skip=()):
    """闸门:top1_sim 能不能把「该答」和「该沉默」分开。

    skip: 要排除的 probe id(cross-scope 那类语义有争议,不该进主判据)。
    """
    gold, empty = [], []
    for pid, p in run["pr"].items():
        if pid in skip:
            continue
        top1 = run["sims"][pid][0][1]
        (empty if p["empty"] else gold).append((top1, pid))
    gold.sort()
    empty.sort()
    # 扫最优阈值:最大化 (命中 + 正确沉默)
    cands = sorted(set([x for x, _ in gold] + [x for x, _ in empty]))
    curve = []
    for t in cands:
        rec = sum(1 for x, _ in gold if x >= t)
        sil = sum(1 for x, _ in empty if x < t)
        curve.append((t, rec, sil))
    # 两个有意义的工作点,代价完全不同,不存在唯一「最优」:
    #   acc  = 总答对最多       (默认口味)
    #   safe = 零误开火前提下召回最大 (串味/幻觉零容忍)
    acc = max(curve, key=lambda c: c[1] + c[2])
    safe = max([c for c in curve if c[2] == len(empty)] or [None],
               key=lambda c: c[1]) if any(c[2] == len(empty) for c in curve) else None
    return gold, empty, acc, safe


def main():
    args = sys.argv[1:]
    if "--suite" not in args:
        print(__doc__)
        return 2
    i = args.index("--suite")
    suite_path = args[i + 1]
    files = args[:i] + args[i + 2:]
    if not files:
        print(__doc__)
        return 2

    s = json.loads(pathlib.Path(suite_path).read_text(encoding="utf-8"))
    scope_of, primary = {}, s["scopes"]["primary"]["id"]
    for _, sc in s["scopes"].items():
        for d in sc["memories"]:
            scope_of[d["id"]] = sc["id"]

    runs = []
    bad = 0
    for f in files:
        r, err = parse(f)
        name = pathlib.Path(f).stem.replace("run_", "")
        if r is None:
            print("!! %-16s %s" % (name, err))
            bad += 1
            continue
        runs.append((name, r))

    if bad:
        print()
        print("FATAL: %d 份记录不可用。stub 的数字看着正常但毫无意义,拒绝出表。" % bad)
        return 1
    if not runs:
        print("FATAL: 没有可用记录")
        return 1

    # ---------------- 表 1:策略对比 ----------------
    print("=" * 84)
    print("表1  策略对比 -- hit@k = 至少一条 gold 进 top-k;all@k = 全部 gold 都进")
    print("=" * 84)
    for name, run in runs:
        print("\n[%s]  backend=%s" % (name, run["label"]))
        print("  %-30s %7s %7s %7s %7s | %7s" % ("配置", "hit@1", "hit@3", "hit@5", "hit@8", "all@5"))
        print("  " + "-" * 76)
        base = None
        for use_scope, use_lex, cfg in ((0, 0, "纯语义 (现状)"),
                                        (1, 0, "+ scope 过滤"),
                                        (0, 1, "+ 词法 RRF"),
                                        (1, 1, "+ scope + 词法")):
            h, a, n = score_config(run, scope_of if use_scope else None, primary, use_lex)
            row = [100.0 * h[k] / n for k in (1, 3, 5, 8)]
            if base is None:
                base = row
                d = ""
            else:
                d = "  (%+.1f)" % (row[0] - base[0])
            print("  %-30s %6.1f%% %6.1f%% %6.1f%% %6.1f%% | %6.1f%%%s" % (
                cfg, row[0], row[1], row[2], row[3], 100.0 * a[5] / n, d))

    # ---------------- 表 2:词法权重 sweep ----------------
    print()
    print("=" * 84)
    print("表2  词法权重 sweep (含 scope) -- 找有没有稳健平台期;单调下降 = 词法通道是噪声")
    print("=" * 84)
    for name, run in runs:
        print("\n[%s]" % name)
        print("  %-8s %7s %7s %7s" % ("lex_w", "hit@1", "hit@3", "hit@5"))
        for w in (0.0, 0.25, 0.5, 1.0, 2.0, 4.0):
            h, a, n = score_config(run, scope_of, primary, w > 0, w)
            print("  %-8.2f %6.1f%% %6.1f%% %6.1f%%" % (w, 100.0 * h[1] / n,
                                                        100.0 * h[3] / n, 100.0 * h[5] / n))

    # ---------------- 表 3:闸门 ----------------
    print()
    print("=" * 84)
    print("表3  闸门 -- top1_sim 阈值。⚠ expect_empty 题数太少时这个数不可信")
    print("=" * 84)
    # 负例分类(从 note 里的 [category] 前缀读),cross-scope 语义有争议,单列
    cat = {}
    for st in s["sets"]:
        for p in st["probes"]:
            m = re.match(r"\[([a-z-]+)\]", p.get("note") or "")
            if m:
                cat[p["id"]] = m.group(1)
    disputed = {pid for pid, c in cat.items() if c == "cross-scope"}

    for name, run in runs:
        gold, empty, acc, safe = gate_table(run, skip=disputed)
        ns, ng = len(empty), len(gold)
        print("\n[%s]  该答 %d 道 / 该沉默 %d 道" % (name, ng, ns))
        if not gold or not empty:
            # 两边总得都有数据才谈得上阈值。缺一边就说清楚,别崩。
            print("  ⛔ 一侧为空 -- 阈值无从谈起,跳过本表。")
            continue
        print("  该答   top1_sim: %.4f .. %.4f" % (gold[0][0], gold[-1][0]))
        print("  该沉默 top1_sim: %.4f .. %.4f" % (empty[0][0], empty[-1][0]))
        if empty[-1][0] > gold[-1][0]:
            print("  ⛔⛔ 该沉默最高分 %.4f > 该答最高分 %.4f"
                  % (empty[-1][0], gold[-1][0]))
            print("      => 不存在任何 θ 能零误开火(要零误开火就得全部漏答)。")
            print("      => 这不是选代价,是「单一全局相似度阈值」这条路走不通。")
        ov = gold[0][0] <= empty[-1][0]
        print("  区间%s" % ("重叠 -> 不存在无损阈值,只能选代价" if ov else "不重叠 -> 存在无损阈值"))
        print("  θ=%.4f [答对最多]  命中 %d/%d, 正确沉默 %d/%d  (漏答 %d, 误开火 %d)"
              % (acc[0], acc[1], ng, acc[2], ns, ng - acc[1], ns - acc[2]))
        if safe:
            print("  θ=%.4f [零误开火]  命中 %d/%d, 正确沉默 %d/%d  (漏答 %d, 误开火 0)"
                  % (safe[0], safe[1], ng, safe[2], ns, ng - safe[1]))
            print("     ^ 漏答 = 静默失忆(用户说「你怎么不记得了」);误开火 = 串味/瞎编。")
            print("       两种代价不对等,选哪个是产品决定,不是调参。")
        if disputed:
            print("  (已排除 %d 道 cross-scope 争议题:%s)"
                  % (len(disputed), " ".join(sorted(disputed))))
        if ns < 20:
            print("  ⛔ 该沉默只有 %d 道,θ 是在 %d 个点上拟合的 -- 不许写进代码当常量" % (ns, ns))

        # 分类看:哪一类负例最容易骗开闸门
        bycat = {}
        for pid, p in run["pr"].items():
            if not p["empty"]:
                continue
            c = cat.get(pid, "legacy")
            bycat.setdefault(c, []).append((run["sims"][pid][0][1], pid))
        if len(bycat) > 1:
            print("  按类别看该沉默题的 top1_sim(越高越危险):")
            for c in sorted(bycat, key=lambda c: -max(x for x, _ in bycat[c])):
                v = sorted(bycat[c], reverse=True)
                print("    %-14s n=%-3d max=%.4f (%s)  中位=%.4f"
                      % (c, len(v), v[0][0], v[0][1], v[len(v) // 2][0]))

    # ---------------- 表 4:逐题 ----------------
    print()
    print("=" * 84)
    print("表4  逐题名次 (纯语义 / +scope) -- 找谁被 scope 救了,谁两边都救不了")
    print("=" * 84)
    for name, run in runs:
        print("\n[%s]" % name)
        print("  %-6s %-8s %-8s %s" % ("probe", "纯语义", "+scope", ""))
        for pid in sorted(run["pr"]):
            p = run["pr"][pid]
            if p["empty"]:
                continue
            g = set(p["gold"])
            a = rank_universe(run, pid, None, primary, False, 0)
            b = rank_universe(run, pid, scope_of, primary, False, 0)
            ra = min([i for i, d in enumerate(a, 1) if d in g] or [999])
            rb = min([i for i, d in enumerate(b, 1) if d in g] or [999])
            mark = ""
            if ra > 3 >= rb:
                mark = "  <- scope 救回来了"
            elif ra > 8 and rb > 8:
                mark = "  <<< 两边都救不了"
            print("  %-6s %-8s %-8s%s" % (pid, ra, rb, mark))
    return 0


if __name__ == "__main__":
    sys.exit(main())
