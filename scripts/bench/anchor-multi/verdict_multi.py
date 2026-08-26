# -*- coding: utf-8 -*-
"""多模型判读 —— 规则跑前定死,由代码执行,不由人看表。

上一轮的教训:R1 只写了「同一水平 / 更低」两支二分,现实落在它没预料的
第三区(类目化是地基 +10~13.4,选词是优化 +10),二分把信息压扁了。
所以这次 M2 直接写成**三支**,含 INCONCLUSIVE。
"""

FOUNDATION_MIN = 10.0   # M1:类目化本身至少要值这么多点
VOCAB_MIN = 3.34        # M2:分出胜负要至少差 1 道题(n=30 刻度 3.33)

ARMS = ["w0_base", "w1_anchor", "w2_synA", "w2_synB", "w3_drift", "w4_wrong"]


def m1(h):
    """地基可移植性。h: {arm: hit1}"""
    base, anchor, wrong = h["w0_base"], h["w1_anchor"], h["w4_wrong"]
    gain = anchor - base
    wrong_delta = wrong - base
    ok_gain = gain >= FOUNDATION_MIN
    ok_wrong = wrong_delta <= 0.0
    return {
        "gain": gain, "wrong_delta": wrong_delta,
        "pass": ok_gain and ok_wrong,
        "ok_gain": ok_gain, "ok_wrong": ok_wrong,
    }


def m2(h):
    """词表可移植性 —— 三支,不是二分。"""
    w1 = h["w1_anchor"]
    best_syn = max(h["w2_synA"], h["w2_synB"])
    d = w1 - best_syn
    if d >= VOCAB_MIN:
        verdict = "PORTABLE"
    elif -d >= VOCAB_MIN:
        verdict = "MODEL_SPECIFIC"
    else:
        verdict = "INCONCLUSIVE"
    return {"delta": d, "best_syn": best_syn, "verdict": verdict}


def report(results, ref_key="e5"):
    """results: {model_key: {'name':..., 'hits': {arm: hit1}, 'hits3': {arm: hit3}}}"""
    L = []
    L.append("=" * 92)
    L.append("多模型判读 —— 主口径:纯语义,不加 scope / 不加词法")
    L.append("=" * 92)

    L.append("")
    L.append("表 A  各模型 × 各臂  hit@1")
    hdr = "  %-14s" % "臂" + "".join("%14s" % results[k]["name"][:13] for k in results)
    L.append(hdr)
    L.append("  " + "-" * (len(hdr) - 2))
    for a in ARMS:
        row = "  %-14s" % a
        for k in results:
            row += "%13.1f%%" % results[k]["hits"][a]
        L.append(row)

    L.append("")
    L.append("表 B  相对无锚基线 w0_base 的增益(这才是决策要看的角度)")
    L.append(hdr)
    L.append("  " + "-" * (len(hdr) - 2))
    for a in ARMS:
        if a == "w0_base":
            continue
        row = "  %-14s" % a
        for k in results:
            d = results[k]["hits"][a] - results[k]["hits"]["w0_base"]
            row += "%+13.1f " % d
        L.append(row)

    L.append("")
    L.append("=" * 92)
    L.append("按预先定死的规则判读")
    L.append("=" * 92)

    m1r, m2r = {}, {}
    for k in results:
        h = results[k]["hits"]
        m1r[k] = m1(h)
        m2r[k] = m2(h)

    L.append("")
    L.append("M1  地基可移植性:类目化本身跨模型有效吗?")
    L.append("    判据: (w1_anchor − w0_base) ≥ %.1f 点  且  w4_wrong ≤ w0_base" % FOUNDATION_MIN)
    for k in results:
        r = m1r[k]
        L.append("    %-24s 增益 %+6.1f %s | 挂错类目 %+6.1f %s  => %s" % (
            results[k]["name"], r["gain"], "✅" if r["ok_gain"] else "⛔",
            r["wrong_delta"], "✅" if r["ok_wrong"] else "⛔",
            "过" if r["pass"] else "不过"))
    all_m1 = all(m1r[k]["pass"] for k in m1r)
    if all_m1:
        L.append("    ✅ 每个模型上类目化都有效,且挂错类目都不比不挂好。")
        L.append("       => 「记成类目锚」这个形状**不是 e5 的口味**,可以进 Revision。")
    else:
        L.append("    ⛔⛔ 有模型不过 => 类目锚的收益**可能是 e5 专有的**。")
        L.append("       在查清之前,不要把 categories 焊进 Revision。")

    L.append("")
    L.append("M2  词表可移植性:e5 上「选对词」那 +10 换个模型还在吗?")
    L.append("    判据: w1_anchor − max(synA, synB),差 ≥ %.2f 点(=1 道题)才算分出胜负" % VOCAB_MIN)
    for k in results:
        r = m2r[k]
        L.append("    %-24s w1 − 最好的同义臂 = %+6.1f  => %s" % (
            results[k]["name"], r["delta"], r["verdict"]))

    verdicts = set(m2r[k]["verdict"] for k in m2r)
    L.append("")
    if verdicts == {"PORTABLE"}:
        L.append("    ✅ 所有模型上原词都最好 => 词表可移植,值得冻。")
        L.append("       落地:封闭类目词表 + Revision.categories。")
    elif "MODEL_SPECIFIC" in verdicts:
        L.append("    ⭐⭐ 至少一个模型上同义臂反超 => **选词收益是模型专有的**。")
        L.append("       落地改成:只冻**类目集合**,表面词降级为 per-ModelProfile 的映射表。")
        L.append("       Revision 存**类目 ID**,不存类目字符串 —— 换模型只改映射,不做数据迁移。")
    else:
        L.append("    ⚠ 各模型说法不一致或都在 1 道题以内 => 选词收益**不稳**。")
        L.append("       这本身就是「别把表面词焊进 schema」的理由:存类目 ID,表面词可调。")

    L.append("")
    L.append("=" * 92)
    L.append("⚠ 读表须知")
    L.append("=" * 92)
    L.append("  · n=30 => hit@1 最小刻度 3.33 点(1 道题)。别把数字读得比刻度还细。")
    L.append("  · 同义臂(synA/synB/drift)带着 ANY 泄漏 8/7/6 处,w1_anchor 是 0 处。")
    L.append("    泄漏是噪声,系统性偏向 w1 => M2 里 w1 的优势是**上界**。")
    L.append("  · 7 条记忆被 SELF 守卫逼着改过词,同义臂用的不是最自然的词。")
    L.append("  · 以上两条在 e5 上逐题核过,只解释 3/7 次翻转,不足以翻结论;")
    L.append("    但它们对每个模型都同向作用,跨模型比较时依然要记着。")
    L.append("")
    L.append("VERDICT-MULTI-DONE")
    return "\n".join(L)
