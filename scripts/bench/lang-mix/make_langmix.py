#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成两组互相独立的语料。⛔ 两组**必须分开建库、分开报数**。

    组 V「词表」  38 条中文 + 集 A/B/C   —— 与历史宇宙**逐字相同**
        v0_none      无锚（== 历史 43.3%）
        v0_anchor    v0 43 词表的锚（== 历史 66.7%，+23.4 的来源）
        v1_anchor    ⭐ **发货的 v1 19 词表**的锚
      问：发货的那套词表，还能不能复现 +23.4？
      ⛔ 这个问题此前**从未被问过** —— 词表从 43 收敛到 19 之后，台架一次都没重跑。
         v0_none / v0_anchor 两臂在这里是**校准臂**：如果它们没复现出历史数字，
         说明是环境/模型变了，那 v1_anchor 的数就一个字都不能信。

    组 L「语言」  38 条中文 + 4 条英文 + 集 E  —— 新宇宙
        l_none       无锚，渲染成名字 (a)
        l_v1         v1 锚，渲染成名字 (a)
        l_raw        无锚，**原样嵌入占位符** (c) 证伪臂
      问：英文面能不能用；跨语言能不能召回；中文锚能不能救英文 body。

⭐ 为什么组 L 不复用组 V 的宇宙：组 L 多了 4 条记忆，文档宇宙变了 ⇒
   组 L 的 hit@1 与历史数字**不可比**。分开建库是为了保住组 V 的可比性。

用法：
    python3 make_langmix.py                       # 输出到 target/lang_mix/
    python3 make_langmix.py --out-dir DIR
