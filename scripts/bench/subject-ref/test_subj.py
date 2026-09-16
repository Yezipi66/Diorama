#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""判据 + 语料的单元测试。⭐ **不需要任何模型权重**，任何机器上都能跑：

    python3 test_subj.py

⭐⭐ 这个文件存在的理由：判据是「跑前定死」的，那就必须有办法**在看到真读数之前**
   证明它按预期分叉。否则「跑前定死」只是一句口号 —— 读数一出来，
   谁也说不清判据到底动没动过。这里每条 verdict 都有一个构造出来的读数把它钉住。
"""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import corpus_subj as C            # noqa: E402
import make_subj as M              # noqa: E402
import verdict_subj as V           # noqa: E402


def mk(h1, mrr=None, h3=None, avg=3.0, n=10):
    """造一组读数。MRR 默认跟着 hit@1 同向动，省得每次都写。"""
    return {"n": n, "h1": h1,
            "h3": h3 if h3 is not None else h1,
            "mrr": mrr if mrr is not None else 0.30 + h1 / 500.0,
            "avg": avg}


def arms(base, sid, sname, wrong):
    return {"s0_base": base, "s1_id": sid, "s2_name": sname, "s3_wrong": wrong}


class TestCorpus(unittest.TestCase):
    def test_corpus_self_check_passes(self):
        self.assertEqual(C.check_corpus(), [])

    def test_no_subject_string_in_any_query(self):
        """⭐⭐ 最重要的一条：题面里出现主体名 = s2_name 白捡字面分。"""
        for pid, _c, q, _g, _f, _n in C.PROBES:
            for name in C.SUBJECTS.values():
                self.assertNotIn(name, q, "%s 的题面抄了主体串 %s" % (pid, name))

    def test_A_class_subject_is_not_scope_owner(self):
        mm = C.by_id()
        for pid, cls, _q, gold, _f, _n in C.PROBES:
            if cls != "A":
                continue
            for g in gold:
                self.assertNotEqual(mm[g][2], mm[g][1],
                                    "%s 的 gold %s 主体就是 scope 主人，不该进 A 类" % (pid, g))

    def test_multi_subject_per_scope(self):
        """A 类要成立，同一个 scope 里必须真的有多个主体。"""
        by_scope = {}
        for _mid, scope, sid, _a, _b in C.MEMORIES:
            by_scope.setdefault(scope, set()).add(sid)
        for scope, subs in by_scope.items():
            self.assertGreaterEqual(len(subs), 2, "scope %s 只有一个主体" % scope)

    def test_wrong_subject_stays_in_scope_and_differs(self):
        mm = C.by_id()
        for mid, scope, sid, _a, _b in C.MEMORIES:
            w = C.wrong_subject_for(mid)
            self.assertNotEqual(w, sid, "%s 的错主体和真主体一样" % mid)
            in_scope = set(x[2] for x in C.MEMORIES if x[1] == scope)
            self.assertIn(w, in_scope, "%s 的错主体不在本 scope 内" % mid)
            self.assertEqual(mm[mid][1], scope)


class TestAssembly(unittest.TestCase):
    def test_s0_is_byte_identical_to_production(self):
        """⭐ s0_base 必须逐字等于生产的 `embedding_text()`＝`"[类目] " + body`。

        ⛔ 基线臂只要和生产差一个字，后面所有 Δ 都是在和一个不存在的现状比。
        """
        self.assertEqual(M.assemble(None, "体质 禁忌", "畏光"), "[体质 禁忌] 畏光")

    def test_arms_differ_only_by_subject_field(self):
        body, anchor = "畏光", "体质 禁忌"
        base = M.assemble(None, anchor, body)
        for arm in ("s1_id", "s2_name", "s3_wrong"):
            f = M.subject_field_for(arm, "S02", "char_00000002")
            t = M.assemble(f, anchor, body)
            self.assertTrue(t.endswith(base), "%s 改动了主体串以外的东西" % arm)

    def test_id_arm_uses_raw_id_and_name_arm_uses_name(self):
        self.assertEqual(M.subject_field_for("s1_id", "S02", "char_00000002"),
                         "char_00000002")
        self.assertEqual(M.subject_field_for("s2_name", "S02", "char_00000002"),
                         "苏晚")

    def test_suite_shape(self):
        s = M.build_suite("s2_name")
        self.assertEqual(len(s["sets"][0]["probes"]), 20)
        self.assertTrue(all(p["home_scope"] for p in s["sets"][0]["probes"]))
        n = sum(len(sc["memories"]) for sc in s["scopes"].values())
        self.assertEqual(n, len(C.MEMORIES))


class TestVerdict(unittest.TestCase):
    """每条 verdict 一个构造读数。⛔ 改这里的期望值＝改判据，别偷偷改。"""

    def test_helps_render_required(self):
        m = {"A": arms(mk(40.0), mk(42.0), mk(70.0), mk(38.0)),
             "B": arms(mk(60.0), mk(58.0), mk(62.0), mk(55.0))}
        self.assertEqual(V.decide(m)[0], "HELPS_RENDER_REQUIRED")

    def test_wrong_arm_also_rises_kills_it(self):
        """⭐ 地基那条：挂错也涨 ⇒ 涨的是文本长度不是主体。"""
        m = {"A": arms(mk(40.0), mk(60.0), mk(65.0), mk(62.0)),
             "B": arms(mk(60.0), mk(60.0), mk(60.0), mk(60.0))}
        self.assertEqual(V.decide(m)[0], "NOT_READING_SUBJECT")

    def test_id_helping_as_much_as_name_is_suspect(self):
        m = {"A": arms(mk(40.0), mk(70.0), mk(72.0), mk(40.0)),
             "B": arms(mk(60.0), mk(60.0), mk(62.0), mk(60.0))}
        self.assertEqual(V.decide(m)[0], "ID_ALSO_HELPS_SUSPECT")

    def test_b_class_cost_outranks_a_class_gain(self):
        """A 涨得再多，只要 B 掉一格就是 HURTS —— B 类才是记忆库的大多数。"""
        m = {"A": arms(mk(40.0), mk(40.0), mk(80.0), mk(40.0)),
             "B": arms(mk(60.0), mk(60.0), mk(45.0), mk(60.0))}
        self.assertEqual(V.decide(m)[0], "HURTS")

    def test_no_effect(self):
        m = {"A": arms(mk(40.0), mk(42.0), mk(45.0), mk(41.0)),
             "B": arms(mk(60.0), mk(61.0), mk(63.0), mk(60.0))}
        self.assertEqual(V.decide(m)[0], "NO_EFFECT")

    def test_hit1_and_mrr_disagree_is_inconclusive(self):
        """⭐ e5 裕度 0.0072 ⇒ hit@1 会随机重排。方向打架一律不判。"""
        m = {"A": arms(mk(40.0, mrr=0.40), mk(40.0, mrr=0.40),
                       mk(60.0, mrr=0.30), mk(40.0, mrr=0.40)),
             "B": arms(mk(60.0, mrr=0.50), mk(60.0, mrr=0.50),
                       mk(60.0, mrr=0.50), mk(60.0, mrr=0.50))}
        self.assertEqual(V.decide(m)[0], "INCONCLUSIVE")

    def test_sub_one_item_change_is_not_a_change(self):
        """刻度 10.0 点：9.9 点的位移不算位移。"""
        m = {"A": arms(mk(40.0), mk(40.0), mk(49.9), mk(40.0)),
             "B": arms(mk(60.0), mk(60.0), mk(60.0), mk(60.0))}
        self.assertEqual(V.decide(m)[0], "NO_EFFECT")

    def test_every_verdict_has_an_action(self):
        """⛔ 没有动作的结论等于没有结论。"""
        for v in ("HELPS_RENDER_REQUIRED", "ID_ALSO_HELPS_SUSPECT",
                  "NOT_READING_SUBJECT", "HURTS", "NO_EFFECT",
                  "INCONCLUSIVE", "NO_DATA"):
            self.assertIn(v, V.ACTION)
            self.assertTrue(V.ACTION[v].strip())


class TestMetrics(unittest.TestCase):
    def test_metrics_and_mrr(self):
        ranked = {"P1": [("M1", .9), ("M2", .8)], "P2": [("M2", .9), ("M1", .8)]}
        probes = [{"id": "P1", "gold": ["M1"]}, {"id": "P2", "gold": ["M1"]}]
        m = V.metrics(ranked, probes)
        self.assertEqual(m["h1"], 50.0)
        self.assertAlmostEqual(m["mrr"], (1.0 + 0.5) / 2)
        self.assertAlmostEqual(m["avg"], 1.5)

    def test_missing_gold_counts_as_worst_rank_not_skipped(self):
        """⛔ gold 根本没进排序时不许静默跳过，否则平均名次会被美化。"""
        ranked = {"P1": [("M9", .9)]}
        m = V.metrics(ranked, [{"id": "P1", "gold": ["M1"]}])
        self.assertEqual(m["h1"], 0.0)
        self.assertEqual(m["avg"], 2.0)      # len(order)+1


class TestScopeFilter(unittest.TestCase):
    def test_scope_filter_keeps_order_and_drops_foreign(self):
        import run_subj as RS
        ranked = {"P1": [("D01", .9), ("S01", .8), ("S02", .7)]}
        probes = [{"id": "P1", "home_scope": "char_00000002", "gold": ["S02"]}]
        scope_of = {"D01": "char_00000004", "S01": "char_00000002",
                    "S02": "char_00000002"}
        out = RS.scope_filtered(ranked, probes, scope_of)
        self.assertEqual([m for m, _ in out["P1"]], ["S01", "S02"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
