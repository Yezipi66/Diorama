#!/usr/bin/env python3
"""
make_bodyvariants.py -- 生成「body 写入规范 × 类目锚」6 臂语料。

⭐⭐ 这次实验要回答的**唯一一个决定性问题**:

    「把句子写清楚」会不会直接**替代**「挂类目锚」?

    会 => 零 Rust 改动(不给 Revision 加 categories、不动 VectorKey、
                        不升 PREPROCESSING_SCHEMA_VERSION_V2)
    不会 => 两件事都要做,而且要知道它们叠不叠加

    起因:M06『豆沙掉毛严重』全句**没有「猫」字**,而锚 `[宠物 家务]`
    恰好就是在补这个词。Owner 给的目标改写是
    『{{user}}的猫豆沙掉毛严重,因此每周要吸两次地』—— 他把「猫」
    **写进了 body**。⇒ 改 body 和挂锚可能在解决同一个问题。

6 臂(记忆宇宙完全相同,只有 body 文本不同):

    b0_base        现状 body,无锚          == 老 w0_base(已知 43.3%)
    b0_anchor      现状 body + 锚          == 老 w1_anchor(已知 66.7%)
    b1_rw          改写 body(渲染成名字),无锚   ⭐ 最关键的一格
    b1_rw_anchor   改写 body + 锚               ⭐ 测叠加性
    b2_generic     改写 body(渲染成通用角色词)  ⚠ 上限探测,不是候选方案
    b3_raw         改写 body(原样 {{...}} 嵌入) ⛔ 证伪臂

⚠ 关于 b2_generic 为什么只是「探测」:Owner 已定「甲 = 渲染一份」,
   同一份文本既进嵌入又进 slot 80 给 RP 模型看。RP 里显示「角色怕打雷」
   不可用 => 即使它涨分也不能直接上线。它的价值是告诉我们
   「专有名词到底是不是噪声」,那是**两份渲染**方案将来的决策依据。

⚠ (a) 渲染成名字 与 b1_rw 是**同一串文本**,所以不单独设臂 —— 这本身
   就是零成本的结论:占位符方案在 (a) 档下对嵌入**完全无影响**。

📌 读法(跑前定死,写在 verdict_body.py 里由代码执行):
   见 verdict_body.py 的 D1..D4。

用法:
    make_bodyvariants.py <base_suite.json> <out_dir> [--anchors-dir DIR]
"""
import json
import os
import sys
import hashlib
import argparse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

from rewrite import REWRITE, render          # noqa: E402
import verdict_body as V                     # noqa: E402

ANCHOR_ARMS = {"b0_anchor", "b1_rw_anchor"}
REWRITE_ARMS = {"b1_rw": "name", "b1_rw_anchor": "name",
                "b2_generic": "generic", "b3_raw": "raw"}


def load_anchor_table(anchors_dir):
    """从 anchor-syn/anchors.py 借 orig 列。不复制词表,避免两份漂移。"""
    sys.path.insert(0, anchors_dir)
    try:
        from anchors import ANCHORS, IDX      # noqa: E402
    except Exception as e:
        raise SystemExit("FATAL: 读不到 anchors.py(%s): %s" % (anchors_dir, e))
    i = IDX["orig"] if "orig" in IDX else 0
    return {k: v[i] for k, v in ANCHORS.items()}


def build_arm(base, arm, anchors, mp_set):
    suite = json.loads(json.dumps(base))      # 深拷贝
    mode = REWRITE_ARMS.get(arm)
    n_rw = n_anchor = 0
    missing = []
    for _, sc in suite["scopes"].items():
        for m in sc["memories"]:
            mid = m["id"]
            if mode:
                if mid not in REWRITE:
                    missing.append(mid)
                else:
                    m["text"] = render(REWRITE[mid], mode)
                    n_rw += 1
            if arm in ANCHOR_ARMS:
                a = anchors.get(mid)
                if a:
                    m["text"] = "[%s] %s" % (a, m["text"])
                    n_anchor += 1
    if missing:
        raise SystemExit("FATAL: 改写表缺这些记忆: %s" % ",".join(missing))
    if mp_set:
        suite["sets"].append(json.loads(json.dumps(mp_set)))
    suite["arm"] = arm
    suite["note"] = base.get("note", "") + " | arm=%s" % arm
    return suite, n_rw, n_anchor


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("base")
    ap.add_argument("out_dir")
    ap.add_argument("--anchors-dir", default=None,
                    help="anchor-syn 目录(取 anchors.py 的 orig 列)")
    ap.add_argument("--no-multiparty", action="store_true",
                    help="不追加 D 组多方消歧题")
    a = ap.parse_args()

    with open(a.base, encoding="utf-8") as f:
        base = json.load(f)

    anchors_dir = a.anchors_dir or os.path.normpath(
        os.path.join(HERE, "..", "anchor-syn"))
    anchors = load_anchor_table(anchors_dir)

    mp = None
    if not a.no_multiparty:
        with open(os.path.join(HERE, "probes_multiparty.json"), encoding="utf-8") as f:
            mp = json.load(f)

    os.makedirs(a.out_dir, exist_ok=True)
    print("基准语料 : %s" % a.base)
    print("锚词表   : %s (orig 列, %d 条)" % (anchors_dir, len(anchors)))
    print("多方题组 : %s" % ("D 组 %d 题(单独计分)" % len(mp["probes"]) if mp else "不加"))
    print("")

    n_docs = sum(len(sc["memories"]) for sc in base["scopes"].values())
    for arm in V.ARMS:
        suite, n_rw, n_an = build_arm(base, arm, anchors, mp)
        p = os.path.join(a.out_dir, "suite_%s.json" % arm)
        with open(p, "w", encoding="utf-8") as f:
            json.dump(suite, f, ensure_ascii=False, indent=1)
        h = hashlib.sha256(open(p, "rb").read()).hexdigest()[:12]
        print("  %-14s 改写 %2d / %d 条,加锚 %2d 条   sha256:%s"
              % (arm, n_rw, n_docs, n_an, h))

    print("\n样例(M06 —— 全句无「猫」字的那条):")
    for arm in V.ARMS:
        s = json.load(open(os.path.join(a.out_dir, "suite_%s.json" % arm),
                           encoding="utf-8"))
        for _, sc in s["scopes"].items():
            for m in sc["memories"]:
                if m["id"] == "M06":
                    print("  %-14s %s" % (arm, m["text"]))
    print("\n样例(M29 —— 唯一一条真正多方的记忆):")
    for arm in V.ARMS:
        s = json.load(open(os.path.join(a.out_dir, "suite_%s.json" % arm),
                           encoding="utf-8"))
        for _, sc in s["scopes"].items():
            for m in sc["memories"]:
                if m["id"] == "M29":
                    print("  %-14s %s" % (arm, m["text"]))

    print("\n⛔ 下一步必须先过防泄漏(两个口径都要报):")
    print("   for a in %s; do" % " ".join(V.ARMS))
    print("     python3 ../anchor-syn/leakguard2.py %s %s/suite_$a.json; done"
          % (a.base, a.out_dir))
    return 0


if __name__ == "__main__":
    sys.exit(main())
