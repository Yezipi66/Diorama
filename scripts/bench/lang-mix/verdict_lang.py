# -*- coding: utf-8 -*-
"""判读。⛔ 组 V 和组 L 各自成篇，中间那条横线不许跨。

⭐⭐ 本文件最重要的一件事是 `cross_detail()` —— 它算的东西 **hit@1 看不见**。

E03Q/E04Q/E05Q 每题有**两条等价 gold**（同一件事的中英两版）。而
`rank.hit_at_k()` 的判据是 `any(g in top_k for g in gold)` ⇒ 只要同语言那条
排第一，hit@1 就是满分 —— 哪怕另一条语言的等价记忆掉到第 40 名。
**跨语言完全没工作，报表却是 100%。** 这是这一组最容易骗到自己的地方，
所以同语言/跨语言两条的名次必须分开印出来。
"""

# ⛔ 历史增益是**按模型**记的，不是常数。+23.4 是 e5 在这套语料上跑出来的；
#    别的模型没有历史基线 ⇒ 不校准，只能自己和自己比。
HIST_GAIN = {"e5": 23.4}

V_ARMS = ["v0_none", "v0_anchor", "v1_anchor"]
L_ARMS = ["l_none", "l_v1", "l_raw"]

V_LABEL = {
    "v0_none": "无锚（历史基线）",
    "v0_anchor": "v0 43 词表锚（历史 +23.4 的来源）",
    "v1_anchor": "v1 19 词表锚（⭐ 发货的那套）",
}
L_LABEL = {
    "l_none": "无锚 · 渲染成名字 (a)",
    "l_v1": "v1 中文锚 · 渲染成名字 (a)",
    "l_raw": "无锚 · 原样嵌入占位符 (c) 证伪臂",
}


def rank_of(ranked, pid, mid):
    """mid 在该题排序里的名次（1 起）。找不到返回 None。"""
    for i, (m, _) in enumerate(ranked.get(pid, [])):
        if m == mid:
            return i + 1
    return None


def cross_detail(ranked, probes):
    """[(pid, same_lang_mid, same_rank, other_lang_mid, other_rank)]"""
    out = []
    for p in probes:
        cp = p.get("cross_pair")
        if not cp:
            continue
        out.append((p["id"],
                    cp["same_lang"], rank_of(ranked, p["id"], cp["same_lang"]),
                    cp["other_lang"], rank_of(ranked, p["id"], cp["other_lang"])))
    return out


def forbidden_hits(ranked, probes, scope_of=None, k=3):
    """forbidden 记忆混进前 k 的次数。

    ⛔⛔ 2026-08-26 修正 —— 这个函数以前把结果一律叫「隔离被破」，**那是错的**。
    `rank.py` 是**纯语义排序，不做 scope 过滤**，全库一起排。而 Rust 侧
    **是过滤的**：`semantic/orchestrate.rs:106` 只读
    `active_memory_heads_for(&query.scope)`，`semantic/gate.rs:91` 还会在
    Read #2 复查 `head.scope != scope => ScopeMismatch`（当成完整性故障）。
    ⇒ **别的 scope 的记忆在真实系统里根本进不了候选池**，台架里它冒头
    只说明「语义上像」，不说明隔离失效。台架比现实**更难**，不是更松。
    ⇒ 所以必须按 scope 分两类报，`cross_scope` 那类是**干扰强度**，不是缺陷。

    返回 [(pid, fid, rank, cross_scope_bool)]。
    """
    bad = []
    for p in probes:
        top = [m for m, _ in ranked.get(p["id"], [])[:k]]
        gold = p.get("gold") or []
        home = None
        if scope_of and gold:
            home = scope_of.get(gold[0])
        for f in p.get("forbidden", []):
            if f in top:
                xs = bool(scope_of and home and scope_of.get(f) != home)
                bad.append((p["id"], f, top.index(f) + 1, xs))
    return bad


def _bar(v):
    return "█" * int(round(v / 5.0))


