# -*- coding: utf-8 -*-
"""verdict.py -- 按**跑之前定死的**规则,直接判出结论。

⛔ 为什么要有这个脚本：判读规则如果由我看表得出,我就有空间事后挑口径
   (v3_doc2query 那次翻车就是这个形状)。规则写成代码、在看到数字之前
   就固定下来,数字出来后只能读它的输出。

规则(与 make_synvariants.py docstring / run_syn.sh 尾部说明逐字一致):

  R0 证伪臂  w4_wrong 必须比 w1_anchor 低 >= FALSIFY_MIN 点。
             不低 => 模型没在读锚的含义 => 整个 +23.4 结论作废。
             ⭐ R0 不过时,R1/R2 一律不输出 —— 在废掉的地基上比大小没有意义。
  R1 词敏感  |w2_synA - w1| 与 |w2_synB - w1| 都 < SAME_TOL 点
             => 锚不挑词 => 开放生成即可,不必维护封闭词表。
             否则 => 必须封闭词表,且词表本身要评测过。
  R2 一致性  w3_drift 比 min(w2A, w2B) 低 >= SAME_TOL 点 => 逐条用词不一致有害。
             ⚠ 排序是逐条算 cosine(semantic/mod.rs:106),理论上不该发生;
               真发生了先怀疑我对管道的理解有错。

用法:
    verdict.py <runs_dir> --suite <suite_w0_base.json>
"""
import os
import sys
import pathlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import lab  # noqa: E402

FALSIFY_MIN = 5.0    # 证伪臂至少要掉这么多点
SAME_TOL = 3.0       # "差不多" 的界

NEEDED = ["w0_base", "w1_anchor", "w2_synA", "w2_synB", "w3_drift", "w4_wrong"]


