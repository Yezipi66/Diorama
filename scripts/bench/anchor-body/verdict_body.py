# -*- coding: utf-8 -*-
"""判读规则 —— 跑前定死,由代码执行,不由人看表事后找解释。

⚠ 刻度纪律:老口径 n=30,一道题 = 3.33 点。**任何小于 3.34 点的差都不是差。**
   D 组多方消歧 n=7(8 题里 1 题 expect_empty),一道题 = 14.3 点 —— 刻度极粗,
   只能当**定性信号**,⛔ 绝不允许和 30 题口径合并成一个数。
"""

ARMS = ["b0_base", "b0_anchor", "b1_rw", "b1_rw_anchor", "b2_generic", "b3_raw"]

ONE_ITEM_30 = 3.34      # n=30 时 1 道题
FOUNDATION_MIN = 10.0   # 「值得动 Rust」的最低增益(沿用 anchor-multi 的 M1)


def d1_replacement(h):
    """D1 ⭐ 主问题:改 body 能不能**替代**挂锚?

    REPLACES   : 改写有实质增益,且已经追平挂锚(差 < 1 道题)
                 => 零 Rust 改动路线成立 —— 不加 categories、不动 VectorKey
    INSUFFICIENT: 改写有增益但显著低于挂锚 => 锚仍要做
    NO_EFFECT  : 改写增益够不着 1 道题 => 写入规范对**排序**无用
                 (⚠ 它对 prompt 可读性/抗压缩仍可能有用,那是另一回事)
    """
    gain = h["b1_rw"] - h["b0_base"]
    vs_anchor = h["b1_rw"] - h["b0_anchor"]
    if gain < ONE_ITEM_30:
        v = "NO_EFFECT"
    elif vs_anchor > -ONE_ITEM_30:
        v = "REPLACES"
    else:
        v = "INSUFFICIENT"
    return {"gain": gain, "vs_anchor": vs_anchor, "verdict": v}


def d2_additive(h):
    """D2 两者叠不叠加?best = max(单独改写, 单独挂锚)"""
    best = max(h["b1_rw"], h["b0_anchor"])
    delta = h["b1_rw_anchor"] - best
    if delta >= ONE_ITEM_30:
        v = "ADDITIVE"          # 两件事都要做
    elif -delta >= ONE_ITEM_30:
        v = "INTERFERES"        # ⛔ 合起来反而更差 —— 必须回去查
    else:
        v = "REDUNDANT"         # 解决同一个问题,做一件就够
    return {"delta": delta, "best_single": best, "verdict": v}


def d3_render(h):
    """D3 证伪臂:原样嵌入 {{char:CH-SUWAN}} 到底掉不掉点?

    掉  => 「必须渲染」有硬数据支持
    不掉=> ⭐ 我对 tokenizer 会把 {{ }} 和 CH-SUWAN 切碎的担忧是错的,当场自证,
           而且意味着渲染这一步可以省掉(设计简化)。
    """
    d = h["b1_rw"] - h["b3_raw"]
    v = "RENDER_REQUIRED" if d >= ONE_ITEM_30 else \
        ("RAW_IS_FINE" if -d < ONE_ITEM_30 else "RAW_IS_BETTER")
    return {"delta": d, "verdict": v}


def d4_generic(h):
    """D4 上限探测:去掉专有名词(苏晚/陆迟 -> 角色)是涨是跌?

    ⚠ 无论结果如何**都不能直接上线** —— Owner 已定「甲 = 渲染一份」,
      同一份文本要进 slot 80 给 RP 模型看,显示「角色怕打雷」不可用。
      这个数只用于将来是否值得做「两份渲染」的成本论证。
    """
    d = h["b2_generic"] - h["b1_rw"]
    if d >= ONE_ITEM_30:
        v = "GENERIC_BETTER"     # 专名确实是噪声 => 两份渲染有收益,可立项
    elif -d >= ONE_ITEM_30:
        v = "NAME_BETTER"        # 专名有区分度 => 两份渲染这条路可以关掉
    else:
        v = "NO_DIFFERENCE"
    return {"delta": d, "verdict": v}