def _cross_regressions(rows_by_arm, base_arm, test_arm, drop=6, floor=10):
    """test 臂相对 base 臂，**跨语言** gold 名次明显变差的题。

    ⭐ 存在的理由：hit@1 在本组是多 gold `any()` 判据，同语言那条排第一就满分，
    跨语言那条塌到第 39 名它一点都看不见。只看 hit@1 会得出和 cross 表
    自相矛盾的结论 —— 这个函数就是用来堵那个矛盾的。
    """
    b = {r[0]: r for r in rows_by_arm.get(base_arm, [])}
    out = []
    for pid, _sm, _sr, om, orr in rows_by_arm.get(test_arm, []):
        if pid not in b or orr is None:
            continue
        ob = b[pid][4]
        if ob is None:
            continue
        if orr - ob >= drop and orr > floor:
            out.append((pid, om, ob, orr))
    return out


def report_v(results, n_probes):
    L = []
    A = L.append
    A("## 组 V「词表」 —— 发货的 v1 词表还能不能复现 +23.4？")
    A("")
    A("历史宇宙（38 条记忆 / %d 道题，1 题 %.2f 点）。body 一个字没动，只换锚。"
      % (n_probes, 100.0 / max(1, n_probes)))
    A("")
    for key, r in results.items():
        h = r["hits"]
        A("### %s" % r["name"])
        A("")
        A("| 臂 | 说明 | hit@1 | hit@3 |")
        A("|---|---|---|---|")
        for arm in V_ARMS:
            if arm in h:
                A("| `%s` | %s | **%.1f%%** | %.1f%% |"
                  % (arm, V_LABEL[arm], h[arm], r["hits3"][arm]))
        A("")
        if all(a in h for a in V_ARMS):
            d0 = h["v0_anchor"] - h["v0_none"]
            d1 = h["v1_anchor"] - h["v0_none"]
            A("- v0 锚增益 **%+.1f** 点  %s" % (d0, _bar(abs(d0))))
            A("- v1 锚增益 **%+.1f** 点  %s" % (d1, _bar(abs(d1))))
            A("- v1 相对 v0 **%+.1f** 点" % (h["v1_anchor"] - h["v0_anchor"]))
            A("")
            A("**怎么读：**")
            base = HIST_GAIN.get(key)
            if base is None:
                # ⛔ 2026-08-26 修正：+23.4 是 **e5 的**历史数，不是常数。
                # 拿它去卡 bge 会把「这个模型本来就不同」误报成「台架坏了」。
                A("- ➖ **本模型没有历史基线，跳过校准**。+23.4 是 **e5** 跑出来的，"
                  "不是跨模型常数 —— 拿它卡别的模型等于把「模型不同」"
                  "误报成「台架坏了」。⇒ 本模型只能**自己和自己比**："
                  "v0 锚 %+.1f、v1 锚 %+.1f。" % (d0, d1))
                A("- ⚠ 该不该信，取决于 **e5 那一节的校准过没过** —— "
                  "语料和跑法是共用的，e5 过了就说明台架本身没坏。")
            elif abs(d0 - base) > 6.0:
                A("- ⛔⛔ **校准臂没复现**：v0 锚这次是 %+.1f 点，历史是 %+.1f。"
                  "环境/模型/语料有东西变了 ⇒ **v1 的数一个字都不能信**，"
                  "先把校准修回来。" % (d0, base))
            else:
                A("- ✅ 校准臂复现（v0 %+.1f，历史 %+.1f）⇒ 台架可信，"
                  "v1 的数可以读。" % (d0, base))
                if d1 >= d0 - 3.34:
                    A("- ✅ **v1 词表守住了**。43→19 的收敛没有付出检索代价，"
                      "发货的那套词是对的。")
                else:
                    A("- ⚠ **v1 比 v0 低 %.1f 点**。⛔ 先别急着回滚词表 —— "
                      "去看 `make_langmix.py` 打印的**碰撞清单**，"
                      "确认掉的分是不是全落在那几对被并掉的记忆上"
                      "（M02/M17、M14/M21、M22/M30）。"
                      "若是，那要补的是**那几个词**，不是整张表。"
                      % (d0 - d1))
            A("- ⛔ 刻度 %.2f 点（n=%d）。小于一格的差别不是差别。"
              % (100.0 / max(1, n_probes), n_probes))
        A("")
    return "\n".join(L)


