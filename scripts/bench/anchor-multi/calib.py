# -*- coding: utf-8 -*-
"""M0 校准闸 —— Python 台架必须先复现 Rust 台架,才有资格谈模型差异。

没有这道闸,多模型的表就是不可读的:e5 和 bge 的差,分不清是
「模型不同」还是「我这套 Python 台架跟 Rust 那条真实管线本来就不一样」。

⭐ Rust 已经把每道题完整的 ranked=[id:sim, ...] 打进 run_*.txt 了,
   所以校准不用只比 hit@1,可以**逐对比 cosine** —— 强得多的闸。

⚠ 已知的合法差异来源:Rust 走系统 ONNX Runtime 1.21.0,Python 走
  .venv-emb 里的 1.29.0。跨版本浮点差异是存在的(此前 model-bench 的
  校准实测 |Δsim| ≤ 0.002),所以阈值不设成 0,但设得比那个实测值紧一档。

阈值跑前定死:
"""
import glob
import os
import re

MAX_ABS_SIM_DELTA = 0.010     # 此前实测 0.002,留 5 倍余量
MAX_TOP1_DISAGREE = 1         # 每个臂最多允许 1 道题 top1 不一致(近似并列翻转)
MAX_HIT1_DELTA_PT = 3.34      # = 1 道题(n=30 刻度 3.33)


def find_runs(runs_dir):
    """{arm: path}"""
    out = {}
    for p in sorted(glob.glob(os.path.join(runs_dir, "run_*.txt"))):
        m = re.match(r"run_(.+)\.txt$", os.path.basename(p))
        if m:
            out[m.group(1)] = p
    return out


def compare(rust_sims, py_ranked):
    """rust_sims/py_ranked: {pid: [(mid, sim)]}。返回 (top1_disagree, max_delta, n_pairs)"""
    common = [p for p in rust_sims if p in py_ranked]
    disagree = []
    max_delta = 0.0
    pairs = 0
    for pid in common:
        r = dict(rust_sims[pid])
        for mid, s in py_ranked[pid]:
            if mid in r:
                max_delta = max(max_delta, abs(s - r[mid]))
                pairs += 1
        if rust_sims[pid] and py_ranked[pid]:
            if rust_sims[pid][0][0] != py_ranked[pid][0][0]:
                disagree.append(pid)
    return disagree, max_delta, pairs, len(common)


def verdict(rows):
    """rows: [(arm, disagree list, max_delta, pairs, n_common, rust_hit1, py_hit1)]
    返回 (ok, 报告文本)"""
    lines = []
    lines.append("=" * 88)
    lines.append("M0 校准闸 —— Python-e5 必须复现 Rust-e5(否则整张多模型表不可读)")
    lines.append("=" * 88)
    lines.append("  %-12s %10s %12s %10s %10s %8s" %
                 ("臂", "top1不一致", "max|Δsim|", "Rust hit@1", "Py hit@1", "判定"))
    lines.append("  " + "-" * 84)
    ok = True
    for arm, dis, md, pairs, ncom, rh, ph in rows:
        bad = []
        if len(dis) > MAX_TOP1_DISAGREE:
            bad.append("top1")
        if md > MAX_ABS_SIM_DELTA:
            bad.append("Δsim")
        if rh is not None and abs(rh - ph) > MAX_HIT1_DELTA_PT:
            bad.append("hit@1")
        if bad:
            ok = False
        lines.append("  %-12s %10s %12.5f %9s %9s %8s" % (
            arm, "%d/%d" % (len(dis), ncom), md,
            ("%.1f%%" % rh) if rh is not None else "-",
            "%.1f%%" % ph,
            "OK" if not bad else "⛔" + ",".join(bad)))
        if dis:
            lines.append("       不一致的题: %s" % " ".join(dis[:8]))
    lines.append("")
    lines.append("  判据(跑前定死): max|Δsim| ≤ %.3f / top1 不一致 ≤ %d 道 / hit@1 差 ≤ %.2f 点"
                 % (MAX_ABS_SIM_DELTA, MAX_TOP1_DISAGREE, MAX_HIT1_DELTA_PT))
    if ok:
        lines.append("  ✅ 校准通过 —— Python 台架复现了 Rust 管线,多模型对比有效。")
    else:
        lines.append("  ⛔⛔ 校准不过。**不要读下面任何多模型结论** ——")
        lines.append("      现在分不清差异来自模型还是来自台架。先查:")
        lines.append("      · profile 的前缀/池化是不是跟 Rust 侧一致(e5: mean + 'query: '/'passage: ')")
        lines.append("      · 是不是跑的同一份 suite_*.json")
        lines.append("      · 两边 ONNX Runtime 版本(Rust 1.21.0 / Python 1.29.0)")
    return ok, "\n".join(lines)