def main():
    argv = sys.argv[1:]
    if "--suite" not in argv or len(argv) < 3:
        print(__doc__)
        return 2
    i = argv.index("--suite")
    suite_path = argv[i + 1]
    runs_dir = (argv[:i] + argv[i + 2:])[0]

    import json
    s = json.loads(pathlib.Path(suite_path).read_text(encoding="utf-8"))
    scope_of, primary = {}, s["scopes"]["primary"]["id"]
    for _, sc in s["scopes"].items():
        for d in sc["memories"]:
            scope_of[d["id"]] = sc["id"]

    got = {}
    for name in NEEDED:
        f = os.path.join(runs_dir, "run_%s.txt" % name)
        if not os.path.exists(f):
            print("FATAL: 缺 %s —— 六臂不全,不给结论。" % f)
            return 1
        r, err = lab.parse(f)
        if r is None:
            print("FATAL: %s 不可用: %s" % (name, err))
            return 1
        h, _, n = lab.score_config(r, None, primary, False)   # 纯语义,主口径
        got[name] = (100.0 * h[1] / n, 100.0 * h[3] / n, n)

    print("=" * 76)
    print("锚词同义敏感度 -- 主口径:纯语义,不加 scope / 不加词法")
    print("=" * 76)
    print("  %-12s %8s %8s   %s" % ("变体", "hit@1", "hit@3", "相对 w1_anchor"))
    print("  " + "-" * 68)
    b1 = got["w1_anchor"][0]
    for name in NEEDED:
        v1, v3, n = got[name]
        d = "" if name == "w1_anchor" else "%+.1f" % (v1 - b1)
        print("  %-12s %7.1f%% %7.1f%%   %s" % (name, v1, v3, d))
    n = got["w0_base"][2]
    step = 100.0 / n
    print()
    print("  答题数 n=%d => hit@1 的最小刻度是 %.2f 点(1 道题)。" % (n, step))
    print("  所以 R0 的 %.1f 点界,实际含义是「至少少答对 %d 道」;"
          % (FALSIFY_MIN, int(FALSIFY_MIN / step) + (0 if abs(
              FALSIFY_MIN / step - round(FALSIFY_MIN / step)) < 1e-9 else 1)))
    print("  R1 的 %.1f 点界 = 「差不到 %d 道」。别把这些数字读得比刻度还细。"
          % (SAME_TOL, int(SAME_TOL / step) + 1))

    base = got["w0_base"][0]
    print()
    print("  w1_anchor 相对无锚基线 w0_base: %+.1f 点" % (b1 - base))

    print()
    print("=" * 76)
    print("按预先定死的规则判读")
    print("=" * 76)

    # ---- R0 证伪臂,先跑,不过就停 ----
    d4 = b1 - got["w4_wrong"][0]
    print()
    print("R0 证伪臂  w4_wrong 比 w1 低 %.1f 点 (要求 >= %.1f)" % (d4, FALSIFY_MIN))
    if d4 < FALSIFY_MIN:
        print()
        print("  ⛔⛔ 结论作废。")
        print("  故意挂错类目的锚,效果和挂对的差不多 =>")
        print("  模型根本没在读锚的**含义**,+%.1f 点另有来源" % (b1 - base))
        print("  (最可能:任何前缀都改变了向量,或长度/格式效应)。")
        print("  不许在这个地基上谈'封闭词表还是开放生成'。回去重查。")
        return 1
    print("  ✅ 挂错类目会掉点 => 模型确实在读锚的含义,下面几条才有意义。")

    # ---- R1 词敏感 ----
    da = got["w2_synA"][0] - b1
    db = got["w2_synB"][0] - b1
    print()
    print("R1 词敏感  synA %+.1f / synB %+.1f (|差| < %.1f 视为同一水平)"
          % (da, db, SAME_TOL))
    if abs(da) < SAME_TOL and abs(db) < SAME_TOL:
        print("  ✅ 换同义词不掉点 => 锚**不挑词**。")
        print("  => 写入闸门可以让模型**开放生成**类目,不必维护封闭词表。")
        closed = False
    else:
        print("  ⛔ 换同义词掉点 => 锚**挑词**。")
        print("  => 写入闸门必须用**封闭类目词表**,且词表本身要评测过才能上。")
        print("  => 这也意味着以后加类目是一次需要重跑评测的改动,不是加个字符串。")
        closed = True

    # ---- R2 一致性 ----
    worst_syn = min(got["w2_synA"][0], got["w2_synB"][0])
    d3 = worst_syn - got["w3_drift"][0]
    print()
    print("R2 一致性  w3_drift 比两套同义词里较差的那套还低 %.1f 点 (界 %.1f)"
          % (d3, SAME_TOL))
    if d3 >= SAME_TOL:
        print("  ⛔ 逐条用词不一致有害。")
        print("  ⚠ 但排序是逐条算 cosine(semantic/mod.rs:106),每条只跟 query 比,")
        print("    跨记忆用词一致与否**理论上不该影响排序**。")
        print("    => 先怀疑我对管道的理解有错,别急着把这条写进结论。")
    else:
        print("  ✅ 逐条随机选词不比统一用词差 —— 与'逐条独立 cosine'的预期一致。")

    print()
    print("=" * 76)
    print("落到写入闸门上")
    print("=" * 76)
    if closed:
        print("  形状:Revision 新增 categories 字段,取值限定在一张**封闭词表**里。")
        print("  代价:词表要先评测;加类目 = 要重跑本实验。")
    else:
        print("  形状:Revision 新增 categories 字段,写入时由模型**开放生成**。")
        print("  代价:低。但仍要记住 —— 本实验只证明了'同义词不掉点',")
        print("        没有证明'任意乱写不掉点'(那是 w4,它掉了)。")
    print()
    print("  ⛔ 不变的两条:")
    print("     · 锚**不进 body**(content.rs DP5:derived keyword 不属权威 body;")
    print("       project.rs:16 把 body 原文直给模型 => 拼进去会漏给模型)。")
    print("       拼装发生在检索侧 embed 之前(semantic/mod.rs)。")
    print("     · 本实验一个字都没说'该不该写这条记忆'。")
    print("       写入闸门的另一半(GateDecision 的 producer)仍然缺,要单独立项。")
    print()
    print("VERDICT-DONE")
    return 0


if __name__ == "__main__":
    sys.exit(main())
