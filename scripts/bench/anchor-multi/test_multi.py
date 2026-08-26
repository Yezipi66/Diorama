# -*- coding: utf-8 -*-
"""桩测试 —— 在没有任何模型权重的机器上,把排序/校准/判读/池化整条链验通。

⭐ 每一条都必须**验过红**:先确认它在错误实现下会失败,才有资格当守卫。
   (`mutate_multi.py` 干这件事)
"""
import json
import os
import shutil
import sys
import tempfile

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import backends as B          # noqa: E402
import calib                  # noqa: E402
import pooling_gate as PG     # noqa: E402
import rank as R              # noqa: E402
import verdict_multi as V     # noqa: E402
from profiles import BGE, E5, STUB   # noqa: E402

FAIL = []


def check(name, cond, detail=""):
    if cond:
        print("  ✅ %s" % name)
    else:
        print("  ⛔ %s  %s" % (name, detail))
        FAIL.append(name)


# --------------------------------------------------------------------------
def test_pooling():
    print("\n[池化]")
    out = np.array([[[1.0, 2.0], [3.0, 4.0], [9.0, 9.0]]], dtype=np.float32)
    mask = np.array([[1, 1, 0]], dtype=np.int64)
    check("cls 取第 0 个 token", list(B._pool(out, mask, "cls")[0]) == [1.0, 2.0])
    check("mean 只在非 pad 上平均(不被 pad 的 9 污染)",
          list(B._pool(out, mask, "mean")[0]) == [2.0, 3.0])
    check("last 取最后一个**非 pad** token(不是最后一列)",
          list(B._pool(out, mask, "last")[0]) == [3.0, 4.0])
    # 全 mask 的退化情况
    m2 = np.array([[1, 1, 1]], dtype=np.int64)
    check("last 在无 pad 时取真最后一个", list(B._pool(out, m2, "last")[0]) == [9.0, 9.0])


def test_profile_surface():
    print("\n[profile 表面约定]")
    check("e5 query 前缀", E5.render_query("x") == "query: x")
    check("e5 doc 前缀", E5.render_doc("x") == "passage: x")
    check("bge 前缀只加在 query 上,doc 不加", BGE.render_doc("x") == "x")
    check("bge query 有中文前缀", BGE.render_query("x").endswith("x") and len(BGE.render_query("x")) > 1)
    check("bge 池化是 cls 不是 mean", BGE.pooling == "cls")
    check("e5 池化是 mean", E5.pooling == "mean")


def test_pooling_gate():
    print("\n[池化闸]")
    d = tempfile.mkdtemp()
    try:
        md = os.path.join(d, BGE.dirname)
        os.makedirs(os.path.join(md, "1_Pooling"))
        json.dump({"hidden_size": 512}, open(os.path.join(md, "config.json"), "w"))

        # 正确声明 -> ok
        json.dump({"pooling_mode_cls_token": True, "word_embedding_dimension": 512},
                  open(os.path.join(md, "1_Pooling", "config.json"), "w"))
        st, _ = PG.verify(BGE, d)
        check("声明与盘上一致 -> ok", st == "ok")

        # 盘上说 mean,profile 说 cls -> 必须炸
        json.dump({"pooling_mode_mean_tokens": True, "word_embedding_dimension": 512},
                  open(os.path.join(md, "1_Pooling", "config.json"), "w"))
        try:
            PG.verify(BGE, d)
            check("池化不一致必须炸", False, "没炸 —— 这正是「全绿但全错」的入口")
        except PG.PoolingMismatch:
            check("池化不一致必须炸", True)

        # 维度不一致 -> 必须炸
        json.dump({"pooling_mode_cls_token": True, "word_embedding_dimension": 512},
                  open(os.path.join(md, "1_Pooling", "config.json"), "w"))
        json.dump({"hidden_size": 384}, open(os.path.join(md, "config.json"), "w"))
        try:
            PG.verify(BGE, d)
            check("维度不一致必须炸", False, "没炸")
        except PG.PoolingMismatch:
            check("维度不一致必须炸", True)

        # 缺 1_Pooling -> 'declared' 而不是 'ok'
        json.dump({"hidden_size": 512}, open(os.path.join(md, "config.json"), "w"))
        shutil.rmtree(os.path.join(md, "1_Pooling"))
        st, detail = PG.verify(BGE, d)
        check("缺 1_Pooling 时状态是 'declared' 不是 'ok'(不许把没验混成验过)",
              st == "declared", detail)
    finally:
        shutil.rmtree(d)


