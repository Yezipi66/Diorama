# -*- coding: utf-8 -*-
"""突变验红 —— 证明 test_multi.py 真有牙齿。

铁律(踩过的坑,写在这儿):
  1. 先跑基线。基线不绿就停机 —— 在坏掉的基线上做突变,红绿都没意义。
  2. 每个突变的锚点必须 grep 到才算数。锚点漂了会静默变成「没突变」=> 假绿。
  3. 突变后如果仍然 GREEN,**先怀疑突变本身写坏了**,再怀疑测试没牙。
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))

# (说明, 文件, 原串, 替换串)
MUTATIONS = [
    ("[1] cls 池化改成取最后一个 token",
     "backends.py", 'return out[:, 0, :]', 'return out[:, -1, :]'),

    ("[2] mean 池化不减 pad(被 padding 污染)",
     "backends.py",
     'return np.sum(out * m, axis=1) / np.maximum(m.sum(axis=1), 1e-9)',
     'return out.mean(axis=1)'),

    ("[3] last 池化取最后一列而非最后一个非 pad",
     "backends.py",
     'idx = np.maximum(mask.sum(axis=1) - 1, 0)',
     'idx = np.full(mask.shape[0], mask.shape[1] - 1)'),

    ("[4] 池化闸不再比较 pooling(闸变摆设)",
     "pooling_gate.py", 'if on[0] != profile.pooling:', 'if False:'),

    ("[5] 缺 1_Pooling 时谎报已验证",
     "pooling_gate.py",
     'return "declared", "; ".join(notes)\n\n    on =',
     'return "ok", "; ".join(notes)\n\n    on ='),

    ("[6] 池化闸不再比较维度",
     "pooling_gate.py", 'if hs != profile.dim:', 'if False:'),

    ("[7] M1 不再检查「挂错类目」(证伪臂失效)",
     "verdict_multi.py", 'ok_wrong = wrong_delta <= 0.0', 'ok_wrong = True'),

    ("[8] M2 退回二分(取消 INCONCLUSIVE)",
     "verdict_multi.py",
     '    elif -d >= VOCAB_MIN:\n        verdict = "MODEL_SPECIFIC"\n    else:\n        verdict = "INCONCLUSIVE"',
     '    else:\n        verdict = "MODEL_SPECIFIC"'),

    ("[9] 校准闸忽略 Δsim",
     "calib.py", 'if md > MAX_ABS_SIM_DELTA:', 'if False:'),

    ("[10] 校准闸忽略 hit@1 差异",
     "calib.py", 'if rh is not None and abs(rh - ph) > MAX_HIT1_DELTA_PT:', 'if False:'),

    ("[11] 该答题不再排除 expect_empty(沉默题混进 hit@k)",
     "rank.py",
     'if not p.get("expect_empty") and p.get("gold")]',
     'if p.get("gold") is not None]'),

    ("[12] 缓存 key 丢掉 is_query(query/doc 串味)",
     "backends.py", 'keys = [(is_query, t) for t in texts]', 'keys = [(True, t) for t in texts]'),

    ("[13] BGE profile 池化写成 mean(最典型的「全绿但全错」)",
     "profiles.py", 'pooling="cls",          # ⛔ 不是 mean', 'pooling="mean",         # ⛔ 不是 mean'),

    ("[15] 耗时退回「总耗时÷条数」(固定开销被摊进单价)",
     "timing.py", 'slope, intercept = np.polyfit(xs, ys, 1)',
     'slope, intercept = ys.sum() / xs.sum(), 0.0'),

    ("[16] 不丢预热(首次前向的 JIT 惩罚污染拟合)",
     "timing.py", 'if warmup and i == 0:', 'if False:'),

    ("[14] BGE 的 doc 也加上 query 前缀",
     "profiles.py",
     'doc_prefix="",          # ⛔ bge 的前缀只加在 query 上,doc 不加。',
     'doc_prefix="为这个句子生成表示以用于检索： ",  # mutated'),
]


def run_tests(d):
    r = subprocess.run([sys.executable, "test_multi.py"], cwd=d,
                       capture_output=True, text=True)
    return r.returncode


def main():
    print("=" * 72)
    print("基线")
    print("=" * 72)
    base = tempfile.mkdtemp()
    try:
        for f in os.listdir(HERE):
            if f.endswith(".py") or f.endswith(".json"):
                shutil.copy(os.path.join(HERE, f), base)
        rc = run_tests(base)
        print("  基线 rc=%d  期望 0" % rc)
        if rc != 0:
            print("\n⛔ 基线就不绿 —— 停机。在坏掉的基线上做突变,红绿都没意义。")
            return 1
        print("  基线 OK\n")
    finally:
        shutil.rmtree(base)

    print("=" * 72)
    print("突变")
    print("=" * 72)
    caught = 0
    for desc, fname, old, new in MUTATIONS:
        d = tempfile.mkdtemp()
        try:
            for f in os.listdir(HERE):
                if f.endswith(".py") or f.endswith(".json"):
                    shutil.copy(os.path.join(HERE, f), d)
            p = os.path.join(d, fname)
            with open(p, encoding="utf-8") as f:
                src = f.read()
            if old not in src:
                print("  %-52s ⛔ 锚点没 grep 到 —— 突变没生效,不算数" % desc)
                print("       锚点: %r" % old[:70])
                return 1
            src2 = src.replace(old, new, 1)
            if src2 == src:
                print("  %-52s ⛔ 替换后无变化" % desc)
                return 1
            with open(p, "w", encoding="utf-8") as f:
                f.write(src2)
            rc = run_tests(d)
            if rc != 0:
                print("  %-52s RED ✓" % desc)
                caught += 1
            else:
                print("  %-52s GREEN ⛔ 漏网" % desc)
                print("       先怀疑突变本身写坏了,再怀疑测试没牙。")
        finally:
            shutil.rmtree(d)

    print()
    print("突变 %d/%d 被抓" % (caught, len(MUTATIONS)))
    if caught != len(MUTATIONS):
        return 1
    print("MUTATION-MULTI-OK  守卫有牙齿")
    return 0


if __name__ == "__main__":
    sys.exit(main())