def report_l(results, n_probes, cross, forb):
    L = []
    A = L.append
    A("## 组 L「语言」 —— 英文面探针")
    A("")
    A("⛔ **新宇宙**（38 中文 + 4 英文 = 42 条 / %d 道题）。"
      "文档宇宙与组 V 不同 ⇒ **两组的 hit@1 不可互相比较**。" % n_probes)
    A("⛔ 刻度 **%.1f 点**（n=%d）。这是**探针不是判决** —— "
      "只能看有没有明显塌掉，得不出结论。" % (100.0 / max(1, n_probes), n_probes))
    A("")
    names = dict((k, r["name"]) for k, r in results.items())
    for key, r in results.items():
        h = r["hits"]
        A("### %s" % r["name"])
        A("")
        A("| 臂 | 说明 | hit@1 | hit@3 |")
        A("|---|---|---|---|")
        for arm in L_ARMS:
            if arm in h:
                A("| `%s` | %s | **%.1f%%** | %.1f%% |"
                  % (arm, L_LABEL[arm], h[arm], r["hits3"][arm]))
        A("")
        if "l_none" in h and "l_raw" in h:
            d = h["l_raw"] - h["l_none"]
            A("**(c) 证伪臂**：原样嵌入占位符 hit@1 %+.1f 点。" % d)
            # ⛔⛔ 2026-08-26 修正：以前这里**只看 hit@1 就下结论**，
            #     而 hit@1 恰恰是本组最会骗人的那个数（多 gold + any()）。
            #     必须把跨语言名次一起看，否则会得出与下方表格自相矛盾的结论。
            worse = _cross_regressions(cross.get(key, {}), "l_none", "l_raw")
            if d <= -100.0 / max(1, n_probes):
                A("- ✅ **hit@1 掉点了** ⇒「`{{char:...}}` 会被 tokenizer 切碎」"
                  "这个担忧是真的，**渲染这一步必须做**。")
            elif worse:
                A("- ⛔⛔ **hit@1 没掉，但跨语言名次塌了** —— %s。"
                  "⇒ **别读 hit@1 那个 %+.1f**：同语言那条仍排第一，把分数撑住了，"
                  "碎掉的是跨语言那一半。这正是 `cross_detail()` 存在的理由，"
                  "**担忧被证实**，渲染必须做。"
                  % ("；".join("%s 的 %s 从第 %s 掉到第 %s"
                               % (p, m, a, b) for p, m, a, b in worse), d))
            else:
                A("- ⭐ **没掉点，跨语言名次也没塌** ⇒ 我的担忧在这个规模上"
                  "没被证实。⚠ 但 n=%d，别拿这个当拆代码的依据；而且渲染那份文本"
                  "**还要直接进 slot 80 给 RP 模型看**，那边不能显示 `{{ }}`"
                  " —— 所以渲染还是要留，只是理由不再是嵌入质量。" % n_probes)
            A("")
        if "l_none" in h and "l_v1" in h:
            A("**E-anchor**：中文锚挂在英文 body 上 %+.1f 点（整组口径）。"
              % (h["l_v1"] - h["l_none"]))
            A("- ⭐⭐ 真正该看的是 **E06Q 单题**（中文问 → 英文 body，"
              "锚是唯一的中文着力点）。整组只有 %d 题，"
              "整组差值会被 mono 题稀释。" % n_probes)
            A("")

    if cross:
        A("### ⭐⭐ 跨语言名次（hit@1 看不见的那一半）")
        A("")
        A("每题两条等价 gold：同一件事的中英两版。**hit@1 只要同语言那条排第一"
          "就满分**，哪怕跨语言那条掉到第 40 名 —— 那时跨语言其实完全没工作。")
        A("")
        for key, rows_by_arm in cross.items():
            # ⛔ 以前这里不印模型名，多模型时两张表连着印，根本分不清谁是谁。
            A("#### %s" % names.get(key, key))
            A("")
            for arm, rows in rows_by_arm.items():
                if not rows:
                    continue
                A("`%s` · %s" % (arm, L_LABEL.get(arm, arm)))
                A("")
                A("| 题 | 同语言 gold | 名次 | 跨语言 gold | 名次 | 判读 |")
                A("|---|---|---|---|---|---|")
                for pid, sm, sr, om, orr in rows:
                    if orr is None:
                        verdict = "⛔ 跨语言那条没进排序"
                    elif orr <= 3:
                        verdict = "✅ 跨语言可用"
                    elif orr <= 10:
                        verdict = "⚠ 够得着但不靠前"
                    else:
                        verdict = "⛔ **跨语言没工作**"
                    A("| %s | %s | %s | %s | %s | %s |"
                      % (pid, sm, sr if sr else "—", om,
                         orr if orr else "—", verdict))
                A("")
        A("⭐ 若每一行都是「同语言第 1、跨语言很后」，那结论是"
          "**模型在按语言分簇，不是按意思**。那种情况下 hit@1 再漂亮，"
          "线上中英夹杂的用户依然拿不到自己另一种语言存下的记忆。")
        A("")

    A("### forbidden 记忆进前 3 的情况（⚠ 这**不是**隔离测试）")
    A("")
    A("⛔⛔ **先纠正一句我以前写错的话**：这张表以前的标题是「隔离被破了」，"
      "**那是错的**。`rank.py` 是纯语义排序，**全库一起排、不做 scope 过滤**；"
      "而 Rust 侧**是过滤的** —— `semantic/orchestrate.rs:106` 只读"
      "`active_memory_heads_for(&query.scope)`，`semantic/gate.rs:91` 还会在"
      "Read #2 复查 `head.scope != scope => ScopeMismatch` 并当成完整性故障。"
      "⇒ **别的 scope 的记忆在真实系统里根本进不了候选池。** "
      "台架里它冒头只说明「语义上像」，台架比现实**更难**不是更松。")
    A("")
    if forb:
        A("| 模型 | 臂 | 题 | 混进来的 | 名次 | 类别 |")
        A("|---|---|---|---|---|---|")
        for mname, arm, pid, fid, rk, xs in forb:
            kind = ("⚠ 跨 scope（产品侧会被过滤掉，此处只算干扰强度）"
                    if xs else "➖ 同 scope 语义近邻（本就该像，非缺陷）")
            A("| %s | `%s` | %s | %s | %d | %s |" % (mname, arm, pid, fid, rk, kind))
        A("")
        n_same = sum(1 for r in forb if not r[5])
        n_x = len(forb) - n_same
        A("- 同 scope 近邻 %d 处、跨 scope %d 处。" % (n_same, n_x))
        A("- ➖ **同 scope 那些不用管**：典型是 E02Q 的 forbidden `E03`，"
          "它和 gold `E04` 都是 Marlow 电台那件事的两面，排第 2 完全正常 —— "
          "是我当初把「语义近邻」标成了 forbidden，**标签的问题不是系统的问题**。")
        A("- ⚠ **跨 scope 那些也不是缺陷**，只能读成"
          "「这条 decoy 在语义上离题面很近」。要真测隔离，得测 Rust 侧的"
          "`gate::revalidate` / `ScopeMismatch`，那是**单元测试的活，不是本台架的活**。")
    else:
        A("forbidden 记忆一次都没进前 3。⚠ 但这条**不构成隔离结论**（见上）。")
    A("")
    return "\n".join(L)
