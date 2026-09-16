#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成 subject-ref 的四条臂 + 跑防泄漏闸门。

四条臂（⭐ 拼装模板在本文件里**只出现一次**，见 `assemble()`）：

    s0_base   `[技艺 日常] body`                    ＝ 生产现状（发货的 embedding_text）
    s1_id     `[主体 char_00000002] [技艺 日常] …`   ＝ 原样塞不透明 ID
    s2_name   `[主体 苏晚] [技艺 日常] …`            ＝ 渲染成显示名
    s3_wrong  `[主体 苏晚的母亲] [技艺 日常] …`      ＝ **证伪臂**：同 scope 里挂错主体

⭐⭐ 为什么必须有 `s1_id`：`subject_ref` 存的是 `char_00000002` 这种**不透明 ID**，
   不是名字。「进不进嵌入」这个问法里藏着两个完全不同的动作 —— 塞 ID 和塞名字。
   前者几乎肯定是噪声，后者才是真正在问的东西。**只跑一条臂会把这两件事搅成一件。**

⭐⭐ 为什么必须有 `s3_wrong`：类目锚那次实测过「挂错类目比不挂还差」(40.0 < 43.3)。
   如果 `s3_wrong` 也涨分，那说明涨的不是「主体对上了」，而是「多了一截文本」——
   那种收益**不能上线**，因为线上挂错主体的记忆一样会涨。

⛔ 拼装顺序（主体在前还是锚在前）本身是个变量。本台架**不测它**，
   固定成「主体 → 类目 → body」，理由是它与 `anchor_prefix()` 现有的
   「类目 → body」保持后缀一致，改动最小。⚠ 若结论是 HELPS，顺序要单独再测一轮。
