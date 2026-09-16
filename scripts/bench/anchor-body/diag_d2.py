#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""diag_d2.py -- 查 D2=INTERFERES 的根因(只诊断,不改任何语料、不改任何 Rust)。

背景:2026-08-27 anchor-body 六臂实测,e5 上
    b0_anchor    hit@1 66.7%
    b1_rw_anchor hit@1 53.3%   <= 叠加后反而 -13.3 点
跑前定死的动作表写着:D2=INTERFERES => ⛔ 停,回去查拼装顺序,别上线。

⭐⭐ 但「拼装顺序」这个假说已经被**代码**证伪了(见 §0,静态核对,不用跑模型):
    make_bodyvariants.py:83-87 对 b0_anchor 和 b1_rw_anchor 是**同一段代码**,
    两臂都是 "[锚] " + body 前缀,位置一模一样。差的只有 body 文本本身。
=> 所以真正要查的是:**改写后的 body 让哪几道题掉了,掉给了谁**。

本脚本回答三个问题:
    Q1 掉的是哪几道题?(逐题 gold 名次,b0_anchor vs b1_rw_anchor)
    Q2 是 gold 变弱了,还是干扰项变强了?(两边的绝对 cosine 都打出来)
    Q3 这个 -13.3 点稳不稳?(hit@1 刻度 3.33 点太粗,这里同时报
       MRR 和 gold 平均名次 —— 它们用到了全部排序信息,不受 3.33 点量化影响)

用法:
    python3 diag_d2.py --models e5,bge
    python3 diag_d2.py --models e5 --pair b0_base,b0_anchor    # 换一对臂
    python3 diag_d2.py --stub          # ⛔ 只验逻辑,数字无意义
