#!/usr/bin/env python3
"""校准闸 —— 在信任这把新尺子之前,先拿它量一个已知长度的东西。

Python 打分器的分词/pooling/归一化/前缀全是重写的。写错了它**不会报错**,
只会安静地吐出一整套看着正常的数字。所以:

    先用 e5 跑,它必须复现 Rust suite_eval 已经跑出来的那一份。
    对不上 -> 我的前向和 Rust 不等价 -> bge/qwen3 的数一个都不看。

用法: calibrate.py <rust_transcript.txt> <python_e5_transcript.txt>
RC: 0 通过 / 1 不通过 / 2 用法错
"""
from __future__ import annotations
import pathlib
import re
import sys

SIM = re.compile(r"SUITE-SIM set=(\S+) id=(\S+) ranked=\[(.*)\]")
BEGIN = re.compile(r"SUITE-BEGIN label=(\S+)")

# 容差:两边都只印 4 位小数,加上不同实现的浮点累加顺序。
SIM_TOL = 2e-3
# 名次必须完全一致的最低比例。平场上 ±0.0001 就能换名次,所以不强求 100%。
RANK_MIN = 0.90


def parse(path):
    lines = pathlib.Path(path).read_text(encoding="utf-8", errors="replace").splitlines()
    begins = [i for i, l in enumerate(lines) if "SUITE-BEGIN" in l]
    if not begins:
        sys.exit("FATAL: %s 里没有 SUITE-BEGIN" % path)
    tail = lines[begins[-1]:]
    m = BEGIN.search(tail[0])
    label = m.group(1) if m else "?"
    if "stub" in label.lower():
        sys.exit("FATAL: %s 最后一段是 stub(label=%s) -- 真模型没跑" % (path, label))
    sims = {}
    for l in tail:
        m = SIM.search(l)
        if m:
            sims[m.group(2)] = [(x.split(":")[0], float(x.split(":")[1]))
                                for x in m.group(3).split(",")]
    if not sims:
        sys.exit("FATAL: %s 里没有 SUITE-SIM 行" % path)
    return label, sims


def main(argv):
    if len(argv) != 3:
        print(__doc__)
        return 2
    la, A = parse(argv[1])
    lb, Bs = parse(argv[2])
    print("Rust  : %-24s %d probes" % (la, len(A)))
    print("Python: %-24s %d probes" % (lb, len(Bs)))

    common = sorted(set(A) & set(Bs))
    only_a, only_b = sorted(set(A) - set(Bs)), sorted(set(Bs) - set(A))
    if only_a or only_b:
        print("⚠ 题目集合不同  只在 Rust: %s  只在 Python: %s"
              % (only_a[:6], only_b[:6]))
    if not common:
        print("\nCALIBRATE-FAIL 没有共同题目,无法比对。")
        return 1

    worst_sim, worst_pid = 0.0, None
    rank_same = top1_same = 0
    diffs = []
    for pid in common:
        da, db = dict(A[pid]), dict(Bs[pid])
        keys = set(da) & set(db)
        d = max((abs(da[k] - db[k]) for k in keys), default=0.0)
        if d > worst_sim:
            worst_sim, worst_pid = d, pid
        ra = [k for k, _ in A[pid]]
        rb = [k for k, _ in Bs[pid]]
        if ra == rb:
            rank_same += 1
        else:
            diffs.append((pid, ra[:3], rb[:3]))
        if ra[0] == rb[0]:
            top1_same += 1

    n = len(common)
    rank_pct, top1_pct = rank_same / n, top1_same / n
    print()
    print("  最大 |Δsim|      %.5f  (%s)   容差 %.5f" % (worst_sim, worst_pid, SIM_TOL))
    print("  完整排名一致     %d/%d = %.1f%%   下限 %.0f%%"
          % (rank_same, n, rank_pct * 100, RANK_MIN * 100))
    print("  top1 一致        %d/%d = %.1f%%" % (top1_same, n, top1_pct * 100))

    if diffs:
        print("\n  排名不一致的题(前 8,只看 top3):")
        for pid, ra, rb in diffs[:8]:
            print("    %-5s Rust=%-24s Python=%s" % (pid, ra, rb))

    ok = (worst_sim <= SIM_TOL) and (rank_pct >= RANK_MIN) and (not only_a) and (not only_b)
    print()
    if ok:
        print("CALIBRATE-OK  Python 前向与 Rust 等价 ⇒ 换 backend 后的数字可信。")
        return 0
    print("CALIBRATE-FAIL  尺子和 Rust 对不上。")
    print("  bge / qwen3 的数字一个都不许看 —— 差异会被误读成模型差异。")
    print("  常见原因: pooling 取错(mean vs CLS vs EOS)、前缀漏了、忘了 L2、")
    print("            token_type_ids 没喂、max_length 截断点不同。")
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