"""
import argparse
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
SYN = os.path.normpath(os.path.join(HERE, "..", "anchor-syn"))
sys.path.insert(0, HERE)

import corpus_subj as C                                        # noqa: E402

ARMS = ["s0_base", "s1_id", "s2_name", "s3_wrong"]

ARM_DOC = {
    "s0_base": "生产现状：只有类目锚",
    "s1_id": "加不透明 ID（subject_ref 的原始值）",
    "s2_name": "加渲染后的显示名",
    "s3_wrong": "证伪臂：挂同 scope 里的**错**主体",
}


def assemble(subject_field, anchor, body):
    """⭐ 全台架**唯一**的文本拼装点。

    ⛔ 别在别处再拼一遍 —— `anchor-body` 那次 D2 假说（「差异来自拼装顺序」）
       之所以查得动，就是因为拼装只有一处。两处就再也说不清了。
    """
    out = body
    if anchor:
        out = "[%s] %s" % (anchor, out)          # 与 `anchor_prefix()` 同形
    if subject_field:
        out = "[主体 %s] %s" % (subject_field, out)
    return out


def subject_field_for(arm, mid, subject_id):
    if arm == "s0_base":
        return None
    if arm == "s1_id":
        return subject_id
    if arm == "s2_name":
        return C.subject_name(subject_id)
    if arm == "s3_wrong":
        return C.subject_name(C.wrong_subject_for(mid))
    raise ValueError(arm)


def build_suite(arm):
    scopes = {}
    for mid, scope, sid, anchor, body in C.MEMORIES:
        sc = scopes.setdefault(scope, {"id": scope, "memories": []})
        sc["memories"].append({
            "id": mid,
            "text": assemble(subject_field_for(arm, mid, sid), anchor, body),
            "subject_id": sid,
            "subject_name": C.subject_name(sid),
        })
    mm = C.by_id()
    probes = []
    for pid, cls, q, gold, forb, note in C.PROBES:
        probes.append({
            "id": pid,
            "cls": cls,
            "query": q,
            "gold": list(gold),
            "forbidden": list(forb),
            # ⭐ home_scope 让 `run_subj.py` 能跑**生产口径**（scope 过滤后）的一份数。
            "home_scope": mm[gold[0]][1] if gold else None,
            "note": note,
        })
    return {
        "_provenance": {
            "arm": arm,
            "doc": ARM_DOC[arm],
            "generator": "scripts/bench/subject-ref/make_subj.py",
            "corpus": "scripts/bench/subject-ref/corpus_subj.py",
            "n_memories": len(C.MEMORIES),
            "n_probes": len(C.PROBES),
            "template": "[主体 X] [类目…] body（拼装点唯一：assemble()）",
        },
        "scopes": scopes,
        "sets": [{"id": "SUBJ", "probes": probes}],
    }


def run_leakguard(base_path, suite_path):
    """调 `anchor-syn/leakguard2.py`。⭐ 复用那一个，⛔ 不在这里重写判据。

    ⚠ 本台架里这个闸门有一层特殊含义：`s2_name` 往 doc 里加的就是人名，
      而**题面里一个主体显示串都没有**（`corpus_subj.check_corpus()` 机械保证）。
      ⇒ 这里如果报出 SELF 泄漏，说明我写题时漏了，**改语料，⛔ 不改判据**。
    """
    g = os.path.join(SYN, "leakguard2.py")
    if not os.path.isfile(g):
        return None, ["⚠ 找不到 leakguard2.py，闸门被跳过（%s）" % g]
    r = subprocess.run([sys.executable, g, base_path, suite_path],
                       capture_output=True, text=True)
    rows = [ln.rstrip() for ln in r.stdout.splitlines() if ln.strip()]
    return r.returncode, rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out-dir", default=None)
    ap.add_argument("--skip-leakguard", action="store_true")
    a = ap.parse_args()

    errs = C.check_corpus()
    if errs:
        print("FATAL: 语料自检没过，⛔ 不出文件：", file=sys.stderr)
        for e in errs:
            print("  - " + e, file=sys.stderr)
        return 2

    out_dir = a.out_dir or os.path.join(HERE, "out")
    os.makedirs(out_dir, exist_ok=True)

    paths = {}
    for arm in ARMS:
        p = os.path.join(out_dir, "suite_%s.json" % arm)
        with open(p, "w", encoding="utf-8") as f:
            json.dump(build_suite(arm), f, ensure_ascii=False, indent=1)
        paths[arm] = p

    print("== 语料 ==")
    n_scope = len(set(m[1] for m in C.MEMORIES))
    n_subj = len(set(m[2] for m in C.MEMORIES))
    print("   %d 条记忆 / %d 个 scope / %d 个不同主体 / %d 道题（A %d + B %d）"
          % (len(C.MEMORIES), n_scope, n_subj, len(C.PROBES),
             sum(1 for p in C.PROBES if p[1] == "A"),
             sum(1 for p in C.PROBES if p[1] == "B")))
    for scope in sorted(set(m[1] for m in C.MEMORIES)):
        subs = {}
        for m in C.MEMORIES:
            if m[1] == scope:
                subs.setdefault(C.subject_name(m[2]), []).append(m[0])
        print("   scope %s（主人 %s）：" % (scope, C.subject_name(scope)))
        for name, mids in sorted(subs.items()):
            print("      %-14s %s" % (name, " ".join(mids)))

    print("\n== 四条臂的第一条记忆长什么样 ==")
    for arm in ARMS:
        with open(paths[arm], encoding="utf-8") as f:
            s = json.load(f)
        t = s["scopes"]["char_00000002"]["memories"][1]["text"]   # S02：名字缺席那条
        print("   %-9s %s" % (arm, t))

    rc_all = 0
    if not a.skip_leakguard:
        print("\n== 防泄漏闸门（SELF 致命 / ANY 告警，两个数一起报）==")
        summary = {}
        for arm in ARMS[1:]:
            rc, rows = run_leakguard(paths["s0_base"], paths[arm])
            tag = {0: "✅ 两个判据都干净", 1: "⛔⛔ SELF 泄漏（真作弊）",
                   3: "⚠ 仅 ANY 泄漏（可用，但必须写进报告）"}.get(rc, "⚠ RC=%s" % rc)
            print("   %-9s %s" % (arm, tag))
            for ln in rows:
                print("      | " + ln)
            # ⭐ 只留判读要用的那几行：明细行（记忆-题目-抄到的词）+ 结论行。
            keep = []
            for ln in rows:
                s = ln.strip()
                if s.startswith(("=", "-", "base ", "variant ", "记忆",
                                 "LEAKGUARD2  (")):
                    continue
                if s.startswith(("⚠", "⛔", "LEAKGUARD2-OK")) or \
                        (s[:1].isalpha() and s[:1].isascii() and len(s.split()) >= 3):
                    keep.append(s)
            summary[arm] = {"rc": rc, "tag": tag, "rows": keep}
            if rc == 1:
                rc_all = 1
            elif rc == 3 and rc_all == 0:
                rc_all = 3
        # ⛔ 闸门结果必须落盘 —— `run_subj.py` 会把它抄进报告。
        #    只在终端一闪而过 = 存档下来的报告不知道判据被放松过没有。
        with open(os.path.join(out_dir, "leakguard.json"), "w",
                  encoding="utf-8") as f:
            json.dump(summary, f, ensure_ascii=False, indent=1)

    print("\n写出：%s" % out_dir)
    if rc_all == 1:
        print("⛔ SELF 泄漏 ⇒ 这批文件**不可用**。去改 corpus_subj.py 的题面，"
              "⛔ 不许调判据。", file=sys.stderr)
    return rc_all


if __name__ == "__main__":
    sys.exit(main())
