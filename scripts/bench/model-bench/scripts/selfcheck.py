#!/usr/bin/env python3
"""backend 自检 —— 不看语料,只看这把尺子本身有没有坏。

⭐ 为什么需要:一个 pooling/padding/prefix 写错的 backend **不会报错**,
它会安静地吐出一整套看着完全正常的相似度。上一轮 stub 那个坑就是这么来的。

六条检查,任何一条红,这个 backend 的数字一个都不许看。

用法: selfcheck.py <models_root> [backend ...]
RC: 0 全过 / 1 有红 / 2 用法错
"""
from __future__ import annotations
import sys
import numpy as np
import backends as B

A = "用户在一家 24 小时便利店上夜班,时薪 22 块。"
Bt = "用户养了一只三花猫,叫豆沙,今年四岁。"
C = "用户学过三年小提琴,初二那年停掉了。"
Q_REL = "他平时做什么工作?"
Q_IRR = "快速排序的平均复杂度是多少?"


def check(be, kind):
    rows = []

    def add(ok, name, detail=""):
        rows.append((ok, name, detail))

    v = be.encode([A, Bt, C], False)
    add(v.shape == (3, be.dim), "维度 == %d" % be.dim, "得到 %s" % (v.shape,))

    n = np.linalg.norm(v, axis=1)
    add(np.allclose(n, 1.0, atol=1e-4), "L2 归一化", "norm=%s" % np.round(n, 5).tolist())

    # ⭐ batch 不变性:单条编码 vs 混批编码(有 padding)必须一致。
    #    padding 方向、mask、pooling 只要有一处错,这条必红 ——
    #    而且不需要事先知道 padding_side 是什么。
    solo = np.stack([be.encode([t], False)[0] for t in (A, Bt, C)])
    d = float(np.abs(solo - v).max())
    add(d < 1e-4, "batch 不变性 (batch=1 vs batch=3)", "maxdiff=%.2e" % d)

    # 确定性:同样输入两次必须逐位一致。不一致 = 有随机性,后面所有对比作废。
    d2 = float(np.abs(be.encode([A], False) - be.encode([A], False)).max())
    add(d2 == 0.0, "确定性", "maxdiff=%.2e" % d2)

    # query/passage 必须走不同的路。相等 = 前缀/指令根本没生效。
    dq = float(np.abs(be.encode([A], True) - be.encode([A], False)).max())
    # ⭐ 判据必须跟着 backend 的声明走,不能一刀切。
    #   bge-noinstr 的定义就是「query 不加前缀」==> query 路和 passage 路是同一个
    #   函数 ==> 编码必然逐位相同。上一版把这当红报,是**我的检查写错了**,
    #   不是模型坏了。
    #   两个分支都有牙:
    #     asymmetric  -> 必须不同(挡「前缀/指令根本没生效」)
    #     symmetric   -> 必须完全相同(挡「不该加的前缀偷偷漏进来了」)
    if getattr(be, "asymmetric", True):
        add(dq > 1e-6, "query≠passage (声明为非对称)", "maxdiff=%.2e" % dq)
    else:
        add(dq == 0.0, "query==passage (声明为对称)", "maxdiff=%.2e" % dq)

    # 最弱的合理性:相关句子必须比无关句子近。挡的是 pooling 整个取错。
    qv = be.encode([Q_REL], True)[0]
    iv = be.encode([Q_IRR], True)[0]
    s_rel, s_irr = float(qv @ v[0]), float(iv @ v[0])
    add(s_rel > s_irr, "相关 > 无关(最低合理性)",
        "rel=%.4f irr=%.4f" % (s_rel, s_irr))

    print("[%s]" % kind)
    bad = 0
    for ok, name, detail in rows:
        print("  %-4s %-38s %s" % ("OK" if ok else "FAIL", name, detail))
        if not ok:
            bad += 1
    return bad


def main(argv):
    if len(argv) < 2:
        print(__doc__)
        return 2
    root = argv[1]
    kinds = argv[2:] or B.ALL
    total = 0
    for k in kinds:
        try:
            be = B.build(k, root)
        except Exception as e:
            print("[%s]\n  FAIL 加载失败: %s" % (k, e))
            total += 1
            continue
        try:
            total += check(be, k)
        except Exception as e:
            print("  FAIL 自检抛异常: %s" % e)
            total += 1
    print()
    if total:
        print("SELFCHECK-FAIL  %d 条红 -- 这些 backend 的数字一个都不许看。" % total)
        return 1
    print("SELFCHECK-OK  尺子本身没坏(但还没证明它和 Rust 等价 —— 那是 calibrate.py 的事)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