"""
import argparse
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
BODY = os.path.normpath(os.path.join(HERE, "..", "anchor-body"))
SYN = os.path.normpath(os.path.join(HERE, "..", "anchor-syn"))
for p in (HERE, BODY, SYN):
    sys.path.insert(0, p)

import anchors_v1 as V1                                   # noqa: E402
import corpus_en as EN                                    # noqa: E402
import sync_corpus_json as SYNC                           # noqa: E402

V_ARMS = ["v0_none", "v0_anchor", "v1_anchor"]
L_ARMS = ["l_none", "l_v1", "l_raw"]

BASE_REL = os.path.join("docs", "Hermes", "Notes", "retrieval_baseline_suite.json")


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


def load_v0_anchors():
    """借 anchor-syn/anchors.py 的 orig 列。⭐ 不复制词表，避免两份漂移。"""
    try:
        from anchors import ANCHORS, IDX                   # noqa: E402
    except Exception as e:
        raise SystemExit("FATAL: 读不到 anchors.py(%s): %s" % (SYN, e))
    i = IDX.get("orig", 0)
    return {k: v[i] for k, v in ANCHORS.items()}


def load_rewrite():
    try:
        from rewrite import REWRITE, render                # noqa: E402
    except Exception as e:
        raise SystemExit("FATAL: 读不到 rewrite.py(%s): %s" % (BODY, e))
    return REWRITE, render


def anchored(text, a):
    return text if not a else "[%s] %s" % (a, text)


def build_v(base, arm, a_v0):
    """组 V：历史宇宙，body 一个字不动，只换锚。"""
    s = json.loads(json.dumps(base))
    s["sets"] = [st for st in s["sets"] if st["id"] in ("A", "B", "C")]
    n = 0
    for _, sc in s["scopes"].items():
        for m in sc["memories"]:
            a = None
            if arm == "v0_anchor":
                a = a_v0.get(m["id"])
            elif arm == "v1_anchor":
                a = V1.ANCHORS_V1.get(m["id"])
            if a:
                m["text"] = anchored(m["text"], a)
                n += 1
    s["arm"] = arm
    s["note"] = "组V 词表 | arm=%s | 历史宇宙(38 条 / 集 ABC)，body 未改动" % arm
    return s, n


def build_l(base, arm):
    """组 L：38 中文（占位符 body，按臂渲染）+ 4 英文，只有集 E。"""
    REWRITE, render = load_rewrite()
    mode = "raw" if arm == "l_raw" else "name"
    use_anchor = (arm == "l_v1")

    s = json.loads(json.dumps(base))
    n_anchor = 0
    missing = []
    for _, sc in s["scopes"].items():
        for m in sc["memories"]:
            mid = m["id"]
            t = REWRITE.get(mid)
            if t is None:
                missing.append(mid)
                continue
            t = render(t, mode)
            if use_anchor:
                a = V1.ANCHORS_V1.get(mid)
                if a:
                    t = anchored(t, a)
                    n_anchor += 1
            m["text"] = t
    if missing:
        raise SystemExit("⛔ rewrite.py 缺这些记忆的改写：%s" % ", ".join(missing))

    # 英文记忆挂进 primary scope —— ⭐ 它们和中文孪生**属于同一个归属者**，
    # 分到别的 scope 会让 E-cross 变成「跨 scope 检索」，那是另一个变量。
    prim = None
    for name, sc in s["scopes"].items():
        if sc.get("id") == "CH-SUWAN" or name == "primary":
            prim = sc
            break
    if prim is None:
        raise SystemExit("⛔ 找不到 primary scope")
    for mid in ("E01", "E02", "E03", "E04"):
        t = EN.body(mid, mode)
        if use_anchor:
            a = V1.ANCHORS_V1.get(mid)
            if a:
                t = anchored(t, a)
                n_anchor += 1
        prim["memories"].append({"id": mid, "subject": EN.SUBJECT[mid], "text": t})

    s["sets"] = [{"id": "E", "probes": json.loads(json.dumps(EN.PROBES))}]
    s["arm"] = arm
    s["note"] = "组L 语言 | arm=%s | 新宇宙(38+4 / 集 E)，⛔ 与组 V 不可比" % arm
    return s, n_anchor


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base")
    ap.add_argument("--out-dir")
    a = ap.parse_args()

    root = find_root()
    if root is None:
        return err("找不到 workspace 根（要有 Cargo.toml + crates/）")
    base_path = a.base or os.path.join(root, BASE_REL)
    if not os.path.isfile(base_path):
        return err("找不到基线语料 %s" % base_path)
    out_dir = a.out_dir or os.path.join(root, "target", "lang_mix")
    os.makedirs(out_dir, exist_ok=True)

    with open(base_path, encoding="utf-8") as f:
        base = json.load(f)

    ids = set()
    for _, sc in base["scopes"].items():
        for m in sc["memories"]:
            ids.add(m["id"])

    # ---- 0. 人读版语料没漂 ---------------------------------------------
    # corpus_en.json 是人读版，corpus_en.py 是本脚本真正读的那一份。
    # ⛔ 硬失败不是警告：漂了的人读版读起来完全像真的，会骗看的人。
    #    （已经发生过一次：4 道题的 json 版本停在被 leakguard2 拦下的初版。）
    try:
        SYNC.verify()
    except AssertionError as e:
        return err(str(e))

    # ---- 1. 先验锚合法 -------------------------------------------------
    print("=== 1/3 锚合法性（对着 vocab.rs 核，不抄第二份词表）===")
    vpath, nvocab, dup = V1.check(root)
    print("  v1 词表      : %d 词  <- %s" % (nvocab, os.path.relpath(vpath, root)))
    covered = set(V1.ANCHORS_V1)
    lack = ids - covered
    if lack:
        return err("这些记忆没有 v1 锚：%s" % ", ".join(sorted(lack)))
    print("  覆盖         : 38 条中文 + 4 条英文 ✓")

    a_v0 = load_v0_anchors()
    v0_words = set()
    for s in a_v0.values():
        v0_words.update(s.split())
    v1_words = set(V1.load_vocab_from_rust(root)[0])
    only_v0 = sorted(v0_words - v1_words)
    print("  ⛔ v0 用过但**不在发货 v1 表**里的词：%d 个" % len(only_v0))
    print("     %s" % " ".join(only_v0))
    print("     ⇒ 这就是本组存在的理由：历史上的 +23.4 是**这些词**测出来的，")
    print("       而线上跑的是另一套词。两者从未对照过。")

    if dup:
        print("\n  ⚠ v1 收敛的账单 —— 这些记忆拿到了**一模一样的锚**：")
        for s, mids in dup:
            print("     [%-9s] %s" % (s, " ".join(mids)))
        print("     v0 下 M02(健康 视力)/M17(睡眠 雷雨) 是分开的，v1 下并成了"
              "[体质 日常]。")
        print("     ⛔ 若 v1_anchor 掉点，**先看是不是掉在这些碰撞对上**，"
              "再下「v1 不如 v0」的结论。")

    # ---- 2. 组 V -------------------------------------------------------
    print("\n=== 2/3 组 V「词表」（历史宇宙，38 条 / 集 ABC）===")
    for arm in V_ARMS:
        s, n = build_v(base, arm, a_v0)
        p = os.path.join(out_dir, "suite_%s.json" % arm)
        with open(p, "w", encoding="utf-8") as f:
            json.dump(s, f, ensure_ascii=False, indent=1)
        nm = sum(len(sc["memories"]) for sc in s["scopes"].values())
        npb = sum(len(st.get("probes", [])) for st in s["sets"])
        print("  %-10s %d 条记忆 / %d 题 / 挂锚 %d 条  -> %s"
              % (arm, nm, npb, n, os.path.basename(p)))

    # ---- 3. 组 L -------------------------------------------------------
    print("\n=== 3/3 组 L「语言」（新宇宙，38+4 / 集 E）===")
    for arm in L_ARMS:
        s, n = build_l(base, arm)
        p = os.path.join(out_dir, "suite_%s.json" % arm)
        with open(p, "w", encoding="utf-8") as f:
            json.dump(s, f, ensure_ascii=False, indent=1)
        nm = sum(len(sc["memories"]) for sc in s["scopes"].values())
        npb = sum(len(st.get("probes", [])) for st in s["sets"])
        print("  %-10s %d 条记忆 / %d 题 / 挂锚 %d 条  -> %s"
              % (arm, nm, npb, n, os.path.basename(p)))

    # 采样，让人眼能确认渲染确实发生了
    print("\n  抽样（确认渲染/挂锚真的生效）：")
    for arm in ("l_none", "l_v1", "l_raw"):
        with open(os.path.join(out_dir, "suite_%s.json" % arm), encoding="utf-8") as f:
            s = json.load(f)
        by = {m["id"]: m["text"] for sc in s["scopes"].values()
              for m in sc["memories"]}
        print("    %-8s M06: %s" % (arm, by["M06"]))
        print("    %-8s E03: %s" % ("", by["E03"]))

    # ---- 4. 防泄漏闸 ---------------------------------------------------
    # ⛔ 不是可选步骤。初版英文题面就是被它拦下的（E01Q 抄了 'radio'、
    #    E05Q 抄了 'allergic'、E04Q 抄了「夜班」「小时」）—— 我把英文题
    #    写得比中文题容易，闸门看出来了。
    print("\n=== 4/4 防泄漏闸（SELF 致命 / ANY 告警，两个数一起报）===")
    rc_worst = 0
    for arm in V_ARMS + L_ARMS:
        if arm == "v0_none":
            # 与 base 逐字相同（无锚 + body 未改）⇒ 没有"新增文本"可检。
            # 闸门会以 RC=2 拒绝，那是正确行为，不是失败。
            print("  %-11s ➖ 与 base 逐字相同，无新增文本可检（正常）" % arm)
            continue
        p = os.path.join(out_dir, "suite_%s.json" % arm)
        rc, rows = run_leakguard(base_path, p)
        tag = {0: "✅ 干净", 1: "⛔ SELF 泄漏(真作弊，文件不可用)",
               3: "⚠ 仅 ANY 泄漏(可用，但报表必须标出)"}.get(rc, "⚠ RC=%d" % rc)
        print("  %-11s %s" % (arm, tag))
        for r in rows:
            print("     %s" % r)
        rc_worst = max(rc_worst, 1 if rc == 1 else 0)
    print("  ⭐ 两个数永远一起报：ANY(严格) 是主数字，SELF 是补充列。")
    print("     ⛔ 不许「调松判据直到变绿」—— 要修就修语料。")

    print("\n✅ 写入 %s" % out_dir)
    print("⛔ 提醒：组 V 与组 L **文档宇宙不同**，两组的 hit@1 不可互相比较。")
    if rc_worst:
        print("⛔ 有 SELF 泄漏，**不要跑 run_langmix.py** —— 先修语料，不要修判据。")
        return 1
    return 0


def run_leakguard(base_path, suite_path):
    """调 anchor-syn/leakguard2.py。⭐ 复用那一个，不在这里重写判据。"""
    import subprocess
    g = os.path.join(SYN, "leakguard2.py")
    if not os.path.isfile(g):
        return 0, ["⚠ 找不到 leakguard2.py，闸门被跳过（%s）" % g]
    r = subprocess.run([sys.executable, g, base_path, suite_path],
                       capture_output=True, text=True)
    # ⭐ 泄漏明细必须逐行打出来，不许只报一个 RC 就翻篇 ——
    #    只报 RC 等于把「判据被放松过」这件事藏起来。
    rows, grab = [], False
    for line in r.stdout.splitlines():
        s = line.rstrip()
        if "泄漏 ——" in s:
            rows.append(s.strip())
            grab = True
            continue
        if grab:
            if not s.strip() or s.startswith("==") or s.startswith("--"):
                if not s.strip():
                    grab = False
                continue
            if s.strip().startswith("记忆"):
                continue
            rows.append(s.strip())
    if r.returncode not in (0, 1, 3):
        rows.append("⚠ 闸门以 RC=%d 退出：%s"
                    % (r.returncode, r.stdout.strip().splitlines()[-1][:80]))
    return r.returncode, rows


def err(msg):
    print("FATAL: " + msg, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