def test_m1():
    print("\n[M1 地基可移植性]")
    base = {"w0_base": 40.0, "w2_synA": 50.0, "w2_synB": 50.0, "w3_drift": 50.0}
    r = V.m1(dict(base, w1_anchor=50.0, w4_wrong=36.0))
    check("增益正好 10.0 且错类目更差 -> 过", r["pass"], r)
    r = V.m1(dict(base, w1_anchor=49.9, w4_wrong=36.0))
    check("增益 9.9(差一点)-> 不过", not r["pass"], r)
    r = V.m1(dict(base, w1_anchor=55.0, w4_wrong=44.0))
    check("挂错类目反而比无锚**更好** -> 不过(说明锚不是靠含义)",
          not r["pass"] and not r["ok_wrong"], r)


def test_m2():
    print("\n[M2 词表可移植性 —— 必须是三支,不是二分]")
    h = {"w0_base": 40.0, "w4_wrong": 36.0, "w3_drift": 50.0}
    r = V.m2(dict(h, w1_anchor=60.0, w2_synA=50.0, w2_synB=46.7))
    check("原词明显最好 -> PORTABLE", r["verdict"] == "PORTABLE", r)
    r = V.m2(dict(h, w1_anchor=50.0, w2_synA=60.0, w2_synB=46.7))
    check("同义臂明显反超 -> MODEL_SPECIFIC", r["verdict"] == "MODEL_SPECIFIC", r)
    r = V.m2(dict(h, w1_anchor=50.0, w2_synA=51.0, w2_synB=46.7))
    check("差不到 1 道题 -> INCONCLUSIVE(不许硬判胜负)",
          r["verdict"] == "INCONCLUSIVE", r)
    # 边界:恰好 1 道题
    r = V.m2(dict(h, w1_anchor=50.0, w2_synA=46.66, w2_synB=40.0))
    check("恰好差 1 道题(3.34)-> 算分出胜负", r["verdict"] == "PORTABLE", r)


def test_calib():
    print("\n[M0 校准闸]")
    rust = {"P1": [("M1", 0.90), ("M2", 0.80)], "P2": [("M2", 0.70), ("M1", 0.60)]}
    same = {"P1": [("M1", 0.9005), ("M2", 0.80)], "P2": [("M2", 0.70), ("M1", 0.60)]}
    dis, md, pairs, ncom = calib.compare(rust, same)
    check("几乎相同 -> 无 top1 分歧且 Δ 很小", not dis and md < 0.001, (dis, md))
    ok, _ = calib.verdict([("w0", dis, md, pairs, ncom, 50.0, 50.0)])
    check("小差异 -> 校准过", ok)

    far = {"P1": [("M2", 0.95), ("M1", 0.10)], "P2": [("M2", 0.70), ("M1", 0.60)]}
    dis, md, pairs, ncom = calib.compare(rust, far)
    ok, _ = calib.verdict([("w0", dis, md, pairs, ncom, 50.0, 50.0)])
    check("Δsim 大 -> 校准必须不过", not ok, (dis, md))

    ok, _ = calib.verdict([("w0", [], 0.0001, 10, 10, 50.0, 60.0)])
    check("hit@1 差 10 点(3 道题)-> 校准必须不过", not ok)


def test_rank_endtoend():
    print("\n[排序端到端(stub backend)]")
    suite = {
        "scopes": {"primary": {"id": "S", "memories": [
            {"id": "M1", "text": "用户在便利店上夜班"},
            {"id": "M2", "text": "用户养了一只猫"},
        ]}},
        "sets": [{"id": "A", "probes": [
            {"id": "A1", "query": "我平时干什么活儿", "gold": ["M1"], "expect_empty": False},
            {"id": "A2", "query": "沉默题", "gold": [], "expect_empty": True},
        ]}],
    }
    d = tempfile.mkdtemp()
    try:
        p = os.path.join(d, "s.json")
        json.dump(suite, open(p, "w", encoding="utf-8"), ensure_ascii=False)
        mems, probes, scope_of = R.load_suite(p)
        check("载入 2 条记忆", len(mems) == 2)
        check("载入 2 道题", len(probes) == 2)
        check("该答题只算 1 道(expect_empty / gold 空的都排除)",
              len(R.answerable(probes)) == 1)
        bk = B.StubBackend(STUB)
        ranked = R.rank_all(bk, mems, probes)
        check("每道题都排了全库", all(len(v) == 2 for v in ranked.values()))
        check("相似度降序", all(v[0][1] >= v[1][1] for v in ranked.values()))
        h = R.hit_at_k(ranked, probes)
        check("hit@1 是 0 或 100(只有 1 道该答题)", h[1] in (0.0, 100.0), h)
        check("n 记为 1", h["n"] == 1)
        pr = R.per_probe_rank(ranked, probes)
        check("逐题名次只含该答题", list(pr.keys()) == ["A1"])
    finally:
        shutil.rmtree(d)