def report(results, mp_results=None):
    """results: {model_key: {'name':..., 'hits': {arm: hit1}, 'hits3': {...}}}
    mp_results: 同结构,但只统计 D 组(可为 None)。"""
    L = []
    W = 96
    L.append("=" * W)
    L.append("body 写入规范 × 类目锚 —— 主口径:纯语义,不加 scope / 不加词法")
    L.append("=" * W)
    L.append("")
    L.append("⚠ 刻度:老口径 n=30 => 1 道题 = 3.33 点。小于 3.34 点的差**不是差**。")
    L.append("")

    L.append("表 A  各模型 × 各臂  hit@1  (n=30)")
    hdr = "  %-16s" % "臂" + "".join("%14s" % results[k]["name"][:13] for k in results)
    L.append(hdr)
    L.append("  " + "-" * (len(hdr) - 2))
    for a in ARMS:
        L.append("  %-16s" % a + "".join("%13.1f%%" % results[k]["hits"][a]
                                         for k in results))

    L.append("")
    L.append("表 B  各模型 × 各臂  hit@3  (n=30)")
    L.append(hdr)
    L.append("  " + "-" * (len(hdr) - 2))
    for a in ARMS:
        L.append("  %-16s" % a + "".join("%13.1f%%" % results[k]["hits3"][a]
                                         for k in results))

    L.append("")
    L.append("=" * W)
    L.append("判据(跑前定死)")
    L.append("=" * W)
    for k, r in results.items():
        h = r["hits"]
        d1, d2, d3, d4 = (d1_replacement(h), d2_additive(h),
                          d3_render(h), d4_generic(h))
        L.append("")
        L.append("── %s" % r["name"])
        L.append("   D1 改写能否替代挂锚 : %-12s  改写增益 %+.1f 点,"
                 "对比挂锚 %+.1f 点" % (d1["verdict"], d1["gain"], d1["vs_anchor"]))
        L.append("   D2 两者是否叠加     : %-12s  叠加后 %+.1f 点"
                 "(相对更强的那一个 %.1f%%)" % (d2["verdict"], d2["delta"],
                                                d2["best_single"]))
        L.append("   D3 必须渲染吗       : %-12s  原样嵌入相对渲染 %+.1f 点"
                 % (d3["verdict"], -d3["delta"]))
        L.append("   D4 通用词 vs 名字   : %-12s  通用词相对名字 %+.1f 点 "
                 "(⚠ 仅探测,不可直接上线)" % (d4["verdict"], d4["delta"]))

    if mp_results:
        L.append("")
        L.append("=" * W)
        L.append("D 组 多方消歧(TRPG 前置)—— ⛔ 单独报,不并进上面的 30 题")
        L.append("=" * W)
        n = mp_results.get("_n", 7)
        L.append("  n=%d => 1 道题 = %.1f 点。刻度极粗,**只能当定性信号**。"
                 % (n, 100.0 / n if n else 0))
        L.append("")
        hdr2 = "  %-16s" % "臂" + "".join("%14s" % mp_results[k]["name"][:13]
                                          for k in mp_results if not k.startswith("_"))
        L.append(hdr2)
        L.append("  " + "-" * (len(hdr2) - 2))
        for a in ARMS:
            L.append("  %-16s" % a + "".join("%13.1f%%" % mp_results[k]["hits"][a]
                                             for k in mp_results
                                             if not k.startswith("_")))

    L.append("")
    L.append("=" * W)
    L.append("落地含义(不是结论,是结论对应的动作)")
    L.append("=" * W)
    L.append("  D1=REPLACES     => 零 Rust 改动。不加 Revision.categories,")
    L.append("                     不升 PREPROCESSING_SCHEMA_VERSION_V2,只改写入 prompt。")
    L.append("  D1=INSUFFICIENT")
    L.append("  或 D2=ADDITIVE  => 锚必须做 => 三处一起改:")
    L.append("                     ① sqlite/schema.rs SCHEMA_VERSION 2->3,revisions 加 categories 列")
    L.append("                     ② contract_v2.rs PREPROCESSING_SCHEMA_VERSION_V2 2->3")
    L.append("                     ③ payload.rs PAYLOAD_LAYOUT_VERSION 1->2(content_sha256 改存实际嵌入文本)")
    L.append("  D2=INTERFERES   => ⛔ 停,回去查拼装顺序,别上线。")
    L.append("  D3=RAW_IS_FINE  => 渲染这一步可以省掉,设计简化一档。")
    return "\n".join(L)
