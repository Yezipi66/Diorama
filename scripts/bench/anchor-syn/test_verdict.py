# -*- coding: utf-8 -*-
"""verdict.py 判读逻辑的桩测试。

沙箱里没有模型,跑不出真 run_*.txt。但**判读规则**才是容易写反的地方
(">=" 写成 ">"、证伪臂没拦住就往下走、两个分支只覆盖一条),
这些完全可以用桩验 —— 且必须在真机跑之前验完,
否则等 6 轮模型跑完才发现结论印反了。

做法:替掉 lab.parse / lab.score_config,喂构造好的分数,断言:
  · 退出码
  · 关键结论句必须出现 / 必须不出现
"""
import io
import os
import sys
import json
import contextlib
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import lab          # noqa: E402
import verdict      # noqa: E402

# ⭐ 桩用**题数**不用百分比。
# 第一版用百分比,边界用例挂了 —— 不是测试写错,是 hit@1 本来就量化:
# n=30 时最小刻度 100/30 = 3.33 点,喂 61.7% 会被吸附到 19/30 = 63.3%。
# 用 n=40 才能构造出恰好 5.0 点的差(2 题),验 ">=" 没被写成 ">"。
N = 40


def make_suite(path):
    s = {"scopes": {"primary": {"id": "sc1", "memories": [
        {"id": "M01", "text": "x"}]}}, "sets": []}
    with open(path, "w", encoding="utf-8") as f:
        json.dump(s, f)


def run_with(scores, runs_dir, suite):
    """scores: {variant: hit1_percent}"""
    def fake_parse(f):
        name = os.path.basename(f)[len("run_"):-len(".txt")]
        return {"_name": name}, None

    def fake_score(run, scope_of, primary, use_lex, lex_w=1.0):
        c = scores[run["_name"]]          # 直接是答对题数
        return {1: c, 3: c, 5: 0, 8: 0}, {5: 0}, N

    op, osc = lab.parse, lab.score_config
    lab.parse, lab.score_config = fake_parse, fake_score
    old = sys.argv
    sys.argv = ["verdict.py", runs_dir, "--suite", suite]
    buf = io.StringIO()
    try:
        with contextlib.redirect_stdout(buf):
            rc = verdict.main()
    finally:
        lab.parse, lab.score_config = op, osc
        sys.argv = old
    return rc, buf.getvalue()


CASES = [
    # (名字, 各臂**答对题数**(总 40, 1 题 = 2.5 点), 期望 RC, 必须出现, 必须不出现)
    ("证伪臂没掉点 => 结论作废",
     dict(w0_base=17, w1_anchor=26, w2_synA=26, w2_synB=26,
          w3_drift=26, w4_wrong=26),
     1, ["结论作废", "回去重查"], ["开放生成即可", "封闭类目词表", "R1 词敏感"]),

    ("证伪臂恰好掉到界上(5.0 点 = 2 题) => 放行,验 >= 没写成 >",
     dict(w0_base=17, w1_anchor=26, w2_synA=26, w2_synB=26,
          w3_drift=26, w4_wrong=24),
     0, ["R1 词敏感"], ["结论作废"]),

    ("证伪臂只掉 1 题(2.5 点) => 仍作废",
     dict(w0_base=17, w1_anchor=26, w2_synA=26, w2_synB=26,
          w3_drift=26, w4_wrong=25),
     1, ["结论作废"], ["R1 词敏感"]),

    ("同义词不掉点 => 开放生成",
     dict(w0_base=17, w1_anchor=26, w2_synA=26, w2_synB=27,
          w3_drift=26, w4_wrong=18),
     0, ["锚**不挑词**", "开放生成", "没有证明"], ["必须用**封闭类目词表**"]),

    ("同义词掉点 => 必须封闭词表",
     dict(w0_base=17, w1_anchor=26, w2_synA=20, w2_synB=21,
          w3_drift=20, w4_wrong=18),
     0, ["锚**挑词**", "封闭类目词表", "重跑评测"], ["开放生成"]),

    ("drift 显著更低 => 提醒先怀疑我的理解",
     dict(w0_base=17, w1_anchor=26, w2_synA=26, w2_synB=26,
          w3_drift=21, w4_wrong=18),
     0, ["逐条用词不一致有害", "先怀疑我对管道的理解有错"], []),

    ("drift 不低 => 与逐条 cosine 预期一致",
     dict(w0_base=17, w1_anchor=26, w2_synA=26, w2_synB=26,
          w3_drift=26, w4_wrong=18),
     0, ["与'逐条独立 cosine'的预期一致"], ["逐条用词不一致有害"]),
]


def main():
    tmp = tempfile.mkdtemp(prefix="verdict_t_")
    runs = os.path.join(tmp, "runs")
    os.makedirs(runs)
    for v in verdict.NEEDED:
        open(os.path.join(runs, "run_%s.txt" % v), "w").close()
    suite = os.path.join(tmp, "s.json")
    make_suite(suite)

    print("=" * 72)
    print("verdict.py 判读逻辑桩测试")
    print("=" * 72)
    fail = 0
    for name, sc, want_rc, must, mustnot in CASES:
        rc, out = run_with(sc, runs, suite)
        errs = []
        if rc != want_rc:
            errs.append("RC=%d 期望 %d" % (rc, want_rc))
        for m in must:
            if m not in out:
                errs.append("缺句: %s" % m)
        for m in mustnot:
            if m in out:
                errs.append("不该出现: %s" % m)
        print("  %-40s %s" % (name, "PASS" if not errs else "FAIL " + "; ".join(errs)))
        if errs:
            fail += 1

    # 缺臂必须拒绝出结论
    os.remove(os.path.join(runs, "run_w4_wrong.txt"))
    rc, out = run_with(CASES[3][1], runs, suite)
    ok = rc == 1 and "六臂不全" in out
    print("  %-40s %s" % ("缺证伪臂 => 拒绝出结论", "PASS" if ok else "FAIL rc=%d" % rc))
    if not ok:
        fail += 1

    print()
    if fail:
        print("⛔ %d 条失败" % fail)
        return 1
    print("VERDICT-TESTS-OK  %d 条全过" % (len(CASES) + 1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