def test_cache():
    print("\n[向量缓存]")
    bk = B.CachedBackend(B.StubBackend(STUB))
    a = bk.embed(["x", "y"], False)
    b = bk.embed(["x", "y"], False)
    check("缓存命中后结果逐位相同", np.array_equal(a, b))
    check("第二次全部命中", bk.hits == 2 and bk.misses == 2)
    bk.embed(["x"], True)
    # 两件事,分开断言 —— 第一版把它们并成一条,结果 stub 无前缀导致误判。
    check("query 与 doc 的缓存 key 分开(同一文本会重算,不复用 doc 那条)",
          bk.misses == 3, bk.misses)

    # 有前缀的 profile 才谈得上「向量必须不同」
    from profiles import ModelProfile
    pref = ModelProfile(key="stubp", name="stub-prefixed", dirname="__stub__",
                        runtime="stub", pooling="mean", dim=64,
                        query_prefix="query: ", doc_prefix="passage: ")
    bk2 = B.CachedBackend(B.StubBackend(pref))
    qv = bk2.embed(["x"], True)
    dv = bk2.embed(["x"], False)
    check("前缀真的进了编码(同文本的 query/doc 向量不同)",
          not np.array_equal(qv[0], dv[0]))


def test_timing():
    print("\n[耗时拟合 —— 用已知的固定开销/单价造假 backend,看能不能反推出来]")

    class FakeClock(object):
        """每批耗时 = FIXED + UNIT × n,再叠一个巨大的首次预热惩罚。"""
        FIXED, UNIT, WARM = 0.400, 0.050, 5.0

        def __init__(self):
            self.profile = STUB
            self.load_seconds = 0.0
            self.t = 0.0
            self.first = True

        def embed(self, texts, is_query):
            self.t += self.FIXED + self.UNIT * len(texts)
            if self.first:
                self.t += self.WARM
                self.first = False
            return np.zeros((len(texts), 4), dtype=np.float32)

    import timing as T
    real = T.time.perf_counter
    fk = FakeClock()
    T.time.perf_counter = lambda: fk.t          # 虚拟时钟,不真等
    try:
        r = T.measure(fk, ["a", "b", "c"])
    finally:
        T.time.perf_counter = real

    check("单价复原到 %.3f (实得 %.4f)" % (FakeClock.UNIT, r["per_text_s"]),
          abs(r["per_text_s"] - FakeClock.UNIT) < 1e-6, r)
    check("固定开销复原到 %.3f (实得 %.4f)" % (FakeClock.FIXED, r["fixed_s"]),
          abs(r["fixed_s"] - FakeClock.FIXED) < 1e-6, r)
    # 这条是本函数存在的理由:不丢预热,5 秒惩罚会污染整条拟合。
    fk2 = FakeClock()
    T.time.perf_counter = lambda: fk2.t
    try:
        bad = T.measure(fk2, ["a", "b", "c"], warmup=False)
    finally:
        T.time.perf_counter = real
    check("不丢预热则单价被污染(证明「必须预热」不是空话)",
          abs(bad["per_text_s"] - FakeClock.UNIT) > 1e-3, bad)
    check("naive「总耗时÷条数」会高估单价(这正是不许那么算的理由)",
          (r["fixed_s"] + r["per_text_s"] * 1) / 1 > FakeClock.UNIT * 2)


def main():
    for fn in (test_pooling, test_profile_surface, test_pooling_gate, test_timing,
               test_m1, test_m2, test_calib, test_rank_endtoend, test_cache):
        fn()
    print()
    if FAIL:
        print("⛔ %d 条失败: %s" % (len(FAIL), ", ".join(FAIL)))
        return 1
    print("MULTI-TESTS-OK  全部通过")
    return 0


if __name__ == "__main__":
    sys.exit(main())