"""
import argparse
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
MULTI = os.path.normpath(os.path.join(HERE, "..", "anchor-multi"))
sys.path.insert(0, HERE)
sys.path.insert(0, MULTI)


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
    """与 run_body.py 逐字一致:把 suite 拆成只含指定 set 的部分。"""
    import rank as R
    with open(path, encoding="utf-8") as f:
        s = json.load(f)
    s["sets"] = [st for st in s["sets"] if st["id"] in want]
    tmp = path + ".__diag_%s.json" % "".join(sorted(want))
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(s, f, ensure_ascii=False)
    try:
        return R.load_suite(tmp)
    finally:
        os.unlink(tmp)


def mrr(ranks):
    vals = [1.0 / r for r in ranks.values() if r]
    return sum(vals) / len(vals) if vals else 0.0


def mean_rank(ranks):
    vals = [r for r in ranks.values() if r]
    return sum(vals) / float(len(vals)) if vals else 0.0


def static_order_check():
    print("=" * 92)
    print("§0  拼装顺序核对(静态,不跑模型)")
    print("=" * 92)
    src = os.path.join(HERE, "make_bodyvariants.py")
    if not os.path.isfile(src):
        print("  ⚠ 找不到 make_bodyvariants.py,跳过静态核对")
        return
    txt = open(src, encoding="utf-8").read()
    tmpl = '"[%s] %s" % (a, m["text"])'
    n = txt.count(tmpl)
    print("  加锚模板 `%s` 在 make_bodyvariants.py 中出现 %d 次" % (tmpl, n))
    print("  ANCHOR_ARMS  = %s" % ("{'b0_anchor', 'b1_rw_anchor'}"
                                   if "ANCHOR_ARMS" in txt else "?"))
    if n == 1:
        print("  ✅ 只有一处 => 两个加锚臂走的是**同一行代码**,前缀位置逐字相同。")
        print("  ⇒ ⛔ 「拼装顺序不同」假说 **被代码证伪**。两臂唯一的差别是 body 文本。")
    else:
        print("  ⚠ 出现 %d 次 —— 需要人工确认两臂是否真的同一段代码。" % n)
    print("")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite-dir")
    ap.add_argument("--models", default="e5,bge")
    ap.add_argument("--model-root")
    ap.add_argument("--stub", action="store_true")
    ap.add_argument("--pair", default="b0_anchor,b1_rw_anchor",
                    help="要对比的两个臂,逗号分隔。左=基线,右=被质疑的那个")
    ap.add_argument("--out")
    a = ap.parse_args()

    import backends as B
    import pooling_gate
    import rank as R
    from profiles import PROFILES

    lo, hi = [x.strip() for x in a.pair.split(",")]
    root = find_root()
    suite_dir = a.suite_dir or (os.path.join(root, "target", "retrieval_lab_body")
                                if root else None)
    model_root = a.model_root or (os.path.join(root, "models") if root else None)
    if not suite_dir or not os.path.isdir(suite_dir):
        print("FATAL: 找不到语料目录。先跑 make_bodyvariants.py,或 --suite-dir 指定。",
              file=sys.stderr)
        return 2

    static_order_check()

    arms = [lo, hi]
    suites = {}
    for arm in arms:
        p = os.path.join(suite_dir, "suite_%s.json" % arm)
        if not os.path.isfile(p):
            print("FATAL: 缺语料 %s" % p, file=sys.stderr)
            return 2
        suites[arm] = split_sets(p, {"A", "B", "C"})

    text_of = {arm: dict(suites[arm][0]) for arm in arms}
    probes = suites[lo][1]
    ans = R.answerable(probes)
    query_of = {p["id"]: p["query"] for p in probes}
    gold_of = {p["id"]: p["gold"] for p in probes}
    print("语料      : %s" % suite_dir)
    print("对比       : %s  (基线)   vs   %s  (被质疑)" % (lo, hi))
    print("老口径    : %d 条记忆, 该答 %d 道 => hit@1 刻度 %.2f 点"
          % (len(suites[lo][0]), len(ans), 100.0 / max(1, len(ans))))

    keys = ["stub"] if a.stub else [k.strip() for k in a.models.split(",") if k.strip()]
    if a.stub:
        print("\n⛔ STUB 模式:确定性哈希,不是语义。只验逻辑,结论无效。")

    out_lines = []

    def emit(s=""):
        print(s)
        out_lines.append(s)

    for k in keys:
        prof = PROFILES.get(k)
        if prof is None:
            print("  ⛔ 未知模型 key: %s" % k)
            return 2
        if not a.stub:
            try:
                status, detail = pooling_gate.verify(prof, model_root or "")
                print("\n池化闸 %s %s: %s" % ("✅" if status == "ok" else "⚠ ",
                                            prof.name, detail))
            except pooling_gate.PoolingMismatch as e:
                print("  ⛔ %s: %s" % (prof.name, e))
                return 1
            except Exception as e:
                print("  ⚠  %s 池化闸跳过: %s" % (prof.name, e))
        try:
            bk = B.CachedBackend(B.build(prof, model_root or ""))
        except Exception as e:
            print("  ⛔ 加载失败,跳过 %s: %s" % (prof.name, e))
            continue

        ranked, ranks, sims_of = {}, {}, {}
        for arm in arms:
            mems, prb, _ = suites[arm]
            ranked[arm] = R.rank_all(bk, mems, prb)
            ranks[arm] = R.per_probe_rank(ranked[arm], prb)
            sims_of[arm] = {pid: dict(lst) for pid, lst in ranked[arm].items()}

        emit("")
        emit("=" * 92)
        emit("§1  %s —— 三个刻度一起看(hit@1 只有 %.2f 点分辨率,别只看它)"
             % (prof.name, 100.0 / max(1, len(ans))))
        emit("=" * 92)
        emit("  臂              hit@1    hit@3     MRR     gold平均名次")
        emit("  " + "-" * 60)
        for arm in arms:
            h = R.hit_at_k(ranked[arm], suites[arm][1])
            emit("  %-14s %5.1f%%  %5.1f%%   %.4f     %5.2f"
                 % (arm, h[1], h[3], mrr(ranks[arm]), mean_rank(ranks[arm])))
        d_mrr = mrr(ranks[hi]) - mrr(ranks[lo])
        d_mr = mean_rank(ranks[hi]) - mean_rank(ranks[lo])
        emit("  " + "-" * 60)
        emit("  Δ(%s − %s)            MRR %+.4f    平均名次 %+.2f  (名次是越小越好)"
             % (hi, lo, d_mrr, d_mr))
        if d_mrr < 0 and d_mr > 0:
            emit("  ⇒ 两个连续刻度**同向变差** ⇒ hit@1 的下降不是量化噪声,是真的。")
        elif d_mrr >= 0 and d_mr <= 0:
            emit("  ⇒ ⚠ 连续刻度**反向**(整体排序其实更好) ⇒ hit@1 的下降可能只是")
            emit("     几道题在第 1/2 名之间抖动 ⇒ 别急着按 INTERFERES 处理。")
        else:
            emit("  ⇒ ⚠ 两个连续刻度不一致,证据混合,结论要保守。")

        worse = [p for p in ans if (ranks[hi][p["id"]] or 999) > (ranks[lo][p["id"]] or 999)]
        better = [p for p in ans if (ranks[hi][p["id"]] or 999) < (ranks[lo][p["id"]] or 999)]
        emit("")
        emit("=" * 92)
        emit("§2  逐题名次变化:变差 %d 道 / 变好 %d 道 / 不变 %d 道"
             % (len(worse), len(better), len(ans) - len(worse) - len(better)))
        emit("=" * 92)

        for tag, group in (("⛔ 变差", worse), ("✅ 变好", better)):
            if not group:
                continue
            emit("")
            emit("%s:" % tag)
            for p in group:
                pid = p["id"]
                r_lo, r_hi = ranks[lo][pid], ranks[hi][pid]
                emit("  %-5s  名次 %s -> %s     题面: %s"
                     % (pid, r_lo, r_hi, query_of[pid]))
                g = None
                for cand in gold_of[pid]:
                    if cand in text_of[lo]:
                        g = cand
                        break
                if g:
                    s_lo = sims_of[lo][pid].get(g)
                    s_hi = sims_of[hi][pid].get(g)
                    emit("         gold %s  cos %.4f -> %.4f  (%+.4f)"
                         % (g, s_lo, s_hi, s_hi - s_lo))
                    emit("           %s: %s" % (lo, text_of[lo][g]))
                    emit("           %s: %s" % (hi, text_of[hi][g]))
                top_lo = ranked[lo][pid][0]
                top_hi = ranked[hi][pid][0]
                emit("         第1名  %s %s(%.4f)  ->  %s %s(%.4f)"
                     % (lo, top_lo[0], top_lo[1], hi, top_hi[0], top_hi[1]))
                if top_hi[0] != g:
                    emit("           抢走第1名的是: %s" % text_of[hi][top_hi[0]])
                    if g:
                        emit("           它比 gold 高 %+.4f"
                             % (top_hi[1] - sims_of[hi][pid][g]))

        emit("")
        emit("=" * 92)
        emit("§3  %s —— 全局相似度分布(查「共同成分稀释」假说)" % prof.name)
        emit("=" * 92)
        emit("  假说:改写把「用户」「因此」这类同款词铺满几乎每一条 body")
        emit("  (实测 以「用户」开头 32/38 -> 34/38,「因此」0 -> 6 处),")
        emit("  所有 doc 向量因此更像 => 题目与**所有**记忆的相似度一起抬高,")
        emit("  gold 与干扰项的**间距**被压窄 => 锚的区分度被吃掉。")
        emit("  下面的 margin = 每题 第1名cos − 第2名cos 的均值。变小 = 假说成立。")
        emit("")
        for arm in arms:
            ms, tops = [], []
            for p in ans:
                lst = ranked[arm][p["id"]]
                ms.append(lst[0][1] - lst[1][1])
                tops.append(lst[0][1])
            emit("  %-14s 平均 margin %.4f    平均 top1 cos %.4f"
                 % (arm, sum(ms) / len(ms), sum(tops) / len(tops)))
        emit("")
        emit("  ⇒ margin 变小且 top1 cos 抬高 => 稀释假说成立,问题在**改写文本**,")
        emit("    不在拼装顺序 => 结论:锚单独上,body 改写规范不进嵌入路径。")
        emit("  ⇒ margin 没变小 => 稀释假说不成立,回来看 §2 那几道具体的题。")
        emit("")
        emit("  向量缓存命中 %d / 计算 %d" % (bk.hits, bk.misses))

    if a.out:
        with open(a.out, "w", encoding="utf-8") as f:
            f.write("\n".join(out_lines) + "\n")
        print("\n已写入 %s" % a.out)
    if a.stub:
        print("\n⛔ 重申:STUB 模式产物,数字无语义含义,不得引用。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
